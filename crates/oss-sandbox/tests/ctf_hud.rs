#![cfg(feature = "lua")]
//! The CTF HUD pack (`examples/ctf-hud`) against the client API with a
//! pretend clock, fed game-hud 0.2.0 `DATA` as oss-server's `ctf` module
//! sends it: a state with the captures, an `object` marker for each flag
//! (0 the first team's, 1 the second's), banners and points.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, PackSettings, Player, Screen, UiEvent};
use oss_sandbox::graphics::Style;
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const NONE: u16 = 0xFFFF;
const MINE: [u8; 4] = [0xff, 0xcf, 0x4a, 255];
const OTHERS: [u8; 4] = [0x5e, 0xa8, 0xff, 255];
const NEUTRAL: [u8; 4] = [0xc8, 0xd0, 0xe0, 255];
const RED: [u8; 4] = [0xff, 0x5a, 0x5a, 255];

/// Marker states, as the spec numbers them.
const IDLE: u8 = 0;
const MOVING: u8 = 1;
const RETURNING: u8 = 3;

/// Where each flag stands at home: yours left of the camera, theirs right.
const MY_HOME: (u16, u16) = (7900, 8192);
const THEIR_HOME: (u16, u16) = (8500, 8192);

fn pack_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ctf-hud")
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

    /// The players the client shows: you, and `others`.
    fn visible(&mut self, others: &[Player]) {
        self.script.api().update(|s| {
            let mut all = vec![s.me.clone().expect("me")];
            all.extend(others.iter().cloned());
            s.visible_players = all;
        });
    }

    /// The zone's pack settings arrive: the pack choice `layout` set to
    /// `id`, stored as `feature.layout` (pack-settings 0.2.0, "Zone keys"),
    /// or no such key (`None`).
    fn layout(&mut self, id: Option<&str>) {
        self.settings(id.map(|id| ("feature.layout", id)));
    }

    /// The zone's pack settings arrive with one entry `key` = `value`, or none.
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

    fn take(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// The game as the module starts it: round 1, ten minutes, 0 to 0, both
    /// flags home.
    fn start(&mut self) {
        self.ext(&state(
            2,
            1,
            600_000,
            3,
            "Capture the flag: first to 3",
            &[(0, 0), (1, 0)],
        ));
        self.ext(&marker(0, 0, MY_HOME.0, MY_HOME.1, IDLE));
        self.ext(&marker(1, 1, THEIR_HOME.0, THEIR_HOME.1, IDLE));
        self.run(100);
        self.take();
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

fn point(freq: u16, delta: i16, pid: u16) -> Vec<u8> {
    let mut p = vec![0x03];
    p.extend(freq.to_le_bytes());
    p.extend(delta.to_le_bytes());
    p.extend(pid.to_le_bytes());
    p
}

/// An `object` marker: a flag.
fn marker(id: u8, freq: u16, x: u16, y: u16, st: u8) -> Vec<u8> {
    marker_of(id, 1, freq, x, y, st)
}

fn marker_of(id: u8, kind: u8, freq: u16, x: u16, y: u16, st: u8) -> Vec<u8> {
    let mut p = vec![0x04, id, kind];
    p.extend(freq.to_le_bytes());
    p.extend(x.to_le_bytes());
    p.extend(y.to_le_bytes());
    p.push(st);
    p.extend(0u16.to_le_bytes());
    p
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

/// The world flag drawn at marker position (x, y).
fn flag_at<'a>(draws: &'a [Effect], x: u16, y: u16) -> Img<'a> {
    let all: Vec<_> = find(draws, "flag.png")
        .into_iter()
        .filter(|i| (i.x, i.y) == (f64::from(x) - 12.0, f64::from(y) - 40.0))
        .collect();
    assert_eq!(all.len(), 1, "a flag at ({x}, {y}): {draws:?}");
    all.into_iter().next().unwrap()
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

/// The module's opening state: the round, the clock, the objective, the
/// captures yours first, a row for each flag at home, and each flag in the
/// world in its team's colour.
#[test]
fn the_round_the_score_and_both_flags_at_home() {
    let mut r = Run::new();
    r.ext(&state(
        2,
        2,
        240_000,
        3,
        "Capture the flag: first to 3",
        &[(1, 2), (0, 1)],
    ));
    r.ext(&marker(0, 0, MY_HOME.0, MY_HOME.1, IDLE));
    r.ext(&marker(1, 1, THEIR_HOME.0, THEIR_HOME.1, IDLE));
    r.run(100);
    for want in [
        "ROUND 2",
        "4:00",
        "Capture the flag: first to 3",
        "YOUR FLAG",
        "THEIR FLAG",
        "1",
        " - ",
        "2",
    ] {
        assert!(has(&r.hud, want), "{want} in {:?}", texts(&r.hud));
    }
    assert_eq!(texts(&r.hud).iter().filter(|t| *t == "HOME").count(), 2);
    // the score reads yours (1) then theirs (2), each in its colour
    let t = texts(&r.hud);
    let at = |s: &str| t.iter().position(|x| x == s).unwrap();
    assert!(
        at("2") < at(" - ") && at(" - ") < at("1"),
        "drawn right to left: {t:?}"
    );
    assert_eq!(tint(&flag_at(&r.world, MY_HOME.0, MY_HOME.1)), Some(MINE));
    assert_eq!(
        tint(&flag_at(&r.world, THEIR_HOME.0, THEIR_HOME.1)),
        Some(OTHERS)
    );
    let chips = find(&r.hud, "chip.png");
    assert_eq!(chips.len(), 2);
    assert_eq!(tint(&chips[0]), Some(MINE), "your flag's row first");
    assert_eq!(tint(&chips[1]), Some(OTHERS));
    assert!(find(&r.world, "ring.png").is_empty(), "nothing carried");
    assert!(sounds(&mut r).is_empty(), "nothing to sound at the start");
}

/// A carried flag says who carries it: the player shown nearest to it, or
/// YOU, and keeps the name while it stays carried out of sight. Theirs taken
/// by your team grabs; yours taken warns.
#[test]
fn a_carried_flag_names_its_carrier() {
    let mut r = Run::new();
    r.start();

    // a raider of the other team takes your flag
    r.visible(&[pilot(7, "Raider", 1, 7905.0, 8190.0)]);
    r.ext(&marker(0, 0, 7906, 8192, MOVING));
    r.run(100);
    assert!(has(&r.hud, "TAKEN BY Raider"), "{:?}", texts(&r.hud));
    assert_eq!(sounds(&mut r), vec!["sounds/taken.wav".to_string()]);
    let ring = find(&r.world, "ring.png");
    assert_eq!(ring.len(), 1);
    assert_eq!(tint(&ring[0]), Some(MINE));

    // out of sight it is still the raider's, and makes no new sound
    r.visible(&[]);
    r.ext(&marker(0, 0, 7000, 8100, MOVING));
    r.run(100);
    assert!(has(&r.hud, "TAKEN BY Raider"), "{:?}", texts(&r.hud));
    assert!(sounds(&mut r).is_empty());

    // you take theirs
    r.ext(&marker(1, 1, 8192, 8192, MOVING));
    r.run(100);
    assert!(has(&r.hud, "TAKEN BY YOU"), "{:?}", texts(&r.hud));
    assert_eq!(sounds(&mut r), vec!["sounds/grab.wav".to_string()]);

    // a flag no one shown is near: taken, by no name
    let mut r = Run::new();
    r.start();
    r.ext(&marker(1, 1, 9000, 9000, MOVING));
    r.run(100);
    assert!(has(&r.hud, "TAKEN"), "{:?}", texts(&r.hud));
}

/// A dropped flag pulses, an arrow at the screen's edge points to it while
/// it is off screen, and its return home sounds; a flag at home off screen
/// has no arrow.
#[test]
fn a_dropped_flag_and_its_return() {
    let mut r = Run::new();
    r.start();
    assert!(find(&r.hud, "arrow.png").is_empty());
    // theirs is dropped far to the right, off screen
    r.ext(&marker(1, 1, 9500, 8192, RETURNING));
    r.run(100);
    assert!(has(&r.hud, "DROPPED"), "{:?}", texts(&r.hud));
    let f = flag_at(&r.world, 9500, 8192);
    assert!(
        f.style.and_then(|s| s.pulse.as_ref()).is_some(),
        "a dropped flag pulses"
    );
    let arrows = find(&r.hud, "arrow.png");
    assert_eq!(arrows.len(), 1);
    assert_eq!(tint(&arrows[0]), Some(OTHERS));
    assert!(arrows[0].x > 1200.0, "at the right edge: {}", arrows[0].x);
    r.take();
    r.ext(&marker(1, 1, THEIR_HOME.0, THEIR_HOME.1, IDLE));
    r.run(100);
    assert_eq!(sounds(&mut r), vec!["sounds/returned.wav".to_string()]);
    assert_eq!(texts(&r.hud).iter().filter(|t| *t == "HOME").count(), 2);
    assert!(find(&r.hud, "arrow.png").is_empty());
}

/// A capture (HUD_POINT) sounds, louder for your team; the round's end
/// plays a win or a loss from the captures, once, and a draw plays
/// neither. A win banner naming a team plays it too, but not twice.
#[test]
fn captures_and_the_result() {
    let mut r = Run::new();
    r.start();
    r.ext(&point(0, 1, 1));
    r.ext(&point(1, 1, 7));
    assert_eq!(
        sounds(&mut r),
        vec![
            "sounds/capture.wav".to_string(),
            "sounds/capture.wav".to_string()
        ]
    );
    // the module's winning capture: a win banner with no team, then the state
    r.ext(&banner(1, NONE, 3000, "Red wins round 1"));
    r.ext(&state(
        3,
        1,
        0,
        0,
        "Capture the flag: first to 3",
        &[(0, 3), (1, 1)],
    ));
    r.run(100);
    assert_eq!(sounds(&mut r), vec!["sounds/win.wav".to_string()]);
    assert!(has(&r.hud, "ROUND OVER"));
    assert!(has(&r.hud, "Red wins round 1"));

    // a loss
    r.run(3000);
    r.start();
    r.ext(&state(3, 2, 0, 0, "", &[(1, 3), (0, 2)]));
    r.run(100);
    assert_eq!(sounds(&mut r), vec!["sounds/lose.wav".to_string()]);

    // a draw
    r.run(3000);
    r.start();
    r.ext(&state(3, 3, 0, 0, "", &[(0, 1), (1, 1)]));
    r.run(100);
    assert!(sounds(&mut r).is_empty());

    // a banner naming the winner sounds once with the state after it
    r.run(3000);
    r.start();
    r.ext(&banner(1, 1, 3000, "Blue wins"));
    r.ext(&state(3, 4, 0, 0, "", &[(1, 2), (0, 0)]));
    r.run(100);
    assert_eq!(sounds(&mut r), vec!["sounds/lose.wav".to_string()]);
}

/// A player on neither team sees each flag by its freq in neutral colours,
/// the two highest scores, and no grab, taken or result sounds.
#[test]
fn a_spectator_sees_both_teams_alike() {
    let mut r = Run::on(8025);
    r.ext(&state(2, 1, 60_000, 3, "", &[(1, 2), (0, 1)]));
    r.ext(&marker(0, 0, MY_HOME.0, MY_HOME.1, IDLE));
    r.ext(&marker(1, 1, THEIR_HOME.0, THEIR_HOME.1, IDLE));
    r.run(100);
    assert!(
        has(&r.hud, "FREQ 0") && has(&r.hud, "FREQ 1"),
        "{:?}",
        texts(&r.hud)
    );
    assert!(!has(&r.hud, "YOUR FLAG"));
    assert_eq!(
        tint(&flag_at(&r.world, MY_HOME.0, MY_HOME.1)),
        Some(NEUTRAL)
    );
    let t = texts(&r.hud);
    let at = |s: &str| t.iter().position(|x| x == s).unwrap();
    assert!(
        at("1") < at("2"),
        "the leader (2) on the left, drawn last: {t:?}"
    );
    r.take();
    r.ext(&marker(1, 1, 8400, 8100, MOVING));
    r.ext(&state(3, 1, 0, 0, "", &[(1, 3), (0, 1)]));
    r.run(100);
    assert!(sounds(&mut r).is_empty());
}

/// The clock counts down from the last state, turns red in its last ten
/// seconds, and the state is dropped after 15 seconds without one; the
/// flags stay.
#[test]
fn the_clock_and_a_stale_state() {
    let mut r = Run::new();
    r.ext(&state(2, 1, 12_000, 3, "", &[(0, 0), (1, 0)]));
    r.ext(&marker(0, 0, MY_HOME.0, MY_HOME.1, IDLE));
    // 3.5 s later: 8.5 s left, shown as 0:09 (seconds round up)
    r.run(3500);
    assert!(has(&r.hud, "0:09"), "{:?}", texts(&r.hud));
    r.run(12_500);
    assert!(find(&r.hud, "panel.png").is_empty(), "stale");
    assert_eq!(find(&r.hud, "chip.png").len(), 1, "the flag's row stays");
    // a contested flag's glow is red
    r.ext(&marker(0, 0, MY_HOME.0, MY_HOME.1, 2));
    r.run(100);
    let glow = find(&r.world, "glow.png");
    assert_eq!(tint(&glow[0]), Some(RED));
    assert!(has(&r.hud, "CONTESTED"));
}

/// Malformed messages change nothing; markers other than objects are not
/// flags; a removed marker goes; a new arena starts clean.
#[test]
fn bad_payloads_other_markers_and_a_new_arena() {
    let mut r = Run::new();
    r.start();
    let bad: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x09, 1, 2, 3],
        marker(16, 0, 1, 1, IDLE),
        marker(0, 0, 16384, 1, IDLE),
        marker(0, 10000, 1, 1, IDLE),
        marker(0, 0, 1, 1, 4),
        marker_of(0, 4, 0, 1, 1, IDLE),
        marker(0, 0, 9000, 9000, MOVING)[..8].to_vec(),
        point(NONE, 1, 1),
        point(0, 0, 1),
        point(0, 1, 1)[..5].to_vec(),
        state(4, 0, 0, 0, "", &[]),
        state(2, 0, 5, 0, "", &[]),
        state(2, 0, 0, 1, "", &[(0, 1), (1, 2)]),
        banner(3, 0, 1000, "x"),
        banner(0, 0, 50, "x"),
        vec![0x02, 0, 0, 0, 0xe8, 0x03, 2, 0xff, 0xfe],
    ];
    for p in &bad {
        r.ext(p);
    }
    r.run(100);
    assert!(sounds(&mut r).is_empty());
    flag_at(&r.world, MY_HOME.0, MY_HOME.1);
    assert!(has(&r.hud, "ROUND 1"));
    assert!(find(&r.hud, "banner.png").is_empty());

    // a waypoint or zone is not a flag
    r.ext(&marker_of(5, 3, 0, 8000, 8000, IDLE));
    r.ext(&marker_of(6, 2, 0, 8000, 8000, IDLE));
    r.run(100);
    assert_eq!(find(&r.world, "flag.png").len(), 2);
    r.ext(&remove(1));
    r.run(100);
    assert_eq!(find(&r.world, "flag.png").len(), 1);
    assert_eq!(find(&r.hud, "chip.png").len(), 1);

    let o = r.script.call(
        "on_arena_enter",
        &[Value::String(b"Arena Two".to_vec())],
        r.now,
    );
    r.keep(o);
    r.run(100);
    assert!(find(&r.world, "flag.png").is_empty());
    assert!(find(&r.hud, "panel.png").is_empty());
    assert!(find(&r.hud, "chip.png").is_empty());
}

/// The preview key plays a made-up round without a server: a grab, a
/// capture, your flag taken, dropped and returned, a win; and it ends with
/// nothing left on screen.
#[test]
fn the_preview() {
    let mut r = Run::new();
    r.key("F9");
    r.run(200);
    assert!(has(&r.hud, "ROUND 1"), "{:?}", texts(&r.hud));
    assert_eq!(find(&r.world, "flag.png").len(), 2);
    r.run(6500);
    assert!(has(&r.hud, "DROPPED"), "{:?}", texts(&r.hud));
    r.run(8000);
    let p = sounds(&mut r);
    for want in ["grab", "capture", "taken", "returned", "win"] {
        assert!(p.contains(&format!("sounds/{want}.wav")), "{want}: {p:?}");
    }
    assert!(find(&r.world, "flag.png").is_empty());
    assert!(find(&r.hud, "panel.png").is_empty());
    assert!(find(&r.hud, "chip.png").is_empty());
}

// ---- layouts ----

/// Each text drawn with where it is and its scale.
fn placed(draws: &[Effect]) -> Vec<(String, f64, f64, f64)> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Text { text, x, y, .. },
                style,
                ..
            } => Some((
                text.clone(),
                *x,
                *y,
                style.as_deref().and_then(|s| s.scale).unwrap_or(1.0),
            )),
            _ => None,
        })
        .collect()
}

fn text_at<'a>(all: &'a [(String, f64, f64, f64)], want: &str) -> &'a (String, f64, f64, f64) {
    all.iter()
        .find(|t| t.0 == want)
        .unwrap_or_else(|| panic!("{want} in {all:?}"))
}

/// The layouts manifest.toml names, in its order.
fn manifest_layouts() -> Vec<String> {
    // Each `id = "..."` line after a `[[layout]]` line (the manifest keeps
    // `id` first in each).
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

/// A game in play with your flag carried away: 1 - 2, 4:00 left.
fn game(r: &mut Run) {
    r.ext(&state(
        2,
        2,
        240_000,
        3,
        "Capture the flag: first to 3",
        &[(1, 2), (0, 1)],
    ));
    r.ext(&marker(0, 0, MY_HOME.0 + 200, MY_HOME.1, MOVING));
    r.ext(&marker(1, 1, THEIR_HOME.0, THEIR_HOME.1, IDLE));
    r.run(100);
}

/// The pack offers classic, minimal and big-score, classic first.
#[test]
fn the_manifest_names_three_layouts_classic_first() {
    assert_eq!(manifest_layouts(), ["classic", "minimal", "big-score"]);
}

/// Classic: the panel at the top with the round, the clock, the captures and
/// the objective, and a chip for each flag under it.
#[test]
fn the_classic_layout() {
    let mut r = Run::new();
    r.layout(Some("classic"));
    game(&mut r);
    assert_eq!(find(&r.hud, "panel.png").len(), 1);
    let chips = find(&r.hud, "chip.png");
    assert_eq!(chips.len(), 2);
    assert!(chips.iter().all(|c| c.y < 120.0), "under the panel");
    for want in [
        "ROUND 2",
        "4:00",
        "Capture the flag: first to 3",
        "YOURS",
        "THEIR FLAG",
        "HOME",
    ] {
        assert!(has(&r.hud, want), "{want} in {:?}", texts(&r.hud));
    }
}

/// Minimal: no panel and no rows; one line in the top right corner with the
/// clock, the captures and a small flag each, a word only beside a flag that
/// is away.
#[test]
fn the_minimal_layout() {
    let mut r = Run::new();
    r.layout(Some("minimal"));
    game(&mut r);
    assert!(find(&r.hud, "panel.png").is_empty());
    assert!(find(&r.hud, "chip.png").is_empty());
    let flags = find(&r.hud, "flag.png");
    assert_eq!(flags.len(), 2);
    assert!(
        flags.iter().all(|f| f.y < 30.0 && f.x > 1000.0),
        "top right"
    );
    let t = placed(&r.hud);
    for want in ["4:00", "1", " - ", "2", "TAKEN"] {
        let (_, x, y, _) = text_at(&t, want);
        assert!(*y < 30.0 && *x > 900.0, "{want} in the top right: {t:?}");
    }
    for gone in [
        "HOME",
        "ROUND 2",
        "YOUR FLAG",
        "Capture the flag: first to 3",
    ] {
        assert!(!has(&r.hud, gone), "no {gone}: {t:?}");
    }
    // the clock left of the captures, the captures left of the flags
    assert!(text_at(&t, "4:00").1 < text_at(&t, "1").1);
    assert!(text_at(&t, "2").1 <= flags.iter().map(|f| f.x).fold(f64::MAX, f64::min));
}

/// Big score: the captures three times as large at the top middle, the
/// round and the clock under them, and the flags' rows at the bottom.
#[test]
fn the_big_score_layout() {
    let mut r = Run::new();
    r.layout(Some("big-score"));
    game(&mut r);
    assert!(find(&r.hud, "panel.png").is_empty());
    let t = placed(&r.hud);
    for s in ["1", " - ", "2"] {
        let (_, x, y, scale) = text_at(&t, s);
        assert_eq!(*scale, 3.0, "{s} large");
        assert!(
            *y < 20.0 && (*x - 640.0).abs() < 120.0,
            "{s} at the top middle: {t:?}"
        );
    }
    assert!(has(&r.hud, "ROUND 2  4:00"), "{:?}", texts(&r.hud));
    let chips = find(&r.hud, "chip.png");
    assert_eq!(chips.len(), 2);
    assert!(
        chips.iter().all(|c| c.y > 700.0),
        "at the bottom: {}",
        chips[0].y
    );
}

/// Any other `layout`, none, or no settings at all, draws the first:
/// classic. A layout picked later is drawn from then on.
#[test]
fn an_unknown_or_missing_layout_draws_classic() {
    let classic =
        |r: &Run| find(&r.hud, "panel.png").len() == 1 && find(&r.hud, "chip.png").len() == 2;
    let mut r = Run::new();
    game(&mut r);
    assert!(classic(&r), "no settings");
    for id in [None, Some("neon"), Some(""), Some("Minimal")] {
        r.layout(id);
        r.run(100);
        assert!(classic(&r), "{id:?}");
    }
    r.layout(Some("minimal"));
    r.run(100);
    assert!(find(&r.hud, "panel.png").is_empty(), "minimal now");
    r.layout(Some("unknown"));
    r.run(100);
    assert!(classic(&r), "back to classic");
}

/// The zone stores the pack choice as `feature.layout`: that key picks the
/// layout, and a bare `layout` key, which no zone writes, is ignored.
#[test]
fn the_layout_comes_from_feature_layout_and_a_bare_layout_key_is_ignored() {
    let big = |r: &Run| {
        let chips = find(&r.hud, "chip.png");
        find(&r.hud, "panel.png").is_empty()
            && chips.len() == 2
            && chips.iter().all(|c| c.y > 700.0)
    };
    let mut r = Run::new();
    game(&mut r);
    r.settings(Some(("feature.layout", "big-score")));
    r.run(100);
    assert!(big(&r), "feature.layout = big-score draws big-score");
    r.settings(Some(("layout", "big-score")));
    r.run(100);
    assert_eq!(
        find(&r.hud, "panel.png").len(),
        1,
        "a bare layout key draws classic"
    );
}

/// Every layout draws the flags in the world, the edge arrows and banners.
#[test]
fn every_layout_keeps_the_world_flags_arrows_and_banners() {
    for id in manifest_layouts() {
        let mut r = Run::new();
        r.layout(Some(&id));
        game(&mut r);
        r.ext(&marker(1, 1, 12000, 8192, MOVING));
        r.ext(&banner(0, NONE, 2000, "Your flag is taken"));
        r.run(100);
        assert_eq!(find(&r.world, "flag.png").len(), 2, "{id}");
        assert_eq!(
            find(&r.hud, "arrow.png").len(),
            1,
            "{id}: an arrow to the flag off screen"
        );
        assert!(has(&r.hud, "Your flag is taken"), "{id}");
    }
}

/// The row of a carried flag: its label's right edge and the state text's
/// left edge, by the fonts' advances (the display font at 0.75, the
/// client's 8 units a character), and the state text.
fn row_edges(draws: &[Effect], label: &str) -> (f64, f64, String) {
    let t = placed(draws);
    let (_, lx, ly, _) = text_at(&t, label);
    // the row's state text: the nearest TAKEN text to the right of the label
    let (state, sx, _, _) = t
        .iter()
        .filter(|e| e.0.starts_with("TAKEN") && (e.2 - ly).abs() < 1.0 && e.1 > *lx)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or_else(|| panic!("a TAKEN text right of {label} in {t:?}"));
    let label_right = lx + label.chars().count() as f64 * 11.0 * 0.75;
    let state_left = sx - state.chars().count() as f64 * 8.0;
    (label_right, state_left, state.clone())
}

/// A carrier's name too long for the flag's row is cut with '..', so the
/// row's words never run into the flag's label; a short one is whole. The
/// flag's label is short (YOURS, THEIRS) while it is carried.
#[test]
fn a_long_carrier_name_is_cut_to_its_row() {
    for (name, whole) in [
        ("Raider", true),
        ("Commander Starling Nightfall", false),
        ("Ünïcödé Wïngmän Ëxträ Löng", false),
    ] {
        let mut r = Run::new();
        r.start();
        r.visible(&[pilot(7, name, 1, 7905.0, 8190.0)]);
        r.ext(&marker(0, 0, 7906, 8192, MOVING));
        r.run(100);
        assert!(!has(&r.hud, "YOUR FLAG"), "short while carried");
        let (label_right, state_left, state) = row_edges(&r.hud, "YOURS");
        assert!(
            state_left >= label_right + 8.0,
            "{state:?} from {state_left} runs into YOURS, which ends at {label_right}"
        );
        if whole {
            assert_eq!(state, format!("TAKEN BY {name}"));
        } else {
            let cut = state.strip_prefix("TAKEN BY ").expect("the words stay");
            let kept = cut.strip_suffix("..").expect("cut with ..");
            assert!(
                !kept.is_empty() && name.starts_with(kept),
                "{cut:?} of {name:?}"
            );
        }
        // home again, the label is whole
        r.ext(&marker(0, 0, MY_HOME.0, MY_HOME.1, IDLE));
        r.run(100);
        assert!(has(&r.hud, "YOUR FLAG"), "{:?}", texts(&r.hud));
    }
}

/// Both rows side by side, each carried by a long name, stay apart: the
/// classic rows are wide enough for "THEIRS" and "TAKEN BY YOU".
#[test]
fn both_flags_carried_by_long_names() {
    let mut r = Run::new();
    r.start();
    r.visible(&[pilot(7, "Commander Starling Nightfall", 1, 7905.0, 8190.0)]);
    r.ext(&marker(0, 0, 7906, 8192, MOVING));
    r.ext(&marker(1, 1, 8192, 8192, MOVING));
    r.run(100);
    assert!(has(&r.hud, "TAKEN BY YOU"), "{:?}", texts(&r.hud));
    for label in ["YOURS", "THEIRS"] {
        let (label_right, state_left, state) = row_edges(&r.hud, label);
        assert!(state_left >= label_right + 8.0, "{label}: {state:?}");
    }
    let chips = find(&r.hud, "chip.png");
    assert_eq!(chips.len(), 2);
    assert!(chips[1].x - chips[0].x >= 240.0, "rows apart");
}
