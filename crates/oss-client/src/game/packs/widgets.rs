//! The player's mouse and keys on packs' API 2 widgets
//! (`lua-client-api` "Widgets (API 2)"), and where window places are kept.

use std::path::{Path, PathBuf};

use oss_sandbox::widgets::{Action, Kind, Places, Widget};

use winit::keyboard::KeyCode;

use super::{Packs, Request};
use crate::game::input::Stroke;
use crate::game::pack_ui::{self, Part};

/// A press on a widget the player is still holding.
pub(super) enum Held {
    /// A window's title bar: a drag moves a draggable window, a click
    /// folds a collapsible one.
    Window {
        pack: String,
        id: String,
        /// The pointer from the window's corner.
        grab: (f32, f32),
        /// Where the press was.
        from: (f32, f32),
        /// Where the window is drawn while it is dragged.
        at: (f32, f32),
        moved: bool,
        draggable: bool,
        collapsible: bool,
    },
    /// A slider's handle.
    Slider { pack: String, id: String },
}

/// How far the pointer moves before a press on a title bar is a drag.
const DRAG_START: f32 = 3.0;
/// List rows a wheel notch scrolls.
const WHEEL_ROWS: f32 = 3.0;

impl Packs {
    /// The widgets the player can use: none while they are hidden.
    fn usable(&self) -> impl Iterator<Item = (usize, Widget)> + '_ {
        let hidden = self.widgets_hidden;
        self.list
            .iter()
            .enumerate()
            .filter(move |(_, p)| !hidden && p.api2 && p.script.is_running())
            .flat_map(|(i, p)| {
                p.api
                    .widgets()
                    .into_iter()
                    .filter(|w| w.clickable)
                    .map(move |w| (i, w))
            })
    }

    /// The topmost usable widget under `(x, y)`, and where on it: the last
    /// pack's last widget first.
    fn widget_at(&self, x: f32, y: f32) -> Option<(usize, Widget, Part)> {
        let all: Vec<(usize, Widget)> = self.usable().collect();
        all.into_iter().rev().find_map(|(i, w)| {
            let scroll = self.scroll(&self.list[i].pack_id, &w.id);
            pack_ui::hit(&w, x, y, scroll).map(|part| (i, w, part))
        })
    }

    pub(super) fn scroll(&self, pack: &str, id: &str) -> f32 {
        self.scrolls
            .get(&(pack.to_string(), id.to_string()))
            .copied()
            .unwrap_or(0.0)
    }

    /// The player did `action` to pack `i`'s widget `id`.
    fn act(&mut self, i: usize, id: &str, action: &Action, out: &mut Vec<Request>) {
        let now = self.now();
        let p = &mut self.list[i];
        let o = p.script.widget(id, action, now);
        p.take(&o, now, out, &mut self.console);
        self.keep_places(i);
    }

    /// Takes focus from every pack's field but `keep`'s: a click elsewhere,
    /// which the pack is told of.
    fn unfocus_others(&mut self, keep: Option<(usize, &str)>, out: &mut Vec<Request>) {
        let now = self.now();
        for (i, p) in self.list.iter_mut().enumerate() {
            let Some(f) = p.api.focused() else {
                continue;
            };
            if keep.is_some_and(|(k, id)| k == i && id == f) {
                continue;
            }
            let o = p.script.focus(None, now);
            p.take(&o, now, out, &mut self.console);
        }
    }

    /// A press at UI `(x, y)`. A widget there takes it, before the packs'
    /// buttons and the game; returns whether one did. A press anywhere but
    /// a focused field takes focus from it.
    pub fn widget_press(&mut self, x: f32, y: f32) -> (bool, Vec<Request>) {
        let mut out = Vec::new();
        let hit = self.widget_at(x, y);
        let field = hit
            .as_ref()
            .and_then(|(i, w, part)| (*part == Part::Field).then_some((*i, w.id.clone())));
        self.unfocus_others(field.as_ref().map(|(i, id)| (*i, id.as_str())), &mut out);
        let Some((i, w, part)) = hit else {
            return (false, out);
        };
        let pack = self.list[i].pack_id.clone();
        match part {
            Part::Close => self.act(i, &w.id, &Action::Close, &mut out),
            Part::Title => {
                if let Kind::Window {
                    x: wx,
                    y: wy,
                    draggable,
                    collapsible,
                    ..
                } = w.kind
                {
                    let (wx, wy) = (wx as f32, wy as f32);
                    self.held = Some(Held::Window {
                        pack,
                        id: w.id.clone(),
                        grab: (x - wx, y - wy),
                        from: (x, y),
                        at: (wx, wy),
                        moved: false,
                        draggable,
                        collapsible,
                    });
                }
            }
            Part::Body => {}
            Part::Switch => self.act(i, &w.id, &Action::Switch, &mut out),
            Part::Slide(v) => {
                self.act(i, &w.id, &Action::Slide(v), &mut out);
                self.held = Some(Held::Slider {
                    pack,
                    id: w.id.clone(),
                });
            }
            Part::Field => {
                // One focus among all packs, and no key capture beside it.
                for p in &self.list {
                    p.api.drop_capture();
                }
                let now = self.now();
                let p = &mut self.list[i];
                let o = p.script.focus(Some(&w.id), now);
                p.take(&o, now, &mut out, &mut self.console);
            }
            Part::Row(k) => self.act(i, &w.id, &Action::Pick(k), &mut out),
        }
        (true, out)
    }

    /// The pointer is at UI `(x, y)`: a held window moves with it, a held
    /// slider slides.
    pub fn widget_motion(&mut self, x: f32, y: f32) -> Vec<Request> {
        let mut out = Vec::new();
        match &mut self.held {
            Some(Held::Window {
                grab,
                from,
                at,
                moved,
                draggable,
                ..
            }) => {
                if !*moved && ((x - from.0).abs() + (y - from.1).abs()) >= DRAG_START {
                    *moved = true;
                }
                if *moved && *draggable {
                    *at = (x - grab.0, y - grab.1);
                }
            }
            Some(Held::Slider { pack, id }) => {
                let (pack, id) = (pack.clone(), id.clone());
                let Some(i) = self.list.iter().position(|p| p.pack_id == pack) else {
                    return out;
                };
                let w = self.list[i]
                    .api
                    .widgets()
                    .into_iter()
                    .find(|w| w.id == id && w.clickable);
                if let Some(v) = w.and_then(|w| pack_ui::slider_value(&w, x)) {
                    self.act(i, &id, &Action::Slide(v), &mut out);
                }
            }
            None => {}
        }
        out
    }

    /// The press ended at UI `(x, y)`: a dragged window is dropped there, a
    /// title bar clicked without a drag folds its window.
    pub fn widget_release(&mut self, x: f32, y: f32) -> Vec<Request> {
        let mut out = self.widget_motion(x, y);
        let Some(Held::Window {
            pack,
            id,
            at,
            moved,
            draggable,
            collapsible,
            ..
        }) = self.held.take()
        else {
            return out;
        };
        let Some(i) = self.list.iter().position(|p| p.pack_id == pack) else {
            return out;
        };
        if moved && draggable {
            self.act(i, &id, &Action::Drop(at.0 as f64, at.1 as f64), &mut out);
        } else if !moved && collapsible {
            self.act(i, &id, &Action::Collapse, &mut out);
        }
        out
    }
}

/// Where a held window is drawn while it is dragged.
pub(super) fn dragged(held: &Option<Held>, pack: &str, id: &str) -> Option<(f32, f32)> {
    {
        match held {
            Some(Held::Window {
                pack: p,
                id: w,
                at,
                moved: true,
                draggable: true,
                ..
            }) if p == pack && w == id => Some(*at),
            _ => None,
        }
    }
}

impl Packs {
    /// The wheel turned `lines` (up positive) with the pointer at UI
    /// `(x, y)`: a list under it scrolls. Returns whether one took it; the
    /// wheel over any other widget, a window among them, is not a pack's.
    pub fn widget_wheel(&mut self, x: f32, y: f32, lines: f32) -> bool {
        let Some((i, w, _)) = self
            .widget_at(x, y)
            .filter(|(_, w, _)| matches!(w.kind, Kind::List { .. }))
        else {
            return false;
        };
        let key = (self.list[i].pack_id.clone(), w.id.clone());
        let max = pack_ui::max_scroll(&w);
        let s = self.scrolls.entry(key).or_insert(0.0);
        *s = (*s - lines * WHEEL_ROWS * pack_ui::ROW_H).clamp(0.0, max);
        true
    }

    /// Whether a pack's text field has focus: it takes the keys that type.
    pub fn field_focused(&self) -> bool {
        self.list.iter().any(|p| p.api.focused().is_some())
    }

    /// The focused field: its pack's index and the widget as drawn.
    fn focused(&self) -> Option<(usize, Widget)> {
        self.list.iter().enumerate().find_map(|(i, p)| {
            let id = p.api.focused()?;
            let w = p.api.widgets().into_iter().find(|w| w.id == id)?;
            Some((i, w))
        })
    }

    /// The focused field's text as the pack drew it.
    pub fn field_text(&self) -> Option<String> {
        match self.focused()?.1.kind {
            Kind::Input { text, .. } => Some(text),
            _ => None,
        }
    }

    /// A frame's keys, while a pack's text field has focus: it takes the
    /// keys the chat line takes, what types, Backspace, Enter (submit) and
    /// Esc (focus back). The rest, flying and firing among them, are
    /// returned. What is typed in one frame reaches the pack as one change.
    /// With no field focused every key is returned, and the pack hears
    /// nothing of them.
    pub fn field_keys(&mut self, strokes: Vec<Stroke>) -> (Vec<Stroke>, Vec<Request>) {
        let mut out = Vec::new();
        let Some(drawn) = self.field_text() else {
            return (strokes, out);
        };
        let mut text = drawn.clone();
        let mut kept = Vec::new();
        let mut iter = strokes.into_iter();
        for stroke in iter.by_ref() {
            match stroke.key {
                Some(KeyCode::Escape | KeyCode::Enter | KeyCode::NumpadEnter) => {
                    if stroke.repeat {
                        continue;
                    }
                    if text != drawn {
                        out.extend(self.field_type(&text));
                    }
                    let enter = stroke.key != Some(KeyCode::Escape);
                    out.extend(if enter {
                        self.field_enter()
                    } else {
                        self.field_escape()
                    });
                    // Focus went back: the rest of the frame's keys are the
                    // game's.
                    kept.extend(iter);
                    return (kept, out);
                }
                Some(KeyCode::Backspace) => {
                    text.pop();
                }
                _ => match stroke.text {
                    Some(c) if !c.is_control() => text.push(c),
                    _ => kept.push(stroke),
                },
            }
        }
        if text != drawn {
            out.extend(self.field_type(&text));
        }
        (kept, out)
    }

    /// The player typed in the focused field: its text is now `text`.
    pub fn field_type(&mut self, text: &str) -> Vec<Request> {
        let mut out = Vec::new();
        if let Some((i, w)) = self.focused() {
            self.act(i, &w.id, &Action::Type(text.to_string()), &mut out);
        }
        out
    }

    /// Enter in the focused field: it submits, and gives focus back.
    pub fn field_enter(&mut self) -> Vec<Request> {
        let mut out = Vec::new();
        if let Some((i, w)) = self.focused() {
            self.act(i, &w.id, &Action::Enter, &mut out);
        }
        out
    }

    /// Esc in the focused field: focus goes back, and the pack is told.
    pub fn field_escape(&mut self) -> Vec<Request> {
        let mut out = Vec::new();
        self.unfocus_others(None, &mut out);
        out
    }

    /// Takes focus from every pack's field without telling them: a client
    /// menu opened, the player left the arena.
    pub fn drop_focus(&mut self) {
        for p in &self.list {
            p.api.drop_focus();
        }
    }

    /// Hides (or shows again) every pack's widgets: hidden, they are not
    /// drawn and take no clicks or keys, and a focused field loses focus.
    pub fn set_widgets_hidden(&mut self, hidden: bool) {
        self.widgets_hidden = hidden;
        if hidden {
            self.held = None;
            self.drop_focus();
        }
    }

    pub fn widgets_hidden(&self) -> bool {
        self.widgets_hidden
    }

    /// The chat line is open (has text): `focus = true` gives no field
    /// focus while it is.
    pub fn set_chat_open(&mut self, open: bool) {
        self.chat_open = open;
    }

    /// Before the HUD hooks run: what each pack's focus rule needs.
    pub(super) fn before_hud(&mut self) {
        if self.widgets_hidden {
            self.drop_focus();
        }
        let focused: Vec<bool> = self
            .list
            .iter()
            .map(|p| p.api.focused().is_some())
            .collect();
        let chat_open = self.chat_open;
        for (i, p) in self.list.iter().enumerate() {
            let elsewhere = focused.iter().enumerate().any(|(k, f)| *f && k != i);
            p.api.update(|s| {
                s.chat_open = chat_open;
                s.focus_elsewhere = elsewhere;
            });
        }
        self.focus_before = focused;
    }

    /// After the HUD hooks ran: a field that took focus with `focus = true`
    /// takes it from every other field, and ends every capture.
    pub(super) fn after_hud(&mut self) {
        let before = std::mem::take(&mut self.focus_before);
        let taker = self
            .list
            .iter()
            .enumerate()
            .find(|(i, p)| p.api.focused().is_some() && !before.get(*i).copied().unwrap_or(false))
            .map(|(i, _)| i);
        if let Some(t) = taker {
            for (i, p) in self.list.iter().enumerate() {
                p.api.drop_capture();
                if i != t {
                    p.api.drop_focus();
                }
            }
        }
        if self.widgets_hidden {
            self.drop_focus();
        }
        // A window drawn away from the place the client kept for it forgets
        // that place, and the stored places must forget it too.
        for i in 0..self.list.len() {
            self.keep_places(i);
        }
    }

    /// Stores pack `i`'s window places if a drop or a forget changed them.
    fn keep_places(&mut self, i: usize) {
        let p = &self.list[i];
        let Some(places) = p.api.take_window_places() else {
            return;
        };
        let pack = p.pack_id.clone();
        match self.places_path(&pack) {
            Some(path) => {
                if let Err(e) = write_places(&path, &places) {
                    log::warn!(
                        "pack {pack}: saving its window places to {}: {e}",
                        path.display()
                    );
                }
            }
            None => {
                self.places_memory.insert(pack, places);
            }
        }
    }

    /// A pack's window places, kept beside its saved data in one file of
    /// its own: the window ids are only ever data in it.
    fn places_path(&self, pack_id: &str) -> Option<PathBuf> {
        Some(self.data_path(pack_id)?.with_extension("windows"))
    }

    /// The window places the client remembers for a pack.
    pub(super) fn read_places(&self, pack_id: &str) -> Places {
        match self.places_path(pack_id) {
            Some(path) => std::fs::read_to_string(&path)
                .map(|t| parse_places(&t))
                .unwrap_or_default(),
            None => self.places_memory.get(pack_id).cloned().unwrap_or_default(),
        }
    }
}

/// A widget as it is drawn now: a window being dragged where the pointer
/// has it.
pub(super) fn drawn(w: &Widget, dragged: Option<(f32, f32)>) -> Widget {
    let mut w = w.clone();
    if let (Some((dx, dy)), Kind::Window { x, y, .. }) = (dragged, &mut w.kind) {
        (*x, *y) = (dx as f64, dy as f64);
    }
    w
}

/// Window places as stored: a line per place, oldest first, `x y id` with
/// the id in hex, so any id is one word and never a path.
fn places_text(places: &Places) -> String {
    let mut s = String::new();
    for (id, (x, y)) in places.list() {
        let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
        s.push_str(&format!("{x} {y} {hex}\n"));
    }
    s
}

fn parse_places(text: &str) -> Places {
    let list = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split(' ');
            let x: f64 = parts.next()?.parse().ok()?;
            let y: f64 = parts.next()?.parse().ok()?;
            let hex = parts.next()?;
            if !x.is_finite() || !y.is_finite() || hex.len() % 2 != 0 {
                return None;
            }
            let bytes: Option<Vec<u8>> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
                .collect();
            let id = String::from_utf8(bytes?).ok()?;
            (!id.is_empty() && id.len() <= oss_sandbox::widgets::MAX_ID).then_some((id, (x, y)))
        })
        .collect();
    Places::new(list)
}

fn write_places(path: &Path, places: &Places) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("windows.tmp");
    std::fs::write(&tmp, places_text(places))?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_stored_with_any_id_as_data() {
        let mut p = Places::default();
        p.remember("../../etc/passwd", (10.0, -4.5));
        p.remember("a b\nc", (300.0, 40.0));
        let text = places_text(&p);
        assert!(!text.contains("passwd") && text.lines().count() == 2);
        assert_eq!(parse_places(&text), p);
        assert_eq!(parse_places("1 2 zz\nnot a line\n3 4 61\n").list().len(), 1);
    }
}
