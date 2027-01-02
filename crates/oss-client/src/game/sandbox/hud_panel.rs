//! The player's side of the HUD slots (lua-client-api, "The player's side"):
//! the HUD menu, the layout editor in the game, and the reset.
//!
//! - **The HUD menu**, from the Esc menu (H) or `?hud`: who draws each part,
//!   "Let packs change my HUD", the HUD style, Boxed HUD, Edit layout,
//!   Reset to classic and Clear my changes. A click on a part's row opens
//!   the editor on that part.
//!   The style (S) steps through the zone's HUD styles, then the player's
//!   own, marked "(yours)", then none (lua-client-api "HUD styles"); the
//!   player's pins still win over it.
//! - **The layout editor** ([`crate::game::hud::editor`]) edits a copy of the
//!   pins, which the HUD is laid out from while it is up; Enter keeps the
//!   copy, Esc throws it away.
//! - **The reset** (the menu's R, `?hud reset`, or `hud_reset` once the
//!   player binds a key to it; it has none by default, as Ctrl is the gun)
//!   clears every pin, and the same again within 10 seconds puts them back.
//! - **Clear my changes** (the menu's C, `?hud clear`) puts every `[hud]`
//!   setting back to its default ([`crate::config::Hud::default`]): the
//!   pins, "Let packs change my HUD" and Boxed HUD. The same again within
//!   10 seconds puts the whole previous `[hud]` back. The HUD style is kept
//!   with the Packs menu's choices, so it is not one of them.
//!
//! While the menu or the editor is up they are drawn over every pack, no
//! pack gets a key, a click or the wheel, and the gamepad flies nothing;
//! the pad's Start or B (East) closes them.

use std::collections::BTreeMap;

use oss_sandbox::hud_slots::{By, Pin, Slot};
use winit::keyboard::KeyCode;

use super::Sandbox;
use crate::game::hud::editor::{Done, Editor, Scene, slot_label};
use crate::game::input::Stroke;
use crate::game::start_spots::Rect;
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

/// How long the undo of a reset or a clear lasts, in seconds.
pub const UNDO_SECS: f32 = 10.0;

/// What the last reset or clear took away, for its undo.
#[derive(Debug)]
enum Undo {
    /// Reset to classic: the pins it cleared.
    Pins(BTreeMap<String, Pin>),
    /// Clear my changes: the whole `[hud]` as it was.
    Hud(crate::config::Hud),
}

/// The HUD menu and editor's state in the game.
#[derive(Debug, Default)]
pub struct HudEdit {
    /// The HUD menu, while it is up.
    menu: Option<HudMenu>,
    /// The layout editor, while it is up.
    editor: Option<Editor>,
    /// What the last reset or clear took away, and until when doing the
    /// same again puts it back.
    undo: Option<(Undo, f32)>,
    /// The reset key's name, for the message a reset leaves.
    pub reset_key: String,
    /// Shift is held: a drag in the editor doesn't snap.
    shift: bool,
}

impl HudEdit {
    /// Whether the layout editor is up.
    #[cfg(test)]
    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }

    /// Whether the menu or the editor is up.
    pub fn open(&self) -> bool {
        self.menu.is_some() || self.editor.is_some()
    }

    /// The pins the HUD is laid out from: the editor's copy while it is up.
    pub fn pins<'a>(&'a self, kept: &'a BTreeMap<String, Pin>) -> &'a BTreeMap<String, Pin> {
        self.editor.as_ref().map_or(kept, Editor::pins)
    }
}

/// What a click on a row of the HUD menu does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Part(String),
    Packs,
    Style,
    Boxed,
    Edit,
    Reset,
    Clear,
    Close,
}

#[derive(Debug, Default)]
struct HudMenu {
    /// Where each row answers a click, as last drawn.
    spots: Vec<(Rect, Row)>,
    /// The first part row shown, when the parts don't all fit.
    scroll: usize,
    /// How many part rows fit, as last drawn.
    page: usize,
}

/// The menu's rows below the parts: a gap, Let packs change my HUD, HUD
/// style, Boxed HUD, Edit layout, Reset to classic, Clear my changes and
/// the closing line.
const MENU_TAIL: usize = 8;

/// Of `parts` part rows, which the menu shows in a screen `view_h` high:
/// the first and how many, with `scroll` kept in range. When they don't all
/// fit, one row says which are shown and how to scroll.
fn menu_window(parts: usize, scroll: usize, view_h: f32) -> (usize, usize, bool) {
    let room = ((view_h - 8.0 - 18.0) / 12.0).floor().max(0.0) as usize;
    let fit = room.saturating_sub(MENU_TAIL).max(1);
    if parts <= fit {
        return (0, parts, false);
    }
    let shown = fit.saturating_sub(1).max(1);
    let first = scroll.min(parts - shown);
    (first, shown, true)
}

/// Who draws a part, for its row in the menu.
fn who(by: &By, shown: bool) -> String {
    let who = match by {
        By::Classic => "the game".to_string(),
        By::Player => "you".to_string(),
        By::Pack(id) => id.clone(),
    };
    if shown { who } else { format!("{who}, hidden") }
}

impl Sandbox {
    /// Esc then H, or `?hud`: the HUD menu.
    pub(super) fn open_hud_menu(&mut self) {
        self.hud_edit.editor = None;
        self.hud_edit.menu = Some(HudMenu::default());
    }

    /// The layout editor, on the player's pins, with `pick` picked.
    pub(super) fn open_hud_editor(&mut self, pick: Option<&str>) {
        let mut editor = Editor::new(&self.hud.pins);
        if let Some(key) = pick {
            editor.pick(key);
        }
        self.hud_edit.menu = None;
        self.hud_edit.editor = Some(editor);
    }

    /// The parts as the HUD is laid out this frame.
    fn hud_scene(&self) -> Scene {
        Scene::of(&self.hud_layout)
    }

    /// Keys while the HUD menu or editor is up, which has every key until it
    /// is let go, so none of them flies the ship.
    pub(super) fn hud_edit_input(&mut self, strokes: &[Stroke], shift: bool) {
        self.hud_edit.shift = shift;
        self.keys_taken.extend(strokes.iter().filter_map(|s| s.key));
        for stroke in strokes {
            // A held arrow keeps nudging; every other key acts once.
            let arrow = |k: &KeyCode| {
                matches!(
                    k,
                    KeyCode::ArrowLeft
                        | KeyCode::ArrowRight
                        | KeyCode::ArrowUp
                        | KeyCode::ArrowDown
                )
            };
            let Some(key) = stroke.key.filter(|k| !stroke.repeat || arrow(k)) else {
                continue;
            };
            if self.hud_edit.editor.is_some() {
                self.hud_editor_key(key, shift);
            } else if self.hud_edit.menu.is_some() {
                self.hud_menu_key(key);
            }
        }
    }

    fn hud_editor_key(&mut self, key: KeyCode, shift: bool) {
        let scene = self.hud_scene();
        let Some(editor) = self.hud_edit.editor.as_mut() else {
            return;
        };
        match editor.key(&scene, key, shift) {
            Done::Open => {}
            Done::Keep => {
                if editor.changed() {
                    self.hud.pins = editor.pins().clone();
                    self.hud_changed = true;
                    // A new layout: a reset before it is no longer undone.
                    self.hud_edit.undo = None;
                    self.message("HUD layout kept.", color::GREEN);
                }
                self.hud_edit.editor = None;
            }
            Done::Cancel => {
                if editor.changed() {
                    self.message("HUD layout changes thrown away.", color::YELLOW);
                }
                self.hud_edit.editor = None;
            }
        }
    }

    fn hud_menu_key(&mut self, key: KeyCode) {
        let page = self.hud_edit.menu.as_ref().map_or(1, |m| m.page.max(1)) as isize;
        let by = match key {
            KeyCode::ArrowUp => Some(-1),
            KeyCode::ArrowDown => Some(1),
            KeyCode::PageUp => Some(-page),
            KeyCode::PageDown => Some(page),
            _ => None,
        };
        if let Some(by) = by {
            self.hud_menu_scroll(by);
            return;
        }
        let row = match key {
            KeyCode::KeyP => Row::Packs,
            KeyCode::KeyS => Row::Style,
            KeyCode::KeyB => Row::Boxed,
            KeyCode::KeyE => Row::Edit,
            KeyCode::KeyR => Row::Reset,
            KeyCode::KeyC => Row::Clear,
            KeyCode::Escape | KeyCode::KeyH => Row::Close,
            _ => return,
        };
        self.hud_menu_row(row);
    }

    /// Scrolls the menu's part rows by `by`, down for more than 0. The
    /// wheel, the arrows and Page Up/Down.
    pub(super) fn hud_menu_scroll(&mut self, by: isize) {
        let parts = self.hud_menu_parts().len();
        let Some(menu) = self.hud_edit.menu.as_mut() else {
            return;
        };
        let last = parts.saturating_sub(menu.page.max(1));
        menu.scroll = menu.scroll.saturating_add_signed(by).min(last);
    }

    fn hud_menu_row(&mut self, row: Row) {
        match row {
            Row::Part(key) => self.open_hud_editor(Some(&key)),
            Row::Packs => {
                self.hud.packs_on = !self.hud.packs_on;
                self.hud_changed = true;
            }
            Row::Style => self.next_hud_style(),
            Row::Boxed => {
                self.hud.boxed = !self.hud.boxed;
                self.hud_changed = true;
            }
            Row::Edit => self.open_hud_editor(None),
            Row::Reset => {
                let text = self.hud_reset("R");
                self.message(text, color::YELLOW);
            }
            Row::Clear => {
                let text = self.hud_clear("C");
                self.message(text, color::YELLOW);
            }
            Row::Close => self.hud_edit.menu = None,
        }
    }

    /// The reset key, `?hud reset` and the menu's Reset to classic: clears
    /// every pin, or within [`UNDO_SECS`] of a reset puts them back, unless
    /// the pins have changed since. `again` is what the player presses to
    /// undo, as they reset: the key, `?hud reset`, or R in the menu.
    /// Returns what to tell the player.
    pub(super) fn hud_reset(&mut self, again: &str) -> String {
        // Only a reset's own undo: a clear's is left for the clear.
        if self.hud.pins.is_empty()
            && let Some((Undo::Pins(_), until)) = &self.hud_edit.undo
            && self.clock < *until
            && let Some((Undo::Pins(pins), _)) = self.hud_edit.undo.take()
        {
            self.hud.pins = pins;
            self.hud_changed = true;
            return "HUD changes put back.".to_string();
        }
        if self.hud.pins.is_empty() {
            return "The HUD is already classic.".to_string();
        }
        let pins = std::mem::take(&mut self.hud.pins);
        self.hud_edit.undo = Some((Undo::Pins(pins), self.clock + UNDO_SECS));
        self.hud_changed = true;
        format!("HUD reset to classic. {again} again to undo.")
    }

    /// `?hud clear` and the menu's Clear my changes: puts every `[hud]`
    /// setting back to its default, the pins, "Let packs change my HUD" and
    /// Boxed HUD, where Reset to classic clears the pins only. Within
    /// [`UNDO_SECS`] it puts the whole previous `[hud]` back, unless a
    /// setting has changed since. `again` is what the player presses to
    /// undo. Returns what to tell the player.
    pub(super) fn hud_clear(&mut self, again: &str) -> String {
        let default = crate::config::Hud::default();
        // Only a clear's own undo: a reset's is left for the reset.
        if self.hud == default
            && let Some((Undo::Hud(_), until)) = &self.hud_edit.undo
            && self.clock < *until
            && let Some((Undo::Hud(before), _)) = self.hud_edit.undo.take()
        {
            self.hud = before;
            self.hud_changed = true;
            return "HUD settings put back.".to_string();
        }
        if self.hud == default {
            return "The HUD settings are already the defaults.".to_string();
        }
        let before = std::mem::replace(&mut self.hud, default);
        self.hud_edit.undo = Some((Undo::Hud(before), self.clock + UNDO_SECS));
        self.hud_changed = true;
        format!("HUD settings back to the defaults. {again} again to undo.")
    }

    /// A left press while the HUD menu or editor is up: they have the
    /// pointer. Returns whether they are up.
    pub(super) fn hud_edit_click(&mut self, x: f32, y: f32) -> bool {
        if self.hud_edit.editor.is_some() {
            let scene = self.hud_scene();
            if let Some(editor) = self.hud_edit.editor.as_mut() {
                editor.press(&scene, (x, y));
            }
            return true;
        }
        let Some(menu) = self.hud_edit.menu.as_ref() else {
            return false;
        };
        let row = menu
            .spots
            .iter()
            .find(|(r, _)| r.holds(x, y))
            .map(|(_, row)| row.clone());
        if let Some(row) = row {
            self.hud_menu_row(row);
        }
        true
    }

    /// The pointer each frame: a part being dragged follows it, and is let
    /// go with the button.
    pub(super) fn hud_edit_pointer(&mut self, at: Option<(f32, f32)>, released: bool) {
        if !self.hud_edit.editor.as_ref().is_some_and(Editor::dragging) {
            return;
        }
        let scene = self.hud_scene();
        let free = self.hud_edit.shift;
        let Some(editor) = self.hud_edit.editor.as_mut() else {
            return;
        };
        if let Some(at) = at {
            editor.drag_to(&scene, at, free);
        }
        if released {
            editor.release();
        }
    }

    /// The menu's row for each part: its name, then who draws it. A
    /// pack's panel is named by its own name, and its pack draws it until
    /// the player pins it.
    fn hud_menu_parts(&self) -> Vec<(String, u32, Option<Row>)> {
        let mut lines = Vec::new();
        let Some(resolved) = self.hud_layout.resolved.as_ref() else {
            return lines;
        };
        for (slot, p) in Slot::ALL.into_iter().zip(&resolved.slots) {
            let text = format!("{:<16}{}", slot_label(slot), who(&p.by, p.shown));
            lines.push((text, color::WHITE, Some(Row::Part(slot.name().into()))));
        }
        for (key, p) in &resolved.panels {
            let name = key.split_once(':').map_or(key.as_str(), |(_, n)| n);
            let name: String = name.chars().take(15).collect();
            let text = format!("{name:<16}{}", who(&p.by, p.shown));
            lines.push((text, color::WHITE, Some(Row::Part(key.clone()))));
        }
        lines
    }

    /// Draws the menu or the editor over everything else, while it is up.
    pub(super) fn draw_hud_edit(&mut self, c: &Canvas, r: &mut Renderer) {
        if let Some(editor) = self.hud_edit.editor.as_ref() {
            editor.draw(&self.hud_scene(), c, r);
            return;
        }
        if self.hud_edit.menu.is_none() {
            return;
        }
        let parts = self.hud_menu_parts();
        let scroll = self.hud_edit.menu.as_ref().map_or(0, |m| m.scroll);
        let (first, shown, more) = menu_window(parts.len(), scroll, c.view_h);
        if let Some(menu) = self.hud_edit.menu.as_mut() {
            menu.scroll = first;
            menu.page = shown;
        }
        let total = parts.len();
        let mut lines: Vec<_> = parts.into_iter().skip(first).take(shown).collect();
        if more {
            lines.push((
                format!(
                    "Parts {}-{} of {total}: Up/Down or the wheel",
                    first + 1,
                    first + shown
                ),
                color::YELLOW,
                None,
            ));
        }
        let packs = if self.hud.packs_on { "on" } else { "off" };
        lines.push((String::new(), color::WHITE, None));
        lines.push((
            format!("{:<36}{packs}", "P = Let packs change my HUD"),
            color::WHITE,
            Some(Row::Packs),
        ));
        let style = match self.pack_list.picked_row() {
            Some(row) => style_label(&row.name, row.entry.is_some()),
            None => "none".into(),
        };
        lines.push((
            format!("{:<20}{style:>16}", "S = HUD style"),
            color::WHITE,
            Some(Row::Style),
        ));
        let boxed = if self.hud.boxed { "on" } else { "off" };
        lines.push((
            format!("{:<36}{boxed}", "B = Boxed HUD"),
            color::WHITE,
            Some(Row::Boxed),
        ));
        lines.push(("E = Edit layout".into(), color::WHITE, Some(Row::Edit)));
        lines.push((
            "R = Reset to classic: layout only".into(),
            color::WHITE,
            Some(Row::Reset),
        ));
        lines.push((
            "C = Clear my changes: layout, P and B".into(),
            color::WHITE,
            Some(Row::Clear),
        ));
        lines.push((
            "Click a part to move it. Esc closes".into(),
            color::YELLOW,
            Some(Row::Close),
        ));
        let w = 40.0 * 8.0;
        let h = 18.0 + lines.len() as f32 * 12.0;
        let x = ((c.view_w - w) / 2.0).floor();
        let y = ((c.view_h - h) / 2.0).floor().max(4.0);
        c.panel(r, x, y, w, h);
        c.text_center(r, x + w / 2.0, y + 1.0, color::GREEN, "-= HUD =-");
        c.separator(r, x, y + 13.0, w);
        let mut spots = Vec::new();
        for (i, (text, colour, row)) in lines.into_iter().enumerate() {
            let ty = y + 18.0 + i as f32 * 12.0;
            c.text(r, x + 2.0, ty, colour, &text);
            if let Some(row) = row {
                spots.push((Rect::new(x, ty - 1.0, w, 12.0), row));
            }
        }
        if let Some(menu) = self.hud_edit.menu.as_mut() {
            menu.spots = spots;
        }
    }
}

/// The HUD menu's width for the style's name.
const STYLE_WIDTH: usize = 20;

/// The style's name for the HUD menu, cut to [`STYLE_WIDTH`]: one of the
/// player's own keeps its "(yours)", the name shortened first.
fn style_label(name: &str, yours: bool) -> String {
    const YOURS: &str = " (yours)";
    if !yours {
        return name.chars().take(STYLE_WIDTH).collect();
    }
    let name: String = name.chars().take(STYLE_WIDTH - YOURS.len()).collect();
    format!("{}{YOURS}", name.trim_end())
}

#[cfg(test)]
mod tests {
    use winit::keyboard::KeyCode;

    use crate::game::hud::{self, editor::test_classic};
    use crate::game::input::{Action, Binding, InputState, Mods, Stroke};
    use crate::game::sandbox::Sandbox;

    /// Each key as a frame: the HUD laid out from the pins it is drawn from
    /// (the editor's while it is up), then the key.
    fn keys(s: &mut Sandbox, k: &[KeyCode]) {
        for &key in k {
            s.hud_layout = hud::Layout::new(test_classic(), &s.hud_state());
            s.hud_edit_input(&[Stroke::press(key)], false);
        }
    }

    /// The HUD menu scrolls its part rows when they don't all fit: a small
    /// window shows a page of them and a line saying which, and the arrows,
    /// Page Up/Down and the wheel move through them without passing the
    /// ends (#568 review).
    #[test]
    fn the_hud_menu_scrolls_when_its_rows_overflow() {
        use super::menu_window;
        // 480 high: room for 37 rows, 29 of them parts. Ten fit whole.
        assert_eq!(menu_window(10, 0, 480.0), (0, 10, false));
        // 120 high: 7 rows, fewer than the menu's own 8: still one part,
        // and the "which" line.
        assert_eq!(menu_window(26, 0, 120.0), (0, 1, true));
        assert_eq!(menu_window(26, 99, 120.0), (25, 1, true), "kept in range");
        // 240 high: 17 rows, 9 for parts: eight, and the "which" line.
        assert_eq!(menu_window(40, 3, 240.0), (3, 8, true));

        let mut s = Sandbox::for_test();
        s.open_hud_menu();
        s.hud_layout = hud::Layout::new(test_classic(), &s.hud_state());
        let parts = s.hud_menu_parts().len();
        assert_eq!(parts, 10, "the classic parts");
        s.hud_edit.menu.as_mut().unwrap().page = 4;
        let scroll = |s: &Sandbox| s.hud_edit.menu.as_ref().unwrap().scroll;
        keys(&mut s, &[KeyCode::ArrowDown, KeyCode::ArrowDown]);
        assert_eq!(scroll(&s), 2);
        keys(&mut s, &[KeyCode::ArrowUp]);
        assert_eq!(scroll(&s), 1);
        keys(
            &mut s,
            &[KeyCode::PageDown, KeyCode::PageDown, KeyCode::PageDown],
        );
        assert_eq!(scroll(&s), parts - 4, "stops at the last page");
        keys(&mut s, &[KeyCode::PageUp; 9]);
        assert_eq!(scroll(&s), 0, "and at the top");
        assert!(s.wheel(0.0, 0.0, -1.0), "the menu takes the wheel");
        assert_eq!(scroll(&s), 1, "down a row");
        assert!(s.wheel(0.0, 0.0, 1.0));
        assert_eq!(scroll(&s), 0);
        assert!(s.hud_edit.open(), "scrolling leaves it up");
    }

    /// The game lays its HUD out from the packs' slot board (#526): a pack
    /// drawing the energy bar itself has the client draw none there, its
    /// `energy_below` point still under the bar, and a pack's boxed panel
    /// is placed clear of the parts at its corner, with its frame.
    #[test]
    #[cfg(feature = "scripts")]
    fn the_hud_is_laid_out_from_the_packs_slot_board() {
        use oss_sandbox::hud_slots::{Anchor, Slot};
        let mut s = Sandbox::for_test();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/bots");
        let mut pack = oss_session::pack::load_local(&dir).expect("a pack to start from");
        pack.manifest.pack_id = "test.ctf".into();
        pack.manifest.api_version = 2;
        pack.files = std::collections::BTreeMap::from([(
            "scripts/main.lua".to_string(),
            b"function on_load()\n\
               oss.hud_take('energy_bar', { draw = 'own' })\n\
               oss.hud_panel('flags', { w = 96, h = 24, place = { anchor = 'tr' }, frame = 'box' })\n\
             end"
                .to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        s.pack_host.start(&pack, 1, Default::default());
        s.lay_out_hud(test_classic());
        let l = &s.hud_layout;
        assert!(!l.drawn(Slot::EnergyBar), "the pack draws it");
        assert!(l.shown(Slot::EnergyBar), "and it is shown");
        let r = l.resolved.as_ref().unwrap();
        let bar = r.slots[Slot::EnergyBar as usize].rect;
        assert_eq!(bar, test_classic().rects[Slot::EnergyBar as usize]);
        assert_eq!(bar.point(Anchor::BC), (320, 20), "energy_below's corner");
        let (key, flags) = &r.panels[0];
        assert_eq!(key, "test.ctf:flags");
        assert!(flags.shown && flags.boxed);
        for slot in [Slot::EnergyNumber, Slot::Status, Slot::Effects] {
            let other = r.slots[slot as usize].rect;
            assert!(!flags.rect.overlaps(&other), "clear of {slot:?}");
        }
        let home = flags.rect;
        // The menu says who draws each: the pack, by its id.
        let rows = |s: &Sandbox| -> Vec<String> {
            s.hud_menu_parts().into_iter().map(|(t, ..)| t).collect()
        };
        let menu = rows(&s);
        assert!(
            menu.contains(&format!("{:<16}test.ctf", "Energy bar")),
            "{menu:?}"
        );
        assert!(
            menu.contains(&format!("{:<16}test.ctf", "flags")),
            "{menu:?}"
        );
        // The player's pin moves it, as `?hud pin` does, and it is theirs.
        assert!(s.client_command("?hud pin test.ctf:flags at=bl,0,0"));
        s.lay_out_hud(test_classic());
        let r = s.hud_layout.resolved.as_ref().unwrap();
        let pinned = oss_sandbox::hud_slots::Rect::new(0, 456, 96, 24);
        assert_eq!(r.panels[0].1.rect, pinned);
        assert!(rows(&s).contains(&format!("{:<16}you", "flags")));
        // The reset puts it back where its pack had it; again puts the pin
        // back.
        s.hud_reset("R");
        s.lay_out_hud(test_classic());
        assert_eq!(
            s.hud_layout.resolved.as_ref().unwrap().panels[0].1.rect,
            home
        );
        s.hud_reset("R");
        s.lay_out_hud(test_classic());
        assert_eq!(
            s.hud_layout.resolved.as_ref().unwrap().panels[0].1.rect,
            pinned
        );
        // "Let packs change my HUD" off: the energy bar is the game's again.
        // A panel is its pack's whatever that says.
        assert!(s.client_command("?hud packs off"));
        s.lay_out_hud(test_classic());
        assert!(s.hud_layout.drawn(Slot::EnergyBar));
        assert!(rows(&s).contains(&format!("{:<16}the game", "Energy bar")));
        assert_eq!(s.hud_layout.resolved.as_ref().unwrap().panels.len(), 1);
        // It stops: the energy bar is the client's again and the panel goes.
        s.pack_host.stop("test.ctf");
        s.lay_out_hud(test_classic());
        assert!(s.hud_layout.drawn(Slot::EnergyBar));
        assert!(s.hud_layout.resolved.as_ref().unwrap().panels.is_empty());
    }

    /// The reset clears every pin, and the same key within ten seconds puts
    /// them back; after that it is too late, and the next reset is a new one.
    #[test]
    fn reset_then_undo_and_undo_expiring() {
        let mut s = Sandbox::for_test();
        let k = "Ctrl+Home";
        assert_eq!(s.hud_reset(k), "The HUD is already classic.");
        assert!(s.client_command("?hud pin radar side=96"));
        s.hud_changed = false;
        assert_eq!(
            s.hud_reset(k),
            "HUD reset to classic. Ctrl+Home again to undo."
        );
        assert!(s.hud.pins.is_empty() && std::mem::take(&mut s.hud_changed));
        s.clock += 9.0;
        assert_eq!(s.hud_reset(k), "HUD changes put back.");
        assert_eq!(s.hud.pins["radar"].size.side, Some(96));
        assert!(s.hud_changed);
        // Reset again, and wait out the undo.
        s.hud_reset(k);
        s.clock += super::UNDO_SECS + 0.1;
        assert_eq!(s.hud_reset(k), "The HUD is already classic.");
        assert!(s.hud.pins.is_empty(), "the undo has gone");
    }

    /// A pin made after a reset ends its undo: the next press resets the
    /// new pin, and never brings the old ones back over it.
    #[test]
    fn a_change_after_a_reset_drops_the_undo() {
        let mut s = Sandbox::for_test();
        assert!(s.client_command("?hud pin radar side=96"));
        s.hud_reset("R");
        assert!(s.client_command("?hud pin chat lines=4"));
        assert_eq!(s.hud_reset("R"), "HUD reset to classic. R again to undo.");
        assert_eq!(s.hud_reset("R"), "HUD changes put back.");
        assert!(
            s.hud.pins.contains_key("chat") && !s.hud.pins.contains_key("radar"),
            "{:?}",
            s.hud.pins
        );
    }

    /// The reset has no key by default: Ctrl+Home, with Ctrl the gun, is
    /// still stealth. Once the player binds one it resets in the game, and
    /// the message names it, read from the live key table.
    #[test]
    fn a_bound_reset_key_resets_in_the_game() {
        let mut s = Sandbox::for_test();
        let mut input = InputState::default();
        assert!(s.client_command("?hud pin radar side=96"));
        input.key(KeyCode::ControlLeft, true);
        input.press(Stroke::press(KeyCode::Home));
        s.update(&mut input);
        assert!(s.hud.pins.contains_key("radar"), "no reset key by default");
        input.release(KeyCode::Home);
        input.key(KeyCode::ControlLeft, false);
        input.bindings.set(
            Action::HudReset,
            vec![Binding {
                key: KeyCode::Home,
                mods: Mods::Shift,
            }],
        );
        input.key(KeyCode::ShiftLeft, true);
        input.press(Stroke::press(KeyCode::Home));
        s.update(&mut input);
        assert!(s.hud.pins.is_empty(), "reset");
        assert_eq!(s.hud_edit.reset_key, "Shift+Home");
        input.release(KeyCode::Home);
        input.press(Stroke::press(KeyCode::Home));
        s.update(&mut input);
        assert_eq!(s.hud.pins["radar"].size.side, Some(96), "again: undone");
    }

    /// The reset key is one packs can't bind, wherever the player puts it.
    #[test]
    fn packs_cant_take_the_reset_key() {
        let mut s = Sandbox::for_test();
        let mut input = InputState::default();
        input.bindings.set(
            Action::HudReset,
            vec![Binding {
                key: KeyCode::F9,
                mods: Mods::Ctrl,
            }],
        );
        s.update_pack_reserved(&input);
        assert!(s.pack_reserved.contains("F9"));
        assert_eq!(s.hud_edit.reset_key, "Ctrl+F9");
    }

    /// A drag with the pointer, as the window sends it: a press on the
    /// radar, the pointer moving with the button down, and the button up;
    /// Enter keeps where it was put.
    #[test]
    fn a_part_is_dragged_with_the_pointer() {
        let mut s = Sandbox::for_test();
        s.open_hud_menu();
        keys(&mut s, &[KeyCode::KeyE]);
        assert_eq!(s.click(560.0, 400.0), None, "the editor has the click");
        for at in [(540.0, 390.0), (500.0, 380.0)] {
            s.hud_layout = hud::Layout::new(test_classic(), &s.hud_state());
            s.pointer(Some(at), false);
        }
        s.pointer(Some((500.0, 380.0)), true);
        keys(&mut s, &[KeyCode::Enter]);
        let place = s.hud.pins["radar"].place.expect("placed");
        let moved = oss_sandbox::hud_slots::place(place, 114, 114, 640, 480);
        assert_eq!((moved.x, moved.y), (460, 340));
    }

    /// The menu: P flips "Let packs change my HUD", B Boxed HUD, E opens the editor, and
    /// Esc in the editor goes back to the HUD as it was, Enter keeps.
    #[test]
    fn the_menu_and_the_editor_from_the_keys() {
        let mut s = Sandbox::for_test();
        s.open_hud_menu();
        assert!(s.hud_edit.open() && s.client_menu_open());
        keys(&mut s, &[KeyCode::KeyP]);
        assert!(!s.hud.packs_on && std::mem::take(&mut s.hud_changed));
        keys(&mut s, &[KeyCode::KeyB]);
        assert!(s.hud.boxed && std::mem::take(&mut s.hud_changed));
        keys(&mut s, &[KeyCode::KeyB]);
        assert!(!s.hud.boxed && std::mem::take(&mut s.hud_changed));
        keys(&mut s, &[KeyCode::KeyE]);
        assert!(s.hud_edit.editor.is_some(), "E opens the editor");
        // The editor lays the HUD out from its copy as it changes.
        s.hud_edit.editor.as_mut().expect("editor").pick("radar");
        keys(&mut s, &[KeyCode::KeyH]);
        assert!(s.hud_edit.pins(&s.hud.pins)["radar"].hidden);
        assert!(s.hud.pins.is_empty(), "nothing kept yet");
        keys(&mut s, &[KeyCode::Escape]);
        assert!(!s.hud_edit.open() && s.hud.pins.is_empty() && !s.hud_changed);
        // Again, and keep it.
        s.open_hud_menu();
        keys(&mut s, &[KeyCode::KeyE]);
        s.hud_edit.editor.as_mut().expect("editor").pick("radar");
        keys(&mut s, &[KeyCode::KeyH, KeyCode::Enter]);
        assert!(!s.hud_edit.open());
        assert!(s.hud.pins["radar"].hidden && s.hud_changed);
    }

    /// Clear my changes puts the whole `[hud]` back to its defaults, pins,
    /// "Let packs change my HUD" and Boxed HUD, where the reset clears the
    /// pins only; the same within ten seconds puts back every setting as it
    /// was, pins included, and after that the undo is gone.
    #[test]
    fn clear_then_undo_puts_back_the_whole_hud() {
        let mut s = Sandbox::for_test();
        let c = "?hud clear";
        assert_eq!(s.hud_clear(c), "The HUD settings are already the defaults.");
        assert!(s.client_command("?hud pin radar side=96"));
        assert!(s.client_command("?hud packs off"));
        s.hud.boxed = true;
        let before = s.hud.clone();
        s.hud_changed = false;
        assert_eq!(
            s.hud_clear(c),
            "HUD settings back to the defaults. ?hud clear again to undo."
        );
        assert_eq!(s.hud, crate::config::Hud::default());
        assert!(std::mem::take(&mut s.hud_changed));
        s.clock += 9.0;
        assert_eq!(s.hud_clear(c), "HUD settings put back.");
        assert_eq!(s.hud, before, "every setting, the pins included");
        assert_eq!(s.hud.pins["radar"].size.side, Some(96));
        assert!(s.hud_changed);
        // Clear again, and wait out the undo.
        s.hud_clear(c);
        s.clock += super::UNDO_SECS + 0.1;
        assert_eq!(s.hud_clear(c), "The HUD settings are already the defaults.");
        assert_eq!(s.hud, crate::config::Hud::default(), "the undo has gone");
    }

    /// Only what was cleared comes back: a setting changed after a clear
    /// ends its undo, and the reset never undoes a clear (nor the clear a
    /// reset).
    #[test]
    fn a_clear_and_a_reset_undo_only_themselves() {
        let mut s = Sandbox::for_test();
        assert!(s.client_command("?hud pin radar side=96"));
        s.hud.boxed = true;
        s.hud_clear("C");
        s.hud.boxed = true;
        assert_eq!(
            s.hud_clear("C"),
            "HUD settings back to the defaults. C again to undo."
        );
        assert_eq!(s.hud_clear("C"), "HUD settings put back.");
        assert!(
            s.hud.boxed && s.hud.pins.is_empty(),
            "the later change only"
        );
        // A clear, then the reset: no pins to reset, and the clear's undo
        // is not the reset's to use, so the clear can still undo.
        assert!(s.client_command("?hud pin chat lines=4"));
        s.hud_clear("C");
        assert_eq!(s.hud_reset("R"), "The HUD is already classic.");
        assert_eq!(s.hud_clear("C"), "HUD settings put back.");
        assert!(s.hud.boxed && s.hud.pins.contains_key("chat"));
        s.hud = crate::config::Hud::default();
        // A reset, then the clear: it clears what is left, and its own undo
        // brings back only that.
        assert!(s.client_command("?hud pin chat lines=4"));
        assert!(s.client_command("?hud packs off"));
        s.hud_reset("R");
        assert_eq!(
            s.hud_clear("C"),
            "HUD settings back to the defaults. C again to undo."
        );
        assert_eq!(s.hud_clear("C"), "HUD settings put back.");
        assert!(!s.hud.packs_on && s.hud.pins.is_empty());
        // A reset, then a clear with nothing to clear: the reset's undo is
        // not the clear's to use, so the reset can still undo.
        s.hud = crate::config::Hud::default();
        assert!(s.client_command("?hud pin radar side=96"));
        s.hud_reset("R");
        assert_eq!(
            s.hud_clear("C"),
            "The HUD settings are already the defaults."
        );
        assert_eq!(s.hud_reset("R"), "HUD changes put back.");
        assert_eq!(s.hud.pins["radar"].size.side, Some(96));
    }

    /// `?hud clear` is Clear my changes, and `?hud clear` again undoes it.
    #[test]
    fn hud_clear_command() {
        let mut s = Sandbox::for_test();
        assert!(s.client_command("?hud pin radar side=96"));
        assert!(s.client_command("?hud packs off"));
        let before = s.hud.clone();
        s.hud_changed = false;
        assert!(s.client_command("?hud clear"));
        assert_eq!(s.hud, crate::config::Hud::default());
        assert!(std::mem::take(&mut s.hud_changed));
        assert!(s.client_command("?hud clear"));
        assert_eq!(s.hud, before, "again: undone");
    }

    /// C in the menu is Clear my changes, with its undo.
    #[test]
    fn c_in_the_menu_clears_my_changes() {
        let mut s = Sandbox::for_test();
        assert!(s.client_command("?hud pin radar side=96"));
        s.hud.boxed = true;
        s.hud_changed = false;
        s.open_hud_menu();
        keys(&mut s, &[KeyCode::KeyC]);
        assert_eq!(s.hud, crate::config::Hud::default());
        assert!(std::mem::take(&mut s.hud_changed));
        keys(&mut s, &[KeyCode::KeyC]);
        assert!(s.hud.boxed, "C again undoes");
        assert_eq!(s.hud.pins["radar"].size.side, Some(96));
    }

    /// R in the menu is the reset, with its undo.
    #[test]
    fn r_in_the_menu_resets() {
        let mut s = Sandbox::for_test();
        assert!(s.client_command("?hud pin radar side=96"));
        s.open_hud_menu();
        keys(&mut s, &[KeyCode::KeyR]);
        assert!(s.hud.pins.is_empty());
        keys(&mut s, &[KeyCode::KeyR]);
        assert_eq!(s.hud.pins["radar"].size.side, Some(96), "R again undoes");
    }

    /// #672 review: a long name of the player's own style is shortened, and
    /// the mark kept; a zone style's name is cut as before.
    #[test]
    fn a_long_personal_style_name_keeps_its_mark() {
        use super::{STYLE_WIDTH, style_label};
        assert_eq!(style_label("Compact HUD", true), "Compact HUD (yours)");
        let long = style_label("A Very Long Style Name", true);
        assert_eq!(long, "A Very Long (yours)");
        assert!(long.chars().count() <= STYLE_WIDTH);
        assert_eq!(
            style_label("A Very Long Style Name", false),
            "A Very Long Style Na"
        );
    }
}
