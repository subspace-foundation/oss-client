#![cfg(feature = "lua")]
//! The `foundation.name-fx` example pack (`examples/name-fx`, spec page
//! `name-effects`) run against the client API with a pretend clock: it asks
//! the zone for the table, draws only round the labels of players who wear
//! an effect and only on the under layer, keeps to its budget, takes an
//! effect off when the zone says so, and ignores malformed `DATA`. Its
//! decoder passes the spec's vectors (`vectors/name-effects/`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const IDX: u16 = 3;
const HELLO: u8 = 0x01;
const ALL: u8 = 0x11;
const SET: u8 = 0x12;

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/name-fx")
}

/// The pack's script and its images, by pack path.
fn pack() -> (Vec<u8>, BTreeMap<String, Vec<u8>>) {
    let dir = example();
    let source = std::fs::read(dir.join("scripts/main.lua")).unwrap();
    let mut files = BTreeMap::new();
    for e in std::fs::read_dir(dir.join("assets/img")).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        files.insert(format!("assets/img/{name}"), std::fs::read(&path).unwrap());
    }
    (source, files)
}

/// The camera is at (8192, 8192) on a 640 by 480 screen at a zoom of 1, so
/// world x 8192 + d is HUD x 320 + d.
fn screen() -> Screen {
    Screen {
        camera_x: 8192.0,
        camera_y: 8192.0,
        ..Screen::new(640.0, 480.0, 1.0)
    }
}

/// A ship on screen `dx`, `dy` world pixels from the camera, with its name
/// label beside it as the client draws it.
fn pilot(pid: i64, dx: f64, dy: f64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(format!("Pilot{pid}")),
        ship: Some(1),
        freq: Some(0),
        x: Some(8192.0 + dx),
        y: Some(8192.0 + dy),
        on_screen: Some(true),
        rotation: Some(0),
        label: Some([320.0 + dx + 12.0, 240.0 + dy + 12.0, 64.0, 12.0]),
        ..Player::default()
    }
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    sends: Vec<Vec<u8>>,
    bursts: Vec<Layer>,
    hud_draws: usize,
    /// What the last run of the under hook drew: each shape's key.
    under: Vec<String>,
    /// Each shape's `follow`, x and y, in the order of `under`.
    under_at: Vec<(Option<u16>, f64, f64)>,
}

impl Run {
    fn new(visible: Vec<Player>) -> Self {
        let (source, files) = pack();
        // The client knows each image's size from its PNG header.
        let images = files
            .iter()
            .map(|(path, png)| {
                let n = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
                (path.clone(), (n(16), n(20)))
            })
            .collect();
        let api = ClientApi::new(ClientState {
            pack_idx: IDX,
            me: Some(pilot(1, 0.0, 0.0)),
            visible_players: visible,
            arena_name: Some("Arena One".into()),
            api_version: 2,
            images,
            ..ClientState::default()
        });
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (script, load) = Script::load(api, &source, files, limits, 0);
        assert!(load.result.is_ok(), "{load:?}");
        let mut run = Self {
            script,
            now: 0,
            sends: Vec::new(),
            bursts: Vec::new(),
            hud_draws: 0,
            under: Vec::new(),
            under_at: Vec::new(),
        };
        run.take(&load);
        run
    }

    fn take(&mut self, o: &Outcome) {
        assert!(o.result.is_ok(), "{o:?}");
        for e in &o.effects {
            match e {
                Effect::Send { pack_idx, payload } => {
                    assert_eq!(*pack_idx, IDX);
                    self.sends.push(payload.clone());
                }
                Effect::Burst(b) => self.bursts.push(b.layer),
                Effect::Draw { layer, .. } => assert_ne!(*layer, Layer::World),
                _ => {}
            }
        }
    }

    /// Runs the client for `ms` milliseconds: the timers, then the HUD and
    /// under hooks every 10 ms, as the client does on each tick.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.tick(0.01, self.now);
            self.take(&o);
            let o = self.script.advance_to(self.now);
            self.take(&o);
            let o = self.script.draw(Layer::Hud, screen(), self.now);
            self.take(&o);
            self.hud_draws += o
                .effects
                .iter()
                .filter(|e| matches!(e, Effect::Draw { .. }))
                .count();
            let o = self.script.draw(Layer::Under, screen(), self.now);
            self.take(&o);
            (self.under, self.under_at) = o
                .effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Draw { layer, style, op } => {
                        assert_eq!(*layer, Layer::Under);
                        let key = style.as_ref().and_then(|s| s.key.clone());
                        let (x, y) = match op {
                            DrawOp::Image { x, y, .. } => (*x, *y),
                            _ => (f64::NAN, f64::NAN),
                        };
                        let follow = style.as_ref().and_then(|s| s.follow);
                        Some((key.expect("every shape is keyed"), (follow, x, y)))
                    }
                    _ => None,
                })
                .unzip();
        }
    }

    fn ext(&mut self, payload: &[u8]) {
        let o = self.script.ext(payload, self.now);
        self.take(&o);
    }

    /// The pids whose effect the under hook drew, from its shapes' keys
    /// (`<pid>:<part>`).
    fn drawn(&self) -> Vec<i64> {
        let mut pids: Vec<i64> = self
            .under
            .iter()
            .map(|k| k.split(':').next().unwrap().parse().unwrap())
            .collect();
        pids.dedup();
        pids.sort_unstable();
        pids.dedup();
        pids
    }
}

/// `(pid, effect)` entries as the wire has them.
fn entries(kind: u8, list: &[(u16, u8)]) -> Vec<u8> {
    let mut out = vec![kind, list.len() as u8];
    for &(pid, fx) in list {
        out.extend_from_slice(&pid.to_le_bytes());
        out.push(fx);
    }
    out
}

/// Started inside an arena, the pack asks for the table once; it draws
/// round wearers' labels only, on the under layer only, with particles on
/// the under layer; an effect taken off fades away.
#[test]
fn it_asks_for_the_table_and_draws_round_wearers_only() {
    let mut r = Run::new(vec![
        pilot(1, 0.0, 0.0),
        pilot(2, 100.0, 0.0),
        pilot(3, -100.0, 60.0),
        pilot(4, 0.0, -80.0),
    ]);
    r.run(100);
    assert_eq!(r.sends, [vec![HELLO]], "one HELLO, in the first step");
    assert!(r.under.is_empty(), "nothing is drawn before the table");

    // Pilot 2 wears flames, 3 electric arcs, 9 (not on screen) frost.
    r.ext(&entries(ALL, &[(2, 1), (3, 4), (9, 5)]));
    r.run(1000);
    assert_eq!(r.drawn(), [2, 3]);
    assert_eq!(r.hud_draws, 0, "nothing on the HUD");
    assert!(!r.bursts.is_empty(), "particles");
    assert!(
        r.bursts.iter().all(|l| *l == Layer::Under),
        "{:?}",
        r.bursts
    );
    assert!(
        r.bursts.len() <= 8,
        "at most 7 bursts a second: {}",
        r.bursts.len()
    );
    assert_eq!(r.sends.len(), 1, "no more HELLOs");

    // Pilot 2 takes it off: it fades out within half a second.
    r.ext(&entries(SET, &[(2, 0)]));
    r.run(100);
    assert_eq!(r.drawn(), [2, 3], "still fading");
    r.run(600);
    assert_eq!(r.drawn(), [3]);

    // A new ALL replaces the table.
    r.ext(&entries(ALL, &[(4, 6)]));
    r.run(1000);
    assert_eq!(r.drawn(), [4]);
}

/// `DATA` the spec calls malformed or truncated changes nothing.
#[test]
fn malformed_data_changes_nothing() {
    let mut r = Run::new(vec![pilot(2, 100.0, 0.0), pilot(3, -100.0, 60.0)]);
    r.ext(&entries(ALL, &[(2, 2)]));
    r.run(1000);
    assert_eq!(r.drawn(), [2]);
    for bad in [
        entries(ALL, &[(3, 1), (3, 2)]), // a pid twice
        entries(ALL, &[(3, 0)]),         // effect 0 in ALL
        entries(SET, &[]),               // an empty SET
        entries(SET, &[(0xFFFF, 1)]),    // pid 0xFFFF
        vec![SET, 2, 3, 0, 1],           // a missing entry
        vec![ALL],                       // no count
        vec![0x7F, 0],                   // an unknown message
    ] {
        r.ext(&bad);
        r.run(100);
        assert_eq!(r.drawn(), [2], "{bad:?}");
    }
}

/// Thirty wearers on screen: the full effect on the 8 nearest the middle of
/// the screen, a glow alone on the next 16, nothing on the rest.
#[test]
fn it_keeps_to_its_budget() {
    let mut visible = Vec::new();
    let mut worn = Vec::new();
    for i in 0..30u16 {
        // Pilot 10 is nearest the middle, 39 the farthest.
        visible.push(pilot(i64::from(10 + i), f64::from(i) * 8.0, 0.0));
        worn.push((10 + i, (i % 6 + 1) as u8));
    }
    let mut r = Run::new(visible);
    r.ext(&entries(ALL, &worn));
    r.run(1000);
    assert_eq!(r.drawn(), (10..34).collect::<Vec<_>>(), "24 names at most");
    let halo_only = |pid: i64| {
        let keys: Vec<&String> = r
            .under
            .iter()
            .filter(|k| k.starts_with(&format!("{pid}:")))
            .collect();
        keys.len() == 1 && keys[0].ends_with(":h")
    };
    assert!((10..18).all(|p| !halo_only(p)), "{:?}", r.under);
    assert!((18..34).all(halo_only), "{:?}", r.under);
    // Flames draw the most: a halo and at most 7 tongues.
    assert!(r.under.len() <= 8 * 8 + 16, "{} shapes", r.under.len());
    // Every shape follows its own name's ship, placed relative to it.
    for (key, (follow, x, _)) in r.under.iter().zip(&r.under_at) {
        let pid: u16 = key.split(':').next().unwrap().parse().unwrap();
        assert_eq!(*follow, Some(pid), "{key}");
        assert!(x.abs() < 200.0, "{key} at {x}: relative to its ship");
    }
}

/// A label that drops out of the nearest 24 while still on screen fades out
/// at its ship: its shapes follow the ship, so they move with it.
#[test]
fn a_label_leaving_the_nearest_24_fades_at_its_ship() {
    let mut visible = Vec::new();
    let mut worn = Vec::new();
    for i in 0..24u16 {
        visible.push(pilot(i64::from(10 + i), f64::from(i) * 8.0, 0.0));
        worn.push((10 + i, 1));
    }
    worn.push((99, 1));
    let mut r = Run::new(visible.clone());
    r.ext(&entries(ALL, &worn));
    r.run(1000);
    assert!(r.drawn().contains(&33), "the 24th nearest is drawn");
    // Pilot 99 comes in at the middle, so 33 is 25th and starts to fade.
    visible.push(pilot(99, 0.0, 0.0));
    r.script.api().update(|s| s.visible_players = visible);
    r.run(100);
    assert!(r.drawn().contains(&33), "fading");
    let fading: Vec<_> = r
        .under
        .iter()
        .zip(&r.under_at)
        .filter(|(k, _)| k.starts_with("33:"))
        .map(|(_, at)| at.0)
        .collect();
    assert!(!fading.is_empty());
    assert!(fading.iter().all(|f| *f == Some(33)), "{fading:?}");
    r.run(600);
    assert!(!r.drawn().contains(&33), "faded out");
    assert!(r.drawn().contains(&99));
}

/// A pilot whose label is `w` world pixels wide, at (12, 12) from its ship.
fn pilot_w(pid: i64, dx: f64, dy: f64, w: f64) -> Player {
    Player {
        label: Some([320.0 + dx + 12.0, 240.0 + dy + 12.0, w, 12.0]),
        ..pilot(pid, dx, dy)
    }
}

/// Flames are separate tongues that roll along the top of the name and back:
/// each one crosses most of the name both ways, keeps within it, and its
/// base stays on the letters' tops.
#[test]
fn flames_roll_along_the_name_and_back() {
    let mut r = Run::new(vec![pilot_w(2, 0.0, 0.0, 112.0)]);
    r.ext(&entries(ALL, &[(2, 1)]));
    r.run(1000);
    let tongues: Vec<String> = r
        .under
        .iter()
        .filter(|k| k.starts_with("2:f"))
        .cloned()
        .collect();
    assert_eq!(tongues.len(), 7, "one tongue for each 15 pixels, at most 7");
    // The label is at (12, 12) from the ship, 112 by 12.
    let mut seen: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    for _ in 0..100 {
        r.run(80);
        for (k, (_, x, y)) in r.under.iter().zip(&r.under_at) {
            if k.starts_with("2:f") {
                seen.entry(k.clone()).or_default().push((*x, *y));
            }
        }
    }
    for (k, at) in &seen {
        assert_eq!(at.len(), 100, "{k} is drawn every step");
        // x is the tongue's left: its middle is half a tongue (7.5) in.
        let mid: Vec<f64> = at.iter().map(|(x, _)| x + 7.5).collect();
        let (lo, hi) = mid
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &m| (a.min(m), b.max(m)));
        assert!(
            lo >= 12.0 && hi <= 12.0 + 112.0,
            "{k} keeps to the name: {lo}..{hi}"
        );
        assert!(
            hi - lo > 112.0 * 0.8,
            "{k} crosses most of the name: {lo}..{hi}"
        );
        let right = mid.windows(2).any(|w| w[1] > w[0] + 1.0);
        let left = mid.windows(2).any(|w| w[1] < w[0] - 1.0);
        assert!(right && left, "{k} rolls both ways");
        // Its bottom is a little below the label's top, behind the letters.
        let bottom: Vec<f64> = at.iter().map(|(_, y)| y + 25.0).collect();
        assert!(
            bottom
                .iter()
                .all(|b| (b - (12.0 + 12.0 * 0.45)).abs() < 1e-9),
            "{k}: {bottom:?}"
        );
    }
}

/// The client allows 256 keyed shapes in one hook call: eight names of the
/// longest label, all in flames, and sixteen glows stay well within it.
#[test]
fn the_longest_flaming_names_stay_within_the_client_caps() {
    let mut visible = Vec::new();
    let mut worn = Vec::new();
    for i in 0..24u16 {
        // 24 characters of 8 pixels: longer than any name.
        visible.push(pilot_w(i64::from(10 + i), f64::from(i) * 8.0, 0.0, 192.0));
        worn.push((10 + i, 1));
    }
    let mut r = Run::new(visible);
    r.ext(&entries(ALL, &worn));
    r.run(1000);
    assert_eq!(r.drawn().len(), 24);
    assert_eq!(
        r.under.len(),
        8 * 8 + 16,
        "8 halos and 56 tongues, 16 glows"
    );
    assert!(r.under.len() <= 256);
}

/// The spec's decode vectors through the pack's own decoder (`decode`, a
/// global): every message it accepts, and every error, as the spec has it.
#[test]
fn the_decoder_passes_the_spec_vectors() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/name-effects/messages.json");
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut r = Run::new(Vec::new());
    let mut n = 0;
    for case in file["cases"].as_array().unwrap() {
        if case["op"] != "decode" {
            continue;
        }
        n += 1;
        let id = case["id"].as_str().unwrap();
        let hex = case["input"]["payload_hex"].as_str().unwrap();
        let payload: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let o = r.script.call("decode", &[Value::String(payload)], r.now);
        let got = o.result.unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let want = &case["expect"];
        if let Some(err) = want.get("error") {
            assert_eq!(got.first(), Some(&Value::Nil), "{id}");
            assert_eq!(got.get(1).and_then(Value::as_str), err.as_str(), "{id}");
            continue;
        }
        let ok = &want["ok"];
        let Some(Value::Object(m)) = got.first() else {
            panic!("{id}: {got:?}");
        };
        assert_eq!(
            m.get("msg").and_then(Value::as_str),
            ok["msg"].as_str(),
            "{id}"
        );
        let entries: Vec<(f64, f64)> = match m.get("entries") {
            None => Vec::new(),
            Some(Value::Array(list)) => list
                .iter()
                .map(|e| match e {
                    Value::Object(e) => (e["pid"].as_f64().unwrap(), e["effect"].as_f64().unwrap()),
                    _ => panic!("{id}: {e:?}"),
                })
                .collect(),
            Some(Value::Object(o)) if o.is_empty() => Vec::new(),
            Some(other) => panic!("{id}: {other:?}"),
        };
        let want_entries: Vec<(f64, f64)> = ok
            .get("entries")
            .and_then(|e| e.as_array())
            .map(|list| {
                list.iter()
                    .map(|e| (e["pid"].as_f64().unwrap(), e["effect"].as_f64().unwrap()))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(entries, want_entries, "{id}");
    }
    assert_eq!(n, 19, "decode cases");
}
