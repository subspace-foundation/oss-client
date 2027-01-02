//! Runs the vendored pack-format conformance vectors (`tests/vectors/pack-format`,
//! see its README for their source) against `oss_session::pack`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use oss_session::look::{self, Kind, Look, Setting, Value as LookValue};
use oss_session::pack::{self, Manifest, PackError};
use oss_session::pack_signature;
use oss_session::stock_sheets::{self, Choice, StockSheetsDecl};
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
        "hud_style": m.hud_style,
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

// ---- look (pack-format 0.5.0) ----

/// Every number as a float, so `2` and `2.0` compare equal: the vectors
/// write a number's whole values either way.
fn floats(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64().unwrap()),
        Value::Array(a) => Value::Array(a.iter().map(floats).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), floats(v))).collect()),
        _ => v.clone(),
    }
}

fn value_json(v: &LookValue) -> Value {
    match v {
        LookValue::Color(s) | LookValue::Text(s) | LookValue::Id(s) => json!(s),
        LookValue::Int(i) | LookValue::Volume(i) => json!(i),
        LookValue::Number(x) | LookValue::Scale(x) => json!(x),
        LookValue::Bool(b) => json!(b),
        LookValue::Anchor(a) => json!({ "anchor": a.anchor, "dx": a.dx, "dy": a.dy }),
        LookValue::Teams(v) => Value::Array(v.iter().map(value_json).collect()),
    }
}

fn setting_json(s: &Setting) -> Value {
    let mut o = json!({
        "key": s.key,
        "type": s.kind.name(),
        "name": s.name,
        "group": opt(&s.group),
        "help": opt(&s.help),
        "player": s.player,
        "per_team": s.per_team,
        "default": value_json(&s.default),
        "show_if": s.show_if.as_ref().map(|i| json!({ "key": i.key, "equals": value_json(&i.equals) })),
    });
    let range = match &s.kind {
        Kind::Color { palette } => json!({ "palette": palette }),
        Kind::Text { max, tokens } => json!({ "max": max, "tokens": tokens }),
        Kind::Int {
            min,
            max,
            step,
            unit,
        } => {
            json!({ "min": min, "max": max, "step": step, "unit": unit })
        }
        Kind::Number {
            min,
            max,
            step,
            unit,
        } => {
            json!({ "min": min, "max": max, "step": step, "unit": unit })
        }
        Kind::Choice { choices } => json!({
            "choices": choices.iter().map(|c| json!({ "id": c.id, "name": c.name })).collect::<Vec<_>>(),
        }),
        Kind::Variant { from } => json!({ "from": from }),
        Kind::Scale { min, max } => json!({ "min": min, "max": max }),
        Kind::Bool | Kind::Anchor | Kind::Volume => json!({}),
    };
    for (k, v) in range.as_object().unwrap() {
        o[k] = v.clone();
    }
    o
}

fn look_json(l: &Look) -> Value {
    json!({
        "variants": l.variants.iter().map(|v| json!({
            "set": v.set, "id": v.id, "name": v.name, "description": opt(&v.description),
            "dir": v.dir, "preview": opt(&v.preview),
        })).collect::<Vec<_>>(),
        "settings": l.settings.iter().map(setting_json).collect::<Vec<_>>(),
        "problems": l.problems.iter().map(|p| json!({
            "code": p.code, "where": opt(&p.at), "message": p.message,
        })).collect::<Vec<_>>(),
    })
}

/// The manifest text of `variant` and `setting` values as JSON, leaving out
/// null fields (absent in a manifest).
fn look_toml(variant: &Value, setting: &Value) -> String {
    fn strip(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(_, v)| !v.is_null())
                    .map(|(k, v)| (k.clone(), strip(v)))
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(strip).collect()),
            _ => v.clone(),
        }
    }
    let mut text = String::new();
    for (k, v) in [("variant", variant), ("setting", setting)] {
        if !v.is_null() {
            text += &format!("{k} = {}\n", toml_of(&strip(v)));
        }
    }
    text
}

fn load(variant: &Value, setting: &Value, files: &[&str]) -> Look {
    let doc: toml_edit::DocumentMut = look_toml(variant, setting).parse().unwrap();
    look::load_look(doc.get("variant"), doc.get("setting"), files)
}

#[test]
fn look_vectors() {
    let all = cases("look.json");
    assert!(all.len() >= 88, "{} cases", all.len());
    for c in all {
        assert_eq!(c["op"], "load_look", "{}", c["id"]);
        let input = &c["input"];
        let files: Vec<&str> = input["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap())
            .collect();
        let l = load(&input["variant"], &input["setting"], &files);
        assert_eq!(
            floats(&look_json(&l)),
            floats(&c["expect"]["ok"]),
            "{}",
            c["id"]
        );
    }
}

#[test]
fn look_value_vectors() {
    let all = cases("look-values.json");
    assert!(all.len() >= 39, "{} cases", all.len());
    for c in all {
        assert_eq!(c["op"], "read_look_value", "{}", c["id"]);
        let input = &c["input"];
        // The setting and variants as `load_look` gives them, loaded again
        // from a manifest, with a file in each variant's folder.
        let variants = &input["variants"];
        let mut files: Vec<String> = Vec::new();
        for v in variants.as_array().unwrap() {
            files.push(format!("{}/a.png", v["dir"].as_str().unwrap()));
            if let Some(p) = v["preview"].as_str() {
                files.push(p.to_string());
            }
        }
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let variant = if variants.as_array().unwrap().is_empty() {
            Value::Null
        } else {
            variants.clone()
        };
        let l = load(&variant, &json!([input["setting"]]), &files);
        assert!(l.problems.is_empty(), "{}: {:?}", c["id"], l.problems);
        let got = look::read_value(&l.settings[0], &l.variants, input["text"].as_str().unwrap());
        assert_eq!(
            floats(&json!({ "value": got.as_ref().map(value_json) })),
            floats(&c["expect"]["ok"]),
            "{}",
            c["id"]
        );
    }
}

/// A pack's `stock_sheets` as the vectors give it, in JSON.
fn stock_decl(v: &Value) -> StockSheetsDecl {
    match v {
        Value::Null => StockSheetsDecl::Absent,
        Value::Object(o) => StockSheetsDecl::Table(
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string)))
                .collect(),
        ),
        _ => StockSheetsDecl::NotTable,
    }
}

/// One vector pack: its source, table and image sizes.
struct VectorPack {
    source: String,
    decl: StockSheetsDecl,
    images: BTreeMap<String, Option<(u32, u32)>>,
}

impl VectorPack {
    fn from_json(v: &Value) -> VectorPack {
        let images = v["images"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(p, s)| {
                        let size = s.as_object().map(|s| {
                            (
                                s["width"].as_u64().unwrap() as u32,
                                s["height"].as_u64().unwrap() as u32,
                            )
                        });
                        (p.clone(), size)
                    })
                    .collect()
            })
            .unwrap_or_default();
        VectorPack {
            source: v["source"].as_str().unwrap().to_string(),
            decl: stock_decl(&v["stock_sheets"]),
            images,
        }
    }

    fn source(&self) -> stock_sheets::Source<'_> {
        stock_sheets::Source {
            source: &self.source,
            decl: &self.decl,
            images: &self.images,
        }
    }
}

fn choice_json(c: &Choice) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert("from".into(), json!(c.from.name()));
    m.insert("source".into(), opt(&c.source));
    m.insert("path".into(), opt(&c.path));
    m
}

fn fixture(archive_file: &Value) -> Vec<u8> {
    let name = archive_file.as_str().unwrap().rsplit('/').next().unwrap();
    std::fs::read(dir().join("fixtures").join(name)).unwrap()
}

fn keys(v: &Value) -> Vec<[u8; 32]> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|k| pack_signature::parse_key(k.as_str().unwrap()).unwrap())
        .collect()
}

#[test]
fn signature_vectors() {
    let all = cases("signature.json");
    assert_eq!(all.len(), 17);
    for c in all {
        assert_eq!(c["op"], "verify_pack_signature", "{}", c["id"]);
        let input = &c["input"];
        let sha = pack::sha256(&fixture(&input["archive_file"]));
        let text = input["signature"].as_str().unwrap();
        let got = match pack_signature::verify_file(&sha, text.as_bytes(), &keys(&input["keys"])) {
            Ok(key) => json!({ "valid": true, "key": pack::hex(&key) }),
            Err(p) => json!({
                "valid": false,
                "code": p.code,
                "where": null,
                "message": p.message,
            }),
        };
        assert_eq!(got, c["expect"]["ok"], "{}", c["id"]);
    }
}

/// `signed` holds only with every condition the spec sets: a signature that
/// verifies against the client's keys, for bytes the client hashed, whose
/// manifest names the entry's pack and version.
#[test]
fn signed_needs_every_condition() {
    let valid = cases("signature.json")
        .into_iter()
        .find(|c| c["id"] == "valid")
        .unwrap();
    let input = &valid["input"];
    let bytes = fixture(&input["archive_file"]);
    let pack = pack::validate_archive(&bytes, pack::API_VERSION, oss_proto::ext::PROTO).unwrap();
    let (key, sig) =
        pack_signature::parse_file(input["signature"].as_str().unwrap().as_bytes()).unwrap();
    let trusted = keys(&input["keys"]);
    let version: Vec<u16> = pack
        .manifest
        .version
        .split('.')
        .map(|n| n.parse().unwrap())
        .collect();
    let listing = oss_proto::ext::AckPack {
        pack: oss_proto::ext::PackEntry {
            id: pack.manifest.pack_id.clone(),
            version: version.try_into().unwrap(),
            sha256: pack::sha256(&bytes),
        },
        required: false,
        pack_idx: 0,
        signature: Some(oss_proto::ext::PackSignature { key, sig }),
    };
    assert!(pack_signature::signed(&listing, &pack, &trusted));

    let with = |f: &dyn Fn(&mut oss_proto::ext::AckPack)| {
        let mut l = listing.clone();
        f(&mut l);
        pack_signature::signed(&l, &pack, &trusted)
    };
    assert!(!with(&|l| l.signature = None), "unsigned");
    assert!(
        !with(&|l| l.pack.id = "example.other".into()),
        "another pack's name"
    );
    assert!(!with(&|l| l.pack.version[2] += 1), "another version");
    assert!(
        !with(&|l| l.signature.as_mut().unwrap().sig[0] ^= 1),
        "tampered signature"
    );
    assert!(
        !with(&|l| l.pack.sha256[0] ^= 1),
        "a hash the client did not compute"
    );
    assert!(
        !pack_signature::signed(&listing, &pack, &[pack_signature::FOUNDATION_KEY]),
        "a key the client does not trust"
    );
    assert!(
        !pack_signature::signed(&listing, &pack, &[]),
        "no trusted keys"
    );
    let mut loose = pack.clone();
    loose.archive_sha256 = None;
    assert!(
        !pack_signature::signed(&listing, &loose, &trusted),
        "no archive the client hashed"
    );
}

#[test]
fn stock_sheets_vectors() {
    let all = cases("stock-sheets.json");
    assert!(!all.is_empty());
    for c in all {
        assert_eq!(c["op"], "stock_sheets", "{}", c["id"]);
        let input = &c["input"];
        let packs = |key: &str| -> Vec<VectorPack> {
            input[key]
                .as_array()
                .unwrap()
                .iter()
                .map(VectorPack::from_json)
                .collect()
        };
        let zone_files: BTreeSet<String> = input["zone_files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect();
        let zone = packs("zone_packs");
        let personal = packs("personal");
        let style = match input.get("style") {
            Some(v) if !v.is_null() => Some(VectorPack::from_json(v)),
            _ => None,
        };
        let zone_src: Vec<_> = zone.iter().map(VectorPack::source).collect();
        let personal_src: Vec<_> = personal.iter().map(VectorPack::source).collect();
        let style_src = style.as_ref().map(VectorPack::source);
        let r = stock_sheets::resolve(
            &zone_files,
            &zone_src,
            &personal_src,
            style_src.as_ref(),
            |_, _, _| false,
        );
        let sheets: serde_json::Map<String, Value> = r
            .sheets
            .iter()
            .map(|(k, c)| (k.clone(), Value::Object(choice_json(c))))
            .collect();
        let ship_art: serde_json::Map<String, Value> = r
            .ship_art
            .iter()
            .map(|(n, a)| {
                let mut m = choice_json(&a.choice);
                m.insert("sheet".into(), json!(a.sheet));
                (format!("ship{n}"), Value::Object(m))
            })
            .collect();
        let ignored: Vec<Value> = r
            .ignored
            .iter()
            .map(|i| {
                json!({
                    "source": i.source,
                    "sheet": opt(&i.sheet),
                    "code": i.code,
                    "message": i.message,
                })
            })
            .collect();
        let got = json!({ "ok": { "sheets": sheets, "ship_art": ship_art, "ignored": ignored } });
        assert_eq!(got, c["expect"], "{}", c["id"]);
    }
}

/// The spec's `manifest.json` cases `bad-stock-sheets-still-valid` and
/// `stock-sheets-not-a-table-still-valid` (pack-format 0.11.0), which the
/// vendored `manifest.json` predates: a `[stock_sheets]` that breaks every
/// rule, or isn't a table, leaves the manifest valid, and the
/// `stock_sheets` operation reads it.
#[test]
fn manifest_stock_sheets_never_make_a_pack_invalid() {
    let base = "pack_id = \"example.name-glow\"\nversion = \"1.0.0\"\napi_version = 2\nname = \"Name glow\"\ndescription = \"Makes names glow.\"\ncosmetic = true\n\n";
    let bad = format!(
        "{base}[stock_sheets]\nship9 = \"assets/ship9.png\"\nbombs = \"../bombs.jpg\"\nflag = 3\n"
    );
    let m = pack::validate_manifest(&bad, 2, 1).expect("still a valid manifest");
    assert!(matches!(m.stock_sheets, StockSheetsDecl::Table(ref t) if t.len() == 3));
    let not_table = format!("{base}stock_sheets = \"assets/ships.png\"\n");
    let m = pack::validate_manifest(&not_table, 2, 1).expect("still a valid manifest");
    assert_eq!(m.stock_sheets, StockSheetsDecl::NotTable);
}
