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

/// An image the under hook drew: its key, box and the part of the image.
#[derive(Debug)]
struct Shape {
    key: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    src: Option<[f64; 4]>,
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    sends: Vec<Vec<u8>>,
    bursts: Vec<Layer>,
    /// Each burst's particle count, in the order of `bursts`.
    burst_counts: Vec<u32>,
    hud_draws: usize,
    /// What the last run of the under hook drew: each shape's key.
    under: Vec<String>,
    /// Each shape's `follow`, x and y, in the order of `under`.
    under_at: Vec<(Option<u16>, f64, f64)>,
    /// The images among them.
    under_shapes: Vec<Shape>,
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
            burst_counts: Vec::new(),
            hud_draws: 0,
            under: Vec::new(),
            under_at: Vec::new(),
            under_shapes: Vec::new(),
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
                Effect::Burst(b) => {
                    self.bursts.push(b.layer);
                    self.burst_counts.push(b.count);
                }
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
            self.under_shapes = o
                .effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Draw {
                        style,
                        op: DrawOp::Image { x, y, w, h, .. },
                        ..
                    } => Some(Shape {
                        key: style
                            .as_ref()
                            .and_then(|s| s.key.clone())
                            .unwrap_or_default(),
                        x: *x,
                        y: *y,
                        w: w.unwrap_or(f64::NAN),
                        h: h.unwrap_or(f64::NAN),
                        src: style.as_ref().and_then(|s| s.src),
                    }),
                    _ => None,
                })
                .collect();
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
    // Flames draw the most: a halo and the band's narrow bands.
    let bands = flame_spans(&mut r, "flame_bands", 64.0 + 6.0).len();
    assert!(
        r.under.len() <= 8 * (1 + bands) + 16,
        "{} shapes",
        r.under.len()
    );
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

/// The pack's `flame_pieces(w)` or `flame_bands(w)`: { x in the strip, width }.
fn flame_spans(r: &mut Run, f: &str, w: f64) -> Vec<(f64, f64)> {
    let o = r.script.call(f, &[Value::Number(w)], r.now);
    let got = o.result.unwrap_or_else(|e| panic!("{f}({w}): {e:?}"));
    let Some(Value::Array(list)) = got.first() else {
        panic!("{f}({w}): {got:?}");
    };
    list.iter()
        .map(|p| match p {
            Value::Array(p) => match (&p[0], &p[1]) {
                (Value::Number(x), Value::Number(n)) => (*x, *n),
                _ => panic!("{p:?}"),
            },
            _ => panic!("{p:?}"),
        })
        .collect()
}

/// Flames are a band of fire standing on the name, drawn pixel for pixel:
/// pieces of the strip side by side from just before the name to just after
/// it, its base on the letters' tops and rising about a letter's height above
/// them. Each piece is drawn as narrow bands of 8 to 16 pixels, each at
/// exactly its own size, each on its own frame, and some away from the
/// name's ends from the strip's mirrored copy, so the fire never flickers in
/// step.
#[test]
fn flames_are_the_strip_tiled_pixel_for_pixel_along_the_name() {
    for (w, pieces) in [
        (40.0, 2usize),
        (112.0, 2),
        (230.0, 2),
        (250.0, 3),
        (300.0, 3),
        (520.0, 5),
    ] {
        let mut r = Run::new(vec![pilot_w(2, 0.0, 0.0, w)]);
        r.ext(&entries(ALL, &[(2, 1)]));
        r.run(1000);
        let strip = flame_spans(&mut r, "flame_pieces", w + 6.0);
        assert_eq!(strip.len(), pieces, "a {w}-pixel name: {strip:?}");
        // The strip's own ends at the name's ends.
        assert_eq!(strip[0].0, 0.0);
        assert_eq!(strip[pieces - 1].0 + strip[pieces - 1].1, 256.0);
        assert_eq!(strip.iter().map(|p| p.1).sum::<f64>(), w + 6.0);
        if pieces == 2 {
            // Each end of the strip keeps at least a third of the band.
            let third = ((w + 6.0) / 3.0).floor();
            assert!(strip.iter().all(|p| p.1 >= third), "{strip:?}");
        }
        // The narrow bands split the pieces, 8 to 16 pixels each.
        let bands = flame_spans(&mut r, "flame_bands", w + 6.0);
        let mut at = 0;
        for (sx, n) in &strip {
            let mut x = *sx;
            while x < sx + n {
                let (bx, bn) = bands[at];
                assert_eq!(bx, x, "{bands:?}");
                assert!(bn <= 16.0 && x + bn <= sx + n, "{bands:?}");
                assert!(bn >= 8.0 || bn == *n, "{bands:?}");
                x += bn;
                at += 1;
            }
        }
        assert_eq!(at, bands.len());
        let mut frames = std::collections::BTreeSet::new();
        let (mut mixed, mut mirrored) = (false, false);
        for _ in 0..20 {
            r.run(80);
            let band: Vec<&Shape> = r
                .under_shapes
                .iter()
                .filter(|s| s.key.starts_with("2:f"))
                .collect();
            assert_eq!(band.len(), bands.len(), "a {w}-pixel name: {band:?}");
            // The label is at (12, 12) from the ship, w by 12.
            let mut x = 12.0 - 3.0;
            for (i, s) in band.iter().enumerate() {
                let [sx, sy, sw, sh] = s.src.expect("a piece of the strip");
                assert_eq!((s.w, s.h), (sw, sh), "drawn at its own size: {s:?}");
                assert_eq!(sh, 27.0);
                assert_eq!(sy % 27.0, 0.0, "a whole frame: {s:?}");
                assert_eq!(s.x, x, "side by side: {s:?}");
                // The label's top is at 12: the band's base 5 below it, on the
                // lowercase letters' tops, and its top 22 above it.
                assert_eq!(s.y + s.h, 12.0 + 5.0, "its base on the letters: {s:?}");
                assert_eq!(s.y, 12.0 - 22.0, "rising above the name: {s:?}");
                // Its own columns of the strip, or the same mirrored.
                let (bx, bn) = bands[i];
                assert_eq!(sw, bn, "{s:?}");
                if sx != bx {
                    assert_eq!(sx, 512.0 - bx - bn, "mirrored: {s:?}");
                    assert!(i > 0 && i + 1 < band.len(), "not at an end: {s:?}");
                    mirrored = true;
                }
                x += sw;
                frames.insert(sy as i64 / 27);
            }
            assert_eq!(
                x,
                12.0 + w + 3.0,
                "from just before the name to just after it"
            );
            let first = band[0].src.unwrap()[1];
            mixed |= band.iter().any(|s| s.src.unwrap()[1] != first);
        }
        assert!(frames.len() >= 6, "the frames turn over: {frames:?}");
        if bands.len() >= 3 {
            assert!(mixed, "a {w}-pixel name's bands flicker out of step");
            assert!(mirrored, "a {w}-pixel name has mirrored bands");
        }
    }
}

/// A band's frame changes only when the pack draws, every 80 ms step. Each
/// band holds a frame mostly one step, now and then two, so the fire has no
/// steady beat: about 11 frames a second, and the bands on different frames.
#[test]
fn a_flame_bands_frames_turn_over_unevenly() {
    let mut r = Run::new(vec![pilot_w(2, 0.0, 0.0, 200.0)]);
    r.ext(&entries(ALL, &[(2, 1)]));
    r.run(1000);
    let n = flame_spans(&mut r, "flame_bands", 206.0).len();
    let mut last: Vec<Option<f64>> = vec![None; n];
    let mut since = vec![0u32; n];
    let mut holds: Vec<Vec<u32>> = vec![Vec::new(); n];
    for _ in 0..100 {
        r.run(80);
        let band: Vec<&Shape> = r
            .under_shapes
            .iter()
            .filter(|s| s.key.starts_with("2:f"))
            .collect();
        assert_eq!(band.len(), n);
        for (i, s) in band.iter().enumerate() {
            let y = s.src.unwrap()[1];
            since[i] += 1;
            if last[i] != Some(y) {
                if last[i].is_some() {
                    holds[i].push(since[i]);
                }
                since[i] = 0;
                last[i] = Some(y);
            }
        }
    }
    for (i, h) in holds.iter().enumerate() {
        // The first hold began before the samples did.
        let whole = &h[1..];
        assert!(whole.iter().all(|s| (1..=2).contains(s)), "band {i}: {h:?}");
        assert!(
            whole.contains(&1) && whole.contains(&2),
            "band {i}: uneven holds: {h:?}"
        );
        let fps = whole.len() as f64 / (whole.iter().sum::<u32>() as f64 * 0.08);
        assert!(
            (10.0..=12.5).contains(&fps),
            "band {i}: {fps} frames a second"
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
    let bands = flame_spans(&mut r, "flame_bands", 198.0).len();
    assert_eq!(
        r.under.len(),
        8 * (1 + bands) + 16,
        "8 halos, 8 flames of {bands} bands, 16 glows"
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

/// A short name's flames send up fewer embers, so its few pixels of fire
/// aren't lost among sparks; a long name's send the most, 6 a burst.
#[test]
fn a_short_names_flames_send_fewer_embers() {
    for (w, most) in [(24.0, 1u32), (60.0, 3), (200.0, 6)] {
        let mut r = Run::new(vec![pilot_w(2, 0.0, 0.0, w)]);
        r.ext(&entries(ALL, &[(2, 1)]));
        r.run(3000);
        assert!(!r.burst_counts.is_empty(), "embers for a {w}-wide name");
        assert!(
            r.burst_counts.iter().all(|&n| n >= 1 && n <= most),
            "a {w}-wide name: {:?}",
            r.burst_counts
        );
        assert!(
            r.burst_counts.contains(&most),
            "a {w}-wide name: {:?}",
            r.burst_counts
        );
    }
}
