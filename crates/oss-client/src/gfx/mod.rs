//! GPU setup and the batched sprite renderer.
//!
//! Everything is drawn as tinted quads in physical pixels. Callers place sprites in
//! "game pixels" multiplied by an integer scale and snapped to whole physical pixels,
//! which keeps pixel art crisp at any window size or DPI while letting motion between
//! game pixels stay smooth at high scales.

pub mod atlas;
pub mod lighting;
pub mod perf;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

pub use atlas::{AtlasBuilder, Region};
pub use lighting::{Caps as LightCaps, Lighting};
pub use perf::{FrameWork, Perf, Stage};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Globals {
    screen: [f32; 2],
    camera: [f32; 2],
    scale: f32,
    time: f32,
    /// The starfield's brightness, 0 to 1 (see [`lighting::Levels`]).
    background: f32,
    _pad: f32,
}

/// Handle to a texture owned by the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureId {
    slot: u32,
    /// Bumped every time the slot is freed, so a handle kept past
    /// [`Renderer::free_texture`] draws nothing instead of whatever took its place.
    generation: u32,
}

impl TextureId {
    /// A handle to no texture, for tests that don't have a GPU. Drawing with it is
    /// ignored, like any handle to a slot that was never filled.
    #[cfg(test)]
    pub fn for_test(slot: u32) -> Self {
        Self {
            slot,
            generation: 0,
        }
    }
}

struct GpuTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

/// One slot in [`Slots`]. A freed slot keeps its generation and is handed out again.
struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// The table behind [`TextureId`]: hands out slots, frees them for reuse, and refuses
/// a handle whose slot was freed since it was issued.
///
/// Generic over the payload and free of wgpu so the part that is easy to get subtly
/// wrong — handing a reused slot to a handle that predates the reuse — can be tested
/// without a GPU. See the tests at the bottom of this file.
struct Slots<T> {
    slots: Vec<Slot<T>>,
    /// Slots whose value was freed, reused by the next `insert`.
    free: Vec<usize>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Slots<T> {
    /// Stores `value` in a free slot, or a new one, and returns a handle to it.
    fn insert(&mut self, value: T) -> TextureId {
        let slot = match self.free.pop() {
            Some(slot) => {
                self.slots[slot].value = Some(value);
                log::debug!(
                    "reusing texture slot {slot} as gen {}",
                    self.slots[slot].generation
                );
                slot
            }
            None => {
                self.slots.push(Slot {
                    generation: 0,
                    value: Some(value),
                });
                self.slots.len() - 1
            }
        };
        TextureId {
            slot: slot as u32,
            generation: self.slots[slot].generation,
        }
    }

    /// The value `id` refers to, or `None` if the slot is empty or has been reused
    /// since `id` was issued.
    fn get(&self, id: TextureId) -> Option<&T> {
        self.slots
            .get(id.slot as usize)
            .filter(|s| s.generation == id.generation)
            .and_then(|s| s.value.as_ref())
    }

    /// Replaces what `id` refers to, keeping the handle valid. Does nothing to a
    /// stale handle.
    fn replace(&mut self, id: TextureId, value: T) -> bool {
        match self.slots.get_mut(id.slot as usize) {
            Some(slot) if slot.generation == id.generation => {
                slot.value = Some(value);
                true
            }
            _ => false,
        }
    }

    /// Drops what `id` refers to and frees its slot. Bumping the generation is what
    /// stops a handle kept past this from reading whatever lands in the slot next.
    fn free(&mut self, id: TextureId) -> bool {
        let Some(slot) = self.slots.get_mut(id.slot as usize) else {
            return false;
        };
        if slot.generation != id.generation || slot.value.is_none() {
            return false;
        }
        slot.value = None;
        slot.generation = slot.generation.wrapping_add(1);
        log::debug!(
            "freed texture slot {} (gen {} -> {})",
            id.slot,
            id.generation,
            slot.generation
        );
        self.free.push(id.slot as usize);
        true
    }
}

struct Batch {
    texture: TextureId,
    start: u32,
    count: u32,
    /// Drawn with the additive pipeline.
    add: bool,
}

/// How the quads queued while it is set are drawn (a pack's API 2
/// graphics): through an affine map in physical pixels, at an opacity, and
/// added to what is beneath instead of over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadLook {
    /// `[a, b, c, d, tx, ty]`: `x' = a·x + c·y + tx`, `y' = b·x + d·y + ty`.
    pub m: [f32; 6],
    pub alpha: f32,
    pub add: bool,
}

impl QuadLook {
    /// No change.
    pub const IDENTITY: QuadLook = QuadLook {
        m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        alpha: 1.0,
        add: false,
    };

    /// How much the map scales an area.
    pub fn area_scale(&self) -> f32 {
        (self.m[0] * self.m[3] - self.m[1] * self.m[2]).abs()
    }
}

/// How much area pack drawing may still cover this frame: see
/// [`Renderer::set_area_budget`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AreaBudget {
    /// Physical pixels quads may still cover; `None` is no limit.
    pub left: Option<f64>,
    /// A quad was dropped since the budget was set.
    pub spent: bool,
    /// Set for a surface 0 or 1 pixel across (see [`AreaBudget::for_surface`]):
    /// every quad is left out, and none charges the budget or spends it.
    pub idle: bool,
}

impl AreaBudget {
    /// A budget of `px` physical pixels, or none.
    pub fn new(px: Option<f64>) -> AreaBudget {
        AreaBudget {
            left: px,
            spent: false,
            idle: false,
        }
    }

    /// A budget of `px` for a surface `width` x `height` pixels. A surface 0
    /// or 1 pixel across is a stand-in that shows nothing: the browser's,
    /// before its first resize. Its budget, four times its area, would drop
    /// every quad and tell the pack it drew too much, so instead nothing is
    /// drawn and nothing is charged (#643).
    pub fn for_surface(px: Option<f64>, width: u32, height: u32) -> AreaBudget {
        AreaBudget {
            idle: px.is_some() && (width <= 1 || height <= 1),
            ..AreaBudget::new(px)
        }
    }

    /// Charges the quad at (x, y, w, h) drawn through `look`, and returns the
    /// area it covers, or `None` when it must not be drawn. A quad whose place,
    /// size or map is not finite is never drawn: its area could not be counted
    /// (an infinite width times a zero height is NaN). With a budget set, a quad
    /// that would cover more than is left is dropped and the budget is spent.
    pub fn charge(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        look: Option<&QuadLook>,
    ) -> Option<f64> {
        if self.idle {
            return None;
        }
        let finite = [x, y, w, h].iter().all(|v| v.is_finite())
            && look.is_none_or(|l| l.m.iter().all(|v| v.is_finite()));
        let mut area = (w.max(0.0) as f64) * (h.max(0.0) as f64);
        if let Some(l) = look {
            area *= l.area_scale() as f64;
        }
        if !finite || !area.is_finite() {
            if self.left.is_some() {
                self.spent = true;
            }
            return None;
        }
        if let Some(left) = &mut self.left {
            // A NaN on either side compares as None, and drops the quad.
            if !matches!(
                area.partial_cmp(left),
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            ) {
                self.spent = true;
                return None;
            }
            *left -= area;
        }
        Some(area)
    }
}

/// The quad's four corners, in the order (x0, y0), (x1, y0), (x0, y1),
/// (x1, y1), through `look`'s map.
pub fn quad_corners(x: f32, y: f32, w: f32, h: f32, look: Option<&QuadLook>) -> [[f32; 2]; 4] {
    let c = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]];
    match look {
        None => c,
        Some(l) => c.map(|[px, py]| {
            let m = l.m;
            [m[0] * px + m[2] * py + m[4], m[1] * px + m[3] * py + m[5]]
        }),
    }
}

/// Parameters for the starfield background.
#[derive(Debug, Clone, Copy)]
pub struct StarParams {
    /// Camera centre in game pixels.
    pub camera: [f32; 2],
    pub scale: f32,
}

/// How many frames may be with the GPU, unfinished, before the renderer stops
/// building another one.
///
/// The surface is normally the client's only pacing. `get_current_texture` does
/// not hand back a buffer until the swapchain has one free, and with
/// `desired_maximum_frame_latency` set to 1 that holds the client at two frames:
/// one being drawn, one waiting. Measured on the slowest renderer this project
/// has -- a CPU adapter running the sandbox at 17 frames a second -- the count
/// never moved off two, so three leaves a frame of slack and a client whose
/// surface presents never meets this bound at all.
///
/// A surface that cannot present never holds the client anywhere, and then
/// nothing paces it: it submits as fast as it can encode, measured at 1,000 to
/// 3,700 frames a second against a renderer finishing 18 of them. Every
/// unfinished frame holds its command buffer, the staging memory for its vertex
/// and uniform writes, and about eight GPU handles -- some 326 KB a frame -- so
/// the process reached 3 GB and 14,000 outstanding frames within 13 seconds and
/// was still climbing. Past this bound another frame cannot help: none of them
/// can be shown, and the renderer is already behind.
const MAX_FRAMES_IN_FLIGHT: usize = 3;

/// How long to wait at that bound for the oldest frame to come back before giving
/// up on the frame in hand.
///
/// Longer than a whole frame on the slowest renderer here (about 60 ms), so a
/// merely slow one is paced rather than dropped; short enough that a surface
/// which has stopped finishing work altogether still leaves the event loop
/// pumping input and the network about ten times a second, which is what keeps
/// Esc and the window's close button answering and the zone connection from
/// timing out.
const FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// The frames handed to the GPU that have not come back yet, oldest first.
///
/// Kept apart from [`Renderer`], and generic over the submission handle, because
/// the rule it holds to is the whole of the fix and none of it needs a GPU: the
/// tests at the foot of this file run on a machine that cannot present a frame at
/// all, which is the machine the fault was found on.
struct InFlight<I> {
    frames: std::collections::VecDeque<I>,
    limit: usize,
}

impl<I> InFlight<I> {
    fn new(limit: usize) -> Self {
        Self {
            frames: std::collections::VecDeque::with_capacity(limit),
            limit,
        }
    }

    /// Whether another frame may be built, given `finish`: a way to wait for the
    /// oldest frame already out, answering whether it is done.
    ///
    /// Below the limit this costs nothing and says yes. At the limit it waits for
    /// the oldest frame and, if that one is done, makes room for exactly one more;
    /// if it is not, the answer is no and the caller drops the frame it was about
    /// to build. Either way the count never rises above the limit, which is the
    /// property the fix rests on: past the limit a frame is only ever added in
    /// place of one that has come back.
    ///
    /// The oldest is the right frame to ask about because submissions finish in
    /// the order they were made.
    fn room_for_another(&mut self, finish: impl FnOnce(&I) -> bool) -> bool {
        if self.frames.len() < self.limit {
            return true;
        }
        let Some(oldest) = self.frames.front() else {
            // Only reachable with a limit of zero, which nothing here asks for.
            return true;
        };
        if finish(oldest) {
            self.frames.pop_front();
            true
        } else {
            false
        }
    }

    fn push(&mut self, frame: I) {
        self.frames.push_back(frame);
    }

    fn len(&self) -> usize {
        self.frames.len()
    }
}

/// Which fragment entry point the sprite pipeline uses: a direct texel fetch,
/// or `OSS_GFX_SAMPLE=sample` for the filtered read it replaced.
///
/// Reading a texel is the dearest thing a sprite pass does on a software
/// adapter, and the two ways of doing it are not close there: see the comment
/// on `fs_main` in `sprite.wgsl`. The switch exists so the difference can be
/// re-measured on any machine rather than taken on trust.
fn sprite_fs() -> &'static str {
    if std::env::var("OSS_GFX_SAMPLE").as_deref() == Ok("sample") {
        "fs_sampled"
    } else {
        "fs_main"
    }
}

/// `OSS_GFX_SIZE=<w>x<h>`: render at this size whatever the window is, so the
/// pixel count can be swept where the window size is not ours to choose. DXGI
/// stretches a swapchain smaller than its window when it presents, which is what
/// a 1998 client in a window did too.
fn forced_size() -> Option<(u32, u32)> {
    let v = std::env::var("OSS_GFX_SIZE").ok()?;
    let (w, h) = v.split_once(['x', 'X'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (64..=8192).contains(&w).then_some((w, h))
}

/// A size of `w` by `h` pixels (finite, at least 1) kept within `max` (the
/// GPU's largest texture) and rounded: a side over `max` scales both sides by
/// the same factor, so the surface keeps its shape; no side is ever 0.
fn fit_texture(w: f64, h: f64, max: u32) -> (u32, u32) {
    let fit = (max as f64 / w).min(max as f64 / h).min(1.0);
    let side = |v: f64| ((v * fit).round() as u32).clamp(1, max.max(1));
    (side(w), side(h))
}

/// The size a surface is configured at for a window `size` in physical
/// pixels: kept within `max`, the GPU's largest texture, as [`fit_texture`]
/// does, since wgpu refuses a surface larger than that. A size within it is
/// kept as it is; one with a side of 0 (no size yet) keeps that 0 and has
/// the other side held to `max`.
fn within_texture(size: (u32, u32), max: u32) -> (u32, u32) {
    let (w, h) = size;
    if w == 0 || h == 0 {
        return (w.min(max), h.min(max));
    }
    if w <= max && h <= max {
        return size;
    }
    fit_texture(f64::from(w), f64::from(h), max)
}

/// The size a pointer's position is measured in: the window's `size` in
/// physical pixels or, in a browser while that reads 0 across (before winit's
/// first resize, about a second in), the canvas's size ([`canvas_size`]),
/// which is what the position is in then. The surface starts at the canvas's
/// size held to the largest texture ([`first_size`]), so this keeps
/// [`window_to_surface`] right for a canvas over the limit too. Elsewhere,
/// and with no usable canvas, `size` as it is.
pub fn pointer_window(size: (u32, u32), window: &Window) -> (u32, u32) {
    #[cfg(target_arch = "wasm32")]
    if size.0 == 0 || size.1 == 0 {
        let ok = |v: f64| v.is_finite() && v >= 1.0;
        if let Some((w, h)) = canvas_size(window).filter(|&(w, h)| ok(w) && ok(h)) {
            return (w.round() as u32, h.round() as u32);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = window;
    size
}

/// A point in a window of `window` physical pixels, in the surface's
/// `surface` pixels: the surface is stretched over the whole window when it
/// is smaller (one kept within the largest texture, or `OSS_GFX_SIZE`), so a
/// pointer there is scaled by the same ratio. A window with a side of 0 leaves
/// the point as it is.
pub fn window_to_surface(point: (f64, f64), window: (u32, u32), surface: (u32, u32)) -> (f64, f64) {
    let ratio = |s: u32, w: u32| {
        if w > 0 {
            f64::from(s) / f64::from(w)
        } else {
            1.0
        }
    };
    (
        point.0 * ratio(surface.0, window.0),
        point.1 * ratio(surface.1, window.1),
    )
}

/// The size a surface starts at: the window's `inner`, or, while that is 0
/// across (a browser before its first resize), the canvas's `canvas` size
/// (CSS pixels times the device pixel ratio, see [`canvas_size`]), rounded;
/// either kept within `max` (the GPU's largest texture) as
/// [`within_texture`] and [`fit_texture`] keep it, so the canvas keeps its
/// shape.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn first_size(inner: (u32, u32), canvas: Option<(f64, f64)>, max: u32) -> (u32, u32) {
    if inner.0 > 0 && inner.1 > 0 {
        return within_texture(inner, max);
    }
    let ok = |v: f64| v.is_finite() && v >= 1.0;
    match canvas {
        Some((w, h)) if ok(w) && ok(h) => fit_texture(w, h, max),
        _ => within_texture(inner, max),
    }
}

/// [`Renderer::drawn_size`] at start: the surface's `size` (the window's, or
/// [`first_size`]'s), or `forced` (`OSS_GFX_SIZE`); 0 x 0 when it has none.
fn drawn_at_start(size: (u32, u32), forced: Option<(u32, u32)>) -> (u32, u32) {
    match forced {
        Some(f) => f,
        None if size.0 > 0 && size.1 > 0 => size,
        None => (0, 0),
    }
}

/// [`Renderer::set_area_budget`] for a surface `size` pixels: puts in `area` a
/// budget of `px` for that surface, and returns what was left of the one it
/// replaces and whether that one dropped a quad.
fn swap_area_budget(
    area: &mut AreaBudget,
    px: Option<f64>,
    size: (u32, u32),
) -> (Option<f64>, bool) {
    let before = std::mem::replace(area, AreaBudget::for_surface(px, size.0, size.1));
    (before.left, before.spent)
}

/// The page's canvas size in physical pixels: its CSS size (`clientWidth`,
/// `clientHeight`) times `devicePixelRatio`, or `None` without a canvas.
#[cfg(target_arch = "wasm32")]
fn canvas_size(window: &Window) -> Option<(f64, f64)> {
    use wasm_bindgen::JsValue;
    use winit::platform::web::WindowExtWebSys;
    let get = |o: &JsValue, key: &str| {
        js_sys::Reflect::get(o, &JsValue::from_str(key))
            .ok()?
            .as_f64()
    };
    let canvas = window.canvas()?;
    let canvas: &JsValue = canvas.as_ref();
    let ratio = get(&js_sys::global(), "devicePixelRatio")
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(1.0);
    Some((
        get(canvas, "clientWidth")? * ratio,
        get(canvas, "clientHeight")? * ratio,
    ))
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// The surface's size once it has a real one, else 0 x 0: the surface
    /// itself is never 0 across, so it is 1 x 1 until then (see
    /// [`Renderer::drawn_size`]).
    drawn: (u32, u32),
    sprite_pipeline: wgpu::RenderPipeline,
    /// The sprite pipeline with an additive blend, for API 2 packs' glows.
    add_pipeline: wgpu::RenderPipeline,
    star_pipeline: wgpu::RenderPipeline,
    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    textures: Slots<GpuTexture>,
    vbuf: wgpu::Buffer,
    vbuf_capacity: usize,
    vertices: Vec<Vertex>,
    batches: Vec<Batch>,
    pub present_mode: wgpu::PresentMode,
    /// The present modes this surface supports, and the one `OSS_GFX_PRESENT`
    /// forces, if any: what [`Renderer::set_vsync`] chooses from.
    present_modes: Vec<wgpu::PresentMode>,
    forced_present: Option<wgpu::PresentMode>,
    /// When set, the next rendered frame is also saved to this PNG file.
    pub capture: Option<std::path::PathBuf>,
    /// Frames given to the GPU that have not come back; see
    /// [`MAX_FRAMES_IN_FLIGHT`].
    in_flight: InFlight<wgpu::SubmissionIndex>,
    /// Per-frame stage timings, off unless `OSS_PERF` is set.
    perf: Perf,
    /// Set by `OSS_GFX_VSYNC_FLIP`: turns vsync on and off every frame, the
    /// way the settings toggle does once, so a test can see the surface take a
    /// new present mode while frames keep coming. `Some` holds the next state.
    vsync_flip: Option<bool>,
    /// Set by `OSS_GFX_NO_STARS`: leaves the starfield out, which is how its
    /// share of a frame is priced -- a fullscreen procedural pass is the
    /// largest single thing a frame does on a software adapter.
    skip_stars: bool,
    /// Pixels the frame's quads cover, counting overdraw: what the sprite pass
    /// actually asks the rasteriser to fill, which frame rate alone never says.
    quad_px: u64,
    /// The frame's lights; see [`lighting`].
    lighting: Lighting,
    light_gpu: lighting::LightGpu,
    /// Set where the world begins or ends, so the next quad starts a batch of its
    /// own and the light passes can be drawn between batches.
    batch_break: bool,
    /// How quads are drawn while set: see [`Renderer::set_look`].
    look: Option<QuadLook>,
    /// What quads may still cover: see [`Renderer::set_area_budget`].
    area: AreaBudget,
}

/// Whether an environment variable is set to something other than `0`. Used by
/// the measurement switches, which are all off unless asked for.
fn flag(name: &str) -> bool {
    let v = std::env::var(name).unwrap_or_default();
    !v.is_empty() && v != "0"
}

#[derive(Debug)]
pub enum FrameError {
    /// Skip this frame (minimised, timeout); try again next frame.
    Skip,
    /// Unrecoverable surface/device failure.
    Fatal(String),
}

/// The present mode for a surface that supports `supported`: `forced` when
/// given; with vsync, `Fifo`, which every surface supports and which waits for
/// the display; without, the quickest mode that does not tear if there is one
/// (`Mailbox`), then one that may (`Immediate`), and `Fifo` when the surface
/// has neither.
pub fn pick_present_mode(
    supported: &[wgpu::PresentMode],
    vsync: bool,
    forced: Option<wgpu::PresentMode>,
) -> wgpu::PresentMode {
    use wgpu::PresentMode as P;
    if let Some(m) = forced {
        m
    } else if vsync {
        P::Fifo
    } else if supported.contains(&P::Mailbox) {
        P::Mailbox
    } else if supported.contains(&P::Immediate) {
        P::Immediate
    } else {
        P::Fifo
    }
}

impl Renderer {
    /// [`Renderer::new_async`], waited for: the desktop can block on the GPU.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(window: Arc<Window>, vsync: bool) -> Result<Self, String> {
        pollster::block_on(Self::new_async(window, vsync))
    }

    /// Opens the GPU for `window`. A browser cannot block, so it awaits this.
    pub async fn new_async(window: Arc<Window>, vsync: bool) -> Result<Self, String> {
        // In a browser: WebGPU where the browser has it, else WebGL2.
        #[cfg(target_arch = "wasm32")]
        let instance = wgpu::util::new_instance_with_webgpu_detection(
            wgpu::InstanceDescriptor::new_without_display_handle_from_env(),
        )
        .await;
        #[cfg(not(target_arch = "wasm32"))]
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| e.to_string())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| format!("no suitable GPU adapter: {e}"))?;
        if flag("OSS_GFX_ADAPTERS") {
            for a in instance.enumerate_adapters(wgpu::Backends::all()).await {
                let info = a.get_info();
                log::info!(
                    "adapter: {:?} backend, {:?}, {:?}, driver {:?} {:?}, presents here: {}",
                    info.backend,
                    info.device_type,
                    info.name,
                    info.driver,
                    info.driver_info,
                    a.is_surface_supported(&surface),
                );
            }
        }
        log::info!("GPU: {:?}", adapter.get_info());
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("oss-client"),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;

        let size = window.inner_size();
        log::info!(
            "window inner size {}x{} physical, scale factor {}",
            size.width,
            size.height,
            window.scale_factor()
        );
        // A browser's window reads 0 x 0 until its first resize, about a second
        // in: the canvas's own size is drawn at from the start.
        #[cfg(target_arch = "wasm32")]
        let size = {
            let (width, height) = first_size(
                (size.width, size.height),
                canvas_size(&window),
                device.limits().max_texture_dimension_2d,
            );
            if (width, height) != (size.width, size.height) {
                log::info!("canvas size {width}x{height} physical");
            } else if width == 0 || height == 0 {
                log::debug!("no canvas size yet: drawing starts at the first resize");
            }
            winit::dpi::PhysicalSize::new(width, height)
        };
        // A window larger than the GPU's largest texture starts within it, as
        // a resize keeps it (oss-client#659).
        #[cfg(not(target_arch = "wasm32"))]
        let size = {
            let max = device.limits().max_texture_dimension_2d;
            let (width, height) = within_texture((size.width, size.height), max);
            if (width, height) != (size.width, size.height) {
                log::info!("window over the largest texture ({max}): drawing at {width}x{height}");
            }
            winit::dpi::PhysicalSize::new(width, height)
        };
        let forced_px = forced_size();
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or("surface has no formats")?;
        let forced = std::env::var("OSS_GFX_PRESENT").ok().and_then(|v| {
            let m = match v.to_ascii_lowercase().as_str() {
                "fifo" => wgpu::PresentMode::Fifo,
                "fiforelaxed" | "fifo-relaxed" => wgpu::PresentMode::FifoRelaxed,
                "mailbox" => wgpu::PresentMode::Mailbox,
                "immediate" => wgpu::PresentMode::Immediate,
                other => {
                    log::warn!("OSS_GFX_PRESENT: no present mode called {other:?}");
                    return None;
                }
            };
            if caps.present_modes.contains(&m) {
                Some(m)
            } else {
                log::warn!("OSS_GFX_PRESENT: this surface has no {m:?}");
                None
            }
        });
        let latency = std::env::var("OSS_GFX_LATENCY")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1);
        let present_mode = pick_present_mode(&caps.present_modes, vsync, forced);
        log::info!(
            "surface format {format:?}, present mode {present_mode:?} of {:?}, frame latency {latency}",
            caps.present_modes
        );
        let config = wgpu::SurfaceConfiguration {
            usage: if caps.usages.contains(wgpu::TextureUsages::COPY_SRC) {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT
            },
            format,
            width: forced_px.map_or(size.width, |(w, _)| w).max(1),
            height: forced_px.map_or(size.height, |(_, h)| h).max(1),
            present_mode,
            desired_maximum_frame_latency: latency,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sprite.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("sprite.wgsl").into()),
        });

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let sprite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprite"),
            bind_group_layouts: &[Some(&globals_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let star_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stars"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let target = [Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let vertex_attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];
        let sprite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sprite"),
            layout: Some(&sprite_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attrs,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(sprite_fs()),
                compilation_options: Default::default(),
                targets: &target,
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        // The same sprites, added to what is beneath: a glow. Colour is
        // src × alpha + dst; the target's alpha is left as it is.
        let add_target = [Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let add_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sprite-add"),
            layout: Some(&sprite_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attrs,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(sprite_fs()),
                compilation_options: Default::default(),
                targets: &add_target,
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let star_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stars"),
            layout: Some(&star_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_stars"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let vbuf_capacity = 16 * 1024;
        let vbuf = Self::make_vbuf(&device, vbuf_capacity);
        let light_gpu = lighting::LightGpu::new(
            &device,
            format,
            &globals_layout,
            &sprite_layout,
            &shader,
            sprite_fs(),
        );

        let drawn = drawn_at_start((size.width, size.height), forced_px);
        Ok(Self {
            drawn,
            surface,
            device,
            queue,
            config,
            sprite_pipeline,
            add_pipeline,
            star_pipeline,
            globals_buf,
            globals_bg,
            texture_layout,
            sampler,
            textures: Slots::default(),
            vbuf,
            vbuf_capacity,
            vertices: Vec::new(),
            batches: Vec::new(),
            present_mode,
            present_modes: caps.present_modes.clone(),
            forced_present: forced,
            capture: None,
            in_flight: InFlight::new(MAX_FRAMES_IN_FLIGHT),
            perf: Perf::from_env(),
            skip_stars: flag("OSS_GFX_NO_STARS"),
            vsync_flip: flag("OSS_GFX_VSYNC_FLIP").then_some(true),
            quad_px: 0,
            lighting: Lighting::default(),
            light_gpu,
            batch_break: false,
            look: None,
            area: AreaBudget::default(),
        })
    }

    fn make_vbuf(device: &wgpu::Device, vertices: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sprite vertices"),
            size: (vertices * std::mem::size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Surface size in physical pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// The size the surface is drawn at, in physical pixels, or 0 x 0 while
    /// it has none yet: a browser with no window or canvas size, whose
    /// surface [`Renderer::size`] gives as 1 x 1 until the first resize.
    pub fn drawn_size(&self) -> (u32, u32) {
        self.drawn
    }

    /// A window size of `size` physical pixels as the surface would be
    /// configured for it: kept within the GPU's largest texture, as
    /// [`Renderer::resize`] keeps it.
    pub fn within_limit(&self, size: (u32, u32)) -> (u32, u32) {
        within_texture(size, self.device.limits().max_texture_dimension_2d)
    }

    /// Turns vsync on or off now, by reconfiguring the surface with the
    /// present mode [`pick_present_mode`] chooses. Swapchain settings may be
    /// changed at any time between frames, so no restart is needed. Returns the
    /// mode now in use; `OSS_GFX_PRESENT`, when set, still wins.
    pub fn set_vsync(&mut self, vsync: bool) -> wgpu::PresentMode {
        let mode = pick_present_mode(&self.present_modes, vsync, self.forced_present);
        if mode != self.present_mode {
            log::info!("present mode {:?} -> {mode:?}", self.present_mode);
            self.present_mode = mode;
            self.config.present_mode = mode;
            self.surface.configure(&self.device, &self.config);
        }
        mode
    }

    /// Reconfigures the surface for a window of `width` by `height` physical
    /// pixels, kept within the GPU's largest texture ([`within_texture`]):
    /// [`Renderer::size`] and [`Renderer::drawn_size`] are then the size kept.
    /// A size with a side of 0 (a minimised window), or `OSS_GFX_SIZE`, leaves
    /// it as it was.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || forced_size().is_some() {
            return;
        }
        let max = self.device.limits().max_texture_dimension_2d;
        let (w, h) = within_texture((width, height), max);
        if (w, h) != (width, height) {
            log::debug!(
                "window {width}x{height} over the largest texture ({max}): drawing at {w}x{h}"
            );
        }
        self.config.width = w;
        self.config.height = h;
        self.drawn = (w, h);
        self.surface.configure(&self.device, &self.config);
    }

    /// Uploads an RGBA8 texture and returns its handle.
    pub fn create_texture(&mut self, width: u32, height: u32, rgba: &[u8]) -> TextureId {
        let t = self.make_texture(width, height);
        let id = self.textures.insert(t);
        self.update_texture(id, rgba);
        id
    }

    /// Drops a texture's GPU memory and frees its slot for reuse. Handles to it stop
    /// drawing anything; the arena change that freed them drops them in the same
    /// breath.
    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.free(id);
    }

    /// Replaces a texture with a new one of a different size, keeping its handle.
    pub fn recreate_texture(&mut self, id: TextureId, width: u32, height: u32, rgba: &[u8]) {
        let t = self.make_texture(width, height);
        if self.textures.replace(id, t) {
            self.update_texture(id, rgba);
        }
    }

    fn gpu(&self, id: TextureId) -> Option<&GpuTexture> {
        self.textures.get(id)
    }

    fn make_texture(&self, width: u32, height: u32) -> GpuTexture {
        log::debug!(
            "texture {width}x{height} ({} KB)",
            width * height * 4 / 1024
        );
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        GpuTexture {
            texture,
            bind_group,
            width,
            height,
        }
    }

    /// Replaces a texture's contents (same size).
    pub fn update_texture(&mut self, id: TextureId, rgba: &[u8]) {
        let Some(t) = self.gpu(id) else {
            return;
        };
        if rgba.len() != (t.width * t.height * 4) as usize {
            log::warn!("texture update with wrong size ignored");
            return;
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(t.width * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: t.width,
                height: t.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Queues a quad at physical-pixel rectangle (x, y, w, h) showing `region` of
    /// `texture`, tinted by `color` (multiplied).
    #[allow(clippy::too_many_arguments)]
    pub fn quad(
        &mut self,
        texture: TextureId,
        region: Region,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
    ) {
        let Some(t) = self.gpu(texture) else {
            return;
        };
        let (tw, th) = (t.width as f32, t.height as f32);
        let mut color = color;
        let look = self.look;
        let Some(area) = self.area.charge(x, y, w, h, look.as_ref()) else {
            return;
        };
        if let Some(l) = &look {
            color[3] *= l.alpha;
        }
        let add = look.is_some_and(|l| l.add);
        let u0 = region.x as f32 / tw;
        let v0 = region.y as f32 / th;
        let u1 = (region.x + region.w) as f32 / tw;
        let v1 = (region.y + region.h) as f32 / th;
        let [p00, p10, p01, p11] = quad_corners(x, y, w, h, look.as_ref());
        let v = |pos: [f32; 2], u: f32, vv: f32| Vertex {
            pos,
            uv: [u, vv],
            color,
        };
        let quad = [
            v(p00, u0, v0),
            v(p10, u1, v0),
            v(p01, u0, v1),
            v(p10, u1, v0),
            v(p11, u1, v1),
            v(p01, u0, v1),
        ];
        let start = self.vertices.len() as u32;
        self.vertices.extend_from_slice(&quad);
        self.quad_px += area as u64;
        match self.batches.last_mut() {
            Some(b)
                if !self.batch_break
                    && b.texture == texture
                    && b.add == add
                    && b.start + b.count == start =>
            {
                b.count += 6
            }
            _ => self.batches.push(Batch {
                texture,
                start,
                count: 6,
                add,
            }),
        }
        self.batch_break = false;
        self.lighting.observe(texture, region, x, y, w, h, color);
    }

    /// Draws the quads queued from now through `look`, or as they are with
    /// `None`. Packs set it around each API 2 shape.
    pub fn set_look(&mut self, look: Option<QuadLook>) {
        self.look = look.filter(|l| *l != QuadLook::IDENTITY);
    }

    /// Lets the quads queued from now cover at most `px` physical pixels
    /// (counting their look's scale), dropping any past it; `None` lifts the
    /// limit. While the surface is 0 or 1 pixel across, a budget draws no quad
    /// and is never spent ([`AreaBudget::for_surface`]). Returns what was left
    /// of the previous budget, and whether it dropped a quad.
    pub fn set_area_budget(&mut self, px: Option<f64>) -> (Option<f64>, bool) {
        swap_area_budget(&mut self.area, px, (self.config.width, self.config.height))
    }

    /// The world starts here: what is queued from now until [`Renderer::end_world`]
    /// is lit, and its light sources give light, within the player's `caps`.
    /// A frame that never calls this is drawn without lighting, which is every
    /// frame unless a zone's pack turns lighting on.
    pub fn begin_world(&mut self, caps: LightCaps) {
        self.batch_break = true;
        self.lighting.begin(caps, self.batches.len());
    }

    /// The world's surfaces (tiles, walls, map objects) end here. The light is
    /// drawn on what came before; what comes after (shots, ships, explosions) is
    /// drawn over it unlit, so a light never makes its own source glow. A world
    /// that never says lights everything in it.
    pub fn end_surfaces(&mut self) {
        // Outside a lit world this is nothing, so an unlit frame is batched
        // exactly as it was before lighting existed.
        if self.lighting.levels().is_none() {
            return;
        }
        self.batch_break = true;
        self.lighting.end_surfaces(self.batches.len());
    }

    /// The world ends here: what is queued after this (the HUD) is drawn as is.
    pub fn end_world(&mut self) {
        if self.lighting.levels().is_none() {
            return;
        }
        self.batch_break = true;
        self.lighting.end(self.batches.len());
    }

    /// The lighting model, for the zone's look.
    pub fn lighting(&mut self) -> &mut Lighting {
        &mut self.lighting
    }

    /// Tells lighting what `atlas` holds (see [`lighting::Sheet`]) and hands it the
    /// emissive atlas, `emissive_size` on a side, if any sheet has a mask. Frees the
    /// emissive atlas this replaces.
    pub fn set_light_sheets(
        &mut self,
        atlas: TextureId,
        atlas_size: u32,
        atlas_pixels: &[u8],
        sheets: Vec<lighting::Sheet>,
        emissive: Option<(u32, Vec<u8>)>,
    ) {
        if let Some((old, _)) = self.lighting.emissive.take() {
            self.free_texture(old);
        }
        self.lighting.emissive = emissive
            .filter(|(size, px)| *size > 0 && px.len() == (*size * *size * 4) as usize)
            .map(|(size, px)| (self.create_texture(size, size, &px), size));
        self.lighting
            .set_atlas(atlas, atlas_size, atlas_pixels, sheets);
    }

    /// Draws everything queued since the last frame, over a starfield (or black).
    pub fn render(&mut self, stars: Option<StarParams>, time: f32) -> Result<(), FrameError> {
        if let Some(on) = self.vsync_flip {
            self.set_vsync(on);
            self.vsync_flip = Some(!on);
        }
        self.perf.begin();
        // Nothing past here is worth doing while the GPU is this far behind: the
        // frame could not be shown, and building it would only add to what is
        // already waiting. See [`MAX_FRAMES_IN_FLIGHT`].
        if !self.wait_for_room() {
            log::debug!("frame dropped ({} still unfinished)", self.in_flight.len());
            self.perf.end(Stage::Wait);
            self.perf.skipped();
            self.clear_queue();
            return Err(FrameError::Skip);
        }
        self.perf.end(Stage::Wait);
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => {
                self.surface.configure(&self.device, &self.config);
                f
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                log::debug!("frame skipped (timeout/occluded)");
                self.perf.end(Stage::Acquire);
                self.perf.skipped();
                self.clear_queue();
                return Err(FrameError::Skip);
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                log::debug!("frame skipped (surface outdated/lost)");
                self.surface.configure(&self.device, &self.config);
                self.perf.end(Stage::Acquire);
                self.perf.skipped();
                self.clear_queue();
                return Err(FrameError::Skip);
            }
            other => {
                self.clear_queue();
                return Err(FrameError::Fatal(format!("surface error: {other:?}")));
            }
        };
        self.perf.end(Stage::Acquire);

        let globals = Globals {
            screen: [self.config.width as f32, self.config.height as f32],
            camera: stars.map(|s| s.camera).unwrap_or([0.0, 0.0]),
            scale: stars.map(|s| s.scale).unwrap_or(1.0),
            time,
            background: self.lighting.levels().map_or(1.0, |l| l.background),
            _pad: 0.0,
        };
        self.queue
            .write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));

        if self.vertices.len() > self.vbuf_capacity {
            self.vbuf_capacity = self.vertices.len().next_power_of_two();
            self.vbuf = Self::make_vbuf(&self.device, self.vbuf_capacity);
        }
        if !self.vertices.is_empty() {
            self.queue
                .write_buffer(&self.vbuf, 0, bytemuck::cast_slice(&self.vertices));
        }
        self.light_gpu
            .upload(&self.device, &self.queue, &self.lighting);

        self.perf.end(Stage::Write);
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let mut drawn = 0u32;
        let light_draws;
        let stars_drawn;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_bg, &[]);
            let starred = stars.is_some() && !self.skip_stars;
            if starred {
                pass.set_pipeline(&self.star_pipeline);
                pass.draw(0..3, 0..1);
            }
            // Without a lit world this frame there are no lights, and every batch
            // is drawn in one run, as it always was.
            let n = self.batches.len();
            let (surfaces_end, world_end) = self.lighting.world.map_or((n, n), |(a, s, b)| {
                let b = b.min(n);
                (s.clamp(a.min(b), b), b)
            });
            let emissive = self
                .lighting
                .emissive
                .and_then(|(id, _)| self.gpu(id))
                .map(|t| &t.bind_group);
            let mut sprites = |pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<usize>| {
                if range.is_empty() {
                    return;
                }
                pass.set_pipeline(&self.sprite_pipeline);
                pass.set_vertex_buffer(0, self.vbuf.slice(..));
                let mut adding = false;
                for b in &self.batches[range] {
                    if b.add != adding {
                        adding = b.add;
                        pass.set_pipeline(if adding {
                            &self.add_pipeline
                        } else {
                            &self.sprite_pipeline
                        });
                    }
                    if let Some(t) = self.gpu(b.texture) {
                        pass.set_bind_group(1, &t.bind_group, &[]);
                        pass.draw(b.start..b.start + b.count, 0..1);
                        drawn += 1;
                    }
                }
            };
            sprites(&mut pass, 0..surfaces_end);
            let lit = self.light_gpu.draw_lit(&mut pass, &self.lighting);
            sprites(&mut pass, surfaces_end..world_end);
            let glow = self
                .light_gpu
                .draw_emissive(&mut pass, &self.lighting, emissive);
            sprites(&mut pass, world_end..n);
            light_draws = u32::from(lit) + u32::from(glow);
            stars_drawn = starred;
        }
        let readback = self.capture.take().and_then(|path| {
            if !self.config.usage.contains(wgpu::TextureUsages::COPY_SRC) {
                log::warn!("screen capture unsupported on this surface");
                return None;
            }
            let (w, h) = (self.config.width, self.config.height);
            let row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("capture"),
                size: row as u64 * h as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                frame.texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            Some((path, buffer, row))
        });
        self.perf.end(Stage::Encode);
        let submission = self.queue.submit([encoder.finish()]);
        self.in_flight.push(submission);
        self.perf.end(Stage::Submit);
        if let Some((path, buffer, row)) = readback {
            self.save_capture(&path, &buffer, row);
            self.perf.begin();
        }
        self.queue.present(frame);
        self.perf.end(Stage::Present);
        if self.perf.on() {
            self.perf.work(FrameWork {
                vertices: self.vertices.len() as u32,
                draws: drawn + light_draws,
                pixels: FrameWork::size(self.config.width, self.config.height),
                quad_px: self.quad_px,
                stars: stars_drawn,
                lights: self.lighting.lights.len() as u32,
            });
        }
        self.clear_queue();
        Ok(())
    }

    /// Whether the GPU is far enough ahead to be handed another frame, waiting up
    /// to [`FRAME_WAIT`] for the oldest one out if it is not.
    ///
    /// This is what paces the client when the surface does not. A surface that can
    /// present paces it already -- `get_current_texture` holds the client there
    /// until the swapchain has a buffer free -- and then this never waits, because
    /// the frame it asks about finished long ago: 3 to 7 microseconds a frame,
    /// measured against a 60 ms frame. A surface that cannot present holds the
    /// client nowhere, and then this is the only thing that does.
    fn wait_for_room(&mut self) -> bool {
        let Self {
            device, in_flight, ..
        } = self;
        in_flight.room_for_another(|oldest| {
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(oldest.clone()),
                    timeout: Some(FRAME_WAIT),
                })
                .is_ok()
        })
    }

    fn save_capture(&self, path: &std::path::Path, buffer: &wgpu::Buffer, row: u32) {
        let (w, h) = (self.config.width, self.config.height);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        // Never hang the game on a capture (e.g. if the display is asleep).
        let wait = wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(2)),
        };
        if let Err(e) = self.device.poll(wait) {
            log::warn!("capture failed: {e}");
            return;
        }
        let data = match buffer.get_mapped_range(..) {
            Ok(d) => d,
            Err(e) => {
                log::warn!("capture failed: {e:?}");
                return;
            }
        };
        let bgra = matches!(
            self.config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let line = &data[y * row as usize..y * row as usize + w as usize * 4];
            for px in line.as_chunks::<4>().0 {
                let [a, b, c, _] = *px;
                rgba.extend_from_slice(&if bgra { [c, b, a, 255] } else { [a, b, c, 255] });
            }
        }
        drop(data);
        let result = std::fs::File::create(path)
            .map_err(|e| e.to_string())
            .and_then(|f| {
                let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let mut writer = enc.write_header().map_err(|e| e.to_string())?;
                writer.write_image_data(&rgba).map_err(|e| e.to_string())
            });
        match result {
            Ok(()) => log::info!("saved screenshot {}", path.display()),
            Err(e) => log::warn!("screenshot {}: {e}", path.display()),
        }
    }

    /// The frame-timing probe, for the stages measured outside this module.
    pub fn perf(&mut self) -> &mut Perf {
        &mut self.perf
    }

    fn clear_queue(&mut self) {
        self.vertices.clear();
        self.batches.clear();
        self.quad_px = 0;
        self.batch_break = false;
        self.lighting.clear_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vsync on is always `Fifo`; off is the quickest mode the surface has.
    /// `OSS_GFX_PRESENT` wins either way. This is what the settings toggle
    /// hands [`Renderer::set_vsync`] while the game runs.
    #[test]
    fn present_mode_follows_vsync() {
        use wgpu::PresentMode as P;
        let all = [P::Fifo, P::FifoRelaxed, P::Mailbox, P::Immediate];
        assert_eq!(pick_present_mode(&all, true, None), P::Fifo);
        assert_eq!(pick_present_mode(&all, false, None), P::Mailbox);
        assert_eq!(
            pick_present_mode(&[P::Fifo, P::Immediate], false, None),
            P::Immediate
        );
        assert_eq!(pick_present_mode(&[P::Fifo], false, None), P::Fifo);
        assert_eq!(
            pick_present_mode(&all, true, Some(P::Immediate)),
            P::Immediate
        );
        assert_eq!(pick_present_mode(&all, false, Some(P::Fifo)), P::Fifo);
    }

    /// The area budget drops every quad once it is spent, and lets a quad
    /// through only while it fits.
    #[test]
    fn the_area_budget_drops_quads_once_spent() {
        let mut b = AreaBudget::new(Some(250.0));
        assert_eq!(b.charge(0.0, 0.0, 10.0, 10.0, None), Some(100.0));
        assert_eq!(b.charge(5.0, 5.0, 10.0, 10.0, None), Some(100.0));
        assert!(!b.spent);
        assert_eq!(b.charge(0.0, 0.0, 10.0, 10.0, None), None, "only 50 left");
        assert!(b.spent);
        assert_eq!(
            b.charge(0.0, 0.0, 5.0, 10.0, None),
            Some(50.0),
            "a smaller one still fits"
        );
        assert_eq!(b.charge(0.0, 0.0, 1.0, 1.0, None), None);
        assert_eq!(b.left, Some(0.0));
        // Negative sizes cover nothing; with no budget anything finite is drawn.
        assert_eq!(b.charge(0.0, 0.0, -5.0, 10.0, None), Some(0.0));
        let mut none = AreaBudget::new(None);
        assert_eq!(none.charge(0.0, 0.0, 1e6, 1e6, None), Some(1e12));
        assert!(!none.spent);
    }

    /// Before the browser's first resize the surface is 1 x 1, and a budget of
    /// four times that would drop a pack's first quads and warn it that it
    /// drew too much. On a surface 0 or 1 pixel across a budget draws nothing,
    /// charges nothing and is never spent; from 2 pixels it is a budget again.
    #[test]
    fn a_budget_on_a_one_pixel_surface_draws_nothing_and_never_warns() {
        for (w, h) in [(1, 1), (0, 0), (1, 720), (1280, 1)] {
            let full = 4.0 * f64::from(w) * f64::from(h);
            let mut b = AreaBudget::for_surface(Some(full), w, h);
            assert_eq!(b.charge(0.0, 0.0, 100.0, 40.0, None), None, "{w}x{h}");
            assert_eq!(b.charge(0.0, 0.0, 0.5, 0.5, None), None, "{w}x{h}");
            assert!(!b.spent, "{w}x{h}: no warning");
            assert_eq!(b.left, Some(full), "{w}x{h}: nothing charged");
        }
        let mut b = AreaBudget::for_surface(Some(16.0), 2, 2);
        assert_eq!(b.charge(0.0, 0.0, 4.0, 4.0, None), Some(16.0));
        assert_eq!(b.charge(0.0, 0.0, 1.0, 1.0, None), None);
        assert!(b.spent, "a real surface keeps its budget");
        // As the renderer sets it, from its surface's size: a pack's frame on the
        // 1 x 1 surface reports nothing dropped, and on a real one its budget holds.
        let mut area = AreaBudget::default();
        assert_eq!(
            swap_area_budget(&mut area, Some(4.0), (1, 1)),
            (None, false)
        );
        assert_eq!(area.charge(0.0, 0.0, 100.0, 40.0, None), None);
        assert_eq!(
            swap_area_budget(&mut area, None, (1, 1)),
            (Some(4.0), false),
            "no warning"
        );
        assert_eq!(
            swap_area_budget(&mut area, Some(40.0), (1810, 1016)),
            (None, false)
        );
        assert_eq!(area.charge(0.0, 0.0, 100.0, 40.0, None), None);
        assert_eq!(
            swap_area_budget(&mut area, None, (1810, 1016)),
            (Some(40.0), true)
        );
        // No budget (the client's own drawing): drawn whatever the surface.
        let mut none = AreaBudget::for_surface(None, 1, 1);
        assert_eq!(none.charge(0.0, 0.0, 10.0, 10.0, None), Some(100.0));
        assert!(!none.idle && !none.spent);
    }

    /// A window that reads 0 across (a browser before its first resize) starts
    /// at its canvas's size, rounded and kept within the GPU's largest texture;
    /// a window with a size keeps it, and no usable canvas size changes nothing.
    #[test]
    fn the_first_size_is_the_canvas_size_while_the_window_reads_zero() {
        assert_eq!(
            first_size((0, 0), Some((1810.0, 1016.0)), 8192),
            (1810, 1016)
        );
        assert_eq!(first_size((0, 0), Some((905.4, 507.6)), 8192), (905, 508));
        assert_eq!(
            first_size((1280, 800), Some((1810.0, 1016.0)), 8192),
            (1280, 800)
        );
        assert_eq!(first_size((0, 0), None, 8192), (0, 0));
        assert_eq!(
            first_size((0, 20000), None, 8192),
            (0, 8192),
            "held to the limit"
        );
        assert_eq!(
            first_size((0, 0), Some((0.0, 1016.0)), 8192),
            (0, 0),
            "a hidden canvas"
        );
        assert_eq!(first_size((0, 0), Some((f64::NAN, 1016.0)), 8192), (0, 0));
        assert_eq!(first_size((0, 600), Some((800.0, 600.0)), 8192), (800, 600));
    }

    /// oss-client#646: the surface has a drawn size only once it has a real
    /// one; with no window or canvas size yet it is 0 x 0, though the surface
    /// itself is configured at 1 x 1.
    #[test]
    fn the_drawn_size_is_0x0_until_the_surface_has_a_real_size() {
        assert_eq!(drawn_at_start((0, 0), None), (0, 0));
        assert_eq!(drawn_at_start((0, 768), None), (0, 0));
        assert_eq!(drawn_at_start((1810, 1016), None), (1810, 1016));
        assert_eq!(drawn_at_start((0, 0), Some((640, 480))), (640, 480));
    }

    /// oss-client#646: a canvas with a side over the GPU's largest texture
    /// scales both sides by the same factor, so it starts in its own shape,
    /// not squashed until the first resize; no side is ever 0.
    #[test]
    fn the_first_size_keeps_the_canvas_shape_within_the_texture_limit() {
        let first = |w, h| first_size((0, 0), Some((w, h)), 8192);
        assert_eq!(first(20000.0, 1016.0), (8192, 416), "too wide");
        assert_eq!(first(1000.0, 16384.0), (500, 8192), "too tall");
        assert_eq!(first(16384.0, 12288.0), (8192, 6144), "both over");
        assert_eq!(first(8192.0, 4000.0), (8192, 4000), "at the limit");
        assert_eq!(first(100000.0, 1.0), (8192, 1), "never 0 across");
        // a window size is kept within it too
        assert_eq!(
            first_size((20000, 1016), None, 8192),
            (8192, 416),
            "a window too wide"
        );
    }

    /// oss-client#659: a resize past the GPU's largest texture keeps the
    /// surface within it, in the window's shape, as the first size does; a
    /// size within it, or with a side of 0, is kept as it is.
    #[test]
    fn a_resize_keeps_the_surface_within_the_texture_limit() {
        let resized = |w, h| within_texture((w, h), 8192);
        assert_eq!(resized(20000, 1016), (8192, 416), "too wide");
        assert_eq!(resized(1000, 16384), (500, 8192), "too tall");
        assert_eq!(resized(16384, 12288), (8192, 6144), "both over");
        assert_eq!(resized(8192, 8192), (8192, 8192), "at the limit");
        assert_eq!(resized(1920, 1080), (1920, 1080), "within it");
        assert_eq!(resized(100000, 1), (8192, 1), "never 0 across");
        assert_eq!(resized(0, 20000), (0, 8192), "a side of 0 stays 0");
        assert_eq!(resized(0, 600), (0, 600));
        // the same fit as the first size's
        assert_eq!(
            resized(20000, 1016),
            first_size((0, 0), Some((20000.0, 1016.0)), 8192)
        );
        // `Renderer::resize` and `Renderer::within_limit` go through it, with
        // the device's limit, and the surface and its drawn size take what it
        // gives (the renderer itself needs a GPU, so its source is read)
        let source = include_str!("mod.rs");
        let body = |f: &str| {
            let at = source.split(f).nth(1).expect(f);
            at.split("\n    }\n").next().unwrap().to_string()
        };
        let resize = body("pub fn resize(&mut self, width: u32, height: u32) {");
        assert!(resize.contains("let (w, h) = within_texture((width, height), max);"));
        assert!(resize.contains("self.device.limits().max_texture_dimension_2d"));
        for set in [
            "self.config.width = w;",
            "self.config.height = h;",
            "self.drawn = (w, h);",
        ] {
            assert!(resize.contains(set), "resize: {set}");
        }
        assert!(!resize.contains("= width") && !resize.contains("= height"));
        let limit = body("pub fn within_limit(&self, size: (u32, u32)) -> (u32, u32) {");
        assert!(
            limit.contains("within_texture(size, self.device.limits().max_texture_dimension_2d)")
        );
    }

    /// oss-client#659: a pointer over a window larger than its surface (kept
    /// within the largest texture, or `OSS_GFX_SIZE`) is scaled to the
    /// surface, which is stretched over the window.
    #[test]
    fn a_pointer_is_scaled_to_a_surface_smaller_than_its_window() {
        let (window, surface) = ((20000, 1016), within_texture((20000, 1016), 8192));
        assert_eq!(
            window_to_surface((20000.0, 1016.0), window, surface),
            (8192.0, 416.0)
        );
        assert_eq!(
            window_to_surface((10000.0, 508.0), window, surface),
            (4096.0, 208.0)
        );
        assert_eq!(
            window_to_surface((640.0, 480.0), (1280, 960), (1280, 960)),
            (640.0, 480.0),
            "the same size"
        );
        assert_eq!(window_to_surface((5.0, 7.0), (0, 0), (1, 1)), (5.0, 7.0));
    }

    /// A look's scale multiplies the area it covers; a turn does not change it.
    #[test]
    fn the_area_budget_counts_the_looks_scale() {
        let scaled = QuadLook {
            m: [3.0, 0.0, 0.0, 3.0, 50.0, 50.0],
            ..QuadLook::IDENTITY
        };
        assert_eq!(scaled.area_scale(), 9.0);
        let (s, c) = (0.5f32.sin(), 0.5f32.cos());
        let turned = QuadLook {
            m: [2.0 * c, 2.0 * s, -2.0 * s, 2.0 * c, 0.0, 0.0],
            ..QuadLook::IDENTITY
        };
        assert!((turned.area_scale() - 4.0).abs() < 1e-5);
        let mut b = AreaBudget::new(Some(1000.0));
        assert_eq!(b.charge(0.0, 0.0, 10.0, 10.0, Some(&scaled)), Some(900.0));
        assert_eq!(b.charge(0.0, 0.0, 10.0, 10.0, Some(&scaled)), None);
        assert!(b.spent);
    }

    /// A pack cannot get round the budget with sizes that are not finite: a
    /// 1e300-wide rect is an infinite f32, and infinity times a zero height is
    /// NaN, which no plain `<` comparison catches. Such a quad is never drawn,
    /// and the budget after it is unharmed.
    #[test]
    fn the_area_budget_refuses_sizes_that_are_not_finite() {
        let mut b = AreaBudget::new(Some(100.0));
        let inf = 1e300_f64 as f32;
        assert!(inf.is_infinite());
        assert_eq!(b.charge(0.0, 0.0, inf, 0.0, None), None);
        assert_eq!(b.charge(0.0, 0.0, inf, 1.0, None), None);
        assert_eq!(b.charge(0.0, 0.0, f32::NAN, 1.0, None), None);
        assert_eq!(b.charge(f32::INFINITY, 0.0, 1.0, 1.0, None), None);
        let bad = QuadLook {
            m: [f32::INFINITY, 0.0, 0.0, 0.0, 0.0, 0.0],
            ..QuadLook::IDENTITY
        };
        assert_eq!(b.charge(0.0, 0.0, 1.0, 1.0, Some(&bad)), None);
        assert!(b.spent);
        assert_eq!(b.left, Some(100.0), "nothing was charged");
        assert_eq!(b.charge(0.0, 0.0, 10.0, 10.0, None), Some(100.0));
        assert_eq!(
            b.charge(0.0, 0.0, 1.0, 1.0, None),
            None,
            "the budget still holds"
        );
        // Without a budget it is still not drawn, and nothing is marked spent.
        let mut none = AreaBudget::new(None);
        assert_eq!(none.charge(0.0, 0.0, inf, 0.0, None), None);
        assert!(!none.spent);
    }

    /// The frame that would not stop.
    ///
    /// The surface had always done the refusing, so nothing in the client did.
    /// Point it at a surface that can never present -- a CPU adapter with no
    /// desktop to present to, which is what the machine this was found on
    /// becomes when its session has no display -- and `get_current_texture`
    /// stops holding the client back. It then submitted frames at 1,000 to
    /// 3,700 a second against a renderer finishing 18 of them, and every
    /// unfinished frame kept its command buffer, its staging memory and about
    /// eight GPU handles alive: 14,342 frames outstanding and a 3 GB working
    /// set 13 seconds in, 9.7 GB by 40 s, with nothing anywhere to stop it.
    ///
    /// What follows is that rule with the GPU taken out of it: a renderer that
    /// never finishes anything is offered ten thousand frames and must be given
    /// three.
    #[test]
    fn a_gpu_that_finishes_nothing_is_never_given_more_than_the_bound() {
        let mut out = InFlight::new(MAX_FRAMES_IN_FLIGHT);
        let mut built = 0;
        for frame in 0..10_000u32 {
            if out.room_for_another(|_| false) {
                out.push(frame);
                built += 1;
            }
        }
        assert_eq!(
            built, MAX_FRAMES_IN_FLIGHT,
            "every frame after the bound must be dropped, not queued"
        );
        assert_eq!(
            out.len(),
            MAX_FRAMES_IN_FLIGHT,
            "and nothing may accumulate: this is the whole fault"
        );
    }

    /// The bound must not cost anything when the GPU is keeping up, which is
    /// every ordinary run. It is only asked about a frame once the queue is
    /// full, and the answer then is always yes.
    #[test]
    fn a_gpu_that_keeps_up_is_never_held_back() {
        let mut out = InFlight::new(MAX_FRAMES_IN_FLIGHT);
        let mut asked = 0;
        for frame in 0..1_000u32 {
            let room = out.room_for_another(|_| {
                asked += 1;
                true
            });
            assert!(room, "frame {frame} refused by a GPU that is keeping up");
            out.push(frame);
        }
        assert_eq!(
            asked,
            1_000 - MAX_FRAMES_IN_FLIGHT,
            "the GPU is only asked once there is a full queue to ask about"
        );
        assert_eq!(out.len(), MAX_FRAMES_IN_FLIGHT);
    }

    /// Falling behind is not a one-way door: a renderer that catches up is given
    /// frames again, one for one, never a backlog in a burst.
    #[test]
    fn a_gpu_that_catches_up_is_given_frames_again_one_at_a_time() {
        let mut out = InFlight::new(MAX_FRAMES_IN_FLIGHT);
        for frame in 0..MAX_FRAMES_IN_FLIGHT as u32 {
            assert!(out.room_for_another(|_| false));
            out.push(frame);
        }
        assert!(
            !out.room_for_another(|_| false),
            "full, and nothing has come back"
        );

        assert!(out.room_for_another(|_| true), "the oldest frame came back");
        out.push(99);
        assert_eq!(out.len(), MAX_FRAMES_IN_FLIGHT, "one went out, one went in");
        assert!(
            !out.room_for_another(|_| false),
            "and the next frame asks again from scratch"
        );
    }

    /// Submissions finish in order, so the oldest frame is the one that can be
    /// done and the only one worth waiting on. Waiting on a later one would say
    /// the queue is stuck while the frame in front of it had long since landed.
    #[test]
    fn the_frame_waited_on_is_the_oldest_one() {
        let mut out = InFlight::new(MAX_FRAMES_IN_FLIGHT);
        for frame in [10u32, 11, 12] {
            assert!(out.room_for_another(|_| false));
            out.push(frame);
        }
        let mut waited_on = None;
        assert!(out.room_for_another(|frame| {
            waited_on = Some(*frame);
            true
        }));
        assert_eq!(waited_on, Some(10), "the oldest frame, not the newest");
    }

    /// The reason [`TextureId`] carries a generation at all. An arena change frees
    /// every texture the old arena uploaded and the next arena's textures are handed
    /// the same slots; a handle that outlived the free must read as empty rather than
    /// as whatever took its place. Nothing on screen can show this — a stale handle
    /// that wrongly resolved would draw a plausible-looking wrong image — so it is
    /// checked here, where the slot table is free of wgpu.
    #[test]
    fn a_handle_kept_past_a_free_never_reads_the_slot_that_replaced_it() {
        let mut slots = Slots::<&str>::default();
        let ships = slots.insert("old arena's ships");
        let banner = slots.insert("old arena's banner");
        assert_eq!(slots.get(ships), Some(&"old arena's ships"));

        // The arena changes: everything it uploaded goes.
        assert!(slots.free(ships));
        assert!(slots.free(banner));
        assert_eq!(slots.get(ships), None, "freed, so it reads as empty");

        // The new arena's textures land in the same slots, newest free first.
        let new_banner = slots.insert("new arena's banner");
        let new_ships = slots.insert("new arena's ships");
        assert_eq!(new_banner.slot, banner.slot, "the slot really is reused");
        assert_eq!(new_ships.slot, ships.slot);

        // The point of the whole exercise.
        assert_eq!(slots.get(ships), None, "stale handle, reused slot");
        assert_eq!(slots.get(banner), None);
        assert_eq!(slots.get(new_ships), Some(&"new arena's ships"));
        assert_eq!(slots.get(new_banner), Some(&"new arena's banner"));
    }

    #[test]
    fn a_stale_handle_cannot_free_or_overwrite_the_slot_that_replaced_it() {
        let mut slots = Slots::<u32>::default();
        let old = slots.insert(1);
        assert!(slots.free(old));
        let new = slots.insert(2);
        assert_eq!(new.slot, old.slot);

        assert!(
            !slots.free(old),
            "a stale handle must not free the new value"
        );
        assert_eq!(slots.get(new), Some(&2), "which is still there");
        assert!(!slots.replace(old, 3), "nor overwrite it");
        assert_eq!(slots.get(new), Some(&2));

        // Double-freeing a live handle is refused too, so the slot is not queued twice.
        assert!(slots.free(new));
        assert!(!slots.free(new));
        assert_eq!(slots.free.len(), 1, "the slot is queued for reuse once");
    }

    #[test]
    fn replace_keeps_the_handle_and_an_unknown_slot_is_refused() {
        let mut slots = Slots::<u32>::default();
        let id = slots.insert(7);
        assert!(slots.replace(id, 8));
        assert_eq!(slots.get(id), Some(&8), "the handle still points at it");

        let never_filled = TextureId::for_test(99);
        assert_eq!(slots.get(never_filled), None);
        assert!(!slots.free(never_filled));
        assert!(!slots.replace(never_filled, 1));
    }
}
