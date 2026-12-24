//! Drawing the world: tiles, map objects, greens, bricks, projectiles, ships, effects.

use oss_sim::{Pos, ProjectileKind, fixed::ROTATION_UNITS, tile, toggle};

use oss_proto::objects::layer;

use super::art::{Art, anim_frame, once_frame};
use super::banner_seq::Place;
use super::sandbox::{EffectKind, Sandbox};
use crate::gfx::{Region, Renderer, TextureId};

/// Font colours (rows of `tallfont`).
#[allow(dead_code)]
pub mod color {
    pub const WHITE: u32 = 0;
    pub const GREEN: u32 = 1;
    pub const BLUE: u32 = 2;
    pub const DARK_RED: u32 = 3;
    pub const YELLOW: u32 = 4;
    pub const FUCHSIA: u32 = 5;
    pub const RED: u32 = 6;
    pub const PINK: u32 = 7;
}

/// Rows of `colors.bm2`, Continuum's UI palette. The names are nullspace's
/// `ColorType`.
pub mod ui_color {
    /// Innermost and lightest ply of a panel border.
    pub const BORDER1: u32 = 1;
    pub const BORDER2: u32 = 2;
    /// Outermost and darkest ply.
    pub const BORDER3: u32 = 3;
    /// Panel fill: Continuum's near-black green.
    pub const BACKGROUND: u32 = 16;
    /// The next tone of that green up, which the file keeps right beside the fill.
    /// nullspace has no name for it; it is used here for the row a list has picked
    /// out, where a colour of our own would be the only thing on screen that is not
    /// Continuum's.
    pub const HIGHLIGHT: u32 = 17;
}

/// What a panel is drawn in when `colors.bm2` is missing from the asset folder, so
/// a box still reads as a box. These are what Continuum's own file holds.
const FALLBACK: [[f32; 4]; 5] = [
    [0.518, 0.518, 0.518, 1.0],
    [0.420, 0.388, 0.388, 1.0],
    [0.322, 0.322, 0.322, 1.0],
    [0.039, 0.098, 0.039, 1.0],
    [0.094, 0.224, 0.063, 1.0],
];

/// Where the world is drawn this frame, once a view cap is applied.
///
/// A zone can bound how much of the map a player sees (`Misc:MaxViewWidth` and
/// `Misc:MaxViewHeight`, in game pixels), so a wide window is no advantage. The
/// world keeps the player's integer scale and is drawn in a rectangle centred
/// on the window no larger than the cap; the rest of the window is a black bar.
/// The interface is not capped: it still uses the whole window.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldRect {
    /// The world's size in game pixels: what the player sees, and what the
    /// client reports to the zone as its resolution.
    pub view: (f32, f32),
    /// The bars around the world, in physical pixels (x, y, w, h).
    pub bars: Vec<[f32; 4]>,
    /// The world itself, between the bars, in physical pixels (x, y, w, h).
    pub inside: [f32; 4],
}

impl WorldRect {
    /// [`view`](Self::view) as `GoArena`'s `x_res`/`y_res`.
    pub fn resolution(&self) -> (u16, u16) {
        (
            self.view.0.clamp(0.0, u16::MAX as f32) as u16,
            self.view.1.clamp(0.0, u16::MAX as f32) as u16,
        )
    }
}

/// The world rectangle for a window of `screen` physical pixels at integer
/// `scale`, with `cap` (game pixels; 0 on an axis is no cap on that axis).
///
/// Letterboxing rather than raising the scale: the scale is the player's
/// choice (zoom), and a larger scale would usually show less than the cap
/// allows, so two windows with the same cap would not see the same amount.
pub fn world_rect(screen: (u32, u32), scale: u32, cap: (u16, u16)) -> WorldRect {
    let scale = scale.max(1) as f32;
    let (sw, sh) = (screen.0 as f32, screen.1 as f32);
    let fit = |full: f32, cap: u16| {
        if cap == 0 {
            full
        } else {
            full.min(f32::from(cap))
        }
    };
    let view = (fit(sw / scale, cap.0), fit(sh / scale, cap.1));
    let (w, h) = (
        (view.0 * scale).round().min(sw),
        (view.1 * scale).round().min(sh),
    );
    let (x0, y0) = (((sw - w) / 2.0).floor(), ((sh - h) / 2.0).floor());
    let mut bars = Vec::new();
    if y0 > 0.0 {
        bars.push([0.0, 0.0, sw, y0]);
    }
    if y0 + h < sh {
        bars.push([0.0, y0 + h, sw, sh - y0 - h]);
    }
    if x0 > 0.0 {
        bars.push([0.0, y0, x0, h]);
    }
    if x0 + w < sw {
        bars.push([x0 + w, y0, sw - x0 - w, h]);
    }
    WorldRect {
        view,
        bars,
        inside: [x0, y0, w, h],
    }
}

/// Where a [`Canvas`] puts its quads: the renderer, or in a test build a
/// [`Recorder`] that keeps them in order, so a test can check what a frame
/// draws, and in what order, with no GPU.
pub trait Quads {
    /// Queues one textured quad, as [`Renderer::quad`].
    #[allow(clippy::too_many_arguments)]
    fn quad(
        &mut self,
        texture: TextureId,
        region: Region,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
    );

    /// The renderer behind these quads, for what takes more than quads (a
    /// texture to build, a pack's look); `None` for a [`Recorder`], which
    /// leaves those out.
    fn renderer(&mut self) -> Option<&mut Renderer>;
}

impl Quads for Renderer {
    fn quad(
        &mut self,
        texture: TextureId,
        region: Region,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
    ) {
        Renderer::quad(self, texture, region, x, y, w, h, color);
    }

    fn renderer(&mut self) -> Option<&mut Renderer> {
        Some(self)
    }
}

/// One quad a [`Recorder`] kept: its texture, the region of it, where it
/// went in physical pixels, and its colour.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recorded {
    pub texture: TextureId,
    pub region: Region,
    pub rect: [f32; 4],
    pub color: [f32; 4],
}

/// Keeps the quads drawn to it, in order, in place of a renderer.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct Recorder {
    pub quads: Vec<Recorded>,
}

#[cfg(test)]
impl Quads for Recorder {
    fn quad(
        &mut self,
        texture: TextureId,
        region: Region,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
    ) {
        self.quads.push(Recorded {
            texture,
            region,
            rect: [x, y, w, h],
            color,
        });
    }

    fn renderer(&mut self) -> Option<&mut Renderer> {
        None
    }
}

/// Maps game pixels to physical pixels for one frame.
pub struct Canvas {
    pub atlas: TextureId,
    pub white: Region,
    pub font: Region,
    /// `colors.bm2`; empty when the asset folder has no such file.
    pub colors: Region,
    pub scale: f32,
    /// Camera centre in game pixels.
    pub cam: (f32, f32),
    cam_phys: (f32, f32),
    half: (f32, f32),
    /// View size in game pixels.
    pub view_w: f32,
    pub view_h: f32,
    /// Text colours from an accessibility palette (tinting the font's white row);
    /// `None` uses the font's own coloured rows.
    pub tints: Option<[[f32; 4]; 8]>,
}

impl Canvas {
    pub fn new(
        art: &Art,
        atlas: TextureId,
        screen: (u32, u32),
        scale: u32,
        cam: (f32, f32),
    ) -> Self {
        let scale = scale.max(1) as f32;
        Self {
            atlas,
            white: art.white,
            font: art.tallfont,
            colors: art.colors,
            scale,
            cam,
            cam_phys: ((cam.0 * scale).round(), (cam.1 * scale).round()),
            half: (
                (screen.0 as f32 / 2.0).floor(),
                (screen.1 as f32 / 2.0).floor(),
            ),
            view_w: screen.0 as f32 / scale,
            view_h: screen.1 as f32 / scale,
            tints: None,
        }
    }

    /// Bounds the world this canvas draws to `rect`'s view (see [`world_rect`]).
    pub fn limit_to(&mut self, rect: &WorldRect) {
        self.view_w = self.view_w.min(rect.view.0);
        self.view_h = self.view_h.min(rect.view.1);
    }

    /// Paints `rect`'s bars black, over whatever the world drew there.
    pub fn draw_bars<Q: Quads + ?Sized>(&self, r: &mut Q, rect: &WorldRect) {
        for [x, y, w, h] in &rect.bars {
            r.quad(self.atlas, self.white, *x, *y, *w, *h, [0.0, 0.0, 0.0, 1.0]);
        }
    }

    /// Where world pixel (x, y) lands on screen, in whole physical pixels.
    ///
    /// World positions are snapped here and only here, in physical pixels, as
    /// the camera is. Rounding one to whole game pixels first would move it in
    /// steps of `scale` physical pixels while the camera moves in steps of one,
    /// so at scale 2 and above it would wobble against the map: your own ship
    /// most of all, since the camera follows it.
    fn to_screen(&self, x: f32, y: f32) -> (f32, f32) {
        (
            (x * self.scale).round() - self.cam_phys.0 + self.half.0,
            (y * self.scale).round() - self.cam_phys.1 + self.half.1,
        )
    }

    /// Screen position of the top-left of a `w`×`h` sprite centred on world
    /// pixel (x, y): the centre is snapped, then the sprite is put a whole
    /// number of physical pixels up and left of it, so it keeps the same place
    /// against its centre (an odd size included) wherever that falls.
    fn centred_to_screen(&self, w: u32, h: u32, x: f32, y: f32) -> (f32, f32) {
        let (cx, cy) = self.to_screen(x, y);
        (
            cx - (w as f32 * self.scale / 2.0).floor(),
            cy - (h as f32 * self.scale / 2.0).floor(),
        )
    }

    /// UI position (game pixels from the top-left of the screen) of world pixel (x, y).
    pub fn world_to_ui(&self, x: f32, y: f32) -> (f32, f32) {
        self.world_to(self, x, y)
    }

    /// Where world pixel (x, y), as this canvas places it, falls in `ui`'s
    /// pixels. For drawing on a canvas with a larger scale (the interface, when
    /// it is drawn larger than the world) at a place in the world.
    pub fn world_to(&self, ui: &Canvas, x: f32, y: f32) -> (f32, f32) {
        let (px, py) = self.to_screen(x, y);
        (px / ui.scale, py / ui.scale)
    }

    /// Draws `region` with its top-left at world pixel (x, y).
    pub fn world<Q: Quads + ?Sized>(&self, r: &mut Q, region: Region, x: f32, y: f32) {
        self.world_tint(r, region, x, y, [1.0; 4]);
    }

    pub fn world_tint<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        region: Region,
        x: f32,
        y: f32,
        color: [f32; 4],
    ) {
        let (px, py) = self.to_screen(x, y);
        self.quad_at(r, region, px, py, color);
    }

    /// Draws `region` at screen position (px, py), in physical pixels.
    fn quad_at<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        region: Region,
        px: f32,
        py: f32,
        color: [f32; 4],
    ) {
        if region.w == 0 {
            return;
        }
        r.quad(
            self.atlas,
            region,
            px,
            py,
            region.w as f32 * self.scale,
            region.h as f32 * self.scale,
            color,
        );
    }

    /// Draws `region` of `texture` with its top-left at world pixel (x, y).
    pub fn world_tex<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        texture: TextureId,
        region: Region,
        x: f32,
        y: f32,
    ) {
        if region.w == 0 {
            return;
        }
        let (px, py) = self.to_screen(x, y);
        r.quad(
            texture,
            region,
            px,
            py,
            region.w as f32 * self.scale,
            region.h as f32 * self.scale,
            [1.0; 4],
        );
    }

    /// Draws `region` centred on world pixel (x, y).
    pub fn world_centered<Q: Quads + ?Sized>(&self, r: &mut Q, region: Region, x: f32, y: f32) {
        self.world_centered_tint(r, region, x, y, [1.0; 4]);
    }

    /// Draws `region` centred on world pixel (x, y), tinted: a ship frame of any
    /// size (the stock 36×36, an LVZ replacement sheet's, or a non-square one),
    /// a shot or an explosion.
    pub fn world_centered_tint<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        region: Region,
        x: f32,
        y: f32,
        color: [f32; 4],
    ) {
        let (px, py) = self.centred_to_screen(region.w, region.h, x, y);
        self.quad_at(r, region, px, py, color);
    }

    /// Draws `region` at UI position (game pixels from the top-left), optionally
    /// stretched to `size` game pixels and tinted.
    pub fn ui<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        region: Region,
        x: f32,
        y: f32,
        size: Option<(f32, f32)>,
        color: [f32; 4],
    ) {
        self.ui_tex(r, self.atlas, region, x, y, size, color);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ui_tex<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        texture: TextureId,
        region: Region,
        x: f32,
        y: f32,
        size: Option<(f32, f32)>,
        color: [f32; 4],
    ) {
        if region.w == 0 {
            return;
        }
        let s = self.scale;
        let (w, h) = size.unwrap_or((region.w as f32, region.h as f32));
        r.quad(
            texture,
            region,
            (x * s).round(),
            (y * s).round(),
            (w * s).round(),
            (h * s).round(),
            color,
        );
    }

    pub fn rect<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
    ) {
        self.ui(r, self.white, x, y, Some((w, h)), color);
    }

    /// Fills a rectangle with one row of `colors.bm2`.
    pub fn color_rect<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        row: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) {
        if self.colors.w == 0 {
            let fallback = match row {
                ui_color::BORDER1 => FALLBACK[0],
                ui_color::BORDER2 => FALLBACK[1],
                ui_color::BORDER3 => FALLBACK[2],
                ui_color::HIGHLIGHT => FALLBACK[4],
                _ => FALLBACK[3],
            };
            self.rect(r, x, y, w, h, fallback);
            return;
        }
        // One texel of a row, stretched: the row is a flat colour, so this is the
        // colour. (nullspace `Colors::GetRenderable` takes the same single texel.)
        let texel = self.colors.frame(1, 1, row * self.colors.w);
        self.ui(r, texel, x, y, Some((w, h)), [1.0; 4]);
    }

    /// A panel in Continuum's own colours: its near-black green fill inside the
    /// three-ply border every box in the game wears. `x`, `y`, `w` and `h` are the
    /// inside of the panel; the border is drawn in the three pixels around it, so
    /// leave room. Ported from nullspace's `Graphics::DrawBorder`, which is where
    /// the ply order and the one-pixel steps come from.
    pub fn panel<Q: Quads + ?Sized>(&self, r: &mut Q, x: f32, y: f32, w: f32, h: f32) {
        self.color_rect(r, ui_color::BACKGROUND, x, y, w, h);
        // The first two plies are whole rectangles, one pixel apart. The third is
        // the same again but stops short of the corners, which is what rounds them.
        for (d, row) in [(1.0, ui_color::BORDER1), (2.0, ui_color::BORDER2)] {
            self.color_rect(r, row, x - d, y - d, 1.0, h + d * 2.0);
            self.color_rect(r, row, x + w + d - 1.0, y - d, 1.0, h + d * 2.0);
            self.color_rect(r, row, x - d, y - d, w + d * 2.0, 1.0);
            self.color_rect(r, row, x - d, y + h + d - 1.0, w + d * 2.0, 1.0);
        }
        let b3 = ui_color::BORDER3;
        self.color_rect(r, b3, x - 3.0, y - 1.0, 1.0, h + 2.0);
        self.color_rect(r, b3, x + w + 2.0, y - 1.0, 1.0, h + 2.0);
        self.color_rect(r, b3, x - 1.0, y - 3.0, w + 2.0, 1.0);
        self.color_rect(r, b3, x - 1.0, y + h + 2.0, w + 2.0, 1.0);
    }

    /// A one-pixel rule across a panel, as Continuum draws under a title.
    pub fn separator<Q: Quads + ?Sized>(&self, r: &mut Q, x: f32, y: f32, w: f32) {
        self.color_rect(r, ui_color::BORDER1, x, y, w, 1.0);
    }

    /// Text centred on `cx`.
    pub fn text_center<Q: Quads + ?Sized>(&self, r: &mut Q, cx: f32, y: f32, color: u32, s: &str) {
        let w = s.chars().count() as f32 * 8.0;
        self.text(r, (cx - w / 2.0).floor(), y, color, s);
    }

    /// Draws text with Continuum's 8×12 font in one of the [`color`] rows.
    pub fn text<Q: Quads + ?Sized>(&self, r: &mut Q, x: f32, y: f32, color: u32, s: &str) {
        if self.font.w == 0 {
            return;
        }
        for (i, ch) in s.chars().enumerate() {
            let c = ch as u32;
            if !(32..128).contains(&c) {
                continue;
            }
            let (row, tint) = match self.tints {
                Some(t) => (0, t[(color % 8) as usize]),
                None => (color % 8, [1.0; 4]),
            };
            let glyph = self.font.frame(8, 12, row * 96 + (c - 32));
            self.ui(r, glyph, x + i as f32 * 8.0, y, None, tint);
        }
    }

    /// Text right-aligned so it ends at `right`.
    pub fn text_right<Q: Quads + ?Sized>(
        &self,
        r: &mut Q,
        right: f32,
        y: f32,
        color: u32,
        s: &str,
    ) {
        self.text(r, right - s.chars().count() as f32 * 8.0, y, color, s);
    }
}

/// Tiles drawn in the main tile pass (animated objects and fly-under tiles are drawn
/// separately; ids above 190 have no tileset image).
fn base_layer_tile(id: u8) -> bool {
    matches!(id, 1..=169 | tile::SAFE | tile::FIRST_FLY_OVER..=tile::LAST_FLY_OVER)
}

pub fn lerp_pos(a: Pos, b: Pos, t: f32) -> (f32, f32) {
    let (ax, ay) = a.to_f32();
    let (bx, by) = b.to_f32();
    // Large jumps (respawn, warp) snap instead of sliding across the map.
    if (bx - ax).abs() > 200.0 || (by - ay).abs() > 200.0 {
        return (bx, by);
    }
    (ax + (bx - ax) * t, ay + (by - ay) * t)
}

pub fn lerp_direction(prev: u32, cur: u32, t: f32) -> u8 {
    let n = ROTATION_UNITS as i64;
    let mut d = cur as i64 - prev as i64;
    if d > n / 2 {
        d -= n;
    } else if d < -n / 2 {
        d += n;
    }
    let r = (prev as i64 + (d as f32 * t) as i64).rem_euclid(n);
    (r / 1000) as u8
}

/// The tiles a world canvas shows, with a tile to spare all round:
/// (first x, first y, last x, last y).
fn tile_span(c: &Canvas) -> (i32, i32, i32, i32) {
    (
        ((c.cam.0 - c.view_w / 2.0) / 16.0).floor() as i32 - 1,
        ((c.cam.1 - c.view_h / 2.0) / 16.0).floor() as i32 - 1,
        ((c.cam.0 + c.view_w / 2.0) / 16.0).ceil() as i32 + 1,
        ((c.cam.1 + c.view_h / 2.0) / 16.0).ceil() as i32 + 1,
    )
}

/// The map: LVZ under everything, tiles, bricks and animated map objects.
/// [`draw_world`] draws the rest over it; API 2 packs' under layer goes
/// between the two.
pub fn draw_map(s: &Sandbox, c: &Canvas, ui: &Canvas, r: &mut Renderer) {
    let a = &s.art;
    let t = s.clock;
    let world = &s.world;
    let me = s.me();

    // LVZ below everything (the starfield is drawn separately, underneath).
    for layer in [layer::BELOW_ALL, layer::AFTER_BACKGROUND] {
        s.lvz.draw(layer, c, ui, r, t, &s.screen_refs);
    }

    // --- Tiles -------------------------------------------------------------------------
    let (tx0, ty0, tx1, ty1) = tile_span(c);
    let tile_at = |x: i32, y: i32| -> u8 {
        if (-1..=1024).contains(&x) && (-1..=1024).contains(&y) {
            world.map.get(x, y)
        } else {
            0
        }
    };
    let door_frame = ((t / 0.4).fract() * 4.0) as u8 % 4;
    for ty in ty0.max(-1)..=ty1.min(1024) {
        for tx in tx0.max(-1)..=tx1.min(1024) {
            let id = tile_at(tx, ty);
            if base_layer_tile(id) {
                let shown = if (tile::FIRST_DOOR..=tile::LAST_DOOR).contains(&id) {
                    // Closed doors cycle through their group of four tiles.
                    tile::FIRST_DOOR + (id - tile::FIRST_DOOR) / 4 * 4 + door_frame
                } else {
                    id
                };
                c.world(r, a.tile(shown), (tx * 16) as f32, (ty * 16) as f32);
            }
        }
    }
    let visible = |x: i32, y: i32, margin: i32| {
        x >= tx0 - margin && x <= tx1 && y >= ty0 - margin && y <= ty1
    };

    // --- Bricks ------------------------------------------------------------------------
    let half = a.wall.frame_count(16, 16) / 2;
    for (&(x, y), b) in world.bricks() {
        if visible(x, y, 0) {
            let first = if b.freq == me.freq { half } else { 0 };
            c.world(
                r,
                anim_frame(a.wall, 16, 16, first, half, 1.0, t),
                (x * 16) as f32,
                (y * 16) as f32,
            );
        }
    }

    // --- Animated map objects ----------------------------------------------------------
    for obj in &s.objects {
        let (ox, oy) = (obj.x as i32, obj.y as i32);
        if !visible(ox, oy, 6) {
            continue;
        }
        let region = match obj.id {
            tile::ASTEROID_SMALL_1 => {
                anim_frame(a.over1, 16, 16, 0, a.over1.frame_count(16, 16), 1.5, t)
            }
            tile::ASTEROID_LARGE => {
                anim_frame(a.over2, 32, 32, 0, a.over2.frame_count(32, 32), 1.5, t)
            }
            tile::ASTEROID_SMALL_2 => {
                anim_frame(a.over3, 16, 16, 0, a.over3.frame_count(16, 16), 1.5, t)
            }
            tile::SPACE_STATION => {
                anim_frame(a.over4, 96, 96, 0, a.over4.frame_count(96, 96), 1.0, t)
            }
            tile::WORMHOLE => anim_frame(a.over5, 80, 80, 0, a.over5.frame_count(80, 80), 2.5, t),
            tile::GOAL => {
                let n = a.goal.frame_count(16, 16) / 2;
                anim_frame(a.goal, 16, 16, n, n, 0.5, t)
            }
            _ => continue,
        };
        c.world(r, region, (ox * 16) as f32, (oy * 16) as f32);
    }
}

/// Draws everything in world space over the map ([`draw_map`]): flags,
/// greens, shots, balls, ships and their names, and effects.
pub fn draw_world(s: &Sandbox, c: &Canvas, ui: &Canvas, r: &mut Renderer, alpha: f32) {
    let a = &s.art;
    let t = s.clock;
    let world = &s.world;
    let me = s.me();
    let (tx0, ty0, tx1, ty1) = tile_span(c);
    let tile_at = |x: i32, y: i32| -> u8 {
        if (-1..=1024).contains(&x) && (-1..=1024).contains(&y) {
            world.map.get(x, y)
        } else {
            0
        }
    };
    let visible = |x: i32, y: i32, margin: i32| {
        x >= tx0 - margin && x <= tx1 && y >= ty0 - margin && y <= ty1
    };

    // --- Flags (yours in the sheet's second half) -------------------------------------
    let hide_flags = super::sandbox::flags_hidden(s.spectating, s.hide_flags(), s.flags_visible());
    let flag_frames = a.flag.frame_count(16, 16) / 2;
    for f in s
        .flags
        .flags
        .iter()
        .filter(|f| f.visible(s.clock) && !hide_flags)
    {
        if !visible(f.x, f.y, 1) || flag_frames == 0 {
            continue;
        }
        let first = if f.owner == me.freq { flag_frames } else { 0 };
        let region = anim_frame(a.flag, 16, 16, first, flag_frames, 1.0, t);
        c.world(r, region, (f.x * 16) as f32, (f.y * 16) as f32);
    }

    s.lvz.draw(layer::AFTER_TILES, c, ui, r, t, &s.screen_refs);

    // --- Greens ------------------------------------------------------------------------
    let prize_frames = a.prizes.frame_count(16, 16);
    for g in world.greens() {
        if visible(g.x as i32, g.y as i32, 0) {
            c.world(
                r,
                anim_frame(a.prizes, 16, 16, 0, prize_frames, 1.0, t),
                g.x as f32 * 16.0,
                g.y as f32 * 16.0,
            );
        }
    }

    // Everything above is a surface that light falls on; shots, ships and
    // explosions below are drawn over the light, so they never glow themselves.
    r.end_surfaces();

    // --- Portal (yours) ----------------------------------------------------------------
    if let Some((p, _)) = me.portal {
        let (x, y) = p.to_f32();
        c.world_centered(
            r,
            anim_frame(a.warppnt, 16, 16, 0, a.warppnt.frame_count(16, 16), 1.0, t),
            x,
            y,
        );
    }

    // --- Projectiles -------------------------------------------------------------------
    for pr in &world.projectiles {
        let (x, y) = lerp_pos(pr.prev_pos, pr.pos, alpha);
        let lvl = pr.level.min(3) as u32;
        let region = match pr.kind {
            ProjectileKind::Bullet => anim_frame(
                a.bullets,
                5,
                5,
                lvl * 4 + if pr.bouncing { 20 } else { 0 },
                4,
                0.15,
                t,
            ),
            ProjectileKind::Burst => {
                let n = a.bullets.frame_count(5, 5);
                let first = if pr.armed { n.saturating_sub(4) } else { 16 };
                anim_frame(a.bullets, 5, 5, first, 4, 0.15, t)
            }
            ProjectileKind::Shrapnel => {
                let first = lvl.min(2) * 10 + if pr.bouncing { 30 } else { 0 };
                anim_frame(a.shrapnel, 8, 8, first, 10, 0.6, t)
            }
            ProjectileKind::Bomb => {
                let first = if pr.emp {
                    40
                } else if pr.bounces_left > 0 {
                    80
                } else {
                    0
                } + lvl * 10;
                anim_frame(a.bombs, 16, 16, first, 10, 1.0, t)
            }
            ProjectileKind::Mine => anim_frame(
                a.mines,
                16,
                16,
                lvl * 10 + if pr.emp { 40 } else { 0 },
                10,
                1.0,
                t,
            ),
            ProjectileKind::Thor => anim_frame(a.bombs, 16, 16, 120, 10, 1.0, t),
            ProjectileKind::Decoy => {
                let Some(owner) = world.ships.iter().find(|s| s.id == pr.owner) else {
                    continue;
                };
                // Decoys mirror their owner's turning.
                let rot = (2 * pr.launch_rotation as i64 - owner.rotation as i64)
                    .rem_euclid(ROTATION_UNITS as i64);
                // Level: a decoy copies the turn, not the roll.
                s.ship_frame(owner.id, owner.kind, (rot / 1000) as u8, 0)
            }
        };
        c.world_centered(r, region, x, y);
    }

    // --- Balls ---------------------------------------------------------------------------
    let ball_frames = a.powerb.frame_count(16, 16) / 3;
    if ball_frames > 0 {
        let ship_at = |pid: i16| {
            world
                .ships
                .iter()
                .find(|sh| sh.id == pid as u16 && sh.is_alive())
                .map(|sh| {
                    let (x, y) = lerp_pos(sh.prev_pos, sh.pos, alpha);
                    let radius = s.ship_radius(sh.id, sh.kind);
                    (x, y, sh.direction(), radius)
                })
        };
        for (_, (x, y), phased) in s.balls.visible(world.tick, &s.ball_rules, ship_at) {
            let first = if phased { ball_frames } else { 0 };
            let region = anim_frame(a.powerb, 16, 16, first, ball_frames, 1.0, t);
            c.world_centered(r, region, x, y);
        }
    }

    s.lvz
        .draw(layer::AFTER_WEAPONS, c, ui, r, t, &s.screen_refs);

    // --- Exhaust and trails (under ships) ------------------------------------------------
    for e in s.effects.iter().filter(|e| {
        matches!(
            e.kind,
            EffectKind::Exhaust | EffectKind::RocketExhaust | EffectKind::Trail(_)
        )
    }) {
        if let EffectKind::Trail(level) = e.kind {
            let (_, _, dur) = e.kind.params();
            if let Some(region) = trail_frame(a.trail, level, t - e.start, dur) {
                c.world_centered(r, region, e.x, e.y);
            }
            continue;
        }
        let (sheet, fw, n, dur) = match e.kind {
            EffectKind::RocketExhaust => (a.rocket, 24, a.rocket.frame_count(24, 24), 0.3),
            _ => (a.exhaust, 16, a.exhaust.frame_count(16, 16) / 2, 0.3),
        };
        let dt = t - e.start;
        if n > 0 && dt < dur {
            let i = ((dt / dur * n as f32) as u32).min(n - 1);
            c.world_centered(r, sheet.frame(fw, fw, i), e.x, e.y);
        }
    }

    // --- Ships ---------------------------------------------------------------------------
    let xradar = s.xradar();
    let mut labels = Vec::new();
    for ship in &world.ships {
        if !ship.is_alive() {
            continue;
        }
        let is_me = ship.id == me.id;
        let cloaked = ship.is_on(toggle::CLOAK);
        if cloaked && !is_me && !xradar {
            continue;
        }
        let (x, y) = lerp_pos(ship.prev_pos, ship.pos, alpha);
        let dir = lerp_direction(ship.prev_rotation, ship.rotation, alpha);
        let alpha_tint = if cloaked { 0.35 } else { 1.0 };
        let region = s.ship_frame(ship.id, ship.kind, dir, s.ship_roll(ship.id));
        if let Some(label) = s.player_label(ship.id) {
            // Continuum puts the name and bounty at the ship's lower right, in team
            // colour (yellow for your team, blue for enemies), your own ship's
            // included.
            let (lx, ly) = ship_label_anchor(region, x, y);
            let (ux, uy) = c.world_to_ui(lx, ly);
            let col = if ship.freq == me.freq {
                color::YELLOW
            } else {
                color::BLUE
            };
            let dist = (x - c.cam.0).hypot(y - c.cam.1);
            labels.push((ux, uy, col, label, ship.id as i16, dist));
        }
        c.world_centered_tint(r, region, x, y, [1.0, 1.0, 1.0, alpha_tint]);
    }

    // Not rounded to whole game pixels: the anchor is already on a whole
    // physical pixel, and rounding again would let the name wobble against its
    // ship at scale 2 and above.
    let tag_banners = s.banners.shows(Place::OverShip);
    for (ux, uy, col, label, pid, dist) in labels {
        c.text(r, ux, uy, col, &label);
        // The banner follows the tag, 2 pixels past its end, level with its
        // top; hidden with the tags (Esc+F3), as `player_label` is.
        if tag_banners {
            let end = ux + label.chars().count() as f32 * 8.0;
            s.draw_banner(c, r, Place::OverShip, pid, end + 2.0, uy, 1.0, dist);
        }
    }

    // --- Fly-under tiles (drawn over ships) ------------------------------------------------
    for ty in ty0.max(-1)..=ty1.min(1024) {
        for tx in tx0.max(-1)..=tx1.min(1024) {
            let id = tile_at(tx, ty);
            if (tile::FIRST_FLY_UNDER..=tile::LAST_FLY_UNDER).contains(&id) {
                c.world(r, a.tile(id), (tx * 16) as f32, (ty * 16) as f32);
            }
        }
    }

    // --- Effects ---------------------------------------------------------------------------
    for e in &s.effects {
        let sheet = match e.kind {
            EffectKind::BulletExplosion => a.explode0,
            EffectKind::BombExplosion => a.explode2,
            EffectKind::EmpExplosion => a.empburst,
            EffectKind::ShipExplosion => a.explode1,
            EffectKind::Warp => a.warp,
            EffectKind::Repel => a.repel,
            EffectKind::Exhaust | EffectKind::RocketExhaust | EffectKind::Trail(_) => continue,
        };
        let (fw, fh, dur) = e.kind.params();
        if let Some(region) = once_frame(sheet, fw, fh, dur, t - e.start) {
            c.world_centered(r, region, e.x, e.y);
        }
    }

    let which = super::hud::lvz_in_world(s);
    s.lvz
        .draw_only(layer::AFTER_SHIPS, which, c, ui, r, t, &s.screen_refs, None);
}

/// Where a ship's name and bounty start, in world pixels: Continuum puts them
/// at the frame's lower right, 4 pixels in from its right edge and 8 up from
/// its bottom (14 and 10 from the centre of a stock 36×36 frame).
pub fn ship_label_anchor(frame: Region, x: f32, y: f32) -> (f32, f32) {
    (
        x + frame.w as f32 / 2.0 - 4.0,
        y + frame.h as f32 / 2.0 - 8.0,
    )
}

/// The frame of a trail puff `dt` seconds into its `dur`: `trail.bm2` has a
/// row of 16-pixel frames per weapon level, played left to right. `None` once
/// the puff is over, or when the sheet is missing.
pub fn trail_frame(sheet: Region, level: u8, dt: f32, dur: f32) -> Option<Region> {
    let (cols, rows) = (sheet.w / 16, sheet.h / 16);
    if cols == 0 || rows == 0 || !(0.0..dur).contains(&dt) {
        return None;
    }
    let row = u32::from(level).min(rows - 1);
    let i = ((dt / dur * cols as f32) as u32).min(cols - 1);
    Some(sheet.frame(16, 16, row * cols + i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32) -> Region {
        Region { x: 0, y: 0, w, h }
    }

    /// A canvas at `scale` on a 1920×1080 screen, its camera at `cam`.
    fn canvas(scale: u32, cam: (f32, f32)) -> Canvas {
        Canvas::new(
            &Art::default(),
            TextureId::for_test(0),
            (1920, 1080),
            scale,
            cam,
        )
    }

    /// The stock frame keeps the old fixed offsets: 18 to the top-left,
    /// the label 14 right and 10 down.
    #[test]
    fn a_stock_ship_is_drawn_where_it_always_was() {
        let c = canvas(1, (100.0, 200.0));
        assert_eq!(
            c.centred_to_screen(36, 36, 100.0, 200.0),
            (960.0 - 18.0, 540.0 - 18.0)
        );
        assert_eq!(
            ship_label_anchor(frame(36, 36), 100.0, 200.0),
            (114.0, 210.0)
        );
    }

    /// A 96×96 frame is centred on the ship, as is a non-square one, at any
    /// scale (to within half a game pixel for an odd size).
    #[test]
    fn any_frame_is_centred_on_the_ship() {
        for scale in [1, 2, 3] {
            let c = canvas(scale, (1000.0, 2000.0));
            let s = scale as f32;
            for (w, h) in [(96, 96), (64, 96), (17, 9)] {
                let (px, py) = c.centred_to_screen(w, h, 1000.0, 2000.0);
                let centre = ((px + w as f32 * s / 2.0) / s, (py + h as f32 * s / 2.0) / s);
                assert!(
                    (centre.0 - 960.0 / s).abs() <= 0.5 && (centre.1 - 540.0 / s).abs() <= 0.5,
                    "scale {scale}, {w}x{h}: centred at {centre:?}"
                );
            }
        }
        let c = canvas(1, (1000.0, 2000.0));
        assert_eq!(
            c.centred_to_screen(96, 96, 1000.0, 2000.0),
            (960.0 - 48.0, 540.0 - 48.0)
        );
        // the label stays at the frame's lower right
        assert_eq!(
            ship_label_anchor(frame(96, 96), 1000.0, 2000.0),
            (1044.0, 2040.0)
        );
    }

    /// The camera follows your ship, so your ship has to land on the same
    /// physical pixel every frame wherever the camera's fraction of a game
    /// pixel falls: at scale 2 and above, too, where the camera moves in steps
    /// of one physical pixel. So does anything else drawn centred where the
    /// camera is.
    #[test]
    fn a_ship_under_the_camera_holds_still_on_screen() {
        for scale in [1, 2, 3] {
            for (w, h) in [(36, 36), (17, 9), (5, 5)] {
                let spots: Vec<(f32, f32)> = (0..40)
                    .map(|i| {
                        let cam = (1000.0 + i as f32 * 0.07, 2000.0 + i as f32 * 0.03);
                        canvas(scale, cam).centred_to_screen(w, h, cam.0, cam.1)
                    })
                    .collect();
                assert!(
                    spots.iter().all(|&p| p == spots[0]),
                    "scale {scale}, {w}x{h}: {spots:?}"
                );
            }
        }
    }

    /// World positions snap to whole physical pixels, not to whole game
    /// pixels: at scale 2 a ship half a game pixel along is one physical pixel
    /// along.
    #[test]
    fn the_world_snaps_in_physical_pixels() {
        let c = canvas(2, (500.0, 500.0));
        assert_eq!(c.to_screen(500.0, 500.0), (960.0, 540.0));
        assert_eq!(c.to_screen(500.5, 500.0), (961.0, 540.0));
        assert_eq!(c.to_screen(500.24, 499.76), (960.0, 540.0));
    }

    /// The shipped sheet is 160x80: ten frames a row, a row per level.
    #[test]
    fn trail_frames_follow_level_and_age() {
        let sheet = Region {
            x: 100,
            y: 200,
            w: 160,
            h: 80,
        };
        let at = |level, dt| trail_frame(sheet, level, dt, 0.4).map(|r| (r.x, r.y));
        assert_eq!(at(0, 0.0), Some((100, 200)));
        assert_eq!(at(2, 0.0), Some((100, 232)));
        assert_eq!(at(1, 0.39), Some((100 + 9 * 16, 216)), "the last frame");
        assert_eq!(
            at(9, 0.0),
            Some((100, 264)),
            "levels past the sheet use its last row"
        );
        assert_eq!(at(0, 0.4), None, "over");
        let empty = Region::default();
        assert_eq!(trail_frame(empty, 0, 0.0, 0.4), None);
    }

    /// Two windows of different shapes, same cap, same world: the wide one
    /// gets bars, the one that already fits gets none.
    #[test]
    fn the_same_cap_shows_the_same_world_in_any_window() {
        let cap = (1280, 800);
        let wide = world_rect((1920, 1080), 1, cap);
        let fits = world_rect((1280, 800), 1, cap);
        assert_eq!(wide.view, (1280.0, 800.0));
        assert_eq!(fits.view, wide.view);
        assert_eq!(wide.resolution(), (1280, 800));
        assert!(fits.bars.is_empty());
        assert_eq!(
            wide.bars,
            [
                [0.0, 0.0, 1920.0, 140.0],
                [0.0, 940.0, 1920.0, 140.0],
                [0.0, 140.0, 320.0, 800.0],
                [1600.0, 140.0, 320.0, 800.0],
            ]
        );
    }

    /// The cap is in game pixels, so it holds at any scale: at scale 2 the
    /// same world fills twice as many physical pixels.
    #[test]
    fn the_cap_is_in_game_pixels() {
        let r = world_rect((3840, 2160), 2, (1280, 800));
        assert_eq!(r.view, (1280.0, 800.0));
        assert_eq!(r.bars[2], [0.0, 280.0, 640.0, 1600.0]);
        // A window already smaller than the cap is left alone.
        let small = world_rect((1024, 768), 1, (1280, 800));
        assert_eq!(small.view, (1024.0, 768.0));
        assert!(small.bars.is_empty());
    }

    /// No cap (0) leaves the view as wide as the window, on each axis alone.
    #[test]
    fn zero_is_no_cap() {
        let r = world_rect((1920, 1080), 1, (0, 0));
        assert_eq!(r.view, (1920.0, 1080.0));
        assert!(r.bars.is_empty());
        let w = world_rect((1920, 1080), 1, (1280, 0));
        assert_eq!(w.view, (1280.0, 1080.0));
        assert_eq!(w.bars.len(), 2);
    }

    /// A world point lands on the same screen pixel whether it is read in the
    /// world's pixels or, through `world_to`, in a larger interface's: what a
    /// pack draws at a place in the world stays there when the interface is
    /// scaled up.
    #[test]
    fn world_points_stay_put_under_a_larger_interface() {
        let art = Art::default();
        let cam = (500.0, 500.0);
        let world = Canvas::new(&art, TextureId::for_test(0), (1920, 1080), 1, cam);
        let ui = Canvas::new(&art, TextureId::for_test(0), (1920, 1080), 3, cam);
        let (wx, wy) = world.world_to_ui(560.0, 470.0);
        let (ux, uy) = world.world_to(&ui, 560.0, 470.0);
        assert_eq!((ux * ui.scale, uy * ui.scale), (wx, wy));
        // Projecting with the interface's own scale would put it elsewhere.
        assert_ne!(ui.world_to_ui(560.0, 470.0), (ux, uy));
    }

    /// Limiting a canvas leaves its centre and scale alone and narrows only
    /// what it culls to.
    #[test]
    fn a_limited_canvas_keeps_its_camera() {
        let art = Art::default();
        let mut c = Canvas::new(
            &art,
            TextureId::for_test(0),
            (1920, 1080),
            1,
            (500.0, 500.0),
        );
        let before = c.world_to_ui(500.0, 500.0);
        c.limit_to(&world_rect((1920, 1080), 1, (1280, 800)));
        assert_eq!((c.view_w, c.view_h), (1280.0, 800.0));
        assert_eq!(c.world_to_ui(500.0, 500.0), before);
    }
}
