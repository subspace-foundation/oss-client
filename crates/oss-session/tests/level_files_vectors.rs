//! Runs the vendored `level_files` conformance vectors
//! (`tests/vectors/extension-packet/level-files.json`, see its README for
//! their source) against `oss_session::level_files::LevelFiles`, fed as the
//! session feeds it: each frame decoded as it came (a datagram within the
//! default frame limit, or a sized transfer), and only a `LEVEL_FILE`, and
//! only with the grant, applied. Entry files go by their entry-listing
//! names, in the order the case writes them; an `entry_done` step is an
//! entry download that ends late.
//!
//! `level-files-not-granted` runs here with its frames decoded but not
//! applied, so it checks only what `LevelFiles` wears when it is not fed;
//! that the session itself
//! ignores a `LEVEL_FILE` without the grant is covered by the sandbox test
//! `without_the_grant_a_swap_is_ignored` (oss-client's `game/sandbox.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;
use std::path::PathBuf;

use oss_proto::ext::{DEFAULT_FRAME_LIMIT, Frame, Message, Via};
use oss_session::level_files::LevelFiles;
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};

/// The cases with a frame that is not a `LEVEL_FILE` once decoded: one that
/// does not decode, or decodes to another message. Every frame of every
/// other case must decode to a `LEVEL_FILE`.
const NOT_A_LEVEL_FILE: [&str; 2] = ["level-files-oversize-datagram", "level-files-other-message"];

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A JSON object of file names to SHA-256s, in its written order (serde_json's
/// own map sorts its keys).
#[derive(Default)]
struct Files(Vec<(String, [u8; 32])>);

impl<'de> Deserialize<'de> for Files {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Files;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object of file names to SHA-256s in hex")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Files, A::Error> {
                let mut out = Vec::new();
                while let Some((name, sha)) = map.next_entry::<String, String>()? {
                    let sha: [u8; 32] = unhex(&sha).try_into().unwrap();
                    out.push((name, sha));
                }
                Ok(Files(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// One step of a case, `enter` and `entry_done` in their written order.
#[derive(Default)]
struct Step {
    enter: Option<Files>,
    entry_done: Option<Files>,
    frame: Option<String>,
    via: Option<String>,
}

impl<'de> Deserialize<'de> for Step {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Step;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a level_files step")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Step, A::Error> {
                let mut step = Step::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "enter" => step.enter = Some(map.next_value()?),
                        "entry_done" => step.entry_done = Some(map.next_value()?),
                        "frame" => step.frame = Some(map.next_value()?),
                        "via" => step.via = Some(map.next_value()?),
                        other => panic!("unknown step field {other}"),
                    }
                }
                Ok(step)
            }
        }
        d.deserialize_map(V)
    }
}

/// Reads the one field `name` of a JSON object, skipping the rest.
fn field<'de, T, D>(d: D, name: &'static str) -> Result<T, D::Error>
where
    T: Deserialize<'de> + Default,
    D: Deserializer<'de>,
{
    struct V<T>(&'static str, PhantomData<T>);
    impl<'de, T: Deserialize<'de> + Default> Visitor<'de> for V<T> {
        type Value = T;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "an object with {}", self.0)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<T, A::Error> {
            let mut out = T::default();
            while let Some(key) = map.next_key::<String>()? {
                if key == self.0 {
                    out = map.next_value()?;
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(V(name, PhantomData))
}

/// A case's steps, from its `input`, in their written order.
#[derive(Default)]
struct Steps(Vec<Step>);

impl<'de> Deserialize<'de> for Steps {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Default)]
        struct Input(Vec<Step>);
        impl<'de> Deserialize<'de> for Input {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                field(d, "steps").map(Input)
            }
        }
        field::<Input, _>(d, "input").map(|i| Steps(i.0))
    }
}

/// Every case's steps, in the cases' order.
#[derive(Default)]
struct Cases(Vec<Steps>);

impl<'de> Deserialize<'de> for Cases {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        field(d, "cases").map(Cases)
    }
}

#[test]
fn level_files_vectors() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/extension-packet/level-files.json");
    let text = std::fs::read_to_string(path).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["spec_version"], "0.19.2");
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 30);
    // `Value` sorts an object's keys, so the steps are read again in order.
    let Cases(ordered) = serde_json::from_str(&text).unwrap();
    assert_eq!(ordered.len(), cases.len());
    let mut not_a_level_file = BTreeSet::new();
    for (c, Steps(steps)) in cases.iter().zip(ordered) {
        let id = c["id"].as_str().unwrap();
        let input = &c["input"];
        let granted = input["granted"].as_bool().unwrap();
        assert_eq!(
            steps.len(),
            input["steps"].as_array().unwrap().len(),
            "{id}"
        );
        let mut lf = LevelFiles::new();
        for step in steps {
            if let Some(Files(files)) = step.enter {
                // A new arena's player id, its listed files, then its 0x02.
                lf.leave();
                lf.listed(files.iter().map(|(name, _)| name.clone()));
                for (name, sha) in files {
                    assert!(lf.entry_file_hashed(&name, sha, Vec::new()), "{id}");
                }
                lf.entered();
                continue;
            }
            if let Some(Files(files)) = step.entry_done {
                // Entry downloads that end now; one a swap or removal
                // decided is not kept.
                for (name, sha) in files {
                    lf.entry_file_hashed(&name, sha, Vec::new());
                }
                continue;
            }
            let bytes = unhex(step.frame.as_deref().expect(id));
            let via = match step.via.as_deref() {
                Some("datagram") => Via::Datagram {
                    max_frame: DEFAULT_FRAME_LIMIT,
                },
                Some("sized") => Via::Sized,
                other => panic!("{id}: via {other:?}"),
            };
            match Frame::decode(&bytes, via) {
                Ok(Frame {
                    message: Message::LevelFile(m),
                    ..
                }) => {
                    if granted {
                        lf.apply(&m);
                    }
                }
                _ => {
                    not_a_level_file.insert(id.to_owned());
                }
            }
        }
        let files: BTreeMap<String, String> = lf
            .files()
            .iter()
            .map(|f| (f.name.clone(), hex(&f.sha256)))
            .collect();
        let got = json!({ "ok": { "files": files, "log": lf.logged() } });
        assert_eq!(got, c["expect"], "{id}");
    }
    let want: BTreeSet<String> = NOT_A_LEVEL_FILE.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        not_a_level_file, want,
        "the cases with a frame that is not a LEVEL_FILE"
    );
}
