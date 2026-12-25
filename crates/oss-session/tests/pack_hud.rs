//! A manifest's `[[hud_slot]]` and `[[hud_panel]]` (pack-format 0.13.0,
//! "HUD slots and panels"): the vendored `load_hud` vectors
//! (`tests/vectors/pack-format/hud.json`, see its README for the source),
//! and the manifest around them.

use std::path::PathBuf;

use oss_sandbox::hud_slots::{Anchor, Draw, How, Panel, Place, Slot};
use oss_session::pack::{self, HudDecl, PackError};
use serde_json::{Value, json};

fn cases() -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/pack-format/hud.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(v["spec"], "pack-format");
    v["cases"].as_array().unwrap().clone()
}

/// A JSON value as TOML: objects become inline tables, so a list of them is
/// `hud_slot = [{ .. }]`.
fn toml_of(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let kv: Vec<String> = o
                .iter()
                .map(|(k, v)| format!("{} = {}", serde_json::to_string(k).unwrap(), toml_of(v)))
                .collect();
            format!("{{ {} }}", kv.join(", "))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(toml_of).collect::<Vec<_>>().join(", ")),
        // JSON's string escapes and numbers are TOML's too.
        Value::String(_) | Value::Number(_) | Value::Bool(_) => v.to_string(),
        Value::Null => panic!("no null inside a HUD entry"),
    }
}

fn anchor_name(a: Anchor) -> &'static str {
    ["tl", "tc", "tr", "ml", "mc", "mr", "bl", "bc", "br"][a as usize]
}

fn place_json(p: &Place) -> Value {
    json!({ "anchor": anchor_name(p.anchor), "dx": p.dx, "dy": p.dy })
}

fn slot_json((slot, how): &(Slot, How)) -> Value {
    let mut size = serde_json::Map::new();
    for (k, v) in [
        ("half", how.size.half),
        ("side", how.size.side),
        ("lines", how.size.lines),
        ("width", how.size.width),
    ] {
        if let Some(v) = v {
            size.insert(k.into(), json!(v));
        }
    }
    json!({
        "name": slot.name(),
        "draw": match how.draw { Draw::Classic => "classic", Draw::Own => "own", Draw::Hidden => "hidden" },
        "place": how.place.as_ref().map_or(Value::Null, place_json),
        "size": size,
        "row": how.row,
    })
}

fn panel_json(p: &Panel) -> Value {
    json!({
        "name": p.name, "w": p.w, "h": p.h,
        "min_w": p.min.0, "min_h": p.min.1, "max_w": p.max.0, "max_h": p.max.1,
        "place": place_json(&p.place),
        "frame": if p.boxed { "box" } else { "none" },
    })
}

fn problem_json(e: &PackError) -> Value {
    json!({ "code": e.code, "where": e.at, "message": e.message })
}

fn hud_json(d: &HudDecl) -> Value {
    json!({
        "slots": d.slots.iter().map(slot_json).collect::<Vec<_>>(),
        "panels": d.panels.iter().map(panel_json).collect::<Vec<_>>(),
        "problems": d.problems.iter().map(problem_json).collect::<Vec<_>>(),
    })
}

#[test]
fn load_hud_vectors() {
    let all = cases();
    assert!(all.len() >= 24, "{} cases", all.len());
    for c in all {
        assert_eq!(c["op"], "load_hud", "{}", c["id"]);
        let mut text = String::new();
        for key in ["hud_slot", "hud_panel"] {
            let v = &c["input"][key];
            if !v.is_null() {
                text.push_str(&format!("{key} = {}\n", toml_of(v)));
            }
        }
        let doc: toml_edit::DocumentMut = text.parse().unwrap();
        let d = pack::load_hud(doc.as_table(), "example.hud");
        assert_eq!(hud_json(&d), c["expect"]["ok"], "{}", c["id"]);
        assert!(
            d.panels.iter().all(|p| p.pack == "example.hud"),
            "{}",
            c["id"]
        );
    }
}

const BASE: &str = "pack_id = \"example.hud\"\nversion = \"1.0.0\"\napi_version = 2\nname = \"Hud\"\ndescription = \"A HUD.\"\n";

/// The usual form, `[[hud_slot]]` with `place` written as a table of its
/// own, reads as the inline form does; the manifest's panels are its pack's.
#[test]
fn the_manifest_reads_its_hud_tables() {
    let text = format!(
        "{BASE}\n[[hud_slot]]\nname = \"radar\"\nsize = {{ side = 120 }}\n[hud_slot.place]\nanchor = \"tl\"\ndx = 4\ndy = 40\n\n[[hud_panel]]\nname = \"score\"\nw = 160\nh = 24\nplace = {{ anchor = \"tc\", dy = 32 }}\nframe = \"box\"\n"
    );
    let m = pack::validate_manifest(&text, 2, u8::MAX).expect("a valid manifest");
    assert!(m.hud.problems.is_empty(), "{:?}", m.hud.problems);
    let (slot, how) = m.hud.slots[0];
    assert_eq!(slot, Slot::Radar);
    assert_eq!(
        how.place,
        Some(Place {
            anchor: Anchor::TL,
            dx: 4,
            dy: 40
        })
    );
    assert_eq!(how.size.side, Some(120));
    assert_eq!(m.hud.panels[0].pack, "example.hud");
    assert!(m.hud.panels[0].boxed);
    assert_eq!(m.hud.requests().slots.len(), 1);
}

/// A bad entry, or tables of the wrong type, never make the pack invalid.
#[test]
fn bad_hud_tables_never_make_a_pack_invalid() {
    for extra in [
        "hud_slot = \"radar\"\nhud_panel = 3\n",
        "[[hud_slot]]\nname = \"minimap\"\n",
        "[[hud_panel]]\nname = \"Score\"\nw = 1\nh = 1\n",
    ] {
        let m = pack::validate_manifest(&format!("{BASE}{extra}"), 2, u8::MAX).expect(extra);
        assert!(m.hud.is_empty(), "{extra}");
        assert!(!m.hud.problems.is_empty(), "{extra}");
    }
    let m = pack::validate_manifest(BASE, 2, u8::MAX).unwrap();
    assert_eq!(m.hud, HudDecl::default());
}

/// Each `[[hud_panel]]` is an `oss.hud_panel` call, so its resize range has
/// that call's bounds: a min or max outside 8 to 1000 skips the entry.
#[test]
fn a_panel_resize_range_outside_8_to_1000_skips_the_entry() {
    let panel = |extra: &str| {
        format!(
            "{BASE}[[hud_panel]]\nname = \"score\"\nw = 160\nh = 24\nplace = {{ anchor = \"tc\" }}\n{extra}"
        )
    };
    for (extra, field) in [
        ("min_w = 4\n", "min_w"),
        ("min_h = 0\n", "min_h"),
        ("max_w = 1001\n", "max_w"),
        ("max_h = 5000\n", "max_h"),
    ] {
        let m = pack::validate_manifest(&panel(extra), 2, u8::MAX).expect(extra);
        assert!(m.hud.panels.is_empty(), "{extra}");
        let p = &m.hud.problems[0];
        assert_eq!(p.code, "hud_panel_value", "{extra}");
        assert_eq!(
            p.at.as_deref(),
            Some(&*format!("hud_panel.1.{field}")),
            "{extra}"
        );
    }
    let m = pack::validate_manifest(&panel("min_w = 8\nmax_h = 1000\n"), 2, u8::MAX).unwrap();
    assert_eq!(
        (m.hud.panels[0].min.0, m.hud.panels[0].max.1),
        (8, 1000),
        "the ends"
    );
}
