#![cfg(feature = "lua")]
//! The `foundation.round-hud` example pack (`examples/round-hud`) showing a
//! zone's game mode from game-hud `DATA` (spec page `game-hud`), against the
//! client API with a pretend clock: its decoder passes the spec's vectors
//! (`vectors/game-hud/`), a `HUD_STATE` replaces its own round, `HUD_BANNER`
//! and `HUD_POINT` show, malformed payloads change nothing, and it goes back
//! to its own round after 15 s without a `HUD_STATE` or on leaving the arena.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, GameEvent, Player, Screen};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

/// The spec's worked examples (`game-hud`, `messages.json`).
const STATE: &str =
    "01020300407e05000316436170747572652074686520656e656d7920666c616702010002000000000001000000";
const BANNER: &str = "020101 00b80b0f4672657120312063617074757265 73";
const POINT: &str = "03010001000700";

fn bytes(hex: &str) -> Vec<u8> {
    let hex: String = hex.chars().filter(|c| !c.is_whitespace()).collect();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/round-hud")
}

/// Every file of the pack but its manifest, by pack path.
fn files(dir: &Path, base: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            files(&path, base, out);
        } else {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            if rel != "manifest.toml" {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
}

fn who(pid: i64, freq: i64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(format!("Pilot{pid}")),
        ship: Some(1),
        freq: Some(freq),
        ..Player::default()
    }
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    effects: Vec<Effect>,
    hud: Vec<Effect>,
}

impl Run {
    fn new() -> Self {
        let dir = example();
        let mut files_ = BTreeMap::new();
        files(&dir, &dir, &mut files_);
        let source = files_.remove("scripts/main.lua").unwrap();
        let images = files_
            .iter()
            .filter(|(p, _)| p.ends_with(".png"))
            .map(|(path, png)| {
                let n = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
                (path.clone(), (n(16), n(20)))
            })
            .collect();
        let sounds = files_
            .keys()
            .filter(|p| p.starts_with("sounds/"))
            .cloned()
            .collect();
        let api = ClientApi::new(ClientState {
            pack_idx: 1,
            me: Some(Player {
                x: Some(8192.0),
                y: Some(8192.0),
                ..who(1, 0)
            }),
            arena_name: Some("Arena One".into()),
            api_version: 2,
            images,
            sounds,
            ..ClientState::default()
        });
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (script, load) = Script::load(api, &source, files_, limits, 0);
        let mut run = Self {
            script,
            now: 0,
            effects: Vec::new(),
            hud: Vec::new(),
        };
        run.keep(load);
        run.draw();
        run
    }

    fn keep(&mut self, o: Outcome) {
        assert!(o.result.is_ok(), "{o:?}");
        self.effects.extend(
            o.effects
                .into_iter()
                .filter(|e| !matches!(e, Effect::Draw { .. })),
        );
    }

    fn draw(&mut self) {
        let o = self
            .script
            .draw(Layer::Hud, Screen::new(1280.0, 800.0, 1.0), self.now);
        assert!(o.result.is_ok(), "{o:?}");
        let (draws, rest): (Vec<_>, Vec<_>) = o
            .effects
            .into_iter()
            .partition(|e| matches!(e, Effect::Draw { .. }));
        self.effects.extend(rest);
        self.hud = draws;
    }

    /// The tick every 10 ms and the HUD every 100 ms, for `ms` milliseconds.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.tick(0.01, self.now);
            self.keep(o);
            let o = self.script.advance_to(self.now);
            self.keep(o);
            if self.now.is_multiple_of(100) {
                self.draw();
            }
        }
    }

    fn data(&mut self, hex: &str) {
        let o = self.script.ext(&bytes(hex), self.now);
        self.keep(o);
        self.draw();
    }

    fn texts(&self) -> Vec<String> {
        self.hud
            .iter()
            .filter_map(|e| match e {
                Effect::Draw {
                    op: DrawOp::Text { text, .. },
                    ..
                } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn has(&self, text: &str) -> bool {
        self.texts().iter().any(|t| t == text)
    }

    fn played(&mut self) -> Vec<String> {
        std::mem::take(&mut self.effects)
            .into_iter()
            .filter_map(|e| match e {
                Effect::Sound { asset, .. } => Some(asset),
                _ => None,
            })
            .collect()
    }
}

/// A Lua value as JSON, numbers as floats, for comparing with the vectors.
fn json(v: &Value) -> serde_json::Value {
    match v {
        Value::Nil => serde_json::Value::Null,
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => (*n).into(),
        Value::String(s) => String::from_utf8(s.clone()).unwrap().into(),
        Value::Array(a) => a.iter().map(json).collect(),
        Value::Object(m) => m.iter().map(|(k, v)| (k.clone(), json(v))).collect(),
    }
}

/// The vectors' JSON as `json` gives a decoded table: numbers as floats, no
/// `null` members (a Lua table has no nil fields), an empty list as `{}`
/// read back by `json` as an empty array.
fn normal(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value as J;
    match v {
        J::Number(n) => n.as_f64().unwrap().into(),
        J::Array(a) => a.iter().map(normal).collect(),
        J::Object(m) => m
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), normal(v)))
            .collect(),
        other => other.clone(),
    }
}

/// The spec's decode vectors through the pack's own decoder (`decode`, a
/// global): every message as the spec decodes it, and every error code.
#[test]
fn the_decoder_passes_the_spec_vectors() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/game-hud/messages.json");
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut r = Run::new();
    let mut n = 0;
    for case in file["cases"].as_array().unwrap() {
        if case["op"] != "decode" {
            continue;
        }
        n += 1;
        let id = case["id"].as_str().unwrap();
        let payload = bytes(case["input"]["payload_hex"].as_str().unwrap());
        let o = r.script.call("decode", &[Value::String(payload)], r.now);
        let got = o.result.unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let want = &case["expect"];
        if let Some(err) = want.get("error") {
            assert_eq!(got.first(), Some(&Value::Nil), "{id}");
            assert_eq!(got.get(1).and_then(Value::as_str), err.as_str(), "{id}");
            continue;
        }
        let mut got = json(got.first().unwrap_or(&Value::Nil));
        // an empty Lua table reads back as an empty array or object
        if let Some(scores) = got.get_mut("scores")
            && scores.as_object().is_some_and(|o| o.is_empty())
        {
            *scores = serde_json::Value::Array(Vec::new());
        }
        assert_eq!(got, normal(&want["ok"]), "{id}");
    }
    assert!(n >= 40, "only {n} decode cases");
}

#[test]
fn a_hud_state_replaces_the_packs_own_round() {
    let mut r = Run::new();
    // the pack's own round is under way, where its kills would score
    r.run(11_000);
    assert!(r.has("ROUND 1"), "{:?}", r.texts());
    r.played();

    r.data(STATE);
    let t = r.texts();
    assert!(r.has("ROUND 3"), "{t:?}");
    assert!(r.has("6:00"), "{t:?}");
    assert!(r.has("Capture the enemy flag"), "{t:?}");
    assert!(r.has("2") && r.has("1"), "the team scores: {t:?}");
    assert!(
        !r.has("ROUND 1") && !r.has("MOST KILLS WINS THE ROUND"),
        "{t:?}"
    );

    // the clock runs on from the message, and the pack's own round is
    // stopped: no countdown ticks, kills score nothing
    r.run(1_000);
    assert!(r.has("5:59"), "{:?}", r.texts());
    let o = r.script.game(
        &GameEvent::Kill {
            killer: who(1, 0),
            killed: who(2, 1),
            bounty: 10,
            flags: 0,
        },
        r.now,
    );
    r.keep(o);
    r.run(9_100);
    assert!(r.played().is_empty(), "the pack's own round made a sound");
    assert!(r.has("5:50"), "{:?}", r.texts());
}

#[test]
fn banners_and_points_show_and_go() {
    let mut r = Run::new();
    r.data(STATE);
    r.played();
    r.data(BANNER);
    assert!(r.has("Freq 1 captures"), "{:?}", r.texts());
    r.data(POINT);
    assert!(r.has("+1"), "{:?}", r.texts());
    assert_eq!(r.played(), vec!["sounds/point.wav".to_string()]);
    // a lost point shows as such
    r.data("030000feffffff");
    assert!(r.has("-2"), "{:?}", r.texts());
    // the banner is for 3000 ms
    r.run(2_900);
    assert!(r.has("Freq 1 captures"));
    r.run(200);
    assert!(!r.has("Freq 1 captures"), "{:?}", r.texts());
}

#[test]
fn the_zones_phases_sound_and_its_last_ten_seconds_tick() {
    let mut r = Run::new();
    // warm-up, a stopped clock at 10 s ("Get ready")
    r.data("0101010010270000010947657420726561647900");
    assert!(r.has("WARM-UP") && r.has("Get ready"), "{:?}", r.texts());
    r.played();
    // playing, 12 s left and running
    r.data("010201 00e02e0000 03 00 00");
    assert_eq!(r.played(), vec!["sounds/go.wav".to_string()]);
    r.run(12_100);
    let p = r.played();
    assert_eq!(
        p.iter().filter(|s| *s == "sounds/tick.wav").count(),
        10,
        "{p:?}"
    );
    assert!(
        r.has("0:00"),
        "a clock counting down stops at 0: {:?}",
        r.texts()
    );
    // over
    r.data("0103 0100 00000000 00 00 00");
    assert_eq!(r.played(), vec!["sounds/end.wav".to_string()]);
    assert!(r.has("ROUND 1 OVER"), "{:?}", r.texts());
}

#[test]
fn it_goes_back_to_its_own_round_when_the_zone_goes_quiet() {
    let mut r = Run::new();
    r.data(STATE);
    // the zone refreshes every 5 s: no gap of 15 s, the zone's game stays
    for _ in 0..4 {
        r.run(5_000);
        r.data(STATE);
    }
    r.run(14_900);
    assert!(r.has("ROUND 3"), "{:?}", r.texts());
    r.run(200);
    assert!(r.has("WARM-UP"), "back to its own round: {:?}", r.texts());

    // leaving the arena drops the zone's game at once
    r.data(STATE);
    assert!(r.has("ROUND 3"));
    let o = r.script.call("on_arena_leave", &[], r.now);
    assert!(o.result.is_ok(), "{o:?}");
    r.run(100);
    assert!(r.has("WARM-UP"), "{:?}", r.texts());
}

/// Every payload the spec calls malformed or truncated, unknown types, and
/// 0.2.0's markers and track (which this pack doesn't draw): no error, and
/// nothing on screen changes.
#[test]
fn payloads_it_does_not_use_change_nothing() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/game-hud/messages.json");
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut r = Run::new();
    r.data(STATE);
    let before = r.texts();
    let mut bad: Vec<String> = file["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["op"] == "decode" && c["expect"].get("error").is_some())
        .map(|c| c["input"]["payload_hex"].as_str().unwrap().to_string())
        .collect();
    bad.extend(
        [
            "",
            "09",
            // HUD_MARKER and HUD_TRACK, the spec's worked examples
            "040001000008200 81f016000",
            "05006001000103 01 03004000800 0c0",
        ]
        .map(|s| s.replace(' ', "")),
    );
    for hex in &bad {
        r.data(hex);
        assert_eq!(r.texts(), before, "{hex}");
    }
    assert!(r.played().is_empty());
}

/// The pack reads game-hud 0.2.0 (the types up to `0x05`), and says so with
/// `game_hud`, so the client reads its `HUD_STATE` for the game clock
/// (lua-client-api 0.24.0). A server sends the 0.3.0 types and `HUD_TIMER`
/// only to a pack with 0.3.0 or 0.4.0 or later, so it sends this pack
/// nothing new.
#[test]
fn the_manifest_declares_game_hud_0_2_0() {
    let manifest = std::fs::read_to_string(example().join("manifest.toml")).unwrap();
    assert!(manifest.contains("\ngame_hud = \"0.2.0\"\n"), "{manifest}");
    assert!(manifest.contains("\napi_version = 2\n"), "{manifest}");
}
