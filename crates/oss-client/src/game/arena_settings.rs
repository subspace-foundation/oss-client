//! The arena settings window: what `?quickfix` (or `?getsettings`) opens when
//! the zone sends `server.set`, so staff can change the arena's settings in
//! game, as Continuum lets them. The file, the change packets and the zone's
//! refusal are [`oss_session::quickfix`]; this is the window and its keys.
//!
//! Drawn like the settings window ([`crate::game::settings_ui`]): the game's
//! box and font, the sections down the left, the picked section's settings on
//! the right with their values and ranges, the picked setting's help at the
//! foot, and a yellow line of keys that are buttons as well. Every part works
//! from the keyboard and the pointer.
//!
//! - `/` finds: the list narrows as you type, over section, key and help,
//!   without asking the zone again.
//! - Enter edits the picked value in place; Del undoes a change.
//! - Ctrl+S lists the changes, old and new, and sends them on Enter.
//! - The zone answers a change only by refusing it. A refusal soon after a
//!   send marks the changes "not applied" and keeps them, to send again;
//!   otherwise R asks the zone for the same settings again, to check.
//!
//! Three choices are the maintainer's (oss-client#373 D1-D3); each is one
//! constant here.

use oss_session::quickfix::{Change, SettingLine};
use winit::keyboard::KeyCode;

use crate::game::chat::wrap;
use crate::game::input::Stroke;
use crate::game::start_spots::Rect;
use crate::game::view::{Canvas, color, ui_color};
use crate::gfx::Renderer;

/// D1: a value outside the setting's range is refused here (`true`), or
/// warned about and kept on a second Enter (`false`). ASSS takes any value.
pub const BLOCK_OUT_OF_RANGE: bool = false;

/// D2: the send list offers "Keep after the zone restarts" (`true`), or
/// every change is sent to be kept, as ASSS does when not told otherwise.
pub const OFFER_TEMPORARY: bool = true;

/// D3: a `server.set` that arrives without the player asking for it opens
/// the window (`true`), or only a chat line says it came (`false`).
pub const OPEN_UNASKED: bool = false;

/// The longest value that can be typed.
const MAX_VALUE: usize = 200;

/// What the window asks the game to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    /// Send these changes (C2S `0x1D`); `permanent` false keeps them only
    /// until the zone restarts. Answer with [`ArenaSettingsUi::sent`].
    Send {
        changes: Vec<Change>,
        permanent: bool,
    },
    /// Send this chat line, the `?quickfix` that opened the window, so the
    /// zone sends the settings again.
    Reload(String),
    Close,
}

/// One setting, with the change typed for it if any.
#[derive(Debug, Clone)]
struct Entry {
    line: SettingLine,
    /// The new value, when it has been changed here and not yet sent.
    edit: Option<String>,
    /// Sent, and the zone refused it.
    refused: bool,
}

impl Entry {
    fn shown(&self) -> Option<&str> {
        self.edit.as_deref().or(self.line.value.as_deref())
    }

    fn matches(&self, find: &str) -> bool {
        let find = find.to_ascii_lowercase();
        [&self.line.section, &self.line.key, &self.line.help]
            .iter()
            .any(|s| s.to_ascii_lowercase().contains(&find))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    List,
    /// Typing into the find line.
    Find,
    /// Typing a new value. `warned` once an out-of-range value was shown
    /// its warning, so a second Enter keeps it.
    Edit {
        text: String,
        warned: bool,
    },
    /// The list of changes, before they go.
    Confirm,
}

/// The keys on the foot line, each a button too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Foot {
    Find,
    Edit,
    Undo,
    Send,
    Reload,
    Close,
    /// Enter in the edit or the send list.
    Accept,
    /// Esc in the edit or the send list.
    Back,
    /// "Keep after the zone restarts".
    Keep,
}

/// Something the pointer can be over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    Section(usize),
    Row(usize),
    Find,
    Foot(Foot),
}

/// The changes last sent: each setting and the value it had before, so a
/// refusal can put them back as changes.
#[derive(Debug, Clone)]
struct Sent {
    entries: Vec<(usize, Option<String>)>,
}

pub struct ArenaSettingsUi {
    arena: String,
    /// The chat line that asked for these settings, for [`Action::Reload`].
    query: String,
    entries: Vec<Entry>,
    find: String,
    mode: Mode,
    /// The picked section, by its index among those shown.
    section: usize,
    /// The picked line, by its index in the section as shown.
    row: usize,
    scroll: usize,
    /// How many lines the list had room for, as last drawn.
    visible: usize,
    /// Keep after the zone restarts, for the next send.
    keep: bool,
    /// Esc was pressed with unsent changes, and the window said so.
    warned_close: bool,
    status: Option<(String, u32)>,
    last_sent: Option<Sent>,
    spots: Vec<(Rect, Spot)>,
}

impl ArenaSettingsUi {
    /// A window on `lines`, the settings of `arena`, asked for by `query`.
    pub fn new(arena: &str, query: &str, lines: Vec<SettingLine>) -> Self {
        Self {
            arena: arena.to_string(),
            query: query.to_string(),
            entries: lines
                .into_iter()
                .map(|line| Entry {
                    line,
                    edit: None,
                    refused: false,
                })
                .collect(),
            find: String::new(),
            mode: Mode::List,
            section: 0,
            row: 0,
            scroll: 0,
            visible: 10,
            keep: true,
            warned_close: false,
            status: None,
            last_sent: None,
            spots: Vec::new(),
        }
    }

    /// The zone sent the settings again (after [`Action::Reload`]): its values
    /// replace the old ones, and changes not yet sent are kept where the
    /// setting is still listed.
    pub fn reload(&mut self, query: &str, lines: Vec<SettingLine>) {
        let kept: Vec<Entry> = std::mem::take(&mut self.entries);
        let find = |l: &SettingLine| {
            kept.iter()
                .find(|e| e.line.section == l.section && e.line.key == l.key)
        };
        self.entries = lines
            .into_iter()
            .map(|line| {
                let old = find(&line);
                let edit = old
                    .and_then(|e| e.edit.clone())
                    .filter(|v| line.value.as_deref() != Some(v.as_str()));
                let refused = old.is_some_and(|e| e.refused) && edit.is_some();
                Entry {
                    line,
                    edit,
                    refused,
                }
            })
            .collect();
        self.query = query.to_string();
        self.last_sent = None;
        self.status = Some(("The zone sent the settings again.".into(), color::WHITE));
        self.fix_picks();
    }

    /// The sections shown, in the file's order: those with a setting that
    /// matches the find line.
    fn sections(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for e in &self.entries {
            if e.matches(&self.find) && !out.contains(&e.line.section.as_str()) {
                out.push(&e.line.section);
            }
        }
        out
    }

    /// The picked section's settings shown, by index into `entries`.
    fn rows(&self) -> Vec<usize> {
        let sections = self.sections();
        let Some(section) = sections.get(self.section) else {
            return Vec::new();
        };
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.line.section == *section && e.matches(&self.find))
            .map(|(i, _)| i)
            .collect()
    }

    fn current(&self) -> Option<usize> {
        self.rows().get(self.row).copied()
    }

    fn changes(&self) -> Vec<Change> {
        self.entries
            .iter()
            .filter_map(|e| {
                e.edit
                    .as_ref()
                    .map(|v| Change::new(&e.line.section, &e.line.key, v))
            })
            .collect()
    }

    /// How many settings are changed and not yet sent.
    pub fn changed(&self) -> usize {
        self.entries.iter().filter(|e| e.edit.is_some()).count()
    }

    fn fix_picks(&mut self) {
        let sections = self.sections().len();
        self.section = self.section.min(sections.saturating_sub(1));
        let rows = self.rows().len();
        self.row = self.row.min(rows.saturating_sub(1));
        self.keep_in_view(rows);
    }

    fn keep_in_view(&mut self, len: usize) {
        if self.row < self.scroll {
            self.scroll = self.row;
        }
        if self.row >= self.scroll + self.visible {
            self.scroll = self.row + 1 - self.visible;
        }
        self.scroll = self.scroll.min(len.saturating_sub(self.visible));
    }

    fn move_to(&mut self, row: usize) {
        self.row = row;
        let len = self.rows().len();
        self.keep_in_view(len);
    }

    fn open_section(&mut self, section: usize) {
        self.section = section;
        self.row = 0;
        self.scroll = 0;
    }

    pub fn input(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool) -> Action {
        for &s in strokes {
            let action = self.stroke(s, shift, ctrl);
            if action != Action::None {
                return action;
            }
        }
        Action::None
    }

    fn stroke(&mut self, s: Stroke, shift: bool, ctrl: bool) -> Action {
        if s.first_press() != Some(KeyCode::Escape) {
            self.warned_close = false;
        }
        let typed = s.text.filter(|c| !c.is_control() && !ctrl);
        match self.mode.clone() {
            Mode::Edit { mut text, .. } => {
                if let Some(c) = typed {
                    if text.chars().count() < MAX_VALUE {
                        text.push(c);
                    }
                    self.mode = Mode::Edit {
                        text,
                        warned: false,
                    };
                    return Action::None;
                }
                if s.key == Some(KeyCode::Backspace) {
                    text.pop();
                    self.mode = Mode::Edit {
                        text,
                        warned: false,
                    };
                }
                match s.first_press() {
                    Some(KeyCode::Enter | KeyCode::NumpadEnter) => self.finish_edit(),
                    Some(KeyCode::Escape) => self.back(),
                    _ => {}
                }
                return Action::None;
            }
            Mode::Find => {
                if let Some(c) = typed {
                    self.find.push(c);
                    self.open_section(0);
                    return Action::None;
                }
                match s.key {
                    Some(KeyCode::Backspace) => {
                        self.find.pop();
                        self.open_section(0);
                    }
                    Some(KeyCode::ArrowUp | KeyCode::ArrowDown | KeyCode::Tab) => {
                        self.mode = Mode::List;
                        return self.stroke(s, shift, ctrl);
                    }
                    _ => {}
                }
                match s.first_press() {
                    Some(KeyCode::Enter | KeyCode::NumpadEnter) => self.mode = Mode::List,
                    Some(KeyCode::Escape) => {
                        self.find.clear();
                        self.mode = Mode::List;
                        self.fix_picks();
                    }
                    _ => {}
                }
                return Action::None;
            }
            Mode::Confirm => {
                match s.first_press() {
                    Some(KeyCode::Enter | KeyCode::NumpadEnter) => return self.send(),
                    Some(KeyCode::Escape) => self.back(),
                    Some(KeyCode::ArrowLeft | KeyCode::ArrowRight | KeyCode::Space)
                        if OFFER_TEMPORARY =>
                    {
                        self.keep = !self.keep
                    }
                    _ => {}
                }
                return Action::None;
            }
            Mode::List => {}
        }
        match typed {
            Some('/') => {
                self.mode = Mode::Find;
                return Action::None;
            }
            Some('r' | 'R') => return self.reload_action(),
            _ => {}
        }
        let len = self.rows().len();
        let page = self.visible.saturating_sub(1).max(1);
        let sections = self.sections().len().max(1);
        match s.key {
            Some(KeyCode::ArrowUp) => self.move_to((self.row + len - 1) % len.max(1)),
            Some(KeyCode::ArrowDown) => self.move_to((self.row + 1) % len.max(1)),
            Some(KeyCode::PageUp) => self.move_to(self.row.saturating_sub(page)),
            Some(KeyCode::PageDown) => self.move_to((self.row + page).min(len.saturating_sub(1))),
            Some(KeyCode::Home) => self.move_to(0),
            Some(KeyCode::End) => self.move_to(len.saturating_sub(1)),
            Some(KeyCode::Tab) if shift => {
                self.open_section((self.section + sections - 1) % sections)
            }
            Some(KeyCode::Tab) => self.open_section((self.section + 1) % sections),
            Some(KeyCode::ArrowLeft) => self.open_section((self.section + sections - 1) % sections),
            Some(KeyCode::ArrowRight) => self.open_section((self.section + 1) % sections),
            _ => {}
        }
        match s.first_press() {
            Some(KeyCode::Enter | KeyCode::NumpadEnter) => self.start_edit(),
            Some(KeyCode::Delete) => self.undo(),
            Some(KeyCode::KeyS) if ctrl => self.confirm(),
            Some(KeyCode::Escape) => return self.close(),
            _ => {}
        }
        Action::None
    }

    fn start_edit(&mut self) {
        let Some(i) = self.current() else { return };
        let text = self.entries[i].shown().unwrap_or("").to_string();
        self.mode = Mode::Edit {
            text,
            warned: false,
        };
        self.status = None;
    }

    fn finish_edit(&mut self) {
        let (Mode::Edit { text, warned }, Some(i)) = (self.mode.clone(), self.current()) else {
            self.mode = Mode::List;
            return;
        };
        let entry = &self.entries[i];
        let (min, max) = (entry.line.min.trim(), entry.line.max.trim());
        if entry.line.out_of_range(&text) {
            if BLOCK_OUT_OF_RANGE {
                self.status = Some((
                    format!(
                        "{} is outside this setting's range ({min} - {max}).",
                        text.trim()
                    ),
                    color::RED,
                ));
                return;
            }
            if !warned {
                self.status = Some((
                    format!(
                        "{} is outside this setting's range ({min} - {max}). Enter again to keep it anyway; Esc to drop it.",
                        text.trim()
                    ),
                    color::RED,
                ));
                self.mode = Mode::Edit { text, warned: true };
                return;
            }
        }
        let entry = &mut self.entries[i];
        // An empty edit changes nothing: an unset setting stays unset, and a
        // set one isn't blanked by a slip.
        if text.is_empty() || entry.line.value.as_deref() == Some(text.as_str()) {
            entry.edit = None;
        } else {
            entry.edit = Some(text);
        }
        entry.refused = false;
        self.mode = Mode::List;
        self.status = None;
    }

    fn undo(&mut self) {
        if let Some(i) = self.current() {
            self.entries[i].edit = None;
            self.entries[i].refused = false;
        }
    }

    fn confirm(&mut self) {
        if self.changed() == 0 {
            self.status = Some(("Nothing is changed.".into(), color::WHITE));
            return;
        }
        self.mode = Mode::Confirm;
    }

    /// Esc in an edit, the find line or the send list.
    fn back(&mut self) {
        self.mode = Mode::List;
        self.status = None;
    }

    fn send(&mut self) -> Action {
        self.mode = Mode::List;
        Action::Send {
            changes: self.changes(),
            permanent: self.keep || !OFFER_TEMPORARY,
        }
    }

    fn reload_action(&mut self) -> Action {
        if self.query.is_empty() {
            return Action::None;
        }
        Action::Reload(self.query.clone())
    }

    fn close(&mut self) -> Action {
        if self.changed() > 0 && !self.warned_close {
            self.warned_close = true;
            self.status = Some((
                "Changes not sent. Ctrl+S sends them; Esc again closes without sending.".into(),
                color::RED,
            ));
            return Action::None;
        }
        Action::Close
    }

    /// The changes from [`Action::Send`] went (`Ok`), or couldn't (`Err`, with
    /// why). Sent changes become the values shown; a refusal puts them back.
    pub fn sent(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                let mut sent = Vec::new();
                for (i, e) in self.entries.iter_mut().enumerate() {
                    if let Some(v) = e.edit.take() {
                        sent.push((i, e.line.value.replace(v)));
                        e.refused = false;
                    }
                }
                let n = sent.len();
                self.last_sent = Some(Sent { entries: sent });
                let s = if n == 1 { "" } else { "s" };
                self.status = Some((
                    format!(
                        "Sent {n} change{s}. R asks the zone for the settings again, to check."
                    ),
                    color::WHITE,
                ));
            }
            Err(why) => {
                self.status = Some((format!("Couldn't send: {why}"), color::RED));
            }
        }
    }

    /// The zone refused the changes just sent: they are kept here, marked.
    pub fn refused(&mut self) {
        let Some(sent) = self.last_sent.take() else {
            return;
        };
        for (i, old) in sent.entries {
            if let Some(e) = self.entries.get_mut(i) {
                e.edit = std::mem::replace(&mut e.line.value, old);
                e.refused = true;
            }
        }
        self.status = Some((
            format!(
                "The zone refused the changes: \"{}\" They are kept here; nothing was changed.",
                oss_session::quickfix::REFUSAL
            ),
            color::RED,
        ));
    }

    /// The wheel: `rows` lines down (up when negative).
    pub fn scroll(&mut self, rows: i32) {
        let len = self.rows().len();
        let most = len.saturating_sub(self.visible);
        self.scroll = (self.scroll as i64 + rows as i64).clamp(0, most as i64) as usize;
        let last = (self.scroll + self.visible).min(len).saturating_sub(1);
        if self.row < self.scroll || self.row > last {
            self.row = self.row.clamp(self.scroll, last);
        }
    }

    /// A click at (`x`, `y`), against what the last frame drew. A click on
    /// the picked line edits it, as Enter does.
    pub fn click(&mut self, x: f32, y: f32) -> Action {
        let Some(spot) = self.spot_at(x, y) else {
            return Action::None;
        };
        if spot != Spot::Foot(Foot::Close) {
            self.warned_close = false;
        }
        match spot {
            Spot::Section(i) => {
                self.mode = Mode::List;
                self.open_section(i);
            }
            Spot::Row(i) => {
                if let Mode::Edit { .. } = self.mode {
                    self.finish_edit();
                }
                if i == self.row && self.mode == Mode::List {
                    self.start_edit();
                } else {
                    self.row = i;
                }
            }
            Spot::Find => self.mode = Mode::Find,
            Spot::Foot(foot) => return self.press(foot),
        }
        Action::None
    }

    fn press(&mut self, foot: Foot) -> Action {
        match foot {
            Foot::Find => self.mode = Mode::Find,
            Foot::Edit => self.start_edit(),
            Foot::Undo => self.undo(),
            Foot::Send => self.confirm(),
            Foot::Reload => return self.reload_action(),
            Foot::Close => return self.close(),
            Foot::Accept => match self.mode {
                Mode::Edit { .. } => self.finish_edit(),
                Mode::Confirm => return self.send(),
                _ => self.mode = Mode::List,
            },
            Foot::Back => {
                if self.mode == Mode::Find {
                    self.find.clear();
                    self.fix_picks();
                }
                self.back();
            }
            Foot::Keep => self.keep = !self.keep,
        }
        Action::None
    }

    fn spot_at(&self, x: f32, y: f32) -> Option<Spot> {
        self.spots
            .iter()
            .rev()
            .find(|(r, _)| r.holds(x, y))
            .map(|(_, s)| *s)
    }

    fn foot_keys(&self) -> Vec<(String, Foot)> {
        match self.mode {
            Mode::Edit { warned: true, .. } => {
                vec![
                    ("Enter = Keep".into(), Foot::Accept),
                    ("Esc = Cancel edit".into(), Foot::Back),
                ]
            }
            Mode::Edit { .. } => {
                vec![
                    ("Enter = Done".into(), Foot::Accept),
                    ("Esc = Cancel edit".into(), Foot::Back),
                ]
            }
            Mode::Find => vec![
                ("Enter = Done".into(), Foot::Accept),
                ("Esc = Clear".into(), Foot::Back),
            ],
            Mode::Confirm => {
                vec![
                    ("Enter = Send".into(), Foot::Accept),
                    ("Esc = Back".into(), Foot::Back),
                ]
            }
            Mode::List => {
                let mut keys = vec![
                    ("/ = Find".into(), Foot::Find),
                    ("Enter = Edit".into(), Foot::Edit),
                    ("Del = Undo".into(), Foot::Undo),
                ];
                let n = self.changed();
                keys.push((
                    if n > 0 {
                        format!("Ctrl+S = Send ({n})")
                    } else {
                        "Ctrl+S = Send".into()
                    },
                    Foot::Send,
                ));
                keys.push(("R = Reload".into(), Foot::Reload));
                keys.push(("Esc = Close".into(), Foot::Close));
                keys
            }
        }
    }

    pub fn draw(&mut self, c: &Canvas, r: &mut Renderer, cursor: Option<(f32, f32)>) {
        self.spots.clear();
        let hovered = |rect: Rect| cursor.is_some_and(|(mx, my)| rect.holds(mx, my));
        let w = (COLS * 8.0).min(c.view_w - 8.0);
        let left_w = LEFT_COLS * 8.0;
        let room = ((c.view_h - 8.0 - TITLE_H - FIND_H - HEAD_H - FOOT_H) / PITCH).floor();
        let lines = (room.max(0.0) as usize).clamp(MIN_LINES, MAX_LINES);
        let body_h = HEAD_H + lines as f32 * PITCH;
        let h = TITLE_H + FIND_H + body_h + FOOT_H;
        let x = ((c.view_w - w) / 2.0).floor().max(4.0);
        let top = ((c.view_h - h) / 2.0).floor().max(4.0);
        c.panel(r, x, top, w, h);
        let title = format!("-= Arena settings: {} =-", self.arena);
        c.text_center(r, x + w / 2.0, top + 1.0, color::GREEN, &title);
        c.separator(r, x, top + 13.0, w);

        // --- The find line -------------------------------------------------------
        let fy = top + TITLE_H;
        let find_rect = Rect::new(x + 2.0, fy - 1.0, w / 2.0, 13.0);
        self.spots.push((find_rect, Spot::Find));
        c.text(r, x + 4.0, fy, color::DARK_RED, "Find");
        let mut find = self.find.clone();
        if self.mode == Mode::Find {
            find.push('_');
        }
        c.text(r, x + 44.0, fy, color::WHITE, &find);
        let n = self.changed();
        let refused = self.entries.iter().filter(|e| e.refused).count();
        let mut facts = format!("{}   {} settings", self.query, self.entries.len());
        if n > 0 {
            facts.push_str(&format!("   {n} changed"));
        }
        c.text_right(r, x + w - 4.0, fy, color::GREEN, &facts);
        if refused > 0 {
            let at = x + w - 4.0 - (facts.chars().count() as f32 + 2.0) * 8.0;
            c.text_right(r, at, fy, color::RED, &format!("{refused} not applied"));
        }
        c.separator(r, x, fy + 13.0, w);
        let y0 = fy + FIND_H;

        // --- The sections, down the left ------------------------------------------
        c.text(r, x + 4.0, y0, color::DARK_RED, "Section");
        let sections: Vec<String> = self.sections().into_iter().map(String::from).collect();
        let shown_sections = lines.min(sections.len());
        let first_section = self
            .section
            .saturating_sub(shown_sections.saturating_sub(1));
        for (v, name) in sections
            .iter()
            .enumerate()
            .skip(first_section)
            .take(shown_sections)
        {
            let y = y0 + HEAD_H + (v - first_section) as f32 * PITCH;
            let rect = Rect::new(x + 2.0, y - 1.0, left_w - 4.0, 13.0);
            self.spots.push((rect, Spot::Section(v)));
            let current = v == self.section;
            if current || hovered(rect) {
                c.color_rect(r, ui_color::HIGHLIGHT, rect.x, rect.y, rect.w, rect.h);
            }
            let colour = if current { color::WHITE } else { color::GREEN };
            c.text(r, x + 4.0, y, colour, &fit(name, LEFT_COLS as usize - 3));
            let mine = self.entries.iter().filter(|e| &e.line.section == name);
            let mark = if mine.clone().any(|e| e.refused) {
                Some(("!", color::RED))
            } else if mine.clone().any(|e| e.edit.is_some()) {
                Some(("*", color::YELLOW))
            } else {
                None
            };
            if let Some((m, colour)) = mark {
                c.text(r, x + left_w - 16.0, y, colour, m);
            }
        }
        c.color_rect(
            r,
            ui_color::BORDER1,
            x + left_w + 3.0,
            y0 - 3.0,
            1.0,
            body_h + 3.0,
        );

        // --- The settings, on the right -------------------------------------------
        let px = x + left_w + 12.0;
        let pw = w - left_w - 16.0;
        let vx = px + KEY_COLS as f32 * 8.0;
        let rx = vx + VALUE_COLS as f32 * 8.0;
        let wx = rx + RANGE_COLS as f32 * 8.0;
        c.text(r, px, y0, color::DARK_RED, "Setting");
        c.text(r, vx, y0, color::DARK_RED, "Value");
        c.text(r, rx, y0, color::DARK_RED, "Range");
        let rows = self.rows();
        self.visible = lines;
        self.row = self.row.min(rows.len().saturating_sub(1));
        self.keep_in_view(rows.len());
        if rows.len() > self.visible {
            let last = (self.scroll + self.visible).min(rows.len());
            let at = format!("{}-{} of {}", self.scroll + 1, last, rows.len());
            c.text_right(r, px + pw, y0, color::DARK_RED, &at);
        }
        if sections.is_empty() {
            let text = if self.find.is_empty() {
                "No settings."
            } else {
                "Nothing matches."
            };
            c.text(r, px, y0 + HEAD_H, color::WHITE, text);
        }
        let y = y0 + HEAD_H;
        for (v, &i) in rows.iter().enumerate().skip(self.scroll).take(self.visible) {
            let ry = y + (v - self.scroll) as f32 * PITCH;
            let rect = Rect::new(px - 2.0, ry - 1.0, pw + 4.0, 13.0);
            self.spots.push((rect, Spot::Row(v)));
            let focused = v == self.row;
            if focused || hovered(rect) {
                c.color_rect(r, ui_color::HIGHLIGHT, rect.x, rect.y, rect.w, rect.h);
            }
            let e = &self.entries[i];
            let key_colour = if focused { color::YELLOW } else { color::GREEN };
            c.text(r, px, ry, key_colour, &fit(&e.line.key, KEY_COLS - 1));
            match (&self.mode, focused) {
                (Mode::Edit { text, .. }, true) => {
                    let n = text.chars().count();
                    let room = VALUE_COLS - 1;
                    let tail: String = text.chars().skip((n + 1).saturating_sub(room)).collect();
                    c.text(r, vx, ry, color::WHITE, &format!("{tail}_"));
                }
                _ => {
                    let (text, colour) = match (e.shown(), e.refused, e.edit.is_some()) {
                        (Some(v), true, _) => (format!("{v} !"), color::RED),
                        (Some(v), false, true) => (format!("{v} *"), color::YELLOW),
                        (Some(v), false, false) => (v.to_string(), color::WHITE),
                        (None, _, _) => ("(unset)".to_string(), color::GREEN),
                    };
                    c.text(r, vx, ry, colour, &fit(&text, VALUE_COLS - 1));
                }
            }
            if e.line.range().is_some() {
                let range = format!("{} - {}", e.line.min.trim(), e.line.max.trim());
                c.text(r, rx, ry, color::WHITE, &fit(&range, RANGE_COLS - 1));
            }
            if (!matches!(self.mode, Mode::Edit { .. }) || !focused) && e.edit.is_some() {
                let was = e.line.value.as_deref().unwrap_or("(unset)");
                let room = ((px + pw - wx) / 8.0).max(1.0) as usize;
                c.text(r, wx, ry, color::GREEN, &fit(&format!("was {was}"), room));
            }
        }

        // --- The send list, over the settings ------------------------------------
        if self.mode == Mode::Confirm {
            self.draw_confirm(c, r, x, y0, w, body_h, hovered);
        }

        // --- The foot: what is happening, the help, then the keys ----------------
        let foot = y0 + body_h + 4.0;
        c.separator(r, x, foot, w);
        let width = (w / 8.0 - 1.0) as usize;
        let mut said: Vec<(String, u32)> = Vec::new();
        if let Some((text, colour)) = &self.status {
            for line in wrap(text, width, true).into_iter().take(2) {
                said.push((line, *colour));
            }
        }
        if said.len() < 2
            && let Some(i) = self.current()
        {
            let e = &self.entries[i];
            let help = format!("{}:{}. {}", e.line.section, e.line.key, e.line.help);
            for line in wrap(&help, width, true).into_iter().take(2 - said.len()) {
                said.push((line, color::GREEN));
            }
        }
        for (i, (line, colour)) in said.iter().enumerate() {
            c.text(r, x + 4.0, foot + 6.0 + i as f32 * 12.0, *colour, line);
        }
        let ky = foot + 36.0;
        let items = self.foot_keys();
        // As much room between the keys as the window has, up to 24 pixels.
        let words: f32 = items.iter().map(|(t, _)| t.len() as f32 * 8.0).sum();
        let gaps = items.len().saturating_sub(1).max(1) as f32;
        let gap = ((w - 8.0 - words) / gaps).clamp(8.0, 24.0);
        let total = words + gap * items.len().saturating_sub(1) as f32;
        let mut kx = (x + w / 2.0 - total / 2.0).floor();
        for (text, foot) in items {
            let tw = text.len() as f32 * 8.0;
            let rect = Rect::new(kx - 2.0, ky - 1.0, tw + 4.0, 13.0);
            self.spots.push((rect, Spot::Foot(foot)));
            if hovered(rect) {
                c.color_rect(r, ui_color::HIGHLIGHT, rect.x, rect.y, rect.w, rect.h);
            }
            c.text(r, kx, ky, color::YELLOW, &text);
            kx += tw + gap;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_confirm(
        &mut self,
        c: &Canvas,
        r: &mut Renderer,
        x: f32,
        y0: f32,
        w: f32,
        body_h: f32,
        hovered: impl Fn(Rect) -> bool,
    ) {
        let changes: Vec<(String, String, String)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let new = e.edit.clone()?;
                let old = e.line.value.clone().unwrap_or_else(|| "(unset)".into());
                Some((format!("{}:{}", e.line.section, e.line.key), old, new))
            })
            .collect();
        let shown = ((body_h - 60.0) / PITCH).floor().max(1.0) as usize;
        let lines = changes.len().min(shown);
        let more = changes.len() - lines;
        let bw = w - 64.0;
        let bh = 20.0 + (lines + usize::from(more > 0)) as f32 * PITCH + 40.0;
        let bx = x + 32.0;
        let by = y0 + 4.0;
        c.panel(r, bx, by, bw, bh);
        let n = changes.len();
        let s = if n == 1 { "" } else { "s" };
        let title = format!("-= Send {n} change{s} to {} =-", self.arena);
        c.text_center(r, bx + bw / 2.0, by + 1.0, color::GREEN, &title);
        c.separator(r, bx, by + 13.0, bw);
        let cols = (bw / 8.0) as usize;
        let name_cols = cols * 5 / 10;
        let old_cols = (cols - name_cols) / 2;
        let mut y = by + 20.0;
        for (name, old, new) in changes.iter().take(lines) {
            c.text(r, bx + 6.0, y, color::GREEN, &fit(name, name_cols - 1));
            let ox = bx + 6.0 + name_cols as f32 * 8.0;
            c.text(r, ox, y, color::WHITE, &fit(old, old_cols - 1));
            let nx = ox + old_cols as f32 * 8.0;
            c.text(
                r,
                nx,
                y,
                color::YELLOW,
                &fit(&format!("-> {new}"), cols - name_cols - old_cols - 2),
            );
            y += PITCH;
        }
        if more > 0 {
            c.text(r, bx + 6.0, y, color::GREEN, &format!("and {more} more"));
            y += PITCH;
        }
        if OFFER_TEMPORARY {
            y += 4.0;
            let label = "Keep after the zone restarts";
            c.text(r, bx + 6.0, y, color::GREEN, label);
            let vx = bx + 6.0 + (label.len() + 2) as f32 * 8.0;
            let value = if self.keep { "< Yes >" } else { "< No >" };
            let rect = Rect::new(vx - 2.0, y - 1.0, value.len() as f32 * 8.0 + 4.0, 13.0);
            self.spots.push((rect, Spot::Foot(Foot::Keep)));
            if hovered(rect) {
                c.color_rect(r, ui_color::BORDER3, rect.x, rect.y, rect.w, rect.h);
            }
            c.text(r, vx, y, color::YELLOW, value);
            if !self.keep {
                c.text(
                    r,
                    bx + 6.0,
                    y + 12.0,
                    color::GREEN,
                    &fit(
                        "Changed until the zone restarts; its files are left as they are.",
                        cols - 2,
                    ),
                );
            }
        }
    }
}

/// `s` cut to `room` characters, with `..` where it was cut.
fn fit(s: &str, room: usize) -> String {
    let n = s.chars().count();
    if n <= room {
        return s.to_string();
    }
    let keep = room.saturating_sub(2);
    let mut out: String = s.chars().take(keep).collect();
    out.push_str("..");
    out
}

/// How wide the window is, in characters.
const COLS: f32 = 78.0;
/// The section list's share of it.
const LEFT_COLS: f32 = 14.0;
/// The setting's name, the value and the range columns.
const KEY_COLS: usize = 24;
const VALUE_COLS: usize = 13;
const RANGE_COLS: usize = 12;
const PITCH: f32 = 14.0;
const TITLE_H: f32 = 20.0;
const FIND_H: f32 = 18.0;
const HEAD_H: f32 = 16.0;
const FOOT_H: f32 = 56.0;
const MIN_LINES: usize = 6;
const MAX_LINES: usize = 18;

#[cfg(test)]
mod tests {
    use super::*;
    use oss_session::quickfix::parse_server_set;

    const FILE: &[u8] = b"Bomb:BombDamageLevel:7500:::Amount of damage a bomb causes\r\n\
Bomb:BombExplodeDelay:150:::How long after the proximity sensor is triggered\r\n\
Bomb:EBombShutdownTime:<unset>:::Maximum time recharge is stopped\r\n\
Warbird:InitialBombs:1:0:3:Initial level a ship's bombs fire\r\n\
Warbird:MaxBombs:3:0:3:Maximum level a ship's bombs can fire\r\n\
Misc:GreetMessage:hello:::Sent to players entering\r\n";

    fn ui() -> ArenaSettingsUi {
        ArenaSettingsUi::new("duel", "?quickfix", parse_server_set(FILE))
    }

    fn keys(ui: &mut ArenaSettingsUi, k: &[KeyCode]) -> Action {
        let strokes: Vec<Stroke> = k.iter().copied().map(Stroke::press).collect();
        ui.input(&strokes, false, false)
    }

    fn typed(ui: &mut ArenaSettingsUi, s: &str) -> Action {
        let strokes: Vec<Stroke> = s.chars().map(Stroke::text).collect();
        ui.input(&strokes, false, false)
    }

    fn ctrl_s(ui: &mut ArenaSettingsUi) -> Action {
        ui.input(&[Stroke::press(KeyCode::KeyS)], false, true)
    }

    fn picked(ui: &ArenaSettingsUi) -> &str {
        &ui.entries[ui.current().unwrap()].line.key
    }

    fn clear(ui: &mut ArenaSettingsUi) {
        let n = match &ui.mode {
            Mode::Edit { text, .. } => text.chars().count(),
            _ => 0,
        };
        keys(ui, &vec![KeyCode::Backspace; n]);
    }

    #[test]
    fn sections_follow_the_file_and_find_narrows_them() {
        let mut ui = ui();
        assert_eq!(ui.sections(), ["Bomb", "Warbird", "Misc"]);
        assert_eq!(ui.rows().len(), 3);
        keys(&mut ui, &[KeyCode::Tab]);
        assert_eq!(picked(&ui), "InitialBombs");
        typed(&mut ui, "/ship's");
        assert_eq!(ui.mode, Mode::Find);
        assert_eq!(ui.sections(), ["Warbird"], "over help");
        keys(&mut ui, &[KeyCode::Backspace; 6]);
        typed(&mut ui, "level");
        assert_eq!(ui.sections(), ["Bomb", "Warbird"], "over keys and help");
        // Esc in the find line clears it.
        keys(&mut ui, &[KeyCode::Escape]);
        assert_eq!(ui.mode, Mode::List);
        assert_eq!(ui.sections().len(), 3);
        typed(&mut ui, "/greet");
        keys(&mut ui, &[KeyCode::Enter]);
        assert_eq!((ui.mode.clone(), picked(&ui)), (Mode::List, "GreetMessage"));
    }

    #[test]
    fn a_value_is_edited_undone_and_listed() {
        let mut ui = ui();
        keys(&mut ui, &[KeyCode::ArrowDown, KeyCode::Enter]);
        assert_eq!(
            ui.mode,
            Mode::Edit {
                text: "150".into(),
                warned: false
            }
        );
        clear(&mut ui);
        typed(&mut ui, "120");
        keys(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.changed(), 1);
        // Typing the value it had is no change.
        keys(&mut ui, &[KeyCode::ArrowUp, KeyCode::Enter]);
        clear(&mut ui);
        typed(&mut ui, "7500");
        keys(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.changed(), 1);
        // Esc cancels an edit, and only the edit.
        keys(&mut ui, &[KeyCode::Enter]);
        typed(&mut ui, "9");
        assert_eq!(keys(&mut ui, &[KeyCode::Escape]), Action::None);
        assert_eq!(ui.changed(), 1);
        // An empty edit leaves an unset setting unset.
        keys(&mut ui, &[KeyCode::End, KeyCode::Enter]);
        assert_eq!(picked(&ui), "EBombShutdownTime");
        keys(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.changed(), 1);
        // Del undoes.
        keys(
            &mut ui,
            &[KeyCode::Home, KeyCode::ArrowDown, KeyCode::Delete],
        );
        assert_eq!(ui.changed(), 0);
    }

    #[test]
    fn out_of_range_is_warned_then_kept() {
        let mut ui = ui();
        keys(&mut ui, &[KeyCode::Tab, KeyCode::ArrowDown, KeyCode::Enter]);
        assert_eq!(picked(&ui), "MaxBombs");
        clear(&mut ui);
        typed(&mut ui, "5");
        keys(&mut ui, &[KeyCode::Enter]);
        assert!(matches!(ui.mode, Mode::Edit { warned: true, .. }));
        assert_eq!(ui.status.as_ref().unwrap().1, color::RED);
        assert_eq!(ui.changed(), 0);
        keys(&mut ui, &[KeyCode::Enter]);
        if BLOCK_OUT_OF_RANGE {
            assert_eq!(ui.changed(), 0);
        } else {
            assert_eq!(ui.changed(), 1);
        }
        // In range, it goes at once.
        keys(
            &mut ui,
            &[KeyCode::Escape, KeyCode::ArrowUp, KeyCode::Enter],
        );
        clear(&mut ui);
        typed(&mut ui, "2");
        keys(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.mode, Mode::List);
    }

    fn change_two(ui: &mut ArenaSettingsUi) {
        keys(ui, &[KeyCode::ArrowDown, KeyCode::Enter]);
        clear(ui);
        typed(ui, "120");
        keys(
            ui,
            &[KeyCode::Enter, KeyCode::Tab, KeyCode::Tab, KeyCode::Enter],
        );
        clear(ui);
        typed(ui, "hi: all");
        keys(ui, &[KeyCode::Enter]);
        assert_eq!(ui.changed(), 2);
    }

    #[test]
    fn changes_are_listed_then_sent() {
        let mut ui = ui();
        assert_eq!(ctrl_s(&mut ui), Action::None, "nothing to send");
        assert_eq!(ui.mode, Mode::List);
        change_two(&mut ui);
        assert_eq!(ctrl_s(&mut ui), Action::None);
        assert_eq!(ui.mode, Mode::Confirm);
        // Esc goes back with the changes kept.
        keys(&mut ui, &[KeyCode::Escape]);
        assert_eq!((ui.mode.clone(), ui.changed()), (Mode::List, 2));
        ctrl_s(&mut ui);
        if OFFER_TEMPORARY {
            keys(&mut ui, &[KeyCode::ArrowRight]);
        }
        let want = vec![
            Change::new("Bomb", "BombExplodeDelay", "120"),
            Change::new("Misc", "GreetMessage", "hi: all"),
        ];
        assert_eq!(
            keys(&mut ui, &[KeyCode::Enter]),
            Action::Send {
                changes: want,
                permanent: !OFFER_TEMPORARY
            }
        );
        ui.sent(Ok(()));
        assert_eq!(ui.changed(), 0);
        assert_eq!(ui.entries[1].line.value.as_deref(), Some("120"));
    }

    #[test]
    fn a_refusal_puts_the_changes_back() {
        let mut ui = ui();
        change_two(&mut ui);
        ctrl_s(&mut ui);
        keys(&mut ui, &[KeyCode::Enter]);
        ui.sent(Ok(()));
        ui.refused();
        assert_eq!(ui.changed(), 2);
        assert!(ui.entries[1].refused);
        assert_eq!(ui.entries[1].line.value.as_deref(), Some("150"));
        assert_eq!(ui.entries[1].edit.as_deref(), Some("120"));
        assert!(
            ui.status
                .as_ref()
                .unwrap()
                .0
                .contains(oss_session::quickfix::REFUSAL)
        );
        // A second refusal has nothing to put back.
        ui.refused();
        assert_eq!(ui.changed(), 2);
        // Sending again clears the mark.
        ctrl_s(&mut ui);
        keys(&mut ui, &[KeyCode::Enter]);
        ui.sent(Ok(()));
        assert!(!ui.entries[1].refused);
    }

    #[test]
    fn a_failed_send_keeps_the_changes() {
        let mut ui = ui();
        change_two(&mut ui);
        ui.sent(Err("bad".into()));
        assert_eq!(ui.changed(), 2);
        assert!(ui.status.as_ref().unwrap().0.starts_with("Couldn't send"));
    }

    #[test]
    fn reload_asks_again_and_keeps_unsent_changes() {
        let mut ui = ui();
        assert_eq!(typed(&mut ui, "r"), Action::Reload("?quickfix".into()));
        keys(&mut ui, &[KeyCode::ArrowDown, KeyCode::Enter]);
        clear(&mut ui);
        typed(&mut ui, "120");
        keys(&mut ui, &[KeyCode::Enter]);
        let mut lines = parse_server_set(FILE);
        lines[0].value = Some("1".into());
        ui.reload("?quickfix", lines);
        assert_eq!(ui.entries[0].line.value.as_deref(), Some("1"));
        assert_eq!(ui.entries[1].edit.as_deref(), Some("120"));
        // A change the zone now has is no longer a change.
        let mut lines = parse_server_set(FILE);
        lines[1].value = Some("120".into());
        ui.reload("?quickfix", lines);
        assert_eq!(ui.changed(), 0);
    }

    #[test]
    fn closing_warns_once_about_unsent_changes() {
        let mut ui = ui();
        keys(&mut ui, &[KeyCode::ArrowDown, KeyCode::Enter]);
        typed(&mut ui, "1");
        keys(&mut ui, &[KeyCode::Enter]);
        assert_eq!(keys(&mut ui, &[KeyCode::Escape]), Action::None);
        assert_eq!(keys(&mut ui, &[KeyCode::Escape]), Action::Close);
        let mut plain = super::tests::ui();
        assert_eq!(keys(&mut plain, &[KeyCode::Escape]), Action::Close);
    }

    #[test]
    fn the_pointer_does_what_the_keys_do() {
        let mut ui = ui();
        ui.spots = vec![
            (Rect::new(0.0, 0.0, 100.0, 13.0), Spot::Section(1)),
            (Rect::new(0.0, 20.0, 100.0, 13.0), Spot::Row(0)),
            (Rect::new(0.0, 34.0, 100.0, 13.0), Spot::Row(1)),
            (Rect::new(0.0, 60.0, 40.0, 13.0), Spot::Foot(Foot::Send)),
            (Rect::new(50.0, 60.0, 40.0, 13.0), Spot::Foot(Foot::Close)),
            (Rect::new(100.0, 60.0, 40.0, 13.0), Spot::Foot(Foot::Accept)),
            (Rect::new(150.0, 60.0, 40.0, 13.0), Spot::Foot(Foot::Reload)),
        ];
        ui.click(10.0, 5.0);
        assert_eq!(ui.section, 1);
        ui.click(10.0, 40.0);
        assert_eq!((picked(&ui), &ui.mode), ("MaxBombs", &Mode::List), "picks");
        ui.click(10.0, 40.0);
        assert!(matches!(ui.mode, Mode::Edit { .. }), "a second click edits");
        clear(&mut ui);
        typed(&mut ui, "2");
        ui.click(110.0, 65.0);
        assert_eq!(ui.changed(), 1);
        ui.click(10.0, 65.0);
        assert_eq!(ui.mode, Mode::Confirm);
        assert!(matches!(ui.click(110.0, 65.0), Action::Send { .. }));
        ui.sent(Ok(()));
        assert_eq!(ui.click(160.0, 65.0), Action::Reload("?quickfix".into()));
        assert_eq!(ui.click(60.0, 65.0), Action::Close);
        assert_eq!(ui.click(500.0, 500.0), Action::None);
    }

    #[test]
    fn the_wheel_carries_the_picked_line() {
        let lines: Vec<SettingLine> = (0..40)
            .map(|i| SettingLine {
                section: "Warbird".into(),
                key: format!("Key{i}"),
                value: Some(i.to_string()),
                min: String::new(),
                max: String::new(),
                help: String::new(),
            })
            .collect();
        let mut ui = ArenaSettingsUi::new("duel", "?quickfix", lines);
        ui.visible = 10;
        ui.scroll(15);
        assert_eq!((ui.scroll, ui.row), (15, 15));
        ui.scroll(100);
        assert_eq!(ui.scroll, 30);
        keys(&mut ui, &[KeyCode::Home]);
        assert_eq!(ui.scroll, 0);
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(fit("BountyIncreaseForKill", 10), "BountyIn..");
        assert_eq!(fit("short", 10), "short");
    }
}
