#![cfg(feature = "lua")]
//! The Escort HUD pack (`examples/escort-hud`) against the client API with a
//! pretend clock, fed game-hud 0.2.0 `DATA` as a zone sends it.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen, UiEvent};
use oss_sandbox::graphics::Style;
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const NONE: u16 = 0xFFFF;
const MINE: [u8; 4] = [0xff, 0xd8, 0x4d, 255];
const OTHERS: [u8; 4] = [0x5e, 0xa8, 0xff, 255];
const RED: [u8; 4] = [0xff, 0x5a, 0x5a, 255];
const AMBER: [u8; 4] = [0xff, 0xa0, 0x40, 255];

fn pack_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/escort-hud")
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

/// The camera is at (8192, 8192) on a 1280 by 800 screen at a zoom of 1.
fn screen() -> Screen {
    Screen {
        camera_x: 8192.0,
        camera_y: 8192.0,
        ..Screen::new(1280.0, 800.0, 1.0)
    }
}

/// The player: pid 1 on freq 0, at the camera.
fn me() -> Player {
    Player {
        pid: Some(1),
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

struct Run {
    script: Script<ClientApi>,
    now: u64,
    effects: Vec<Effect>,
    hud: Vec<Effect>,
    world: Vec<Effect>,
}

impl Run {
    fn new() -> Self {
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
        let api = ClientApi::new(ClientState {
            pack_idx: 1,
            me: Some(me()),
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
        let (script, load) = Script::load(api, &source, all, limits, 0);
        let mut run = Self {
            script,
            now: 0,
            effects: Vec::new(),
            hud: Vec::new(),
            world: Vec::new(),
        };
        run.keep(load);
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

    fn draws(&mut self, layer: Layer) -> Vec<Effect> {
        let o = self.script.draw(layer, screen(), self.now);
        assert!(o.result.is_ok(), "{o:?}");
        let (draws, rest): (Vec<_>, Vec<_>) = o
            .effects
            .into_iter()
            .partition(|e| matches!(e, Effect::Draw { .. }));
        self.effects.extend(rest);
        draws
    }

    /// Runs for `ms`: a tick every 10 ms, the draw hooks every 100 ms.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.tick(0.01, self.now);
            self.keep(o);
            if self.now.is_multiple_of(100) {
                self.hud = self.draws(Layer::Hud);
                self.world = self.draws(Layer::World);
            }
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

    fn take(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }
}

// ---- game-hud 0.2.0 payloads, from the spec's layouts ----

fn state(
    phase: u8,
    round: u16,
    ms: u32,
    flags: u8,
    objective: &str,
    rows: &[(u16, i32)],
) -> Vec<u8> {
    let mut p = vec![0x01, phase];
    p.extend(round.to_le_bytes());
    p.extend(ms.to_le_bytes());
    p.push(flags);
    p.push(objective.len() as u8);
    p.extend(objective.as_bytes());
    p.push(rows.len() as u8);
    for (f, s) in rows {
        p.extend(f.to_le_bytes());
        p.extend(s.to_le_bytes());
    }
    p
}

fn banner(style: u8, freq: u16, ms: u16, text: &str) -> Vec<u8> {
    let mut p = vec![0x02, style];
    p.extend(freq.to_le_bytes());
    p.extend(ms.to_le_bytes());
    p.push(text.len() as u8);
    p.extend(text.as_bytes());
    p
}

fn marker(id: u8, kind: u8, freq: u16, x: u16, y: u16, st: u8, radius: u16) -> Vec<u8> {
    let mut p = vec![0x04, id, kind];
    p.extend(freq.to_le_bytes());
    p.extend(x.to_le_bytes());
    p.extend(y.to_le_bytes());
    p.push(st);
    p.extend(radius.to_le_bytes());
    p
}

fn track(progress: u16, freq: u16, st: u8, pushers: u8, reached: u8, stops: &[u16]) -> Vec<u8> {
    let mut p = vec![0x05];
    p.extend(progress.to_le_bytes());
    p.extend(freq.to_le_bytes());
    p.extend([st, pushers, reached, stops.len() as u8]);
    for s in stops {
        p.extend(s.to_le_bytes());
    }
    p
}

const STOPS: [u16; 3] = [16384, 32768, 49152];

// ---- reading what was drawn and played ----

struct Img<'a> {
    asset: &'a str,
    x: f64,
    y: f64,
    style: Option<&'a Style>,
}

fn imgs(draws: &[Effect]) -> Vec<Img<'_>> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Image { asset, x, y, .. },
                style,
                ..
            } => Some(Img {
                asset,
                x: *x,
                y: *y,
                style: style.as_deref(),
            }),
            _ => None,
        })
        .collect()
}

fn find<'a>(draws: &'a [Effect], asset: &str) -> Vec<Img<'a>> {
    imgs(draws)
        .into_iter()
        .filter(|i| i.asset == format!("assets/img/{asset}"))
        .collect()
}

fn one<'a>(draws: &'a [Effect], asset: &str) -> Img<'a> {
    let mut all = find(draws, asset);
    assert_eq!(all.len(), 1, "{asset}: {draws:?}");
    all.remove(0)
}

fn tint(i: &Img) -> Option<[u8; 4]> {
    i.style.and_then(|s| s.tint)
}

fn texts(draws: &[Effect]) -> Vec<String> {
    draws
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

fn rects(draws: &[Effect]) -> usize {
    draws
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Draw {
                    op: DrawOp::Rect { .. },
                    ..
                }
            )
        })
        .count()
}

fn played(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Sound { asset, .. } => Some(asset.clone()),
            _ => None,
        })
        .collect()
}

fn stopped(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::StopSound(k) if k == "hum"))
        .count()
}

fn music(effects: &[Effect]) -> Vec<Option<String>> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Music(m) => Some(m.asset.clone()),
            _ => None,
        })
        .collect()
}

/// The frame of the beacon sheet drawn: its `src` x and y over 144.
fn frame(draws: &[Effect]) -> (usize, usize) {
    let b = one(draws, "beacon-yellow.png");
    let src = b.style.and_then(|s| s.src).expect("a frame of the sheet");
    assert_eq!((src[2], src[3]), (144.0, 144.0));
    ((src[0] / 144.0) as usize, (src[1] / 144.0) as usize)
}

// ---- tests ----

/// The spec's worked examples decode: the state's objective, clock and
/// round wins, the marker as the beacon with its radius, the track's
/// stops, and the banner.
#[test]
fn the_specs_examples_are_shown() {
    let mut r = Run::new();
    r.ext(&[
        0x01, 0x02, 0x03, 0x00, 0x40, 0x7e, 0x05, 0x00, 0x03, 0x16, 0x43, 0x61, 0x70, 0x74, 0x75,
        0x72, 0x65, 0x20, 0x74, 0x68, 0x65, 0x20, 0x65, 0x6e, 0x65, 0x6d, 0x79, 0x20, 0x66, 0x6c,
        0x61, 0x67, 0x02, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
    ]);
    r.ext(&[
        0x04, 0x00, 0x01, 0x00, 0x00, 0x08, 0x20, 0x08, 0x1f, 0x01, 0x60, 0x00,
    ]);
    r.ext(&[
        0x05, 0x00, 0x60, 0x01, 0x00, 0x01, 0x03, 0x01, 0x03, 0x00, 0x40, 0x00, 0x80, 0x00, 0xc0,
    ]);
    r.ext(&[
        0x02, 0x01, 0x01, 0x00, 0xb8, 0x0b, 0x0f, 0x46, 0x72, 0x65, 0x71, 0x20, 0x31, 0x20, 0x63,
        0x61, 0x70, 0x74, 0x75, 0x72, 0x65, 0x73,
    ]);
    r.run(100);
    let t = texts(&r.hud);
    for want in [
        "ROUND 3",
        "6:00",
        "Capture the enemy flag",
        "1 - 2",
        "Freq 1 captures",
    ] {
        assert!(t.contains(&want.to_string()), "{want} in {t:?}");
    }
    // the beacon is your team's (freq 0), centred on (8200, 7944)
    let b = one(&r.world, "beacon-yellow.png");
    assert_eq!((b.x, b.y), (8200.0 - 72.0, 7944.0 - 72.0));
    let radius = one(&r.world, "radius.png");
    assert_eq!((radius.x, radius.y), (8200.0 - 96.0, 7944.0 - 96.0));
    assert_eq!(tint(&radius), Some(MINE));
    // the track belongs to freq 1: three stops, one of them reached
    let stops = find(&r.hud, "stop.png");
    assert_eq!(stops.len(), 3);
    assert_eq!(tint(&stops[0]), Some(OTHERS));
    assert_ne!(tint(&stops[1]), Some(OTHERS));
}

/// The beacon glides (keyed, eased) to each new place, turns toward where
/// it is going through the sheet's 40 frames, and has its ring and glow;
/// another team's beacon uses the blue sheet.
#[test]
fn the_beacon_moves_and_turns() {
    let mut r = Run::new();
    r.ext(&marker(0, 1, 0, 8200, 8200, 1, 96));
    r.run(100);
    assert_eq!(frame(&r.world), (0, 0), "facing up before it has moved");
    let b = one(&r.world, "beacon-yellow.png");
    let s = b.style.unwrap();
    assert_eq!(s.key.as_deref(), Some("beacon"));
    assert!(s.ease.is_some());
    assert!(s.pulse.is_some());
    let ring = one(&r.world, "ring.png");
    assert!(ring.style.unwrap().spin.unwrap() > 0.0);
    one(&r.world, "glow.png");

    // its first move sets its heading: east, frame 10 (90 degrees)
    r.ext(&marker(0, 1, 0, 8260, 8200, 1, 96));
    r.run(100);
    assert_eq!(frame(&r.world), (0, 1));
    assert_eq!(one(&r.world, "beacon-yellow.png").x, 8260.0 - 72.0);

    // then turning south, it eases through the frames between to frame 20
    r.ext(&marker(0, 1, 0, 8260, 8300, 1, 96));
    r.run(100);
    let (fx, fy) = frame(&r.world);
    assert!(fy * 10 + fx > 10 && fy * 10 + fx < 20, "turning: {fx},{fy}");
    r.run(1500);
    assert_eq!(frame(&r.world), (0, 2));

    r.ext(&marker(0, 1, 1, 8260, 8300, 1, 96));
    r.run(100);
    one(&r.world, "beacon-blue.png");
    assert!(find(&r.world, "beacon-yellow.png").is_empty());
}

/// The push radius shows the beacon's state: the team's colour while it
/// moves, red and pulsing while held, amber while it goes back.
#[test]
fn the_radius_shows_the_state() {
    let mut r = Run::new();
    for (st, want, pulses) in [
        (1, MINE, false),
        (2, RED, true),
        (3, AMBER, false),
        (0, MINE, false),
    ] {
        r.ext(&marker(0, 1, 0, 8200, 8200, st, 96));
        r.run(100);
        let radius = one(&r.world, "radius.png");
        assert_eq!(tint(&radius), Some(want), "state {st}");
        assert_eq!(radius.style.unwrap().pulse.is_some(), pulses, "state {st}");
    }
}

/// Checkpoints are drawn as waypoints and zones as rings; a removed marker
/// goes. Off screen, an arrow at the edge points at the beacon.
#[test]
fn waypoints_zones_and_the_edge_arrow() {
    let mut r = Run::new();
    r.ext(&marker(1, 3, 0, 8300, 8100, 0, 0));
    r.ext(&marker(2, 2, 1, 8000, 8000, 0, 120));
    r.ext(&marker(0, 1, 0, 8200, 8200, 1, 96));
    r.run(100);
    let wp = one(&r.world, "waypoint.png");
    assert_eq!(
        (wp.x, wp.y, tint(&wp)),
        (8300.0 - 24.0, 8100.0 - 24.0, Some(MINE))
    );
    assert_eq!(
        find(&r.world, "radius.png").len(),
        2,
        "the beacon's and the zone's"
    );
    assert!(find(&r.hud, "arrow.png").is_empty(), "on screen: no arrow");

    r.ext(&marker(1, 0, NONE, 0, 0, 0, 0));
    r.ext(&marker(0, 1, 0, 8192 + 3000, 8192, 1, 96));
    r.run(100);
    assert!(find(&r.world, "waypoint.png").is_empty());
    let arrow = one(&r.hud, "arrow.png");
    assert!(arrow.x > 1100.0, "at the right edge: {}", arrow.x);
    let rot = arrow.style.unwrap().rotate.unwrap();
    assert!((rot - PI / 2.0).abs() < 0.01, "pointing right: {rot}");
}

/// The track: the fill, the stops (reached ones in the team's colour), a
/// pip per pusher, and HELD or GOING BACK.
#[test]
fn the_track() {
    let mut r = Run::new();
    r.ext(&track(32768, 0, 1, 3, 1, &STOPS));
    r.run(1000);
    let stops = find(&r.hud, "stop.png");
    let tints: Vec<_> = stops.iter().map(tint).collect();
    assert_eq!(tints[0], Some(MINE));
    assert_ne!(tints[1], Some(MINE));
    assert_ne!(tints[2], Some(MINE));
    assert_eq!(tint(&one(&r.hud, "fill.png")), Some(MINE));
    assert_eq!(rects(&r.hud), 3, "three pushers");
    let t = texts(&r.hud);
    assert!(!t.iter().any(|t| t == "HELD" || t == "GOING BACK"), "{t:?}");

    r.ext(&track(32768, 0, 2, 1, 1, &STOPS));
    r.run(100);
    assert!(texts(&r.hud).contains(&"HELD".to_string()));
    assert_eq!(tint(&one(&r.hud, "fill.png")), Some(RED));

    r.ext(&track(30000, 0, 3, 0, 1, &STOPS));
    r.run(100);
    assert!(texts(&r.hud).contains(&"GOING BACK".to_string()));
    assert_eq!(rects(&r.hud), 0);

    r.ext(&track(30000, 0, 1, 12, 1, &STOPS));
    r.run(100);
    assert_eq!(rects(&r.hud), 8, "at most 8 pips");
    assert!(texts(&r.hud).contains(&"x12".to_string()));

    r.ext(&track(0, NONE, 255, 0, 0, &[]));
    r.run(100);
    assert!(find(&r.hud, "bar.png").is_empty());
}

/// The hum is one keyed voice while the beacon moves, restarted before it
/// ends and never more often than every 1.9 s; it stops at once when the
/// beacon stops, is held, the track goes or the round ends.
#[test]
fn the_hum_while_it_moves() {
    let mut r = Run::new();
    r.ext(&track(1000, 0, 1, 2, 0, &STOPS));
    r.run(10);
    assert_eq!(played(&r.take()), ["sounds/hum.wav"]);
    r.run(5000);
    let hums = played(&r.take());
    assert_eq!(hums.len(), 2, "restarted at 1.9 s and 3.8 s: {hums:?}");
    for e in &r.effects {
        if let Effect::Sound { opts, .. } = e {
            assert_eq!(opts.as_ref().unwrap().key.as_deref(), Some("hum"));
        }
    }

    for stop in [
        track(1000, 0, 0, 0, 0, &STOPS),
        track(1000, 0, 2, 1, 0, &STOPS),
        track(0, NONE, 255, 0, 0, &[]),
        state(3, 1, 0, 0, "", &[]),
    ] {
        r.ext(&track(1000, 0, 1, 2, 0, &STOPS));
        r.ext(&state(2, 1, 60000, 3, "", &[]));
        r.run(10);
        r.take();
        r.ext(&stop);
        let e = r.take();
        assert_eq!(stopped(&e), 1, "stopped at once by {stop:?}");
        r.run(3000);
        let e = r.take();
        assert!(
            !played(&e).contains(&"sounds/hum.wav".to_string()),
            "{stop:?}"
        );
    }
}

/// A chime at each checkpoint, an alert when held (at most once in 3 s)
/// and when it goes back.
#[test]
fn checkpoint_held_and_back_sounds() {
    let mut r = Run::new();
    r.ext(&track(1000, 0, 1, 2, 0, &STOPS));
    r.ext(&track(17000, 0, 1, 2, 1, &STOPS));
    assert!(played(&r.take()).contains(&"sounds/checkpoint.wav".to_string()));

    r.ext(&track(17000, 0, 2, 1, 1, &STOPS));
    assert!(played(&r.take()).contains(&"sounds/held.wav".to_string()));
    r.ext(&track(17000, 0, 1, 1, 1, &STOPS));
    r.ext(&track(17000, 0, 2, 1, 1, &STOPS));
    assert!(
        !played(&r.take()).contains(&"sounds/held.wav".to_string()),
        "within 3 s"
    );
    r.run(3100);
    r.ext(&track(17000, 0, 1, 1, 1, &STOPS));
    r.ext(&track(17000, 0, 2, 1, 1, &STOPS));
    assert!(played(&r.take()).contains(&"sounds/held.wav".to_string()));

    r.ext(&track(16000, 0, 3, 0, 1, &STOPS));
    assert!(played(&r.take()).contains(&"sounds/back.wav".to_string()));
}

/// A win banner plays the win for your team and the loss for another, and
/// goes after its time.
#[test]
fn banners_win_and_lose() {
    let mut r = Run::new();
    r.ext(&banner(1, 0, 2000, "Your team wins"));
    assert_eq!(played(&r.take()), ["sounds/win.wav"]);
    r.run(100);
    assert!(texts(&r.hud).contains(&"Your team wins".to_string()));
    r.run(2000);
    assert!(!texts(&r.hud).contains(&"Your team wins".to_string()));

    r.ext(&banner(1, 1, 2000, "They win"));
    assert_eq!(played(&r.take()), ["sounds/lose.wav"]);
    r.ext(&banner(2, NONE, 2000, "Held"));
    assert!(played(&r.take()).is_empty());
}

/// The final-push music: on the last leg while playing, and in overtime;
/// it fades out when the round is over.
#[test]
fn final_push_music() {
    let mut r = Run::new();
    r.ext(&state(2, 1, 60000, 3, "", &[]));
    r.ext(&track(20000, 0, 1, 2, 1, &STOPS));
    assert!(music(&r.take()).is_empty());
    r.ext(&track(40000, 0, 1, 2, 2, &STOPS));
    assert_eq!(music(&r.take()), [Some("sounds/final.ogg".to_string())]);
    r.ext(&track(41000, 0, 1, 2, 2, &STOPS));
    assert!(music(&r.take()).is_empty(), "started once");
    r.ext(&state(3, 1, 0, 0, "", &[]));
    assert_eq!(music(&r.take()), [None]);

    // overtime: playing with no clock
    r.ext(&state(2, 2, 0, 0, "", &[]));
    r.ext(&track(1000, 0, 1, 2, 0, &STOPS));
    // the client took two changes this second, so it starts in the next
    r.run(1000);
    assert_eq!(music(&r.take()), [Some("sounds/final.ogg".to_string())]);
    assert!(texts(&r.hud).contains(&"OVERTIME".to_string()));
}

/// The clock runs down from `timer_ms`, a stopped one stays, and the top
/// panel goes after 15 s without a `HUD_STATE`.
#[test]
fn the_clock_and_a_stale_state() {
    let mut r = Run::new();
    r.ext(&state(
        2,
        4,
        65000,
        3,
        "Escort the beacon",
        &[(1, 2), (0, 1)],
    ));
    r.run(100);
    let t = texts(&r.hud);
    assert!(t.contains(&"1:05".to_string()), "{t:?}");
    assert!(t.contains(&"ROUND 4".to_string()));
    assert!(t.contains(&"1 - 2".to_string()), "yours first: {t:?}");
    r.run(5000);
    assert!(texts(&r.hud).contains(&"1:00".to_string()));

    r.ext(&state(1, 0, 9000, 1, "", &[]));
    r.run(3000);
    let t = texts(&r.hud);
    assert!(
        t.contains(&"0:09".to_string()) && t.contains(&"WARMUP".to_string()),
        "{t:?}"
    );

    r.run(15000);
    assert!(find(&r.hud, "panel.png").is_empty(), "dropped after 15 s");
}

/// Malformed payloads change nothing and raise no error; an unknown type
/// is ignored; entering an arena clears the markers and the track.
#[test]
fn bad_payloads_and_a_new_arena() {
    let mut r = Run::new();
    r.ext(&marker(0, 1, 0, 8200, 8200, 1, 96));
    r.ext(&track(1000, 0, 1, 1, 0, &STOPS));
    r.run(100);
    let bad: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x09, 1, 2, 3],
        marker(16, 1, 0, 1, 1, 0, 0),
        marker(0, 1, 0, 16384, 1, 0, 0),
        marker(0, 4, 0, 1, 1, 0, 0),
        marker(0, 1, 10000, 1, 1, 0, 0),
        track(1, 0, 4, 0, 0, &STOPS),
        track(1, 0, 1, 0, 4, &STOPS),
        track(1, 0, 1, 0, 0, &[3, 2]),
        state(4, 0, 0, 0, "", &[]),
        state(2, 0, 5, 0, "", &[]),
        state(2, 0, 0, 2, "", &[]),
        state(2, 0, 0, 1, "", &[(0, 1), (1, 2)]),
        state(2, 0, 0, 1, "", &[(1, 1), (1, 0)]),
        banner(3, 0, 1000, "x"),
        banner(0, 0, 50, "x"),
        banner(0, 0, 1000, ""),
        vec![0x02, 0, 0, 0, 0xe8, 0x03, 2, 0xff, 0xfe],
        marker(0, 1, 0, 8200, 8200, 1, 96)[..8].to_vec(),
    ];
    for p in &bad {
        r.ext(p);
    }
    r.run(100);
    assert_eq!(one(&r.world, "beacon-yellow.png").x, 8200.0 - 72.0);
    assert!(find(&r.hud, "panel.png").is_empty());
    assert!(find(&r.hud, "banner.png").is_empty());

    let o = r.script.call(
        "on_arena_enter",
        &[Value::String(b"Arena Two".to_vec())],
        r.now,
    );
    r.keep(o);
    r.run(100);
    assert!(find(&r.world, "beacon-yellow.png").is_empty());
    assert!(find(&r.hud, "bar.png").is_empty());
}

/// The preview key plays a whole made-up round without a server, and ends
/// with nothing left on screen.
#[test]
fn the_preview() {
    let mut r = Run::new();
    r.key("F9");
    r.run(200);
    assert!(texts(&r.hud).contains(&"WARMUP".to_string()));
    r.run(6000);
    one(&r.world, "beacon-yellow.png");
    one(&r.hud, "bar.png");
    r.run(10000);
    let e = r.take();
    let p = played(&e);
    assert!(p.contains(&"sounds/checkpoint.wav".to_string()), "{p:?}");
    assert!(p.contains(&"sounds/win.wav".to_string()), "{p:?}");
    assert!(find(&r.world, "beacon-yellow.png").is_empty());
    assert!(find(&r.hud, "bar.png").is_empty());
}

/// A new track after the old one went, or after a new arena, starts at its
/// own progress rather than draining from the old one's.
#[test]
fn a_new_track_starts_fresh() {
    for clear in ["none", "arena"] {
        let mut r = Run::new();
        r.ext(&track(60000, 0, 1, 2, 2, &STOPS));
        r.run(1000);
        one(&r.hud, "fill.png");
        if clear == "none" {
            r.ext(&track(0, NONE, 255, 0, 0, &[]));
        } else {
            let o = r.script.call(
                "on_arena_enter",
                &[Value::String(b"Arena Two".to_vec())],
                r.now,
            );
            r.keep(o);
        }
        r.run(100);
        r.ext(&track(0, 0, 0, 0, 0, &STOPS));
        r.run(100);
        assert!(find(&r.hud, "fill.png").is_empty(), "{clear}: no fill at 0");
        r.ext(&track(32768, 0, 1, 1, 0, &STOPS));
        r.run(1000);
        let fill = one(&r.hud, "fill.png");
        let w = r
            .hud
            .iter()
            .find_map(|e| match e {
                Effect::Draw {
                    op: DrawOp::Image { asset, w, .. },
                    ..
                } if asset == fill.asset => *w,
                _ => None,
            })
            .unwrap();
        assert!((w - 157.0).abs() <= 2.0, "{clear}: half the bar: {w}");
    }
}
