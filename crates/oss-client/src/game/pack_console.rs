//! The Packs menu's Console page (O): what pack scripts printed and the
//! errors they raised, newest at the bottom, for a pack's author. Prints are
//! not drawn over the game for players (lua-sandbox, "Print"), so this is
//! where an author reads them, in the desktop and browser clients alike.
//!
//! The page works out what to show from the packs' console lines
//! ([`ConsoleLine`]); nothing here draws but [`draw`], so the rules are
//! tested without a window.

use super::look_page::columns;
use super::pack_list::{MARKER_GAP, PackWindow, marker_x};
use super::packs::ConsoleLine;
use super::view::{Canvas, color};
use crate::gfx::Renderer;

/// A key the page answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    /// Home: the oldest line.
    Oldest,
    /// End: the newest line.
    Newest,
    /// E: errors only, or everything again.
    Errors,
    /// Esc: back to the list.
    Back,
}

/// The page: how far it is scrolled back from the newest row, whether it
/// shows errors only, and the view it was last drawn in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsolePage {
    /// Rows scrolled up from the newest; 0 follows new lines as they come.
    pub back: usize,
    pub errors_only: bool,
    /// The view's width and height in pixels where the page was last drawn,
    /// which the keys scroll by: a line longer than the page is wide takes
    /// more than one row.
    pub view: (u32, u32),
}

impl Default for ConsolePage {
    fn default() -> Self {
        Self {
            back: 0,
            errors_only: false,
            // A 640x480 view's, until the page is drawn.
            view: (640, 480),
        }
    }
}

/// Where the first line is drawn, and each line's height.
const TOP: f32 = 38.0;
const LINE_H: f32 = 12.0;
/// The foot's lines: the count and the keys.
const FOOT_LINES: usize = 2;

const KEYS: &str = if super::pack_list::BRACKET_PAGING {
    "Up/Down scroll  [ ] page  Home/End first/last  E errors only  Esc back"
} else {
    "Up/Down scroll  PgUp PgDn page  Home/End first/last  E errors only  Esc back"
};

/// The pixel row the foot's first line is drawn at, in a view this high.
fn foot_top(view_h: f32) -> f32 {
    view_h - 16.0 - FOOT_LINES as f32 * LINE_H
}

/// How many lines fit between [`TOP`] and the rule above the foot.
pub fn rows(view_h: f32) -> usize {
    (((foot_top(view_h) - 6.0 - TOP) / LINE_H).max(1.0)) as usize
}

/// Continuation rows of a wrapped line start this many columns in.
const INDENT: usize = 2;

/// One row as drawn: the pack's tag (`[pack] `, empty on an error's
/// traceback lines and on a long line's continuation rows) and the rest,
/// each with its colour, together at most the page's columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub tag: String,
    pub text: String,
    pub colour: u32,
}

impl ConsolePage {
    /// The lines the page shows: all, or the errors only.
    fn kept<'a>(&self, lines: &'a [ConsoleLine]) -> Vec<&'a ConsoleLine> {
        lines
            .iter()
            .filter(|l| !self.errors_only || l.error)
            .collect()
    }

    /// The first row shown and how many, of `total`, with `rows` of room:
    /// the newest at the bottom, less how far it is scrolled back.
    fn window(&self, total: usize, rows: usize) -> (usize, usize) {
        let shown = total.min(rows.max(1));
        let back = self.back.min(total - shown);
        (total - shown - back, shown)
    }

    /// Every row the kept lines take in a view `view_w` by `view_h`, and
    /// the room there is for them. Rows end before the scroll markers when
    /// there are more than fit.
    fn all_rows(&self, lines: &[ConsoleLine], view_w: f32, view_h: f32) -> (Vec<Shown>, usize) {
        let kept = self.kept(lines);
        let room = rows(view_h);
        let wrap_all = |width: usize| -> Vec<Shown> {
            kept.iter().flat_map(|l| wrap_line(l, width)).collect()
        };
        let all = wrap_all(columns(view_w));
        if all.len() <= room {
            return (all, room);
        }
        let to_marker = ((marker_x(view_w) - 16.0) / 8.0).max(0.0) as usize;
        (wrap_all(to_marker.saturating_sub(MARKER_GAP).max(1)), room)
    }

    /// Answers a key; `true` asks to leave the page.
    pub fn input(&mut self, key: Key, lines: &[ConsoleLine]) -> bool {
        let (view_w, view_h) = (self.view.0 as f32, self.view.1 as f32);
        let (all, rows) = self.all_rows(lines, view_w, view_h);
        let total = all.len();
        let most = total.saturating_sub(rows.max(1));
        let page = rows.max(2) - 1;
        self.back = self.back.min(most);
        match key {
            Key::Up => self.back = (self.back + 1).min(most),
            Key::Down => self.back = self.back.saturating_sub(1),
            Key::PageUp => self.back = (self.back + page).min(most),
            Key::PageDown => self.back = self.back.saturating_sub(page),
            Key::Oldest => self.back = most,
            Key::Newest => self.back = 0,
            Key::Errors => {
                self.errors_only = !self.errors_only;
                self.back = 0;
            }
            Key::Back => return true,
        }
        false
    }

    /// The rows to draw in a view `view_w` by `view_h`, oldest first, and
    /// whether there are more above (^) and below (v). A line too long for
    /// the page goes on over indented rows; rows end before the markers
    /// when there are more than fit.
    pub fn shown(
        &self,
        lines: &[ConsoleLine],
        view_w: f32,
        view_h: f32,
    ) -> (Vec<Shown>, bool, bool) {
        let (mut all, rows) = self.all_rows(lines, view_w, view_h);
        let total = all.len();
        let (first, n) = self.window(total, rows);
        all.truncate(first + n);
        let out = all.split_off(first);
        (out, first > 0, first + n < total)
    }

    /// The foot, each line with its colour and at most `width` columns: the
    /// count (and what is shown), then the keys.
    pub fn foot(&self, lines: &[ConsoleLine], width: usize) -> [(u32, String); 2] {
        let errors = lines.iter().filter(|l| l.error).count();
        let mut count = format!("{} line(s), {errors} of them error(s)", lines.len());
        if self.errors_only {
            count.push_str("; errors only");
        }
        if self.back > 0 {
            count.push_str("; End for the newest");
        }
        count.push('.');
        [
            (color::YELLOW, cut(&count, width)),
            (color::WHITE, cut(KEYS, width)),
        ]
    }

    /// What the page says when it has no lines to show.
    pub fn empty_text(&self) -> &'static str {
        if self.errors_only {
            "No errors. E shows everything."
        } else {
            "No pack has printed anything yet."
        }
    }
}

/// A console line's `[pack] ` tag and the rest. A traceback line has no tag.
fn split_tag(text: &str) -> (&str, &str) {
    match text.find("] ") {
        Some(i) if text.starts_with('[') => text.split_at(i + 2),
        _ => ("", text),
    }
}

/// One console line as rows of at most `width` columns: its tag and as much
/// of the text as fits, then the rest indented by [`INDENT`], broken between
/// words where it can be.
fn wrap_line(line: &ConsoleLine, width: usize) -> Vec<Shown> {
    let width = width.max(1);
    let colour = if line.error { color::RED } else { color::WHITE };
    let (tag, rest) = split_tag(&line.text);
    let tag = cut(tag, width);
    let first_room = width - tag.chars().count();
    let indent = INDENT.min(width.saturating_sub(1));
    let mut out = Vec::new();
    let mut left: Vec<char> = rest.chars().collect();
    let mut room = first_room;
    loop {
        let take = if left.len() <= room {
            left.len()
        } else {
            // The last space within reach, so a word is not split, unless
            // one word is longer than the row.
            match left[..=room].iter().rposition(|&c| c == ' ') {
                Some(i) if i > 0 => i,
                _ => room,
            }
        };
        let text: String = left[..take].iter().collect();
        let row_tag = if out.is_empty() {
            tag.clone()
        } else {
            String::new()
        };
        let pad = if out.is_empty() { 0 } else { indent };
        out.push(Shown {
            tag: row_tag,
            text: format!("{}{}", " ".repeat(pad), text.trim_end()),
            colour,
        });
        left.drain(..take);
        while left.first() == Some(&' ') {
            left.remove(0);
        }
        if left.is_empty() {
            return out;
        }
        room = width - indent;
    }
}

fn cut(s: &str, width: usize) -> String {
    s.chars().take(width).collect()
}

/// Draws the page over the game, in the game's own box.
pub fn draw(
    c: &Canvas,
    r: &mut Renderer,
    window: PackWindow,
    page: &ConsolePage,
    lines: &[ConsoleLine],
) {
    let PackWindow { x, y, w, h } = window;
    let width = columns(w);
    let left = x + 16.0;
    c.text(
        r,
        left,
        y + 16.0,
        color::YELLOW,
        &cut("Pack console: what packs printed, and their errors", width),
    );
    let (shown, up, down) = page.shown(lines, w, h);
    if shown.is_empty() {
        c.text(
            r,
            left,
            window.y + TOP,
            color::WHITE,
            &cut(page.empty_text(), width),
        );
    }
    let mut y = window.y + TOP;
    for line in &shown {
        c.text(r, left, y, color::GREEN, &line.tag);
        let x = left + line.tag.chars().count() as f32 * 8.0;
        c.text(r, x, y, line.colour, &line.text);
        y += LINE_H;
    }
    if up {
        c.text(r, x + marker_x(w), window.y + TOP, color::WHITE, "^");
    }
    if down {
        let last = window.y + TOP + (shown.len() - 1) as f32 * LINE_H;
        c.text(r, x + marker_x(w), last, color::WHITE, "v");
    }
    let top = window.y + foot_top(h);
    c.separator(r, x + 12.0, top - 6.0, w - 24.0);
    for (i, (colour, text)) in page.foot(lines, width).iter().enumerate() {
        c.text(r, left, top + i as f32 * LINE_H, *colour, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, error: bool) -> ConsoleLine {
        ConsoleLine {
            text: text.into(),
            error,
        }
    }

    /// A hundred prints with an error (and its traceback line) among them.
    fn many() -> Vec<ConsoleLine> {
        let mut v: Vec<ConsoleLine> = (0..100)
            .map(|i| line(&format!("[Race HUD] lap {i}"), false))
            .collect();
        v.insert(
            20,
            line("[Race HUD] error: main:7: attempt to index nil", true),
        );
        v.insert(21, line("    main:7: in function 'on_tick'", true));
        v
    }

    #[test]
    fn the_newest_line_is_at_the_bottom_and_the_page_scrolls_back() {
        let lines = many();
        let mut page = ConsolePage::default();
        let rows = rows(480.0);
        let (shown, up, down) = page.shown(&lines, 640.0, 480.0);
        assert_eq!(shown.len(), rows);
        assert_eq!(shown.last().unwrap().text, "lap 99");
        assert!(up && !down);

        page.input(Key::Up, &lines);
        let (shown, _, down) = page.shown(&lines, 640.0, 480.0);
        assert_eq!(shown.last().unwrap().text, "lap 98");
        assert!(down);

        page.input(Key::Oldest, &lines);
        let (shown, up, down) = page.shown(&lines, 640.0, 480.0);
        assert_eq!(shown[0].text, "lap 0");
        assert!(!up && down);
        // Up at the top stays at the top.
        page.input(Key::Up, &lines);
        assert_eq!(page.shown(&lines, 640.0, 480.0).0[0].text, "lap 0");

        // A page is one line short of the room, so a line stays in view.
        page.input(Key::PageDown, &lines);
        assert_eq!(page.back, lines.len() - rows - (rows - 1));
        page.input(Key::Newest, &lines);
        assert_eq!(page.back, 0);
        page.input(Key::PageUp, &lines);
        assert_eq!(page.back, rows - 1);
        page.input(Key::PageDown, &lines);
        assert_eq!(page.back, 0);
        page.input(Key::Down, &lines);
        assert_eq!(page.back, 0, "Down at the newest stays");
        assert!(page.input(Key::Back, &lines));
    }

    #[test]
    fn errors_only_shows_an_error_and_its_traceback_in_red() {
        let lines = many();
        let mut page = ConsolePage::default();
        page.input(Key::Errors, &lines);
        let (shown, up, down) = page.shown(&lines, 640.0, 480.0);
        assert_eq!(shown.len(), 2);
        assert!(!up && !down);
        assert_eq!(shown[0].tag, "[Race HUD] ");
        assert!(shown[0].text.starts_with("error: main:7"));
        assert_eq!(shown[1].tag, "", "a traceback line has no tag");
        assert!(shown.iter().all(|s| s.colour == color::RED));
        assert!(page.foot(&lines, 76)[0].1.contains("errors only"));
        page.input(Key::Errors, &lines);
        let (shown, ..) = page.shown(&lines, 640.0, 480.0);
        assert_eq!(shown.last().unwrap().colour, color::WHITE);
    }

    #[test]
    fn an_empty_console_says_so() {
        let mut page = ConsolePage::default();
        assert!(page.shown(&[], 640.0, 480.0).0.is_empty());
        assert_eq!(page.empty_text(), "No pack has printed anything yet.");
        page.input(Key::Errors, &[]);
        assert!(page.empty_text().starts_with("No errors"));
        assert_eq!(
            page.foot(&[], 76)[0].1,
            "0 line(s), 0 of them error(s); errors only."
        );
    }

    /// A line longer than the page goes on over indented rows, broken
    /// between words, and none of it is lost; the page scrolls by rows.
    #[test]
    fn a_long_line_wraps_onto_indented_rows() {
        let text = "checkpoint 9 has no gate on this map, so the lap cannot be counted \
                    and the race ends without a winner for anyone in the arena";
        let lines = vec![line(&format!("[Lap Logger] {text}"), true)];
        let page = ConsolePage::default();
        let (shown, up, down) = page.shown(&lines, 640.0, 480.0);
        assert!(shown.len() >= 2, "{shown:?}");
        assert!(!up && !down);
        assert_eq!(shown[0].tag, "[Lap Logger] ");
        for s in &shown[1..] {
            assert_eq!(s.tag, "");
            assert!(
                s.text.starts_with("  ") && !s.text.starts_with("   "),
                "{s:?}"
            );
        }
        for s in &shown {
            assert!(
                s.tag.chars().count() + s.text.chars().count() <= 76,
                "{s:?}"
            );
            assert_eq!(s.colour, color::RED);
        }
        let joined: Vec<&str> = shown.iter().map(|s| s.text.trim()).collect();
        assert_eq!(joined.join(" "), text, "every word, in order, none split");

        // One word longer than a row is split rather than lost.
        let word = "x".repeat(200);
        let rows = wrap_line(&line(&format!("[p] {word}"), false), 76);
        let got: String = rows.iter().map(|s| s.text.trim()).collect();
        assert_eq!(got, word);
        assert!(
            rows.iter()
                .all(|s| s.tag.chars().count() + s.text.chars().count() <= 76)
        );
        // No room at all still ends.
        assert!(!wrap_line(&line("[a long tag] text", false), 0).is_empty());
    }

    /// Wrapped rows count when scrolling: the oldest row is the first row
    /// of the oldest line, and Up stops there.
    #[test]
    fn scrolling_counts_wrapped_rows() {
        let long = format!("[Lap Logger] {}", "word ".repeat(40));
        let lines: Vec<ConsoleLine> = (0..40).map(|_| line(&long, false)).collect();
        let mut page = ConsolePage::default();
        page.input(Key::Oldest, &lines);
        let (shown, up, down) = page.shown(&lines, 640.0, 480.0);
        assert!(!up && down);
        assert_eq!(shown[0].tag, "[Lap Logger] ");
        let most = page.back;
        assert!(most > lines.len() - rows(480.0), "{most}: rows, not lines");
        page.input(Key::Up, &lines);
        assert_eq!(page.back, most);
    }

    /// At 640x480 every line fits: the shown lines end before the markers,
    /// stay above the foot's rule, and the foot and keys are whole.
    #[test]
    fn the_page_fits_640x480() {
        let width = columns(640.0);
        assert_eq!(width, 76);
        let long = format!("[{}] {}", "A pack with a long name", "x".repeat(300));
        let mut lines = many();
        lines.push(line(&long, false));
        let mut page = ConsolePage::default();
        let (shown, ..) = page.shown(&lines, 640.0, 480.0);
        let marker_col = ((marker_x(640.0) - 16.0) / 8.0) as usize;
        for s in &shown {
            let used = s.tag.chars().count() + s.text.chars().count();
            assert!(used + MARKER_GAP <= marker_col, "{used}: {s:?}");
        }
        let rows = rows(480.0);
        assert!(TOP + rows as f32 * LINE_H <= foot_top(480.0) - 6.0);
        assert!(rows >= 30, "most of the screen is used: {rows}");
        page.input(Key::Up, &lines);
        let foot = page.foot(&lines, width);
        assert!(
            foot.iter().all(|(_, l)| l.chars().count() <= width),
            "{foot:?}"
        );
        assert_eq!(foot[1].1, KEYS, "whole");
        assert!(foot[0].1.ends_with("End for the newest."), "{foot:?}");
    }
}
