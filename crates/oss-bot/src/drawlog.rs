//! `--draw-log <file>`: what a bot's packs draw, and the settings the zone
//! gives them, one JSON object a line, so a test can check what a HUD shows.
//!
//! A drawing is written when a layer's drawing changes (as [`Out::Drew`]
//! reports it):
//!
//! ```text
//! {"t_ms":1765400000123,"bot":"oss-bot","pack":"foundation.ctf-hud","layer":"hud","ops":[{"kind":"text","x":12,"y":40,"text":"big-score","color":"yellow"}]}
//! ```
//!
//! Each op has its `kind` (`panel`, `text`, `button`, `image`, `rect`,
//! `line`, or a widget's: `window`, `toggle`, `slider`, `input`, `list`) and
//! the options the pack gave; one it left out is left out of the line too.
//! A pack's settings are written each time they arrive, with their values:
//!
//! ```text
//! {"t_ms":1765400000100,"bot":"oss-bot","settings":{"pack_idx":3,"revision":2,"can_configure":false,"entries":{"feature.layout":"big-score"}}}
//! ```
//!
//! A value that is not UTF-8 is written as `{"hex":"…"}`.
//!
//! [`Out::Drew`]: crate::packs::Out::Drew

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use oss_sandbox::client::PackSettings;
use oss_sandbox::widgets::{Kind, Widget};
use oss_sandbox::{DrawOp, Layer};

/// The open log. Bots share one; each line names its bot.
pub struct DrawLog {
    out: File,
    /// The first write that failed, reported by [`DrawLog::finish`].
    failed: Option<io::Error>,
}

impl DrawLog {
    pub fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            out: File::create(path)?,
            failed: None,
        })
    }

    /// Writes one line, whole, so a test reading the file while the bot
    /// runs sees no half line. A failed write is kept for
    /// [`DrawLog::finish`]; the bot goes on.
    pub fn line(&mut self, line: &str) {
        if self.failed.is_some() {
            return;
        }
        let mut buf = String::with_capacity(line.len() + 1);
        buf.push_str(line);
        buf.push('\n');
        if let Err(e) = self.out.write_all(buf.as_bytes()) {
            self.failed = Some(e);
        }
    }

    /// The first write that failed, if one did.
    pub fn finish(self) -> io::Result<()> {
        match self.failed {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

/// The line for a drawing `pack` drew on `layer` at `t_ms` (wall clock, ms).
pub fn drawing_line(t_ms: u64, bot: &str, pack: &str, layer: Layer, ops: &[DrawOp]) -> String {
    let ops: Vec<String> = ops.iter().map(op_json).collect();
    format!(
        "{{\"t_ms\":{t_ms},\"bot\":{},\"pack\":{},\"layer\":\"{}\",\"ops\":[{}]}}",
        string(bot),
        string(pack),
        layer.name(),
        ops.join(",")
    )
}

/// The line for the settings that arrived for `pack_idx`, values and all.
pub fn settings_line(t_ms: u64, bot: &str, pack_idx: u16, settings: &PackSettings) -> String {
    let entries: Vec<String> = settings
        .entries
        .iter()
        .map(|(k, v)| format!("{}:{}", string(k), bytes(v)))
        .collect();
    format!(
        "{{\"t_ms\":{t_ms},\"bot\":{},\"settings\":{{\"pack_idx\":{pack_idx},\"revision\":{},\"can_configure\":{},\"entries\":{{{}}}}}}}",
        string(bot),
        settings.revision,
        settings.can_configure,
        entries.join(",")
    )
}

/// An object's fields, in the order given; `None` ones are left out.
struct Obj(Vec<String>);

impl Obj {
    fn new(kind: &str) -> Self {
        Self(vec![format!("\"kind\":{}", string(kind))])
    }
    fn num(mut self, k: &str, v: f64) -> Self {
        self.0.push(format!("\"{k}\":{}", number(v)));
        self
    }
    fn opt_num(self, k: &str, v: Option<f64>) -> Self {
        match v {
            Some(v) => self.num(k, v),
            None => self,
        }
    }
    fn str(mut self, k: &str, v: &str) -> Self {
        self.0.push(format!("\"{k}\":{}", string(v)));
        self
    }
    fn opt_str(self, k: &str, v: Option<&str>) -> Self {
        match v {
            Some(v) => self.str(k, v),
            None => self,
        }
    }
    fn bool(mut self, k: &str, v: bool) -> Self {
        self.0.push(format!("\"{k}\":{v}"));
        self
    }
    fn raw(mut self, k: &str, v: String) -> Self {
        self.0.push(format!("\"{k}\":{v}"));
        self
    }
    fn done(self) -> String {
        format!("{{{}}}", self.0.join(","))
    }
}

fn op_json(op: &DrawOp) -> String {
    match op {
        DrawOp::Panel { x, y, w, h, title } => Obj::new("panel")
            .num("x", *x)
            .num("y", *y)
            .num("w", *w)
            .num("h", *h)
            .opt_str("title", title.as_deref()),
        DrawOp::Text {
            x,
            y,
            text,
            color,
            align,
        } => Obj::new("text")
            .num("x", *x)
            .num("y", *y)
            .str("text", text)
            .opt_str("color", color.map(|c| c.name()))
            .opt_str("align", align.map(|a| a.name())),
        DrawOp::Button {
            x,
            y,
            w,
            h,
            label,
            id,
        } => Obj::new("button")
            .num("x", *x)
            .num("y", *y)
            .num("w", *w)
            .num("h", *h)
            .str("label", label)
            .opt_str("id", id.as_deref()),
        DrawOp::Image { asset, x, y, w, h } => Obj::new("image")
            .str("asset", asset)
            .num("x", *x)
            .num("y", *y)
            .opt_num("w", *w)
            .opt_num("h", *h),
        DrawOp::Rect {
            x,
            y,
            w,
            h,
            color,
            fill,
        } => {
            let o = Obj::new("rect")
                .num("x", *x)
                .num("y", *y)
                .num("w", *w)
                .num("h", *h)
                .opt_str("color", color.map(|c| c.name()));
            match fill {
                Some(f) => o.bool("fill", *f),
                None => o,
            }
        }
        DrawOp::Line {
            x1,
            y1,
            x2,
            y2,
            color,
        } => Obj::new("line")
            .num("x1", *x1)
            .num("y1", *y1)
            .num("x2", *x2)
            .num("y2", *y2)
            .opt_str("color", color.map(|c| c.name())),
        DrawOp::Widget(w) => widget(w),
    }
    .done()
}

fn widget(w: &Widget) -> Obj {
    let o = Obj::new(w.kind.op()).str("id", &w.id);
    let o = match w.accent {
        Some(p) => o.str("color", &p.text()),
        None => o,
    };
    match &w.kind {
        Kind::Window {
            x, y, w, h, title, ..
        } => o
            .num("x", *x)
            .num("y", *y)
            .num("w", *w)
            .num("h", *h)
            .opt_str("title", title.as_deref()),
        Kind::Toggle { x, y, w, label, on } => o
            .num("x", *x)
            .num("y", *y)
            .num("w", *w)
            .str("text", label)
            .bool("on", *on),
        Kind::Slider {
            x,
            y,
            w,
            value,
            min,
            max,
            ..
        } => o
            .num("x", *x)
            .num("y", *y)
            .num("w", *w)
            .num("value", *value)
            .num("min", *min)
            .num("max", *max),
        Kind::Input { x, y, w, text, .. } => {
            o.num("x", *x).num("y", *y).num("w", *w).str("text", text)
        }
        Kind::List {
            x,
            y,
            w,
            h,
            rows,
            selected,
        } => {
            let rows: Vec<String> = rows
                .iter()
                .map(|r| {
                    Obj(Vec::new())
                        .str("text", &r.text)
                        .str("color", &r.color.text())
                        .opt_str("icon", r.icon.as_deref())
                        .done()
                })
                .collect();
            let o = o
                .num("x", *x)
                .num("y", *y)
                .num("w", *w)
                .num("h", *h)
                .raw("rows", format!("[{}]", rows.join(",")));
            o.opt_num("selected", selected.map(|s| s as f64))
        }
    }
}

/// A number as JSON has it: whole ones without a fraction, and `null` for
/// what JSON cannot hold.
fn number(v: f64) -> String {
    if !v.is_finite() {
        "null".into()
    } else if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// A settings value: a string when it is UTF-8, else `{"hex":"…"}`.
fn bytes(v: &[u8]) -> String {
    match std::str::from_utf8(v) {
        Ok(s) => string(s),
        Err(_) => {
            let hex: String = v.iter().map(|b| format!("{b:02x}")).collect();
            format!("{{\"hex\":\"{hex}\"}}")
        }
    }
}

/// A JSON string.
fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packs::{BotPacks, Out};
    use oss_sandbox::Color;
    use std::collections::BTreeMap;

    fn layout_pack() -> oss_session::pack::Pack {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        let src = "function on_draw_hud(ui)\n\
             local s = oss.settings()\n\
             ui.text(10, 20, (s and s['feature.layout']) or 'none', {color = 'yellow'})\n\
             end";
        pack.manifest.pack_id = "test.hud".into();
        pack.files = BTreeMap::from([("scripts/main.lua".to_string(), src.as_bytes().to_vec())]);
        pack.entry = Some("scripts/main.lua".into());
        pack
    }

    fn settings(layout: &str) -> PackSettings {
        PackSettings {
            revision: 2,
            entries: BTreeMap::from([("feature.layout".to_string(), layout.as_bytes().to_vec())]),
            can_configure: false,
        }
    }

    /// The lines a draw writes, as `--draw-log` would.
    fn drawn(packs: &mut BotPacks) -> Vec<String> {
        packs
            .draw()
            .into_iter()
            .filter_map(|o| match o {
                Out::Drew { pack, layer, ops } => Some(drawing_line(1, "bot", &pack, layer, &ops)),
                _ => None,
            })
            .filter(|l| l.contains("\"layer\":\"hud\""))
            .collect()
    }

    /// oss-client#364: a pack that draws `settings()["feature.layout"]` puts
    /// that text in the log, and a new layout is a new line.
    #[test]
    fn the_log_shows_the_layout_a_pack_draws() {
        let mut packs = BotPacks::default();
        packs.start(&layout_pack(), 3);
        assert_eq!(
            drawn(&mut packs),
            [
                r#"{"t_ms":1,"bot":"bot","pack":"test.hud","layer":"hud","ops":[{"kind":"text","x":10,"y":20,"text":"none","color":"yellow"}]}"#
            ]
        );
        packs.settings(Some(3), Some(settings("big-score")));
        let lines = drawn(&mut packs);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains(r#""text":"big-score""#), "{}", lines[0]);
        assert!(drawn(&mut packs).is_empty(), "unchanged: no line");
        packs.settings(Some(3), Some(settings("classic")));
        assert!(drawn(&mut packs)[0].contains(r#""text":"classic""#));
    }

    #[test]
    fn a_settings_line_has_the_values() {
        let mut s = settings("big-score");
        s.entries.insert("raw".into(), vec![0xff, 0x00]);
        assert_eq!(
            settings_line(5, "b\"1", 3, &s),
            r#"{"t_ms":5,"bot":"b\"1","settings":{"pack_idx":3,"revision":2,"can_configure":false,"entries":{"feature.layout":"big-score","raw":{"hex":"ff00"}}}}"#
        );
    }

    #[test]
    fn ops_leave_out_what_the_pack_did_not_give() {
        let ops = [
            DrawOp::Rect {
                x: 1.5,
                y: 2.0,
                w: 3.0,
                h: 4.0,
                color: Some(Color::Red),
                fill: Some(true),
            },
            DrawOp::Line {
                x1: 0.0,
                y1: 0.0,
                x2: 1.0,
                y2: 1.0,
                color: None,
            },
            DrawOp::Image {
                asset: "a.png".into(),
                x: 0.0,
                y: 0.0,
                w: None,
                h: None,
            },
        ];
        assert_eq!(
            drawing_line(0, "b", "p", Layer::World, &ops),
            r#"{"t_ms":0,"bot":"b","pack":"p","layer":"world","ops":[{"kind":"rect","x":1.5,"y":2,"w":3,"h":4,"color":"red","fill":true},{"kind":"line","x1":0,"y1":0,"x2":1,"y2":1},{"kind":"image","asset":"a.png","x":0,"y":0}]}"#
        );
    }

    #[test]
    fn strings_and_numbers_are_json() {
        assert_eq!(string("a\n\t\u{1}é"), r#""a\n\t\u0001é""#);
        assert_eq!(number(f64::NAN), "null");
        assert_eq!(number(-3.0), "-3");
        assert_eq!(number(0.25), "0.25");
    }
}
