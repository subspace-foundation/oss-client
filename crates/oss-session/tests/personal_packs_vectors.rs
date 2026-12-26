//! Runs the vendored `personal_packs` conformance vectors
//! (`tests/vectors/pack-format/personal-packs.json`, see its README for
//! their source) against `oss_session::personal::decide`.

use std::path::PathBuf;

use oss_session::personal::{Candidate, Scope, decide};
use serde_json::{Map, Value, json};

#[test]
fn personal_packs_vectors() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/pack-format/personal-packs.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 16);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        assert_eq!(c["op"], "personal_packs", "{id}");
        let input = &c["input"];
        let granted = match input["granted"].as_str() {
            None => None,
            Some("all") => Some(Scope::All),
            Some("hud_style") => Some(Scope::HudStyle),
            Some(other) => panic!("{id}: unknown scope {other}"),
        };
        let zone_packs: Vec<&str> = input["zone_packs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect();
        let personal: Vec<Candidate<'_>> = input["personal"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| Candidate {
                name: p["name"].as_str().unwrap(),
                pack_id: p["pack_id"].as_str().unwrap(),
                hud_style: p["hud_style"].as_bool().unwrap_or(false),
            })
            .collect();
        let d = decide(
            input["zone"].as_bool().unwrap(),
            granted,
            &zone_packs,
            &personal,
        );
        let off: Map<String, Value> = d
            .off
            .iter()
            .map(|(name, why)| (name.clone(), json!(why.word())))
            .collect();
        let got = json!({ "ok": { "run": d.run, "off": off } });
        assert_eq!(got, c["expect"], "{id}");
    }
}
