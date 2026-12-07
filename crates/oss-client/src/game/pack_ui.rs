//! API 2 widgets on the HUD (`lua-client-api` "Widgets (API 2)"): how the
//! client draws a pack's windows, toggles, sliders, text fields and lists,
//! and where a click on one lands. Sizes are the sandbox's
//! ([`oss_sandbox::widgets`]), in HUD units, so the content box a pack is
//! given is the one drawn here.

use oss_sandbox::graphics::{Paint, Style};
use oss_sandbox::widgets::{self, Kind, Row, Widget};

use super::view::{Canvas, color};
use crate::gfx::{QuadLook, Renderer};

/// A list row's height.
pub const ROW_H: f32 = 14.0;
/// A window's close box (and fold box), at the right of its title bar.
const BOX: f32 = 12.0;
/// A slider's handle width.
const HANDLE: f32 = 6.0;

const DARK: [f32; 4] = [0.05, 0.06, 0.09, 0.85];
const TRACK: [f32; 4] = [0.35, 0.37, 0.42, 1.0];
const OUTLINE: [f32; 4] = [1.0, 0.85, 0.2, 1.0];

/// Where a click on a widget lands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// A window's close box.
    Close,
    /// A window's title bar: a drag moves it, a click folds it.
    Title,
    /// Inside a window, or a list below its rows: taken, does nothing.
    Body,
    /// A toggle.
    Switch,
    /// A slider, at this value.
    Slide(f64),
    /// A text field.
    Field,
    /// A list row, 1 first.
    Row(i64),
}

/// The box a widget covers on the HUD at `(x, y)`.
pub fn bounds(w: &Widget) -> (f32, f32, f32, f32) {
    let (x, y) = w.kind.at();
    let (x, y) = (x as f32, y as f32);
    let size = |v: f64| v.max(0.0) as f32;
    match &w.kind {
        Kind::Window {
            w: ww,
            h,
            collapsed,
            ..
        } => {
            let bar = (widgets::TITLE_BAR + widgets::FRAME) as f32;
            (x, y, size(*ww), if *collapsed { bar } else { size(*h) })
        }
        Kind::Toggle { w: ww, .. } => (x, y, size(*ww), widgets::ROW as f32),
        Kind::Slider { w: ww, .. } => (x, y, size(*ww), widgets::ROW as f32),
        Kind::Input { w: ww, .. } => (x, y, size(*ww), widgets::FIELD as f32),
        Kind::List { w: ww, h, .. } => (x, y, size(*ww), size(*h)),
    }
}

fn inside((x, y, w, h): (f32, f32, f32, f32), px: f32, py: f32) -> bool {
    px >= x && py >= y && px < x + w && py < y + h
}

/// A slider's value at HUD `x`, before its step.
pub fn slider_value(w: &Widget, px: f32) -> Option<f64> {
    let Kind::Slider { min, max, .. } = w.kind else {
        return None;
    };
    let (x, _, ww, _) = bounds(w);
    let run = (ww - HANDLE).max(1.0);
    let t = ((px - x - HANDLE / 2.0) / run).clamp(0.0, 1.0) as f64;
    Some(min + t * (max - min))
}

/// Where a click at `(px, py)` lands on `w`, if on it. `scroll` is a list's
/// scroll, in HUD units.
pub fn hit(w: &Widget, px: f32, py: f32, scroll: f32) -> Option<Part> {
    let b = bounds(w);
    if !inside(b, px, py) {
        return None;
    }
    let (x, y, ww, _) = b;
    Some(match &w.kind {
        Kind::Window { closable, .. } => {
            let bar = (widgets::TITLE_BAR + widgets::FRAME) as f32;
            if py >= y + bar {
                Part::Body
            } else if *closable && px >= x + ww - BOX - widgets::FRAME as f32 {
                Part::Close
            } else {
                Part::Title
            }
        }
        Kind::Toggle { .. } => Part::Switch,
        Kind::Slider { .. } => Part::Slide(slider_value(w, px)?),
        Kind::Input { .. } => Part::Field,
        Kind::List { rows, .. } => {
            let row = ((py - y - 2.0 + scroll) / ROW_H).floor() as i64 + 1;
            if row >= 1 && row as usize <= rows.len() {
                Part::Row(row)
            } else {
                Part::Body
            }
        }
    })
}

/// How far a list can scroll: its rows past its height.
pub fn max_scroll(w: &Widget) -> f32 {
    match &w.kind {
        Kind::List { rows, .. } => {
            let (_, _, _, h) = bounds(w);
            (rows.len() as f32 * ROW_H + 4.0 - h).max(0.0)
        }
        _ => 0.0,
    }
}

/// A list row's text colour row, and a hex colour to mark the row with
/// when it is not one of the font's.
pub type RowPaint = dyn Fn(&Row) -> (u32, Option<[f32; 4]>);

/// What drawing one widget needs besides the widget.
pub struct Paints<'a> {
    pub ui: &'a Canvas,
    /// The accent as the renderer's colour.
    pub accent: [f32; 4],
    /// A list row's colour: its text colour row, and a hex colour to mark
    /// the row with when it is not one of the font's.
    pub row: &'a RowPaint,
    /// A list's scroll.
    pub scroll: f32,
    /// The caret shows (a focused field, on the blink).
    pub caret: bool,
}

fn outline(ui: &Canvas, r: &mut Renderer, (x, y, w, h): (f32, f32, f32, f32), c: [f32; 4]) {
    ui.rect(r, x, y, w, 1.0, c);
    ui.rect(r, x, y + h - 1.0, w, 1.0, c);
    ui.rect(r, x, y, 1.0, h, c);
    ui.rect(r, x + w - 1.0, y, 1.0, h, c);
}

fn faded(c: [f32; 4], a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], c[3] * a]
}

/// As much of `text` as fits `w` units at the font's width, from its end
/// when `tail`.
fn fit(text: &str, w: f32, glyph: f32, tail: bool) -> String {
    let n = (w / glyph).floor().max(0.0) as usize;
    let count = text.chars().count();
    if count <= n {
        text.to_string()
    } else if tail {
        text.chars().skip(count - n).collect()
    } else {
        text.chars().take(n).collect()
    }
}

/// Draws `w` with the pack's `alpha`. The client's own marks (a focused
/// field's outline and the pack's name) are drawn by [`focus_mark`], which
/// takes no style.
pub fn draw(r: &mut Renderer, w: &Widget, style: Option<&Style>, p: &Paints<'_>) {
    let ui = p.ui;
    let glyph = super::packs::GLYPH_WIDTH;
    let alpha = style.and_then(|s| s.alpha).unwrap_or(1.0) as f32;
    r.set_look(Some(QuadLook {
        alpha,
        ..QuadLook::IDENTITY
    }));
    let b = bounds(w);
    let (x, y, ww, h) = b;
    let accent = p.accent;
    match &w.kind {
        Kind::Window {
            title,
            closable,
            collapsible,
            collapsed,
            ..
        } => {
            let bar = (widgets::TITLE_BAR + widgets::FRAME) as f32;
            ui.panel(r, x, y, ww, h);
            ui.rect(r, x, y, ww, bar, faded(accent, 0.45));
            let mut right = x + ww - widgets::FRAME as f32;
            if *closable {
                right -= BOX;
                ui.text(r, right + 2.0, y + 4.0, color::WHITE, "x");
            }
            if *collapsible {
                right -= BOX;
                let mark = if *collapsed { "+" } else { "-" };
                ui.text(r, right + 2.0, y + 4.0, color::WHITE, mark);
            }
            if let Some(t) = title {
                let room = right - x - 2.0 * widgets::FRAME as f32;
                ui.text(
                    r,
                    x + widgets::FRAME as f32,
                    y + 4.0,
                    color::WHITE,
                    &fit(t, room, glyph, false),
                );
            }
        }
        Kind::Toggle { label, on, .. } => {
            let sw = widgets::SWITCH as f32 - 4.0;
            ui.rect(r, x, y + 2.0, sw, 12.0, DARK);
            outline(ui, r, (x, y + 2.0, sw, 12.0), accent);
            let knob = if *on { x + sw - 10.0 } else { x + 2.0 };
            if *on {
                ui.rect(r, x + 1.0, y + 3.0, sw - 2.0, 10.0, faded(accent, 0.5));
            }
            ui.rect(r, knob, y + 4.0, 8.0, 8.0, if *on { accent } else { TRACK });
            ui.text(r, x + widgets::SWITCH as f32, y + 2.0, color::WHITE, label);
        }
        Kind::Slider {
            value, min, max, ..
        } => {
            let t = ((value - min) / (max - min)).clamp(0.0, 1.0) as f32;
            let hx = x + t * (ww - HANDLE).max(0.0);
            ui.rect(r, x, y + 7.0, ww, 2.0, TRACK);
            ui.rect(r, x, y + 7.0, hx - x + HANDLE / 2.0, 2.0, accent);
            ui.rect(r, hx, y + 2.0, HANDLE, 12.0, accent);
        }
        Kind::Input {
            text,
            placeholder,
            focused,
            ..
        } => {
            ui.rect(r, x, y, ww, h, DARK);
            outline(ui, r, b, faded(accent, 0.8));
            let room = ww - 6.0 - glyph;
            if text.is_empty() {
                if let Some(ph) = placeholder
                    && !*focused
                {
                    ui.text(
                        r,
                        x + 3.0,
                        y + 4.0,
                        color::BLUE,
                        &fit(ph, room, glyph, false),
                    );
                }
            } else {
                ui.text(
                    r,
                    x + 3.0,
                    y + 4.0,
                    color::WHITE,
                    &fit(text, room, glyph, true),
                );
            }
            if *focused && p.caret {
                let shown = fit(text, room, glyph, true).chars().count() as f32;
                ui.rect(r, x + 3.0 + shown * glyph, y + 4.0, 1.0, 12.0, OUTLINE);
            }
        }
        Kind::List { rows, selected, .. } => {
            ui.panel(r, x, y, ww, h);
            let first = (p.scroll / ROW_H).floor().max(0.0) as usize;
            let room = ww - 6.0;
            for (k, row) in rows.iter().enumerate().skip(first) {
                let ry = y + 2.0 + k as f32 * ROW_H - p.scroll;
                if ry + ROW_H > y + h {
                    break;
                }
                if *selected == Some(k + 1) {
                    ui.rect(r, x + 1.0, ry, ww - 2.0, ROW_H, faded(accent, 0.45));
                }
                let (font_row, mark) = (p.row)(row);
                let mut tx = x + 3.0;
                if let Some(c) = mark {
                    ui.rect(r, tx, ry + 2.0, 2.0, 10.0, c);
                    tx += 4.0;
                }
                if row.icon.is_some() {
                    // The icon is drawn by the caller, which holds the
                    // pack's images.
                    tx += 12.0;
                }
                ui.text(
                    r,
                    tx,
                    ry + 1.0,
                    font_row,
                    &fit(&row.text, room - (tx - x), glyph, false),
                );
            }
        }
    }
    r.set_look(None);
}

/// Where a list draws row `k` (0 first)'s icon, if the row is in view.
pub fn icon_at(w: &Widget, k: usize, scroll: f32) -> Option<(f32, f32)> {
    let Kind::List { rows, .. } = &w.kind else {
        return None;
    };
    let (x, y, _, h) = bounds(w);
    let ry = y + 2.0 + k as f32 * ROW_H - scroll;
    if k >= rows.len() || ry < y || ry + ROW_H > y + h {
        return None;
    }
    let mark = !matches!(rows[k].color, Paint::Name(_));
    Some((x + 3.0 + if mark { 4.0 } else { 0.0 }, ry + 1.0))
}

/// The client's mark on a focused field: an outline and the pack's name,
/// whatever the widget's style.
pub fn focus_mark(ui: &Canvas, r: &mut Renderer, w: &Widget, pack: &str) {
    let (x, y, ww, h) = bounds(w);
    r.set_look(None);
    outline(ui, r, (x - 2.0, y - 2.0, ww + 4.0, h + 4.0), OUTLINE);
    let label = fit(
        pack,
        32.0 * super::packs::GLYPH_WIDTH,
        super::packs::GLYPH_WIDTH,
        false,
    );
    let lw = label.chars().count() as f32 * super::packs::GLYPH_WIDTH + 4.0;
    let ly = if y >= 16.0 { y - 16.0 } else { y + h + 3.0 };
    ui.rect(r, x - 2.0, ly, lw, 13.0, DARK);
    ui.text(r, x, ly, color::YELLOW, &label);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(kind: Kind) -> Widget {
        Widget {
            id: "w".into(),
            kind,
            accent: None,
            clickable: true,
        }
    }

    #[test]
    fn a_window_has_a_title_bar_a_close_box_and_a_body() {
        let w = widget(Kind::Window {
            x: 10.0,
            y: 20.0,
            w: 200.0,
            h: 100.0,
            title: None,
            draggable: true,
            closable: true,
            collapsible: true,
            collapsed: false,
        });
        assert_eq!(hit(&w, 20.0, 25.0, 0.0), Some(Part::Title));
        assert_eq!(hit(&w, 200.0, 25.0, 0.0), Some(Part::Close));
        assert_eq!(hit(&w, 50.0, 80.0, 0.0), Some(Part::Body));
        assert_eq!(hit(&w, 5.0, 25.0, 0.0), None);
    }

    #[test]
    fn a_list_row_is_found_under_its_scroll() {
        let rows = (0..20)
            .map(|i| Row {
                text: format!("r{i}"),
                color: Paint::Name(oss_sandbox::Color::White),
                icon: None,
            })
            .collect();
        let w = widget(Kind::List {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 50.0,
            rows,
            selected: None,
        });
        assert_eq!(hit(&w, 10.0, 3.0, 0.0), Some(Part::Row(1)));
        assert_eq!(hit(&w, 10.0, 3.0, ROW_H * 2.0), Some(Part::Row(3)));
        assert_eq!(max_scroll(&w), 20.0 * ROW_H + 4.0 - 50.0);
    }

    #[test]
    fn a_slider_maps_its_track_to_its_range() {
        let w = widget(Kind::Slider {
            x: 0.0,
            y: 0.0,
            w: 106.0,
            value: 0.0,
            min: 10.0,
            max: 30.0,
            step: 0.0,
        });
        assert_eq!(slider_value(&w, 3.0), Some(10.0));
        assert_eq!(slider_value(&w, 53.0), Some(20.0));
        assert_eq!(slider_value(&w, 500.0), Some(30.0));
    }
}
