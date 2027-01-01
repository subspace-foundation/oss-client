//! The in-game HUD in Continuum's layout: energy gauge and digits (top), item icons
//! (left), weapon/toggle icons and timed effects (right), radar with the map square
//! above it (bottom right), messages (bottom left).

pub mod editor;
pub mod snap;

use oss_sandbox::hud_slots::{Anchor, By, Classic, Placed, Rect, Resolved, Slot, State, resolve};
use oss_sim::{Ship, TileMap, cap, ship::active, tile, toggle};

use super::art::{Art, anim_frame};
use super::lvz::{Objects, ScreenRefs};
use super::sandbox::Sandbox;
use super::view::{Canvas, Quads, color};
use crate::gfx::{Region, Renderer, TextureId};

/// Continuum's default `Radar:MapZoomFactor`.
/// Radar zoom when the arena doesn't say (`Radar:MapZoomFactor`).
const DEFAULT_MAP_ZOOM: u32 = 10;
const RADAR_MARGIN: f32 = 6.0;

/// The whole-map radar image, rebuilt when the view width (and so its zoom) changes.
pub struct RadarCache {
    texture: TextureId,
    full_dim: u32,
    built_for: u32,
    /// Map revision it was built from (doors and bricks change the picture).
    revision: u64,
}

pub fn draw(s: &mut Sandbox, c: &Canvas, r: &mut dyn Quads) {
    let mut half_width = 0.0;
    // The status panel first: its top band is the energy number's backdrop.
    if s.hud_layout.drawn(Slot::Status) {
        draw_panel(s, c, r);
    }
    if !s.spectating {
        half_width = draw_energy(s, c, r);
        draw_items(s, c, r);
        draw_effects(s, c, r);
    }
    oss_sandbox::client::publish_hud_refs(s.hud_layout.pack_refs(s.screen_refs), half_width);
    super::packs::set_item_frame(item_column(s, c), item_art(s, c));
    draw_radar(s, c, r);
    draw_messages(s, c, r);
}

/// Where each HUD part is this frame (lua-client-api, "HUD slots"): the
/// classic rects the parts are drawn in with nothing moved, and the slots
/// resolved from them.
///
/// A part whose slot is still the client's (`by` classic) is drawn exactly
/// as it always was, from its own arithmetic, not from the rect: the rect
/// only says what it covers. So with nothing pinned or taken the HUD is the
/// classic one to the pixel, whatever rounding the rects carry.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub classic: Classic,
    /// The rects the slots were resolved from: the classic ones, or with
    /// Boxed HUD on the classic ones moved to make room for the boxes
    /// ([`boxed`]). A part whose slot is the client's is drawn from its own
    /// arithmetic only where the two are the same.
    pub placed: Classic,
    /// `None` until the first frame is laid out: everything is classic.
    pub resolved: Option<Resolved>,
    /// What it was resolved from, so the layout editor can size a part as
    /// the layout will.
    pub state: State,
}

impl Layout {
    /// Lays the slots out from `classic` and what the player, packs and zone
    /// asked for.
    #[cfg(test)]
    pub fn new(classic: Classic, state: &State) -> Layout {
        Layout::placed(classic, classic, state)
    }

    /// Lays the slots out from `placed`, the client's default rects, for
    /// parts whose own drawing is at `classic`: with Boxed HUD on, `placed`
    /// is [`boxed`]`(classic)`.
    pub fn placed(classic: Classic, placed: Classic, state: &State) -> Layout {
        Layout {
            resolved: Some(resolve(&placed, state)),
            classic,
            placed,
            state: state.clone(),
        }
    }

    fn slot(&self, slot: Slot) -> Option<&Placed> {
        self.resolved.as_ref().map(|r| &r.slots[slot as usize])
    }

    /// The slot's rect when it is not where the client puts it: someone
    /// placed, resized, turned or took it, or Boxed HUD moved it to make
    /// room for the boxes. `None` draws it as classic.
    pub fn moved(&self, slot: Slot) -> Option<Rect> {
        let i = slot as usize;
        let boxed = self.placed.rects[i] != self.classic.rects[i];
        self.slot(slot)
            .filter(|p| p.by != By::Classic || boxed)
            .map(|p| p.rect)
    }

    /// The slot's rect as laid out, whoever has it.
    pub fn rect(&self, slot: Slot) -> Option<Rect> {
        self.slot(slot).map(|p| p.rect)
    }

    /// Whether the slot is the client's: nobody pinned or took it.
    pub fn classic_owned(&self, slot: Slot) -> bool {
        self.slot(slot).is_none_or(|p| p.by == By::Classic)
    }

    /// Whether only Boxed HUD moved the slot: it is the client's, and its
    /// boxed rect is not its classic one. Its part is drawn as the classic
    /// one, moved.
    pub fn boxed_only(&self, slot: Slot) -> bool {
        let i = slot as usize;
        self.placed.rects[i] != self.classic.rects[i] && self.classic_owned(slot)
    }

    /// Whether the client draws the part at all: not while it is hidden, nor
    /// while a pack that took it draws it itself.
    pub fn drawn(&self, slot: Slot) -> bool {
        self.slot(slot).is_none_or(|p| {
            p.shown
                && p.draw
                    .is_none_or(|d| d == oss_sandbox::hud_slots::Draw::Classic)
        })
    }

    /// Whether the slot is shown: hidden by nobody, whoever draws it.
    pub fn shown(&self, slot: Slot) -> bool {
        self.slot(slot).is_none_or(|p| p.shown)
    }

    /// The item or weapon column is drawn as a row.
    pub fn row(&self, slot: Slot) -> bool {
        self.slot(slot).is_some_and(|p| p.row)
    }

    /// The whole scale the part is drawn at (lua-client-api 0.21.0): 1
    /// unless the player or a pack gave its slot a `scale`.
    pub fn scale(&self, slot: Slot) -> i32 {
        self.slot(slot).map_or(1, |p| p.scale.max(1))
    }

    /// `r`, drawing the part at its [scale](Layout::scale): each quad
    /// grown about the slot's top left, which is where the part's own top
    /// left is drawn ([`Layout::offset`]). At scale 1 it changes nothing.
    pub fn scaled<'a, Q: Quads + ?Sized>(
        &self,
        slot: Slot,
        c: &Canvas,
        r: &'a mut Q,
    ) -> Scaled<'a, Q> {
        let by = self.scale(slot);
        let at = match self.moved(slot) {
            Some(m) if by > 1 => (m.x as f32, m.y as f32),
            _ => (0.0, 0.0),
        };
        Scaled::new(r, c, at, by)
    }

    /// How far a part of fixed size moved from its classic rect, in HUD
    /// units: (0, 0) while it is classic.
    pub fn offset(&self, slot: Slot) -> (f32, f32) {
        match self.moved(slot) {
            Some(m) => {
                let c = self.classic.rects[slot as usize];
                ((m.x - c.x) as f32, (m.y - c.y) as f32)
            }
            None => (0.0, 0.0),
        }
    }

    /// The points packs read (`ui.ref`) from the LVZ ones, `refs`, which
    /// [`Layout::move_refs`] moved. They differ in one place: `radar_text`
    /// keeps its classic offset from the radar's top right, 16 above it
    /// (lua-client-api, "HUD slots"), even where the line itself is drawn
    /// under a radar moved to the top of the screen.
    pub fn pack_refs(&self, mut refs: ScreenRefs) -> ScreenRefs {
        if let Some(m) = self.moved(Slot::Radar) {
            refs[9].1 = m.y as f32 - 16.0;
        }
        refs
    }

    /// Moves the LVZ reference points on slots that are not classic, so each
    /// stays on its corner of its slot (lua-client-api, "Refs"): a ref is
    /// moved by as much as that corner moved. The screen's own points, and
    /// every point on a classic slot, are left exactly as measured.
    pub fn move_refs(&self, refs: &mut ScreenRefs) {
        const ON: [(usize, Slot, Anchor); 9] = [
            (3, Slot::StatBox, Anchor::BR),
            (4, Slot::Items, Anchor::TR),
            (5, Slot::Items, Anchor::BR),
            (6, Slot::EnergyBar, Anchor::BC),
            (7, Slot::Chat, Anchor::TL),
            (8, Slot::Radar, Anchor::TL),
            (9, Slot::Radar, Anchor::TR),
            (10, Slot::Weapons, Anchor::TL),
            (11, Slot::Weapons, Anchor::BL),
        ];
        for (i, slot, corner) in ON {
            if let Some(m) = self.moved(slot) {
                let (cx, cy) = self.classic.rects[slot as usize].point(corner);
                let (mx, my) = m.point(corner);
                refs[i].0 += (mx - cx) as f32;
                refs[i].1 += (my - cy) as f32;
            }
        }
        // Reference 9 is the top left of the radar's line, which goes under
        // a radar moved to the top of the screen (`radar_text_y`).
        if let Some(m) = self.moved(Slot::Radar) {
            refs[9].1 = radar_text_y(m.y as f32, m.h as f32);
        }
    }
}

/// The timed effects' box: under the energy number, as wide as the longest
/// line ("Engines shut down" and its gap from the screen edge), from the
/// shield icon's top to the shutdown line's foot.
const EFFECTS_W: f32 = 154.0;
const EFFECTS_TOP: f32 = 77.0;
const EFFECTS_H: f32 = 92.0;
/// The status panel (`disp.bm2`), Continuum's display at the top right:
/// 84 by 68, flush with the right edge and 5 below the top, with the energy
/// number over its top band. Placed as the references put it (oss-client#626);
/// to confirm against a Continuum screenshot.
const PANEL_W: f32 = 84.0;
const PANEL_H: f32 = 68.0;
const PANEL_TOP: f32 = 5.0;
/// The panel's top band, which sits behind the energy number: drawn only
/// while that number and the panel are both where the client puts them.
const PANEL_BAND: f32 = 24.0;
/// The panel's digit cells, in its own pixels: the leftmost cell's top left
/// and how many cells, each one `led` digit of 7 by 10.
const FREQ_CELLS: (f32, f32, u32) = (44.0, 28.0, 4);
const FLAG_CELLS: (f32, f32, u32) = (37.0, 40.0, 2);
const TEAM_FLAG_CELLS: (f32, f32, u32) = (58.0, 40.0, 2);
const BOUNTY_CELLS: (f32, f32, u32) = (44.0, 52.0, 4);
const LED_W: f32 = 7.0;
const LED_H: f32 = 10.0;
/// The status lines the panel has no cell for (the flag-drop timer, the
/// crown, recording): right-aligned 4 left of the panel, sixteen characters.
const STATUS_TEXT_W: f32 = 128.0;
/// The status slot: the panel under its band, and the lines to its left.
const STATUS_W: f32 = STATUS_TEXT_W + 4.0 + PANEL_W;
const STATUS_TOP: f32 = PANEL_TOP + PANEL_BAND;
const STATUS_H: f32 = PANEL_H - PANEL_BAND;
/// The kill notice's box: centred, 60 above the middle, 48 characters wide.
const NOTE_W: f32 = 384.0;
const NOTE_ABOVE: f32 = 60.0;
/// The item and weapon icons' pitch, and how many each column has.
const ICON_PITCH: f32 = 25.0;
const ITEM_ICONS: f32 = 7.0;
const WEAPON_ICONS: f32 = 6.0;
const ICON_W: f32 = 26.0;
/// The chat line's height, and the room the log keeps under its last row.
pub(super) const CHAT_LINE: f32 = 12.0;
const CHAT_FOOT: f32 = 4.0;

/// Where the chat log goes in a slot someone moved or resized: its left
/// edge, the top of its last row, its columns and its rows. A row on every
/// line of the slot, so a slot `lines` high shows that many, the last on the
/// slot's last line; as many columns as fit across, and never fewer than 16.
pub(super) fn chat_in_slot(m: Rect) -> (f32, f32, usize, usize) {
    (
        m.x as f32,
        (m.y + m.h) as f32 - CHAT_LINE,
        ((m.w - 4) / 8).max(16) as usize,
        (m.h / CHAT_LINE as i32).max(1) as usize,
    )
}

pub(super) fn whole(x: f32, y: f32, w: f32, h: f32) -> Rect {
    let (x, y) = (x.floor(), y.floor());
    Rect::new(x as i32, y as i32, w.max(0.0) as i32, h.max(0.0) as i32)
}

/// Boxed HUD (oss-client#523): the room between a part and the edge of its
/// box, which holds the box's border, and the gap kept between boxes.
pub const BOX_PAD: i32 = 4;
pub const BOX_GAP: i32 = 4;

/// The parts Boxed HUD boxes, in the order they are given their places:
/// each keeps its classic place if it is clear of the boxes before it, and
/// otherwise takes the nearest place up or down its edge that is, away from
/// the edge it is drawn from first (1 down, -1 up). The parts fixed to the
/// screen's edges come first, then the icon columns, which have room to
/// move. The kill notice in the middle of the screen is not a part: it is
/// never boxed or moved.
const BOXED: [(Slot, i32); 9] = [
    (Slot::StatBox, 1),
    (Slot::EnergyBar, 1),
    (Slot::EnergyNumber, 1),
    (Slot::Status, 1),
    (Slot::Effects, 1),
    (Slot::Radar, -1),
    (Slot::Chat, -1),
    (Slot::Items, 1),
    (Slot::Weapons, 1),
];

/// The fewest columns the chat log is narrowed to beside another box.
const CHAT_MIN_COLS: i32 = 16;

/// The room round a part inside its box: [`BOX_PAD`], but none round the
/// player list, which has always been drawn in a panel of its own: that
/// panel is its box.
fn box_pad(slot: Slot) -> i32 {
    if slot == Slot::StatBox { 0 } else { BOX_PAD }
}

/// A part's box: its rect with `pad` all round.
pub fn box_of(r: Rect, pad: i32) -> Rect {
    Rect::new(r.x - pad, r.y - pad, r.w + 2 * pad, r.h + 2 * pad)
}

/// Quads drawn at a whole scale: each one's place and size grown `by` times
/// about a point, in physical pixels. The canvas puts every quad on whole
/// pixels, so a whole `by` about a whole point keeps each pixel of art and
/// text an exact square of `by` by `by`.
pub struct Scaled<'a, Q: Quads + ?Sized> {
    inner: &'a mut Q,
    at: (f32, f32),
    by: f32,
}

impl<'a, Q: Quads + ?Sized> Scaled<'a, Q> {
    /// Grows what is drawn `by` times about `at`, in HUD units.
    pub fn new(inner: &'a mut Q, c: &Canvas, at: (f32, f32), by: i32) -> Self {
        Scaled {
            inner,
            at: ((at.0 * c.scale).round(), (at.1 * c.scale).round()),
            by: by.max(1) as f32,
        }
    }
}

impl<Q: Quads + ?Sized> Quads for Scaled<'_, Q> {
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
        let (ax, ay) = self.at;
        let by = self.by;
        self.inner.quad(
            texture,
            region,
            ax + (x - ax) * by,
            ay + (y - ay) * by,
            w * by,
            h * by,
            color,
        );
    }

    fn renderer(&mut self) -> Option<&mut Renderer> {
        self.inner.renderer()
    }
}

/// `r` grown `by` times about `at`, as [`Scaled`] grows what is drawn.
fn grown(r: Rect, at: (i32, i32), by: i32) -> Rect {
    Rect::new(
        at.0 + (r.x - at.0) * by,
        at.1 + (r.y - at.1) * by,
        r.w * by,
        r.h * by,
    )
}

/// Where an item's count is drawn beside its icon in the column, from the
/// icon's top left, and the count's size (an `icondoor` frame).
pub(super) const ITEM_COUNT_AT: (f32, f32) = (23.0, 5.0);
/// Where it is drawn in a column turned into a row: inside the icon's own
/// bottom-right corner, since the next icon is 25 along.
pub(super) const ROW_COUNT_AT: (f32, f32) = (15.0, 11.0);

/// The client's item frame for pack item rows (lua-client-api 0.20.0): an
/// icon cell's width, and the column's pitch.
pub(super) const ITEM_FRAME: (f64, f64) = (ICON_W as f64, ICON_PITCH as f64);

/// The item column pack item rows continue this frame: the `items` slot
/// while the client draws its own item column (alive, not spectating, the
/// slot shown and not drawn `own` or `hidden` by its owner), and the shown
/// chat lines.
pub(super) fn item_column(s: &Sandbox, c: &Canvas) -> oss_sandbox::item_rows::Column {
    use oss_sandbox::item_rows::{Column, Items, Rect as Spot};
    let layout = &s.hud_layout;
    let spot = |r: Rect| Spot {
        x: r.x as f64,
        y: r.y as f64,
        w: r.w as f64,
        h: r.h as f64,
    };
    let items = (!s.spectating && s.me().is_alive() && layout.drawn(Slot::Items))
        .then(|| layout.rect(Slot::Items))
        .flatten()
        .map(|r| Items {
            at: spot(r),
            row: layout.row(Slot::Items),
        });
    let chat = layout
        .shown(Slot::Chat)
        .then(|| layout.rect(Slot::Chat))
        .flatten()
        .map(spot);
    // at the column's scale, as its own icons are (lua-client-api 0.21.0)
    let by = f64::from(layout.scale(Slot::Items));
    Column {
        width: c.view_w as f64,
        height: c.view_h as f64,
        items,
        frame: (ITEM_FRAME.0 * by, ITEM_FRAME.1 * by),
        chat,
    }
}

/// How an item row is drawn while its cooldown runs (the client has no
/// look of its own for an item it cannot use yet).
const ITEM_ROW_DIM: f32 = 0.5;

/// An item row's colour: dimmed while its cooldown runs.
pub(super) fn item_row_tint(at: &oss_sandbox::item_rows::Placed) -> [f32; 4] {
    [1.0, 1.0, 1.0, if at.dim { ITEM_ROW_DIM } else { 1.0 }]
}

/// The client's part of an item row placed at `at`: the marker it draws for
/// an empty item slot, at the row's left, and the count tab, an `icondoor`
/// frame where it draws its own items' counts (beside the icon in a column,
/// inside it in a row), capped at frame 10 as theirs are. A row is the item
/// frame at the column's scale ([`item_column`]), and its marker and tab
/// are drawn at that scale too.
pub(super) fn item_row_frame<Q: Quads + ?Sized>(
    c: &Canvas,
    r: &mut Q,
    art: super::packs::ItemArt,
    at: &oss_sandbox::item_rows::Placed,
) {
    let tint = item_row_tint(at);
    let (x, y) = (at.at.x as f32, at.at.y as f32);
    let by = ((at.at.w / ITEM_FRAME.0).round() as i32).clamp(1, 4);
    let r = &mut Scaled::new(r, c, (x, y), by);
    c.ui_tex(r, art.atlas, art.marker, x, y, None, tint);
    if let Some(n) = at.tab
        && art.tab.w > 0
    {
        let (tx, ty) = if art.row { ROW_COUNT_AT } else { ITEM_COUNT_AT };
        let tab = art.tab.frame(
            ITEM_COUNT_SIZE.0 as u32,
            ITEM_COUNT_SIZE.1 as u32,
            n.min(10),
        );
        c.ui_tex(r, art.atlas, tab, x + tx, y + ty, None, tint);
    }
}

/// The art item rows are drawn with: the client's own, as its counted items
/// are, so replacement graphics change them too.
fn item_art(s: &Sandbox, c: &Canvas) -> super::packs::ItemArt {
    super::packs::ItemArt {
        atlas: c.atlas,
        marker: s.art.icons.sub(152, 120, 4, 24),
        tab: s.art.icondoor,
        row: s.hud_layout.row(Slot::Items),
    }
}
const ITEM_COUNT_SIZE: (i32, i32) = (11, 13);

/// The radar's line, the clock and the map square, for a radar at `radar`
/// with a line `run` wide: right-aligned to the radar's right edge, 16
/// above it, or under it where there is no room above (`radar_text_y`).
pub(super) fn radar_line_rect(radar: Rect, run: i32) -> Rect {
    let y = radar_text_y(radar.y as f32, radar.h as f32) as i32;
    Rect::new(radar.x + radar.w - run, y, run, CHAT_LINE as i32)
}

/// The smallest rect holding both.
fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (r, d) = ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h));
    Rect::new(x, y, r - x, d - y)
}

/// All a part draws with its slot at `rect`: the rect, and what it draws
/// past it. The item column's counts reach past its right edge (a row
/// draws them inside each icon), and the radar's line is above or under
/// it, as wide as `classic` says it is.
pub(super) fn reach(slot: Slot, rect: Rect, classic: &Classic, row: bool) -> Rect {
    match slot {
        Slot::Items if !row => {
            let w = rect.w.max(ITEM_COUNT_AT.0 as i32 + ITEM_COUNT_SIZE.0);
            Rect::new(rect.x, rect.y, w, rect.h)
        }
        Slot::Radar if rect.w > 0 && rect.h > 0 => {
            union(rect, radar_line_rect(rect, -classic.radar_text.0))
        }
        _ => rect,
    }
}

/// All a part at `rect`, drawn at the whole scale `by`, draws: its
/// [`reach`] at scale 1 from the slot's top left, grown about that corner
/// as the part is drawn ([`Layout::scaled`]).
pub(super) fn scaled_reach(slot: Slot, rect: Rect, by: i32, classic: &Classic, row: bool) -> Rect {
    let by = by.max(1);
    let one = Rect::new(rect.x, rect.y, rect.w / by, rect.h / by);
    grown(reach(slot, one, classic, row), (rect.x, rect.y), by)
}

/// Whether two boxes are less than [`BOX_GAP`] apart.
fn crowd(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w + BOX_GAP
        && b.x < a.x + a.w + BOX_GAP
        && a.y < b.y + b.h + BOX_GAP
        && b.y < a.y + a.h + BOX_GAP
}

/// The classic rects moved where Boxed HUD puts the parts the client
/// places: each part's box ([`box_of`], [`BOX_PAD`] round all it draws,
/// [`reach`]; the player list's own panel) on screen and at least
/// [`BOX_GAP`] from every other part's box, and from all that every part
/// the player pinned or a pack placed draws ([`scaled_reach`], at its
/// scale, the item column's counts included), and every panel the player
/// pinned, where `state` puts them. Those keep their places, and a part placed elsewhere
/// reserves nothing where the client would have put it. Pack panels the
/// client places are placed after, clear of the boxes
/// (`State::margin`). A part with an empty rect (a closed list, the radar
/// switched off) takes no room, and a part keeps its place whether or not
/// it has anything to show, so nothing jumps when it fills. Parts that
/// cannot all be kept clear (a screen too small) keep their places on
/// screen and may meet.
pub fn boxed(classic: &Classic, state: &State) -> Classic {
    let (sw, sh) = classic.screen;
    let on_screen = |b: Rect| {
        let x = b.x.min(sw - b.w).max(0);
        let y = b.y.min(sh - b.h).max(0);
        Rect::new(x, y, b.w, b.h)
    };
    // The nearest place for `b` on the screen and clear of every box in
    // `taken`: its own, or just past one of theirs, across, down or both.
    // Nearest by how far it moves, up or down before across, ties `dir`'s
    // way (down for 1). `None` when there is no such place.
    let clear = |b: Rect, dir: i32, taken: &[Rect]| -> Option<Rect> {
        let past = |at: i32, len: i32, side: fn(&Rect) -> (i32, i32)| {
            let mut v = vec![at];
            for t in taken {
                let (start, end) = side(t);
                v.extend([end + BOX_GAP, start - BOX_GAP - len]);
            }
            v
        };
        let xs = past(b.x, b.w, |t| (t.x, t.x + t.w));
        let ys = past(b.y, b.h, |t| (t.y, t.y + t.h));
        xs.iter()
            .flat_map(|&x| ys.iter().map(move |&y| Rect::new(x, y, b.w, b.h)))
            .filter(|c| c.x >= 0 && c.y >= 0 && c.x + c.w <= sw && c.y + c.h <= sh)
            .filter(|c| !taken.iter().any(|t| crowd(*c, *t)))
            .min_by_key(|c| {
                let (dx, dy) = ((c.x - b.x).abs(), (c.y - b.y).abs());
                (dx + dy, dx, (c.y - b.y).signum() == -dir)
            })
    };
    let now = resolve(classic, state);
    let mut taken: Vec<Rect> = Slot::ALL
        .into_iter()
        .map(|slot| (slot, &now.slots[slot as usize]))
        .filter(|(_, p)| p.shown && p.by != By::Classic)
        .map(|(slot, p)| scaled_reach(slot, p.rect, p.scale, classic, p.row))
        .chain(
            now.panels
                .iter()
                .filter(|(_, p)| p.shown && p.by == By::Player)
                .map(|(_, p)| p.rect),
        )
        .filter(|r| r.w > 0 && r.h > 0)
        .collect();
    let mut out = *classic;
    for (slot, dir) in BOXED {
        let r = classic.rects[slot as usize];
        if r.w <= 0 || r.h <= 0 || now.slots[slot as usize].by != By::Classic {
            continue;
        }
        let pad = box_pad(slot);
        let wide = box_of(reach(slot, r, classic, false), pad);
        let mut home = on_screen(wide);
        if slot == Slot::Chat {
            // The log wraps to its width: rather than leave its edge, it
            // stops short of a box beside it (the radar's), keeping room
            // for its narrowest.
            let least = 4 + 8 * CHAT_MIN_COLS + 2 * pad;
            for t in &taken {
                if t.x > home.x && crowd(home, *t) {
                    home.w = home.w.min(t.x - BOX_GAP - home.x).max(least);
                }
            }
        }
        let b = clear(home, dir, &taken).unwrap_or(home);
        taken.push(b);
        // The part moves with its box; the log is narrowed by as much as
        // its box was.
        let (dx, dy) = (b.x - wide.x, b.y - wide.y);
        out.rects[slot as usize] = Rect::new(r.x + dx, r.y + dy, r.w - (wide.w - b.w), r.h);
    }
    out
}

/// Whether a part has anything to show now, for its box: a part with
/// nothing to show keeps its place but has no box.
fn has_content(s: &Sandbox, slot: Slot) -> bool {
    let me = s.me();
    let tick = s.world.tick;
    match slot {
        Slot::EnergyBar | Slot::EnergyNumber => !s.spectating,
        Slot::Items | Slot::Weapons => !s.spectating && me.is_alive(),
        Slot::Effects => {
            !s.spectating
                && me.is_alive()
                && (active(tick, me.shield_end_tick)
                    || active(tick, me.super_end_tick)
                    || me.portal.is_some()
                    || active(tick, me.rocket_end_tick)
                    || active(tick, me.shutdown_end_tick))
        }
        Slot::Status => {
            !s.spectating || s.recording() || s.is_replay() || s.crown_time_left().is_some()
        }
        Slot::Radar => radar_shown(s) && !s.big_radar,
        Slot::StatBox => s.statbox_rect.is_some(),
        Slot::Chat => {
            !s.chat.input.is_empty()
                || (s.log_shown() && !s.chat.lines_with_banners(80, 1, false).is_empty())
        }
        Slot::CentreNote => false,
    }
}

/// Boxed HUD: the client's box under each part of its HUD that it draws
/// and that has something to show, round all it draws, as a pack panel's
/// `frame = "box"`. The player list draws its own panel. The log's box is
/// its slot: while the menu shows more of the log, the rows above it are
/// drawn as the classic log draws them, with no box.
pub(super) fn boxes(s: &Sandbox) -> Vec<(Slot, Rect)> {
    let mut out = Vec::new();
    if !s.hud.boxed {
        return out;
    }
    let layout = &s.hud_layout;
    for (slot, _) in BOXED {
        if box_pad(slot) == 0 {
            continue;
        }
        let Some(rect) = layout.rect(slot) else {
            continue;
        };
        if rect.w <= 0 || rect.h <= 0 || !layout.drawn(slot) || !has_content(s, slot) {
            continue;
        }
        // What the part draws at scale 1 from the slot's top left, grown
        // as the part is drawn (`Layout::scaled`), so the box is round all
        // of it at any scale.
        let by = layout.scale(slot);
        let all = match slot {
            Slot::Status => {
                let one = Rect::new(rect.x, rect.y, rect.w / by, rect.h / by);
                let line = status_reach(one, s.spectating, widest_status_line(s));
                grown(line, (rect.x, rect.y), by)
            }
            _ => scaled_reach(slot, rect, by, &layout.placed, layout.row(slot)),
        };
        out.push((slot, box_of(all, BOX_PAD)));
    }
    out
}

/// Which of the after-ships layer's LVZ objects the world draws. With Boxed
/// HUD on, only those on the map: the screen objects a zone put over the
/// ships are drawn over the boxes instead, straight after them
/// (`Sandbox::draw_interface`), so an opaque box hides none of them. Screen
/// objects a zone put under the ships, on the earlier layers, stay under
/// the boxes as they stay under the ships; those over the gauges and the
/// chat are drawn after the boxes already.
pub fn lvz_in_world(s: &Sandbox) -> Objects {
    if s.hud.boxed {
        Objects::Map
    } else {
        Objects::All
    }
}

/// Draws [`boxes`], before any part of the HUD, so every part's text,
/// the line being typed included, is drawn over its box.
pub fn draw_boxes(s: &Sandbox, c: &Canvas, r: &mut dyn Quads) {
    for (_, b) in boxes(s) {
        draw_box(c, r, b);
    }
}

/// A box of the game's own panel style with its outermost border on `b`'s
/// edge.
pub fn draw_box(c: &Canvas, r: &mut dyn Quads, b: Rect) {
    // `panel` draws its border plies 1 to 3 outside the rect it is given:
    // inset by 3, the outermost is on the box's edge.
    c.panel(
        r,
        b.x as f32 + 3.0,
        b.y as f32 + 3.0,
        (b.w - 6).max(0) as f32,
        (b.h - 6).max(0) as f32,
    );
}

/// Where the client draws each HUD part this frame with nothing moved.
///
/// `statbox` is the player list's box as last drawn, unmoved, or `None`
/// while it is closed; `chat_top` and `chat_cols` the log's top and width.
/// A part the player switched off (the radar, Esc+F4) or one that is closed
/// (the list) has an empty rect at its place, so it takes no room.
pub fn classic(
    s: &Sandbox,
    c: &Canvas,
    statbox: Option<(f32, f32, f32, f32)>,
    chat_top: f32,
    chat_cols: usize,
) -> Classic {
    let (w, h) = (c.view_w, c.view_h);
    let centre = (w / 2.0).floor();
    // The gauge as drawn: the bar (with its art), or the frame alone. A bar
    // the player pinned is the measured one wherever the list is, since it
    // is drawn in its own slot; the list squeezes it there only where the
    // two meet (`pinned_gauge`).
    let list_right = if bar_pinned(s) { 0.0 } else { statbox_right(s) };
    let fit = gauge(w, list_right);
    let bar = fit.bar_half.filter(|_| s.art.gradient.w > 0).unwrap_or(0.0);
    let frame = if fit.frame && s.art.hlthbar.w > 0 {
        FRAME_HALF
    } else {
        0.0
    };
    let half = bar.max(frame);
    let settings = &s.world.settings.ships[s.me().kind as usize % 8];
    let digits = (settings.maximum_energy.max(1).ilog10() + 1) as f32;
    let top = icons_top(c);
    let (dim, rx, ry) = radar_place(w, h, false);
    let dim = if s.display.radar { dim } else { 0.0 };
    let statbox = statbox.unwrap_or_default();
    // The log's text starts 4 in and runs its columns' width.
    let chat_w = 4.0 + 8.0 * chat_cols as f32;
    let mut rects = [Rect::default(); 10];
    let mut set = |slot: Slot, r: Rect| rects[slot as usize] = r;
    set(Slot::EnergyBar, whole(centre - half, 0.0, 2.0 * half, 28.0));
    set(
        Slot::EnergyNumber,
        whole(w - 16.0 * digits, 0.0, 16.0 * digits, 24.0),
    );
    set(
        Slot::Effects,
        whole(w - EFFECTS_W, EFFECTS_TOP, EFFECTS_W, EFFECTS_H),
    );
    set(
        Slot::Status,
        whole(w - STATUS_W, STATUS_TOP, STATUS_W, STATUS_H),
    );
    set(
        Slot::Items,
        whole(0.0, top, ICON_W, ITEM_ICONS * ICON_PITCH),
    );
    set(
        Slot::Weapons,
        whole(w - ICON_W, top, ICON_W, WEAPON_ICONS * ICON_PITCH),
    );
    set(Slot::Radar, whole(rx, ry, dim, dim));
    set(
        Slot::StatBox,
        whole(statbox.0, statbox.1, statbox.2, statbox.3),
    );
    // From reference 7, the row the tab strip and ticker take, down to the
    // log's last row: its rows and that one, a line each.
    set(
        Slot::Chat,
        whole(0.0, chat_top, chat_w, h - CHAT_FOOT - chat_top.floor()),
    );
    set(
        Slot::CentreNote,
        whole(
            centre - NOTE_W / 2.0,
            (h / 2.0 - NOTE_ABOVE).floor(),
            NOTE_W,
            CHAT_LINE,
        ),
    );
    Classic {
        screen: (w.floor() as i32, h.floor() as i32),
        rects,
        // Reference 9 is the top left of the radar's text run, which is
        // right-aligned to the radar's right edge, 16 above it.
        radar_text: (-8 * s.radar_line.chars().count() as i32, -16),
        chat_line: CHAT_LINE as i32,
    }
}

/// Top of the item icon columns.
/// Measured against Continuum at a client area of 1888x1016: references 4 and 10
/// both sit at y = 460, twenty pixels above what the slope below gives. The twenty
/// is subtracted here rather than folded into the constant so it stays visible as
/// what it is.
const ICONS_TOP_MEASURED_SHIFT: f32 = 20.0;

/// Top of the icon columns: specials down the left, weapons down the right.
///
/// **One measured point, and a slope nobody has been able to check.** Continuum does
/// not re-lay-out when its window is resized — it keeps the size it started at and
/// clips — so only a single view height could be observed (measured against
/// Continuum on 2026-11-11, with screenshots). This is therefore
/// exact at h = 1016 and a guess at every other height: the 0.57 slope is still ours,
/// kept because it is the only one we have any basis for, shifted so it passes
/// through the one point we know. **A second view height would recover the real
/// formula**; until someone runs Continuum at one, do not read the slope as measured.
///
/// The row pitches built on top of this *are* confirmed: references 4 to 5 differ by
/// 175 (7 x 25) and 10 to 11 by 150 (6 x 25), exactly as below.
fn icons_top(c: &Canvas) -> f32 {
    (c.view_h * 0.57 + 1.0 - 100.0).floor() - ICONS_TOP_MEASURED_SHIFT
}

/// Side of the small radar.
pub(super) fn radar_dim(c: &Canvas) -> f32 {
    small_radar_dim(c.view_w)
}

pub(super) fn small_radar_dim(view_w: f32) -> f32 {
    ((((view_w as u32 / 6) / 4) * 8) / 2) as f32
}

/// Where the radar goes on a screen this size: its side, and its top-left
/// corner.
///
/// Both radars hang from the same bottom-right corner, as in both original
/// clients: holding Alt grows the small radar up and to the left into the
/// whole-zone map, rather than opening a second map in the middle of the
/// screen. The whole-zone map keeps its size rule -- the whole map, as large as
/// the shorter side of the screen allows -- and only its place changed: it was
/// centred.
fn radar_place(view_w: f32, view_h: f32, big: bool) -> (f32, f32, f32) {
    let dim = if big {
        (view_w.min(view_h) - 40.0).floor().max(64.0)
    } else {
        small_radar_dim(view_w)
    };
    (
        dim,
        view_w - dim - RADAR_MARGIN,
        view_h - dim - RADAR_MARGIN,
    )
}

/// The world pixels the radar shows now, as `(x0, y0, x1, y1)`, with the
/// camera at `cam` on a HUD `view` units large: the same window
/// [`draw_radar`] draws. `None` while there is no radar, which includes
/// Esc+F4 having it off (Alt's whole-map radar still shows while held).
pub(super) fn radar_area(
    s: &Sandbox,
    cam: (f32, f32),
    view: (f32, f32),
) -> Option<(f32, f32, f32, f32)> {
    if !radar_shown(s) {
        return None;
    }
    let full = s.radar.as_ref()?.full_dim as f32;
    let (dim, _, _) = radar_at(s, view.0, view.1, s.big_radar);
    radar_window(full, dim, s.big_radar, cam)
}

/// Where the radar is on a HUD this size, as [`radar_place`] gives it,
/// while its slot is the client's. A radar someone moved or resized is the
/// slot's rect; Alt's whole-zone map then grows from that rect's bottom
/// right, as it grows from the screen's for the classic radar.
fn radar_at(s: &Sandbox, view_w: f32, view_h: f32, big: bool) -> (f32, f32, f32) {
    match s.hud_layout.moved(Slot::Radar) {
        None => radar_place(view_w, view_h, big),
        Some(m) if !big => (m.w as f32, m.x as f32, m.y as f32),
        Some(m) => {
            let (dim, _, _) = radar_place(view_w, view_h, true);
            let (right, bottom) = ((m.x + m.w) as f32, (m.y + m.h) as f32);
            (dim, (right - dim).max(0.0), (bottom - dim).max(0.0))
        }
    }
}

/// Where the radar sits on the HUD and what it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RadarSpot {
    /// Its top-left corner, in HUD units.
    pub x: f32,
    pub y: f32,
    /// Its side, in HUD units.
    pub dim: f32,
    /// The world pixels it shows, as [`radar_area`] gives them.
    pub area: (f32, f32, f32, f32),
}

/// The radar's place on a HUD `view` units large and the world it shows,
/// with the camera at `cam`; `None` while there is no radar.
pub(super) fn radar_spot(s: &Sandbox, cam: (f32, f32), view: (f32, f32)) -> Option<RadarSpot> {
    let area = radar_area(s, cam, view)?;
    let (dim, x, y) = radar_at(s, view.0, view.1, s.big_radar);
    Some(RadarSpot { x, y, dim, area })
}

/// [`radar_area`] for a radar image `full` texels across, `dim` units on
/// the HUD.
fn radar_window(full: f32, dim: f32, big: bool, cam: (f32, f32)) -> Option<(f32, f32, f32, f32)> {
    if dim < 8.0 {
        return None;
    }
    if big {
        // A dot is drawn while it is inside the radar less its last pixel.
        let end = 16384.0 * (dim - 1.0) / dim;
        return Some((0.0, 0.0, end, end));
    }
    let min = |c: f32| {
        (c.trunc() * full / 16384.0 - dim / 2.0)
            .floor()
            .clamp(0.0, (full - dim).max(0.0))
    };
    let (mx, my) = (min(cam.0), min(cam.1));
    // A dot is drawn while it is inside the radar less its last pixel.
    let world = |r: f32| r * 16384.0 / full;
    Some((
        world(mx),
        world(my),
        world(mx + dim - 1.0),
        world(my + dim - 1.0),
    ))
}

/// The map square a pixel position falls in, as Continuum names it: the map is 20
/// by 20 squares, columns A onwards and rows 1 onwards (nullspace
/// `Radar::RenderTime`, which divides the 1024-tile map by `1024 / 20`).
pub(super) fn map_coordinate(x: f32, y: f32) -> String {
    let cell = |v: f32| (v / 16.0 / (1024.0 / 20.0)).floor().clamp(0.0, 19.0) as u32;
    let col = char::from(b'A' + cell(x) as u8);
    format!("{col}{}", cell(y) + 1)
}

/// The line Continuum draws just above the radar: `"{hour}:{min}{am|pm}  {square}"`
/// (nullspace `Radar::RenderTime`), on the player's own wall clock. `std` has no
/// local time, so the time zone comes from `jiff`, which `env_logger` already brings
/// in; if the system zone can't be read it falls back to UTC rather than failing.
pub(super) fn radar_text(x: f32, y: f32) -> String {
    let now = jiff::Zoned::now();
    format!(
        "{}  {}",
        clock_text(now.hour(), now.minute()),
        map_coordinate(x, y)
    )
}

/// A 12-hour clock with no leading zero on the hour, as nullspace's `sprintf` writes
/// it: `"3:07pm"`.
///
/// *One deliberate divergence, as with the sim's other nullspace-derived rules:*
/// nullspace only subtracts 12 when the hour is **above** 12, so between midnight and
/// 1am it prints `0:07am`. Every am/pm clock a player has ever read shows `12:07am`
/// there, so that is what this prints. **Settled by:** one Continuum screenshot taken
/// between midnight and 1am, which would say whether the 0 is Continuum's own.
fn clock_text(hour: i8, minute: i8) -> String {
    let pm = hour >= 12;
    let hour = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour}:{minute:02}{}", if pm { "pm" } else { "am" })
}

/// Anchor points for LVZ screen objects, indexed by `oss_proto::objects::reference`
/// (the LVZ format's one-letter codes in brackets).
///
/// Sources: the LVZ format notes give each code's meaning, and nullspace (MIT)
/// implements four of them. **Eleven of the twelve were then measured against the
/// real Continuum** at a client area of 1888x1016, against the local subgame zone
/// (measured against Continuum on 2026-11-11, with screenshots). That run
/// also confirmed the convention this code
/// already used — **drawn top-left = reference point + offset** — by moving every
/// marker exactly -16 in both axes when the LVZ offset went 0 to -16.
///
/// | # | Code | Meaning                         | Status     |
/// |---|------|---------------------------------|------------|
/// | 0 | (none) | screen top-left               | measured   |
/// | 1 | C    | screen centre                   | measured   |
/// | 2 | B    | screen bottom-right             | measured   |
/// | 3 | S    | stat box bottom-right           | measured, both states |
/// | 4 | G    | specials (left items) top-right | measured (x exact; y at one height) |
/// | 5 | F    | specials bottom-right           | measured (pitch confirmed) |
/// | 6 | E    | below the energy bar            | measured (spectating: unverified) |
/// | 7 | T    | chat top-left                   | shape measured, not swept |
/// | 8 | R    | radar top-left                  | measured exactly |
/// | 9 | O    | radar text top-left             | measured, and it moves with the text |
/// | 10 | W   | weapons (right icons) top-left  | measured (x exact; y at one height) |
/// | 11 | V   | weapons bottom-left             | measured (pitch confirmed) |
///
/// Still open, and deliberately not guessed at: every y above comes from a single
/// view height (see [`icons_top`]); reference 7 moved with the number of chat lines
/// but was not swept; reference 6 while spectating was not observed; and nobody has
/// checked whether the Options -> Display gauges move 4, 5, 6, 10 or 11, which they
/// plausibly do — all the numbers here are for "Standard".
///
/// `radar_line` is the text drawn above the radar this frame, which reference 9
/// tracks character for character.
pub fn screen_refs(
    c: &Canvas,
    statbox_corner: (f32, f32),
    chat_top: f32,
    spectating: bool,
    radar_line: &str,
) -> ScreenRefs {
    let (w, h) = (c.view_w, c.view_h);
    let top = icons_top(c);
    let dim = radar_dim(c);
    let (rx, ry) = (w - dim - RADAR_MARGIN, h - dim - RADAR_MARGIN);
    // The icon's width alone. This was 37 ("icon (26) plus the count tab beside it"),
    // which the measurement disagreed with: Continuum puts references 4 and 5 at 26,
    // the same 26 reference 10 already used on the other side.
    let specials_right = 26.0;
    // nullspace: the health bar's height, or below the spectator text lines when
    // spectating (we show no energy bar then; our spectator line is one row).
    let below_energy = if spectating { 12.0 } else { 28.0 };
    [
        (0.0, 0.0),
        ((w / 2.0).floor(), (h / 2.0).floor()),
        (w, h),
        statbox_corner,
        (specials_right, top),
        (specials_right, top + 7.0 * 25.0),
        ((w / 2.0).floor(), below_energy),
        (0.0, chat_top),
        (rx, ry),
        // Not the radar's corner: the top-left of the radar's own text run, which is
        // right-aligned to the radar's right edge, so this slides as the line changes
        // width. Continuum was watched doing exactly that — turning Options -> Radar
        // -> "Show Clock" off dropped six characters and moved the point +48px.
        (
            rx + dim - 8.0 * radar_line.chars().count() as f32,
            ry - 16.0,
        ),
        (w - 26.0, top),
        (w - 26.0, top + 6.0 * 25.0),
    ]
}

/// Half the energy bar, at the client area it was measured on.
///
/// 480 across, centred, measured against Continuum at 1888x1016 -- where it
/// leaves 704 pixels either side and nothing can reach it.
const BAR_HALF: f32 = 240.0;

/// The least the bar is squeezed to while the player list is in its way. Below
/// that it is left out, so what is drawn is still a gauge.
const BAR_HALF_MIN: f32 = 80.0;

/// Half the frame drawn over the middle of the bar (`hlthbar`, 116 across).
const FRAME_HALF: f32 = 58.0;

/// Clear space kept between the player list and the gauge: one glyph.
const STATBOX_GAP: f32 = 8.0;

/// How far right the player list reaches, in game pixels, or 0 while it is closed.
///
/// Read off the list's own anchor (LVZ reference 3, its bottom-right corner, the
/// right edge of the rectangle it draws) rather than worked out here, so the
/// gauge follows whichever view the list is in, at whatever width that view
/// has. It was a constant sized for the default view, and the full view --
/// squad, wins, losses, rating and average -- is 452 across, four times wider;
/// no constant here can stay right as the list gains a view, and this one has
/// nothing to keep in step. The anchor is set when the list is drawn, which is
/// after the HUD, so this is the previous frame's: the gauge catches up with a
/// change of view one frame later.
///
/// That is the list where the client puts it. While the player (or a pack)
/// has moved it, it squeezes the gauge only where it still reaches the
/// gauge's band at the top of the screen from the left half; anywhere else
/// it is out of the gauge's way. LVZ reference 3 moves with the list, so it
/// is not read here: the corner the list was drawn at is.
fn statbox_right(s: &Sandbox) -> f32 {
    match s.hud_layout.moved(Slot::StatBox) {
        None => s.statbox_corner.0,
        // A closed list has an empty rect where it would be: it takes no room.
        Some(m) if s.hud_layout.shown(Slot::StatBox) => {
            let centre = (s.hud_layout.classic.screen.0 / 2) as f32;
            let (left, right) = (m.x as f32, (m.x + m.w) as f32);
            if m.w > 0 && (m.y as f32) < GAUGE_H && left < centre {
                right
            } else {
                0.0
            }
        }
        Some(_) => 0.0,
    }
}

/// The gauge's height: the `hlthbar` frame's, 28.
const GAUGE_H: f32 = 28.0;

/// Whether the energy bar is the player's or a pack's rather than the
/// client's: pinned now, or placed by someone when it was last laid out.
/// A gauge only Boxed HUD moved is still the client's, and gives way to
/// the player list as the classic one does.
fn bar_pinned(s: &Sandbox) -> bool {
    s.hud.pins.contains_key(Slot::EnergyBar.name()) || !s.hud_layout.classic_owned(Slot::EnergyBar)
}

/// The player list's box where it was last drawn, `(x, y, w, h)`: moved with
/// its slot, at its slot's whole scale (drawn grown about its top left,
/// [`Layout::scaled`]), and `None` while it is closed or hidden.
pub(super) fn statbox_drawn(s: &Sandbox) -> Option<(f32, f32, f32, f32)> {
    let (x, y, w, h) = s.statbox_rect?;
    if !s.hud_layout.drawn(Slot::StatBox) {
        return None;
    }
    let (dx, dy) = s.hud_layout.offset(Slot::StatBox);
    let by = s.hud_layout.scale(Slot::StatBox) as f32;
    Some((x + dx, y + dy, w * by, h * by))
}

/// What of a gauge in the slot `bar` there is room to draw while the player
/// list is drawn at `list`. The gauge stays centred in its slot, and gives
/// way to the list as the classic one does ([`gauge`]) only when the list is
/// on the gauge's rows and reaches into it; anywhere else the list takes
/// nothing from it. A slot with no width draws nothing, frame included.
fn pinned_gauge(bar: Rect, list: Option<(f32, f32, f32, f32)>) -> Gauge {
    let half = (bar.w / 2) as f32;
    if half <= 0.0 {
        return Gauge {
            bar_half: None,
            frame: false,
        };
    }
    let whole_bar = Gauge {
        bar_half: Some(half),
        frame: true,
    };
    let Some((lx, ly, lw, lh)) = list.filter(|l| l.2 > 0.0 && l.3 > 0.0) else {
        return whole_bar;
    };
    let (top, bottom) = (bar.y as f32, bar.y as f32 + GAUGE_H);
    if ly >= bottom || ly + lh <= top {
        return whole_bar;
    }
    let centre = (bar.x + bar.w / 2) as f32;
    // From the centre to the list's near edge, less the gap.
    let room = if lx + lw / 2.0 < centre {
        centre - (lx + lw) - STATBOX_GAP
    } else {
        lx - centre - STATBOX_GAP
    };
    if room >= half {
        return whole_bar;
    }
    Gauge {
        bar_half: (room >= BAR_HALF_MIN).then_some(room),
        frame: room >= FRAME_HALF,
    }
}

/// What of the top-centre gauge there is room to draw.
#[derive(Debug, PartialEq)]
struct Gauge {
    /// Half the bar's width, or `None` when the player list leaves no room for one.
    bar_half: Option<f32>,
    /// The frame over the middle of the bar.
    frame: bool,
}

/// What of the gauge fits on a view `view_w` game pixels across when the player
/// list reaches `list_right` (0 while it is closed).
///
/// With nothing in the way the bar is the measured 480, as wide as the view
/// allows and never below [`BAR_HALF_MIN`]: that is every ordinary view, including
/// the lead's own fullscreen 1080p, where the layout was confirmed to look right.
/// Continuum was only ever measured at a view wide enough that its list cannot
/// reach the centre, so it never had to decide what to do when it does, and there
/// is no reference for it; everything below is ours.
///
/// The list is drawn over the HUD, so a gauge that reaches it is a gauge with a
/// hole in it, and a narrow view or a wide list view makes that happen: a
/// twelve-character name at scale 2 on a 1280-wide window did it, and so does the
/// full view on a 1280-wide window at scale 1. So the bar gives way, symmetrically
/// because staying centred is the one thing about it that is not negotiable, down
/// to [`BAR_HALF_MIN`]. When the list reaches so far that even that does not fit,
/// the bar is left out rather than drawn under the list; the energy number at the
/// top right still reads it, and closing the list brings the bar back.
fn gauge(view_w: f32, list_right: f32) -> Gauge {
    let centre = (view_w / 2.0).floor();
    if list_right <= 0.0 {
        return Gauge {
            bar_half: Some(BAR_HALF.min(centre).max(BAR_HALF_MIN)),
            frame: true,
        };
    }
    let room = centre - list_right - STATBOX_GAP;
    Gauge {
        bar_half: (room >= BAR_HALF_MIN).then_some(BAR_HALF.min(room)),
        frame: room >= FRAME_HALF,
    }
}

fn draw_energy(s: &Sandbox, c: &Canvas, r: &mut dyn Quads) -> f32 {
    let me = s.me();
    let a = &s.art;
    let settings = &s.world.settings.ships[me.kind as usize];
    let white = [1.0; 4];
    let g = a.gradient;
    let max_possible = settings.maximum_energy.max(1) as f32;
    let ship_max = me.stats.max_energy.max(1) as f32;
    let energy = me.energy.max(0) as f32 / 1000.0;
    let frac = (energy / ship_max).clamp(0.0, 1.0);
    let layout = &s.hud_layout;

    // Where the gauge goes and how wide: as measured while its slot is the
    // client's, else centred in the slot at the slot's width.
    let (center_x, top, bar_half, frame) = match layout.moved(Slot::EnergyBar) {
        None => {
            let fit = gauge(c.view_w, statbox_right(s));
            ((c.view_w / 2.0).floor(), 0.0, fit.bar_half, fit.frame)
        }
        Some(m) => {
            let fit = pinned_gauge(m, statbox_drawn(s));
            ((m.x + m.w / 2) as f32, m.y as f32, fit.bar_half, fit.frame)
        }
    };
    let center_y = top + 14.0;
    let bar_half = bar_half.filter(|_| g.w > 0 && layout.drawn(Slot::EnergyBar));
    if let Some(half) = bar_half {
        // Background track, current-max track, then the pulsing energy bar.
        let top_w = ship_max / max_possible * half;
        c.ui(
            r,
            g.frame(1, 1, 5),
            center_x - half,
            center_y - 4.0,
            Some((half * 2.0, 2.0)),
            white,
        );
        c.ui(
            r,
            g.frame(1, 1, 0),
            center_x - top_w,
            center_y - 4.0,
            Some((top_w * 2.0, 2.0)),
            white,
        );
        let row = if frac > 0.5 {
            0
        } else if frac > 0.25 {
            1
        } else {
            2
        };
        let bar = anim_frame(g, 1, 1, row * 14, 14, 1.4, s.clock);
        let w = (frac * top_w).round();
        c.ui(r, bar, center_x - w, center_y, Some((w * 2.0, 6.0)), white);
    }
    if a.hlthbar.w > 0 && frame && layout.drawn(Slot::EnergyBar) {
        c.ui(
            r,
            a.hlthbar.frame(116, 28, 0),
            center_x - FRAME_HALF,
            top,
            None,
            white,
        );
    }

    // Energy number, right-aligned at the top right.
    if a.engyfont.w > 0 && layout.drawn(Slot::EnergyNumber) {
        let r = &mut layout.scaled(Slot::EnergyNumber, c, &mut *r);
        let (dx, dy) = layout.offset(Slot::EnergyNumber);
        let mut value = energy as u32;
        let mut i = 1.0;
        loop {
            c.ui(
                r,
                a.engyfont.frame(16, 24, value % 10),
                c.view_w - i * 16.0 + dx,
                dy,
                None,
                white,
            );
            value /= 10;
            i += 1.0;
            if value == 0 {
                break;
            }
        }
    }
    // `energy_below`'s half width: the slot's `w // 2`, and 0 while it is
    // not shown (lua-client-api, "Refs").
    match &layout.resolved {
        Some(r) => oss_sandbox::hud_slots::energy_half_width(r) as f32,
        None => bar_half.unwrap_or(0.0),
    }
}

/// Icon index in `Icons.bm2` for the gun indicator, or `None` without guns.
fn gun_icon(me: &Ship) -> Option<u32> {
    if me.guns == 0 {
        return None;
    }
    let mut start = 0;
    if me.has(cap::MULTIFIRE) {
        start = if me.multifire { 3 } else { 6 };
    }
    if me.has(cap::BOUNCING_BULLETS) {
        start += 9;
    }
    Some(start + me.guns as u32 - 1)
}

fn bomb_icon(me: &Ship) -> Option<u32> {
    if me.bombs == 0 {
        return None;
    }
    let start = 18
        + match (me.has(cap::PROXIMITY), me.shrapnel > 0) {
            (false, false) => 0,
            (true, false) => 3,
            (false, true) => 6,
            (true, true) => 9,
        };
    Some(start + me.bombs as u32 - 1)
}

fn draw_items(s: &Sandbox, c: &Canvas, r: &mut dyn Quads) {
    let a: &Art = &s.art;
    let me = s.me();
    let white = [1.0; 4];
    if a.icons.w == 0 || !me.is_alive() {
        return;
    }
    let layout = &s.hud_layout;
    let icon = |i: u32| a.icons.frame(26, 24, i);
    // Thin "empty slot" markers cut from the icon sheet.
    let empty_left = a.icons.sub(152, 120, 4, 24);
    let empty_right = a.icons.sub(78, 120, 4, 24);
    let y_top = icons_top(c);
    // Where each column starts and which way it runs: down from its
    // measured place while its slot is the client's, else from the slot's
    // corner, across when it is turned into a row.
    let start = |slot: Slot, x: f32| match layout.moved(slot) {
        None => (x, y_top, false),
        Some(m) => (m.x as f32, m.y as f32, layout.row(slot)),
    };
    let step = |row: bool, x: &mut f32, y: &mut f32| {
        if row {
            *x += ICON_PITCH;
        } else {
            *y += ICON_PITCH;
        }
    };

    // Left column: counted items.
    if layout.drawn(Slot::Items) {
        let r = &mut layout.scaled(Slot::Items, c, &mut *r);
        let (mut x, mut y, row) = start(Slot::Items, 0.0);
        let items = &me.items;
        for (count, index) in [
            (items.bursts, 30),
            (items.repels, 31),
            (items.decoys, 40),
            (items.thors, 41),
            (items.bricks, 42),
            (items.rockets, 43),
            (items.portals, 46),
        ] {
            if count > 0 {
                c.ui(r, icon(index), x, y, None, white);
                if count > 1 && a.icondoor.w > 0 {
                    // Beside the icon in the column; in a row, where the next
                    // icon is 25 along, inside its own bottom-right corner.
                    let (tx, ty) = if row { (15.0, 11.0) } else { ITEM_COUNT_AT };
                    c.ui(
                        r,
                        a.icondoor.frame(11, 13, count.min(10) as u32),
                        x + tx,
                        y + ty,
                        None,
                        white,
                    );
                }
            } else {
                c.ui(r, empty_left, x, y, None, white);
            }
            step(row, &mut x, &mut y);
        }
    }

    // Right column: guns, bombs, then the four toggles.
    if layout.drawn(Slot::Weapons) {
        let r = &mut layout.scaled(Slot::Weapons, c, &mut *r);
        let (mut x, mut y, row) = start(Slot::Weapons, c.view_w - ICON_W);
        let mut slot = |index: Option<u32>, x: &mut f32, y: &mut f32| {
            match index {
                Some(i) => c.ui(r, icon(i), *x, *y, None, white),
                None => c.ui(r, empty_right, *x + 22.0, *y, None, white),
            }
            step(row, x, y);
        };
        slot(gun_icon(me), &mut x, &mut y);
        slot(bomb_icon(me), &mut x, &mut y);
        for (capability, bit, on_icon) in [
            (cap::STEALTH, toggle::STEALTH, 32),
            (cap::CLOAK, toggle::CLOAK, 34),
            (cap::XRADAR, toggle::XRADAR, 36),
            (cap::ANTIWARP, toggle::ANTIWARP, 38),
        ] {
            let index = me
                .has(capability)
                .then(|| if me.is_on(bit) { on_icon } else { on_icon + 1 });
            slot(index, &mut x, &mut y);
        }
    }
}

/// Timed effects with time left, under the energy digits.
fn draw_effects(s: &Sandbox, c: &Canvas, r: &mut dyn Quads) {
    let a: &Art = &s.art;
    let me = s.me();
    let white = [1.0; 4];
    if a.icons.w == 0 || !me.is_alive() || !s.hud_layout.drawn(Slot::Effects) {
        return;
    }
    let r = &mut s.hud_layout.scaled(Slot::Effects, c, r);
    let (dx, dy) = s.hud_layout.offset(Slot::Effects);
    let right = c.view_w + dx;
    let tick = s.world.tick;
    let settings = &s.world.settings.ships[me.kind as usize];
    let secs = |end: u32| end.wrapping_sub(tick) as f32 / 100.0;
    let mut timed = |sheet: Region, y: f32, label: String| {
        let n = sheet.frame_count(16, 16);
        if n > 0 {
            c.ui(
                r,
                anim_frame(sheet, 16, 16, 0, n, 1.0, s.clock),
                right - 16.0,
                y + dy - 8.0,
                None,
                white,
            );
        }
        c.text_right(r, right - 18.0, y + dy - 4.0, color::YELLOW, &label);
    };
    if active(tick, me.shield_end_tick) {
        let total = settings.shields_time.max(1) as f32 / 100.0;
        timed(
            a.shield,
            85.0,
            format!("{}%", (secs(me.shield_end_tick) / total * 100.0) as u32),
        );
    }
    if active(tick, me.super_end_tick) {
        timed(
            a.superpower,
            101.0,
            format!("{:.1}", secs(me.super_end_tick)),
        );
    }
    if let Some((_, end)) = me.portal {
        timed(a.warppnt, 133.0, format!("{:.1}", secs(end)));
    }
    if active(tick, me.rocket_end_tick) {
        c.text_right(
            r,
            right - 18.0,
            145.0 + dy,
            color::YELLOW,
            &format!("Rocket {:.1}", secs(me.rocket_end_tick)),
        );
    }
    if active(tick, me.shutdown_end_tick) {
        c.text_right(r, right - 18.0, 157.0 + dy, color::RED, "Engines shut down");
    }
}

fn ensure_radar(s: &mut Sandbox, r: &mut Renderer, view_w: u32) {
    let revision = s.map_revision;
    // Radar:MapZoomFactor: the whole map is (screen width * 8 / zoom) pixels across,
    // as in nullspace.
    let zoom = s.map_zoom().unwrap_or(DEFAULT_MAP_ZOOM).max(1);
    let full_dim = (view_w * 8 / zoom).clamp(64, 4096);
    if s.radar.as_ref().is_some_and(|rd| {
        rd.built_for == view_w && rd.revision == revision && rd.full_dim == full_dim
    }) {
        return;
    }
    let pixels = radar_image(&s.world.map, full_dim);
    match &mut s.radar {
        Some(rd) if rd.full_dim == full_dim => {
            r.update_texture(rd.texture, &pixels);
            rd.built_for = view_w;
            rd.revision = revision;
        }
        Some(rd) => {
            r.recreate_texture(rd.texture, full_dim, full_dim, &pixels);
            *rd = RadarCache {
                texture: rd.texture,
                full_dim,
                built_for: view_w,
                revision,
            };
        }
        None => {
            let texture = r.create_texture(full_dim, full_dim, &pixels);
            s.radar = Some(RadarCache {
                texture,
                full_dim,
                built_for: view_w,
                revision,
            });
        }
    }
}

/// The top of the line over a radar someone moved, whose top is at `y` and
/// side `dim`: 16 above it, as measured for the classic radar, unless that
/// is off the top of the screen (a radar pinned to the top), when it goes
/// just under the radar instead.
fn radar_text_y(y: f32, dim: f32) -> f32 {
    if y >= 16.0 { y - 16.0 } else { y + dim + 4.0 }
}

/// Whether the radar is on screen: Esc+F4 turns the small one off, and Alt
/// shows the whole map either way.
pub(super) fn radar_shown(s: &Sandbox) -> bool {
    (s.display.radar && s.hud_layout.shown(Slot::Radar)) || s.big_radar
}

fn draw_radar(s: &mut Sandbox, c: &Canvas, r: &mut dyn Quads) {
    if !radar_shown(s) || !(s.big_radar || s.hud_layout.drawn(Slot::Radar)) {
        return;
    }
    // The radar's picture is a texture of its own: built on the renderer,
    // and left out where there is none (a test's recorder).
    if let Some(gpu) = r.renderer() {
        ensure_radar(s, gpu, c.view_w as u32);
    }
    let Some(radar) = s.radar.as_ref() else {
        return;
    };
    let full = radar.full_dim as f32;
    let me = s.me();
    let to_radar = |px: f32| px * full / 16384.0;
    // The whole map while Alt is held; otherwise about a sixth of the screen
    // width, as in Continuum. Both from the bottom-right corner.
    let (dim, x0, y0) = radar_at(s, c.view_w, c.view_h, s.big_radar);
    let (min_x, min_y) = if s.big_radar {
        (0.0, 0.0)
    } else {
        // Centred on the camera (your ship, or the spectator view).
        let p = oss_sim::Vec2::new(c.cam.0 as i32, c.cam.1 as i32);
        let min_x = (to_radar(p.x as f32) - dim / 2.0)
            .floor()
            .clamp(0.0, (full - dim).max(0.0));
        let min_y = (to_radar(p.y as f32) - dim / 2.0)
            .floor()
            .clamp(0.0, (full - dim).max(0.0));
        (min_x, min_y)
    };
    if dim < 8.0 {
        return;
    }
    // Radar texels per screen pixel (1 for the small radar).
    let k = if s.big_radar { full / dim } else { 1.0 };
    let region = if s.big_radar {
        Region {
            x: 0,
            y: 0,
            w: radar.full_dim,
            h: radar.full_dim,
        }
    } else {
        Region {
            x: min_x as u32,
            y: min_y as u32,
            w: dim as u32,
            h: dim as u32,
        }
    };
    c.ui_tex(r, radar.texture, region, x0, y0, Some((dim, dim)), [1.0; 4]);
    if !s.big_radar {
        // Where Continuum puts it, measured: right-aligned to the radar's own right
        // edge (not the screen's), with the glyph row's top 16px above the radar.
        // This used to be `view_w - 5` and `-14`, which put the run one pixel right
        // and two pixels low; reference 9 is the top-left of this very run, so the
        // two have to agree.
        let text_y = if s.hud_layout.moved(Slot::Radar).is_some() {
            radar_text_y(y0, dim)
        } else {
            y0 - 16.0
        };
        c.text_right(r, x0 + dim, text_y, color::WHITE, &s.radar_line);
    }

    if s.cosmetics.radar_view
        && let Some((bx, by, bw, bh)) =
            radar_view_box(c.cam, s.world_view, full, (min_x, min_y), k, dim)
    {
        let col = [1.0, 1.0, 1.0, 0.45];
        let (x, y) = (x0 + bx, y0 + by);
        c.rect(r, x, y, bw, 1.0, col);
        c.rect(r, x, y + bh - 1.0, bw, 1.0, col);
        c.rect(r, x, y, 1.0, bh, col);
        c.rect(r, x + bw - 1.0, y, 1.0, bh, col);
    }

    let mut dot = |px: f32, py: f32, size: f32, rgba: [f32; 4]| {
        let (rx, ry) = ((to_radar(px) - min_x) / k, (to_radar(py) - min_y) / k);
        if rx >= 0.0 && ry >= 0.0 && rx < dim - 1.0 && ry < dim - 1.0 {
            c.rect(r, x0 + rx.floor(), y0 + ry.floor(), size, size, rgba);
        }
    };
    for g in s.world.greens() {
        dot(
            g.x as f32 * 16.0 + 8.0,
            g.y as f32 * 16.0 + 8.0,
            2.0,
            [0.2, 0.9, 0.2, 1.0],
        );
    }
    // Ships: you blink yellow, team yellow, enemies blue (stealth hides enemies
    // unless your X-radar is on).
    let blink = (s.clock * 2.5).fract() < 0.5;
    let xradar = s.xradar();
    for ship in &s.world.ships {
        if !ship.is_alive() {
            continue;
        }
        let is_me = ship.id == me.id;
        if (is_me && !blink) || (!is_me && ship.is_on(toggle::STEALTH) && !xradar) {
            continue;
        }
        let (x, y) = ship.pos.to_f32();
        let marks = s.palette.marks();
        let rgba = if s.radar_flagger(ship.id) {
            marks.flagger
        } else if ship.freq == me.freq {
            marks.team
        } else {
            marks.enemy
        };
        dot(x, y, 2.0, rgba);
    }
    // Ship:SeeBombLevel / SeeMines: bombs and mines your ship can see on radar.
    if !s.spectating {
        let ship = &s.world.settings.ships[me.kind as usize % 8];
        for pr in &s.world.projectiles {
            let seen = match pr.kind {
                oss_sim::ProjectileKind::Bomb => {
                    ship.see_bomb_level > 0 && pr.level + 1 >= ship.see_bomb_level
                }
                oss_sim::ProjectileKind::Mine => ship.see_mines,
                _ => false,
            };
            if seen {
                let (x, y) = pr.pos.to_f32();
                dot(x, y, 2.0, s.palette.marks().weapon);
            }
        }
    }
    // Soccer:BallLocation: free balls always show.
    if s.world.settings.soccer.ball_location {
        for b in s.balls.balls.iter().flatten() {
            if b.state != super::balls::BallState::Carried {
                let (x, y) = b.pixels();
                dot(x as f32, y as f32, 2.0, s.palette.marks().ball);
            }
        }
    }

    // Border.
    let b = [0.45, 0.45, 0.5, 1.0];
    c.rect(r, x0 - 1.0, y0 - 1.0, dim + 2.0, 1.0, b);
    c.rect(r, x0 - 1.0, y0 + dim, dim + 2.0, 1.0, b);
    c.rect(r, x0 - 1.0, y0, 1.0, dim, b);
    c.rect(r, x0 + dim, y0, 1.0, dim, b);
}

/// Where the status panel's top left is: (screen width − 84, 5), moved with
/// the `status` slot.
fn panel_at(s: &Sandbox, c: &Canvas) -> (f32, f32) {
    let (dx, dy) = s.hud_layout.offset(Slot::Status);
    (c.view_w - PANEL_W + dx, PANEL_TOP + dy)
}

/// The status panel at the top right, Continuum's display (`disp.bm2`):
/// frequency, flags carried and team flags, and bounty in `led` digits. Drawn
/// before the energy number, which sits over its top band. Not while
/// spectating, as the energy number.
fn draw_panel(s: &Sandbox, c: &Canvas, r: &mut dyn Quads) {
    if s.spectating {
        return;
    }
    let me = s.me();
    let a = &s.art;
    let layout = &s.hud_layout;
    let r = &mut layout.scaled(Slot::Status, c, r);
    let (left, top) = panel_at(s, c);
    // The band belongs with the energy number: drawn only while both are
    // the client's, unmoved, and not boxed apart.
    let band = !s.hud.boxed
        && layout.offset(Slot::Status) == (0.0, 0.0)
        && layout.offset(Slot::EnergyNumber) == (0.0, 0.0)
        && layout.drawn(Slot::EnergyNumber);
    let from = if band { 0.0 } else { PANEL_BAND };
    let panel = a
        .disp
        .sub(0, from as u32, PANEL_W as u32, (PANEL_H - from) as u32);
    c.ui(r, panel, left, top + from, None, [1.0; 4]);
    if a.led.w > 0 {
        let freq = u32::from(me.freq);
        let bounty = me.bounty;
        let carried = s.carried_flags();
        let held = s.flags.owned_by(me.freq) as u32;
        for ((x, y, cells), value) in [
            (FREQ_CELLS, freq),
            (FLAG_CELLS, carried),
            (TEAM_FLAG_CELLS, held),
            (BOUNTY_CELLS, bounty),
        ] {
            draw_led(c, r, a.led, left + x, top + y, cells, value);
        }
    }
}

/// The status lines shown now, which the panel has no cell for: the row of
/// cells each is drawn beside, its colour and its text. Recording is by the
/// frequency, the drop timer by the flags, the crown by the bounty.
fn status_lines(s: &Sandbox) -> Vec<((f32, f32, u32), u32, String)> {
    let mut lines = Vec::new();
    if s.carried_flags() > 0
        && let Some(secs) = s.flag_time_left()
    {
        let line = format!("Flag drop {}:{:02}", secs as u32 / 60, secs as u32 % 60);
        lines.push((FLAG_CELLS, color::YELLOW, line));
    }
    if s.recording() {
        lines.push((FREQ_CELLS, color::RED, "REC".to_string()));
    }
    if s.is_replay() {
        lines.push((FREQ_CELLS, color::GREEN, "REPLAY".to_string()));
    }
    if let Some(secs) = s.crown_time_left() {
        let line = format!("Crown {}:{:02}", secs as u32 / 60, secs as u32 % 60);
        lines.push((BOUNTY_CELLS, color::YELLOW, line));
    }
    lines
}

/// The status lines, right-aligned 4 left of the panel.
fn draw_status(s: &Sandbox, c: &Canvas, r: &mut dyn Quads) {
    let r = &mut s.hud_layout.scaled(Slot::Status, c, r);
    let (left, top) = panel_at(s, c);
    for (cells, colour, line) in status_lines(s) {
        c.text_right(r, left - 4.0, top + cells.1 - 1.0, colour, &line);
    }
}

/// The widest status line shown now, in HUD units, if any.
fn widest_status_line(s: &Sandbox) -> Option<i32> {
    status_lines(s)
        .iter()
        .map(|(_, _, line)| 8 * line.chars().count() as i32)
        .max()
}

/// Boxed HUD: what the status part draws in its slot `rect`, for its box
/// (oss-client#633). The panel at the slot's right end (not while
/// `spectating`), and left of it the widest line shown, `widest` wide, if
/// any: not the whole slot, whose room on the left is kept for lines that
/// are not there.
fn status_reach(rect: Rect, spectating: bool, widest: Option<i32>) -> Rect {
    let panel_x = rect.x + rect.w - PANEL_W as i32;
    let left = widest.map_or(panel_x, |w| panel_x - 4 - w);
    let right = if spectating {
        panel_x - 4
    } else {
        rect.x + rect.w
    };
    Rect::new(left, rect.y, (right - left).max(0), rect.h)
}

/// `value` in `led` digits, right-aligned in `cells` cells from `x`: blank
/// cells stay empty, and a value with more digits than cells shows the
/// largest that fits (9999 in four).
fn draw_led(c: &Canvas, r: &mut dyn Quads, led: Region, x: f32, y: f32, cells: u32, value: u32) {
    let mut value = value.min(10u32.pow(cells) - 1);
    let mut cell = cells;
    while cell > 0 {
        cell -= 1;
        c.ui(
            r,
            led.frame(LED_W as u32, LED_H as u32, value % 10),
            x + cell as f32 * LED_W,
            y,
            None,
            [1.0; 4],
        );
        value /= 10;
        if value == 0 {
            break;
        }
    }
}

fn draw_messages(s: &Sandbox, c: &Canvas, r: &mut dyn Quads) {
    let me = s.me();
    if s.hud_layout.drawn(Slot::Status) {
        draw_status(s, c, r);
    }
    if !me.is_alive() && !s.spectating {
        let msg = "You have been destroyed";
        c.text(
            r,
            ((c.view_w - msg.len() as f32 * 8.0) / 2.0).floor(),
            (c.view_h / 2.0 - 40.0).floor(),
            color::RED,
            msg,
        );
    }
    // The present mode is the renderer's; a recorder has none.
    let present = r
        .renderer()
        .map_or_else(String::new, |gpu| format!("{:?}", gpu.present_mode));
    if let Some(line) = fps_line(
        s.fps_view,
        s.fps(),
        s.ping_ms(),
        c.scale,
        &present,
        s.world.tick,
    ) {
        c.text(
            r,
            4.0,
            fps_line_y(fps_list_bottom(s, c.view_w)),
            color::WHITE,
            &line,
        );
    }
    if s.fps_view == FpsView::Net {
        draw_net_graph(c, r, s, fps_line_y(fps_list_bottom(s, c.view_w)) + LINE);
    }
    if s.fps_view == FpsView::Detail {
        // How often the game is updated and drawn: in a browser the two differ,
        // and a player reporting choppy flying can read both from here.
        let y = fps_line_y(fps_list_bottom(s, c.view_w)) + LINE;
        c.text(r, 4.0, y, color::WHITE, &s.pacing().line());
    }
}

/// Height of one text line.
const LINE: f32 = 12.0;

/// Height of each of the net graph's two bar strips.
const STRIP: f32 = 20.0;

/// The net graph under the frame-rate line, from `top`: its figures, then the
/// last minute as bars (see [`super::netgraph`]).
fn draw_net_graph(c: &Canvas, r: &mut dyn Quads, s: &Sandbox, top: f32) {
    let Some(graph) = s.net_graph() else {
        c.text(r, 4.0, top, color::WHITE, "net: offline");
        return;
    };
    let lines = graph.lines();
    for (i, line) in lines.iter().enumerate() {
        c.text(r, 4.0, top + i as f32 * LINE, color::WHITE, line);
    }
    let y0 = top + lines.len() as f32 * LINE + 2.0;
    c.rect(
        r,
        4.0,
        y0,
        super::netgraph::HISTORY as f32,
        STRIP * 2.0 + 2.0,
        [0.0, 0.0, 0.0, 0.6],
    );
    for (x, y, w, h, color) in super::netgraph::bars(graph, STRIP, &s.palette.graph()) {
        c.rect(r, 4.0 + x, y0 + y, w, h, color);
    }
}

/// The bottom of the player list where it pushes the frame-rate line (and
/// the net graph and the spectating line under it) down: what
/// [`fps_line_y`] takes. The list's own corner while its slot is the
/// client's, as always. A list someone moved or hid pushes the line only
/// while it is drawn at the top left, where the line goes, and on its
/// rows; anywhere else the line keeps its place at the top.
pub(super) fn fps_list_bottom(s: &Sandbox, view_w: f32) -> f32 {
    if s.hud_layout.moved(Slot::StatBox).is_none() {
        return s.statbox_corner.1;
    }
    match statbox_drawn(s) {
        Some((x, y, _, h))
            if x < view_w / 2.0 && y < fps_line_y(0.0) + fps_block_height(s.fps_view) =>
        {
            y + h
        }
        _ => 0.0,
    }
}

/// How far below the frame-rate line the F12 block reaches, for whatever is
/// drawn under it: one line, or the net graph's figures and bars as well.
pub(super) fn fps_block_height(view: FpsView) -> f32 {
    match view {
        FpsView::Net => LINE * 5.0 + 2.0 + STRIP * 2.0 + 2.0,
        FpsView::Detail => LINE * 2.0,
        _ => LINE,
    }
}

/// What the frame-rate key shows. Each press moves to the next.
///
/// The line used to be one thing: `260 fps  scale 1x  Mailbox  tick 842498`.
/// Two of those four words mean something only to whoever wrote the renderer,
/// and the lead, reading it as a player, asked what "Mailbox tick" was. So a
/// first press now shows what a player can act on -- how smooth the game is
/// running and how far away the zone is -- and the rest waits behind a second
/// press, where whoever is chasing a fault will look for it. A key rather than
/// a settings box, because the people who want the detail are the ones who
/// will press a key twice, and nobody else meets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FpsView {
    /// Nothing on screen.
    #[default]
    Off,
    /// Frames per second, and the ping online.
    Plain,
    /// The plain line, then the pixel scale, how frames reach the screen, and
    /// the game's tick count.
    Detail,
    /// The plain line, and under it the net graph: ping, jitter, loss, traffic
    /// in and out, the packets carrying positions split by encoding, and your own
    /// position updates and their rate, with the last minute as bars (see
    /// [`super::netgraph`]).
    Net,
}

impl FpsView {
    /// The view the next press of the key shows.
    pub fn next(self) -> Self {
        match self {
            FpsView::Off => FpsView::Plain,
            FpsView::Plain => FpsView::Detail,
            FpsView::Detail => FpsView::Net,
            FpsView::Net => FpsView::Off,
        }
    }
}

/// The frame-rate line for `view`, or `None` when it is off.
///
/// `ping_ms` is `None` offline and while no round trip has been measured, and
/// is then left out rather than shown as a guess. It is measured to 10 ms, so
/// anything quicker is shown as under that rather than as nought. `present` is how finished frames reach the screen (vsync, or
/// one of the modes that do not wait for it), which is what decides whether
/// the frame rate is capped at the display's.
fn fps_line(
    view: FpsView,
    fps: f32,
    ping_ms: Option<u64>,
    scale: f32,
    present: &str,
    tick: u32,
) -> Option<String> {
    let mut line = format!("{fps:.0} fps");
    match ping_ms {
        Some(ms) if ms < 10 => line += "  ping <10 ms",
        Some(ms) => line += &format!("  ping {ms} ms"),
        None => {}
    }
    match view {
        FpsView::Off => None,
        FpsView::Plain | FpsView::Net => Some(line),
        FpsView::Detail => Some(format!(
            "{line}  scale {scale}x  present {present}  tick {tick}"
        )),
    }
}

/// The radar view box: the part of the map on screen, as `(x, y, w, h)` in
/// screen pixels from the radar's top-left corner, clipped to the radar.
///
/// `cam` is the camera centre and `view` the world view in game pixels, after
/// the zone's view cap; `full` the radar image's size for the whole 16384-pixel
/// map; `min` the radar texel at the radar's corner; `k` radar texels per
/// screen pixel; `dim` the radar's side. It outlines only what is already on
/// screen, so it shows nothing the cap hides. `None` when nothing of it is on
/// the radar or the view is unknown.
pub(super) fn radar_view_box(
    cam: (f32, f32),
    view: (f32, f32),
    full: f32,
    min: (f32, f32),
    k: f32,
    dim: f32,
) -> Option<(f32, f32, f32, f32)> {
    if view.0 <= 0.0 || view.1 <= 0.0 || k <= 0.0 {
        return None;
    }
    let to = |px: f32, m: f32| ((px * full / 16384.0 - m) / k).round();
    let x0 = to(cam.0 - view.0 / 2.0, min.0).max(0.0);
    let y0 = to(cam.1 - view.1 / 2.0, min.1).max(0.0);
    let x1 = to(cam.0 + view.0 / 2.0, min.0).min(dim);
    let y1 = to(cam.1 + view.1 / 2.0, min.1).min(dim);
    // at least 2 pixels each way, so the outline is a box and not a dot
    (x1 - x0 >= 2.0 && y1 - y0 >= 2.0).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// Where the F12 frame-rate line is drawn, given the bottom edge of the player
/// list (`0.0` while the list is hidden).
///
/// It used to be a fixed `y = 30`, which is **exactly** the second row of the
/// player list: `BORDER + HEADER_HEIGHT + 1 + ROW` in [`super::statbox`] is
/// `3 + 14 + 1 + 12`. The list is drawn after this, so online -- where there is
/// always more than one player -- the second name was painted straight over the
/// frame rate, and F12 looked as though it did nothing. Measured on 2026-11-17
/// against a local zone with three other players: "122 fps" came out as "bot2ps".
/// Offline there is only ever one row, so the sandbox showed it perfectly, which
/// is why reading the code twice did not find this.
pub(super) fn fps_line_y(statbox_bottom: f32) -> f32 {
    /// Where it sits with no player list under it: the old place.
    const TOP: f32 = 30.0;
    /// Clear of the list's bottom border.
    const GAP: f32 = 4.0;
    if statbox_bottom > 0.0 {
        statbox_bottom + GAP
    } else {
        TOP
    }
}

/// Builds the whole-map radar image, `dim`×`dim` RGBA. Colours match Continuum's radar.
pub fn radar_image(map: &TileMap, dim: u32) -> Vec<u8> {
    const BG: [u8; 4] = [10, 25, 10, 255];
    let color = |id: u8| -> [u8; 4] {
        match id {
            0 | tile::FLAG | 242.. => BG,
            tile::SAFE => [24, 82, 24, 255],
            tile::GOAL => [255, 57, 8, 255],
            tile::FIRST_DOOR..=tile::LAST_DOOR => [173, 173, 173, 255],
            _ => [90, 90, 90, 255],
        }
    };
    let n = dim as usize;
    let mut out = vec![0u8; n * n * 4];
    for px in out.as_chunks_mut::<4>().0 {
        *px = BG;
    }
    if dim < 1024 {
        // Downsampling: draw every non-empty tile so thin walls are never lost.
        for y in 0..1024u32 {
            let dy = (y * dim / 1024) as usize;
            for x in 0..1024u32 {
                let id = map.get(x as i32, y as i32);
                if id == 0 || id == tile::FLAG || id > 241 {
                    continue;
                }
                let i = (dy * n + (x * dim / 1024) as usize) * 4;
                out[i..i + 4].copy_from_slice(&color(id));
            }
        }
    } else {
        for gy in 0..dim {
            let y = gy * 1024 / dim;
            for gx in 0..dim {
                let id = map.get((gx * 1024 / dim) as i32, y as i32);
                let i = (gy as usize * n + gx as usize) * 4;
                out[i..i + 4].copy_from_slice(&color(id));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::statbox;

    /// The column item rows continue, from the HUD as the sandbox lays it out
    /// (`item_column`), at the smallest window and a large one: the `items`
    /// slot's rect while the client draws its own item column, wherever the
    /// player puts it and turned or not; none while the player is dead or
    /// spectating, or the slot is hidden or drawn by its owner; and the chat
    /// lines while they are shown. The art is the client's (`item_art`).
    #[test]
    fn item_rows_follow_the_hud_s_own_item_column() {
        use oss_sandbox::hud_slots::{Claim, Draw, How, Rank};
        use oss_sandbox::item_rows::Rect as Spot;
        let spot = |r: Rect| Spot {
            x: r.x as f64,
            y: r.y as f64,
            w: r.w as f64,
            h: r.h as f64,
        };
        let art = Art {
            icons: Region {
                x: 0,
                y: 0,
                w: 234,
                h: 144,
            },
            icondoor: Region {
                x: 0,
                y: 200,
                w: 132,
                h: 26,
            },
            ..Default::default()
        };
        for size in [(640u32, 480u32), (1440, 900)] {
            let c = Canvas::new(&art, TextureId::for_test(0), size, 1, (0.0, 0.0));
            let fresh = || {
                let mut s = crate::game::sandbox::Sandbox::for_test();
                s.art = art.clone();
                s
            };
            let laid_out = |s: &mut Sandbox| {
                s.lay_out_frame(&c);
                item_column(s, &c)
            };
            let top = icons_top(&c) as f64;

            // As the client puts it: under nothing, at the left edge.
            let mut s = fresh();
            let col = laid_out(&mut s);
            assert_eq!((col.width, col.height), (size.0 as f64, size.1 as f64));
            assert_eq!(col.frame, ITEM_FRAME);
            let items = col.items.expect("drawn");
            assert_eq!(
                items.at,
                Spot {
                    x: 0.0,
                    y: top,
                    w: 26.0,
                    h: 175.0
                },
                "{size:?}"
            );
            assert!(!items.row);
            let chat = s.hud_layout.rect(Slot::Chat).expect("chat");
            assert_eq!(col.chat, Some(spot(chat)), "{size:?}: the chat lines");
            let a = item_art(&s, &c);
            assert_eq!(a.marker, art.icons.sub(152, 120, 4, 24), "the empty slot");
            assert_eq!((a.tab, a.atlas, a.row), (art.icondoor, c.atlas, false));

            // Moved by the player.
            let mut s = fresh();
            s.hud.pins.insert(
                "items".into(),
                crate::config::parse_pin("at=tl,300,40").unwrap(),
            );
            let items = laid_out(&mut s).items.expect("drawn");
            assert_eq!(
                items.at,
                Spot {
                    x: 300.0,
                    y: 40.0,
                    w: 26.0,
                    h: 175.0
                },
                "{size:?}"
            );

            // Turned into a row: along, and the art's tab goes inside.
            let mut s = fresh();
            s.hud.pins.insert(
                "items".into(),
                crate::config::parse_pin("at=bl,0,-80 row").unwrap(),
            );
            let items = laid_out(&mut s).items.expect("drawn");
            assert!(items.row, "{size:?}");
            assert_eq!((items.at.w, items.at.h), (175.0, 26.0));
            assert_eq!(items.at, spot(s.hud_layout.rect(Slot::Items).unwrap()));
            assert!(item_art(&s, &c).row);

            // At scale 2 the rows are the item frame twice over, as the
            // column's own icons are (lua-client-api 0.21.0).
            let mut s = fresh();
            s.hud.pins.insert(
                "items".into(),
                crate::config::parse_pin("at=tl,300,40 scale=2").unwrap(),
            );
            let col = laid_out(&mut s);
            assert_eq!(
                (col.items.unwrap().at.w, col.items.unwrap().at.h),
                (52.0, 350.0)
            );
            assert_eq!(
                col.frame,
                (2.0 * ITEM_FRAME.0, 2.0 * ITEM_FRAME.1),
                "{size:?}"
            );

            // Dead, then spectating: no column, the chat still there.
            let mut s = fresh();
            let i = s.me_index();
            s.world.ships[i].state = oss_sim::ShipState::Dead { respawn_tick: 0 };
            let col = laid_out(&mut s);
            assert!(col.items.is_none() && col.chat.is_some(), "{size:?}: dead");
            let mut s = fresh();
            s.spectating = true;
            assert!(laid_out(&mut s).items.is_none(), "{size:?}: spectating");

            // Hidden by the player.
            let mut s = fresh();
            s.hud
                .pins
                .insert("items".into(), crate::config::parse_pin("hidden").unwrap());
            assert!(laid_out(&mut s).items.is_none(), "{size:?}: hidden");

            // Taken by a pack that draws it itself, or hides it; one that
            // takes it and lets the client draw it keeps the rows.
            for (draw, kept) in [
                (Draw::Own, false),
                (Draw::Hidden, false),
                (Draw::Classic, true),
            ] {
                let mut s = fresh();
                s.lay_out_frame(&c);
                let (classic, _) = s.classic_hud(&c);
                let state = State {
                    claims: vec![Claim {
                        pack: "test.items".into(),
                        rank: Rank::Pack,
                        slot: Slot::Items,
                        how: How {
                            draw,
                            place: Some(oss_sandbox::hud_slots::Place {
                                anchor: Anchor::TL,
                                dx: 200,
                                dy: 30,
                            }),
                            ..How::default()
                        },
                    }],
                    ..State::default()
                };
                s.hud_layout = Layout::new(classic, &state);
                let items = item_column(&s, &c).items;
                assert_eq!(items.is_some(), kept, "{size:?}: taken, {draw:?}");
                if kept {
                    assert_eq!((items.unwrap().at.x, items.unwrap().at.y), (200.0, 30.0));
                }
            }

            // The chat lines hidden: no chat to keep clear of.
            let mut s = fresh();
            s.hud
                .pins
                .insert("chat".into(), crate::config::parse_pin("hidden").unwrap());
            let col = laid_out(&mut s);
            assert!(
                col.chat.is_none() && col.items.is_some(),
                "{size:?}: chat hidden"
            );
        }
    }

    /// Item rows (oss-client#609) at the smallest window and a large one:
    /// with the column where the client puts it, the first row is just under
    /// its seventh item, in the frame the client draws an empty item slot
    /// with, and the count tab is the frame and place of its own items'
    /// counts. With the column moved by the player, or turned, they follow.
    #[test]
    fn item_rows_continue_the_client_s_item_column_in_its_own_art() {
        use oss_sandbox::item_rows::{Column, Items, Placed, Rect as Spot};
        let art = Art {
            icons: Region {
                x: 0,
                y: 0,
                w: 234,
                h: 144,
            },
            icondoor: Region {
                x: 0,
                y: 200,
                w: 132,
                h: 26,
            },
            ..Default::default()
        };
        let empty_left = art.icons.sub(152, 120, 4, 24);
        for size in [(640, 480), (1440, 900)] {
            let c = Canvas::new(&art, TextureId::for_test(0), size, 1, (0.0, 0.0));
            let top = icons_top(&c) as f64;
            let classic = Spot {
                x: 0.0,
                y: top,
                w: ICON_W as f64,
                h: (ITEM_ICONS * ICON_PITCH) as f64,
            };
            let moved = Spot {
                x: 500.0,
                y: 60.0,
                w: ICON_W as f64,
                h: (ITEM_ICONS * ICON_PITCH) as f64,
            };
            let turned = Spot {
                x: 100.0,
                y: 300.0,
                w: (ITEM_ICONS * ICON_PITCH) as f64,
                h: ICON_W as f64,
            };
            for (items, row, first) in [
                (classic, false, (0.0, top + 175.0)),
                (moved, false, (500.0, 235.0)),
                (turned, true, (275.0, 301.0)),
            ] {
                let column = Column {
                    width: size.0 as f64,
                    height: size.1 as f64,
                    items: Some(Items { at: items, row }),
                    frame: ITEM_FRAME,
                    chat: None,
                };
                let at = column.place(0).expect("on screen");
                assert_eq!((at.x, at.y), first, "{size:?} {items:?}");
                let next = column.place(1).unwrap();
                if row {
                    assert_eq!((next.x, next.y), (at.x + 26.0, at.y), "touching, along");
                } else {
                    assert_eq!((next.x, next.y), (at.x, at.y + 25.0), "touching, down");
                }
                let art = super::super::packs::ItemArt {
                    atlas: c.atlas,
                    marker: empty_left,
                    tab: art.icondoor,
                    row,
                };
                for (tab, dim) in [(Some(3), false), (Some(14), true), (None, false)] {
                    let mut rec = crate::game::view::Recorder::default();
                    item_row_frame(&c, &mut rec, art, &Placed { at, dim, tab });
                    let (x, y) = (at.x as f32, at.y as f32);
                    let alpha = if dim { 0.5 } else { 1.0 };
                    let marker = &rec.quads[0];
                    assert_eq!(marker.region, empty_left, "the client's empty slot");
                    assert_eq!(marker.rect, [x, y, 4.0, 24.0]);
                    assert_eq!(marker.color, [1.0, 1.0, 1.0, alpha]);
                    match tab {
                        Some(n) => {
                            let q = &rec.quads[1];
                            let (tx, ty) = if row { ROW_COUNT_AT } else { ITEM_COUNT_AT };
                            assert_eq!(
                                q.region,
                                art.tab.frame(11, 13, n.min(10)),
                                "its own count frames"
                            );
                            assert_eq!(
                                q.rect,
                                [x + tx, y + ty, 11.0, 13.0],
                                "where its own counts go"
                            );
                            assert_eq!(q.color[3], alpha);
                        }
                        None => assert_eq!(rec.quads.len(), 1, "no tab"),
                    }
                }
                // In a column at scale 2, a row's marker and tab are
                // twice their size, from the row's top left.
                let twice = Spot {
                    x: at.x,
                    y: at.y,
                    w: 2.0 * ITEM_FRAME.0,
                    h: 2.0 * ITEM_FRAME.1,
                };
                let mut rec = crate::game::view::Recorder::default();
                let row_at = Placed {
                    at: twice,
                    dim: false,
                    tab: Some(3),
                };
                item_row_frame(&c, &mut rec, art, &row_at);
                let (x, y) = (at.x as f32, at.y as f32);
                assert_eq!(rec.quads[0].rect, [x, y, 8.0, 48.0], "the marker");
                let (tx, ty) = if row { ROW_COUNT_AT } else { ITEM_COUNT_AT };
                assert_eq!(
                    rec.quads[1].rect,
                    [x + 2.0 * tx, y + 2.0 * ty, 22.0, 26.0],
                    "the tab"
                );
            }
        }
    }

    /// Every view the player list can be in, laid out the way the game lays it out,
    /// each with the right edge the game would publish for it (`statbox_right`).
    ///
    /// The players are the worst case for width: the longest names, a squad that
    /// fills its column, and scores of every length up to ten digits.
    fn every_list_view() -> Vec<(statbox::View, f32)> {
        let players: Vec<statbox::Entry> = (0..4)
            .map(|i| statbox::Entry {
                pid: i,
                name: "LongNamedPilot".into(),
                squad: "LongSquad10".into(),
                freq: i % 2,
                kill_points: 10i32.pow(i as u32 * 3),
                flag_points: 1_000_000_000,
                wins: 12_345,
                losses: 6_789,
                flags: 1_234,
                ..Default::default()
            })
            .collect();
        let mut views = Vec::new();
        let mut list = statbox::StatBox::default();
        // F2 walks the views and ends on Hidden, which has no width.
        loop {
            if let Some(l) = list.layout(0, &players) {
                // `Sandbox::draw_statbox`: the corner is the rectangle's right
                // edge, which is `x + w` plus the three pixels it is drawn wider by.
                let (x, _, w, _) = l.rect;
                views.push((list.view, x + w + 3.0));
            }
            list.cycle();
            if list.view == statbox::View::default() {
                break;
            }
        }
        views
    }

    /// "A tiny bit of overlap with the energy bar and the player name/score/
    /// squad area." The first time it was a long name on a narrow view; the second
    /// time it was the full view, 452 across, on a window of the ordinary size. The
    /// rule that holds both, and every list view added later: **whatever the list
    /// is, and however wide the view, the gauge does not reach it.** Swept over
    /// every view at every width from nothing to 8K, because a fix for the cases
    /// somebody has seen is how this came back.
    #[test]
    fn the_energy_gauge_never_reaches_the_player_list() {
        let views = every_list_view();
        assert!(views.len() >= 6, "every view but the hidden one: {views:?}");
        for (view, right) in views {
            for width in 0..=7680 {
                let view_w = width as f32;
                let centre = (view_w / 2.0).floor();
                let fit = gauge(view_w, right);
                if let Some(half) = fit.bar_half {
                    assert!(
                        centre - half >= right,
                        "{view:?} on a {width}-wide view: the bar starts at {} and the list ends at {right}",
                        centre - half
                    );
                    assert!(
                        (BAR_HALF_MIN..=BAR_HALF).contains(&half),
                        "{view:?} {width}"
                    );
                }
                if fit.frame {
                    assert!(
                        centre - FRAME_HALF >= right,
                        "{view:?} on a {width}-wide view: the frame starts at {} and the list ends at {right}",
                        centre - FRAME_HALF
                    );
                }
            }
        }
    }

    /// The other half of the rule, which the sweep above cannot say: the gauge
    /// gives way only where it has to. The measured 480 stays on every view and
    /// every list that leave room for it, and a list wider than the room is the
    /// only thing that makes the bar leave.
    #[test]
    fn the_energy_gauge_keeps_its_measured_width_wherever_it_fits() {
        for (view, right) in every_list_view() {
            // The client area it was measured at, and fullscreen 1080p: every
            // view, the widest included, leaves the bar alone.
            for width in [1888.0, 1920.0, 2560.0] {
                assert_eq!(
                    gauge(width, right),
                    Gauge {
                        bar_half: Some(BAR_HALF),
                        frame: true
                    },
                    "{view:?} on {width}"
                );
            }
        }
        // Nothing open, nothing in the way: the measured bar however small the
        // window, which is what it always was.
        for width in [1920.0, 960.0, 640.0, 200.0, 0.0] {
            let fit = gauge(width, 0.0);
            assert!(fit.frame, "{width}");
            assert!(fit.bar_half.is_some_and(|h| h >= BAR_HALF_MIN), "{width}");
        }
        assert_eq!(gauge(1280.0, 0.0).bar_half, Some(BAR_HALF));
        assert_eq!(gauge(0.0, 0.0).bar_half, Some(BAR_HALF_MIN));
    }

    /// The two reproductions, by the numbers they were seen at.
    #[test]
    fn the_two_ways_the_energy_bar_met_the_player_list() {
        let views = every_list_view();
        let right_of = |v| views.iter().find(|(w, _)| *w == v).expect("view").1;

        // Seen: a long name, 1280 at scale 2 -- a 640-pixel view -- in the default
        // view. The bar is squeezed, not dropped.
        let names = gauge(640.0, right_of(statbox::View::Names));
        assert!(names.bar_half.is_some_and(|h| h < BAR_HALF), "{names:?}");
        assert!(names.frame);

        // Seen: the full view on the default 1280-wide window at scale 1. The
        // bar ran from 400 to 880 and the list ends at 458. It is squeezed and
        // still there, still centred, and now clear.
        let full = right_of(statbox::View::Full);
        assert_eq!(full, 458.0, "the full view is 452 across plus its border");
        let half = gauge(1280.0, full)
            .bar_half
            .expect("room for a smaller bar");
        assert!(half < BAR_HALF);
        assert!(640.0 - half >= full + STATBOX_GAP);

        // And at scale 2 the full view reaches past the middle of the screen, so
        // there is no honest place for a centred bar: it is left out, not drawn
        // under the list.
        let squeezed = gauge(640.0, full);
        assert_eq!(squeezed.bar_half, None);
        assert!(!squeezed.frame);
    }

    /// Holding Alt drew the whole-zone map in the middle of the screen. Both
    /// original clients grow it out of the small radar instead, so its
    /// bottom-right corner is the small radar's, on every screen size.
    #[test]
    fn the_whole_zone_map_grows_from_the_small_radars_corner() {
        for (w, h) in [
            (640.0, 480.0),
            (1024.0, 768.0),
            (1280.0, 800.0),
            (1920.0, 1080.0),
        ] {
            let (small, sx, sy) = radar_place(w, h, false);
            let (big, bx, by) = radar_place(w, h, true);
            assert_eq!((bx + big, by + big), (sx + small, sy + small), "{w}x{h}");
            assert!(big > small, "{w}x{h}: it grows");
            assert!(bx >= 0.0 && by >= 0.0, "{w}x{h}: and stays on the screen");
            assert_eq!(
                big,
                (w.min(h) - 40.0).floor(),
                "{w}x{h}: the same size as before"
            );
        }
    }

    #[test]
    fn radar_keeps_thin_walls_when_downsampling() {
        let mut map = TileMap::empty();
        map.set(500, 500, 1);
        let img = radar_image(&map, 512);
        let i = (250 * 512 + 250) * 4;
        assert_eq!(&img[i..i + 4], &[90, 90, 90, 255]);
    }

    #[test]
    fn the_clock_above_the_radar_reads_like_continuum() {
        assert_eq!(clock_text(15, 7), "3:07pm");
        assert_eq!(clock_text(9, 30), "9:30am");
        assert_eq!(clock_text(12, 0), "12:00pm", "noon is 12pm, not 0pm");
        assert_eq!(clock_text(23, 59), "11:59pm");
        // nullspace prints "0:07am" here; see `clock_text`.
        assert_eq!(clock_text(0, 7), "12:07am", "midnight is 12am, not 0am");
    }

    #[test]
    fn the_radar_line_is_the_clock_then_the_map_square() {
        // Two spaces between them, as nullspace's format string has.
        let line = radar_text(0.0, 0.0);
        let (clock, square) = line.split_once("  ").expect("clock then square");
        assert!(clock.ends_with("am") || clock.ends_with("pm"), "{clock}");
        assert!(clock.contains(':'), "{clock}");
        assert_eq!(square, "A1");
    }

    fn layout_at(size: (u32, u32), pins: &[(&str, &str)]) -> (Layout, ScreenRefs, ScreenRefs) {
        let art = crate::game::art::Art::default();
        let s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), size, 1, (0.0, 0.0));
        let (classic, chat_top) = s.classic_hud(&c);
        let state = State {
            pins: pins
                .iter()
                .map(|(part, pin)| (part.to_string(), crate::config::parse_pin(pin).unwrap()))
                .collect(),
            ..State::default()
        };
        let layout = Layout::new(classic, &state);
        let refs = screen_refs(&c, (0.0, 0.0), chat_top, false, "4:53pm  A1");
        let mut moved = refs;
        layout.move_refs(&mut moved);
        (layout, refs, moved)
    }

    /// The classic HUD's slots, as the client draws its parts: a snapshot at
    /// two common sizes. With nothing pinned or taken every slot is the
    /// client's, so every part is drawn from its own arithmetic as before
    /// (no offset, nothing hidden) and no LVZ reference moves.
    #[test]
    fn the_classic_hud_is_laid_out_as_drawn() {
        let r = Rect::new;
        for (size, want) in [
            (
                (1920, 1080),
                [
                    r(720, 0, 480, 28),
                    r(1856, 0, 64, 24),
                    r(1766, 77, 154, 92),
                    r(1704, 29, 216, 44),
                    r(0, 496, 26, 175),
                    r(1894, 496, 26, 150),
                    r(1594, 754, 320, 320),
                    r(0, 0, 0, 0),
                    r(0, 932, 1588, 144),
                    r(768, 480, 384, 12),
                ],
            ),
            (
                (1280, 720),
                [
                    r(400, 0, 480, 28),
                    r(1216, 0, 64, 24),
                    r(1126, 77, 154, 92),
                    r(1064, 29, 216, 44),
                    r(0, 291, 26, 175),
                    r(1254, 291, 26, 150),
                    r(1062, 502, 212, 212),
                    r(0, 0, 0, 0),
                    r(0, 608, 1060, 108),
                    r(448, 300, 384, 12),
                ],
            ),
        ] {
            let (layout, refs, moved) = layout_at(size, &[]);
            assert_eq!(layout.classic.rects, want, "{size:?}");
            assert_eq!(layout.classic.screen, (size.0 as i32, size.1 as i32));
            // Parts drawn at the radar and stat box sit clear of each other.
            let shown: Vec<_> = want.iter().filter(|r| r.w > 0).collect();
            for (i, a) in shown.iter().enumerate() {
                for b in &shown[i + 1..] {
                    assert!(!a.overlaps(b), "{size:?}: {a:?} and {b:?}");
                }
            }
            for slot in Slot::ALL {
                assert_eq!(layout.moved(slot), None, "{slot:?}");
                assert!(layout.drawn(slot) && !layout.row(slot), "{slot:?}");
                assert_eq!(layout.offset(slot), (0.0, 0.0), "{slot:?}");
            }
            assert_eq!(moved, refs, "{size:?}: no reference moves");
        }
    }

    /// The player list squeezes the gauge where the client puts it, and
    /// stops squeezing it once the player moves it out of the gauge's band;
    /// and `energy_below`'s half width is the slot's `w // 2` either way,
    /// the frame's half when only the frame fits.
    #[test]
    fn a_moved_player_list_no_longer_squeezes_the_gauge() {
        use oss_sandbox::hud_slots::energy_half_width;
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        // A list reaching to 562: 70 of room, too little for the bar
        // (BAR_HALF_MIN), enough for the frame.
        s.statbox_corner = (562.0, 100.0);
        s.statbox_rect = Some((0.0, 0.0, 562.0, 100.0));
        let (classic, _) = s.classic_hud(&c);
        assert_eq!(
            classic.rects[Slot::EnergyBar as usize],
            Rect::new(582, 0, 116, 28)
        );
        let layout = Layout::new(classic, &State::default());
        assert_eq!(energy_half_width(layout.resolved.as_ref().unwrap()), 58);
        // Pinned to the bottom left, out of the gauge's way: the whole bar.
        let mut state = State::default();
        state.pins.insert(
            "stat_box".into(),
            crate::config::parse_pin("at=bl,0,0").unwrap(),
        );
        s.hud_layout = Layout::new(classic, &state);
        let (classic, _) = s.classic_hud(&c);
        assert_eq!(
            classic.rects[Slot::EnergyBar as usize],
            Rect::new(400, 0, 480, 28)
        );
        // Pinned to the top right, where it once took the gauge away.
        state.pins.insert(
            "stat_box".into(),
            crate::config::parse_pin("at=tr,0,0").unwrap(),
        );
        s.hud_layout = Layout::new(classic, &state);
        let (classic, _) = s.classic_hud(&c);
        assert_eq!(classic.rects[Slot::EnergyBar as usize].w, 480);
        // Hidden, it takes nothing.
        state.pins.insert(
            "stat_box".into(),
            crate::config::parse_pin("hidden").unwrap(),
        );
        s.hud_layout = Layout::new(classic, &state);
        assert_eq!(s.classic_hud(&c).0.rects[Slot::EnergyBar as usize].w, 480);
        // Still in the band from the left: it still squeezes.
        state.pins.insert(
            "stat_box".into(),
            crate::config::parse_pin("at=tl,0,10").unwrap(),
        );
        s.hud_layout = Layout::new(classic, &state);
        assert_eq!(s.classic_hud(&c).0.rects[Slot::EnergyBar as usize].w, 116);
        // Pinned in the band, then closed (F2): nothing there to make room for.
        state.pins.insert(
            "stat_box".into(),
            crate::config::parse_pin("at=tl,600,0").unwrap(),
        );
        s.statbox_corner = (0.0, 0.0);
        s.statbox_rect = None;
        let (closed, _) = s.classic_hud(&c);
        s.hud_layout = Layout::new(closed, &state);
        assert_eq!(s.classic_hud(&c).0.rects[Slot::EnergyBar as usize].w, 480);
    }

    /// A pinned part moves, resizes or turns as the pin says, and the LVZ
    /// references on it go with it; the others stay where they were measured.
    #[test]
    fn pins_move_parts_and_their_refs() {
        let (layout, refs, moved) = layout_at(
            (1280, 720),
            &[
                ("radar", "at=bl,0,0"),
                ("energy_bar", "half=100"),
                ("items", "row"),
                ("chat", "lines=4 at=tc,0,40"),
                ("status", "hidden"),
            ],
        );
        // The radar in the bottom-left corner: its corner reference and its
        // text, which keeps its place against the radar's top right.
        assert_eq!(layout.moved(Slot::Radar), Some(Rect::new(0, 508, 212, 212)));
        assert_eq!(moved[8], (0.0, 508.0));
        assert_eq!(moved[9], (refs[9].0 - 1062.0, refs[9].1 + 6.0));
        // A narrower energy bar stays centred: its reference doesn't move.
        assert_eq!(
            layout.moved(Slot::EnergyBar),
            Some(Rect::new(540, 0, 200, 28))
        );
        assert_eq!(moved[6], refs[6]);
        // Items across from the left edge's middle, references on the row.
        assert!(layout.row(Slot::Items));
        assert_eq!(layout.moved(Slot::Items), Some(Rect::new(0, 365, 175, 26)));
        assert_eq!((moved[4], moved[5]), ((175.0, 365.0), (175.0, 391.0)));
        // Four chat lines, 40 below the top centre.
        assert_eq!(layout.moved(Slot::Chat), Some(Rect::new(110, 40, 1060, 48)));
        assert_eq!(moved[7], (110.0, 40.0));
        // Hidden: not drawn, its fixed-size box offset by nothing.
        assert!(!layout.drawn(Slot::Status) && !layout.shown(Slot::Status));
        // The rest are classic, as measured.
        for i in [0, 1, 2, 3, 10, 11] {
            assert_eq!(moved[i], refs[i], "reference {i}");
        }
    }

    /// The full player list (about 455 across) on a 1024x768 HUD leaves the
    /// classic gauge no room at all. An energy bar pinned to the bottom is
    /// out of the list's way: it keeps the measured 480 and its frame, on
    /// the screen, wherever along the bottom it is pinned.
    #[test]
    fn a_pinned_energy_bar_is_not_squeezed_by_a_list_it_does_not_meet() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1024, 768), 1, (0.0, 0.0));
        s.statbox_rect = Some((0.0, 0.0, 455.0, 100.0));
        s.statbox_corner = (455.0, 100.0);
        let (classic, _) = s.classic_hud(&c);
        assert_eq!(
            classic.rects[Slot::EnergyBar as usize].w,
            0,
            "no room up top"
        );
        for (pin, x) in [("at=bl,0,0", 0), ("at=bc,0,0", 272), ("at=br,0,0", 544)] {
            s.hud
                .pins
                .insert("energy_bar".into(), crate::config::parse_pin(pin).unwrap());
            // The first frame after pinning, then the next, laid out from it.
            for _ in 0..2 {
                let (classic, _) = s.classic_hud(&c);
                s.hud_layout = Layout::new(classic, &s.hud_state());
            }
            let m = s.hud_layout.moved(Slot::EnergyBar).expect("pinned");
            assert_eq!(m, Rect::new(x, 740, 480, 28), "{pin}");
            let fit = pinned_gauge(m, statbox_drawn(&s));
            assert_eq!(
                fit,
                Gauge {
                    bar_half: Some(BAR_HALF),
                    frame: true
                },
                "{pin}"
            );
            let frame_x = (m.x + m.w / 2) as f32 - FRAME_HALF;
            assert!(
                frame_x >= 0.0 && frame_x + 2.0 * FRAME_HALF <= 1024.0,
                "{pin}"
            );
        }
    }

    /// A pinned gauge gives way to the list only where the list is on its
    /// rows and reaches into it, from whichever side; a slot with no width
    /// draws no frame either.
    #[test]
    fn a_pinned_energy_bar_gives_way_only_where_the_list_meets_it() {
        let bar = Rect::new(300, 0, 480, 28);
        let whole_bar = Gauge {
            bar_half: Some(240.0),
            frame: true,
        };
        assert_eq!(pinned_gauge(bar, None), whole_bar);
        // Below the bar's rows, or short of it: nothing taken.
        assert_eq!(
            pinned_gauge(bar, Some((0.0, 28.0, 700.0, 100.0))),
            whole_bar
        );
        assert_eq!(pinned_gauge(bar, Some((0.0, 0.0, 290.0, 100.0))), whole_bar);
        // From the left into it: squeezed about its centre, 540.
        assert_eq!(
            pinned_gauge(bar, Some((0.0, 0.0, 400.0, 100.0))),
            Gauge {
                bar_half: Some(132.0),
                frame: true
            }
        );
        // From the right, close to the middle: the frame alone does not fit.
        assert_eq!(
            pinned_gauge(bar, Some((600.0, 10.0, 300.0, 100.0))),
            Gauge {
                bar_half: None,
                frame: false
            }
        );
        // No width, no gauge: neither the bar nor a frame hanging off it.
        assert_eq!(
            pinned_gauge(Rect::new(0, 0, 0, 28), None),
            Gauge {
                bar_half: None,
                frame: false
            }
        );
    }

    /// A radar pinned to the top of the screen has no room for its line
    /// above it: the line, and LVZ reference 9 with it, go just under the
    /// radar. Packs' `radar_text` keeps the spec's classic offset, 16 above
    /// the radar's top right, wherever the line is drawn. Anywhere else the
    /// line stays 16 above, as measured, and the two agree.
    #[test]
    fn a_radar_at_the_top_has_its_line_under_it() {
        for (pin, y) in [("at=tr,0,0", 0), ("at=tl,0,10", 10)] {
            let (layout, _, moved) = layout_at((1280, 720), &[("radar", pin)]);
            let m = layout.moved(Slot::Radar).expect("pinned");
            assert_eq!((m.y, m.h), (y, 212), "{pin}");
            assert_eq!(radar_text_y(m.y as f32, 212.0), (y + 216) as f32, "{pin}");
            assert_eq!(moved[9].1, (y + 216) as f32, "{pin}");
            assert!(moved[9].1 >= 0.0);
            // What packs read keeps the spec's classic offset, 16 above.
            let published = layout.pack_refs(moved);
            assert_eq!(published[9].1, (y - 16) as f32, "{pin}");
            assert_eq!(published[9].0, moved[9].0, "{pin}");
            for i in (0..12).filter(|&i| i != 9) {
                assert_eq!(published[i], moved[i], "{pin}: reference {i}");
            }
        }
        let (layout, refs, moved) = layout_at((1280, 720), &[("radar", "at=bl,0,0")]);
        assert_eq!(layout.moved(Slot::Radar).unwrap().y, 508);
        assert_eq!(moved[9].1, 492.0);
        assert_eq!(moved[9].1, refs[9].1 + 6.0, "the classic offset");
        assert_eq!(layout.pack_refs(moved), moved, "the same for packs");
    }

    /// A chat slot `lines` high shows that many rows, the last on the
    /// slot's last line.
    #[test]
    fn a_moved_chat_shows_as_many_rows_as_its_lines() {
        for lines in [1, 4, 16] {
            let slot = Rect::new(110, 40, 1060, lines * 12);
            let (x, last, cols, rows) = chat_in_slot(slot);
            assert_eq!(rows, lines as usize);
            assert_eq!(x, 110.0);
            assert_eq!(last, (40 + lines * 12 - 12) as f32, "the last row's top");
            assert_eq!(cols, 132);
            // The first row's top is the slot's top.
            assert_eq!(last - (rows as f32 - 1.0) * CHAT_LINE, 40.0);
        }
    }

    /// A list pinned to the bottom right was laid out, while it was closed,
    /// from an empty box: opened, it is placed by its own size at once, on
    /// the screen, not a frame later.
    #[test]
    fn a_pinned_list_is_on_the_screen_the_frame_it_opens() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        s.hud.pins.insert(
            "stat_box".into(),
            crate::config::parse_pin("at=br,0,0").unwrap(),
        );
        // Closed (its views go round to closed): laid out from nothing.
        for _ in 0..8 {
            s.lay_out_frame(&c);
            if s.statbox_rect.is_none() {
                break;
            }
            s.statbox.cycle();
        }
        assert_eq!(s.statbox_rect, None);
        // Opened: laid out from the box it is drawn at this frame.
        s.statbox.cycle();
        s.lay_out_frame(&c);
        let (x0, y0, w, h) = s.statbox_rect.expect("open");
        assert_eq!(
            s.hud_layout.offset(Slot::StatBox),
            (1280.0 - w - x0, 720.0 - h - y0)
        );
        let (x, y, w, h) = statbox_drawn(&s).expect("drawn");
        assert_eq!((x + w, y + h), (1280.0, 720.0), "flush in the corner");
    }

    /// A sandbox on a 1280x720 HUD whose `led` and `disp` sheets are at
    /// known places, laid out with `pins`, and what its status part draws.
    fn status_drawn(
        pins: &[(&str, &str)],
        spectating: bool,
        freq: u16,
        bounty: u32,
        team_flags: u16,
    ) -> (Vec<crate::game::view::Recorded>, Layout) {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        s.art.led = Region {
            x: 0,
            y: 0,
            w: 70,
            h: 10,
        };
        s.art.disp = Region {
            x: 100,
            y: 0,
            w: 84,
            h: 68,
        };
        let me = s.me_index();
        s.world.ships[me].freq = freq;
        s.world.ships[me].bounty = bounty;
        for id in 0..team_flags {
            s.flags.location(id, 10, 10, freq);
        }
        s.spectating = spectating;
        for (part, pin) in pins {
            s.hud
                .pins
                .insert(part.to_string(), crate::config::parse_pin(pin).unwrap());
        }
        let (classic, _) = s.classic_hud(&c);
        s.hud_layout = Layout::new(classic, &s.hud_state());
        let mut rec = crate::game::view::Recorder::default();
        draw_panel(&s, &c, &mut rec);
        draw_status(&s, &c, &mut rec);
        (rec.quads, s.hud_layout.clone())
    }

    /// Where each quad went and from which part of the atlas.
    fn placed(quads: &[crate::game::view::Recorded]) -> Vec<(Region, [f32; 2])> {
        quads
            .iter()
            .map(|q| (q.region, [q.rect[0], q.rect[1]]))
            .collect()
    }

    fn digit(d: u32) -> Region {
        Region {
            x: d * 7,
            y: 0,
            w: 7,
            h: 10,
        }
    }

    /// The panel at the top right, its band behind the energy number, and
    /// the numbers right-aligned in its cells: frequency, flags carried and
    /// team flags, bounty. Blank cells stay empty, and a bounty of more than
    /// four digits shows 9999 (oss-client#626).
    #[test]
    fn the_status_panel_puts_led_digits_in_its_cells() {
        let (quads, _) = status_drawn(&[], false, 12, 123_456, 3);
        let (left, top) = (1280.0 - 84.0, 5.0);
        let mut want = vec![(
            Region {
                x: 100,
                y: 0,
                w: 84,
                h: 68,
            },
            [left, top],
        )];
        // Frequency 12 in the last two of four cells.
        want.push((digit(2), [left + 44.0 + 21.0, top + 28.0]));
        want.push((digit(1), [left + 44.0 + 14.0, top + 28.0]));
        // No flags carried, three held by the team: each in its pair's
        // last cell.
        want.push((digit(0), [left + 37.0 + 7.0, top + 40.0]));
        want.push((digit(3), [left + 58.0 + 7.0, top + 40.0]));
        // The bounty, capped at four nines.
        for i in (0..4).rev() {
            want.push((digit(9), [left + 44.0 + 7.0 * i as f32, top + 52.0]));
        }
        assert_eq!(placed(&quads), want);
    }

    /// The panel is the `status` slot's: it follows the slot when the player
    /// moves it, keeping its band only while the energy number is also where
    /// the client puts it; hidden, it is not drawn at all.
    #[test]
    fn the_status_panel_follows_its_slot() {
        let under_band = Region {
            x: 100,
            y: 24,
            w: 84,
            h: 44,
        };
        // The energy number hidden: the band goes with it.
        let (quads, _) = status_drawn(&[("energy_number", "hidden")], false, 0, 0, 0);
        assert_eq!(placed(&quads)[0], (under_band, [1196.0, 29.0]));
        // The panel moved: drawn at the slot's right end, without the band.
        let (quads, layout) = status_drawn(&[("status", "at=tl,300,200")], false, 0, 0, 0);
        let slot = layout.rect(Slot::Status).unwrap();
        assert_eq!((slot.w, slot.h), (216, 44));
        let at = [(slot.x + slot.w - 84) as f32, slot.y as f32];
        assert_eq!(placed(&quads)[0], (under_band, at));
        // Frequency 0: one digit, in the last of its four cells.
        assert_eq!(
            placed(&quads)[1].1,
            [at[0] + 44.0 + 21.0, at[1] - 24.0 + 28.0]
        );
        // Hidden: the slot is not drawn, so `draw_messages` skips the part.
        let (_, layout) = status_drawn(&[("status", "hidden")], false, 3, 3, 0);
        assert!(!layout.drawn(Slot::Status));
    }

    /// The HUD draws the status panel before the energy number, so the
    /// number's digits are over the panel's band, not under it.
    #[test]
    fn the_energy_number_is_drawn_over_the_panels_band() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        let engyfont = Region {
            x: 200,
            y: 0,
            w: 160,
            h: 24,
        };
        let disp = Region {
            x: 100,
            y: 0,
            w: 84,
            h: 68,
        };
        (s.art.engyfont, s.art.disp) = (engyfont, disp);
        let (classic, _) = s.classic_hud(&c);
        s.hud_layout = Layout::new(classic, &s.hud_state());
        let mut rec = crate::game::view::Recorder::default();
        draw(&mut s, &c, &mut rec);
        let inside = |q: &crate::game::view::Recorded, r: Region| {
            q.region.x >= r.x && q.region.x < r.x + r.w && q.region.y < r.y + r.h
        };
        let panel = rec.quads.iter().position(|q| q.region == disp);
        let digits: Vec<usize> = (0..rec.quads.len())
            .filter(|&i| inside(&rec.quads[i], engyfont))
            .collect();
        let panel = panel.expect("the panel, with its band");
        assert!(!digits.is_empty(), "the energy number is drawn");
        assert!(
            digits.iter().all(|&i| i > panel),
            "{panel} before {digits:?}"
        );
        // And the band is under the digits: they share the top right.
        let q = &rec.quads[digits[0]];
        assert!(q.rect[0] >= 1280.0 - 84.0 && q.rect[1] < 5.0 + 24.0);
    }

    /// A scaled status part (lua-client-api 0.21.0): at scale 2 every quad
    /// of the panel, its `led` digits and its lines is the scale-1 quad
    /// grown twice about the slot's top left, on whole pixels, so each
    /// pixel of the sheet's art is an exact 2 by 2 square; and the panel
    /// fills the slot's rect, twice its size.
    #[test]
    fn a_scaled_status_part_is_drawn_at_its_whole_scale() {
        let (one, l1) = status_drawn(&[("status", "at=tl,300,200")], false, 12, 345, 3);
        let (two, l2) = status_drawn(&[("status", "at=tl,300,200 scale=2")], false, 12, 345, 3);
        let (r1, r2) = (
            l1.rect(Slot::Status).unwrap(),
            l2.rect(Slot::Status).unwrap(),
        );
        assert_eq!((r2.x, r2.y), (r1.x, r1.y), "the same top left");
        assert_eq!((r2.w, r2.h), (2 * r1.w, 2 * r1.h));
        assert_eq!((l1.scale(Slot::Status), l2.scale(Slot::Status)), (1, 2));
        assert_eq!(one.len(), two.len());
        let (ox, oy) = (r1.x as f32, r1.y as f32);
        for (a, b) in one.iter().zip(&two) {
            assert_eq!(a.region, b.region, "the same art");
            let want = [
                ox + (a.rect[0] - ox) * 2.0,
                oy + (a.rect[1] - oy) * 2.0,
                a.rect[2] * 2.0,
                a.rect[3] * 2.0,
            ];
            assert_eq!(b.rect, want);
            assert!(b.rect.iter().all(|v| v.fract() == 0.0), "{:?}", b.rect);
        }
        // a digit is its 7 x 10 cell at twice the size
        let d = two
            .iter()
            .find(|q| q.region == digit(2))
            .expect("the frequency's 2");
        assert_eq!((d.rect[2], d.rect[3]), (14.0, 20.0));
        // the panel (without the band, the slot being moved) fills the
        // slot's right end, down to its bottom
        let panel = two[0].rect;
        assert_eq!(panel[0] + panel[2], (r2.x + r2.w) as f32);
        assert_eq!(panel[1] + panel[3], (r2.y + r2.h) as f32);
    }

    /// The energy number at scale 3, as a pack may ask for it: its
    /// `engyfont` digits three times their 16 x 24, right-aligned in the
    /// slot's rect.
    #[test]
    fn a_scaled_energy_number_grows_its_digits() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        let engyfont = Region {
            x: 200,
            y: 0,
            w: 160,
            h: 24,
        };
        s.art.engyfont = engyfont;
        s.hud.pins.insert(
            "energy_number".into(),
            crate::config::parse_pin("at=tc,0,40 scale=3").unwrap(),
        );
        let (classic, _) = s.classic_hud(&c);
        s.hud_layout = Layout::new(classic, &s.hud_state());
        let slot = s.hud_layout.rect(Slot::EnergyNumber).unwrap();
        let mut rec = crate::game::view::Recorder::default();
        draw(&mut s, &c, &mut rec);
        let digits: Vec<_> = rec
            .quads
            .iter()
            .filter(|q| q.region.x >= engyfont.x && q.region.x < engyfont.x + engyfont.w)
            .collect();
        assert!(!digits.is_empty(), "the energy number is drawn");
        for q in &digits {
            assert_eq!((q.rect[2], q.rect[3]), (48.0, 72.0), "{:?}", q.rect);
            assert_eq!(q.rect[1], slot.y as f32, "at the slot's top");
        }
        let right = digits
            .iter()
            .map(|q| q.rect[0] + q.rect[2])
            .fold(0.0, f32::max);
        assert_eq!(right, (slot.x + slot.w) as f32, "right-aligned in it");
    }

    /// Boxed HUD boxes a scaled part round what it draws: the status box at
    /// scale 2 is the scale-1 box's reach grown twice about the slot's top
    /// left, with the same padding.
    #[test]
    fn boxed_hud_boxes_a_scaled_part_round_what_it_draws() {
        let box_at = |pin: &str| {
            let art = crate::game::art::Art::default();
            let mut s = crate::game::sandbox::Sandbox::for_test();
            let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
            s.hud.boxed = true;
            s.hud
                .pins
                .insert("status".into(), crate::config::parse_pin(pin).unwrap());
            for _ in 0..2 {
                let (classic, _) = s.classic_hud(&c);
                s.lay_out_hud(classic);
            }
            let rect = s.hud_layout.rect(Slot::Status).unwrap();
            let b = boxes(&s)
                .into_iter()
                .find(|(k, _)| *k == Slot::Status)
                .map(|(_, b)| b)
                .expect("the status part is boxed");
            (rect, b)
        };
        let (r1, b1) = box_at("at=tl,300,200");
        let (r2, b2) = box_at("at=tl,300,200 scale=2");
        assert_eq!((r1.x, r1.y), (r2.x, r2.y));
        let reach1 = box_of(b1, -BOX_PAD);
        let want = box_of(grown(reach1, (r1.x, r1.y), 2), BOX_PAD);
        assert_eq!(b2, want);
        assert_eq!((b2.w, b2.h), (b1.w + reach1.w, b1.h + reach1.h));
    }

    /// While spectating the panel is not drawn, as the energy number is not.
    #[test]
    fn the_status_panel_is_not_drawn_while_spectating() {
        let (quads, _) = status_drawn(&[], true, 5, 5, 2);
        assert!(quads.is_empty(), "{quads:?}");
    }

    /// By default nothing covers the energy number (oss-client#626): its
    /// slot covers the digits it draws, the status panel's slot is clear of
    /// it, and a pack's panel placed at the top, where those parts are, is
    /// moved clear of the energy bar and the three top-right parts. Only the
    /// player may put something over them. With the gauge's art, as the
    /// game and the pack creator's live stage draw it (the default art has
    /// none, and leaves the bar no width), with the player list closed and
    /// open at the top left: at 764 x 428 with the list open, a panel at
    /// `tr` −8,8 or `tc` 0,8 has no free place along its edge, and takes
    /// the nearest free place (lua-client-api 0.23.0, oss-client#634)
    /// rather than the corner stack over the energy number.
    #[test]
    fn by_default_nothing_covers_the_energy_number() {
        use oss_sandbox::hud_slots::{Anchor, Panel, Place, State};
        let mut art = crate::game::art::Art::default();
        art.gradient.w = 1;
        art.hlthbar.w = 1;
        let lists = [None, Some((0.0, 0.0, 150.0, 60.0))];
        for (size, list) in [(764, 428), (1528, 857), (1920, 1080)]
            .into_iter()
            .flat_map(|size| lists.map(|list| (size, list)))
        {
            let mut s = crate::game::sandbox::Sandbox::for_test();
            s.art.gradient.w = 1;
            s.art.hlthbar.w = 1;
            s.statbox_rect = list;
            s.statbox_corner = list.map_or((0.0, 0.0), |(x, y, w, h)| (x + w, y + h));
            let c = Canvas::new(&art, TextureId::for_test(0), size, 1, (0.0, 0.0));
            let (classic, _) = s.classic_hud(&c);
            let at = |slot: Slot| classic.rects[slot as usize];
            let number = at(Slot::EnergyNumber);
            // The digits drawn now, 16 each, right-aligned at the edge.
            let digits = (s.me().energy.max(0) / 1000).max(1).ilog10() as i32 + 1;
            let drawn = Rect::new(size.0 as i32 - 16 * digits, 0, 16 * digits, 24);
            assert!(
                number.x <= drawn.x && number.w >= drawn.w && number.h >= drawn.h,
                "{size:?}: {number:?} covers {drawn:?}"
            );
            assert!(!at(Slot::Status).overlaps(&number), "{size:?}");
            assert!(at(Slot::EnergyBar).w > 0, "{size:?}: the gauge is drawn");
            for (anchor, dx, dy) in [
                (Anchor::TR, -8, 8),
                (Anchor::TC, 0, 8),
                (Anchor::TR, -8, 48),
            ] {
                let state = State {
                    panels: vec![Panel {
                        pack: "test.timer".into(),
                        name: "clock".into(),
                        w: 62,
                        h: 26,
                        min: (62, 26),
                        max: (62, 26),
                        place: Place { anchor, dx, dy },
                        boxed: false,
                    }],
                    ..s.hud_state()
                };
                let layout = Layout::new(classic, &state);
                let panel = layout.resolved.as_ref().unwrap().panels[0].1.rect;
                for slot in [
                    Slot::EnergyBar,
                    Slot::EnergyNumber,
                    Slot::Status,
                    Slot::Effects,
                ] {
                    assert!(
                        !panel.overlaps(&at(slot)),
                        "{size:?} {list:?} {anchor:?} {dx},{dy}: {panel:?} on {slot:?}"
                    );
                }
            }
        }
    }

    /// The frame-rate line drops under the list where the list is drawn at
    /// the top left, as before, and keeps its place when the list was moved
    /// away from there.
    #[test]
    fn the_frame_rate_line_follows_a_moved_list() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        s.statbox_rect = Some((0.0, 0.0, 200.0, 60.0));
        s.statbox_corner = (200.0, 60.0);
        let lay_out = |s: &mut crate::game::sandbox::Sandbox| {
            let (classic, _) = s.classic_hud(&c);
            s.hud_layout = Layout::new(classic, &s.hud_state());
        };
        lay_out(&mut s);
        assert_eq!(fps_list_bottom(&s, 1280.0), 60.0, "classic: its corner");
        for (pin, bottom) in [
            ("at=bl,0,0", 0.0),
            ("at=tr,0,0", 0.0),
            ("hidden", 0.0),
            ("at=tl,0,10", 70.0),
        ] {
            s.hud
                .pins
                .insert("stat_box".into(), crate::config::parse_pin(pin).unwrap());
            lay_out(&mut s);
            assert_eq!(fps_list_bottom(&s, 1280.0), bottom, "{pin}");
        }
    }

    /// The player list at scale 2 is drawn twice its size, and what makes
    /// room for it goes by that: the frame-rate line (and the net graph and
    /// spectating line under it) drops under its doubled height, and a
    /// gauge pinned beside it gives way to its doubled width.
    #[test]
    fn what_gives_way_to_the_list_goes_by_its_scaled_size() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        s.statbox_rect = Some((0.0, 0.0, 200.0, 60.0));
        s.statbox_corner = (200.0, 60.0);
        s.hud.pins.insert(
            "energy_bar".into(),
            crate::config::parse_pin("at=tl,260,0").unwrap(),
        );
        let lay_out = |s: &mut crate::game::sandbox::Sandbox| {
            for _ in 0..2 {
                let (classic, _) = s.classic_hud(&c);
                s.hud_layout = Layout::new(classic, &s.hud_state());
            }
        };
        let mut seen = Vec::new();
        for (pin, bottom) in [("at=tl,0,10", 70.0), ("at=tl,0,10 scale=2", 130.0)] {
            s.hud
                .pins
                .insert("stat_box".into(), crate::config::parse_pin(pin).unwrap());
            lay_out(&mut s);
            assert_eq!(fps_list_bottom(&s, 1280.0), bottom, "{pin}");
            let list = statbox_drawn(&s).expect("drawn");
            let m = s.hud_layout.moved(Slot::EnergyBar).expect("pinned");
            let centre = (m.x + m.w / 2) as f32;
            let room = centre - (list.0 + list.2) - STATBOX_GAP;
            let fit = pinned_gauge(m, Some(list));
            let half = (m.w / 2) as f32;
            let want = if room >= half { Some(half) } else { Some(room) };
            assert_eq!(fit.bar_half, want.filter(|&h| h >= BAR_HALF_MIN), "{pin}");
            seen.push((list.2, fit.bar_half));
        }
        assert_eq!((seen[0].0, seen[1].0), (200.0, 400.0), "twice as wide");
        assert!(
            seen[1].1.unwrap_or(0.0) < seen[0].1.expect("room at 1"),
            "the gauge gives way further at 2: {seen:?}"
        );
    }

    #[test]
    fn lvz_energy_matches_the_ui_ref_vectors() {
        let art = crate::game::art::Art::default();
        for (size, corner, x) in [
            ((1440, 900), (140.0, 33.0), 720.0),
            ((1024, 768), (430.0, 190.0), 512.0),
        ] {
            let c = Canvas::new(&art, TextureId::for_test(0), size, 1, (0.0, 0.0));
            let refs = screen_refs(&c, corner, 0.0, false, "");
            assert_eq!(refs[6], (x, 28.0));
        }
    }

    /// Every number here comes from watching the real Continuum at a client area of
    /// 1888x1016 against the local subgame zone, flying a Warbird with `Show Clock`
    /// on: measured on 2026-11-11, with screenshots. If one of these ever has to
    /// change, it should be
    /// because a new observation says so, not because the formula behind it moved.
    #[test]
    fn the_lvz_anchors_match_continuum_at_1888x1016() {
        let art = crate::game::art::Art::default();
        let c = Canvas::new(&art, TextureId::for_test(0), (1888, 1016), 1, (0.0, 0.0));
        assert_eq!((c.view_w, c.view_h), (1888.0, 1016.0));
        // The radar's own geometry, which reference 8 landing exactly confirms.
        assert_eq!(radar_dim(&c), 312.0);
        let (rx, ry) = (1570.0, 698.0);

        // "4:53pm  A1" was the line in the capture: ten characters.
        let refs = screen_refs(&c, (109.0, 29.0), 992.0, false, "4:53pm  A1");

        assert_eq!(refs[0], (0.0, 0.0), "0 N normal");
        assert_eq!(refs[1], (944.0, 508.0), "1 C centre");
        assert_eq!(refs[2], (1888.0, 1016.0), "2 B bottom-right");
        assert_eq!(refs[3], (109.0, 29.0), "3 S stat box, open");
        assert_eq!(refs[4], (26.0, 460.0), "4 G specials top-right");
        assert_eq!(refs[5], (26.0, 635.0), "5 F specials bottom-right");
        assert_eq!(refs[6], (944.0, 28.0), "6 E below the energy bar");
        assert_eq!(refs[7], (0.0, 992.0), "7 T chat top-left");
        assert_eq!(refs[8], (rx, ry), "8 R radar top-left");
        assert_eq!(refs[9], (1802.0, 682.0), "9 O radar text top-left");
        assert_eq!(refs[10], (1862.0, 460.0), "10 W weapons top-left");
        assert_eq!(refs[11], (1862.0, 610.0), "11 V weapons bottom-left");

        // Turning the clock off in Continuum dropped six characters and moved
        // reference 9 right by exactly 48px; the two spaces before the square stay.
        let no_clock = screen_refs(&c, (109.0, 29.0), 992.0, false, "  A1");
        assert_eq!(no_clock[9], (1850.0, 682.0), "9 O with the clock off");
        assert_eq!(no_clock[9].0 - refs[9].0, 48.0);

        // Measured: with the player list closed, reference 3 is the screen origin.
        let hidden = screen_refs(&c, (0.0, 0.0), 992.0, false, "4:53pm  A1");
        assert_eq!(hidden[3], (0.0, 0.0), "3 S stat box, hidden");
    }

    /// "260 fps scale 1x Mailbox tick 842498": the lead asked what a mailbox
    /// tick was. The first press is for a player; the detail is the second.
    #[test]
    fn the_frame_rate_line_is_plain_until_pressed_again() {
        use super::{FpsView, fps_line};

        // A player's first press shows nothing they would have to ask about.
        let plain = fps_line(FpsView::Plain, 259.6, Some(42), 1.0, "Mailbox", 842_498).expect("on");
        assert_eq!(plain, "260 fps  ping 42 ms");
        // The detail is one press further, and still all there.
        let detail =
            fps_line(FpsView::Detail, 259.6, Some(42), 1.0, "Mailbox", 842_498).expect("on");
        for part in [
            "260 fps",
            "ping 42 ms",
            "scale 1x",
            "Mailbox",
            "tick 842498",
        ] {
            assert!(detail.contains(part), "{part} missing from {detail}");
        }
        // Offline, or before a round trip is measured, there is no ping to show.
        assert_eq!(
            fps_line(FpsView::Plain, 60.0, None, 2.0, "Fifo", 1).as_deref(),
            Some("60 fps")
        );
        // A zone on the same machine answers inside the 10 ms it is measured in.
        assert_eq!(
            fps_line(FpsView::Plain, 60.0, Some(0), 2.0, "Fifo", 1).as_deref(),
            Some("60 fps  ping <10 ms")
        );
        assert_eq!(fps_line(FpsView::Off, 60.0, None, 2.0, "Fifo", 1), None);
        assert_eq!(
            fps_line(FpsView::Net, 259.6, Some(42), 1.0, "Mailbox", 842_498).as_deref(),
            Some("260 fps  ping 42 ms"),
            "the net graph keeps the plain line above it"
        );
        // Four presses go round to off, through the net graph.
        assert_eq!(FpsView::Off.next().next().next(), FpsView::Net);
        assert_eq!(FpsView::Off.next().next().next().next(), FpsView::Off);
    }

    /// The radar view box is the world view scaled onto the radar, centred on
    /// the camera, and clipped at the radar's edge. A view capped by the zone
    /// gives a box no bigger than the cap.
    /// The small radar shows the part of the map around the camera, stopping
    /// at the map's edges; the big one the whole map.
    #[test]
    fn the_radar_window_follows_the_camera() {
        // 1280 wide: a 212-unit radar; a 1024-texel image is 16 px a texel.
        assert_eq!(super::small_radar_dim(1280.0), 212.0);
        assert_eq!(super::radar_place(1280.0, 800.0, true).0, 760.0);
        let (x0, y0, x1, y1) = super::radar_window(1024.0, 212.0, false, (8192.0, 8192.0)).unwrap();
        assert_eq!((x0, y0), (8192.0 - 106.0 * 16.0, 8192.0 - 106.0 * 16.0));
        assert_eq!((x1, y1), (x0 + 211.0 * 16.0, y0 + 211.0 * 16.0));
        let corner = super::radar_window(1024.0, 212.0, false, (10.0, 10.0)).unwrap();
        assert_eq!((corner.0, corner.1), (0.0, 0.0));
        // The whole map, 760 units across, less its last pixel.
        let end = 16384.0 * 759.0 / 760.0;
        assert_eq!(
            super::radar_window(1024.0, 760.0, true, (10.0, 10.0)),
            Some((0.0, 0.0, end, end))
        );
        assert_eq!(
            super::radar_window(1024.0, super::small_radar_dim(40.0), false, (0.0, 0.0)),
            None
        );
    }

    #[test]
    fn the_radar_view_box_outlines_the_screen() {
        use super::radar_view_box;
        // a 1024-pixel radar for the map: 16 game pixels to a radar pixel
        let full = 1024.0;
        // camera at 4096,4096 (radar 256,256), radar corner at 200,200
        let b = radar_view_box(
            (4096.0, 4096.0),
            (640.0, 480.0),
            full,
            (200.0, 200.0),
            1.0,
            120.0,
        );
        assert_eq!(b, Some((36.0, 41.0, 40.0, 30.0)));
        // the same screen under a 320x240 cap: half the box
        let capped = radar_view_box(
            (4096.0, 4096.0),
            (320.0, 240.0),
            full,
            (200.0, 200.0),
            1.0,
            120.0,
        );
        assert_eq!(capped, Some((46.0, 49.0, 20.0, 15.0)));
        // near the radar's corner it is clipped, not drawn outside
        let edge = radar_view_box(
            (3300.0, 3300.0),
            (640.0, 480.0),
            full,
            (200.0, 200.0),
            1.0,
            120.0,
        );
        let (x, y, _, _) = edge.expect("partly on the radar");
        assert_eq!((x, y), (0.0, 0.0));
        assert_eq!(
            radar_view_box((0.0, 0.0), (0.0, 0.0), full, (0.0, 0.0), 1.0, 120.0),
            None
        );
    }

    /// F12 was reported twice as doing nothing. It worked; the line was drawn at
    /// the second row of the player list and the list was drawn on top of it.
    #[test]
    fn the_frame_rate_line_clears_the_player_list() {
        use super::fps_line_y;

        // The row pitch the collision came from: statbox's BORDER + HEADER_HEIGHT
        // + 1 + ROW. If any of those move, this is the number to re-measure.
        let second_row = 3.0 + 14.0 + 1.0 + 12.0;
        assert_eq!(
            second_row, 30.0,
            "the old fixed y, which is the row it was hiding under"
        );
        // A list four rows tall ends at 18 + 4*12 = 66.
        let bottom = 66.0;
        assert!(
            fps_line_y(bottom) >= bottom,
            "the line must start below the list, not inside it"
        );
        // Hidden list: back to where it has always been.
        assert_eq!(fps_line_y(0.0), 30.0);
    }

    #[test]
    fn weapon_icons() {
        let mut s = Ship::new(0, 0, 0, &oss_sim::STOCK_SHIP);
        assert_eq!(gun_icon(&s), None);
        s.guns = 2;
        assert_eq!(gun_icon(&s), Some(1));
        s.caps |= cap::MULTIFIRE | cap::BOUNCING_BULLETS;
        s.multifire = true;
        assert_eq!(gun_icon(&s), Some(13));
        s.bombs = 3;
        s.shrapnel = 4;
        s.caps |= cap::PROXIMITY;
        assert_eq!(bomb_icon(&s), Some(29));
    }

    /// The classic slots at `size` with the player list at `list`, from
    /// art with a gauge (the default art has none), and Boxed HUD's rects
    /// from them for `state`: the second frame, as the client lays out
    /// each from the one before.
    fn boxed_at(
        size: (u32, u32),
        list: Option<(f32, f32, f32, f32)>,
        state: &State,
    ) -> (Classic, Classic) {
        let mut art = crate::game::art::Art::default();
        art.gradient.w = 1;
        art.hlthbar.w = 1;
        let mut s = crate::game::sandbox::Sandbox::for_test();
        s.art.gradient.w = 1;
        s.art.hlthbar.w = 1;
        s.hud.boxed = true;
        s.statbox_rect = list;
        s.statbox_corner = list.map_or((0.0, 0.0), |(x, y, w, h)| (x + w, y + h));
        s.hud.pins = state.pins.clone();
        let c = Canvas::new(&art, TextureId::for_test(0), size, 1, (0.0, 0.0));
        for _ in 0..2 {
            let (classic, _) = s.classic_hud(&c);
            s.lay_out_hud(classic);
        }
        let placed = s.hud_layout.placed;
        assert_eq!(placed, boxed(&s.hud_layout.classic, state));
        (s.hud_layout.classic, placed)
    }

    /// Boxed HUD (oss-client#633): the status box is round what the part
    /// draws, not its whole slot. In the game with no status line it is the
    /// panel's box, and where the boxes are placed is the slot's full room.
    #[test]
    fn the_boxed_status_box_is_the_panels_with_no_line() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        s.hud.boxed = true;
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        for _ in 0..2 {
            let (classic, _) = s.classic_hud(&c);
            s.lay_out_hud(classic);
        }
        assert_eq!(widest_status_line(&s), None);
        let slot = s.hud_layout.rect(Slot::Status).unwrap();
        assert_eq!(
            (slot.w, slot.h),
            (216, 44),
            "the slot keeps the lines' room"
        );
        let panel = Rect::new(slot.x + slot.w - 84, slot.y, 84, slot.h);
        let status = boxes(&s).into_iter().find(|(k, _)| *k == Slot::Status);
        assert_eq!(status, Some((Slot::Status, box_of(panel, BOX_PAD))));
    }

    /// A line widens the status box to the line's left end, 4 left of the
    /// panel; while spectating there is no panel, so the box holds the line
    /// alone.
    #[test]
    fn a_status_line_widens_the_status_box_to_its_left_end() {
        let slot = Rect::new(1064, 29, 216, 44);
        let panel = Rect::new(1196, 29, 84, 44);
        assert_eq!(status_reach(slot, false, None), panel);
        // "Crown 1:00": 10 characters.
        let w = 80;
        assert_eq!(
            status_reach(slot, false, Some(w)),
            Rect::new(1196 - 4 - w, 29, w + 4 + 84, 44)
        );
        assert_eq!(
            status_reach(slot, true, Some(w)),
            Rect::new(1196 - 4 - w, 29, w, 44)
        );
    }

    /// Boxed HUD (#523): at 1920x1080, 1280x720 and 1024x768, with the
    /// player list closed, long, wide enough to squeeze the gauge, and
    /// across the whole screen, every boxed
    /// part's box holds all it draws (the item counts beside the column, the
    /// radar's line), is on screen and at least the gap from every other,
    /// each part keeps its size (the log may only narrow), the gauge stays
    /// at the top and centred, giving way to the list as the classic one
    /// does, and the
    /// kill notice stays where it was.
    #[test]
    fn boxed_parts_never_meet() {
        for size in [(1920, 1080), (1280, 720), (1024, 768)] {
            let lists = [
                None,
                Some((0.0, 0.0, 200.0, 420.0)),
                // Wide enough that the gauge gives way to it.
                Some((0.0, 0.0, size.0 as f32 / 2.0 - 150.0, 300.0)),
                Some((0.0, 0.0, size.0 as f32, 260.0)),
            ];
            for list in lists {
                let (classic, boxed) = boxed_at(size, list, &State::default());
                let (sw, sh) = classic.screen;
                let mut boxes = Vec::new();
                for (slot, _) in BOXED {
                    let (was, now) = (classic.rects[slot as usize], boxed.rects[slot as usize]);
                    let w = if slot == Slot::Chat {
                        was.w.min(now.w)
                    } else {
                        was.w
                    };
                    assert_eq!((w, was.h), (now.w, now.h), "{slot:?} keeps its size");
                    if now.w == 0 || now.h == 0 {
                        continue;
                    }
                    let b = box_of(reach(slot, now, &boxed, false), box_pad(slot));
                    let on = b.x >= 0 && b.y >= 0 && b.x + b.w <= sw && b.y + b.h <= sh;
                    assert!(on, "{size:?} {list:?}: {slot:?} box {b:?} is on screen");
                    boxes.push((slot, b));
                }
                assert!(boxes.len() >= 8, "{size:?} {list:?}: {boxes:?}");
                for (i, (sa, a)) in boxes.iter().enumerate() {
                    for (sb, b) in &boxes[i + 1..] {
                        assert!(
                            !crowd(*a, *b),
                            "{size:?} {list:?}: {sa:?} {a:?} and {sb:?} {b:?} are closer than {BOX_GAP}"
                        );
                    }
                }
                let inside = |r: Rect, b: Rect| {
                    r.x >= b.x && r.y >= b.y && r.x + r.w <= b.x + b.w && r.y + r.h <= b.y + b.h
                };
                let box_for = |slot: Slot| boxes.iter().find(|(s, _)| *s == slot).map(|(_, b)| *b);
                // Each item's count, where `draw_items` puts it.
                let items = boxed.rects[Slot::Items as usize];
                let item_box = box_for(Slot::Items).expect("the items are boxed");
                for k in 0..ITEM_ICONS as i32 {
                    let (cx, cy) = ITEM_COUNT_AT;
                    let count = Rect::new(
                        items.x + cx as i32,
                        items.y + cy as i32 + k * ICON_PITCH as i32,
                        ITEM_COUNT_SIZE.0,
                        ITEM_COUNT_SIZE.1,
                    );
                    assert!(
                        inside(count, item_box),
                        "{size:?} {list:?}: count {count:?} in {item_box:?}"
                    );
                }
                // The radar's line, as `draw_radar` puts it: right-aligned to
                // the radar's right edge, 16 above.
                let radar = boxed.rects[Slot::Radar as usize];
                let run = -boxed.radar_text.0;
                let line = Rect::new(radar.x + radar.w - run, radar.y - 16, run, 12);
                let radar_box = box_for(Slot::Radar).expect("the radar is boxed");
                assert!(
                    inside(line, radar_box),
                    "{size:?} {list:?}: {line:?} in {radar_box:?}"
                );
                // The gauge stays on the top rows, beside the list.
                let bar = boxed.rects[Slot::EnergyBar as usize];
                if bar.w > 0 {
                    assert_eq!(bar.y, BOX_PAD, "{size:?} {list:?}: the gauge at the top");
                    let centre = size.0 as i32 / 2;
                    assert_eq!(bar.x + bar.w / 2, centre, "{size:?} {list:?}: centred");
                } else {
                    assert!(
                        list.is_some_and(|l| l.2 > size.0 as f32 / 2.0),
                        "{size:?}: a gauge"
                    );
                }
                let note = Slot::CentreNote as usize;
                assert_eq!(
                    boxed.rects[note], classic.rects[note],
                    "the kill notice stays"
                );
            }
        }
    }

    /// Parts the player pinned keep their places, and the boxes keep clear
    /// of them, where they are and not where the client would have put
    /// them: a radar pinned to the left middle, over the item column's
    /// place, moves the items, and the log beside the radar's old place
    /// is no longer narrowed for it.
    #[test]
    fn boxed_parts_keep_clear_of_pinned_parts() {
        let mut state = State::default();
        let pin = crate::config::parse_pin("at=ml,0,0").unwrap();
        state.pins.insert("radar".into(), pin);
        let (classic, boxed) = boxed_at((1280, 720), None, &state);
        let radar = resolve(&boxed, &state).slots[Slot::Radar as usize].rect;
        assert_eq!(radar.x, 0, "pinned where the player put it");
        assert_eq!(
            boxed.rects[Slot::Radar as usize],
            classic.rects[Slot::Radar as usize]
        );
        for (slot, _) in BOXED {
            let r = boxed.rects[slot as usize];
            if slot == Slot::Radar || r.w == 0 || r.h == 0 {
                continue;
            }
            let b = box_of(reach(slot, r, &boxed, false), box_pad(slot));
            assert!(
                !crowd(b, radar),
                "{slot:?} {b:?} clear of the pinned radar {radar:?}"
            );
        }
        let chat = |c: &Classic| c.rects[Slot::Chat as usize].w;
        assert_eq!(
            chat(&boxed),
            chat(&classic),
            "nothing beside the log to narrow it"
        );
        let (_, unpinned) = boxed_at((1280, 720), None, &State::default());
        let items = |c: &Classic| c.rects[Slot::Items as usize];
        assert_ne!(
            items(&boxed),
            items(&unpinned),
            "the items moved for the radar"
        );
    }

    /// A scaled part the player pinned reserves all it draws at its scale:
    /// the item column at 2, its counts reaching twice as far past its right
    /// edge, pinned at each anchor in turn, has every box Boxed HUD places
    /// kept clear of it, counts included, as at scale 1.
    #[test]
    fn boxed_parts_keep_clear_of_a_scaled_pinned_part_and_its_counts() {
        for anchor in ["tl", "tc", "tr", "ml", "mc", "mr", "bl", "bc", "br"] {
            for scale in [1, 2] {
                let mut state = State::default();
                let pin = format!("at={anchor},40,0 scale={scale}");
                state
                    .pins
                    .insert("items".into(), crate::config::parse_pin(&pin).unwrap());
                let (_, boxed) = boxed_at((1280, 720), Some((0.0, 0.0, 300.0, 120.0)), &state);
                let p = resolve(&boxed, &state).slots[Slot::Items as usize].clone();
                assert_eq!(p.scale, scale);
                let items = scaled_reach(Slot::Items, p.rect, p.scale, &boxed, false);
                assert!(items.w > p.rect.w, "the counts reach past the column");
                for (slot, _) in BOXED {
                    let r = boxed.rects[slot as usize];
                    if slot == Slot::Items || r.w == 0 || r.h == 0 {
                        continue;
                    }
                    let b = box_of(reach(slot, r, &boxed, false), box_pad(slot));
                    assert!(
                        !crowd(b, items),
                        "{pin}: {slot:?} {b:?} on the items {items:?}"
                    );
                }
            }
        }
    }

    /// The same for a part a pack placed: a pack that takes the radar,
    /// drawn by the client, and puts it at the left middle has it there,
    /// and the boxes keep clear of it, the items moving for it.
    #[test]
    fn boxed_parts_keep_clear_of_pack_placed_parts() {
        use oss_sandbox::hud_slots::{Claim, Draw, How, Rank};
        let place = crate::config::parse_pin("at=ml,0,0").unwrap().place;
        let mut state = State::default();
        state.claims.push(Claim {
            pack: "example.radar".into(),
            rank: Rank::Pack,
            slot: Slot::Radar,
            how: How {
                draw: Draw::Classic,
                place,
                size: Default::default(),
                row: false,
            },
        });
        let (classic, unclaimed) = boxed_at((1280, 720), None, &State::default());
        let boxed = boxed(&classic, &state);
        let placed = resolve(&boxed, &state).slots[Slot::Radar as usize].clone();
        assert_eq!(
            placed.by,
            By::Pack("example.radar".into()),
            "the pack has it"
        );
        let radar = placed.rect;
        assert_eq!(radar.x, 0, "where the pack put it");
        for (slot, _) in BOXED {
            let r = boxed.rects[slot as usize];
            if slot == Slot::Radar || r.w == 0 || r.h == 0 {
                continue;
            }
            let b = box_of(reach(slot, r, &boxed, false), box_pad(slot));
            assert!(
                !crowd(b, radar),
                "{slot:?} {b:?} clear of the pack's radar {radar:?}"
            );
        }
        let items = |c: &Classic| c.rects[Slot::Items as usize];
        assert_ne!(
            items(&boxed),
            items(&unclaimed),
            "the items moved for the radar"
        );
    }

    /// With Boxed HUD off the slots are laid out from the classic rects and
    /// no part is moved; on, the client's own slots are the boxed rects,
    /// moved parts are drawn where they were moved, the gauge is still the
    /// client's, and a pin still wins.
    #[test]
    fn boxed_hud_moves_only_the_client_s_own_slots() {
        let art = crate::game::art::Art::default();
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        let (classic, _) = s.classic_hud(&c);
        s.lay_out_hud(classic);
        assert_eq!(s.hud_layout.placed, classic);
        assert!(Slot::ALL.iter().all(|&p| s.hud_layout.moved(p).is_none()));
        assert!(Slot::ALL.iter().all(|&p| !s.hud_layout.boxed_only(p)));

        s.hud.boxed = true;
        s.lay_out_hud(classic);
        assert_eq!(s.hud_layout.placed, boxed(&classic, &s.hud_state()));
        // The chat log is at the screen's left edge and bottom: its box moves
        // it in by the padding.
        let chat = s.hud_layout.moved(Slot::Chat).expect("the log moves in");
        let was = classic.rects[Slot::Chat as usize];
        let bottom = classic.screen.1 - BOX_PAD;
        assert_eq!((chat.x, chat.y + chat.h), (was.x + BOX_PAD, bottom));
        let moved = ((chat.x - was.x) as f32, (chat.y - was.y) as f32);
        assert_eq!(s.hud_layout.offset(Slot::Chat), moved);
        assert!(s.hud_layout.boxed_only(Slot::Chat));
        assert!(s.hud_layout.classic_owned(Slot::EnergyBar) && !bar_pinned(&s));
        // A part the boxes leave where it was is drawn as classic.
        assert!(s.hud_layout.moved(Slot::CentreNote).is_none());

        s.hud.pins.insert(
            "radar".into(),
            crate::config::parse_pin("at=tl,0,0").unwrap(),
        );
        s.lay_out_hud(classic);
        let radar = s.hud_layout.moved(Slot::Radar).expect("pinned");
        assert_eq!((radar.x, radar.y), (0, 0), "the pin wins over the box");
        assert!(!s.hud_layout.boxed_only(Slot::Radar));
    }
}
