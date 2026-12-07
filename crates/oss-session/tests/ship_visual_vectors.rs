//! Runs the vendored ship-visual conformance vectors
//! (`tests/vectors/ship-visual`, see its README for their source):
//! `resolve` against `oss_session::visual`, and `load_sheets` and
//! `choose_sprite` against `oss_session::pack`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use oss_proto::ext::{Frame, Message, Via};
use oss_session::pack::{self, FrameStats, SheetDecl};
use oss_session::visual::ShipVisuals;
use serde_json::{Value, json};

fn cases(file: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/ship-visual")
        .join(file);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v["cases"].as_array().unwrap().clone()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn num(v: &Value) -> u16 {
    v.as_u64().unwrap() as u16
}

#[test]
fn resolve_vectors() {
    let cases = cases("resolve.json");
    assert_eq!(cases.len(), 22);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let input = &c["input"];
        let stock: Vec<u16> = input["stock_radius"]
            .as_array()
            .unwrap()
            .iter()
            .map(num)
            .collect();
        let stock: [u16; 8] = stock.try_into().unwrap();
        let mut s = ShipVisuals::default();
        for ev in input["events"].as_array().unwrap() {
            if let Some(e) = ev.get("enter") {
                s.enter(num(&e["pid"]), num(&e["ship"]) as u8);
            } else if let Some(e) = ev.get("ship_change") {
                s.ship_change(num(&e["pid"]), num(&e["ship"]) as u8);
            } else if let Some(e) = ev.get("leave") {
                s.leave(num(&e["pid"]));
            } else if let Some(h) = ev.get("ship_visual_hex") {
                // As the session does: a frame the decoder refuses, or that
                // isn't a SHIP_VISUAL, changes nothing.
                if let Ok(Frame {
                    message: Message::ShipVisual(v),
                    ..
                }) = Frame::decode(&unhex(h.as_str().unwrap()), Via::DATAGRAM)
                {
                    s.apply(v);
                }
            } else {
                panic!("{id}: unknown event {ev}");
            }
        }
        let got = match s.resolve(num(&input["pid"]), &stock) {
            None => json!({"present": false, "ship": null, "radius": null, "sprite": null}),
            Some(r) => json!({
                "present": true,
                "ship": r.ship,
                "radius": r.radius,
                "sprite": r.sprite.map(|sp| json!({"pack_idx": sp.sheet_pack_idx, "sprite_id": sp.sprite_id})),
            }),
        };
        assert_eq!(got, c["expect"]["ok"], "{id}");
    }
}

#[test]
fn load_sheets_vectors() {
    let cases = cases("sheets.json");
    assert_eq!(cases.len(), 41);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let input = &c["input"];
        let decls: Vec<SheetDecl> = input["sheets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| SheetDecl {
                id: t.get("id").and_then(Value::as_i64),
                asset: t.get("asset").and_then(Value::as_str).map(str::to_string),
                frame_width: t.get("frame_width").and_then(Value::as_i64),
                frame_height: t.get("frame_height").and_then(Value::as_i64),
                has_width: t.get("frame_width").is_some(),
                has_height: t.get("frame_height").is_some(),
                roll_asset: t
                    .get("roll_asset")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                skin_ships: t.get("skin_ships").map(|v| {
                    v.as_array()
                        .and_then(|a| a.iter().map(Value::as_i64).collect())
                }),
                name: t.get("name").map(|v| v.as_str().map(str::to_string)),
            })
            .collect();
        let images: BTreeMap<String, (u32, u32)> = input["images"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    (
                        v["width"].as_u64().unwrap() as u32,
                        v["height"].as_u64().unwrap() as u32,
                    ),
                )
            })
            .collect();
        let stats = |p: &str, _fw: u32, _fh: u32| {
            let v = &input["images"][p];
            Some(FrameStats {
                min_opaque: v.get("min_opaque")?.as_u64()? as u32,
                max_offset: v.get("max_offset")?.as_f64()?,
            })
        };
        let got = pack::load_sheets(&decls, |p| images.get(p).copied(), stats);
        let got = json!({
            "valid": got.valid.iter().map(|s| json!({
                "id": s.id, "frame_width": s.frame_width, "frame_height": s.frame_height,
                "roll": s.roll_asset.is_some(), "skin": s.skin
            })).collect::<Vec<_>>(),
            "invalid": got.invalid,
        });
        assert_eq!(got, c["expect"]["ok"], "{id}");
    }
}

/// A manifest's `[[ship_sheet]]` tables reach `load_sheets` as written, and a
/// bad one leaves the pack valid.
#[test]
fn manifest_sheets_are_read_and_a_bad_one_is_not_fatal() {
    let text = r#"pack_id = "example.hulls"
version = "1.0.0"
api_version = 1
name = "Hulls"
description = "Invented ship sheets."

[[ship_sheet]]
id = 7
asset = "assets/hull.png"
frame_width = 48
frame_height = 48

[[ship_sheet]]
id = "seven"
asset = "assets/hull.png"
"#;
    let m = pack::validate_manifest(text, 1, 1).expect("the pack stays valid");
    assert_eq!(m.ship_sheets.len(), 2);
    let sheets = pack::load_sheets(
        &m.ship_sheets,
        |p| (p == "assets/hull.png").then_some((480, 192)),
        |_, _, _| None,
    );
    assert_eq!(sheets.valid.len(), 1);
    assert_eq!(sheets.valid[0].id, 7);
    assert_eq!(sheets.invalid, [1]);
}

#[test]
fn choose_sprite_vectors() {
    let cases = cases("choose.json");
    assert_eq!(cases.len(), 9);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let input = &c["input"];
        let skin: Option<Vec<u8>> = input["sheet"]["skin"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_u64().unwrap() as u8).collect());
        let sheet = (!input["sheet"].is_null()).then_some(skin.as_deref());
        let draws = pack::draws_sheet(
            input["ship"].as_u64().unwrap() as u8,
            input["radius"].as_i64().unwrap() as i32,
            input["stock_radius"].as_i64().unwrap() as i32,
            sheet,
            input["show_stock"].as_bool().unwrap_or(false),
        );
        let got = json!({"draw": if draws { "sheet" } else { "stock" }});
        assert_eq!(got, c["expect"]["ok"], "{id}");
    }
}

/// A skin sheet's pixel figures are measured on the decoded image: frames
/// with too few opaque pixels, or off centre, break the rules.
#[test]
fn frame_stats_measure_each_frame() {
    // Two 4 x 4 frames side by side: the left one has its top-left 2 x 2
    // opaque, the right one is empty.
    let (w, h) = (8u32, 4u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        rgba[((y * w + x) * 4 + 3) as usize] = 255;
    }
    let s = pack::frame_stats(&rgba, w, h, 4, 4).unwrap();
    assert_eq!(s.min_opaque, 0);
    assert!(s.max_offset.is_infinite());
    let left = pack::frame_stats(&rgba[..], w, h, 8, 4).unwrap();
    assert_eq!(left.min_opaque, 4);
    // Opaque centre (1, 1), frame centre (4, 2).
    assert!((left.max_offset - 10f64.sqrt()).abs() < 1e-9);
    assert_eq!(pack::frame_stats(&rgba, w, h, 3, 4), None);
    // Alpha below 128 is not opaque.
    let mut faint = rgba.clone();
    faint[3] = 127;
    assert_eq!(pack::frame_stats(&faint, w, h, 8, 4).unwrap().min_opaque, 3);
}
