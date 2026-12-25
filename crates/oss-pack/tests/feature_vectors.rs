//! Runs the vendored feature-bundle conformance vectors
//! (`tests/vectors/feature-bundle`, see its README for their source) against
//! `oss_pack::feature` and `oss_pack::sign`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use oss_pack::feature::{self, Bad, Feature, Limit, Zone};
use oss_pack::sign;
use oss_session::pack;
use serde_json::{Value, json};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/feature-bundle")
}

fn cases(file: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(dir().join(file)).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let cases = v["cases"].as_array().unwrap().clone();
    assert!(!cases.is_empty(), "{file} has no cases");
    cases
}

fn fixture(input: &Value) -> Vec<u8> {
    let name = input["archive_file"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    std::fs::read(dir().join("fixtures").join(name)).unwrap()
}

fn invalid(b: &Bad) -> Value {
    let mut v = json!({ "valid": false, "code": b.code, "where": b.at, "message": b.message });
    if let Some(inner) = b.inner {
        v["inner"] = json!(inner);
    }
    v
}

fn feature_json(f: &Feature) -> Value {
    json!({
        "id": f.id,
        "version": f.version,
        "name": f.name,
        "summary": f.summary,
        "license": f.license,
        "authors": f.authors,
        "homepage": f.homepage,
        "module": f.module,
        "pack": f.pack.as_ref().map(|p| json!({
            "id": p.id, "version": p.version, "sha256": p.sha256, "cosmetic": p.cosmetic,
        })),
        "requires": {
            "server_api": f.requires.server_api,
            "client_api": f.requires.client_api,
            "server": f.requires.server,
            "features": f.requires.features,
        },
        "uses": {
            "ledger": f.uses.ledger.as_ref().map(|l| json!({
                "earn_per_player_hour": l.earn_per_player_hour,
                "spend_per_player_hour": l.spend_per_player_hour,
                "items": l.items,
                "items_per_player_hour": l.items_per_player_hour,
            })),
            "store": f.uses.store,
            "scope": f.uses.scope,
            "banners": f.uses.banners,
        },
        "migrate": f.migrate.iter().map(|(v, e)| (v.clone(), json!({
            "rename": e.rename, "drop": e.drop,
        }))).collect::<serde_json::Map<_, _>>(),
        "owner": f.owner.as_ref().map(|o| json!({
            "settings": o.settings.iter().map(|(k, s)| {
                let mut e = serde_json::Map::new();
                for (m, v) in [("min", s.min), ("max", s.max)] {
                    if let Some(v) = v {
                        e.insert(m.into(), limit_json(v));
                    }
                }
                if let Some(c) = &s.choices {
                    e.insert("choices".into(), json!(c));
                }
                (k.clone(), Value::Object(e))
            }).collect::<serde_json::Map<_, _>>(),
        })),
        "pack_settings": f.pack_settings.iter().map(|(k, c)| {
            let mut e = serde_json::Map::new();
            e.insert("type".into(), json!(c.ty));
            if let Some(from) = &c.from {
                e.insert("from".into(), json!(from));
            }
            if let Some((min, max)) = c.tiles {
                e.insert("min".into(), json!(min));
                e.insert("max".into(), json!(max));
            }
            (k.clone(), Value::Object(e))
        }).collect::<serde_json::Map<_, _>>(),
        "kind": f.kind,
        "graphics_slots": f.graphics_slots.iter().map(|s| json!({
            "id": s.id, "label": s.label, "hint": s.hint, "sheet": s.sheet,
            "object": s.object, "max_width": s.max_width, "max_height": s.max_height,
            "stock": s.stock,
        })).collect::<Vec<_>>(),
    })
}

/// An expectation written before feature-bundle 0.5.0 or 0.9.0, as the page
/// says to compare it: a missing `pack_settings` is `{}`, a missing `layouts`
/// and `banners` `[]`, and a missing `kind` and `npc_pack` `null`.
fn expected(c: &Value) -> Value {
    let mut e = c["expect"]["ok"].clone();
    if let Some(o) = e.as_object_mut()
        && o.contains_key("archive_sha256_hex")
    {
        o.entry("npc_pack").or_insert(Value::Null);
    }
    if let Some(f) = e.get_mut("feature").and_then(Value::as_object_mut) {
        f.entry("pack_settings").or_insert(json!({}));
        f.entry("kind").or_insert(Value::Null);
        f.entry("graphics_slots").or_insert(json!([]));
        if let Some(u) = f.get_mut("uses").and_then(Value::as_object_mut) {
            u.entry("banners").or_insert(json!([]));
        }
    }
    if let Some(p) = e.get_mut("pack").and_then(Value::as_object_mut) {
        p.entry("layouts").or_insert(json!([]));
    }
    e
}

/// A limit as the vectors write it: a whole number stays whole.
fn limit_json(l: Limit) -> Value {
    match l {
        Limit::Int(i) => json!(i),
        Limit::Float(x) => json!(x),
    }
}

/// `parse_feature`: the manifest's text alone.
fn parse_json(c: &Value) -> Value {
    match feature::parse_feature(c["input"]["feature_toml"].as_str().unwrap()) {
        Ok(f) => json!({ "valid": true, "feature": feature_json(&f) }),
        Err(b) => invalid(&b),
    }
}

/// `check_feature`: a whole bundle archive.
fn check_json(c: &Value) -> Value {
    let input = &c["input"];
    let mut data = fixture(input);
    let zeros = input["append_zeros"].as_u64().unwrap_or(0) as usize;
    data.resize(data.len() + zeros, 0);
    match feature::check(&data) {
        Ok(b) => json!({
            "valid": true,
            "archive_sha256_hex": pack::hex(&b.archive_sha256),
            "feature": feature_json(&b.feature),
            "module": b.module.as_ref().map(|m| json!({
                "id": m.id, "version": m.version, "api": m.api,
            })),
            "pack": b.pack.as_ref().map(|p| json!({
                "path": p.path,
                "archive_sha256_hex": pack::hex(&p.archive_sha256),
                "content_hash_hex": pack::hex(&p.content_hash),
                "layouts": p.layouts,
            })),
            "npc_pack": b.npc_pack.as_ref().map(|n| json!({
                "npcs": n.npcs, "quests": n.quests, "hooks": n.hooks,
            })),
        }),
        Err(b) => invalid(&b),
    }
}

#[test]
fn manifest_vectors() {
    for c in cases("manifest.json") {
        assert_eq!(parse_json(&c), expected(&c), "{}", c["id"]);
    }
}

#[test]
fn archive_vectors() {
    for c in cases("archive.json") {
        assert_eq!(check_json(&c), expected(&c), "{}", c["id"]);
    }
}

/// The cases of a file whose ops are `parse_feature` and `check_feature`.
fn run_feature_cases(file: &str, at_least: usize) {
    let all = cases(file);
    assert!(all.len() >= at_least, "{file}: {} cases", all.len());
    for c in all {
        let got = match c["op"].as_str().unwrap() {
            "parse_feature" => parse_json(&c),
            "check_feature" => check_json(&c),
            op => panic!("{}: unknown op {op}", c["id"]),
        };
        assert_eq!(got, expected(&c), "{}", c["id"]);
    }
}

/// feature-bundle 0.4.0's `[owner]`: its shape in the manifest, and its fit
/// with the module in a bundle.
#[test]
fn owner_vectors() {
    run_feature_cases("owner.json", 25);
}

/// feature-bundle 0.5.0's pack choices: `[pack_settings]` in the manifest,
/// against the module (clash) and the pack (layouts), and `[owner]` entries
/// that name one.
#[test]
fn pack_settings_vectors() {
    run_feature_cases("pack-settings.json", 51);
}

/// feature-bundle 0.8.0: `[owner] settings` naming the pack's look settings
/// as `look.<key>`, their shape in the manifest and their fit with the pack
/// (step 13.6).
#[test]
fn look_vectors() {
    run_feature_cases("look.json", 12);
}

#[test]
fn resolve_vectors() {
    for c in cases("resolve.json") {
        let input = &c["input"];
        let f = feature::parse_feature(input["feature_toml"].as_str().unwrap()).unwrap();
        let z = &input["zone"];
        let zone = Zone {
            server_api: z["server_api"].as_str().unwrap().to_string(),
            capabilities: z["capabilities"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
                .collect(),
            features: z["features"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                .collect(),
            modules: z["modules"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string)))
                        .collect()
                })
                .unwrap_or_default(),
        };
        let module = input["module_id"]
            .as_str()
            .map(|id| (id, input["module_api"].as_str().unwrap()));
        let unmet = feature::resolve(&f, module, &zone, input["scope"].as_str().unwrap());
        let got = json!({
            "runnable": unmet.is_empty(),
            "unmet": unmet.iter().map(|u| json!({
                "kind": u.kind, "name": u.name, "need": u.need, "have": u.have,
            })).collect::<Vec<_>>(),
        });
        assert_eq!(got, c["expect"]["ok"], "{}", c["id"]);
    }
}

#[test]
fn migrate_vectors() {
    for c in cases("migrate.json") {
        let input = &c["input"];
        let f = feature::parse_feature(input["feature_toml"].as_str().unwrap()).unwrap();
        let settings: BTreeMap<String, String> = input["settings"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect();
        let m = feature::migrate(&f, input["from_version"].as_str().unwrap(), &settings);
        let got = json!({
            "settings": m.settings,
            "renamed": m.renamed.iter().map(|(a, b)| json!({ "from": a, "to": b })).collect::<Vec<_>>(),
            "dropped": m.dropped,
            "conflicts": m.conflicts,
        });
        assert_eq!(got, c["expect"]["ok"], "{}", c["id"]);
    }
}

#[test]
fn signature_vectors() {
    for c in cases("signature.json") {
        let input = &c["input"];
        let sha = pack::sha256(&fixture(input));
        let keys: Vec<[u8; 32]> = input["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| sign::parse_key(k.as_str().unwrap()).expect("vector keys are hex"))
            .collect();
        let got = match sign::verify(&sha, input["signature"].as_str().unwrap().as_bytes(), &keys) {
            Ok(k) => json!({ "valid": true, "key": pack::hex(&k) }),
            Err(b) => invalid(&b),
        };
        assert_eq!(got, c["expect"]["ok"], "{}", c["id"]);
    }
}

/// feature-bundle 0.13.0: the pack's signature carried in the bundle,
/// `pack/<pack_id>-<version>.pack.sig`. `check_feature` accepts it without
/// reading it and refuses any other; `pack_signature` is what a zone that
/// installs the bundle keeps.
#[test]
fn pack_signature_vectors() {
    let all = cases("pack-signature.json");
    assert!(all.len() >= 25, "pack-signature.json: {} cases", all.len());
    for c in all {
        let id = c["id"].as_str().unwrap();
        let got = match c["op"].as_str().unwrap() {
            "check_feature" => check_json(&c),
            "pack_signature" => {
                let b =
                    feature::check(&fixture(&c["input"])).expect("a bundle that passes checking");
                match b.pack_signature() {
                    feature::PackSignature::None => json!({ "signature": null, "problem": null }),
                    feature::PackSignature::Verified { text, .. } => {
                        json!({ "signature": text, "problem": null })
                    }
                    feature::PackSignature::Fails(bad) => {
                        json!({ "signature": null, "problem": bad.code })
                    }
                }
            }
            op => panic!("{id}: unknown op {op}"),
        };
        assert_eq!(got, expected(&c), "{id}");
    }
}

/// feature-bundle 0.12.0 (vectors at 0.13.3): `[[graphics_slot]]` in the
/// manifest, and in a bundle the `graphics/` folder, its stock pictures'
/// headers and their fit with the slots.
#[test]
fn graphics_vectors() {
    run_feature_cases("graphics.json", 75);
}

/// feature-bundle 0.9.0: NPC packs (`kind = "npcs"`, `[uses] banners`, the
/// NPC files and `check_npc_pack`), mode bundles that require them, and their
/// `arena/` files.
#[test]
fn npc_vectors() {
    run_feature_cases("npc.json", 30);
}
