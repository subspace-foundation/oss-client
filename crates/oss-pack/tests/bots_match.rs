//! #540: the Bots pack's match (team size) option, run against a small local
//! zone. The zone places its bots with the spec's `who_plays` and sends its
//! `LIST` again after each change, so the window shows each bot playing or
//! waiting, the match sizes, and what the zone's answer said.

use std::collections::BTreeMap;
use std::path::Path;

use oss_proto::ext::bots::{Seat, who_plays};
use oss_sandbox::client::{ClientApi, ClientState, Player, Screen, UiEvent};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script};

const IDX: u16 = 4;
const LIST: u8 = 0x10;
const RESULT: u8 = 0x11;
const MATCH_REQ: u8 = 0x06;
const PLAYING: u8 = 2;
const WAITING: u8 = 4;

fn files() -> BTreeMap<String, Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/bots/scripts/main.lua");
    BTreeMap::from([("scripts/main.lua".to_string(), std::fs::read(path).unwrap())])
}

fn state() -> ClientState {
    ClientState {
        pack_idx: IDX,
        me: Some(Player {
            pid: Some(1),
            name: Some("Pilot".into()),
            ship: Some(1),
            freq: Some(0),
            ..Player::default()
        }),
        arena_name: Some("Arena One".into()),
        api_version: 1,
        ..ClientState::default()
    }
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    sends: Vec<Vec<u8>>,
    texts: Vec<String>,
}

impl Run {
    fn new() -> Self {
        let files = files();
        let source = files["scripts/main.lua"].clone();
        let api = ClientApi::new(state());
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (script, load) = Script::load(api, &source, files, limits, 0);
        let mut run = Self {
            script,
            now: 0,
            sends: Vec::new(),
            texts: Vec::new(),
        };
        run.take(&load);
        run
    }

    fn take(&mut self, o: &Outcome) {
        assert!(o.result.is_ok(), "{o:?}");
        for e in &o.effects {
            if let Effect::Send { pack_idx, payload } = e {
                assert_eq!(*pack_idx, IDX);
                self.sends.push(payload.clone());
            }
        }
    }

    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.tick(0.01, self.now);
            self.take(&o);
            let o = self.script.advance_to(self.now);
            self.take(&o);
            let o = self
                .script
                .draw(Layer::Hud, Screen::new(1024.0, 768.0, 1.0), self.now);
            self.take(&o);
            self.texts.clear();
            for e in &o.effects {
                if let Effect::Draw { op, .. } = e {
                    if let DrawOp::Text { text, .. } = op {
                        self.texts.push(text.clone());
                    }
                }
            }
        }
    }

    fn key(&mut self, key: &str) {
        let o = self.script.ui_event(
            &UiEvent::Key {
                key: key.into(),
                down: true,
            },
            self.now,
        );
        self.take(&o);
        let o = self.script.ui_event(
            &UiEvent::Key {
                key: key.into(),
                down: false,
            },
            self.now,
        );
        self.take(&o);
        self.run(10);
    }

    fn keys(&mut self, keys: &[&str]) {
        for k in keys {
            self.key(k);
        }
    }

    fn ext(&mut self, payload: &[u8]) {
        let o = self.script.ext(payload, self.now);
        self.take(&o);
        self.run(10);
    }

    /// The line of the list that names `bot`.
    fn row(&self, bot: &str) -> String {
        self.texts
            .iter()
            .find(|t| t.contains(bot) && !t.starts_with("-="))
            .unwrap_or_else(|| panic!("no row for {bot}: {:?}", self.texts))
            .clone()
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.contains(text))
    }

    fn sent(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.sends)
    }
}

/// The arena's bots, in the order they were added: five on team 1, each a
/// lower priority than the one before.
const BOTS: [(&str, u16, u8); 5] = [
    ("Ann", 1, 5),
    ("Bo", 1, 4),
    ("Cy", 1, 3),
    ("Dee", 1, 2),
    ("Eve", 1, 1),
];

/// A pretend arena: its match sizes and the pilots on each team. Its bots are
/// [`BOTS`], placed by the spec's `who_plays`.
struct Zone {
    matches: Vec<(u16, u8)>,
    pilots: Vec<(u16, u32)>,
}

impl Zone {
    /// The arena's `LIST` now: each bot playing when `who_plays` places it and
    /// waiting otherwise, the match sizes, and each bot's skill at the arena's
    /// level.
    fn list(&self) -> Vec<u8> {
        let seats: Vec<Seat> = BOTS
            .iter()
            .map(|(_, team, prio)| Seat {
                team: *team,
                priority: *prio,
            })
            .collect();
        let play = who_plays(
            &seats,
            |t| self.matches.iter().find(|(m, _)| *m == t).map(|&(_, s)| s),
            |t| {
                self.pilots
                    .iter()
                    .find(|(p, _)| *p == t)
                    .map_or(0, |&(_, n)| n)
            },
        );
        let mut out = vec![LIST, 1, 8, BOTS.len() as u8];
        for ((name, team, prio), &plays) in BOTS.iter().zip(&play) {
            out.push(if plays { PLAYING } else { WAITING });
            out.extend_from_slice(&[3, 2]);
            out.extend_from_slice(&team.to_le_bytes());
            out.push(*prio);
            out.push(name.len() as u8);
            out.extend_from_slice(name.as_bytes());
        }
        out.push(self.matches.len() as u8);
        for (team, size) in &self.matches {
            out.extend_from_slice(&team.to_le_bytes());
            out.push(*size);
        }
        out.extend(std::iter::repeat(0).take((BOTS.len() + 1) / 2));
        out
    }

    /// The arena keeps a team's new size; 0 removes it.
    fn apply(&mut self, team: u16, size: u8) {
        match self.matches.iter().position(|(t, _)| *t == team) {
            Some(i) if size == 0 => {
                self.matches.remove(i);
            }
            Some(i) => self.matches[i].1 = size,
            None if size > 0 => self.matches.push((team, size)),
            None => {}
        }
    }
}

/// The window open, with the zone's list.
fn open_with(zone: &Zone) -> Run {
    let mut r = Run::new();
    r.run(10);
    r.key("B");
    assert_eq!(r.sent(), vec![vec![0x01]], "opening asks for the list");
    r.ext(&zone.list());
    r
}

/// #540: a team size places the arena's bots and keeps room for a pilot: the
/// highest priorities play, the rest wait, and the window says so.
#[test]
fn a_team_size_places_the_bots_and_keeps_room_for_a_pilot() {
    let mut zone = Zone {
        matches: vec![],
        pilots: vec![],
    };
    let mut r = open_with(&zone);
    for (name, ..) in BOTS {
        assert!(r.row(name).starts_with('+'), "{name}: {:?}", r.texts);
    }

    // The player asks for team 1 to be kept at 4 players.
    r.keys(&["M", "T", "1", "T", "S", "4", "S", "D"]);
    assert_eq!(r.sent(), vec![vec![MATCH_REQ, 1, 0, 4]]);
    // The zone's yes, and its new list: the four highest priorities play and
    // the last waits for room.
    zone.apply(1, 4);
    r.ext(&[RESULT, MATCH_REQ, 0]);
    r.ext(&zone.list());
    assert!(
        r.shows("Team 1 will be kept at 4 players."),
        "{:?}",
        r.texts
    );
    assert!(r.shows("Match sizes: t1 4"), "{:?}", r.texts);
    assert!(
        r.shows("Team sizes: bots join or leave to keep each team at its size"),
        "{:?}",
        r.texts
    );
    for name in ["Ann", "Bo", "Cy", "Dee"] {
        assert!(r.row(name).starts_with('+'), "{name}: {:?}", r.texts);
    }
    assert!(r.row("Eve").starts_with("- "), "{:?}", r.texts);
    assert!(
        r.shows("waiting: out of the arena until its team has room"),
        "{:?}",
        r.texts
    );

    // A pilot joins team 1: the size keeps four in all, so one more bot
    // waits.
    zone.pilots.push((1, 1));
    r.ext(&zone.list());
    for name in ["Ann", "Bo", "Cy"] {
        assert!(r.row(name).starts_with('+'), "{name}: {:?}", r.texts);
    }
    for name in ["Dee", "Eve"] {
        assert!(r.row(name).starts_with("- "), "{name}: {:?}", r.texts);
    }
}

/// #540: a size of 0 removes the size, and every bot plays again.
#[test]
fn a_size_of_zero_removes_the_size_and_every_bot_plays() {
    let mut zone = Zone {
        matches: vec![(1, 4)],
        pilots: vec![],
    };
    let mut r = open_with(&zone);
    assert!(r.shows("Match sizes: t1 4"), "{:?}", r.texts);
    assert!(r.row("Eve").starts_with("- "), "{:?}", r.texts);

    r.keys(&["M", "T", "1", "T", "S", "0", "S", "D"]);
    assert_eq!(r.sent(), vec![vec![MATCH_REQ, 1, 0, 0]]);
    zone.apply(1, 0);
    r.ext(&[RESULT, MATCH_REQ, 0]);
    r.ext(&zone.list());
    assert!(r.shows("Team 1 has no size now."), "{:?}", r.texts);
    assert!(!r.shows("Match sizes:"), "{:?}", r.texts);
    for (name, ..) in BOTS {
        assert!(r.row(name).starts_with('+'), "{name}: {:?}", r.texts);
    }
}

/// #540: a refused size keeps its reason on the status line, and the arena's
/// bots stay as they were.
#[test]
fn a_refused_match_size_keeps_its_reason() {
    let zone = Zone {
        matches: vec![],
        pilots: vec![],
    };
    let mut r = open_with(&zone);
    r.keys(&["M", "T", "2", "T", "S", "4", "S", "D"]);
    assert_eq!(r.sent(), vec![vec![MATCH_REQ, 2, 0, 4]]);
    // The arena has its eight match sizes already: code 9.
    r.ext(&[RESULT, MATCH_REQ, 9]);
    assert!(
        r.shows("This arena has match sizes for 8 teams already."),
        "{:?}",
        r.texts
    );
    for (name, ..) in BOTS {
        assert!(r.row(name).starts_with('+'), "{name}: {:?}", r.texts);
    }
}
