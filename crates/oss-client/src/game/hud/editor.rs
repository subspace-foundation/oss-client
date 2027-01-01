//! The HUD layout editor (lua-client-api, "The player's side"): every part
//! of the HUD outlined and named, to drag, resize from its corner, turn,
//! hide and put back. Enter keeps the changes and Esc throws them away.
//!
//! It edits a copy of the player's pins, which the HUD is laid out from while
//! the editor is up, so every change shows as it is made. The pins it writes
//! are the ones `[hud]` stores and `?hud pin` sets: a place on the look anchor
//! nearest the part, and the size fields the part has.
//!
//! Dragging and resizing snap ([`super::snap`]): a part brought near another
//! part's edge, or the screen's, snaps flush beside it, and dragging on past
//! that breaks away. Shift held turns snapping off. Nothing is ever refused
//! for overlapping: where the player lets go is where it goes.

use std::collections::BTreeMap;

use oss_sandbox::hud_slots::{Anchor, Classic, Pin, Place, Rect, Slot, State, resolve};
use winit::keyboard::KeyCode;

use super::Layout;
use super::snap::{self, Guide};
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

/// What a part is: one of the game's slots, or a pack's panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Slot(Slot),
    /// A panel is resizable when its pack gave it a range: a min or max
    /// other than its size.
    Panel {
        resizable: bool,
    },
}

/// A part of the HUD as the editor shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// Its pin's key: the slot's name, or `<pack id>:<panel>`.
    pub key: String,
    pub kind: Kind,
    /// Where it is now, in HUD units; empty while it takes no room (the radar
    /// switched off, the player list closed).
    pub rect: Rect,
    /// Not hidden.
    pub shown: bool,
}

impl Part {
    /// Whether it has a size the player can change: every slot (the energy
    /// bar's width, the radar's side, the chat's lines and width, and every
    /// other part's whole scale), and a panel whose pack gave it a range.
    pub fn resizable(&self) -> bool {
        matches!(self.kind, Kind::Slot(_) | Kind::Panel { resizable: true })
    }

    /// Whether it turns between a column and a row: the items and weapons.
    pub fn turns(&self) -> bool {
        matches!(self.kind, Kind::Slot(Slot::Items | Slot::Weapons))
    }

    /// Its name for the player.
    pub fn label(&self) -> String {
        match self.kind {
            Kind::Slot(slot) => slot_label(slot).to_string(),
            Kind::Panel { .. } => self.key.clone(),
        }
    }

    fn empty(&self) -> bool {
        self.rect.w <= 0 || self.rect.h <= 0
    }
}

/// A slot's name for the player.
pub fn slot_label(slot: Slot) -> &'static str {
    match slot {
        Slot::EnergyBar => "Energy bar",
        Slot::EnergyNumber => "Energy number",
        Slot::Effects => "Effects",
        Slot::Status => "Status",
        Slot::Items => "Items",
        Slot::Weapons => "Weapons",
        Slot::Radar => "Radar",
        Slot::StatBox => "Player list",
        Slot::Chat => "Chat",
        Slot::CentreNote => "Kill notice",
    }
}

/// What the editor works on in a frame: every part, where it is, and the
/// screen they are on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    pub parts: Vec<Part>,
    pub screen: (i32, i32),
    /// The chat's line height, which its `lines` are counted in.
    pub chat_line: i32,
    /// What the parts were laid out from, to size a resized part as the
    /// layout will.
    pub classic: Classic,
    pub state: State,
}

impl Scene {
    /// The parts as `layout` placed them: the slots in table order, then the
    /// packs' panels, which are drawn over them.
    pub fn of(layout: &Layout) -> Scene {
        let Some(resolved) = layout.resolved.as_ref() else {
            return Scene::default();
        };
        let slots = Slot::ALL
            .into_iter()
            .zip(&resolved.slots)
            .map(|(slot, p)| Part {
                key: slot.name().to_string(),
                kind: Kind::Slot(slot),
                rect: p.rect,
                shown: p.shown,
            });
        let panels = resolved.panels.iter().map(|(key, p)| Part {
            key: key.clone(),
            kind: Kind::Panel {
                resizable: layout
                    .state
                    .panels
                    .iter()
                    .find(|q| q.key() == *key)
                    .is_some_and(|q| q.min != q.max),
            },
            rect: p.rect,
            shown: p.shown,
        });
        Scene {
            parts: slots.chain(panels).collect(),
            screen: layout.classic.screen,
            chat_line: layout.classic.chat_line.max(1),
            classic: layout.classic,
            state: layout.state.clone(),
        }
    }

    fn part(&self, key: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.key == key)
    }
}

/// The square at a resizable part's bottom right corner that resizes it.
pub const HANDLE: i32 = 6;
/// The smallest a drag makes a part; the slot's own range then applies.
const MIN_SIDE: i32 = 8;
/// How far, in HUD units, the pointer goes before a press becomes a drag.
const DRAG_START: i32 = 3;

fn handle(r: &Rect) -> Rect {
    Rect::new(r.x + r.w - HANDLE, r.y + r.h - HANDLE, HANDLE, HANDLE)
}

fn holds(r: &Rect, (x, y): (f32, f32)) -> bool {
    let (x, y) = (x.floor() as i32, y.floor() as i32);
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// The look anchor whose third of the screen holds the middle of `r`, and
/// `r`'s offset from where that anchor puts a part its size: the place that
/// keeps it where it is, and keeps it in the same corner when the screen
/// changes size.
pub fn place_at(r: Rect, (sw, sh): (i32, i32)) -> Place {
    let third = |mid: i32, size: i32| -> usize {
        if mid * 3 < size {
            0
        } else if mid * 3 >= size * 2 {
            2
        } else {
            1
        }
    };
    let col = third(r.x + r.w / 2, sw);
    let row = third(r.y + r.h / 2, sh);
    use Anchor::*;
    let anchor = [TL, TC, TR, ML, MC, MR, BL, BC, BR][row * 3 + col];
    let (w, h) = (r.w.min(sw), r.h.min(sh));
    let base_x = [0, (sw - w).div_euclid(2), sw - w][col];
    let base_y = [0, (sh - h).div_euclid(2), sh - h][row];
    Place {
        anchor,
        dx: r.x - base_x,
        dy: r.y - base_y,
    }
}

/// The whole scale, 1 to 4, nearest to `r` as a multiple of `base`, by the
/// edge that moved further from `from` (in steps of `base`): a drag along
/// either edge steps it, up or down. Half a step or more goes to the next.
fn nearest_scale(r: Rect, from: Rect, base: (i32, i32)) -> i32 {
    let (bw, bh) = (base.0.max(1), base.1.max(1));
    let step = |got: i32, one: i32| (2 * got + one) / (2 * one);
    // |dw| / bw against |dh| / bh, without dividing
    let by_width = (r.w - from.w).abs() * bh >= (r.h - from.h).abs() * bw;
    let got = if by_width {
        step(r.w, bw)
    } else {
        step(r.h, bh)
    };
    got.clamp(1, 4)
}

/// Writes `r`'s size, resized from `from`, into `pin` in the fields `kind`
/// has. A part that scales takes the whole scale nearest `r` against its
/// classic size, turned as the pin turns it ([`nearest_scale`]).
fn size_pin(pin: &mut Pin, kind: Kind, r: Rect, from: Rect, scene: &Scene) {
    let chat_line = scene.chat_line;
    let row = pin.row;
    let z = &mut pin.size;
    match kind {
        Kind::Slot(Slot::EnergyBar) => z.half = Some(r.w / 2),
        Kind::Slot(Slot::Radar) => z.side = Some(r.w),
        Kind::Slot(Slot::Chat) => {
            z.lines = Some(((r.h + chat_line / 2) / chat_line).max(1));
            z.width = Some(r.w);
        }
        Kind::Panel { .. } => {
            z.w = Some(r.w);
            z.h = Some(r.h);
        }
        Kind::Slot(slot) => {
            let c = scene.classic.rects[slot as usize];
            let turned = row && matches!(slot, Slot::Items | Slot::Weapons);
            let base = if turned { (c.h, c.w) } else { (c.w, c.h) };
            z.scale = Some(nearest_scale(r, from, base));
        }
    }
}

/// A drag under way.
#[derive(Clone, Debug)]
struct Drag {
    key: String,
    resize: bool,
    /// Where the pointer took hold, and the part's rect then.
    from: (f32, f32),
    rect: Rect,
    /// Whether the pointer has moved since: a click alone changes nothing.
    moved: bool,
}

/// What the editor asks for after a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    /// Still editing.
    Open,
    /// Enter: keep the changes.
    Keep,
    /// Esc: throw them away.
    Cancel,
}

/// The layout editor.
#[derive(Clone, Debug)]
pub struct Editor {
    pins: BTreeMap<String, Pin>,
    before: BTreeMap<String, Pin>,
    picked: Option<String>,
    drag: Option<Drag>,
    guides: Vec<Guide>,
}

impl Editor {
    /// Opens on the player's pins, nothing picked.
    pub fn new(pins: &BTreeMap<String, Pin>) -> Editor {
        Editor {
            pins: pins.clone(),
            before: pins.clone(),
            picked: None,
            drag: None,
            guides: Vec::new(),
        }
    }

    /// The pins as edited so far: the HUD is laid out from these while the
    /// editor is up.
    pub fn pins(&self) -> &BTreeMap<String, Pin> {
        &self.pins
    }

    /// Whether anything differs from the pins it opened on.
    pub fn changed(&self) -> bool {
        self.pins != self.before
    }

    /// Picks the part `key`, as a click on it does.
    pub fn pick(&mut self, key: &str) {
        self.picked = Some(key.to_string());
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// A press at `at`: on the picked part's corner it starts resizing it,
    /// on a part it picks that part and starts moving it (the topmost, where
    /// parts overlap), and anywhere else it picks nothing. Returns whether
    /// it landed on a part.
    pub fn press(&mut self, scene: &Scene, at: (f32, f32)) -> bool {
        let on_handle = self
            .picked
            .as_deref()
            .and_then(|k| scene.part(k))
            .filter(|p| p.resizable() && !p.empty() && holds(&handle(&p.rect), at));
        let (part, resize) = match on_handle {
            Some(p) => (p, true),
            None => match scene
                .parts
                .iter()
                .rev()
                .find(|p| !p.empty() && holds(&p.rect, at))
            {
                Some(p) => (p, false),
                None => {
                    self.picked = None;
                    return false;
                }
            },
        };
        self.picked = Some(part.key.clone());
        self.drag = Some(Drag {
            key: part.key.clone(),
            resize,
            from: at,
            rect: part.rect,
            moved: false,
        });
        true
    }

    /// The pointer at `at` with the button held: the part follows, snapping
    /// unless `free` (Shift held).
    pub fn drag_to(&mut self, scene: &Scene, at: (f32, f32), free: bool) {
        let Some(d) = self.drag.clone() else {
            return;
        };
        let Some(part) = scene.part(&d.key) else {
            return;
        };
        let dx = (at.0 - d.from.0).round() as i32;
        let dy = (at.1 - d.from.1).round() as i32;
        if !d.moved {
            // A click's jitter is not a drag: nothing moves, pins or snaps
            // until the pointer has gone a few units.
            if dx.abs().max(dy.abs()) < DRAG_START {
                return;
            }
            if let Some(drag) = self.drag.as_mut() {
                drag.moved = true;
            }
        }
        let others: Vec<Rect> = scene
            .parts
            .iter()
            .filter(|p| p.key != d.key && p.shown)
            .map(|p| p.rect)
            .collect();
        let square = part.kind == Kind::Slot(Slot::Radar);
        let (rect, guides) = if d.resize && square {
            // The radar is square: its side follows the axis dragged further,
            // in or out, and only that axis's edge snaps, so the snapped edge
            // stays flush and the other one follows it.
            let across = dx.abs() >= dy.abs();
            let side = (d.rect.w + if across { dx } else { dy }).max(MIN_SIDE);
            let raw = Rect::new(d.rect.x, d.rect.y, side, side);
            if free {
                (raw, Vec::new())
            } else {
                let (snapped, guides) = snap::snap_resize(raw, &others, scene.screen);
                let side = if across { snapped.w } else { snapped.h };
                let guides = guides
                    .into_iter()
                    .filter(|g| matches!(g, Guide::Vertical(_)) == across)
                    .collect();
                (Rect::new(d.rect.x, d.rect.y, side, side), guides)
            }
        } else if d.resize {
            let raw = Rect::new(
                d.rect.x,
                d.rect.y,
                (d.rect.w + dx).max(MIN_SIDE),
                (d.rect.h + dy).max(MIN_SIDE),
            );
            if free {
                (raw, Vec::new())
            } else {
                snap::snap_resize(raw, &others, scene.screen)
            }
        } else {
            // The part's size as laid out now, which can differ from its size
            // when the drag began: a pinned energy bar no longer gives way
            // to the player list, so it is wider. Snapping works on what is
            // drawn.
            let (w, h) = (part.rect.w, part.rect.h);
            let raw = Rect::new(d.rect.x + dx, d.rect.y + dy, w, h);
            if free {
                (raw, Vec::new())
            } else {
                snap::snap_move(raw, &others, scene.screen)
            }
        };
        self.guides = guides;
        if d.resize {
            self.resize(part.kind, &d.key, d.rect, rect, scene);
        } else {
            let pin = self.pins.entry(d.key.clone()).or_default();
            pin.place = Some(place_at(rect, scene.screen));
        }
    }

    /// The button let go: the part stays where it is.
    pub fn release(&mut self) {
        self.drag = None;
        self.guides.clear();
    }

    /// Resizes `key`, which was at `start`, towards `want`: the size the
    /// layout gives it (clamped to the slot's range, squared, whole chat
    /// lines) is worked out first, and the part pinned with its top left
    /// where it was, so only its far edges move.
    fn resize(&mut self, kind: Kind, key: &str, start: Rect, want: Rect, scene: &Scene) {
        let mut pin = self.pins.get(key).copied().unwrap_or_default();
        size_pin(&mut pin, kind, want, start, scene);
        let (w, h) = self
            .laid_out_size(key, &pin, scene)
            .unwrap_or((want.w, want.h));
        pin.place = Some(place_at(Rect::new(start.x, start.y, w, h), scene.screen));
        self.pins.insert(key.to_string(), pin);
    }

    /// The size the layout gives `key` with `pin`, and the other pins as
    /// edited so far.
    fn laid_out_size(&self, key: &str, pin: &Pin, scene: &Scene) -> Option<(i32, i32)> {
        let mut state = scene.state.clone();
        state.pins = self.pins.clone();
        state.pins.insert(key.to_string(), *pin);
        let r = resolve(&scene.classic, &state);
        let rect = match Slot::from_name(key) {
            Some(slot) => r.slots[slot as usize].rect,
            None => r.panels.iter().find(|(k, _)| k == key)?.1.rect,
        };
        Some((rect.w, rect.h))
    }

    /// Drops `key`'s pin if it no longer says anything, as `[hud]` can't
    /// keep an empty one.
    fn tidy(&mut self, key: &str) {
        if self.pins.get(key).is_some_and(|p| *p == Pin::default()) {
            self.pins.remove(key);
        }
    }

    /// A key while the editor is up. Enter keeps and Esc cancels; on the
    /// picked part T turns it, H hides or shows it, R puts it back where
    /// the packs and the client have it, and the arrows move it a unit
    /// (eight with Shift); Tab picks the next part.
    pub fn key(&mut self, scene: &Scene, key: KeyCode, shift: bool) -> Done {
        match key {
            KeyCode::Enter | KeyCode::NumpadEnter => return Done::Keep,
            KeyCode::Escape => return Done::Cancel,
            KeyCode::Tab => self.pick_next(scene, shift),
            _ => {}
        }
        let Some(part) = self.picked.as_deref().and_then(|k| scene.part(k)).cloned() else {
            return Done::Open;
        };
        let step = if shift { 8 } else { 1 };
        let nudge = match key {
            KeyCode::ArrowLeft => Some((-step, 0)),
            KeyCode::ArrowRight => Some((step, 0)),
            KeyCode::ArrowUp => Some((0, -step)),
            KeyCode::ArrowDown => Some((0, step)),
            _ => None,
        };
        match key {
            KeyCode::KeyT if part.turns() => {
                let pin = self.pins.entry(part.key.clone()).or_default();
                pin.row = !pin.row;
            }
            KeyCode::KeyH => {
                let pin = self.pins.entry(part.key.clone()).or_default();
                pin.hidden = !pin.hidden;
            }
            KeyCode::KeyR => {
                self.pins.remove(&part.key);
            }
            _ => {
                if let Some((dx, dy)) = nudge
                    && !part.empty()
                {
                    let r = part.rect;
                    let moved = Rect::new(r.x + dx, r.y + dy, r.w, r.h);
                    let pin = self.pins.entry(part.key.clone()).or_default();
                    pin.place = Some(place_at(moved, scene.screen));
                }
            }
        }
        self.tidy(&part.key);
        Done::Open
    }

    /// Tab: the next part that takes room (Shift+Tab, the one before).
    fn pick_next(&mut self, scene: &Scene, back: bool) {
        let keys: Vec<&str> = scene
            .parts
            .iter()
            .filter(|p| !p.empty())
            .map(|p| p.key.as_str())
            .collect();
        if keys.is_empty() {
            return;
        }
        let at = self
            .picked
            .as_deref()
            .and_then(|k| keys.iter().position(|&x| x == k));
        let n = keys.len();
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        self.picked = Some(keys[next].to_string());
    }

    /// Draws every part's outline and name, the picked part's corner, the
    /// lines a drag snapped to, and the keys.
    pub fn draw(&self, scene: &Scene, c: &Canvas, r: &mut Renderer) {
        const PICKED: [f32; 4] = [1.0, 0.9, 0.2, 1.0];
        const PART: [f32; 4] = [0.3, 0.9, 0.4, 0.9];
        const HIDDEN: [f32; 4] = [0.8, 0.3, 0.3, 0.8];
        const GUIDE: [f32; 4] = [1.0, 0.3, 1.0, 0.9];
        const SHADE: [f32; 4] = [0.0, 0.0, 0.0, 0.35];
        for part in scene.parts.iter().filter(|p| !p.empty()) {
            let picked = self.picked.as_deref() == Some(part.key.as_str());
            let colour = match (picked, part.shown) {
                (true, _) => PICKED,
                (false, true) => PART,
                (false, false) => HIDDEN,
            };
            let b = part.rect;
            let (x, y, w, h) = (b.x as f32, b.y as f32, b.w as f32, b.h as f32);
            c.rect(r, x, y, w, h, SHADE);
            c.rect(r, x, y, w, 1.0, colour);
            c.rect(r, x, y + h - 1.0, w, 1.0, colour);
            c.rect(r, x, y, 1.0, h, colour);
            c.rect(r, x + w - 1.0, y, 1.0, h, colour);
            let name = if part.shown {
                part.label()
            } else {
                format!("{} (hidden)", part.label())
            };
            let room = ((b.w - 4) / 8).max(0) as usize;
            let name: String = name.chars().take(room.max(4)).collect();
            let text_colour = if picked { color::YELLOW } else { color::WHITE };
            c.text(r, x + 2.0, y + 2.0, text_colour, &name);
            if picked && part.resizable() {
                let k = handle(&b);
                c.rect(r, k.x as f32, k.y as f32, k.w as f32, k.h as f32, PICKED);
            }
        }
        for g in &self.guides {
            match *g {
                Guide::Vertical(x) => c.rect(r, x as f32 - 0.5, 0.0, 1.0, c.view_h, GUIDE),
                Guide::Horizontal(y) => c.rect(r, 0.0, y as f32 - 0.5, c.view_w, 1.0, GUIDE),
            }
        }
        let lines = [
            "Drag a part. Its corner resizes. Shift: no snap",
            "T turn  H hide  R reset  Tab next part",
            "Enter keep  Esc cancel",
        ];
        let w = lines.iter().map(|l| l.len()).max().unwrap_or(0) as f32 * 8.0 + 4.0;
        let h = 14.0 + lines.len() as f32 * 12.0;
        let x = ((c.view_w - w) / 2.0).floor();
        let y = (c.view_h / 2.0 + 24.0).floor();
        c.panel(r, x, y, w, h);
        c.text_center(r, x + w / 2.0, y + 1.0, color::GREEN, "-= HUD layout =-");
        for (i, line) in lines.iter().enumerate() {
            let colour = if i == lines.len() - 1 {
                color::YELLOW
            } else {
                color::WHITE
            };
            c.text_center(r, x + w / 2.0, y + 14.0 + i as f32 * 12.0, colour, line);
        }
    }
}

#[cfg(test)]
/// For tests: a classic HUD on a 640x480 screen, every part a box of its own.
pub(crate) fn test_classic() -> Classic {
    Classic {
        screen: (640, 480),
        rects: [
            Rect::new(240, 0, 160, 20),    // energy bar
            Rect::new(560, 0, 80, 24),     // energy number
            Rect::new(486, 77, 154, 92),   // effects
            Rect::new(508, 26, 128, 36),   // status
            Rect::new(0, 100, 26, 175),    // items
            Rect::new(614, 180, 26, 150),  // weapons
            Rect::new(520, 360, 114, 114), // radar
            Rect::new(0, 0, 160, 80),      // player list
            Rect::new(0, 380, 400, 96),    // chat
            Rect::new(128, 168, 384, 12),  // kill notice
        ],
        radar_text: (520, 344),
        chat_line: 12,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_sandbox::hud_slots::State;

    fn layout(pins: &BTreeMap<String, Pin>) -> Layout {
        let c = test_classic();
        let state = State {
            pins: pins.clone(),
            ..State::default()
        };
        Layout::new(c, &state)
    }

    fn scene(e: &Editor) -> Scene {
        Scene::of(&layout(e.pins()))
    }

    fn rect_of(e: &Editor, slot: Slot) -> Rect {
        scene(e).part(slot.name()).expect("a part").rect
    }

    /// Dragging the radar moves it, and the pin it leaves lays it out where
    /// it was let go, on the anchor of the screen corner it is in.
    #[test]
    fn a_dragged_part_is_pinned_where_it_is_let_go() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        assert!(e.press(&s, (560.0, 400.0)), "the press lands on the radar");
        assert_eq!(e.picked.as_deref(), Some("radar"));
        e.drag_to(&s, (500.0, 380.0), false);
        e.release();
        assert_eq!(rect_of(&e, Slot::Radar), Rect::new(460, 340, 114, 114));
        let place = e.pins()["radar"].place.expect("placed");
        assert_eq!(place.anchor, Anchor::BR, "kept in its corner");
        assert!(e.changed());
    }

    /// The part follows the pointer while held, snapping to a neighbour's
    /// edge within the distance, and breaking away past it.
    #[test]
    fn a_drag_snaps_and_breaks_away() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        // The energy bar, 240..400 across the top: towards the player list,
        // whose right edge is at 160.
        e.press(&s, (300.0, 10.0));
        e.drag_to(&s, (300.0 - 76.0, 10.0), false);
        assert_eq!(
            rect_of(&e, Slot::EnergyBar).x,
            160,
            "snapped flush to the list"
        );
        assert_eq!(e.guides, [Guide::Vertical(160), Guide::Horizontal(0)]);
        e.drag_to(&s, (300.0 - 90.0, 10.0), false);
        assert_eq!(
            rect_of(&e, Slot::EnergyBar).x,
            150,
            "dragged on: over the list"
        );
        assert!(rect_of(&e, Slot::EnergyBar).overlaps(&rect_of(&e, Slot::StatBox)));
        e.release();
        assert_eq!(rect_of(&e, Slot::EnergyBar).x, 150, "and it lands there");
        assert!(e.guides.is_empty());
    }

    /// A part whose size changes as it is dragged (a pinned energy bar is
    /// wider, no longer giving way to the player list) snaps with the size
    /// it has now, not the one it had when the drag began.
    #[test]
    fn a_drag_snaps_with_the_size_drawn_now() {
        let part = |w| Part {
            key: "energy_bar".into(),
            kind: Kind::Slot(Slot::EnergyBar),
            rect: Rect::new(100, 0, w, 20),
            shown: true,
        };
        let at = |w| Scene {
            parts: vec![part(w)],
            screen: (640, 480),
            chat_line: 12,
            ..Scene::default()
        };
        let mut e = Editor::new(&BTreeMap::new());
        e.press(&at(160), (150.0, 10.0));
        // Wider now: 100 + 336 = 436; 200 right brings its edge to 636.
        e.drag_to(&at(336), (350.0, 210.0), false);
        let place = e.pins["energy_bar"].place.expect("placed");
        let r = oss_sandbox::hud_slots::place(place, 336, 20, 640, 480);
        assert_eq!(r.x + r.w, 640, "flush with the screen's right edge");
        assert_eq!(e.guides, [Guide::Vertical(640)]);
    }

    /// Shift held turns snapping off: the part goes exactly where the
    /// pointer takes it, even within the distance of an edge.
    #[test]
    fn shift_turns_snapping_off() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        e.press(&s, (300.0, 10.0));
        e.drag_to(&s, (300.0 - 76.0, 13.0), true);
        assert_eq!(rect_of(&e, Slot::EnergyBar), Rect::new(164, 3, 160, 20));
        assert!(e.guides.is_empty());
    }

    /// The picked part's corner resizes it, within its range, snapping the
    /// same way; the pin keeps the size in the fields the part has.
    #[test]
    fn the_corner_resizes_and_snaps() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        e.press(&s, (60.0, 420.0));
        assert_eq!(e.picked.as_deref(), Some("chat"));
        e.release();
        // The chat's corner, at (400, 476): wider, to 4 short of the radar.
        let s = scene(&e);
        e.press(&s, (398.0, 474.0));
        e.drag_to(&s, (398.0 + 116.0, 474.0 - 24.0), false);
        e.release();
        let pin = e.pins()["chat"];
        assert_eq!(pin.size.width, Some(520), "flush with the radar's left");
        assert_eq!(pin.size.lines, Some(6), "two lines fewer");
        assert_eq!(rect_of(&e, Slot::Chat), Rect::new(0, 380, 520, 72));
    }

    /// A part with no size field of its own (here the player list) resizes
    /// by whole scales, 1 to 4: the drag steps to the nearest, from its top
    /// left, never below 1, and R puts it back at 1.
    #[test]
    fn a_sheet_drawn_part_resizes_by_whole_scales() {
        let mut e = Editor::new(&BTreeMap::new());
        let classic = rect_of(&e, Slot::StatBox);
        let (w, h) = (classic.w, classic.h);
        e.pick("stat_box");
        let corner = |r: Rect| ((r.x + r.w - 2) as f32, (r.y + r.h - 2) as f32);
        let drag = |e: &mut Editor, by: (f32, f32)| {
            let s = scene(e);
            let at = corner(rect_of(e, Slot::StatBox));
            assert!(e.press(&s, at), "the corner takes hold");
            e.drag_to(&s, (at.0 + by.0, at.1 + by.1), true);
            e.release();
        };
        // less than half a step more: still 1, and nothing pinned larger
        drag(&mut e, (w as f32 * 0.4, 0.0));
        assert_eq!(e.pins()["stat_box"].size.scale, Some(1));
        assert_eq!(
            (rect_of(&e, Slot::StatBox).w, rect_of(&e, Slot::StatBox).h),
            (w, h)
        );
        // past half a step: twice the size, top left where it was
        let top_left = |e: &Editor| (rect_of(e, Slot::StatBox).x, rect_of(e, Slot::StatBox).y);
        let at = top_left(&e);
        drag(&mut e, (w as f32 * 0.6, 0.0));
        assert_eq!(e.pins()["stat_box"].size.scale, Some(2));
        let r = rect_of(&e, Slot::StatBox);
        assert_eq!((r.w, r.h), (2 * w, 2 * h));
        assert_eq!(top_left(&e), at, "only the far edges move");
        // down along the other edge: 3
        drag(&mut e, (0.0, h as f32));
        assert_eq!(e.pins()["stat_box"].size.scale, Some(3));
        // back along one edge only: either edge steps it down as well
        drag(&mut e, (-(w as f32) * 1.6, 0.0));
        assert_eq!(
            e.pins()["stat_box"].size.scale,
            Some(1),
            "3w - 1.6w is nearest w"
        );
        drag(&mut e, (0.0, h as f32 * 1.2));
        assert_eq!(
            e.pins()["stat_box"].size.scale,
            Some(2),
            "h + 1.2h is nearest 2h"
        );
        drag(&mut e, (0.0, -(h as f32) * 0.6));
        assert_eq!(
            e.pins()["stat_box"].size.scale,
            Some(1),
            "up the bottom edge alone"
        );
        drag(&mut e, (w as f32 * 2.0, 0.0));
        assert_eq!(e.pins()["stat_box"].size.scale, Some(3));
        // far past the smallest: 1, never less
        drag(&mut e, (-(4 * w) as f32, -(4 * h) as f32));
        assert_eq!(e.pins()["stat_box"].size.scale, Some(1));
        let r = rect_of(&e, Slot::StatBox);
        assert_eq!((r.w, r.h), (w, h));
        // scaled up again, then reset: back to its classic rect, unpinned
        drag(&mut e, (w as f32 * 3.0, 0.0));
        assert_eq!(e.pins()["stat_box"].size.scale, Some(4));
        let s = scene(&e);
        e.key(&s, KeyCode::KeyR, false);
        assert!(!e.pins().contains_key("stat_box"));
        assert_eq!(rect_of(&e, Slot::StatBox), classic);
    }

    /// A scaled part moves and snaps by the size it is drawn at: the
    /// player list at scale 2 comes flush with the screen's right edge by
    /// its doubled width, and dragged past it stays wholly on screen.
    #[test]
    fn a_scaled_part_moves_and_snaps_by_its_scaled_size() {
        let mut pins = BTreeMap::new();
        pins.insert(
            "stat_box".to_string(),
            crate::config::parse_pin("scale=2").expect("pin"),
        );
        let mut e = Editor::new(&pins);
        let r = rect_of(&e, Slot::StatBox);
        assert_eq!((r.w, r.h), (320, 160), "twice 160 x 80");
        // within snapping distance of the right edge: flush by 320
        let s = scene(&e);
        e.press(&s, (100.0, 100.0));
        e.drag_to(&s, (100.0 + 318.0, 100.0), false);
        e.release();
        let r = rect_of(&e, Slot::StatBox);
        assert_eq!(r.x + r.w, 640, "flush by its scaled width");
        // far past it: kept on screen, at its scaled size
        let s = scene(&e);
        e.press(&s, (400.0, 100.0));
        e.drag_to(&s, (1000.0, 700.0), true);
        e.release();
        let r = rect_of(&e, Slot::StatBox);
        assert_eq!((r.w, r.h), (320, 160));
        assert!(
            r.x >= 0 && r.y >= 0 && r.x + r.w <= 640 && r.y + r.h <= 480,
            "{r:?}"
        );
    }

    /// A turned column scales from its turned size: the row's length and
    /// height double together.
    #[test]
    fn a_turned_column_scales_as_a_row() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        e.pick("items");
        e.key(&s, KeyCode::KeyT, false);
        let row = rect_of(&e, Slot::Items);
        assert!(row.w > row.h, "a row");
        let s = scene(&e);
        let at = ((row.x + row.w - 2) as f32, (row.y + row.h - 2) as f32);
        assert!(e.press(&s, at));
        e.drag_to(&s, (at.0 + row.w as f32, at.1), true);
        e.release();
        let pin = e.pins()["items"];
        assert!(pin.row);
        assert_eq!(pin.size.scale, Some(2));
        let r = rect_of(&e, Slot::Items);
        assert_eq!((r.w, r.h), (2 * row.w, 2 * row.h));
    }

    /// The radar stays square and within its range however it is pulled.
    #[test]
    fn a_resized_radar_stays_in_range() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        e.press(&s, (560.0, 400.0));
        e.release();
        let s = scene(&e);
        e.press(&s, (631.0, 471.0));
        e.drag_to(&s, (500.0, 400.0), false);
        e.release();
        let r = rect_of(&e, Slot::Radar);
        assert_eq!(
            r,
            Rect::new(520, 360, 64, 64),
            "the smallest, top left kept"
        );
        // Pulled wider than tall: square, from the same top left.
        let s = scene(&e);
        e.press(&s, (581.0, 421.0));
        e.drag_to(&s, (601.0, 425.0), false);
        e.release();
        assert_eq!(rect_of(&e, Slot::Radar), Rect::new(520, 360, 84, 84));
    }

    /// A click on a part picks it and changes nothing: no pin, no move, even
    /// for a part a snap would pull.
    #[test]
    fn a_click_alone_moves_nothing() {
        let mut e = Editor::new(&BTreeMap::new());
        for at in [(580.0, 420.0), (300.0, 10.0)] {
            let s = scene(&e);
            let before = s.clone();
            assert!(e.press(&s, at));
            e.drag_to(&s, at, false);
            e.release();
            assert!(e.pins().is_empty(), "nothing pinned");
            assert_eq!(scene(&e), before, "nothing moved");
        }
        assert_eq!(e.picked.as_deref(), Some("energy_bar"));
    }

    /// A click's jitter, under three units, is not a drag: the part stays
    /// where it is, unpinned, even next to an edge a snap would pull it to.
    /// Three units on, it moves with the pointer, and doesn't jump.
    #[test]
    fn click_jitter_moves_nothing() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        let before = s.clone();
        e.press(&s, (580.0, 420.0));
        e.drag_to(&s, (582.0, 418.0), false);
        e.drag_to(&s, (578.4, 421.0), false);
        assert!(e.pins().is_empty(), "nothing pinned");
        assert_eq!(scene(&e), before, "nothing moved");
        assert!(e.guides.is_empty());
        e.drag_to(&s, (560.0, 380.0), true);
        e.release();
        assert_eq!(rect_of(&e, Slot::Radar), Rect::new(500, 320, 114, 114));
    }

    /// The radar's side follows the axis dragged further: in along x alone
    /// it shrinks, though its height was not pulled; down along y it grows
    /// to the screen's bottom edge and snaps flush there, the width
    /// following, with only that guide shown.
    #[test]
    fn the_radar_resizes_along_the_axis_dragged() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        e.pick("radar");
        e.press(&s, (631.0, 471.0));
        e.drag_to(&s, (601.0, 469.0), false);
        e.release();
        assert_eq!(rect_of(&e, Slot::Radar), Rect::new(520, 360, 84, 84));
        let s = scene(&e);
        e.press(&s, (601.0, 441.0));
        e.drag_to(&s, (602.0, 474.0), false);
        assert_eq!(e.guides, [Guide::Horizontal(480)]);
        e.release();
        assert_eq!(rect_of(&e, Slot::Radar), Rect::new(520, 360, 120, 120));
    }

    /// T turns the items and not the energy bar, H hides and shows, R puts a
    /// part back, and a pin left saying nothing is dropped.
    #[test]
    fn turn_hide_and_reset_a_part() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        e.pick("items");
        assert_eq!(e.key(&s, KeyCode::KeyT, false), Done::Open);
        assert!(e.pins()["items"].row);
        assert_eq!(rect_of(&e, Slot::Items).h, 26, "a row now");
        e.key(&s, KeyCode::KeyT, false);
        assert!(
            !e.pins().contains_key("items"),
            "turned back: nothing pinned"
        );
        e.pick("energy_bar");
        e.key(&s, KeyCode::KeyT, false);
        assert!(!e.pins().contains_key("energy_bar"), "the bar doesn't turn");
        e.key(&s, KeyCode::KeyH, false);
        assert!(e.pins()["energy_bar"].hidden);
        e.key(&s, KeyCode::ArrowDown, true);
        assert_eq!(e.pins()["energy_bar"].place.expect("moved").dy, 8);
        e.key(&s, KeyCode::KeyR, false);
        assert!(e.pins().is_empty() && !e.changed());
    }

    /// Enter keeps and Esc cancels; the editor reports which, and the pins
    /// it opened on are what Esc goes back to.
    #[test]
    fn enter_keeps_and_esc_cancels() {
        let mut pins = BTreeMap::new();
        pins.insert(
            "radar".to_string(),
            crate::config::parse_pin("side=96").expect("pin"),
        );
        let mut e = Editor::new(&pins);
        let s = scene(&e);
        e.pick("radar");
        e.key(&s, KeyCode::KeyH, false);
        assert!(e.changed());
        assert_eq!(e.key(&s, KeyCode::Escape, false), Done::Cancel);
        assert_eq!(e.key(&s, KeyCode::Enter, false), Done::Keep);
        assert_eq!(e.key(&s, KeyCode::NumpadEnter, false), Done::Keep);
    }

    /// Tab walks the parts that take room, and a press on nothing picks
    /// nothing.
    #[test]
    fn tab_picks_and_a_miss_unpicks() {
        let mut e = Editor::new(&BTreeMap::new());
        let s = scene(&e);
        e.key(&s, KeyCode::Tab, false);
        assert_eq!(e.picked.as_deref(), Some("energy_bar"));
        e.key(&s, KeyCode::Tab, true);
        assert_eq!(e.picked.as_deref(), Some("centre_note"));
        assert!(!e.press(&s, (300.0, 300.0)));
        assert_eq!(e.picked.as_deref(), None);
    }

    /// A pack's panel is a part like the slots, keyed by pack and name, and
    /// resizes in its own w and h.
    #[test]
    fn a_panel_pin_is_keyed_by_pack_and_name() {
        use oss_sandbox::hud_slots::Panel;
        let c = test_classic();
        let panel = Panel {
            pack: "example-pack".into(),
            name: "score".into(),
            w: 80,
            h: 40,
            min: (40, 20),
            max: (200, 100),
            place: Place {
                anchor: Anchor::MC,
                dx: 0,
                dy: 0,
            },
            boxed: false,
        };
        let mut e = Editor::new(&BTreeMap::new());
        let lay = |e: &Editor| {
            let state = State {
                pins: e.pins().clone(),
                panels: vec![panel.clone()],
                ..State::default()
            };
            Scene::of(&Layout::new(c, &state))
        };
        let s = lay(&e);
        let p = s.part("example-pack:score").expect("the panel is a part");
        assert_eq!(p.kind, Kind::Panel { resizable: true });
        let at = (p.rect.x as f32 + 10.0, p.rect.y as f32 + 10.0);
        e.press(&s, at);
        e.release();
        let s = lay(&e);
        let r = s.part("example-pack:score").expect("panel").rect;
        e.press(&s, ((r.x + r.w - 2) as f32, (r.y + r.h - 2) as f32));
        e.drag_to(&s, ((r.x + r.w + 30) as f32, (r.y + r.h + 10) as f32), true);
        e.release();
        let pin = e.pins()["example-pack:score"];
        assert_eq!((pin.size.w, pin.size.h), (Some(112), Some(52)));
    }

    /// A panel resizes only within the range its pack gave it: dragged past
    /// its max it stops there, and one with no range has no handle, so its
    /// corner moves it like anywhere else on it.
    #[test]
    fn a_panel_resizes_within_its_range_or_not_at_all() {
        let c = test_classic();
        let panel = |name: &str, max: (i32, i32)| oss_sandbox::hud_slots::Panel {
            pack: "example-pack".into(),
            name: name.into(),
            w: 60,
            h: 30,
            min: (60, 30),
            max,
            place: Place {
                anchor: Anchor::MC,
                dx: 0,
                dy: 0,
            },
            boxed: true,
        };
        let panels = vec![panel("grows", (100, 50)), panel("fixed", (60, 30))];
        let lay = |e: &Editor| {
            let state = State {
                pins: e.pins().clone(),
                panels: panels.clone(),
                ..State::default()
            };
            Scene::of(&Layout::new(c, &state))
        };
        let mut e = Editor::new(&BTreeMap::new());
        let s = lay(&e);
        let fixed = s.part("example-pack:fixed").expect("a part");
        assert_eq!(fixed.kind, Kind::Panel { resizable: false });
        // Picked first: the handle is the picked part's.
        let corner = |r: Rect| ((r.x + r.w - 2) as f32, (r.y + r.h - 2) as f32);
        let r = s.part("example-pack:grows").expect("a part").rect;
        e.press(&s, (r.x as f32 + 10.0, r.y as f32 + 10.0));
        e.release();
        let s = lay(&e);
        e.press(&s, corner(r));
        e.drag_to(
            &s,
            ((r.x + r.w + 200) as f32, (r.y + r.h + 200) as f32),
            true,
        );
        e.release();
        let s = lay(&e);
        let grown = s.part("example-pack:grows").expect("a part").rect;
        assert_eq!((grown.w, grown.h), (100, 50), "stopped at its max");

        let r = s.part("example-pack:fixed").expect("a part").rect;
        e.press(&s, (r.x as f32 + 10.0, r.y as f32 + 10.0));
        e.release();
        let s = lay(&e);
        e.press(&s, corner(r));
        e.drag_to(&s, ((r.x + r.w + 40) as f32, (r.y + r.h + 20) as f32), true);
        e.release();
        let s = lay(&e);
        let moved = s.part("example-pack:fixed").expect("a part").rect;
        assert_eq!((moved.w, moved.h), (60, 30), "the same size");
        assert_eq!((moved.x, moved.y), (r.x + 42, r.y + 22), "moved instead");
        assert!(e.pins()["example-pack:fixed"].size == Default::default());
    }

    /// A pack's panel is a part like the game's for snapping (#562): dragged
    /// near the stat box it snaps flush beside it and breaks away past it,
    /// a game part dragged near the panel snaps to the panel, and the
    /// panel's corner snaps its edge while resizing.
    #[test]
    fn snapping_treats_a_pack_panel_as_a_part() {
        let c = test_classic();
        let panels = vec![oss_sandbox::hud_slots::Panel {
            pack: "example-pack".into(),
            name: "flags".into(),
            w: 60,
            h: 30,
            min: (40, 20),
            max: (400, 100),
            place: Place {
                anchor: Anchor::MC,
                dx: 0,
                dy: 0,
            },
            boxed: true,
        }];
        let lay = |e: &Editor| {
            let state = State {
                pins: e.pins().clone(),
                panels: panels.clone(),
                ..State::default()
            };
            Scene::of(&Layout::new(c, &state))
        };
        let rect = |e: &Editor, key: &str| lay(e).part(key).expect("a part").rect;
        let key = "example-pack:flags";
        let mut e = Editor::new(&BTreeMap::new());
        let list = rect(&e, "stat_box");
        let p = rect(&e, key);
        // Dragged left to 3 past the list's right edge and down level with
        // it: within the distance, so flush beside it.
        let grab = ((p.x + 10) as f32, (p.y + 10) as f32);
        let to = |x: i32, y: i32| ((x + 10) as f32, (y + 10) as f32);
        e.press(&lay(&e), grab);
        let s = lay(&e);
        e.drag_to(&s, to(list.x + list.w + 3, list.y + 20), false);
        assert_eq!(
            rect(&e, key).x,
            list.x + list.w,
            "snapped flush to the list"
        );
        // On past it: over the list, where the player takes it.
        e.drag_to(&s, to(list.x + list.w - 20, list.y + 20), false);
        assert_eq!(rect(&e, key).x, list.x + list.w - 20);
        assert!(
            rect(&e, key).overlaps(&list),
            "overlap is the player's call"
        );
        e.release();
        assert_eq!(rect(&e, key).x, list.x + list.w - 20, "and it lands there");

        // Back to the middle, then the radar is brought to 4 below it: it
        // snaps flush under the panel.
        let mut e = Editor::new(&BTreeMap::new());
        let p = rect(&e, key);
        let radar = rect(&e, "radar");
        let grab = ((radar.x + 10) as f32, (radar.y + 10) as f32);
        e.press(&lay(&e), grab);
        let s = lay(&e);
        e.drag_to(&s, ((p.x + 10) as f32, (p.y + p.h + 4 + 10) as f32), false);
        assert_eq!(rect(&e, "radar").y, p.y + p.h, "snapped flush under it");
        e.release();

        // The panel's corner, dragged to 3 short of the screen's right edge,
        // snaps its right edge there.
        let mut e = Editor::new(&BTreeMap::new());
        let p = rect(&e, key);
        e.press(&lay(&e), ((p.x + 10) as f32, (p.y + 10) as f32));
        e.release();
        let corner = ((p.x + p.w - 2) as f32, (p.y + p.h - 2) as f32);
        let s = lay(&e);
        e.press(&s, corner);
        let grow = (640 - 3 - (p.x + p.w)) as f32;
        e.drag_to(&s, (corner.0 + grow, corner.1), false);
        e.release();
        let grown = rect(&e, key);
        assert_eq!(grown.x + grown.w, 640, "its edge snapped to the screen's");
    }

    /// The place a pin is given puts the part back where it was, whatever
    /// third of the screen it is in.
    #[test]
    fn a_place_puts_a_part_back_where_it_was() {
        use oss_sandbox::hud_slots::place;
        for r in [
            Rect::new(10, 10, 50, 20),
            Rect::new(300, 230, 50, 20),
            Rect::new(580, 450, 50, 20),
            Rect::new(0, 460, 640, 20),
        ] {
            let p = place_at(r, (640, 480));
            assert_eq!(place(p, r.w, r.h, 640, 480), r, "{p:?}");
        }
    }
}
