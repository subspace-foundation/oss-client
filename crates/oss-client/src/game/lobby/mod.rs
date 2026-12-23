//! The lobby: the start-up screen, drawn in the front end's own look.
//!
//! Everything on it is something the client already knows. Zones, their
//! descriptions and their player counts come from the directory servers, and
//! their pings from the client's own pinger. The pilot's name, password, ship
//! and arena are the start-up form's fields. Each zone's cover is painted from
//! its name ([`paint::cover`]), so no zone has to send a picture. Nothing here
//! stands in for data the client does not have: there is no squad, league,
//! live match or news panel until something supplies them.
//!
//! It is laid out for a 1280 x 720 window and scaled to fit the real one,
//! centred, over a backdrop that fills it. Every picture (the backdrop, the
//! covers, the panels, the letters) is made at the size it is shown at, once
//! for each window size, and drawn as quads.
//!
//! The pointer finds things through the same [`Spots`] the classic screen
//! filled, recorded here as each thing is drawn; the keyboard is the form's, so
//! the screen works exactly as before from either.

pub mod paint;
pub mod text;

use std::collections::HashMap;

use crate::game::art::Art;
use crate::game::login::{Field, Login};
use crate::game::start_spots::{Rect, Spot, Spots};
use crate::game::view::{Canvas, color};
use crate::game::wordmark;
use crate::game::zones::{Order, ZoneBrowser};
use crate::gfx::{Region, Renderer, TextureId};

use paint::Finish;
use text::{Style, Text};

/// The layout's own size.
pub const LAYOUT: (f32, f32) = (1280.0, 720.0);

type Colour = [f32; 4];

const fn hex(rgb: u32) -> Colour {
    [
        ((rgb >> 16) & 255) as f32 / 255.0,
        ((rgb >> 8) & 255) as f32 / 255.0,
        (rgb & 255) as f32 / 255.0,
        1.0,
    ]
}

const INK: Colour = hex(0xEEF1F6);
const MUTED: Colour = hex(0xA8B1C2);
const FAINT: Colour = hex(0x7F889B);
const DIM: Colour = hex(0x5D6678);
const ACCENT: Colour = hex(0xB5B5FF);
const ACCENT_INK: Colour = hex(0x0C0C2A);
const KEY_INK: Colour = hex(0x20242B);
const GOOD: Colour = hex(0x5BD49A);
const FAIR: Colour = hex(0xF5B94A);
const POOR: Colour = hex(0xFF6B5E);
const BLACK: Colour = [0.0, 0.0, 0.0, 1.0];

fn alpha(c: Colour, a: f32) -> Colour {
    [c[0], c[1], c[2], c[3] * a]
}

/// The colour of a round trip: good, usable or poor, as the classic list
/// banded them.
fn ping_colour(ms: Option<u32>) -> Colour {
    match ms {
        None => FAINT,
        Some(ms) if ms <= 100 => GOOD,
        Some(ms) if ms <= 250 => FAIR,
        Some(_) => POOR,
    }
}

/// The ships' names, by kind.
const SHIP_NAMES: [&str; 8] = [
    "Warbird",
    "Javelin",
    "Spider",
    "Leviathan",
    "Terrier",
    "Weasel",
    "Lancaster",
    "Shark",
];

fn ship_name(ship: u8) -> &'static str {
    SHIP_NAMES
        .get(ship as usize)
        .copied()
        .unwrap_or("Spectator")
}

/// The covers on the shelf: the first three zones in the list's order.
pub const COVERS: usize = 3;
/// How many rows of "More zones" fit under the shelf.
pub const ROWS: usize = 5;

/// The rail's entries: what each says, what it does, and the key that does the
/// same.
const NAV: [(&str, Option<Spot>, &str); 7] = [
    ("Zones", Some(Spot::Field(Field::Zones)), ""),
    ("Refresh zones", Some(Spot::RefreshZones), "F3"),
    ("Practice offline", Some(Spot::Sandbox), "F5"),
    ("Settings", Some(Spot::Options), "F2"),
    ("Banner", Some(Spot::Banner), "F6"),
    // Shown as coming, as the approved design has it; it does nothing yet.
    ("Creator suite", None, ""),
    ("Quit", Some(Spot::Quit), "Esc"),
];

/// What the lobby draws from, for one frame.
pub struct View<'a> {
    pub login: &'a Login,
    pub browser: &'a ZoneBrowser,
    /// The pointer, in UI pixels (physical pixels over `scale`).
    pub cursor: Option<(f32, f32)>,
    /// Physical pixels per UI pixel: what [`Spots`] are measured in.
    pub scale: u32,
    /// Whether the form is written to `login.ini` when a zone is played: not
    /// in a browser, nor where no settings folder was found.
    pub form_kept: bool,
    /// What the front end is playing, if anything, for the credit.
    pub music: Option<crate::music::Track>,
    pub art: &'a Art,
    /// The game's own atlas and drawing helpers: the ships, the chat font for
    /// FOUNDATION under the wordmark, and a white texel.
    pub canvas: &'a Canvas,
}

/// The wordmark at the top of the rail, made for one window size.
struct Mast {
    texture: TextureId,
    width: u32,
    height: u32,
    ink: (u32, u32, u32, u32),
}

/// The lobby's pictures, made for one window size and kept for the next frame.
#[derive(Default)]
pub struct Lobby {
    built_for: (u32, u32),
    text: Option<Text>,
    backdrop: Option<(TextureId, u32, u32)>,
    mast: Option<Mast>,
    panels: HashMap<(Finish, u32, u32, u32), TextureId>,
    covers: HashMap<(String, u32, u32), TextureId>,
}

/// Where the layout sits in the window: `u` physical pixels per layout pixel,
/// from the top-left corner `(ox, oy)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub u: f32,
    pub ox: f32,
    pub oy: f32,
}

impl Frame {
    /// The layout fitted to a window `w` x `h`, centred.
    pub fn fit(w: u32, h: u32) -> Self {
        let u = (w as f32 / LAYOUT.0).min(h as f32 / LAYOUT.1).max(0.25);
        Self {
            u,
            ox: ((w as f32 - LAYOUT.0 * u) / 2.0).floor(),
            oy: ((h as f32 - LAYOUT.1 * u) / 2.0).floor(),
        }
    }

    /// A layout rectangle in physical pixels, snapped to whole pixels.
    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let x0 = (self.ox + x * self.u).round();
        let y0 = (self.oy + y * self.u).round();
        let x1 = (self.ox + (x + w) * self.u).round();
        let y1 = (self.oy + (y + h) * self.u).round();
        (x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
    }

    pub fn x(&self, x: f32) -> f32 {
        (self.ox + x * self.u).round()
    }

    pub fn y(&self, y: f32) -> f32 {
        (self.oy + y * self.u).round()
    }

    /// A layout rectangle as a pointer region, in UI pixels.
    pub fn spot_rect(&self, scale: u32, x: f32, y: f32, w: f32, h: f32) -> Rect {
        let (px, py, pw, ph) = self.rect(x, y, w, h);
        let s = scale.max(1) as f32;
        Rect::new(px / s, py / s, pw / s, ph / s)
    }
}

/// The row of "More zones" the list starts at, so the selection is in view.
/// Rows are zones after the covers.
pub fn first_row(selected: usize, zones: usize) -> usize {
    let last_start = zones.saturating_sub(ROWS).max(COVERS);
    if selected < COVERS + ROWS {
        COVERS
    } else {
        (selected + 1 - ROWS).min(last_start)
    }
}

/// What the line over the play bar says, and in what colour: what went wrong,
/// what the pointer is over, a first run's welcome, or how the zone list is
/// getting on.
pub fn message<'a>(
    login: &'a Login,
    browser: &'a ZoneBrowser,
    hint: Option<&'static str>,
) -> (&'a str, Colour) {
    match (&login.error, hint) {
        (Some(err), _) => (err.as_str(), POOR),
        // While a directory is still being waited on, how the list is getting
        // on beats what the pointer is over, so a click on Refresh is answered.
        (None, Some(hint)) if !browser.busy() => (hint, MUTED),
        (None, _) => match login.welcome() {
            Some(w) => (w, GOOD),
            None => (browser.status.as_str(), FAINT),
        },
    }
}

impl Lobby {
    pub fn new() -> Self {
        Self::default()
    }

    /// Frees everything made for the last window size.
    pub fn release(&mut self, r: &mut Renderer) {
        if let Some(t) = self.text.take() {
            t.release(r);
        }
        if let Some((t, _, _)) = self.backdrop.take() {
            r.free_texture(t);
        }
        if let Some(m) = self.mast.take() {
            r.free_texture(m.texture);
        }
        for (_, t) in self.panels.drain() {
            r.free_texture(t);
        }
        for (_, t) in self.covers.drain() {
            r.free_texture(t);
        }
        self.built_for = (0, 0);
    }

    fn prepare(&mut self, r: &mut Renderer, f: Frame) {
        let size = r.size();
        if self.built_for == size && self.text.is_some() {
            return;
        }
        self.release(r);
        self.built_for = size;
        self.text = Some(Text::new(r, f.u));
        // The backdrop is soft all over, so on a large window it is painted at
        // half size and drawn doubled.
        let half = if f.u >= 1.5 { 2 } else { 1 };
        let (bw, bh) = (size.0.div_ceil(half).max(1), size.1.div_ceil(half).max(1));
        let b = paint::backdrop(bw, bh);
        self.backdrop = Some((
            r.create_texture(b.width, b.height, &b.rgba),
            b.width,
            b.height,
        ));
        // SUBSPACE as wide as the rail's heading room: drawn once to measure it,
        // then at the size that fits.
        let target = 176.0 * f.u;
        let probe = wordmark::render(40.0 * f.u);
        let size = 40.0 * f.u * target / probe.ink.2.max(1) as f32;
        let m = wordmark::render(size);
        self.mast = Some(Mast {
            texture: r.create_texture(m.width, m.height, &m.rgba),
            width: m.width,
            height: m.height,
            ink: m.ink,
        });
    }

    /// Draws a panel over the layout rectangle, making its picture the first
    /// time that size is asked for.
    #[allow(clippy::too_many_arguments)]
    fn panel(
        &mut self,
        r: &mut Renderer,
        f: Frame,
        finish: Finish,
        rect: (f32, f32, f32, f32),
        radius: f32,
        tint: Colour,
    ) {
        let (x, y, w, h) = rect;
        let (px, py, pw, ph) = f.rect(x, y, w, h);
        self.panel_px(r, finish, (px, py, pw, ph), radius * f.u, tint);
    }

    fn panel_px(
        &mut self,
        r: &mut Renderer,
        finish: Finish,
        (px, py, pw, ph): (f32, f32, f32, f32),
        radius: f32,
        tint: Colour,
    ) {
        let (w, h) = (pw as u32, ph as u32);
        if w == 0 || h == 0 {
            return;
        }
        let key = (finish, w, h, (radius * 4.0) as u32);
        let texture = *self.panels.entry(key).or_insert_with(|| {
            let img = paint::panel(finish, w, h, radius);
            r.create_texture(img.width, img.height, &img.rgba)
        });
        r.quad(texture, whole(w, h), px, py, pw, ph, tint);
    }

    /// A zone's cover at `w` x `h` physical pixels.
    fn cover(&mut self, r: &mut Renderer, name: &str, w: u32, h: u32) -> TextureId {
        let key = (name.to_string(), w, h);
        if let Some(t) = self.covers.get(&key) {
            return *t;
        }
        // Zones come and go; a cover no longer asked for is let go once there
        // are more than a screenful of them kept.
        if self.covers.len() > 16 {
            for (_, t) in self.covers.drain() {
                r.free_texture(t);
            }
        }
        let img = paint::cover(name, w, h);
        let t = r.create_texture(img.width, img.height, &img.rgba);
        self.covers.insert(key, t);
        t
    }

    /// Draws the lobby and records where everything a pointer can use is.
    pub fn draw(&mut self, r: &mut Renderer, v: &View, spots: &mut Spots) {
        let (sw, sh) = r.size();
        let f = Frame::fit(sw, sh);
        self.prepare(r, f);
        spots.clear();
        let c = v.canvas;
        let white = c.white;
        let atlas = c.atlas;
        let scale = v.scale;
        let cursor_px = v.cursor.map(|(x, y)| (x * scale as f32, y * scale as f32));
        let over = |x: f32, y: f32, w: f32, h: f32| {
            let (px, py, pw, ph) = f.rect(x, y, w, h);
            cursor_px.is_some_and(|(mx, my)| mx >= px && mx < px + pw && my >= py && my < py + ph)
        };
        let fill = |r: &mut Renderer, x: f32, y: f32, w: f32, h: f32, colour: Colour| {
            let (px, py, pw, ph) = f.rect(x, y, w, h);
            r.quad(atlas, white, px, py, pw, ph, colour);
        };
        let login = v.login;
        let b = v.browser;
        let focus = login.focused();

        // --- The scene behind everything ------------------------------------------
        if let Some((t, bw, bh)) = self.backdrop {
            r.quad(t, whole(bw, bh), 0.0, 0.0, sw as f32, sh as f32, [1.0; 4]);
        }

        // --- The rail ---------------------------------------------------------------
        // From the window's left edge, the full height, whatever the margin.
        let rail_right = f.x(216.0);
        self.panel_px(
            r,
            Finish::Mat,
            (0.0, 0.0, rail_right, sh as f32),
            0.0,
            [1.0; 4],
        );
        if let Some(m) = &self.mast {
            let x = f.x(20.0) - m.ink.0 as f32;
            let y = f.y(30.0) - m.ink.1 as f32;
            r.quad(
                m.texture,
                whole(m.width, m.height),
                x,
                y,
                m.width as f32,
                m.height as f32,
                [1.0; 4],
            );
            // FOUNDATION under it, a line of public chat in the game's own font,
            // as the opening title types it.
            if c.font.w > 0 {
                let px = f.u.round().max(1.0);
                let word = "FOUNDATION";
                let width = word.len() as f32 * 8.0 * px;
                let left = (x + m.ink.0 as f32 + m.ink.2 as f32 / 2.0 - width / 2.0).round();
                let top = (y + m.ink.1 as f32 + m.ink.3 as f32 + 6.0 * f.u).round();
                let (row, tint) = match c.tints {
                    Some(t) => (0, t[color::BLUE as usize]),
                    None => (color::BLUE, [1.0; 4]),
                };
                for (i, ch) in word.chars().enumerate() {
                    let glyph = c.font.frame(8, 12, row * 96 + (ch as u32 - 32));
                    r.quad(
                        atlas,
                        glyph,
                        left + i as f32 * 8.0 * px,
                        top,
                        8.0 * px,
                        12.0 * px,
                        tint,
                    );
                }
            }
        }
        let Some(text) = self.text.take() else {
            return;
        };
        let t = &text;
        for (i, (label, spot, key)) in NAV.iter().enumerate() {
            let y = 108.0 + i as f32 * 42.0;
            let row = (20.0, y, 176.0, 38.0);
            let on = i == 0;
            let hovered = spot.is_some() && over(row.0, row.1, row.2, row.3);
            if on || hovered {
                self.panel(
                    r,
                    f,
                    Finish::Lit,
                    row,
                    4.0,
                    [1.0, 1.0, 1.0, if on { 1.0 } else { 0.6 }],
                );
            }
            if let Some(spot) = spot {
                spots.add(f.spot_rect(scale, row.0, row.1, row.2, row.3), *spot);
            }
            let colour = match (spot, on) {
                (None, _) => FAINT,
                (_, true) => INK,
                _ if hovered => INK,
                _ => MUTED,
            };
            let ty = f.y(y + 19.0) - t.line(Style::Body) / 2.0;
            t.draw(r, Style::Body, f.x(32.0), ty, colour, label);
            let right = f.x(184.0);
            if i == 0 {
                let n = b.zones.len().to_string();
                t.draw_right(
                    r,
                    Style::Small,
                    right,
                    f.y(y + 19.0) - t.line(Style::Small) / 2.0,
                    FAINT,
                    &n,
                );
            } else if spot.is_none() {
                let tag = "Planned";
                let w = t.width(Style::Tiny, tag);
                let (tx, ty2) = (right - w - 6.0 * f.u, f.y(y + 10.0));
                let th = t.line(Style::Tiny) + 4.0 * f.u;
                outline(
                    r,
                    atlas,
                    white,
                    (tx - 1.0, ty2 - 1.0, w + 12.0 * f.u + 2.0, th + 2.0),
                    (1.0 * f.u).round().max(1.0),
                    alpha(FAINT, 0.35),
                );
                t.draw(r, Style::Tiny, tx + 6.0 * f.u, ty2 + 2.0 * f.u, FAINT, tag);
            } else if !key.is_empty() {
                t.draw_right(
                    r,
                    Style::Tiny,
                    right,
                    f.y(y + 19.0) - t.line(Style::Tiny) / 2.0,
                    DIM,
                    key,
                );
            }
        }
        // The credit for what is playing, which switches to the other track
        // when clicked (or with F4).
        if let Some(track) = v.music {
            let row = (14.0, 610.0, 182.0, 24.0);
            spots.add(f.spot_rect(scale, row.0, row.1, row.2, row.3), Spot::Track);
            let hovered = over(row.0, row.1, row.2, row.3);
            let y = f.y(618.0);
            let title = if hovered { INK } else { MUTED };
            let w = t.draw(r, Style::Small, f.x(22.0), y, title, track.title());
            let kind = format!(", {}", track.kind());
            t.draw(r, Style::Small, f.x(22.0) + w, y, FAINT, &kind);
            t.draw_right(r, Style::Tiny, f.x(184.0), f.y(619.0), DIM, "F4");
        }
        fill(r, 20.0, 638.0, 176.0, 1.0, alpha(INK, 0.07));
        // The pilot: their ship and their name.
        if login.ship < 8 {
            let region = v.art.ship(login.ship, 0);
            let k = (f.u.round()).max(1.0);
            let (sw2, sh2) = (region.w as f32 * k, region.h as f32 * k);
            let (cx, cy) = (f.x(38.0), f.y(670.0));
            r.quad(
                atlas,
                region,
                (cx - sw2 / 2.0).round(),
                (cy - sh2 / 2.0).round(),
                sw2,
                sh2,
                [1.0; 4],
            );
        } else {
            self.panel(r, f, Finish::Lit, (20.0, 652.0, 36.0, 36.0), 4.0, [1.0; 4]);
        }
        let name = if login.name.trim().is_empty() {
            ("No name yet", FAINT)
        } else {
            (login.name.as_str(), INK)
        };
        let shown = t.fit(Style::Strong, name.0, 120.0 * f.u);
        t.draw(r, Style::Strong, f.x(68.0), f.y(652.0), name.1, &shown);
        t.draw(
            r,
            Style::Small,
            f.x(68.0),
            f.y(673.0),
            FAINT,
            ship_name(login.ship),
        );

        // --- The heading ------------------------------------------------------------
        t.draw(r, Style::Title, f.x(240.0), f.y(24.0), INK, "Zones");
        let players: u32 = b.zones.iter().map(|z| z.players).sum();
        let sub = if b.zones.is_empty() {
            b.status.clone()
        } else {
            format!(
                "{} {}, {} {} flying.",
                b.zones.len(),
                if b.zones.len() == 1 { "zone" } else { "zones" },
                group(players),
                if players == 1 { "pilot" } else { "pilots" }
            )
        };
        if !b.zones.is_empty() {
            let d = 7.0;
            fill(r, 240.0, 75.0, d, d, GOOD);
        }
        let sub_x = if b.zones.is_empty() { 240.0 } else { 253.0 };
        let sub = t.fit(Style::Small, &sub, 680.0 * f.u);
        t.draw(r, Style::Small, f.x(sub_x), f.y(70.0), MUTED, &sub);

        // --- The shelf of covers -----------------------------------------------------
        let zones_focus = focus == Field::Zones;
        spots.set_list(f.spot_rect(scale, 236.0, 90.0, 708.0, 480.0));
        for (i, z) in b.zones.iter().enumerate().take(COVERS) {
            let selected = i == b.selected;
            let x = 244.0 + i as f32 * 196.0;
            let y = if selected { 96.0 } else { 108.0 };
            let (px, py, pw, ph) = f.rect(x, y, 176.0, 232.0);
            let tex = self.cover(r, &z.name, pw as u32, ph as u32);
            r.quad(tex, whole(pw as u32, ph as u32), px, py, pw, ph, [1.0; 4]);
            spots.add(f.spot_rect(scale, x, y, 176.0, 232.0), Spot::Zone(i));
            let hovered = over(x, y, 176.0, 232.0);
            if selected {
                let a = if zones_focus { 0.95 } else { 0.6 };
                let o = f.rect(x - 4.0, y - 4.0, 184.0, 240.0);
                outline(
                    r,
                    atlas,
                    white,
                    o,
                    (2.0 * f.u).round().max(1.0),
                    alpha(ACCENT, a),
                );
            } else if hovered {
                let o = f.rect(x - 3.0, y - 3.0, 182.0, 238.0);
                outline(
                    r,
                    atlas,
                    white,
                    o,
                    (1.0 * f.u).round().max(1.0),
                    alpha(ACCENT, 0.4),
                );
            }
            // The name, in capitals, two lines at most, with a coloured drop.
            let title = z.name.to_uppercase();
            let lines = t.wrap(Style::Cover, &title, 148.0 * f.u, 2);
            let lh = t.line(Style::Cover) * 0.86;
            for (n, line) in lines.iter().enumerate() {
                let (lx, ly) = (f.x(x + 14.0), f.y(y + 14.0) + n as f32 * lh);
                t.draw(
                    r,
                    Style::Cover,
                    lx + 1.0 * f.u,
                    ly + 1.0 * f.u,
                    alpha(BLACK, 0.6),
                    line,
                );
                t.draw(r, Style::Cover, lx, ly, INK, line);
            }
            // The description, from the foot up.
            let tag = t.wrap(Style::Tag, &z.description, 148.0 * f.u, 3);
            let th = t.line(Style::Tag);
            let bottom = f.y(y + 232.0 - 34.0);
            for (n, line) in tag.iter().enumerate() {
                let ly = bottom - (tag.len() - n) as f32 * th;
                t.draw(
                    r,
                    Style::Tag,
                    f.x(x + 14.0) + 1.0,
                    ly + 1.0,
                    alpha(BLACK, 0.8),
                    line,
                );
                t.draw(r, Style::Tag, f.x(x + 14.0), ly, hex(0xE9EEF4), line);
            }
            // The foot: players and ping.
            fill(r, x, y + 204.0, 176.0, 28.0, alpha(hex(0x06070B), 0.82));
            fill(r, x, y + 204.0, 176.0, 1.0, alpha(INK, 0.06));
            let fy = f.y(y + 218.0) - t.line(Style::Small) / 2.0;
            let pw2 = t.draw(
                r,
                Style::Strong,
                f.x(x + 10.0),
                fy - 1.0,
                INK,
                &z.players.to_string(),
            );
            t.draw(
                r,
                Style::Small,
                f.x(x + 10.0) + pw2 + 4.0 * f.u,
                fy,
                hex(0xC9D1DD),
                "flying",
            );
            match z.ping_ms {
                Some(ms) => {
                    bars(r, atlas, white, f, x + 158.0, y + 223.0, ms);
                    t.draw_right(
                        r,
                        Style::Small,
                        f.x(x + 150.0),
                        fy,
                        INK,
                        &format!("{ms} ms"),
                    );
                }
                None => t.draw_right(r, Style::Small, f.x(x + 166.0), fy, FAINT, "pinging"),
            }
        }
        // The next zone, half showing past the edge of the shelf.
        if let Some(z) = b.zones.get(COVERS) {
            let (px, py, pw, ph) = f.rect(832.0, 108.0, 176.0, 232.0);
            let tex = self.cover(r, &z.name, pw as u32, ph as u32);
            let (_, _, show, _) = f.rect(832.0, 108.0, 96.0, 232.0);
            let region = Region {
                x: 0,
                y: 0,
                w: show as u32,
                h: ph as u32,
            };
            r.quad(tex, region, px, py, show, ph, [1.0, 1.0, 1.0, 0.55]);
            spots.add(
                f.spot_rect(scale, 832.0, 108.0, 96.0, 232.0),
                Spot::Zone(COVERS),
            );
        }
        if b.zones.is_empty() {
            let msg = if b.busy() {
                "Asking the directory servers for zones\u{2026}"
            } else {
                "No zones listed. Type a zone's address under Pilot, or press F3 to ask again."
            };
            let msg = t.fit(Style::Body, msg, 680.0 * f.u);
            t.draw(r, Style::Body, f.x(244.0), f.y(200.0), MUTED, &msg);
        }
        // The ledge the covers stand on.
        fill(r, 230.0, 340.0, 726.0, 10.0, alpha(hex(0x0B0E14), 0.95));
        fill(r, 230.0, 340.0, 726.0, 2.0, alpha(hex(0x96AFCD), 0.3));

        // --- More zones --------------------------------------------------------------
        let hw = t.draw(r, Style::Heading, f.x(240.0), f.y(378.0), INK, "More zones");
        let mut tx = f.x(240.0) + hw + 18.0 * f.u;
        let tab_y = f.y(383.0);
        for order in Order::ALL {
            let label = order.label();
            let w = t.width(Style::Body, label);
            let on = b.order() == order;
            let (ux, uy) = (tx / scale.max(1) as f32, tab_y / scale.max(1) as f32);
            let rect = Rect::new(
                ux - 4.0 * f.u / scale as f32,
                uy - 4.0 * f.u / scale as f32,
                (w + 8.0 * f.u) / scale as f32,
                (t.line(Style::Body) + 8.0 * f.u) / scale as f32,
            );
            spots.add(rect, Spot::Order(order));
            let hovered = v.cursor.is_some_and(|(mx, my)| rect.holds(mx, my));
            t.draw(
                r,
                Style::Body,
                tx,
                tab_y,
                if on || hovered { INK } else { FAINT },
                label,
            );
            if on {
                let uy2 = tab_y + t.line(Style::Body) + 2.0 * f.u;
                r.quad(
                    atlas,
                    white,
                    tx,
                    uy2.round(),
                    w,
                    (2.0 * f.u).round().max(1.0),
                    ACCENT,
                );
            }
            tx += w + 14.0 * f.u;
        }
        let first = first_row(b.selected, b.zones.len());
        for (n, (i, z)) in b
            .zones
            .iter()
            .enumerate()
            .skip(first)
            .take(ROWS)
            .enumerate()
        {
            let y = 412.0 + n as f32 * 31.0;
            fill(r, 240.0, y, 700.0, 1.0, alpha(INK, 0.07));
            let selected = i == b.selected;
            let hovered = over(240.0, y + 1.0, 700.0, 30.0);
            if selected {
                self.panel(
                    r,
                    f,
                    Finish::Lit,
                    (240.0, y + 1.0, 700.0, 30.0),
                    0.0,
                    [1.0, 1.0, 1.0, if zones_focus { 1.0 } else { 0.6 }],
                );
                fill(
                    r,
                    240.0,
                    y + 1.0,
                    2.0,
                    30.0,
                    alpha(ACCENT, if zones_focus { 1.0 } else { 0.6 }),
                );
            } else if hovered {
                self.panel(
                    r,
                    f,
                    Finish::Lit,
                    (240.0, y + 1.0, 700.0, 30.0),
                    0.0,
                    [1.0, 1.0, 1.0, 0.4],
                );
            }
            spots.add(
                f.spot_rect(scale, 240.0, y + 1.0, 700.0, 30.0),
                Spot::Zone(i),
            );
            let ty = f.y(y + 16.0) - t.line(Style::Body) / 2.0;
            let name = t.fit(Style::Strong, &z.name, 150.0 * f.u);
            t.draw(r, Style::Strong, f.x(250.0), ty, INK, &name);
            let desc = t.fit(Style::Body, &z.description, 420.0 * f.u);
            t.draw(r, Style::Body, f.x(412.0), ty, FAINT, &desc);
            t.draw_right(r, Style::Body, f.x(872.0), ty, INK, &z.players.to_string());
            let ping = z
                .ping_ms
                .map_or_else(|| "\u{2013}".to_string(), |ms| format!("{ms} ms"));
            t.draw_right(
                r,
                Style::Body,
                f.x(936.0),
                ty,
                ping_colour(z.ping_ms),
                &ping,
            );
        }

        // --- The line over the play bar -------------------------------------------------
        let hint = v
            .cursor
            .and_then(|(mx, my)| spots.at(mx, my))
            .map(Spot::hint);
        let (said, colour) = message(login, b, hint);
        let lines = t.wrap(Style::Small, said, 690.0 * f.u, 2);
        let lh = t.line(Style::Small);
        for (n, line) in lines.iter().enumerate() {
            let y = f.y(632.0) - (lines.len() - n) as f32 * lh;
            t.draw(r, Style::Small, f.x(242.0), y, colour, line);
        }

        // --- The play bar ----------------------------------------------------------------
        self.panel(
            r,
            f,
            Finish::Mat,
            (240.0, 638.0, 700.0, 62.0),
            6.0,
            [1.0; 4],
        );
        let picked = b.zones.iter().find(|z| z.address == login.server);
        // A cold install with no name yet: Fly takes off offline, and the bar
        // says so rather than naming a zone it will not go to.
        let offline = login.welcome().is_some();
        let (zone, meta) = match picked {
            _ if offline => (
                "Practice offline".to_string(),
                "Type a name to play a zone".to_string(),
            ),
            // Only the list's suggestion: Fly asks for a pick rather than
            // going there.
            Some(z) if login.zone_unchosen() => {
                (z.name.clone(), "Suggested: pick a zone to play".to_string())
            }
            Some(z) => (
                z.name.clone(),
                format!(
                    "{} flying \u{b7} {}",
                    z.players,
                    z.ping_ms
                        .map_or_else(|| "pinging".to_string(), |ms| format!("{ms} ms"))
                ),
            ),
            None if login.server.trim().is_empty() => ("No zone chosen".to_string(), String::new()),
            None => (login.server.clone(), "Typed in".to_string()),
        };
        let zone = t.fit(Style::Zone, &zone, 250.0 * f.u);
        t.draw(r, Style::Zone, f.x(256.0), f.y(650.0), INK, &zone);
        t.draw(r, Style::Small, f.x(256.0), f.y(675.0), FAINT, &meta);
        // Arena and ship: each takes the focus, as its field does.
        let arena = if login.arena.trim().is_empty() {
            "any".to_string()
        } else {
            login.arena.clone()
        };
        let pick = |lobby: &mut Self,
                    r: &mut Renderer,
                    spots: &mut Spots,
                    x: f32,
                    w: f32,
                    label: &str,
                    value: &str,
                    field: Field| {
            let rect = (x, 649.0, w, 40.0);
            lobby.panel(r, f, Finish::Well, rect, 4.0, [1.0; 4]);
            if focus == field || over(rect.0, rect.1, rect.2, rect.3) {
                let o = f.rect(rect.0, rect.1, rect.2, rect.3);
                outline(
                    r,
                    atlas,
                    white,
                    o,
                    1.0f32.max(f.u.round()),
                    alpha(ACCENT, if focus == field { 0.8 } else { 0.35 }),
                );
            }
            spots.add(
                f.spot_rect(scale, rect.0, rect.1, rect.2, rect.3),
                Spot::Field(field),
            );
            let ty = f.y(669.0) - t.line(Style::Strong) / 2.0;
            let lw = t.draw(r, Style::Small, f.x(x + 12.0), ty + 1.0, MUTED, label);
            let room = (w - 24.0) * f.u - lw - 8.0 * f.u;
            let value = t.fit(Style::Strong, value, room);
            t.draw(
                r,
                Style::Strong,
                f.x(x + 12.0) + lw + 8.0 * f.u,
                ty,
                INK,
                &value,
            );
        };
        pick(self, r, spots, 520.0, 118.0, "Arena", &arena, Field::Arena);
        pick(
            self,
            r,
            spots,
            644.0,
            112.0,
            "",
            ship_name(login.ship),
            Field::Ship,
        );
        // Fly.
        let fly = (764.0, 645.0, 166.0, 48.0);
        let lit = over(fly.0, fly.1, fly.2, fly.3);
        self.panel(
            r,
            f,
            Finish::Accent,
            fly,
            5.0,
            if lit {
                [1.06, 1.06, 1.06, 1.0]
            } else {
                [1.0; 4]
            },
        );
        spots.add(f.spot_rect(scale, fly.0, fly.1, fly.2, fly.3), Spot::Play);
        let fy = f.y(669.0) - t.line(Style::Fly) / 2.0;
        t.draw(r, Style::Fly, f.x(788.0), fy, ACCENT_INK, "FLY");
        let kw = t.width(Style::Tiny, "Enter");
        let kx = f.x(918.0) - kw - 12.0 * f.u;
        let kh = t.line(Style::Tiny) + 6.0 * f.u;
        let ky = f.y(669.0) - kh / 2.0;
        self.panel_px(
            r,
            Finish::Key,
            (kx, ky.round(), (kw + 12.0 * f.u).round(), kh.round()),
            3.0 * f.u,
            [1.0; 4],
        );
        t.draw(
            r,
            Style::Tiny,
            kx + 6.0 * f.u,
            ky + 3.0 * f.u,
            KEY_INK,
            "Enter",
        );

        // --- The pilot -------------------------------------------------------------------
        self.panel(
            r,
            f,
            Finish::Mat,
            (956.0, 20.0, 304.0, 680.0),
            6.0,
            [1.0; 4],
        );
        t.draw(r, Style::Heading, f.x(974.0), f.y(38.0), INK, "Pilot");
        t.draw(
            r,
            Style::Small,
            f.x(974.0),
            f.y(64.0),
            FAINT,
            kept_line(v.form_kept, login.remember),
        );
        let field_box = |lobby: &mut Self,
                         r: &mut Renderer,
                         spots: &mut Spots,
                         y: f32,
                         label: &str,
                         value: &str,
                         placeholder: &str,
                         field: Field| {
            t.draw(r, Style::Small, f.x(974.0), f.y(y), FAINT, label);
            let rect = (974.0, y + 18.0, 268.0, 38.0);
            lobby.panel(r, f, Finish::Well, rect, 4.0, [1.0; 4]);
            let focused = focus == field;
            if focused || over(rect.0, rect.1, rect.2, rect.3) {
                let o = f.rect(rect.0, rect.1, rect.2, rect.3);
                outline(
                    r,
                    atlas,
                    white,
                    o,
                    1.0f32.max(f.u.round()),
                    alpha(ACCENT, if focused { 0.8 } else { 0.3 }),
                );
            }
            spots.add(
                f.spot_rect(scale, rect.0, y, rect.2, rect.3 + 18.0),
                Spot::Field(field),
            );
            let ty = f.y(y + 37.0) - t.line(Style::Body) / 2.0;
            let room = 244.0 * f.u;
            let (shown, colour) = if value.is_empty() {
                (placeholder.to_string(), DIM)
            } else {
                // The end of a long value, where the typing is.
                let mut s = value.to_string();
                while t.width(Style::Body, &s) > room && !s.is_empty() {
                    s.remove(0);
                }
                (s, INK)
            };
            let w = if value.is_empty() && focused {
                0.0
            } else {
                t.draw(r, Style::Body, f.x(986.0), ty, colour, &shown)
            };
            if value.is_empty() && focused {
                t.draw(r, Style::Body, f.x(986.0) + 4.0 * f.u, ty, DIM, &shown);
            }
            if focused {
                let (cx, cy) = (f.x(986.0) + w + 1.0 * f.u, f.y(y + 28.0));
                r.quad(
                    atlas,
                    white,
                    cx.round(),
                    cy,
                    (1.5 * f.u).round().max(1.0),
                    (18.0 * f.u).round(),
                    ACCENT,
                );
            }
        };
        let dots = "\u{2022}".repeat(login.password.chars().count());
        field_box(
            self,
            r,
            spots,
            86.0,
            Field::Name.label(),
            &login.name,
            "Your name in the zone",
            Field::Name,
        );
        field_box(
            self,
            r,
            spots,
            148.0,
            Field::Password.label(),
            &dots,
            "Password",
            Field::Password,
        );
        if login.fields().contains(&Field::Remember) {
            let row = (974.0, 212.0, 268.0, 22.0);
            let box_ = (974.0, 215.0, 16.0, 16.0);
            if login.remember {
                self.panel(r, f, Finish::Accent, box_, 3.0, [1.0; 4]);
                // A tick: two short strokes.
                fill(r, 977.0, 222.0, 3.0, 3.0, ACCENT_INK);
                fill(r, 979.0, 224.0, 3.0, 3.0, ACCENT_INK);
                fill(r, 981.0, 222.0, 3.0, 3.0, ACCENT_INK);
                fill(r, 983.0, 220.0, 3.0, 3.0, ACCENT_INK);
                fill(r, 985.0, 218.0, 3.0, 3.0, ACCENT_INK);
            } else {
                self.panel(r, f, Finish::Well, box_, 3.0, [1.0; 4]);
            }
            let focused = focus == Field::Remember;
            if focused || over(row.0, row.1, row.2, row.3) {
                let o = f.rect(box_.0 - 2.0, box_.1 - 2.0, box_.2 + 4.0, box_.3 + 4.0);
                outline(
                    r,
                    atlas,
                    white,
                    o,
                    1.0f32.max(f.u.round()),
                    alpha(ACCENT, if focused { 0.8 } else { 0.35 }),
                );
            }
            spots.add(
                f.spot_rect(scale, row.0, row.1, row.2, row.3),
                Spot::Field(Field::Remember),
            );
            t.draw(
                r,
                Style::Body,
                f.x(998.0),
                f.y(223.0) - t.line(Style::Body) / 2.0,
                if focused { INK } else { MUTED },
                "Remember password",
            );
        }
        field_box(
            self,
            r,
            spots,
            242.0,
            Field::Arena.label(),
            &login.arena,
            "Any public arena",
            Field::Arena,
        );
        field_box(
            self,
            r,
            spots,
            304.0,
            "Zone address",
            &login.server,
            "host:port",
            Field::Server,
        );

        // The ships, as the game draws them, and spectating.
        let ship_focus = focus == Field::Ship;
        let label_spot = f.spot_rect(scale, 974.0, 366.0, 268.0, 16.0);
        spots.add(label_spot, Spot::Field(Field::Ship));
        t.draw(
            r,
            Style::Small,
            f.x(974.0),
            f.y(366.0),
            if ship_focus { INK } else { FAINT },
            "Ship",
        );
        for slot in 0..9u8 {
            let spectate = slot == 8;
            let (x, y, w, h) = if spectate {
                (974.0, 508.0, 268.0, 32.0)
            } else {
                (
                    974.0 + (slot % 4) as f32 * 69.0,
                    386.0 + (slot / 4) as f32 * 61.0,
                    62.0,
                    56.0,
                )
            };
            let kind = if spectate {
                oss_session::SPECTATOR
            } else {
                slot
            };
            let chosen = login.ship == kind;
            let hovered = over(x, y, w, h);
            self.panel(
                r,
                f,
                if chosen { Finish::Lit } else { Finish::Well },
                (x, y, w, h),
                4.0,
                if chosen {
                    [1.0, 1.0, 1.0, 1.6]
                } else {
                    [1.0, 1.0, 1.0, 0.45]
                },
            );
            if chosen || hovered {
                let o = f.rect(x, y, w, h);
                let a = match (chosen, ship_focus) {
                    (true, true) => 0.9,
                    (true, false) => 0.55,
                    _ => 0.3,
                };
                outline(
                    r,
                    atlas,
                    white,
                    o,
                    1.0f32.max(f.u.round()),
                    alpha(ACCENT, a),
                );
            }
            spots.add(
                f.spot_rect(scale, x, y, w, h),
                if spectate {
                    Spot::Spectate
                } else {
                    Spot::Ship(slot)
                },
            );
            if spectate {
                let ty = f.y(y + h / 2.0) - t.line(Style::Small) / 2.0;
                let w2 = t.width(Style::Small, "Spectate");
                t.draw(
                    r,
                    Style::Small,
                    f.x(x + w / 2.0) - w2 / 2.0,
                    ty,
                    if chosen { INK } else { FAINT },
                    "Spectate",
                );
            } else {
                let region = v.art.ship(slot, 0);
                let k = (f.u * 0.8).round().max(1.0);
                let (gw, gh) = (region.w as f32 * k, region.h as f32 * k);
                let (cx, cy) = (f.x(x + w / 2.0), f.y(y + 22.0));
                let tint = if chosen || hovered {
                    [1.0; 4]
                } else {
                    [0.7, 0.7, 0.75, 0.8]
                };
                r.quad(
                    atlas,
                    region,
                    (cx - gw / 2.0).round(),
                    (cy - gh / 2.0).round(),
                    gw,
                    gh,
                    tint,
                );
                let name = SHIP_NAMES[slot as usize];
                let nw = t.width(Style::Tiny, name);
                t.draw(
                    r,
                    Style::Tiny,
                    f.x(x + w / 2.0) - nw / 2.0,
                    f.y(y + 40.0),
                    if chosen { INK } else { FAINT },
                    name,
                );
                t.draw(
                    r,
                    Style::Tiny,
                    f.x(x + 5.0),
                    f.y(y + 4.0),
                    DIM,
                    &(slot + 1).to_string(),
                );
            }
        }

        // What the keys do.
        let mut kx = f.x(974.0);
        let ky = f.y(664.0);
        for (key, what) in [
            ("Tab", "next"),
            ("\u{2191}\u{2193}", "zone"),
            ("F3", "refresh"),
        ] {
            let kw = t.width(Style::Tiny, key);
            let kh = t.line(Style::Tiny) + 6.0 * f.u;
            self.panel_px(
                r,
                Finish::Key,
                (kx, ky, (kw + 12.0 * f.u).round(), kh.round()),
                3.0 * f.u,
                [1.0; 4],
            );
            t.draw(r, Style::Tiny, kx + 6.0 * f.u, ky + 3.0 * f.u, KEY_INK, key);
            let ww = t.draw(
                r,
                Style::Small,
                kx + kw + 18.0 * f.u,
                ky + 2.0 * f.u,
                FAINT,
                what,
            );
            kx += kw + ww + 36.0 * f.u;
        }

        self.text = Some(text);
    }
}

/// The whole of a `w` x `h` texture.
fn whole(w: u32, h: u32) -> Region {
    Region { x: 0, y: 0, w, h }
}

/// A rectangle's outline, `thick` pixels wide, inside the rectangle.
fn outline(
    r: &mut Renderer,
    atlas: TextureId,
    white: Region,
    (x, y, w, h): (f32, f32, f32, f32),
    thick: f32,
    colour: Colour,
) {
    r.quad(atlas, white, x, y, w, thick, colour);
    r.quad(atlas, white, x, y + h - thick, w, thick, colour);
    r.quad(atlas, white, x, y + thick, thick, h - 2.0 * thick, colour);
    r.quad(
        atlas,
        white,
        x + w - thick,
        y + thick,
        thick,
        h - 2.0 * thick,
        colour,
    );
}

/// Three signal bars for a round trip, the last at (x, y) in the layout.
#[allow(clippy::too_many_arguments)]
fn bars(r: &mut Renderer, atlas: TextureId, white: Region, f: Frame, x: f32, y: f32, ms: u32) {
    let lit = match ms {
        0..=50 => 3,
        51..=100 => 2,
        _ => 1,
    };
    let colour = ping_colour(Some(ms));
    for i in 0..3 {
        let h = 4.0 + i as f32 * 3.0;
        let (px, py, pw, ph) = f.rect(x - 10.0 + i as f32 * 5.0, y - h, 3.0, h);
        r.quad(
            atlas,
            white,
            px,
            py,
            pw,
            ph,
            if i < lit { colour } else { DIM },
        );
    }
}

/// What this computer keeps of the form, under the Pilot heading. The name,
/// zone, arena and ship go to `login.ini` when a zone is played, if there is a
/// settings folder for it (`form_kept`; a browser has none); the password is
/// kept, in the system's password store, only while Remember is ticked.
fn kept_line(form_kept: bool, remember: bool) -> &'static str {
    match (form_kept, remember) {
        (true, true) => "Name, zone and password saved here.",
        (true, false) => "Name and zone saved here, not the password.",
        (false, true) => "Only the password is saved here.",
        (false, false) => "Nothing here is saved for next time.",
    }
}

/// A count with thousands grouped: 1,284.
fn group(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rail has the banner editor, with its key, so the start-up
    /// screen draws a Banner entry a click opens.
    #[test]
    fn the_rail_has_the_banner_editor() {
        assert!(NAV.contains(&("Banner", Some(Spot::Banner), "F6")));
    }

    #[test]
    fn ping_is_coloured_by_how_far_the_zone_is() {
        assert_eq!(ping_colour(None), FAINT, "not answered yet");
        for (ms, want) in [
            (0, GOOD),
            (38, GOOD),
            (100, GOOD),
            (101, FAIR),
            (250, FAIR),
            (251, POOR),
            (2000, POOR),
        ] {
            assert_eq!(ping_colour(Some(ms)), want, "{ms} ms");
        }
    }

    #[test]
    fn the_kept_line_says_whether_the_password_is_kept() {
        assert!(kept_line(true, true).contains("and password saved"));
        assert!(kept_line(true, false).contains("not the password"));
        // A browser keeps no login.ini: the line must not say it does.
        assert!(!kept_line(false, false).contains("Name"));
        assert!(kept_line(false, true).starts_with("Only the password"));
    }

    #[test]
    fn the_layout_fits_any_window_and_stays_centred() {
        let f = Frame::fit(1280, 720);
        assert_eq!((f.u, f.ox, f.oy), (1.0, 0.0, 0.0));
        // Twice the size: twice the scale.
        assert_eq!(Frame::fit(2560, 1440).u, 2.0);
        // A wider window: the height decides, and the layout is centred across.
        let f = Frame::fit(1920, 720);
        assert_eq!(f.u, 1.0);
        assert_eq!(f.ox, 320.0);
        // A narrower one: the width decides, centred down.
        let f = Frame::fit(1024, 768);
        assert_eq!(f.u, 0.8);
        assert_eq!(f.ox, 0.0);
        assert!(f.oy > 0.0);
        let (x, y, w, h) = f.rect(0.0, 0.0, 1280.0, 720.0);
        assert_eq!((x, w), (0.0, 1024.0));
        assert!(y + h <= 768.0);
    }

    #[test]
    fn a_spot_is_where_its_rectangle_is_drawn_in_ui_pixels() {
        let f = Frame::fit(2560, 1440);
        // The Fly button, at a UI scale of 2: physical pixels halved.
        let s = f.spot_rect(2, 764.0, 645.0, 166.0, 48.0);
        assert_eq!((s.x, s.y, s.w, s.h), (764.0, 645.0, 166.0, 48.0));
        let s = f.spot_rect(1, 764.0, 645.0, 166.0, 48.0);
        assert_eq!((s.x, s.y, s.w, s.h), (1528.0, 1290.0, 332.0, 96.0));
    }

    #[test]
    fn the_list_scrolls_to_keep_the_selection_in_view() {
        // Three covers, then rows.
        assert_eq!(
            first_row(0, 20),
            COVERS,
            "a cover selected: the list from its top"
        );
        assert_eq!(
            first_row(COVERS + ROWS - 1, 20),
            COVERS,
            "the last row in view"
        );
        assert_eq!(
            first_row(COVERS + ROWS, 20),
            COVERS + 1,
            "one past: scrolled by one"
        );
        assert_eq!(first_row(19, 20), 15, "the last zone at the foot");
        assert_eq!(first_row(2, 4), COVERS);
        for selected in 0..20 {
            let first = first_row(selected, 20);
            assert!(selected < COVERS || (first..first + ROWS).contains(&selected));
        }
    }

    #[test]
    fn counts_are_grouped_in_thousands() {
        assert_eq!(group(7), "7");
        assert_eq!(group(1284), "1,284");
        assert_eq!(group(1_000_000), "1,000,000");
    }
}
