#![cfg(feature = "lua")]
//! The `foundation.npc-hud` example pack (`examples/npc-hud`) against the
//! client API with a pretend clock, fed game-hud 0.3.0 `DATA` as a zone
//! sends it: its decoder passes the spec's vectors (`vectors/game-hud/`),
//! each message is drawn where it belongs at 1440×900 and 1024×768, keys
//! and clicks send `DIALOG_PICK`, the music follows the fight, and the
//! drawing stays within its limits with a full screen of units.

mod look_host;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, Listed, PackSettings, Player, Screen, UiEvent};
use oss_sandbox::widgets::{Action, Kind};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const NONE: u16 = 0xFFFF;
const ME: i64 = 1;

fn pack_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/npc-hud")
}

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

fn bytes(hex: &str) -> Vec<u8> {
    let hex: String = hex.chars().filter(|c| !c.is_whitespace()).collect();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// The player: pid 1 on freq 0, at the middle of the map.
fn me() -> Player {
    Player {
        pid: Some(ME),
        name: Some("Pilot1".into()),
        ship: Some(1),
        freq: Some(0),
        x: Some(8192.0),
        y: Some(8192.0),
        alive: Some(true),
        on_screen: Some(true),
        ..Player::default()
    }
}

/// A ship in view: a unit flown as a player.
fn ship(pid: i64, x: f64, y: f64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(format!("Ship{pid}")),
        ship: Some(2),
        freq: Some(9000),
        x: Some(x),
        y: Some(y),
        on_screen: Some(true),
        ..Player::default()
    }
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    effects: Vec<Effect>,
    size: (f64, f64),
}

impl Run {
    fn new() -> Self {
        Self::with(|_| {})
    }

    /// A run whose client state `f` changes first.
    fn with(f: impl FnOnce(&mut ClientState)) -> Self {
        let dir = pack_dir();
        let mut all = BTreeMap::new();
        files(&dir, &dir, &mut all);
        let source = all.remove("scripts/main.lua").unwrap();
        let images = all
            .iter()
            .filter(|(p, _)| p.ends_with(".png"))
            .map(|(path, png)| {
                let n = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
                (path.clone(), (n(16), n(20)))
            })
            .collect();
        let sounds = all
            .keys()
            .filter(|p| p.starts_with("sounds/"))
            .cloned()
            .collect();
        // The pack's look, as a client gives it (`oss.look()`).
        let manifest = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
        let loaded = oss_session::look::LookDecl::parse(&manifest)
            .unwrap()
            .load(all.keys().map(String::as_str));
        let look = look_host::source(loaded, |_| None);
        let pack_paths = all.keys().cloned().collect();
        let mut state = ClientState {
            look,
            pack_paths,
            pack_idx: 1,
            me: Some(me()),
            visible_players: vec![me()],
            arena_name: Some("Arena One".into()),
            api_version: 2,
            images,
            sounds,
            ..ClientState::default()
        };
        f(&mut state);
        let api = ClientApi::new(state);
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (script, load) = Script::load(api, &source, all, limits, 0);
        let mut run = Self {
            script,
            now: 0,
            effects: Vec::new(),
            size: (1440.0, 900.0),
        };
        run.keep(load);
        let o = run
            .script
            .call("on_arena_enter", &[Value::String(b"Arena One".to_vec())], 0);
        run.keep(o);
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

    fn screen(&self) -> Screen {
        Screen {
            camera_x: 8192.0,
            camera_y: 8192.0,
            ..Screen::new(self.size.0, self.size.1, 1.0)
        }
    }

    fn draws(&mut self, layer: Layer) -> Vec<Effect> {
        let o = self.script.draw(layer, self.screen(), self.now);
        assert!(o.result.is_ok(), "{layer:?}: {o:?}");
        let (draws, rest): (Vec<_>, Vec<_>) = o
            .effects
            .into_iter()
            .partition(|e| matches!(e, Effect::Draw { .. }));
        self.effects.extend(rest);
        draws
    }

    fn hud(&mut self) -> Vec<Effect> {
        self.draws(Layer::Hud)
    }

    fn world(&mut self) -> Vec<Effect> {
        self.draws(Layer::World)
    }

    fn under(&mut self) -> Vec<Effect> {
        self.draws(Layer::Under)
    }

    /// Runs the pack's timers for `ms`, in steps of 10 ms.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.advance_to(self.now);
            self.keep(o);
        }
    }

    fn ext(&mut self, payload: &[u8]) {
        let o = self.script.ext(payload, self.now);
        self.keep(o);
    }

    fn key(&mut self, key: &str) {
        for down in [true, false] {
            let o = self.script.ui_event(
                &UiEvent::Key {
                    key: key.into(),
                    down,
                },
                self.now,
            );
            self.keep(o);
        }
    }

    fn widget(&mut self, id: &str, action: Action) {
        let o = self.script.widget(id, &action, self.now);
        self.keep(o);
    }

    fn settings(&mut self, entries: &[(&str, &str)]) {
        let entries = entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect();
        let o = self.script.settings_arrived(
            Some(PackSettings {
                revision: 1,
                entries,
                can_configure: false,
            }),
            self.now,
        );
        self.keep(o);
    }

    fn take(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    fn sent(&mut self) -> Vec<Vec<u8>> {
        self.take()
            .into_iter()
            .filter_map(|e| match e {
                Effect::Send { payload, .. } => Some(payload),
                _ => None,
            })
            .collect()
    }

    /// The music changes since the last look: `Some(track)` or `None` (stop).
    fn music(&mut self) -> Vec<Option<String>> {
        self.take()
            .into_iter()
            .filter_map(|e| match e {
                Effect::Music(m) => Some(m.asset),
                _ => None,
            })
            .collect()
    }

    fn played(&mut self) -> Vec<String> {
        self.take()
            .into_iter()
            .filter_map(|e| match e {
                Effect::Sound { asset, .. } => Some(asset),
                _ => None,
            })
            .collect()
    }
}

// ---- game-hud 0.3.0 payloads, from the spec's layouts ----

#[derive(Clone)]
struct Unit {
    id: u16,
    pid: u16,
    x: u16,
    y: u16,
    prominence: u8,
    attitude: u8,
    level: u8,
    marker: u8,
    flags: u8,
    hp: u32,
    hp_max: u32,
    phase: u8,
    phases: u8,
    enrage: u16,
    notches: Vec<u16>,
    name: &'static str,
    title: &'static str,
}

const ENGAGED: u8 = 1;
const SHIELDED: u8 = 2;
const DEFEATED: u8 = 8;
const TARGET: u8 = 16;
const ELITE: u8 = 32;

fn unit(id: u16, prominence: u8, name: &'static str) -> Unit {
    Unit {
        id,
        pid: NONE,
        x: 8300,
        y: 8100,
        prominence,
        attitude: 0,
        level: 5,
        marker: 0,
        flags: 0,
        hp: 1000,
        hp_max: 1000,
        phase: 0,
        phases: 0,
        enrage: NONE,
        notches: Vec::new(),
        name,
        title: "",
    }
}

/// The spec's worked example: Vesper, prominence 4, phase 2 of 3.
fn vesper() -> Unit {
    Unit {
        level: 20,
        flags: ENGAGED | TARGET,
        hp: 8400,
        hp_max: 12000,
        phase: 2,
        phases: 3,
        enrage: 95,
        notches: vec![21845, 43690],
        title: "The Rift Warden",
        x: 8200,
        y: 7944,
        ..unit(41, 4, "Vesper")
    }
}

impl Unit {
    fn bytes(&self) -> Vec<u8> {
        let mut p = vec![0x06];
        p.extend(self.id.to_le_bytes());
        p.push(1);
        p.extend(self.pid.to_le_bytes());
        let (x, y) = if self.pid == NONE {
            (self.x, self.y)
        } else {
            (0, 0)
        };
        p.extend(x.to_le_bytes());
        p.extend(y.to_le_bytes());
        p.extend([
            self.prominence,
            self.attitude,
            self.level,
            self.marker,
            self.flags,
        ]);
        p.extend(self.hp.to_le_bytes());
        p.extend(self.hp_max.to_le_bytes());
        p.extend([self.phase, self.phases]);
        p.extend(self.enrage.to_le_bytes());
        p.push(self.notches.len() as u8);
        for n in &self.notches {
            p.extend(n.to_le_bytes());
        }
        p.push(self.name.len() as u8);
        p.extend(self.name.as_bytes());
        p.push(self.title.len() as u8);
        p.extend(self.title.as_bytes());
        p
    }
}

fn remove(id: u16) -> Vec<u8> {
    let mut p = vec![0x06];
    p.extend(id.to_le_bytes());
    p.push(0);
    p
}

fn telegraph(id: u8, shape: u8, safe: bool, size: u16, size2: u16) -> Vec<u8> {
    let mut p = vec![0x08, id, shape, u8::from(safe)];
    p.extend(41u16.to_le_bytes());
    p.extend(8200u16.to_le_bytes());
    p.extend(7944u16.to_le_bytes());
    p.push(10);
    p.extend(size.to_le_bytes());
    p.extend(size2.to_le_bytes());
    p.extend(900u16.to_le_bytes());
    p.extend(300u16.to_le_bytes());
    p
}

/// A 0.2.0 zone MARKER: a ring of `radius` round (x, y), for no team.
fn zone_marker(id: u8, x: u16, y: u16, radius: u16) -> Vec<u8> {
    let mut p = vec![0x04, id, 2];
    p.extend(0xffffu16.to_le_bytes());
    p.extend(x.to_le_bytes());
    p.extend(y.to_le_bytes());
    p.push(2);
    p.extend(radius.to_le_bytes());
    p
}

fn vectors() -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/game-hud/npc.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The payload of the spec's vector `id`.
fn vector(id: &str) -> Vec<u8> {
    let file = vectors();
    let case = file["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no vector {id}"));
    bytes(case["input"]["payload_hex"].as_str().unwrap())
}

const HIT: &str = "decode-hit-worked-example";
const PROGRESS: &str = "decode-progress-worked-example";
const LOOT: &str = "decode-loot-worked-example";
const QUEST: &str = "decode-quest-worked-example";
const TITLE: &str = "decode-title-worked-example";
const BOSS_BANNER: &str = "decode-banner-boss";

/// A level-up on track "main": level 8, 120 of 2650, after 620 from a kill.
fn level_up() -> Vec<u8> {
    let mut p = vec![0x09, 4];
    p.extend(b"main");
    p.push(8);
    for v in [120u32, 2650, 620] {
        p.extend(v.to_le_bytes());
    }
    p.extend([1, 1]);
    p
}

/// The dialogue of the spec's worked example: unit 12, node 1, three
/// options, the second disabled ("Lv 5+").
fn dialog() -> Vec<u8> {
    let mut p = vec![0x0b];
    p.extend(12u16.to_le_bytes());
    p.extend(1u16.to_le_bytes());
    let text = "Pilot. The Rift is stirring.";
    p.extend((text.len() as u16).to_le_bytes());
    p.extend(text.as_bytes());
    p.push(3);
    for (t, enabled, reason) in [
        ("What's in the Rift?", true, ""),
        ("I'll run the lantern.", false, "Lv 5+"),
        ("Goodbye.", true, ""),
    ] {
        p.push(t.len() as u8);
        p.extend(t.as_bytes());
        p.push(u8::from(enabled));
        p.push(reason.len() as u8);
        p.extend(reason.as_bytes());
    }
    p
}

// ---- reading what was drawn ----

struct Text<'a> {
    x: f64,
    y: f64,
    text: &'a str,
    follow: Option<u16>,
}

fn texts(draws: &[Effect]) -> Vec<Text<'_>> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Text { x, y, text, .. },
                style,
                ..
            } => Some(Text {
                x: *x,
                y: *y,
                text,
                follow: style.as_ref().and_then(|s| s.follow),
            }),
            _ => None,
        })
        .collect()
}

fn text<'a>(draws: &'a [Effect], want: &str) -> Text<'a> {
    let all: Vec<_> = texts(draws)
        .into_iter()
        .filter(|t| t.text == want)
        .collect();
    assert_eq!(
        all.len(),
        1,
        "{want:?} in {:?}",
        texts(draws).iter().map(|t| t.text).collect::<Vec<_>>()
    );
    all.into_iter().next().unwrap()
}

fn has(draws: &[Effect], want: &str) -> bool {
    texts(draws).iter().any(|t| t.text == want)
}

fn count(draws: &[Effect], f: impl Fn(&DrawOp) -> bool) -> usize {
    draws
        .iter()
        .filter(|e| matches!(e, Effect::Draw { op, .. } if f(op)))
        .count()
}

fn lines(draws: &[Effect]) -> usize {
    count(draws, |op| matches!(op, DrawOp::Line { .. }))
}

fn line_colors(draws: &[Effect]) -> Vec<[u8; 4]> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Line { .. },
                style,
                ..
            } => style.as_ref().and_then(|s| s.color),
            _ => None,
        })
        .collect()
}

/// A world rect `w` units wide, as `(x, y, follow)`.
fn rects_of_width(draws: &[Effect], want: f64) -> Vec<(f64, f64, Option<u16>)> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Rect { x, y, w, .. },
                style,
                ..
            } if (*w - want).abs() < 1e-6 => Some((*x, *y, style.as_ref().and_then(|s| s.follow))),
            _ => None,
        })
        .collect()
}

fn widgets(draws: &[Effect]) -> Vec<(String, Kind)> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Widget(w),
                ..
            } => Some((w.id.clone(), w.kind.clone())),
            _ => None,
        })
        .collect()
}

fn window<'a>(ws: &'a [(String, Kind)], id: &str) -> &'a Kind {
    &ws.iter()
        .find(|(i, _)| i == id)
        .unwrap_or_else(|| panic!("no window {id}"))
        .1
}

/// A Lua value as JSON, numbers as floats, for comparing with the vectors.
fn json(v: &Value) -> serde_json::Value {
    match v {
        Value::Nil => serde_json::Value::Null,
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => (*n).into(),
        Value::String(s) => String::from_utf8(s.clone()).unwrap().into(),
        Value::Array(a) => a.iter().map(json).collect(),
        Value::Object(m) if m.is_empty() => serde_json::Value::Array(Vec::new()),
        Value::Object(m) => m.iter().map(|(k, v)| (k.clone(), json(v))).collect(),
    }
}

/// The vectors' JSON as `json` gives a decoded table: numbers as floats, no
/// `null` members (a Lua table has no nil fields).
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

// ---- the tests ----

#[test]
fn the_manifest_declares_game_hud_0_3_0_and_api_2() {
    let manifest = std::fs::read_to_string(pack_dir().join("manifest.toml")).unwrap();
    assert!(manifest.contains("\ngame_hud = \"0.3.0\"\n"), "{manifest}");
    assert!(manifest.contains("\napi_version = 2\n"), "{manifest}");
    assert!(
        manifest.contains("\npack_id = \"foundation.npc-hud\"\n")
            || manifest.starts_with("pack_id = \"foundation.npc-hud\"\n")
    );
}

/// The spec's 0.3.0 decode vectors through the pack's own decoder: every
/// message as the spec decodes it, and every error code.
#[test]
fn the_decoder_passes_the_spec_vectors() {
    let file = vectors();
    let mut r = Run::new();
    let mut n = 0;
    for case in file["cases"].as_array().unwrap() {
        if case["op"] != "decode" {
            continue;
        }
        n += 1;
        let id = case["id"].as_str().unwrap();
        let payload = bytes(case["input"]["payload_hex"].as_str().unwrap());
        let o = r
            .script
            .call("decode_payload", &[Value::String(payload)], r.now);
        let got = o.result.unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let want = &case["expect"];
        if let Some(err) = want.get("error") {
            assert_eq!(got.first(), Some(&Value::Nil), "{id}");
            assert_eq!(got.get(1).and_then(Value::as_str), err.as_str(), "{id}");
            continue;
        }
        let got = json(got.first().unwrap_or(&Value::Nil));
        assert_eq!(got, normal(&want["ok"]), "{id}");
    }
    assert!(n >= 140, "only {n} decode cases");
}

/// Every message the vectors decode, fed to the pack as a zone would send
/// it, one after another: each is taken and drawn on every layer without an
/// error; the ones that do not decode change nothing.
#[test]
fn every_vector_is_taken_and_drawn() {
    let file = vectors();
    let mut r = Run::new();
    for case in file["cases"].as_array().unwrap() {
        if case["op"] != "decode" {
            continue;
        }
        r.ext(&bytes(case["input"]["payload_hex"].as_str().unwrap()));
        r.run(50);
        for layer in [Layer::Under, Layer::World, Layer::Hud] {
            r.draws(layer);
        }
    }
}

/// The boss bar sits under the energy bar, at its width: where this client
/// draws it while it has no `ui.ref`, at both sizes the issue names.
#[test]
fn the_boss_bar_sits_under_the_energy_bar() {
    for (w, h) in [(1440.0, 900.0), (1024.0, 768.0)] {
        let mut r = Run::new();
        r.size = (w, h);
        r.ext(&vesper().bytes());
        let hud = r.hud();
        let name = text(&hud, "VESPER");
        assert_eq!(name.x, (w / 2.0).floor() - 240.0, "{w}");
        assert_eq!(name.y, 34.0, "{w}");
        assert!(has(&hud, "- The Rift Warden"), "{w}");
        assert!(has(&hud, "Lv 20"));
        assert!(has(&hud, "1:35"), "the enrage clock");
        for pip in ["I", "II", "III"] {
            assert!(has(&hud, pip), "{pip}");
        }
        // the bar: 480 wide, 10 tall, its fill at 70%
        let bar = rects_of_width(&hud, 480.0);
        assert!(
            bar.iter()
                .any(|(x, y, _)| *x == (w / 2.0).floor() - 240.0 && *y == 52.0),
            "{bar:?}"
        );
        assert_eq!(rects_of_width(&hud, 336.0).len(), 1, "the fill");
        // two notches on it
        assert!(lines(&hud) >= 2);
    }
}

#[test]
fn prominence_decides_what_a_unit_shows() {
    let mut r = Run::new();
    let tag = |n: &str| format!("{n} - Lv 5");
    r.ext(&unit(1, 0, "Scrap Drone").bytes());
    r.ext(
        &Unit {
            marker: 1,
            attitude: 2,
            ..unit(2, 1, "Dock Hand")
        }
        .bytes(),
    );
    r.ext(
        &Unit {
            flags: ELITE,
            ..unit(3, 2, "Rift Sentinel")
        }
        .bytes(),
    );
    r.ext(
        &Unit {
            flags: ENGAGED,
            ..unit(4, 3, "Foundry Overseer")
        }
        .bytes(),
    );
    let world = r.world();
    let hud = r.hud();
    // 0: nothing at all
    assert!(
        !texts(&world)
            .iter()
            .any(|t| t.text.starts_with("Scrap Drone"))
    );
    // 1: a tag and its marker, no bar
    let t = text(&world, &tag("Dock Hand"));
    assert_eq!((t.x, t.y), (8300.0, 8130.0));
    assert!(has(&world, "!"));
    // 2: a tag ("*" for an elite), a 56-unit bar over the ship and a gold frame
    assert!(has(&world, &format!("{} *", tag("Rift Sentinel"))));
    let bars = rects_of_width(&world, 56.0);
    assert!(bars.contains(&(8272.0, 8070.0, None)), "{bars:?}");
    assert!(!rects_of_width(&world, 60.0).is_empty(), "the elite frame");
    // 3: the compact bar at the top while engaged, and no boss bar
    assert!(has(&hud, "FOUNDRY OVERSEER"));
    assert!(!has(&hud, "SCRAP DRONE") && !has(&hud, "RIFT SENTINEL"));
    // 3 not engaged: no top bar
    r.ext(&unit(4, 3, "Foundry Overseer").bytes());
    assert!(!has(&r.hud(), "FOUNDRY OVERSEER"));
    // 4: a 64-unit bar over it
    r.ext(&vesper().bytes());
    assert!(!rects_of_width(&r.world(), 64.0).is_empty());
}

#[test]
fn a_unit_on_a_ship_follows_it() {
    let mut r = Run::new();
    r.ext(
        &Unit {
            pid: 130,
            attitude: 2,
            ..unit(7, 2, "Dock Hand")
        }
        .bytes(),
    );
    let world = r.world();
    let t = text(&world, "Dock Hand - Lv 5");
    assert_eq!((t.x, t.y, t.follow), (0.0, 30.0, Some(130)));
    assert!(
        rects_of_width(&world, 56.0)
            .iter()
            .all(|(_, _, f)| *f == Some(130))
    );
}

#[test]
fn the_boss_banner_shows_large_and_goes() {
    let mut r = Run::new();
    r.ext(&vesper().bytes());
    r.ext(&vector(BOSS_BANNER));
    assert!(r.played().contains(&"sounds/boss.wav".to_string()));
    let hud = r.hud();
    assert!(has(&hud, "B O S S"));
    assert_eq!(
        texts(&hud).iter().filter(|t| t.text == "VESPER").count(),
        2,
        "the bar and the banner"
    );
    assert!(has(&hud, "The Rift Warden"));
    assert!(
        !has(&r.world(), "Vesper - Lv 20"),
        "no tag under the big name"
    );
    r.run(5_000);
    assert!(!has(&r.hud(), "B O S S"));
    assert!(has(&r.world(), "Vesper - Lv 20"), "the tag is back");
}

#[test]
fn telegraphs_are_drawn_beneath_the_ships_until_they_land() {
    let mut r = Run::new();
    for (id, shape, safe, size, size2) in [
        (0, 1, false, 600, 24),
        (1, 2, false, 600, 60),
        (2, 3, true, 200, 0),
        (3, 4, false, 600, 200),
        (4, 5, false, 600, 120),
    ] {
        r.ext(&telegraph(id, shape, safe, size, size2));
    }
    let under = r.under();
    assert!(lines(&under) > 50, "{}", lines(&under));
    let colors = line_colors(&under);
    assert!(colors.contains(&[0xff, 0x4a, 0x4a, 255]), "danger red");
    assert!(colors.contains(&[0x4a, 0xe0, 0x8a, 255]), "safe green");
    // a cancel removes one; the rest go 300 ms after they land (900 ms)
    r.ext(&[
        0x08, 2, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    assert!(!line_colors(&r.under()).contains(&[0x4a, 0xe0, 0x8a, 255]));
    r.run(1_300);
    assert_eq!(lines(&r.under()), 0);
}

#[test]
fn a_hit_makes_a_spark_and_a_number_unless_numbers_are_off() {
    let mut r = Run::new();
    r.ext(&vesper().bytes());
    r.ext(&vector(HIT));
    let fx = r.take();
    assert!(fx.iter().any(|e| matches!(e, Effect::Burst(_))), "{fx:?}");
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Sound { asset, .. } if asset == "sounds/weak.wav"))
    );
    let world = r.world();
    let n = text(&world, "240");
    assert_eq!(
        (n.x, n.y),
        (8190.0 + 0.0, 7930.0 - 84.0),
        "clear of the overhead bar"
    );
    r.run(2_000);
    assert!(!has(&r.world(), "240"), "the number goes");
    // the zone turns numbers off (`look.numbers` = 0)
    r.settings(&[("look.numbers", "0")]);
    r.ext(&vector(HIT));
    assert!(!has(&r.world(), "240"));
}

#[test]
fn the_xp_bar_sits_at_the_bottom_centre() {
    for (w, h) in [(1440.0, 900.0), (1024.0, 768.0)] {
        let mut r = Run::new();
        r.size = (w, h);
        r.ext(&vector(PROGRESS));
        let hud = r.hud();
        let lv = text(&hud, "Lv 7");
        let bw = (w * 0.3f64).floor().min(360.0);
        let left = ((w - bw) / 2.0).floor();
        assert_eq!((lv.x, lv.y), (left - 8.0, h - 24.0), "{w}");
        assert!(has(&hud, "1,240 / 2,300 XP"));
        assert!(has(&hud, "+35 XP"));
        // a level-up: the toast and its sound
        r.played();
        r.ext(&level_up());
        let hud = r.hud();
        assert!(has(&hud, "L E V E L   U P") && has(&hud, "8"));
        assert!(r.played().contains(&"sounds/levelup.wav".to_string()));
        r.run(4_000);
        assert!(!has(&r.hud(), "L E V E L   U P"));
    }
}

#[test]
fn a_loot_roll_shows_in_its_window() {
    let mut r = Run::new();
    r.ext(&vector(LOOT));
    let hud = r.hud();
    let ws = widgets(&hud);
    match window(&ws, "loot") {
        Kind::Window {
            title, x, closable, ..
        } => {
            assert_eq!(title.as_deref(), Some("Vesper defeated - your share 31%"));
            assert_eq!(*x, 720.0 + 40.0);
            assert!(closable);
        }
        k => panic!("{k:?}"),
    }
    for t in [
        "Points",
        "+155",
        "Rift Shard",
        "WON - rolled 23",
        "needs 35 or less",
        "Wardens Lens",
        "rolled 88",
        "Experience",
        "+620 XP",
    ] {
        assert!(has(&hud, t), "{t}");
    }
    r.widget("loot", Action::Close);
    assert!(widgets(&r.hud()).is_empty());
}

#[test]
fn the_dialogue_answers_with_keys_and_clicks() {
    let mut r = Run::new();
    r.ext(
        &Unit {
            marker: 1,
            attitude: 2,
            ..unit(12, 1, "Quartermaster Ilse")
        }
        .bytes(),
    );
    r.ext(&dialog());
    let hud = r.hud();
    let ws = widgets(&hud);
    match window(&ws, "dialog") {
        Kind::Window { title, .. } => assert_eq!(title.as_deref(), Some("Quartermaster Ilse")),
        k => panic!("{k:?}"),
    }
    match window(&ws, "dialog-options") {
        Kind::List { rows, .. } => {
            let t: Vec<_> = rows.iter().map(|r| r.text.as_str()).collect();
            assert_eq!(
                t,
                [
                    "1  What's in the Rift?",
                    "2  I'll run the lantern.  [Lv 5+]",
                    "3  Goodbye."
                ]
            );
        }
        k => panic!("{k:?}"),
    }
    // a panel is on screen, so the client gives the pack digits
    assert_eq!(count(&hud, |op| matches!(op, DrawOp::Panel { .. })), 1);
    assert!(has(&hud, "Pilot. The Rift is stirring."));
    r.take();
    // 2 is disabled: nothing is sent
    r.key("2");
    assert!(r.sent().is_empty());
    // 1 answers node 1 with the first option
    r.key("1");
    assert_eq!(r.sent(), [vec![0x81, 12, 0, 1, 0, 0]]);
    // a click on the third row
    r.hud();
    r.widget("dialog-options", Action::Pick(3));
    assert_eq!(r.sent(), [vec![0x81, 12, 0, 1, 0, 2]]);
    // the close box closes it
    r.widget("dialog", Action::Close);
    assert_eq!(r.sent(), [vec![0x81, 12, 0, 1, 0, 0xff]]);
    assert!(widgets(&r.hud()).is_empty());
}

#[test]
fn the_dialogue_closes_on_its_own_without_a_pick() {
    let mut r = Run::new();
    r.ext(
        &Unit {
            marker: 1,
            ..unit(12, 1, "Ilse")
        }
        .bytes(),
    );
    r.ext(&dialog());
    r.ext(&remove(12));
    assert!(widgets(&r.hud()).is_empty());
    assert!(r.sent().is_empty());
    // the server closes it
    r.ext(
        &Unit {
            marker: 1,
            ..unit(12, 1, "Ilse")
        }
        .bytes(),
    );
    r.ext(&dialog());
    r.ext(&[0x0b, 12, 0, 0xff, 0xff]);
    assert!(widgets(&r.hud()).is_empty());
    assert!(r.sent().is_empty());
}

#[test]
fn t_talks_to_the_nearest_marked_unit() {
    let mut r = Run::with(|s| s.visible_players = vec![me(), ship(130, 8250.0, 8200.0)]);
    // far away, marked: out of range
    r.ext(
        &Unit {
            marker: 1,
            x: 9500,
            y: 8192,
            ..unit(3, 1, "Far")
        }
        .bytes(),
    );
    // near, unmarked
    r.ext(
        &Unit {
            x: 8200,
            y: 8200,
            ..unit(4, 1, "Plain")
        }
        .bytes(),
    );
    // near, marked, on a ship
    r.ext(
        &Unit {
            marker: 2,
            pid: 130,
            ..unit(7, 1, "Dock Hand")
        }
        .bytes(),
    );
    r.take();
    r.key("T");
    assert_eq!(r.sent(), [vec![0x81, 7, 0, 0xff, 0xff, 0xfe]]);
    // nobody marked in range: a hint, nothing sent
    r.ext(&remove(7));
    r.key("T");
    assert!(r.sent().is_empty());
    assert!(has(&r.hud(), "No one to talk to nearby"));
}

#[test]
fn the_quest_tracker_shows_goals_timers_and_hidden_goals() {
    let mut r = Run::new();
    r.ext(&vector(QUEST));
    let hud = r.hud();
    for t in [
        "The Lantern Run",
        "Hold the buoy while the barge restarts.",
        "[x] Reach the halfway buoy",
        "[ ] Hold the buoy  18/30",
        "[ ] ??? (optional)",
        "Time left  4:12",
    ] {
        assert!(
            has(&hud, t),
            "{t}: {:?}",
            texts(&hud).iter().map(|t| t.text).collect::<Vec<_>>()
        );
    }
    let name = text(&hud, "The Lantern Run");
    assert_eq!((name.x, name.y), (1440.0 - 40.0, (900.0f64 * 0.22).floor()));
    r.run(2_000);
    assert!(has(&r.hud(), "Time left  4:10"));
    r.ext(&[0x0c, 0]);
    assert!(!has(&r.hud(), "The Lantern Run"));
}

#[test]
fn a_title_shows_under_its_players_name() {
    let mut r = Run::new();
    r.ext(&vector(TITLE));
    let world = r.world();
    let t = text(&world, "Lanternkeeper");
    assert_eq!(t.follow, Some(130));
    r.ext(&[0x0d, 0x82, 0, 0]);
    assert!(!has(&r.world(), "Lanternkeeper"));
}

#[test]
fn music_plays_for_engaged_units_at_prominence_3_and_up() {
    let mut r = Run::new();
    r.ext(
        &Unit {
            flags: ENGAGED,
            ..unit(4, 2, "Sentinel")
        }
        .bytes(),
    );
    assert!(r.music().is_empty(), "prominence 2 has none");
    r.ext(
        &Unit {
            flags: ENGAGED,
            ..unit(5, 3, "Overseer")
        }
        .bytes(),
    );
    assert_eq!(r.music(), [Some("sounds/music/elite.ogg".to_string())]);
    r.run(1_000);
    r.ext(&vesper().bytes());
    assert_eq!(r.music(), [Some("sounds/music/boss.ogg".to_string())]);
    r.run(1_000);
    // the boss is defeated: back to the elite's
    r.ext(
        &Unit {
            flags: DEFEATED,
            hp: 0,
            ..vesper()
        }
        .bytes(),
    );
    assert_eq!(r.music(), [Some("sounds/music/elite.ogg".to_string())]);
    r.run(1_000);
    r.ext(&remove(5));
    assert_eq!(r.music(), [None]);
}

#[test]
fn a_unit_with_its_own_track_in_the_pack_plays_it() {
    let mut r = Run::with(|s| {
        s.sounds.insert("sounds/music/vesper.ogg".into());
    });
    r.ext(&vesper().bytes());
    assert_eq!(r.music(), [Some("sounds/music/vesper.ogg".to_string())]);
}

#[test]
fn music_can_be_turned_off() {
    let mut r = Run::new();
    r.settings(&[("look.music", "0")]);
    r.ext(&vesper().bytes());
    assert!(r.music().is_empty());
}

#[test]
fn the_look_moves_and_restyles_the_boss_bar() {
    let mut r = Run::new();
    r.settings(&[("look.bar_anchor", "bc,0,-60"), ("look.hostile", "#00ff00")]);
    r.ext(&vesper().bytes());
    let hud = r.hud();
    let name = text(&hud, "VESPER");
    // a 480-unit box at the bottom centre, 60 up
    assert_eq!((name.x, name.y), (480.0, 900.0 - 40.0 - 8.0 - 60.0 + 2.0));
    // bad values fall back to the defaults
    r.settings(&[("look.bar_anchor", "middle"), ("look.bar_style", "zigzag")]);
    let hud = r.hud();
    assert_eq!(text(&hud, "VESPER").y, 34.0);
}

#[test]
fn shields_enrage_and_defeat_show_on_the_bar() {
    let mut r = Run::new();
    r.ext(
        &Unit {
            flags: ENGAGED | SHIELDED,
            ..vesper()
        }
        .bytes(),
    );
    assert!(
        !rects_of_width(&r.hud(), 482.0).is_empty(),
        "the shield outline"
    );
    r.ext(
        &Unit {
            flags: ENGAGED | 4,
            ..vesper()
        }
        .bytes(),
    );
    assert!(has(&r.hud(), "ENRAGED"));
    r.ext(
        &Unit {
            flags: DEFEATED,
            hp: 0,
            ..vesper()
        }
        .bytes(),
    );
    assert!(has(&r.hud(), "DEFEATED"));
}

#[test]
fn leaving_the_arena_drops_everything() {
    let mut r = Run::new();
    r.ext(&vesper().bytes());
    r.ext(&vector(QUEST));
    r.ext(&vector(LOOT));
    r.ext(&telegraph(0, 3, false, 200, 0));
    let o = r.script.call("on_arena_leave", &[], r.now);
    r.keep(o);
    assert!(texts(&r.hud()).is_empty());
    assert!(texts(&r.world()).is_empty());
    assert_eq!(lines(&r.under()), 0);
}

#[test]
fn malformed_and_unknown_messages_change_nothing() {
    let mut r = Run::new();
    let mut bad = vesper().bytes();
    bad[10] = 5; // prominence 5
    r.ext(&bad);
    r.ext(&[0x0e, 1, 2, 3]);
    r.ext(&[0x06]);
    assert!(texts(&r.hud()).is_empty());
    assert!(texts(&r.world()).is_empty());
}

#[test]
fn at_most_32_units_are_kept() {
    let mut r = Run::new();
    for id in 0..40u16 {
        r.ext(
            &Unit {
                x: 8000 + id * 10,
                ..unit(id, 1, "Drone")
            }
            .bytes(),
        );
    }
    let world = r.world();
    assert_eq!(
        texts(&world)
            .iter()
            .filter(|t| t.text == "Drone - Lv 5")
            .count(),
        32
    );
}

/// The issue's load: 24 units, 4 telegraphs, a dialogue and a loot window,
/// with hits landing, drawn at 10 a second for three seconds. Every hook run
/// stays within the client's limits (the script's budget, 1000 drawing
/// calls, 256 keys).
#[test]
fn the_drawing_stays_within_its_limits_under_load() {
    let mut r = Run::new();
    for id in 0..24u16 {
        let prominence = (id % 5) as u8;
        let flags = if prominence >= 3 {
            ENGAGED
        } else if id % 7 == 0 {
            ELITE
        } else {
            0
        };
        r.ext(
            &Unit {
                x: 7800 + (id % 6) * 140,
                y: 7900 + (id / 6) * 140,
                flags,
                hp: 600 + u32::from(id) * 10,
                marker: (id % 4) as u8,
                phases: if prominence == 4 { 3 } else { 0 },
                phase: if prominence == 4 { 1 } else { 0 },
                notches: if prominence == 4 {
                    vec![20000, 40000]
                } else {
                    Vec::new()
                },
                ..unit(id, prominence, "Raider Gunship")
            }
            .bytes(),
        );
    }
    for (id, shape, size2) in [(0, 2, 90), (1, 3, 0), (2, 4, 300), (3, 5, 160)] {
        r.ext(&telegraph(id, shape, false, 600, size2));
    }
    r.ext(
        &Unit {
            marker: 1,
            ..unit(12, 1, "Ilse")
        }
        .bytes(),
    );
    r.ext(&dialog());
    r.ext(&vector(LOOT));
    r.ext(&vector(QUEST));
    r.ext(&vector(PROGRESS));
    for step in 0..30u64 {
        r.ext(&vector(HIT));
        r.run(100);
        for layer in [Layer::Under, Layer::World, Layer::Hud] {
            let o = r.script.draw(layer, r.screen(), r.now);
            assert!(o.result.is_ok(), "{step} {layer:?}: {o:?}");
            let draws = o
                .effects
                .iter()
                .filter(|e| matches!(e, Effect::Draw { .. }))
                .count();
            assert!(draws < 1000, "{layer:?}: {draws}");
        }
    }
}

#[test]
fn the_preview_plays_without_a_zone() {
    let mut r = Run::new();
    r.key("F9");
    r.run(11_000);
    let played = r.played();
    for s in ["boss", "weak", "dialog", "quest", "levelup", "loot"] {
        assert!(
            played.contains(&format!("sounds/{s}.wav")),
            "{s}: {played:?}"
        );
    }
    // nothing is sent to the zone, not even by answering the preview's dialogue
    r.key("T");
    r.key("1");
    assert!(r.sent().is_empty());
    r.run(25_000);
    assert!(texts(&r.hud()).is_empty());
}

/// The spec allows 16 telegraphs and 16 markers at once. However many there
/// are, of whatever shape, the under hook stays within its 1000 drawing
/// calls and still draws every one of them (each has its origin square).
#[test]
fn sixteen_telegraphs_of_any_shape_fit_the_draw_limit() {
    // shape, width (size2): line, lane, circle, ring, a wide cone
    for (shape, size2) in [(1, 300), (2, 300), (3, 0), (4, 500), (5, 300)] {
        for markers in [false, true] {
            let mut r = Run::new();
            for id in 0..16u8 {
                r.ext(&telegraph(id, shape, id % 2 == 0, 1000, size2));
                if markers {
                    r.ext(&zone_marker(id, 8000 + u16::from(id) * 20, 8100, 400));
                }
            }
            r.run(500);
            let under = r.under();
            assert!(
                under.len() <= 900,
                "shape {shape}, markers {markers}: {}",
                under.len()
            );
            assert_eq!(
                rects_of_width(&under, 6.0).len(),
                16,
                "shape {shape}, markers {markers}: every telegraph is drawn"
            );
            if markers {
                // each marker's diamond: four lines, the last keyed
                assert!(lines(&under) >= 16 * 4 + 16, "shape {shape}");
            }
        }
    }
}

/// A mix of shapes as a zone might send them, landing and replaced while
/// they draw: the hook never errs, and a lone telegraph keeps its detail.
#[test]
fn telegraph_detail_drops_only_as_the_count_grows() {
    let mut r = Run::new();
    r.ext(&telegraph(0, 3, false, 600, 0));
    let one = lines(&r.under());
    assert!(one >= 100, "a lone circle has its full fill: {one}");
    for id in 1..16u8 {
        let shape = 1 + id % 5;
        let size2 = [0, 200, 200, 0, 400, 160][usize::from(shape)];
        r.ext(&telegraph(id, shape, false, 900, size2));
    }
    let many = r.under();
    assert!(many.len() <= 900, "{}", many.len());
    assert_eq!(rects_of_width(&many, 6.0).len(), 16);
    // they land and go; the detail comes back with the room
    r.run(2_000);
    r.ext(&telegraph(0, 3, false, 600, 0));
    assert_eq!(lines(&r.under()), one);
}

/// A title goes when its player leaves the arena (the stat box's list no
/// longer has them); while the box is hidden (an empty list) titles stay.
#[test]
fn a_title_goes_when_its_player_leaves_the_arena() {
    let listed = |pid: i64| Listed {
        pid,
        name: format!("Ship{pid}"),
        ..Listed::default()
    };
    let mut r = Run::new();
    r.script
        .api()
        .update(|s| s.players = vec![listed(ME), listed(130)]);
    r.ext(&vector(TITLE));
    r.run(1_500);
    assert!(has(&r.world(), "Lanternkeeper"));
    r.script.api().update(|s| s.players.clear());
    r.run(1_500);
    assert!(
        has(&r.world(), "Lanternkeeper"),
        "a hidden stat box drops nothing"
    );
    r.script.api().update(|s| s.players = vec![listed(ME)]);
    r.run(1_500);
    assert!(!has(&r.world(), "Lanternkeeper"), "130 left");
}
