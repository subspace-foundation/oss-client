//! Runs the vendored pack-format conformance vectors (`tests/vectors/pack-format`,
//! see its README for their source) against `oss_session::pack`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use oss_session::pack::{self, Manifest, PackError};
use serde_json::{Value, json};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/pack-format")
}

fn cases(file: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(dir().join(file)).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    v["cases"].as_array().unwrap().clone()
}

fn opt(s: &Option<String>) -> Value {
    s.as_ref().map_or(Value::Null, |s| json!(s))
}

fn manifest_json(m: &Manifest) -> Value {
    json!({
        "pack_id": m.pack_id,
        "version": m.version,
        "api_version": m.api_version,
        "name": m.name,
        "description": m.description,
        "authors": m.authors,
        "license": opt(&m.license),
        "homepage": opt(&m.homepage),
        "entry": opt(&m.entry),
        "min_ext_protocol": m.min_ext_protocol,
        "requires": m.requires,
        "conflicts": m.conflicts,
        "cosmetic": m.cosmetic,
        "files": m.files.as_ref().map_or(Value::Null, |f| json!(f)),
    })
}

fn invalid(e: &PackError) -> Value {
    json!({ "valid": false, "code": e.code, "where": opt(&e.at), "message": e.message })
}

fn level(input: &Value, key: &str) -> u8 {
    input[key].as_u64().map_or(1, |n| n as u8)
}

#[test]
fn manifest_vectors() {
    for c in cases("manifest.json") {
        let input = &c["input"];
        let got = match pack::validate_manifest(
            input["manifest_toml"].as_str().unwrap(),
            level(input, "api_version"),
            level(input, "ext_protocol"),
        ) {
            Ok(m) => json!({ "valid": true, "manifest": manifest_json(&m) }),
            Err(e) => invalid(&e),
        };
        assert_eq!(got, c["expect"]["ok"], "{}", c["id"]);
    }
}

#[test]
fn archive_vectors() {
    for c in cases("archive.json") {
        let input = &c["input"];
        let name = input["archive_file"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap();
        let bytes = std::fs::read(dir().join("fixtures").join(name)).unwrap();
        let got = match pack::validate_archive(
            &bytes,
            level(input, "api_version"),
            level(input, "ext_protocol"),
        ) {
            Ok(p) => json!({
                "valid": true,
                "archive_sha256_hex": pack::hex(&p.archive_sha256.unwrap()),
                "content_hash_hex": pack::hex(&p.content_hash),
                "entry": opt(&p.entry),
                "manifest": manifest_json(&p.manifest),
            }),
            Err(e) => invalid(&e),
        };
        assert_eq!(got, c["expect"]["ok"], "{}", c["id"]);
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn content_hash_vectors() {
    for c in cases("content-hash.json") {
        let files: BTreeMap<String, Vec<u8>> = c["input"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["path"].as_str().unwrap().to_string(),
                    unhex(f["data_hex"].as_str().unwrap()),
                )
            })
            .collect();
        let (hash, listing) = pack::content_hash(&files);
        let hashes: BTreeMap<&String, String> = files
            .iter()
            .map(|(p, d)| (p, pack::hex(&pack::sha256(d))))
            .collect();
        let got = json!({
            "files": hashes,
            "listing": listing,
            "content_hash_hex": pack::hex(&hash),
        });
        assert_eq!(got, c["expect"]["ok"], "{}", c["id"]);
    }
}

/// A JSON value as TOML, for `load_layouts`' input: objects become inline
/// tables, so a list of them is `layout = [{ .. }]`.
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
        Value::Null => panic!("no null inside a layout value"),
    }
}

fn layouts_json(layouts: &[pack::Layout], problem: &Option<PackError>) -> Value {
    json!({
        "layouts": layouts.iter().map(|l| json!({
            "id": l.id, "name": l.name, "description": l.description,
        })).collect::<Vec<_>>(),
        "problem": problem.as_ref().map(|p| json!({
            "code": p.code, "where": opt(&p.at), "message": p.message,
        })),
    })
}

#[test]
fn layouts_vectors() {
    let all = cases("layouts.json");
    assert!(all.len() >= 24, "{} cases", all.len());
    for c in all {
        assert_eq!(c["op"], "load_layouts", "{}", c["id"]);
        let v = &c["input"]["layout"];
        let text = if v.is_null() {
            String::new()
        } else {
            format!("layout = {}\n", toml_of(v))
        };
        let doc: toml_edit::DocumentMut = text.parse().unwrap();
        let (layouts, problem) = pack::load_layouts(doc.get("layout"));
        assert_eq!(
            layouts_json(&layouts, &problem),
            c["expect"]["ok"],
            "{}",
            c["id"]
        );
    }
}

/// `[[layout]]` written as an array of tables, the usual form, reads the same;
/// and a bad one leaves the manifest valid, offering no layouts.
#[test]
fn manifest_layouts_never_make_a_pack_invalid() {
    let base = "pack_id = \"example.hud\"\nversion = \"1.0.0\"\napi_version = 1\nname = \"Hud\"\ndescription = \"A HUD.\"\n";
    let good = format!(
        "{base}\n[[layout]]\nid = \"classic\"\nname = \"Classic\"\ndescription = \"Score at the top.\"\n\n[[layout]]\nid = \"big-score\"\nname = \"Big score\"\ndescription = \"The score large.\"\n"
    );
    let m = pack::validate_manifest(&good, 1, 1).unwrap();
    let ids: Vec<&str> = m.layouts.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["classic", "big-score"]);
    assert_eq!(m.layout_problem, None);

    let bad =
        format!("{base}\n[[layout]]\nid = \"Classic\"\nname = \"Classic\"\ndescription = \"x\"\n");
    let m = pack::validate_manifest(&bad, 1, 1).unwrap();
    assert!(m.layouts.is_empty());
    let p = m.layout_problem.unwrap();
    assert_eq!(
        (p.code, p.at.as_deref()),
        ("layout_id", Some("layout.1.id"))
    );

    let none = pack::validate_manifest(base, 1, 1).unwrap();
    assert!(none.layouts.is_empty() && none.layout_problem.is_none());
}
