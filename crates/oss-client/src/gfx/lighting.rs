//! 2D lighting: the light shots and explosions cast on the walls round them.
//!
//! Nothing here asks the game where its bombs are. The renderer shows every
//! world quad to [`Lighting::observe`] while the world is being drawn (between
//! [`super::Renderer::begin_world`] and [`super::Renderer::end_world`]), and a
//! quad cut from a sheet that gives light (bombs, mines, bullets, thrust,
//! explosions, warp, ships...) becomes a light at its centre, coloured like the
//! sprite itself. The HUD is drawn after the world, so it is never a light and
//! never lit.
//!
//! A frame with lighting draws, in order:
//! 1. the starfield, dimmed by the background level;
//! 2. whatever was queued before the world;
//! 3. the world's **surfaces**: tiles, walls, asteroids, stations, flags and
//!    prizes, up to [`super::Renderer::end_surfaces`];
//! 4. **lit**: each light brightens the surfaces already drawn in proportion to
//!    their own colour (`src * dst + dst`), so a wall near a bomb lights up and
//!    empty black space stays black;
//! 5. the rest of the world as classic: shots, ships and explosions. They are
//!    drawn after the light, so a shot never glows and a ship is never washed
//!    out: only the wall or object it passes is lit;
//! 6. **emissive** masks (a pack's `[lighting] emissive`): pixels it marked as glowing,
//!    added on top, at the glow level;
//! 7. the HUD, as classic.
//!
//! Every step only adds light to surfaces. No pass darkens anything but the
//! background, and nothing casts a shadow. With every level at zero the frame is
//! the classic one, pass for pass: neither step 4 nor step 6 runs.
//!
//! **The player's caps.** The lighting pack sets the look ([`Look`], from its look
//! file; the client's own where it says nothing) and the player's caps
//! ([`Caps`]) scale it down: lighting by the light cap, emissive glow by the bloom
//! cap, and the light of explosions and warps by the flash cap as well. A cap
//! only multiplies, so no zone can show more than the player allows.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use super::{Region, TextureId, Vertex};

/// The most lights drawn in one frame. Past this the weakest are dropped: on a
/// software adapter each light is a few thousand pixels of fill.
pub const MAX_LIGHTS: usize = 256;

/// How much of a light's colour the lit pass adds to a surface at its centre, at
/// a level of 100%. At the client's own 60% a wall right beside a bomb is lit to
/// nearly twice its brightness; the reach is kept short, so the light marks the
/// wall a shot is passing rather than the area round it.
const LIT_GAIN: f32 = 1.6;

/// The client's own lighting level, in percent, for a zone that sets none.
pub const DEFAULT_INTENSITY: u32 = 60;
/// The client's own glow level for emissive masks, in percent.
pub const DEFAULT_BLOOM: u32 = 40;

/// The player's caps (`[lighting]` in the settings file) that lighting obeys, each the share (0 to 1) of what
/// the zone asks for that this player will take. They can only lower the look:
/// 1 is the zone's look as it asked, 0 is none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Caps {
    /// Caps the light on surfaces.
    pub light: f32,
    /// Caps the glow of emissive masks.
    pub bloom: f32,
    /// Caps the light from sudden bright things: explosions, warps and repels.
    pub flash: f32,
}

impl Default for Caps {
    fn default() -> Self {
        Self {
            light: 1.0,
            bloom: 1.0,
            flash: 1.0,
        }
    }
}

#[cfg(test)]
impl Caps {
    /// The classic look: no lighting, no glow.
    pub const CLASSIC: Caps = Caps {
        light: 0.0,
        bloom: 0.0,
        flash: 0.0,
    };
}

/// The levels one frame is drawn with, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub intensity: f32,
    pub bloom: f32,
    /// The starfield's brightness the zone asks for. The player's own cap on it is
    /// applied by the backdrop's veil, not here.
    pub background: f32,
    pub flash: f32,
}

impl Levels {
    /// The zone's look (the client's own where the zone says nothing) under the
    /// player's caps. A cap only ever multiplies, so the result is never more than
    /// the zone asked for.
    pub fn new(look: &Look, caps: Caps) -> Self {
        let pct = |v: u32| v.min(100) as f32 / 100.0;
        let cap = |c: f32| {
            if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        Self {
            intensity: pct(look.intensity.unwrap_or(DEFAULT_INTENSITY)) * cap(caps.light),
            bloom: pct(look.bloom.unwrap_or(DEFAULT_BLOOM)) * cap(caps.bloom),
            background: pct(look.background.unwrap_or(100)),
            flash: cap(caps.flash),
        }
    }

    /// Whether any light is drawn at all.
    pub fn lights(&self) -> bool {
        self.intensity > 0.0 || self.bloom > 0.0
    }
}

pub use oss_session::lighting::{Kind, Look};

/// One sheet of the atlas, as lighting sees it.
#[derive(Debug, Clone)]
pub struct Sheet {
    /// Where the sheet is in the atlas.
    pub region: Region,
    /// The light its sprites give, if any.
    pub kind: Option<Kind>,
    /// Where its emissive mask is in the emissive atlas, if it has one. Same size
    /// as `region`, pixel for pixel.
    pub emissive: Option<Region>,
}

/// One light, as the GPU reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct LightInstance {
    /// Physical pixels.
    pub center: [f32; 2],
    /// Physical pixels.
    pub radius: f32,
    pub _pad: f32,
    pub lit: [f32; 4],
}

/// A sprite's light colour: the hue of its opaque pixels with the brightest
/// channel at one, and how bright they are (0 to 1), which is what makes an
/// explosion's light fade with its last frames.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SpriteColor {
    hue: [f32; 3],
    energy: f32,
}

/// The light model and the frame's lights. Owned by the renderer.
#[derive(Default)]
pub struct Lighting {
    atlas: Option<TextureId>,
    sheets: Vec<Sheet>,
    /// Pixels of the sheets that give light, by index into `sheets`.
    pixels: HashMap<usize, Vec<u8>>,
    colors: HashMap<(u32, u32, u32, u32), SpriteColor>,
    pub(super) emissive: Option<(TextureId, u32)>,
    look: Look,
    levels: Option<Levels>,
    recording: bool,
    pub(super) lights: Vec<LightInstance>,
    pub(super) emissive_vertices: Vec<Vertex>,
    /// Batches queued before the world began, before its surfaces ended and before
    /// it ended, this frame.
    pub(super) world: Option<(usize, usize, usize)>,
    world_start: usize,
    surfaces_end: Option<usize>,
}

impl Lighting {
    /// Tells lighting what the atlas holds. `atlas_pixels` is the whole atlas, RGBA,
    /// `atlas_size` on a side; only the sheets that give light are copied out of it.
    pub(super) fn set_atlas(
        &mut self,
        atlas: TextureId,
        atlas_size: u32,
        atlas_pixels: &[u8],
        sheets: Vec<Sheet>,
    ) {
        self.pixels.clear();
        self.colors.clear();
        for (i, s) in sheets.iter().enumerate() {
            if s.kind.is_some() && s.region.w > 0 && s.region.h > 0 {
                self.pixels
                    .insert(i, copy_region(atlas_pixels, atlas_size, s.region));
            }
        }
        self.atlas = Some(atlas);
        self.sheets = sheets;
    }

    /// The lighting pack's look (from its look file); [`Look::default`] for none.
    pub fn set_look(&mut self, look: Look) {
        self.look = look;
    }

    /// The levels the last world was drawn with, `None` outside a game.
    pub fn levels(&self) -> Option<Levels> {
        self.levels
    }

    pub(super) fn begin(&mut self, caps: Caps, batches: usize) {
        let levels = Levels::new(&self.look, caps);
        self.levels = Some(levels);
        self.recording = levels.lights() && self.atlas.is_some();
        self.world_start = batches;
        self.surfaces_end = None;
    }

    /// The world's surfaces end here: what comes after is drawn over the light.
    pub(super) fn end_surfaces(&mut self, batches: usize) {
        self.surfaces_end = Some(batches);
    }

    pub(super) fn end(&mut self, batches: usize) {
        self.recording = false;
        let surfaces = self.surfaces_end.unwrap_or(batches);
        self.world = Some((self.world_start, surfaces, batches));
        if self.lights.len() > MAX_LIGHTS {
            // Keep the brightest: an explosion matters more than a puff of thrust.
            let weight = |l: &LightInstance| l.radius * l.lit[0].max(l.lit[1]).max(l.lit[2]);
            self.lights
                .sort_unstable_by(|a, b| weight(b).total_cmp(&weight(a)));
            self.lights.truncate(MAX_LIGHTS);
        }
    }

    /// Clears the frame's lights, after a frame is drawn or dropped.
    pub(super) fn clear_frame(&mut self) {
        self.lights.clear();
        self.emissive_vertices.clear();
        self.world = None;
        self.surfaces_end = None;
        self.recording = false;
        self.levels = None;
    }

    /// Looks at one quad of the world: a light if its sheet gives light, an emissive
    /// quad if its sheet has a mask. `tint` is the quad's own tint, whose alpha
    /// (a cloaked ship's) dims the light with it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe(
        &mut self,
        texture: TextureId,
        region: Region,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tint: [f32; 4],
    ) {
        if !self.recording || self.atlas != Some(texture) || region.w == 0 || region.h == 0 {
            return;
        }
        let Some(levels) = self.levels else {
            return;
        };
        let Some(i) = self.sheets.iter().position(|s| contains(s.region, region)) else {
            return;
        };
        let sheet = &self.sheets[i];
        if let (Some(e), Some((_, size))) = (sheet.emissive, self.emissive)
            && levels.bloom > 0.0
            && size > 0
        {
            let ex = e.x + (region.x - sheet.region.x);
            let ey = e.y + (region.y - sheet.region.y);
            let s = size as f32;
            let (u0, v0) = (ex as f32 / s, ey as f32 / s);
            let (u1, v1) = ((ex + region.w) as f32 / s, (ey + region.h) as f32 / s);
            let k = levels.bloom;
            let color = [tint[0] * k, tint[1] * k, tint[2] * k, tint[3]];
            let v = |px: f32, py: f32, u: f32, vv: f32| Vertex {
                pos: [px, py],
                uv: [u, vv],
                color,
            };
            self.emissive_vertices.extend_from_slice(&[
                v(x, y, u0, v0),
                v(x + w, y, u1, v0),
                v(x, y + h, u0, v1),
                v(x + w, y, u1, v0),
                v(x + w, y + h, u1, v1),
                v(x, y + h, u0, v1),
            ]);
        }
        let Some(kind) = sheet.kind else {
            return;
        };
        let sheet_region = sheet.region;
        let Some(color) = self.sprite_color(i, sheet_region, region) else {
            return;
        };
        let light = self.look.light(kind);
        let hue = self.look.kinds[kind.index()].color.unwrap_or(color.hue);
        // A cloaked ship's light fades faster than the ship does, so a glow never
        // gives away more than the sprite itself.
        let fade = match kind {
            Kind::Ships => tint[3] * tint[3],
            // Sudden bright light is a flash, under the flash cap too.
            Kind::Explode0
            | Kind::Explode1
            | Kind::Explode2
            | Kind::Empburst
            | Kind::Warp
            | Kind::Repel => tint[3] * levels.flash,
            _ => tint[3],
        };
        let strength = light.strength * color.energy.sqrt() * fade;
        if strength <= 0.0 || light.radius <= 0.0 {
            return;
        }
        let scale = w / region.w as f32;
        let radius = light.radius * scale;
        let lit = strength * levels.intensity * LIT_GAIN;
        if lit <= 0.0 {
            return;
        }
        self.lights.push(LightInstance {
            center: [x + w / 2.0, y + h / 2.0],
            radius,
            _pad: 0.0,
            lit: [hue[0] * lit, hue[1] * lit, hue[2] * lit, 0.0],
        });
    }

    fn sprite_color(
        &mut self,
        sheet: usize,
        sheet_region: Region,
        r: Region,
    ) -> Option<SpriteColor> {
        let key = (r.x, r.y, r.w, r.h);
        if let Some(c) = self.colors.get(&key) {
            return Some(*c);
        }
        let px = self.pixels.get(&sheet)?;
        let c = average_color(
            px,
            sheet_region.w,
            Region {
                x: r.x - sheet_region.x,
                y: r.y - sheet_region.y,
                w: r.w,
                h: r.h,
            },
        );
        self.colors.insert(key, c);
        Some(c)
    }
}

fn contains(outer: Region, inner: Region) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.w <= outer.x + outer.w
        && inner.y + inner.h <= outer.y + outer.h
}

/// `r` out of an RGBA image `width` wide, as its own RGBA image.
fn copy_region(pixels: &[u8], width: u32, r: Region) -> Vec<u8> {
    let mut out = Vec::with_capacity((r.w * r.h * 4) as usize);
    for y in r.y..r.y + r.h {
        let start = ((y * width + r.x) * 4) as usize;
        let end = start + (r.w * 4) as usize;
        match pixels.get(start..end) {
            Some(row) => out.extend_from_slice(row),
            None => out.resize(out.len() + (r.w * 4) as usize, 0),
        }
    }
    out
}

/// The light colour of region `r` of a sheet (RGBA, `width` wide).
fn average_color(pixels: &[u8], width: u32, r: Region) -> SpriteColor {
    let mut sum = [0f32; 3];
    let mut weight = 0f32;
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let i = ((y * width + x) * 4) as usize;
            let Some(p) = pixels.get(i..i + 4) else {
                continue;
            };
            let a = p[3] as f32 / 255.0;
            for c in 0..3 {
                sum[c] += p[c] as f32 / 255.0 * a;
            }
            weight += a;
        }
    }
    if weight <= 0.0 {
        return SpriteColor {
            hue: [0.0; 3],
            energy: 0.0,
        };
    }
    let avg = sum.map(|s| s / weight);
    let max = avg[0].max(avg[1]).max(avg[2]);
    if max <= 0.0 {
        return SpriteColor {
            hue: [0.0; 3],
            energy: 0.0,
        };
    }
    SpriteColor {
        hue: avg.map(|c| c / max),
        energy: max,
    }
}

/// The GPU side: the light pipeline and the emissive one.
pub(super) struct LightGpu {
    lit: wgpu::RenderPipeline,
    emissive: wgpu::RenderPipeline,
    instances: wgpu::Buffer,
    vertices: wgpu::Buffer,
    vertex_capacity: usize,
}

impl LightGpu {
    pub(super) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        globals_layout: &wgpu::BindGroupLayout,
        sprite_layout: &wgpu::PipelineLayout,
        sprite_shader: &wgpu::ShaderModule,
        sprite_fs: &str,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lighting.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("lighting.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lights"),
            bind_group_layouts: &[Some(globals_layout)],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];
        let keep_alpha = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        // `src * dst + dst`: light in proportion to what is there, so black stays black.
        let modulate = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Dst,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let lit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("light"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_lit"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<LightInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_light"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: modulate,
                        alpha: keep_alpha,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let vertex_attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];
        let emissive = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("emissive"),
            layout: Some(sprite_layout),
            vertex: wgpu::VertexState {
                module: sprite_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attrs,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: sprite_shader,
                entry_point: Some(sprite_fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: additive,
                        alpha: keep_alpha,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lights"),
            size: (MAX_LIGHTS * std::mem::size_of::<LightInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let vertex_capacity = 1024;
        let vertices = Self::make_vertices(device, vertex_capacity);
        Self {
            lit,
            emissive,
            instances,
            vertices,
            vertex_capacity,
        }
    }

    fn make_vertices(device: &wgpu::Device, n: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("emissive vertices"),
            size: (n * std::mem::size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Uploads the frame's lights and emissive quads, before the pass begins.
    pub(super) fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, l: &Lighting) {
        if !l.lights.is_empty() {
            let n = l.lights.len().min(MAX_LIGHTS);
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&l.lights[..n]));
        }
        if !l.emissive_vertices.is_empty() {
            if l.emissive_vertices.len() > self.vertex_capacity {
                self.vertex_capacity = l.emissive_vertices.len().next_power_of_two();
                self.vertices = Self::make_vertices(device, self.vertex_capacity);
            }
            queue.write_buffer(
                &self.vertices,
                0,
                bytemuck::cast_slice(&l.emissive_vertices),
            );
        }
    }

    /// The light on the surfaces drawn so far. Returns whether it drew.
    pub(super) fn draw_lit(&self, pass: &mut wgpu::RenderPass<'_>, l: &Lighting) -> bool {
        let n = l.lights.len().min(MAX_LIGHTS) as u32;
        if n == 0 {
            return false;
        }
        pass.set_pipeline(&self.lit);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..6, 0..n);
        true
    }

    /// The emissive masks, over the world. Returns whether it drew.
    pub(super) fn draw_emissive(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        l: &Lighting,
        bind: Option<&wgpu::BindGroup>,
    ) -> bool {
        let Some(bind) = bind else {
            return false;
        };
        if l.emissive_vertices.is_empty() {
            return false;
        }
        pass.set_pipeline(&self.emissive);
        pass.set_bind_group(1, bind, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..l.emissive_vertices.len() as u32, 0..1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(x: u32, y: u32, w: u32, h: u32) -> Region {
        Region { x, y, w, h }
    }

    /// The whole point of the cap: it only scales the zone's look down.
    #[test]
    fn a_zone_can_never_go_past_the_players_cap() {
        let caps = Caps {
            light: 0.5,
            bloom: 0.3,
            flash: 1.0,
        };
        let greedy = Look {
            intensity: Some(100),
            bloom: Some(100),
            background: Some(100),
            ..Look::default()
        };
        let l = Levels::new(&greedy, caps);
        assert_eq!((l.intensity, l.bloom), (0.5, 0.3));

        let modest = Look {
            intensity: Some(20),
            bloom: Some(0),
            background: Some(40),
            ..Look::default()
        };
        let l = Levels::new(&modest, caps);
        assert_eq!((l.intensity, l.bloom, l.background), (0.1, 0.0, 0.4));

        let hostile = Caps {
            light: f32::NAN,
            bloom: 7.0,
            flash: -1.0,
        };
        let l = Levels::new(&greedy, hostile);
        assert_eq!((l.intensity, l.bloom, l.flash), (0.0, 1.0, 0.0));
    }

    #[test]
    fn a_zone_that_says_nothing_gets_the_clients_look() {
        let l = Levels::new(&Look::default(), Caps::default());
        assert_eq!((l.intensity, l.bloom, l.background), (0.6, 0.4, 1.0));
    }

    #[test]
    fn classic_draws_no_light_whatever_the_zone_asks() {
        let greedy = Look {
            intensity: Some(100),
            bloom: Some(100),
            ..Look::default()
        };
        let l = Levels::new(&greedy, Caps::CLASSIC);
        assert!(!l.lights());
    }

    /// An explosion's light answers to the flash cap as well as the light cap; a
    /// bomb's (not a flash) to the light cap alone.
    #[test]
    fn the_flash_cap_dims_an_explosions_light_and_not_a_bombs() {
        let caps = Caps {
            flash: 0.0,
            ..Caps::default()
        };
        let mut bang = lighting_with(Some(Kind::Explode2));
        bang.begin(caps, 0);
        bang.observe(
            TextureId::for_test(0),
            region(0, 0, 2, 2),
            0.0,
            0.0,
            2.0,
            2.0,
            [1.0; 4],
        );
        bang.end(1);
        assert!(bang.lights.is_empty(), "no flash, no explosion light");
        let mut bomb = lighting_with(Some(Kind::Bombs));
        bomb.begin(caps, 0);
        bomb.observe(
            TextureId::for_test(0),
            region(0, 0, 2, 2),
            0.0,
            0.0,
            2.0,
            2.0,
            [1.0; 4],
        );
        bomb.end(1);
        assert_eq!(bomb.lights.len(), 1);
    }

    #[test]
    fn lighting_ini_is_read_and_bad_lines_are_skipped() {
        let (look, warnings) = Look::parse(
            "[lighting]\n\
             intensity = 70   ; percent\n\
             bloom = 25%\n\
             background = 150\n\
             bombs.radius = 96\n\
             bombs.color = ff8040\n\
             mines.strength = 40\n\
             ships.strength = 0\n\
             bullets.radius = 9999\n\
             lasers.radius = 10\n\
             what is this\n",
        );
        assert_eq!(look.intensity, Some(70));
        assert_eq!(look.bloom, Some(25));
        assert_eq!(look.background, None, "150 is out of range");
        let bombs = look.kinds[Kind::Bombs.index()];
        assert_eq!(bombs.radius, Some(96.0));
        assert_eq!(bombs.color, Some([1.0, 128.0 / 255.0, 64.0 / 255.0]));
        assert_eq!(look.kinds[Kind::Mines.index()].strength, Some(0.4));
        assert_eq!(look.kinds[Kind::Ships.index()].strength, Some(0.0));
        assert_eq!(look.kinds[Kind::Bullets.index()].radius, None);
        assert_eq!(warnings.len(), 4, "{warnings:?}");
    }

    /// A file from a zone is untrusted: nothing in it may panic.
    #[test]
    fn hostile_lighting_ini_does_not_panic() {
        for text in [
            "=",
            "bombs.=1",
            ".radius=1",
            "bombs.radius=NaN",
            "bombs.radius=inf",
            "bombs.color=ffééff",
            "bombs.color=fffffffff",
            "intensity=-1",
            "\u{0}\u{1}=\u{2}",
        ] {
            let _ = Look::parse(text);
        }
        let (look, _) = Look::parse("bombs.radius=NaN\nbombs.color=ffééff");
        assert_eq!(look.kinds, Look::default().kinds);
        assert_eq!(look.skipped, [1, 2]);
    }

    /// The example pack writes out the client's own look; the two must agree.
    #[test]
    fn the_example_pack_look_is_the_default() {
        let text = include_str!("../../../../examples/lighting/assets/lighting.txt");
        let (look, warnings) = Look::parse(text);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(look.intensity, Some(DEFAULT_INTENSITY));
        assert_eq!(look.bloom, Some(DEFAULT_BLOOM));
        assert_eq!(look.background, Some(100));
        for k in Kind::ALL {
            assert!(look.named(k), "{} not written out", k.name());
            assert_eq!(look.light(k), k.default_light(), "{}", k.name());
            assert_eq!(look.kinds[k.index()].color, None);
        }
    }

    #[test]
    fn every_kind_has_a_name_that_reads_back() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_name(k.name()), Some(k));
            assert_eq!(Kind::ALL[k.index()], k);
        }
    }

    #[test]
    fn a_sprites_light_takes_its_hue_and_brightness() {
        // 2x1: one half-bright orange pixel, one transparent.
        let px = [200u8, 100, 0, 255, 255, 255, 255, 0];
        let c = average_color(&px, 2, region(0, 0, 2, 1));
        assert!((c.energy - 200.0 / 255.0).abs() < 1e-4);
        assert!((c.hue[0] - 1.0).abs() < 1e-4 && (c.hue[1] - 0.5).abs() < 1e-4);
        let empty = average_color(&[0u8; 8], 2, region(0, 0, 2, 1));
        assert_eq!(empty.energy, 0.0);
    }

    fn lighting_with(kind: Option<Kind>) -> Lighting {
        let mut l = Lighting::default();
        // A 4x4 atlas, every pixel white; the sheet is its left half.
        let atlas = vec![255u8; 4 * 4 * 4];
        l.set_atlas(
            TextureId::for_test(0),
            4,
            &atlas,
            vec![Sheet {
                region: region(0, 0, 2, 4),
                kind,
                emissive: None,
            }],
        );
        l
    }

    #[test]
    fn quads_from_light_sheets_become_lights_and_others_do_not() {
        let mut l = lighting_with(Some(Kind::Bombs));
        l.begin(Caps::default(), 0);
        let tex = TextureId::for_test(0);
        // From the sheet, drawn at scale 2.
        l.observe(tex, region(0, 0, 2, 2), 10.0, 20.0, 4.0, 4.0, [1.0; 4]);
        // Outside it: the other half of the atlas.
        l.observe(tex, region(2, 0, 2, 2), 0.0, 0.0, 4.0, 4.0, [1.0; 4]);
        // Another texture altogether (an LVZ image).
        l.observe(
            TextureId::for_test(5),
            region(0, 0, 2, 2),
            0.0,
            0.0,
            4.0,
            4.0,
            [1.0; 4],
        );
        l.end(3);
        assert_eq!(l.lights.len(), 1);
        let light = l.lights[0];
        assert_eq!(light.center, [12.0, 22.0]);
        assert_eq!(light.radius, Kind::Bombs.default_light().radius * 2.0);
        assert!(light.lit[0] > 0.0);
        assert_eq!(
            l.world,
            Some((0, 3, 3)),
            "no surfaces mark: all of it is lit"
        );
    }

    /// Lights come from shots drawn after the surfaces end, and the light pass
    /// sits at that mark: the walls before it are lit, the shots after it not.
    #[test]
    fn the_light_falls_between_the_surfaces_and_the_shots() {
        let mut l = lighting_with(Some(Kind::Bombs));
        l.begin(Caps::default(), 2);
        l.end_surfaces(5);
        l.observe(
            TextureId::for_test(0),
            region(0, 0, 2, 2),
            0.0,
            0.0,
            2.0,
            2.0,
            [1.0; 4],
        );
        l.end(9);
        assert_eq!(l.world, Some((2, 5, 9)));
        assert_eq!(l.lights.len(), 1, "a shot after the mark still gives light");
        l.clear_frame();
        assert_eq!(l.world, None);
        l.begin(Caps::default(), 0);
        l.end(4);
        assert_eq!(
            l.world,
            Some((0, 4, 4)),
            "a mark from last frame is forgotten"
        );
    }

    #[test]
    fn nothing_is_observed_outside_the_world_or_in_classic() {
        let mut l = lighting_with(Some(Kind::Bombs));
        let tex = TextureId::for_test(0);
        // Before begin: the start screen, or the HUD after `end`.
        l.observe(tex, region(0, 0, 2, 2), 0.0, 0.0, 2.0, 2.0, [1.0; 4]);
        assert!(l.lights.is_empty());
        l.begin(Caps::CLASSIC, 0);
        l.observe(tex, region(0, 0, 2, 2), 0.0, 0.0, 2.0, 2.0, [1.0; 4]);
        l.end(1);
        assert!(l.lights.is_empty(), "classic draws no light");
        l.begin(Caps::default(), 1);
        l.end(1);
        l.observe(tex, region(0, 0, 2, 2), 0.0, 0.0, 2.0, 2.0, [1.0; 4]);
        assert!(
            l.lights.is_empty(),
            "the HUD, after the world, gives no light"
        );
    }

    #[test]
    fn a_cloaked_ship_glows_less_than_it_shows() {
        let mut l = lighting_with(Some(Kind::Ships));
        l.begin(Caps::default(), 0);
        let tex = TextureId::for_test(0);
        l.observe(
            tex,
            region(0, 0, 2, 2),
            0.0,
            0.0,
            2.0,
            2.0,
            [1.0, 1.0, 1.0, 1.0],
        );
        l.observe(
            tex,
            region(0, 0, 2, 2),
            0.0,
            0.0,
            2.0,
            2.0,
            [1.0, 1.0, 1.0, 0.35],
        );
        l.end(1);
        let (seen, cloaked) = (l.lights[0].lit[0], l.lights[1].lit[0]);
        assert!(cloaked < seen * 0.35, "{cloaked} vs {seen}");
    }

    #[test]
    fn too_many_lights_keeps_the_strongest() {
        let mut l = lighting_with(Some(Kind::Bombs));
        l.begin(Caps::default(), 0);
        let tex = TextureId::for_test(0);
        for i in 0..MAX_LIGHTS + 10 {
            // Drawn smaller each time, so each light is weaker than the last.
            let w = 400.0 - i as f32;
            l.observe(tex, region(0, 0, 2, 2), 0.0, 0.0, w, w, [1.0; 4]);
        }
        l.end(1);
        assert_eq!(l.lights.len(), MAX_LIGHTS);
        assert_eq!(
            l.lights[0].radius,
            Kind::Bombs.default_light().radius * 200.0
        );
    }

    #[test]
    fn an_emissive_sheet_adds_a_quad_at_the_same_place() {
        let mut l = Lighting::default();
        let atlas = vec![255u8; 4 * 4 * 4];
        l.set_atlas(
            TextureId::for_test(0),
            4,
            &atlas,
            vec![Sheet {
                region: region(2, 0, 2, 4),
                kind: None,
                emissive: Some(region(0, 0, 2, 4)),
            }],
        );
        l.emissive = Some((TextureId::for_test(1), 8));
        l.begin(Caps::default(), 0);
        l.observe(
            TextureId::for_test(0),
            region(2, 2, 2, 2),
            5.0,
            6.0,
            4.0,
            4.0,
            [1.0; 4],
        );
        l.end(1);
        assert!(
            l.lights.is_empty(),
            "a tile sheet gives no light of its own"
        );
        assert_eq!(l.emissive_vertices.len(), 6);
        let first = l.emissive_vertices[0];
        assert_eq!(first.pos, [5.0, 6.0]);
        assert_eq!(first.uv, [0.0, 2.0 / 8.0], "the same pixel in the mask");
        assert_eq!(first.color[0], 0.4, "scaled by the glow level");
    }
}
