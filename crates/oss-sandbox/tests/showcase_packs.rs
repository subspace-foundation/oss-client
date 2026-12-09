#![cfg(feature = "lua")]
//! The Pack API 2 showcase packs in `examples/` run against the client API
//! with a pretend clock: Control Deck (widgets and saved data), Arena Board
//! (game state), Fireworks (graphics), Soundtrack (sound and music) and
//! Round HUD (a game-mode HUD).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{
    BallSeen, ClientApi, ClientState, FlagSeen, GameEvent, Listed, Player, Screen, UiEvent,
};
use oss_sandbox::store::Saved;
use oss_sandbox::widgets::{Action, Kind};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script};

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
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

/// The camera is at (8192, 8192) on a 1280 by 800 screen at a zoom of 1,
/// so world x 8192 + d is HUD x 640 + d.
fn screen() -> Screen {
    Screen {
        camera_x: 8192.0,
        camera_y: 8192.0,
        ..Screen::new(1280.0, 800.0, 1.0)
    }
}

fn pilot(pid: i64, freq: i64, dx: f64, dy: f64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(format!("Pilot{pid}")),
        ship: Some(1),
        freq: Some(freq),
        x: Some(8192.0 + dx),
        y: Some(8192.0 + dy),
        vx: Some(0.0),
        vy: Some(0.0),
        rotation: Some(0),
        alive: Some(true),
        on_screen: Some(dx.abs() < 640.0 && dy.abs() < 400.0),
        label: Some([640.0 + dx, 400.0 + dy + 14.0, 60.0, 12.0]),
        ..Player::default()
    }
}

/// An event player: no position.
fn who(pid: i64, freq: i64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(format!("Pilot{pid}")),
        ship: Some(1),
        freq: Some(freq),
        ..Player::default()
    }
}

fn kill(killer: Player, killed: Player) -> GameEvent {
    GameEvent::Kill {
        killer,
        killed,
        bounty: 10,
        flags: 0,
    }
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    /// Every effect since the last `take`, but draws.
    effects: Vec<Effect>,
    /// What the last run of each draw hook drew.
    hud: Vec<Effect>,
    world: Vec<Effect>,
    under: Vec<Effect>,
}

impl Run {
    fn new(pack: &str, state: ClientState) -> Self {
        let dir = example(pack);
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
            me: state.me.clone().or_else(|| Some(pilot(1, 0, 0.0, 0.0))),
            arena_name: Some("Arena One".into()),
            api_version: 2,
            images,
            sounds,
            ..state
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
            world: Vec::new(),
            under: Vec::new(),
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

    /// Runs the client for `ms` milliseconds: the tick every 10 ms and the
    /// draw hooks every 100 ms.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.tick(0.01, self.now);
            self.keep(o);
            let o = self.script.advance_to(self.now);
            self.keep(o);
            if self.now.is_multiple_of(100) {
                self.hud = self.draws(Layer::Hud);
                self.world = self.draws(Layer::World);
                self.under = self.draws(Layer::Under);
            }
        }
    }

    fn take(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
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

    fn click(&mut self, id: &str) {
        let o = self
            .script
            .ui_event(&UiEvent::Click { id: id.into() }, self.now);
        self.keep(o);
    }

    fn widget(&mut self, id: &str, action: Action) {
        let o = self.script.widget(id, &action, self.now);
        assert!(!o.effects.is_empty() || o.result.is_ok(), "{o:?}");
        self.keep(o);
    }

    fn game(&mut self, ev: GameEvent) {
        let o = self.script.game(&ev, self.now);
        self.keep(o);
    }

    fn update(&self, f: impl FnOnce(&mut ClientState)) {
        self.script.api().update(f);
    }
}

/// The texts a draw list holds.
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

/// The images a draw list holds: asset and tint.
fn images(draws: &[Effect]) -> Vec<(String, Option<[u8; 4]>)> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Image { asset, .. },
                style,
                ..
            } => Some((asset.clone(), style.as_ref().and_then(|s| s.tint))),
            _ => None,
        })
        .collect()
}

/// The images of one asset a draw list holds: x, y, rotate and follow.
fn placed(draws: &[Effect], want: &str) -> Vec<(f64, f64, f64, Option<u16>)> {
    draws
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op: DrawOp::Image { asset, x, y, .. },
                style,
                ..
            } if asset == want => Some((
                *x,
                *y,
                style.as_ref().and_then(|s| s.rotate).unwrap_or(0.0),
                style.as_ref().and_then(|s| s.follow),
            )),
            _ => None,
        })
        .collect()
}

/// The sounds played: asset, placed or not, pitch and key.
fn sounds(effects: &[Effect]) -> Vec<(String, bool, f64, Option<String>)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Sound {
                asset, pos, opts, ..
            } => Some((
                asset.clone(),
                pos.is_some(),
                opts.as_ref().map_or(1.0, |o| o.pitch),
                opts.as_ref().and_then(|o| o.key.clone()),
            )),
            _ => None,
        })
        .collect()
}

fn played(effects: &[Effect]) -> Vec<String> {
    sounds(effects).into_iter().map(|s| s.0).collect()
}

fn hex(s: &str) -> [u8; 4] {
    let n = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).unwrap();
    [n(1), n(3), n(5), 255]
}

// Control Deck

/// The window holds every kind of widget; a toggle, the slider, the list
/// and the text field change what is drawn; Save keeps the settings, which
/// come back on the next start.
#[test]
fn control_deck_widgets_change_the_hud_and_save() {
    let mut r = Run::new("control-deck", ClientState::default());
    r.run(200);
    let kinds: Vec<&str> = r
        .script
        .api()
        .widgets()
        .iter()
        .map(|w| match w.kind {
            Kind::Window { .. } => "window",
            Kind::Toggle { .. } => "toggle",
            Kind::Slider { .. } => "slider",
            Kind::Input { .. } => "input",
            Kind::List { .. } => "list",
        })
        .collect();
    for k in ["window", "toggle", "slider", "input", "list"] {
        assert!(kinds.contains(&k), "{k}: {kinds:?}");
    }
    assert!(texts(&r.hud).contains(&"N".to_string()), "the compass");

    // The compass off.
    r.widget("compass", Action::Switch);
    r.run(100);
    assert!(!texts(&r.hud).contains(&"N".to_string()));

    // Ember: the reticle takes its colour.
    r.widget("theme", Action::Pick(2));
    r.run(100);
    let reticle: Vec<_> = images(&r.hud)
        .into_iter()
        .filter(|(a, _)| a == "assets/img/reticle.png")
        .collect();
    assert_eq!(
        reticle.first().and_then(|r| r.1),
        Some(hex("#ffa04d")),
        "{reticle:?}"
    );

    // A callsign over the ship: typing reaches the field once it has focus.
    let o = r.script.focus(Some("callsign"), r.now);
    r.keep(o);
    r.widget("callsign", Action::Type("nova".into()));
    r.run(100);
    assert!(
        texts(&r.hud).contains(&"NOVA".to_string()),
        "{:?}",
        texts(&r.hud)
    );

    // Save, and start again with what was saved.
    r.click("save");
    r.run(100);
    let store = r.script.api().store();
    assert_eq!(store.get(b"theme"), Some(&Saved::Number(2.0)));
    assert_eq!(store.get(b"compass"), Some(&Saved::Number(0.0)));
    let mut again = Run::new(
        "control-deck",
        ClientState {
            store,
            ..ClientState::default()
        },
    );
    again.run(200);
    let t = texts(&again.hud);
    assert!(
        t.contains(&"NOVA".to_string()) && !t.contains(&"N".to_string()),
        "{t:?}"
    );

    // Reset brings the defaults back; the key closes the window.
    again.click("reset");
    again.run(100);
    assert!(texts(&again.hud).contains(&"N".to_string()));
    again.key("F9");
    again.run(100);
    assert!(again.script.api().widgets().is_empty(), "closed");
}

// Arena Board

/// The board ranks the pilots and the teams from the game state; a flag
/// off screen gets an arrow at the edge; a goal gets a banner.
#[test]
fn arena_board_shows_the_game_state() {
    let listed = |pid, name: &str, freq, kills, points| Listed {
        pid,
        name: name.into(),
        freq,
        kills: Some(kills),
        deaths: Some(2),
        points: Some(points),
    };
    let mut r = Run::new(
        "arena-board",
        ClientState {
            players: vec![
                listed(1, "Pilot1", 0, 4, 900),
                listed(2, "Rival", 1, 9, 1500),
                listed(3, "Wing", 0, 1, 300),
            ],
            visible_players: vec![pilot(1, 0, 0.0, 0.0), pilot(2, 1, 200.0, 0.0)],
            flags: vec![
                FlagSeen {
                    id: 1,
                    x: 8192.0 + 100.0,
                    y: 8192.0,
                    freq: Some(0),
                },
                FlagSeen {
                    id: 2,
                    x: 8192.0 + 3000.0,
                    y: 8192.0,
                    freq: Some(1),
                },
            ],
            balls: vec![BallSeen {
                id: 1,
                x: 8192.0,
                y: 8192.0 - 2000.0,
                carrier: None,
            }],
            ..ClientState::default()
        },
    );
    r.run(300);
    let t = texts(&r.hud);
    let rival = t
        .iter()
        .position(|s| s.contains("Rival"))
        .expect("Rival listed");
    let me = t
        .iter()
        .position(|s| s.contains("Pilot1"))
        .expect("me listed");
    assert!(rival < me, "by points: {t:?}");
    // On screen: an icon on the flag; off screen: arrows at the edge.
    let arrows = images(&r.hud)
        .iter()
        .filter(|(a, _)| a == "assets/img/arrow.png")
        .count();
    assert!(
        arrows >= 2,
        "the far flag and the ball: {:?}",
        images(&r.hud)
    );
    // Each arrow points at what it marks: the far flag is to the right
    // (a quarter turn clockwise from up), the ball straight up.
    let arrows = placed(&r.hud, "assets/img/arrow.png");
    let right = std::f64::consts::FRAC_PI_2;
    assert!(
        arrows
            .iter()
            .any(|a| a.0 > 1000.0 && (a.2 - right).abs() < 0.1),
        "{arrows:?}"
    );
    assert!(
        arrows.iter().any(|a| a.1 < 200.0 && a.2.abs() < 0.1),
        "{arrows:?}"
    );
    assert!(
        images(&r.hud)
            .iter()
            .any(|(a, _)| a == "assets/img/flag.png")
    );

    r.game(GameEvent::Goal { freq: 1, pid: None });
    r.run(200);
    assert!(
        texts(&r.hud).iter().any(|s| s.contains("GOAL")),
        "{:?}",
        texts(&r.hud)
    );
}

// Fireworks

/// A kill on screen sends up a rocket from where the ship died, with a
/// placed sound; at the top it bursts on the world layer; a kill the client
/// does not show sends nothing. The bubble sits on the under layer.
#[test]
fn fireworks_burst_where_ships_die() {
    let rival = pilot(2, 1, 200.0, 0.0);
    let mut r = Run::new(
        "fireworks",
        ClientState {
            visible_players: vec![
                pilot(1, 0, 0.0, 0.0),
                rival.clone(),
                pilot(3, 0, 5000.0, 0.0),
            ],
            ..ClientState::default()
        },
    );
    r.run(200);
    // The bubble follows the ship, centred on it; only your team's.
    let bubbles = placed(&r.under, "assets/img/bubble.png");
    assert!(
        bubbles.contains(&(-42.0, -42.0, 0.0, Some(1))),
        "{bubbles:?}"
    );
    assert!(bubbles.iter().all(|b| b.3 != Some(2)), "{bubbles:?}");
    r.take();

    r.game(kill(who(1, 0), who(2, 1)));
    r.run(100);
    let s = sounds(&r.take());
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!((s[0].0.as_str(), s[0].1), ("sounds/launch.wav", true));
    r.run(900);
    let e = r.take();
    assert!(
        played(&e).contains(&"sounds/burst.wav".to_string()),
        "{e:?}"
    );
    let bursts: Vec<_> = e
        .iter()
        .filter_map(|e| match e {
            Effect::Burst(b) => Some(b.layer),
            _ => None,
        })
        .collect();
    assert!(
        !bursts.is_empty() && bursts.iter().all(|l| *l == Layer::World),
        "{bursts:?}"
    );
    assert!(
        texts(&r.world).contains(&"NICE SHOT!".to_string()),
        "{:?}",
        texts(&r.world)
    );

    // Pilot 3 is not on screen.
    r.game(kill(who(2, 1), who(3, 0)));
    r.run(1000);
    assert!(played(&r.take()).is_empty());

    // The preview show: five rockets.
    r.key("F9");
    r.run(1500);
    let launches = played(&r.take())
        .iter()
        .filter(|a| *a == "sounds/launch.wav")
        .count();
    assert_eq!(launches, 5);
}

// Soundtrack

fn music(effects: &[Effect]) -> Vec<(Option<String>, f64, f64)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Music(m) => Some((m.asset.clone(), m.fade, m.crossfade)),
            _ => None,
        })
        .collect()
}

/// The music fades in when the pack starts, crossfades to the other track
/// and fades out when turned off; kills rise in pitch, the third plays the
/// fanfare under its key, and a death stops it; others' kills play placed.
#[test]
fn soundtrack_music_and_event_sounds() {
    let mut r = Run::new(
        "soundtrack",
        ClientState {
            visible_players: vec![pilot(1, 0, 0.0, 0.0), pilot(2, 1, -300.0, 0.0)],
            ..ClientState::default()
        },
    );
    r.run(200);
    let e = r.take();
    assert_eq!(music(&e), [(Some("sounds/arena.ogg".into()), 2.5, 0.0)]);

    r.widget("tracks", Action::Pick(2));
    r.run(100);
    assert_eq!(
        music(&r.take()),
        [(Some("sounds/drift.ogg".into()), 2.0, 3.0)]
    );
    r.run(1000);
    r.widget("music", Action::Switch);
    r.run(100);
    let off = music(&r.take());
    assert_eq!(off.len(), 1);
    assert_eq!(off[0].0, None);
    assert_eq!(
        r.script.api().store().get(b"track"),
        Some(&Saved::Number(2.0))
    );

    // The window folds to its title bar and back.
    r.widget("soundtrack", Action::Collapse);
    r.run(100);
    let shown = r.script.api().widgets();
    assert!(!shown.iter().any(|w| w.id == "music"), "folded");
    r.widget("soundtrack", Action::Collapse);
    r.run(100);
    assert!(r.script.api().widgets().iter().any(|w| w.id == "music"));

    let mut pitches = Vec::new();
    for _ in 0..3 {
        r.game(kill(who(1, 0), who(2, 1)));
        r.run(200);
        let s = sounds(&r.take());
        pitches.push(s.iter().find(|s| s.0 == "sounds/kill.wav").unwrap().2);
        if pitches.len() == 3 {
            assert!(
                s.iter()
                    .any(|s| s.0 == "sounds/streak.wav" && s.3.as_deref() == Some("streak")),
                "{s:?}"
            );
        }
    }
    assert!(pitches.windows(2).all(|w| w[1] > w[0]), "{pitches:?}");

    r.game(kill(who(2, 1), who(1, 0)));
    r.run(100);
    let e = r.take();
    assert!(e.contains(&Effect::StopSound("streak".into())), "{e:?}");
    assert!(played(&e).contains(&"sounds/death.wav".to_string()));

    // Someone else's kill on screen: a blip where the ship died.
    r.update(|s| s.visible_players.push(pilot(3, 0, 300.0, 0.0)));
    r.game(kill(who(2, 1), who(3, 0)));
    r.run(100);
    let s = sounds(&r.take());
    assert_eq!(s.len(), 1);
    assert_eq!((s[0].0.as_str(), s[0].1), ("sounds/blip.wav", true));
}

// Round HUD

/// A warm-up counts down 3, 2, 1 with ticks and starts the round with GO;
/// kills score for the killer's team; at the end the banner names the
/// winner. With the zone's own timer, the HUD shows that instead.
#[test]
fn round_hud_runs_a_round() {
    let mut r = Run::new("round-hud", ClientState::default());
    r.run(6_500);
    assert!(
        played(&r.take()).is_empty(),
        "no tick before the last three"
    );
    r.run(3_600);
    let e = played(&r.take());
    assert_eq!(
        e.iter().filter(|a| *a == "sounds/tick.wav").count(),
        3,
        "{e:?}"
    );
    assert!(e.contains(&"sounds/go.wav".to_string()));
    assert!(
        texts(&r.hud).iter().any(|t| t.starts_with("ROUND 1")),
        "{:?}",
        texts(&r.hud)
    );

    r.game(kill(who(1, 0), who(2, 1)));
    r.game(kill(who(4, 0), who(2, 1)));
    r.game(kill(who(2, 1), who(1, 0)));
    r.run(100);
    let e = played(&r.take());
    assert_eq!(e.iter().filter(|a| *a == "sounds/point.wav").count(), 3);
    let t = texts(&r.hud);
    assert!(
        t.contains(&"2".to_string()) && t.contains(&"1".to_string()),
        "{t:?}"
    );

    r.run(120_000);
    assert!(played(&r.take()).contains(&"sounds/end.wav".to_string()));
    assert!(
        texts(&r.hud).contains(&"YOUR TEAM WINS".to_string()),
        "{:?}",
        texts(&r.hud)
    );

    // The zone shows a timer and scores: the HUD shows them.
    r.update(|s| {
        s.scores.timer = Some(75.0);
        s.scores.teams = [(0, 4), (1, 6)].into_iter().collect();
    });
    r.run(100);
    let t = texts(&r.hud);
    assert!(
        t.contains(&"ZONE".to_string()) && t.contains(&"1:15".to_string()),
        "{t:?}"
    );
}
