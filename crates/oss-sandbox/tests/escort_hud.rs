#![cfg(feature = "lua")]
//! The Escort HUD pack (`examples/escort-hud`) against the client API with a
//! pretend clock, fed game-hud 0.2.0 `DATA` as a zone sends it.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, PackSettings, Player, Screen, UiEvent};
use oss_sandbox::graphics::Style;
use oss_sandbox::{Align, DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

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

/// The camera is at (8192, 8192) on a `w` by `h` screen at a zoom of 1:
/// 1280 by 800 unless a test says otherwise.
fn screen(w: f64, h: f64) -> Screen {
    Screen {
        camera_x: 8192.0,
        camera_y: 8192.0,
        ..Screen::new(w, h, 1.0)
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
    size: (f64, f64),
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
        let limits = Limits::default();
        let (script, load) = Script::load(api, &source, all, limits, 0);
        let mut run = Self {
            script,
            now: 0,
            effects: Vec::new(),
            hud: Vec::new(),
            world: Vec::new(),
            size: (1280.0, 800.0),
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
        let o = self
            .script
            .draw(layer, screen(self.size.0, self.size.1), self.now);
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

    /// The zone's pack settings arrive with one entry `key` = `value`, or
    /// none.
    fn settings(&mut self, entry: Option<(&str, &str)>) {
        let mut entries = BTreeMap::new();
        if let Some((key, value)) = entry {
            entries.insert(key.to_string(), value.as_bytes().to_vec());
        }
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

    /// The zone picks the layout `id`, stored as `feature.layout`
    /// (pack-settings 0.2.0, "Zone keys").
    fn layout(&mut self, id: &str) {
        self.settings(Some(("feature.layout", id)));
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

// ---- layouts (pack-format 0.4.0) ----

/// The layouts manifest.toml names, in its order.
fn manifest_layouts() -> Vec<String> {
    let text = std::fs::read_to_string(pack_dir().join("manifest.toml")).unwrap();
    let mut out = Vec::new();
    let mut in_layout = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_layout = line == "[[layout]]";
        } else if in_layout && let Some(id) = line.strip_prefix("id = \"") {
            out.push(id.trim_end_matches('"').to_string());
            in_layout = false;
        }
    }
    out
}

/// A round under way: round 2, 4:00 left on a stopped clock, 1 - 2 in round wins, the
/// objective, the beacon on screen, and the route a third of the way with
/// three stops, one reached, two pushing.
fn game(r: &mut Run) {
    r.ext(&state(
        2,
        2,
        240_000,
        0x01,
        "Escort the beacon",
        &[(1, 2), (0, 1)],
    ));
    r.ext(&marker(0, 1, 0, 8200, 8200, 1, 96));
    r.ext(&track(21845, 0, 1, 2, 1, &STOPS));
    r.run(1000);
}

/// A box drawn on the HUD: `what` (an image's asset or a text), its left,
/// top, right and bottom, in HUD units. A text's width is its characters
/// times the font's advance (the client's glyph width without one) times
/// its scale, placed by its alignment, and its height is 16 times its scale.
fn boxes(draws: &[Effect], glyph: f64) -> Vec<(String, f64, f64, f64, f64)> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Image { asset, x, y, w, h },
                ..
            } => Some((
                asset.clone(),
                *x,
                *y,
                x + w.unwrap_or(0.0),
                y + h.unwrap_or(0.0),
            )),
            Effect::Draw {
                op: DrawOp::Text {
                    text, x, y, align, ..
                },
                style,
                ..
            } => {
                let scale = style.as_deref().and_then(|s| s.scale).unwrap_or(1.0);
                let adv = style
                    .as_deref()
                    .and_then(|s| s.font_advance)
                    .unwrap_or(glyph);
                let w = text.chars().count() as f64 * adv * scale;
                let left = match align {
                    Some(Align::Center) => x - w / 2.0,
                    Some(Align::Right) => x - w,
                    _ => *x,
                };
                Some((text.clone(), left, *y, left + w, y + 16.0 * scale))
            }
            Effect::Draw {
                op: DrawOp::Rect { x, y, w, h, .. },
                ..
            } => Some(("rect".into(), *x, *y, x + w, y + h)),
            _ => None,
        })
        .collect()
}

/// The layout comes from `feature.layout`, at load or whenever the
/// settings change: classic has the panel, minimal a small bar in the top
/// right corner, big-progress a wide bar at the top middle.
#[test]
fn the_layout_comes_from_feature_layout() {
    assert_eq!(manifest_layouts(), ["classic", "minimal", "big-progress"]);
    let mut r = Run::new();
    game(&mut r);
    assert_eq!(find(&r.hud, "panel.png").len(), 1, "no settings: classic");

    r.layout("minimal");
    r.run(100);
    assert!(find(&r.hud, "panel.png").is_empty());
    let all = boxes(&r.hud, screen(1280.0, 800.0).glyph_width);
    let bar = all.iter().find(|b| b.0 == "assets/img/bar.png").unwrap();
    assert!(
        bar.3 <= 1280.0 - 12.0 && bar.3 > 1200.0 && bar.2 < 30.0,
        "top right: {bar:?}"
    );
    assert!(bar.3 - bar.1 < 100.0, "small: {bar:?}");
    let t = texts(&r.hud);
    for want in ["4:00", "1 - 2", "33%"] {
        assert!(t.contains(&want.to_string()), "{want} in {t:?}");
    }
    assert!(
        !t.contains(&"Escort the beacon".to_string()),
        "one line: {t:?}"
    );
    assert!(
        all.iter().all(|b| b.4 < 30.0 || b.0.ends_with("arrow.png")),
        "one line: {all:?}"
    );

    r.layout("big-progress");
    r.run(100);
    assert!(find(&r.hud, "panel.png").is_empty());
    let all = boxes(&r.hud, screen(1280.0, 800.0).glyph_width);
    let bar = all.iter().find(|b| b.0 == "assets/img/bar.png").unwrap();
    assert_eq!(
        (bar.3 - bar.1, bar.4 - bar.2),
        (720.0, 28.0),
        "wide: {bar:?}"
    );
    assert!(
        ((bar.1 + bar.3) / 2.0 - 640.0).abs() < 1.0 && bar.2 < 20.0,
        "top middle: {bar:?}"
    );
    assert_eq!(find(&r.hud, "stop.png").len(), 3);
    let pct = all.iter().find(|b| b.0 == "33%").unwrap();
    assert!(
        pct.2 > bar.4 && pct.4 - pct.2 == 48.0,
        "large, under the bar: {pct:?}"
    );
    let t = texts(&r.hud);
    for want in ["ROUND 2   4:00   1 - 2", "Escort the beacon"] {
        assert!(t.contains(&want.to_string()), "{want} in {t:?}");
    }

    r.layout("classic");
    r.run(100);
    assert_eq!(find(&r.hud, "panel.png").len(), 1, "and back");
}

/// Anything but one of the manifest's ids draws classic: an unknown id, the
/// wrong case, an empty value, and a bare `layout` key, which no zone writes.
#[test]
fn an_unknown_or_missing_layout_draws_classic() {
    let mut r = Run::new();
    game(&mut r);
    for entry in [
        None,
        Some(("feature.layout", "neon")),
        Some(("feature.layout", "Minimal")),
        Some(("feature.layout", "")),
        Some(("layout", "minimal")),
    ] {
        r.settings(entry);
        r.run(100);
        assert_eq!(find(&r.hud, "panel.png").len(), 1, "{entry:?}");
    }
}

/// At 640x480, 1024x768 and 1920x1080, each layout's boxes are on the
/// screen and above the banner (which starts at 150), and the beacon, the
/// edge arrow and the banner are still drawn.
#[test]
fn each_layout_fits_each_screen_and_keeps_the_beacon_arrow_and_banner() {
    for (w, h) in [(640.0, 480.0), (1024.0, 768.0), (1920.0, 1080.0)] {
        for id in manifest_layouts() {
            let mut r = Run::new();
            r.size = (w, h);
            r.layout(&id);
            game(&mut r);
            r.ext(&state(
                2,
                2,
                240_000,
                0x03,
                "Escort the beacon to the enemy base before time runs out",
                &[(1, 2), (0, 1)],
            ));
            r.ext(&track(65535, 0, 2, 9, 3, &STOPS));
            r.run(1000);
            let all = boxes(&r.hud, screen(w, h).glyph_width);
            assert!(!all.is_empty(), "{id} {w}x{h}");
            for b in &all {
                assert!(
                    b.1 >= 0.0 && b.2 >= 0.0 && b.3 <= w && b.4 <= h,
                    "{id} {w}x{h}: {b:?} off the screen"
                );
                assert!(b.4 <= 150.0, "{id} {w}x{h}: {b:?} reaches the banner");
            }
            assert_eq!(find(&r.world, "beacon-yellow.png").len(), 1, "{id}");
            r.ext(&marker(0, 1, 0, 8192 + 3000, 8192, 1, 96));
            r.ext(&banner(0, NONE, 2000, "Checkpoint reached"));
            r.run(100);
            assert_eq!(
                find(&r.hud, "arrow.png").len(),
                1,
                "{id} {w}x{h}: the arrow"
            );
            assert_eq!(
                find(&r.hud, "banner.png").len(),
                1,
                "{id} {w}x{h}: the banner"
            );
        }
    }
}
