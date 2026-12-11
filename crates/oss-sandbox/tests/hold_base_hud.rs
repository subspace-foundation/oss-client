#![cfg(feature = "lua")]
//! The Hold Base HUD pack (`examples/hold-base-hud`) against the client API
//! with a pretend clock, fed game-hud 0.2.0 `DATA` as oss-server's
//! `hold-base` module sends it: a state every second with each team's
//! seconds held and the seconds to win in the objective, and banners; and a
//! `zone` marker for the base, which a zone may also send.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, PackSettings, Player, Screen, UiEvent};
use oss_sandbox::graphics::Style;
use oss_sandbox::{Align, DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const NONE: u16 = 0xFFFF;
const MINE: [u8; 4] = [0xff, 0xcf, 0x4a, 255];
const OTHERS: [u8; 4] = [0x5e, 0xa8, 0xff, 255];
/// Freq 1's colour (the second of the others' colours), and freq 3's.
const FREQ1: [u8; 4] = [0xff, 0x6b, 0x8b, 255];
const FREQ3: [u8; 4] = [0xc3, 0x8b, 0xff, 255];
const RED: [u8; 4] = [0xff, 0x5a, 0x5a, 255];
const DIM: [u8; 4] = [0x8a, 0x93, 0xa8, 255];

/// Marker states, as the spec numbers them.
const IDLE: u8 = 0;
const MOVING: u8 = 1;
const CONTESTED: u8 = 2;

const OBJECTIVE: &str = "Hold the base: 60 seconds to win";

fn pack_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hold-base-hud")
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

/// A player in a ship at (x, y).
fn pilot(pid: i64, name: &str, freq: i64, x: f64, y: f64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(name.into()),
        ship: Some(1),
        freq: Some(freq),
        x: Some(x),
        y: Some(y),
        alive: Some(true),
        on_screen: Some(true),
        ..Player::default()
    }
}

/// The player: pid 1 on `freq`, at the camera.
fn me(freq: i64) -> Player {
    pilot(1, "Pilot1", freq, 8192.0, 8192.0)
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
    /// The pack loaded for a player on freq 0.
    fn new() -> Self {
        Self::on(0)
    }

    fn on(freq: i64) -> Self {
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
            me: Some(me(freq)),
            visible_players: vec![me(freq)],
            arena_name: Some("Arena One".into()),
            api_version: 2,
            images,
            sounds,
            ..ClientState::default()
        });
        let (script, load) = Script::load(api, &source, all, Limits::default(), 0);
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

    /// One second of play: the module's state with `held`, then a second.
    fn second(&mut self, round: u16, left_ms: u32, held: &[(u16, i32)]) {
        self.ext(&state(2, round, left_ms, 3, OBJECTIVE, held));
        self.run(1000);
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

/// The base as a `zone` marker (id 0) of radius 128.
fn base(freq: u16, x: u16, y: u16, st: u8) -> Vec<u8> {
    marker(0, 2, freq, x, y, st, 128)
}

fn remove(id: u8) -> Vec<u8> {
    let mut p = vec![0x04, id, 0];
    p.extend(NONE.to_le_bytes());
    p.extend([0; 7]);
    p
}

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

fn tint(i: &Img) -> Option<[u8; 4]> {
    i.style.and_then(|s| s.tint)
}

/// The width drawn for each image of `asset`, in order.
fn widths(draws: &[Effect], asset: &str) -> Vec<f64> {
    let want = format!("assets/img/{asset}");
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Image { asset, w, .. },
                ..
            } if *asset == want => *w,
            _ => None,
        })
        .collect()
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

fn has(draws: &[Effect], want: &str) -> bool {
    texts(draws).iter().any(|t| t == want)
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

fn sounds(r: &mut Run) -> Vec<String> {
    let e = r.take();
    played(&e)
}

// ---- tests ----

/// The module's state: the round, the clock, the objective, and a bar for
/// each team its seconds against the seconds to win (60, from the
/// objective), yours in your colour, each other team in its own.
#[test]
fn the_round_the_clock_and_each_team_s_seconds() {
    let mut r = Run::new();
    r.ext(&state(
        2,
        2,
        240_000,
        3,
        OBJECTIVE,
        &[(1, 40), (0, 25), (3, 10)],
    ));
    r.run(100);
    for want in [
        "ROUND 2",
        "4:00",
        OBJECTIVE,
        "YOUR TEAM",
        "FREQ 1",
        "FREQ 3",
        "40/60",
        "25/60",
        "10/60",
    ] {
        assert!(has(&r.hud, want), "{want} in {:?}", texts(&r.hud));
    }
    // the bars are 240 wide with 3 pixels of rim: 234 for 60 seconds
    assert_eq!(widths(&r.hud, "fill.png"), vec![156.0, 97.0, 39.0]);
    let fills = find(&r.hud, "fill.png");
    assert_eq!(tint(&fills[0]), Some(FREQ1));
    assert_eq!(tint(&fills[1]), Some(MINE));
    assert_eq!(tint(&fills[2]), Some(FREQ3));
    assert!(sounds(&mut r).is_empty());
}

/// Up to 8 teams each have a bar; with no number in the objective, the
/// bars are scaled to the leader and say seconds alone; a team at 0 has
/// no fill.
#[test]
fn eight_teams_and_no_seconds_to_win() {
    let mut r = Run::new();
    let rows: Vec<(u16, i32)> = (0..8).map(|i| (i as u16 + 1, 70 - 10 * i)).collect();
    r.ext(&state(2, 1, 60_000, 3, "Hold the base", &rows));
    r.run(100);
    assert_eq!(find(&r.hud, "bar.png").len(), 8);
    let w = widths(&r.hud, "fill.png");
    assert_eq!(w.len(), 7, "freq 8 has 0 seconds: no fill");
    assert_eq!(w[0], 234.0, "the leader fills the bar");
    assert!(has(&r.hud, "70") && has(&r.hud, "0"), "{:?}", texts(&r.hud));
    assert!(!texts(&r.hud).iter().any(|t| t.contains('/')));
}

/// Without a marker, the base's holder is the team whose seconds rose:
/// yours taking it sounds, another taking it from yours warns, and a quiet
/// base is NOT HELD. Taking it back after a quiet spell sounds again.
#[test]
fn the_holder_from_the_rising_seconds() {
    let mut r = Run::new();
    r.second(1, 60_000, &[]);
    assert!(has(&r.hud, "BASE NOT HELD"), "{:?}", texts(&r.hud));
    r.second(1, 59_000, &[(0, 1)]);
    r.ext(&state(2, 1, 58_000, 3, OBJECTIVE, &[(0, 2)]));
    r.run(100);
    assert!(has(&r.hud, "HELD BY YOUR TEAM"), "{:?}", texts(&r.hud));
    assert_eq!(sounds(&mut r), vec!["sounds/hold.wav".to_string()]);
    // the holder's bar pulses
    let fill = &find(&r.hud, "fill.png")[0];
    assert!(fill.style.and_then(|s| s.pulse.as_ref()).is_some());
    r.run(900);

    r.second(1, 57_000, &[(0, 2), (1, 1)]);
    assert!(has(&r.hud, "HELD BY FREQ 1"), "{:?}", texts(&r.hud));
    assert_eq!(sounds(&mut r), vec!["sounds/lost.wav".to_string()]);

    // nobody gains for two seconds: not held
    r.second(1, 56_000, &[(0, 2), (1, 1)]);
    r.second(1, 55_000, &[(0, 2), (1, 1)]);
    assert!(has(&r.hud, "BASE NOT HELD"), "{:?}", texts(&r.hud));
    assert!(sounds(&mut r).is_empty());
    // yours takes it back
    r.second(1, 54_000, &[(0, 3), (1, 1)]);
    assert_eq!(sounds(&mut r), vec!["sounds/hold.wav".to_string()]);

    // a new round starts with nobody holding it
    r.second(2, 60_000, &[]);
    assert!(has(&r.hud, "BASE NOT HELD"), "{:?}", texts(&r.hud));
    assert!(has(&r.hud, "ROUND 2"));
}

/// A `zone` marker for the base says its state outright: held by a freq,
/// contested (red, pulsing) or empty; the base is drawn in the world with
/// its ring, and an arrow points to it when it is off screen.
#[test]
fn a_base_marker_says_held_contested_or_empty() {
    let mut r = Run::new();
    r.second(1, 60_000, &[(1, 5)]);
    r.ext(&base(1, 8300, 8200, MOVING));
    r.run(100);
    assert!(has(&r.hud, "HELD BY FREQ 1"), "{:?}", texts(&r.hud));
    let ring = &find(&r.world, "ring.png")[0];
    assert_eq!((ring.x, ring.y), (8300.0 - 128.0, 8200.0 - 128.0));
    assert_eq!(tint(ring), Some(FREQ1));
    assert!(find(&r.hud, "arrow.png").is_empty(), "on screen");

    r.ext(&base(NONE, 8300, 8200, CONTESTED));
    r.run(100);
    assert!(has(&r.hud, "BASE CONTESTED"), "{:?}", texts(&r.hud));
    assert_eq!(tint(&find(&r.world, "ring.png")[0]), Some(RED));

    r.ext(&base(NONE, 8300, 8200, IDLE));
    r.run(100);
    assert!(has(&r.hud, "BASE EMPTY"), "{:?}", texts(&r.hud));
    assert_eq!(tint(&find(&r.world, "base.png")[0]), Some(DIM));

    // the marker outranks the rising seconds; off screen, an arrow
    r.ext(&base(0, 12000, 8192, MOVING));
    r.second(1, 59_000, &[(1, 6)]);
    assert!(has(&r.hud, "HELD BY YOUR TEAM"), "{:?}", texts(&r.hud));
    let arrows = find(&r.hud, "arrow.png");
    assert_eq!(arrows.len(), 1);
    assert_eq!(tint(&arrows[0]), Some(MINE));
    assert!(arrows[0].x > 1200.0);

    r.ext(&remove(0));
    r.run(100);
    assert!(find(&r.world, "base.png").is_empty());
}

/// A tick each second while the leader is within 5 seconds of winning,
/// and a win, a loss or nothing for a draw when the round ends.
#[test]
fn the_last_seconds_and_the_result() {
    let mut r = Run::new();
    r.second(1, 30_000, &[(0, 54)]);
    r.take();
    r.second(1, 29_000, &[(0, 55)]);
    assert_eq!(sounds(&mut r), vec!["sounds/tick.wav".to_string()]);
    r.second(1, 28_000, &[(0, 56)]);
    assert_eq!(sounds(&mut r), vec!["sounds/tick.wav".to_string()]);
    // no tick in a second the leader didn't gain
    r.second(1, 27_000, &[(0, 56)]);
    assert!(sounds(&mut r).is_empty());

    // the module's win: a win banner with no team, then the state
    r.ext(&banner(1, NONE, 3000, "Freq 0 wins round 1"));
    r.ext(&state(3, 1, 0, 0, OBJECTIVE, &[(0, 60), (1, 12)]));
    r.run(100);
    assert_eq!(sounds(&mut r), vec!["sounds/win.wav".to_string()]);
    assert!(has(&r.hud, "ROUND OVER"));
    assert!(has(&r.hud, "Freq 0 wins round 1"));
    assert!(
        !texts(&r.hud)
            .iter()
            .any(|t| t.starts_with("BASE") || t.starts_with("HELD"))
    );

    r.run(3000);
    r.second(2, 60_000, &[(1, 3)]);
    r.ext(&state(3, 2, 0, 0, OBJECTIVE, &[(1, 60), (0, 40)]));
    r.run(100);
    assert!(sounds(&mut r).contains(&"sounds/lose.wav".to_string()));

    r.run(3000);
    r.second(3, 60_000, &[(0, 3), (1, 3)]);
    r.take();
    r.ext(&state(3, 3, 0, 0, OBJECTIVE, &[(0, 20), (1, 20)]));
    r.run(100);
    assert!(sounds(&mut r).is_empty(), "a draw");
}

/// A player on no team in the state sees every team in its own colour,
/// and hears no result.
#[test]
fn a_player_on_no_team_in_the_state() {
    let mut r = Run::on(8025);
    r.second(1, 60_000, &[(0, 5), (1, 3)]);
    assert!(has(&r.hud, "FREQ 0") && !has(&r.hud, "YOUR TEAM"));
    let fills = find(&r.hud, "fill.png");
    assert_eq!(tint(&fills[0]), Some(OTHERS));
    assert_eq!(tint(&fills[1]), Some(FREQ1));
    r.take();
    r.ext(&state(3, 1, 0, 0, OBJECTIVE, &[(0, 60), (1, 3)]));
    r.run(100);
    assert!(sounds(&mut r).is_empty());
}

/// The clock counts down from the last state and the state is dropped
/// after 15 seconds without one.
#[test]
fn the_clock_and_a_stale_state() {
    let mut r = Run::new();
    r.ext(&state(2, 1, 12_000, 3, OBJECTIVE, &[(0, 1)]));
    // 3.5 s later: 8.5 s left, shown as 0:09 (seconds round up)
    r.run(3500);
    assert!(has(&r.hud, "0:09"), "{:?}", texts(&r.hud));
    r.run(12_500);
    assert!(find(&r.hud, "panel.png").is_empty(), "stale");
    assert!(find(&r.hud, "bar.png").is_empty());
}

/// Malformed messages change nothing; markers other than a zone are not
/// the base; a new arena starts clean.
#[test]
fn bad_payloads_other_markers_and_a_new_arena() {
    let mut r = Run::new();
    r.second(1, 60_000, &[(0, 5)]);
    r.take();
    let bad: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x09, 1, 2, 3],
        base(0, 16384, 1, IDLE),
        base(10000, 1, 1, IDLE),
        base(0, 1, 1, 4),
        marker(16, 2, 0, 1, 1, IDLE, 0),
        base(0, 1, 1, IDLE)[..8].to_vec(),
        state(4, 0, 0, 0, "", &[]),
        state(2, 0, 5, 0, "", &[]),
        state(2, 0, 0, 1, "", &[(0, 1), (1, 2)]),
        state(2, 1, 0, 1, "", &[(1, 1), (1, 0)]),
        banner(3, 0, 1000, "x"),
        banner(0, 0, 50, "x"),
        vec![0x02, 0, 0, 0, 0xe8, 0x03, 2, 0xff, 0xfe],
    ];
    for p in &bad {
        r.ext(p);
    }
    r.run(100);
    assert!(sounds(&mut r).is_empty());
    assert!(has(&r.hud, "5/60"), "{:?}", texts(&r.hud));
    assert!(find(&r.world, "base.png").is_empty());
    assert!(find(&r.hud, "banner.png").is_empty());

    // an object or a waypoint is not the base
    r.ext(&marker(1, 1, 0, 8000, 8000, IDLE, 0));
    r.ext(&marker(2, 3, 0, 8000, 8000, IDLE, 0));
    r.run(100);
    assert!(find(&r.world, "base.png").is_empty());

    r.ext(&base(0, 8300, 8200, MOVING));
    r.run(100);
    let o = r.script.call(
        "on_arena_enter",
        &[Value::String(b"Arena Two".to_vec())],
        r.now,
    );
    r.keep(o);
    r.run(100);
    assert!(find(&r.world, "base.png").is_empty());
    assert!(find(&r.hud, "panel.png").is_empty());
    assert!(find(&r.hud, "bar.png").is_empty());
}

/// The preview key plays a made-up round without a server: the other team
/// holds the base, yours takes it, it goes quiet, yours wins; and it ends
/// with nothing left on screen.
#[test]
fn the_preview() {
    let mut r = Run::new();
    r.key("F9");
    r.run(2500);
    assert!(has(&r.hud, "HELD BY FREQ 1"), "{:?}", texts(&r.hud));
    r.run(4000);
    assert!(has(&r.hud, "HELD BY YOUR TEAM"), "{:?}", texts(&r.hud));
    // yours gained its last second at 7 s; two quiet seconds later, not held
    r.run(2500);
    assert!(has(&r.hud, "BASE NOT HELD"), "{:?}", texts(&r.hud));
    r.run(16_000);
    let p = sounds(&mut r);
    for want in ["hold", "tick", "win"] {
        assert!(p.contains(&format!("sounds/{want}.wav")), "{want}: {p:?}");
    }
    assert!(find(&r.hud, "panel.png").is_empty());
    assert!(find(&r.hud, "bar.png").is_empty());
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

/// A round under way, the clock stopped at 4:00: freq 1 has 30 seconds,
/// your team (freq 0) 12 and is holding the base, which the zone marks.
fn game(r: &mut Run) {
    r.ext(&state(2, 2, 240_000, 0x01, OBJECTIVE, &[(1, 30), (0, 11)]));
    r.run(1000);
    r.ext(&marker(0, 2, 0, 8200, 8200, IDLE, 64));
    r.ext(&state(2, 2, 240_000, 0x01, OBJECTIVE, &[(1, 30), (0, 12)]));
    r.run(500);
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
            _ => None,
        })
        .collect()
}

/// The layout comes from `feature.layout`, at load or whenever the
/// settings change: classic has the panel and the bars, minimal one line in
/// the top right corner, big-score each team's seconds large at the top
/// middle.
#[test]
fn the_layout_comes_from_feature_layout() {
    assert_eq!(manifest_layouts(), ["classic", "minimal", "big-score"]);
    let g = screen(1280.0, 800.0).glyph_width;
    let mut r = Run::new();
    game(&mut r);
    assert_eq!(find(&r.hud, "panel.png").len(), 1, "no settings: classic");
    assert_eq!(find(&r.hud, "bar.png").len(), 2);

    r.layout("minimal");
    r.run(100);
    assert!(find(&r.hud, "panel.png").is_empty() && find(&r.hud, "bar.png").is_empty());
    let all = boxes(&r.hud, g);
    // drawn right to left, so read left to right: the clock, the base, the
    // leader's seconds, then yours
    let mut all = all;
    all.sort_by(|a, b| a.1.total_cmp(&b.1));
    let t: Vec<&str> = all.iter().map(|b| b.0.as_str()).collect();
    assert_eq!(t, ["4:00", "YOURS", "30/60", "12/60"], "left to right");
    assert!(all.iter().all(|b| b.2 == 10.0), "one line: {all:?}");
    assert!(all[3].3 == 1268.0 && all[0].1 > 900.0, "top right: {all:?}");

    r.layout("big-score");
    r.run(100);
    assert!(find(&r.hud, "panel.png").is_empty() && find(&r.hud, "bar.png").is_empty());
    let all = boxes(&r.hud, g);
    let big: Vec<_> = all.iter().filter(|b| b.4 - b.2 == 48.0).collect();
    let words: Vec<&str> = big.iter().map(|b| b.0.as_str()).collect();
    assert_eq!(words, ["30", " - ", "12"], "the leader first, large");
    let (left, right) = (big[0].1, big[2].3);
    assert!(
        ((left + right) / 2.0 - 640.0).abs() <= 1.0 && big[0].2 == 10.0,
        "top middle: {big:?}"
    );
    let t = texts(&r.hud);
    for want in ["ROUND 2  4:00  TO 60", "HELD BY YOUR TEAM", OBJECTIVE] {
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

/// At 640x480, 1024x768 and 1920x1080, with eight teams and a long
/// objective, each layout's boxes are on the screen; minimal and big-score
/// end above 250 and show the four leaders; the base, the edge arrow and
/// the banner are still drawn, and the banner starts below everything else
/// the layout drew (classic's eight bars push it down from 250) and stays on
/// the screen.
#[test]
fn each_layout_fits_each_screen_and_keeps_the_base_arrow_and_banner() {
    let eight: Vec<(u16, i32)> = (0..8).map(|f| (f, 59 - f as i32 * 7)).collect();
    for (w, h) in [(640.0, 480.0), (1024.0, 768.0), (1920.0, 1080.0)] {
        for id in manifest_layouts() {
            let mut r = Run::new();
            r.size = (w, h);
            r.layout(&id);
            game(&mut r);
            r.ext(&state(
                2,
                12,
                3_599_000,
                0x01,
                "Hold the base: 60 seconds to win, and keep the others out",
                &eight,
            ));
            r.ext(&marker(0, 2, NONE, 8200, 8200, CONTESTED, 64));
            r.run(500);
            let all = boxes(&r.hud, screen(w, h).glyph_width);
            assert!(!all.is_empty(), "{id} {w}x{h}");
            for b in &all {
                assert!(
                    b.1 >= 0.0 && b.2 >= 0.0 && b.3 <= w && b.4 <= h,
                    "{id} {w}x{h}: {b:?} off the screen"
                );
                assert!(
                    b.4 <= 250.0 || id == "classic",
                    "{id} {w}x{h}: {b:?} past 250"
                );
            }
            if id != "classic" {
                let t = texts(&r.hud);
                assert!(
                    t.iter().any(|t| t.starts_with("38")),
                    "{id}: the fourth: {t:?}"
                );
                assert!(
                    !t.iter().any(|t| t.starts_with("31")),
                    "{id}: not the fifth: {t:?}"
                );
            }
            assert_eq!(find(&r.world, "base.png").len(), 1, "{id}");
            r.ext(&marker(0, 2, NONE, 8192 + 3000, 8192, CONTESTED, 64));
            r.ext(&banner(0, NONE, 2000, "The base is contested"));
            r.run(100);
            assert_eq!(
                find(&r.hud, "arrow.png").len(),
                1,
                "{id} {w}x{h}: the arrow"
            );
            // the banner starts below everything else the layout drew, and
            // on the screen
            let all = boxes(&r.hud, screen(w, h).glyph_width);
            let banner = all.iter().find(|b| b.0 == "assets/img/banner.png").unwrap();
            for b in &all {
                if !b.0.starts_with("assets/img/banner")
                    && !b.0.ends_with("arrow.png")
                    && b.0 != "The base is contested"
                {
                    assert!(
                        b.4 <= banner.2,
                        "{id} {w}x{h}: {b:?} runs into the banner at {}",
                        banner.2
                    );
                }
            }
            assert!(
                banner.4 <= h,
                "{id} {w}x{h}: the banner on the screen: {banner:?}"
            );
            assert_eq!(
                find(&r.hud, "banner.png").len(),
                1,
                "{id} {w}x{h}: the banner"
            );
        }
    }
}
