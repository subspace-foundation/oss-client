//! Runs the vendored `level_files` conformance vectors
//! (`tests/vectors/extension-packet/level-files.json`, see its README for
//! their source) against `oss_session::level_files::LevelFiles`, fed as the
//! session feeds it: each frame decoded as it came (a datagram within the
//! default frame limit, or a sized transfer), and only a `LEVEL_FILE`, and
//! only with the grant, applied.

use std::collections::BTreeMap;
use std::path::PathBuf;

use oss_proto::ext::{DEFAULT_FRAME_LIMIT, Frame, Message, Via};
use oss_session::level_files::LevelFiles;
use serde_json::{Value, json};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn level_files_vectors() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/extension-packet/level-files.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(v["spec_version"], "0.19.0");
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 17);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let input = &c["input"];
        let granted = input["granted"].as_bool().unwrap();
        let mut lf = LevelFiles::new();
        for step in input["steps"].as_array().unwrap() {
            if let Some(files) = step.get("enter") {
                // A new arena's player id, its listed files, then its 0x02.
                lf.leave();
                for (name, sha) in files.as_object().unwrap() {
                    let sha: [u8; 32] = unhex(sha.as_str().unwrap()).try_into().unwrap();
                    assert!(lf.entry_file_hashed(name, sha, Vec::new()), "{id}");
                }
                lf.entered();
                continue;
            }
            let bytes = unhex(step["frame"].as_str().unwrap());
            let via = match step["via"].as_str().unwrap() {
                "datagram" => Via::Datagram {
                    max_frame: DEFAULT_FRAME_LIMIT,
                },
                "sized" => Via::Sized,
                other => panic!("{id}: via {other}"),
            };
            if !granted {
                continue;
            }
            if let Ok(Frame {
                message: Message::LevelFile(m),
                ..
            }) = Frame::decode(&bytes, via)
            {
                lf.apply(&m);
            }
        }
        let files: BTreeMap<String, String> = lf
            .files()
            .iter()
            .map(|f| (f.name.clone(), hex(&f.sha256)))
            .collect();
        let got = json!({ "ok": { "files": files, "log": lf.refused() } });
        assert_eq!(got, c["expect"], "{id}");
    }
}
