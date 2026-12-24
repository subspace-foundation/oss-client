//! Pack-format conformance cases for detached signatures.

use std::path::Path;

use oss_pack::sign;
use oss_session::pack;
use serde_json::{Value, json};

#[test]
fn verify_pack_signature() {
    let vectors: Value =
        serde_json::from_str(include_str!("vectors/pack-format/signature.json")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../oss-session/tests/vectors/pack-format/fixtures");
    for case in vectors["cases"].as_array().unwrap() {
        assert_eq!(case["op"], "verify_pack_signature");
        let input = &case["input"];
        let file = input["archive_file"]
            .as_str()
            .unwrap()
            .strip_prefix("pack-format/")
            .unwrap();
        let bytes = std::fs::read(fixtures.join(file)).unwrap();
        let keys: Vec<_> = input["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| sign::parse_key(k.as_str().unwrap()).unwrap())
            .collect();
        let sig = input["signature"].as_str().unwrap().as_bytes();
        let result = match sign::verify_pack_signature(&pack::sha256(&bytes), sig, &keys) {
            Ok(key) => json!({"valid":true, "key":pack::hex(&key)}),
            Err(e) => json!({"valid":false, "code":e.code, "where":e.at, "message":e.message}),
        };
        assert_eq!(result, case["expect"]["ok"], "{}", case["id"]);
    }
}
