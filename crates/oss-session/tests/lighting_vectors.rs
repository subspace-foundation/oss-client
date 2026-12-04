//! Runs the vendored lighting conformance vectors (`tests/vectors/lighting`,
//! see its README for their source): `parse_look` against
//! `oss_session::lighting::Look::parse` and `load_lighting` against
//! `oss_session::lighting::load_lighting`.

use std::path::PathBuf;

use oss_session::lighting::{Kind, LightingDecl, Look, PackFile, load_lighting};
use serde_json::{Map, Value, json};

fn cases(file: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/lighting")
        .join(file);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v["cases"].as_array().unwrap().clone()
}

/// A number as the vectors write it: whole numbers without a fraction.
fn number(v: f32) -> Value {
    if v.fract() == 0.0 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

fn hex(c: [f32; 3]) -> String {
    c.iter()
        .map(|v| format!("{:02x}", (v * 255.0).round() as u8))
        .collect()
}

#[test]
fn parse_look_vectors() {
    let cases = cases("look.json");
    assert_eq!(cases.len(), 13);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let text = c["input"]["text"].as_str().unwrap();
        let (look, warnings) = Look::parse(text);
        let mut kinds = Map::new();
        for kind in Kind::ALL {
            let k = look.kinds[kind.index()];
            if k.radius.is_none() && k.strength.is_none() && k.color.is_none() && !look.named(kind)
            {
                continue;
            }
            kinds.insert(
                kind.name().to_string(),
                json!({
                    "radius": k.radius.map(number),
                    "strength": k.strength.map(|s| number((s * 100.0).round())),
                    "color": k.color.map(hex),
                }),
            );
        }
        let skipped: Vec<usize> = look.skipped.clone();
        let got = json!({
            "intensity": look.intensity,
            "bloom": look.bloom,
            "background": look.background,
            "kinds": kinds,
            "skipped": skipped,
        });
        assert_eq!(got, c["expect"]["ok"], "{id} (warnings: {warnings:?})");
    }
}

#[test]
fn load_lighting_vectors() {
    let cases = cases("table.json");
    assert_eq!(cases.len(), 10);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let input = &c["input"];
        let decl = match &input["lighting"] {
            Value::Null => None,
            v => {
                let toml = json_table_to_toml(v);
                let doc: toml_edit::DocumentMut = format!("[lighting]\n{toml}").parse().unwrap();
                LightingDecl::from_manifest(doc.as_table())
            }
        };
        let files = input["files"].as_object().unwrap();
        let sheets = input["sheets"].as_object().unwrap();
        let usage = load_lighting(
            decl.as_ref(),
            |p| {
                files
                    .get(p)
                    .map(|f| match (f["width"].as_u64(), f["height"].as_u64()) {
                        (Some(w), Some(h)) => PackFile::Png(w as u32, h as u32),
                        _ => PackFile::Other,
                    })
            },
            |n| {
                sheets.get(n).map(|s| {
                    (
                        s["width"].as_u64().unwrap() as u32,
                        s["height"].as_u64().unwrap() as u32,
                    )
                })
            },
        );
        let got = json!({
            "on": usage.on,
            "look": usage.look,
            "emissive": usage.emissive,
        });
        assert_eq!(got, c["expect"]["ok"], "{id}");
    }
}

/// The body of a `[lighting]` table, as TOML, from its JSON form.
fn json_table_to_toml(v: &Value) -> String {
    let mut out = String::new();
    for (k, v) in v.as_object().unwrap() {
        out += &format!("{k} = {}\n", toml_value(v));
    }
    out
}

fn toml_value(v: &Value) -> String {
    match v {
        Value::String(s) => format!("{s:?}"),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Object(m) => format!(
            "{{ {} }}",
            m.iter()
                .map(|(k, v)| format!("{k} = {}", toml_value(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => panic!("not in these vectors: {other}"),
    }
}
