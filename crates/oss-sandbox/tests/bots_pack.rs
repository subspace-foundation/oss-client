#![cfg(feature = "lua")]
//! The `foundation.bots` pack (`packs/bots`, spec page `bots`, 0.4.0) run
//! against the client API with a pretend clock: its window shows each bot's
//! skill from a 0.3.0 `LIST` (and the arena's level from a 0.2.0 one), drops
//! a `LIST` whose skills break the page's rules, and its add and set forms
//! pick a skill with S and send it as the trailing `skill` byte. From a 0.4.0
//! `LIST` it shows each bot's senses, and H picks them, sent after the skill
//! (by the set form only when they change).

use std::collections::BTreeMap;
use std::path::Path;

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen, UiEvent};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script};

const IDX: u16 = 4;
const LIST: u8 = 0x10;
const ADD_REQ: u8 = 0x02;
const SET_REQ: u8 = 0x05;

fn files() -> BTreeMap<String, Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/bots/scripts/main.lua");
    BTreeMap::from([("scripts/main.lua".to_string(), std::fs::read(path).unwrap())])
}

/// The client's state, with the player's own ship from `me` (pid, name,
/// ship and team filled in where `me` leaves them out).
fn state(me: Player) -> ClientState {
    ClientState {
        pack_idx: IDX,
        me: Some(Player {
            pid: Some(1),
            name: Some("Pilot".into()),
            ship: me.ship.or(Some(1)),
            freq: Some(0),
            ..me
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
    buttons: Vec<String>,
    labels: Vec<String>,
}

impl Run {
    fn new() -> Self {
        let files = files();
        let source = files["scripts/main.lua"].clone();
        let api = ClientApi::new(state(Player::default()));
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
            buttons: Vec::new(),
            labels: Vec::new(),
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
            self.buttons.clear();
            self.labels.clear();
            for e in &o.effects {
                if let Effect::Draw { op, .. } = e {
                    match op {
                        DrawOp::Text { text, .. } => self.texts.push(text.clone()),
                        DrawOp::Button {
                            id: Some(id),
                            label,
                            ..
                        } => {
                            self.buttons.push(id.clone());
                            self.labels.push(label.clone());
                        }
                        _ => {}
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

    fn click(&mut self, id: &str) {
        assert!(
            self.buttons.iter().any(|b| b == id),
            "no button {id}: {:?}",
            self.buttons
        );
        let o = self
            .script
            .ui_event(&UiEvent::Click { id: id.into() }, self.now);
        self.take(&o);
        self.run(10);
    }

    /// The player is at world pixels `(x, y)`, in ship `ship` (8 spectates).
    fn at(&mut self, x: f64, y: f64, ship: i64) {
        self.script.api().set_state(state(Player {
            ship: Some(ship),
            x: Some(x),
            y: Some(y),
            ..Player::default()
        }));
        self.run(10);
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

/// A bot as `LIST` has it: playing, a Spider that roams, team 1, priority 5.
fn bot(name: &str) -> Vec<u8> {
    let mut out = vec![2, 3, 2, 1, 0, 5, name.len() as u8];
    out.extend_from_slice(name.as_bytes());
    out
}

/// A `LIST` that lets the player manage bots, of `names` and no match sizes,
/// followed by `skills` (none for a 0.2.0 zone).
fn list(names: &[&str], skills: &[u8]) -> Vec<u8> {
    let mut out = vec![LIST, 1, 8, names.len() as u8];
    for n in names {
        out.extend(bot(n));
    }
    out.push(0);
    out.extend_from_slice(skills);
    out
}

/// The window open, with a list from the zone.
fn open_with(payload: &[u8]) -> Run {
    let mut r = Run::new();
    r.run(10);
    r.key("B");
    assert_eq!(r.sent(), vec![vec![0x01]], "opening asks for the list");
    r.ext(payload);
    r
}

#[test]
fn the_list_shows_each_bots_skill() {
    // The spec's example: Sparrow, hard.
    let mut r = open_with(&list(&["Sparrow"], &[0x03]));
    assert!(r.shows("Skill"), "a Skill column: {:?}", r.texts);
    assert!(r.row("Sparrow").ends_with("hard"), "{:?}", r.row("Sparrow"));

    // Three bots: the low four bits first, and the last byte's high bits
    // unused.
    r.ext(&list(&["Ann", "Bo", "Cy"], &[0x41, 0x00]));
    assert!(r.row("Ann").ends_with("easy"), "{}", r.row("Ann"));
    assert!(r.row("Bo").ends_with("expert"), "{}", r.row("Bo"));
    assert!(r.row("Cy").ends_with("arena"), "{}", r.row("Cy"));
}

#[test]
fn a_zone_without_skills_shows_the_arenas_level() {
    let r = open_with(&list(&["Sparrow", "Wren"], &[]));
    assert!(r.row("Sparrow").ends_with("arena"), "{}", r.row("Sparrow"));
    assert!(r.row("Wren").ends_with("arena"), "{}", r.row("Wren"));
}

#[test]
fn a_list_with_bad_skills_is_dropped_whole() {
    let mut r = open_with(&list(&["Sparrow"], &[0x02]));
    assert!(r.row("Sparrow").ends_with("normal"));
    // A skill of 5, then a skills block one byte short: each LIST is dropped
    // and the window keeps the last good one.
    r.ext(&list(&["Wren"], &[0x05]));
    r.ext(&list(&["Ann", "Bo", "Cy"], &[0x21]));
    r.ext(&list(&["Dee", "Eve"], &[0x52]));
    assert!(r.row("Sparrow").ends_with("normal"), "{:?}", r.texts);
    for gone in ["Wren", "Ann", "Dee"] {
        assert!(!r.shows(gone), "{gone}: {:?}", r.texts);
    }
}

#[test]
fn the_add_form_picks_a_skill_and_sends_it_last() {
    let mut r = open_with(&list(&[], &[]));
    r.key("A");
    assert!(r.buttons.iter().any(|b| b == "skill"), "{:?}", r.buttons);
    assert!(
        r.shows("arena"),
        "the arena's level to start: {:?}",
        r.texts
    );

    // A deploy without a pick asks for the arena's level, skill 0, and the
    // arena's senses, by sending none.
    r.key("D");
    assert_eq!(r.sent(), vec![vec![ADD_REQ, 1, 2, 0, 0, 5, 0, 0]]);

    // S steps easy, normal, hard; the spec's example: a Spider that roams
    // on team 1, "Sparrow", hard.
    r.key("A");
    r.keys(&["3", "S", "S", "S"]);
    assert!(r.shows("hard"), "{:?}", r.texts);
    r.keys(&[
        "T", "1", "T", "N", "S", "P", "A", "R", "R", "O", "W", "Enter",
    ]);
    r.key("D");
    let mut want = vec![ADD_REQ, 3, 2, 1, 0, 5, 7];
    want.extend_from_slice(b"Sparrow");
    want.push(3);
    assert_eq!(r.sent(), vec![want]);

    // A patrol's skill comes after its route; S wraps from expert to arena.
    r.key("A");
    // The form keeps the last bot's fields: ship 3, team 1, "Sparrow", hard.
    r.keys(&["R", "R", "S"]);
    assert!(r.shows("expert"), "{:?}", r.texts);
    r.keys(&["W", "1", "0", "Enter", "2", "0", "W", "D"]);
    let mut want = vec![ADD_REQ, 3, 4, 1, 0, 5, 7];
    want.extend_from_slice(b"Sparrow");
    want.extend_from_slice(&[1, 10, 0, 20, 0, 4]);
    assert_eq!(r.sent(), vec![want]);
    r.key("A");
    r.key("S");
    assert!(r.shows("arena"), "{:?}", r.texts);
}

#[test]
fn the_set_form_changes_a_skill() {
    let mut r = open_with(&list(&["Sparrow"], &[0x03]));
    r.click("set:Sparrow");
    assert!(
        r.shows("hard"),
        "the form starts at the bot's skill: {:?}",
        r.texts
    );
    assert!(r.shows("next starts"), "{:?}", r.texts);
    r.key("S");
    assert!(r.shows("expert"), "{:?}", r.texts);
    r.keys(&["T", "2", "T", "P", "8", "D"]);
    // The spec's example: "Sparrow", team 2, priority 8, expert.
    let mut want = vec![SET_REQ, 7];
    want.extend_from_slice(b"Sparrow");
    want.extend_from_slice(&[2, 0, 8, 4]);
    assert_eq!(r.sent(), vec![want]);

    // Back to the arena's level: S from expert wraps to 0.
    r.click("set:Sparrow");
    r.keys(&["S", "S", "D"]);
    let mut want = vec![SET_REQ, 7];
    want.extend_from_slice(b"Sparrow");
    want.extend_from_slice(&[1, 0, 5, 0]);
    assert_eq!(r.sent(), vec![want]);
}

/// A 0.4.0 `LIST`: `flags` (bit 0 manage, bit 1 machine by default, bit 2 no
/// machine), then `names`, their `skills` and the `machine` bits.
fn list4(flags: u8, names: &[&str], skills: &[u8], machine: u16) -> Vec<u8> {
    let mut out = list(names, skills);
    out[1] = flags;
    out.extend_from_slice(&machine.to_le_bytes());
    out
}

#[test]
fn the_list_shows_each_bots_senses_when_the_zone_sends_them() {
    // A 0.3.0 zone: no Senses column.
    let mut r = open_with(&list(&["Sparrow"], &[0x03]));
    assert!(!r.shows("Senses"), "{:?}", r.texts);
    // Ann machine (bit 0), Bo human, Cy machine (bit 2).
    r.ext(&list4(1, &["Ann", "Bo", "Cy"], &[0x41, 0x00], 0b101));
    assert!(r.shows("Senses"), "{:?}", r.texts);
    assert!(r.row("Ann").ends_with("machine"), "{}", r.row("Ann"));
    assert!(r.row("Bo").ends_with("human"), "{}", r.row("Bo"));
    assert!(r.row("Bo").contains("expert"), "{}", r.row("Bo"));
    assert!(r.row("Cy").ends_with("machine"), "{}", r.row("Cy"));
    // One byte of machine bits is truncated: the LIST is dropped whole.
    let mut short = list(&["Dee"], &[0x01]);
    short.push(1);
    r.ext(&short);
    assert!(!r.shows("Dee"), "{:?}", r.texts);
    assert!(r.shows("Ann"), "{:?}", r.texts);
}

#[test]
fn the_add_form_picks_senses_and_sends_them_after_the_skill() {
    let mut r = open_with(&list4(1 | 2, &[], &[], 0));
    r.key("A");
    assert!(r.buttons.iter().any(|b| b == "senses"), "{:?}", r.buttons);
    // The arena's own senses, which this zone says are machine.
    assert!(r.shows("arena (machine)"), "{:?}", r.texts);
    // The spec's example: "Sparrow", hard, machine senses.
    r.keys(&["3", "S", "S", "S", "H", "H"]);
    assert!(r.shows("machine"), "{:?}", r.texts);
    r.keys(&[
        "T", "1", "T", "N", "S", "P", "A", "R", "R", "O", "W", "Enter", "D",
    ]);
    let mut want = vec![ADD_REQ, 3, 2, 1, 0, 5, 7];
    want.extend_from_slice(b"Sparrow");
    want.extend_from_slice(&[3, 2]);
    assert_eq!(r.sent(), vec![want]);
    // H wraps from machine to the arena's own.
    r.key("A");
    r.key("H");
    assert!(r.shows("arena (machine)"), "{:?}", r.texts);
    // A zone that has said nothing of senses: the arena's own, unnamed.
    let mut r = open_with(&list(&[], &[]));
    r.key("A");
    assert!(r.shows("arena") && !r.shows("arena ("), "{:?}", r.texts);
}

#[test]
fn an_arena_without_machine_senses_skips_them() {
    let mut r = open_with(&list4(1 | 4, &[], &[], 0));
    r.key("A");
    assert!(r.shows("arena (human)"), "{:?}", r.texts);
    r.key("H");
    assert!(r.shows("human"), "{:?}", r.texts);
    // From human, H goes back to the arena's own: machine is not offered.
    r.key("H");
    assert!(r.shows("arena (human)"), "{:?}", r.texts);
    r.key("D");
    assert_eq!(r.sent(), vec![vec![ADD_REQ, 1, 2, 0, 0, 5, 0, 0]]);
}

#[test]
fn the_set_form_sends_senses_only_when_changed() {
    // Sparrow, expert, human senses.
    let mut r = open_with(&list4(1, &["Sparrow"], &[0x04], 0));
    r.click("set:Sparrow");
    assert!(r.buttons.iter().any(|b| b == "senses"), "{:?}", r.buttons);
    // Unchanged senses are not sent, so the zone leaves them.
    r.keys(&["T", "2", "T", "P", "8", "D"]);
    let mut want = vec![SET_REQ, 7];
    want.extend_from_slice(b"Sparrow");
    want.extend_from_slice(&[2, 0, 8, 4]);
    assert_eq!(r.sent(), vec![want]);
    // H from human: machine. The spec's example has it the other way.
    r.click("set:Sparrow");
    r.keys(&["H", "D"]);
    let mut want = vec![SET_REQ, 7];
    want.extend_from_slice(b"Sparrow");
    want.extend_from_slice(&[1, 0, 5, 4, 2]);
    assert_eq!(r.sent(), vec![want]);
    // The spec's example: "Sparrow", team 2, priority 8, expert, human senses.
    r.ext(&list4(1, &["Sparrow"], &[0x04], 1));
    r.click("set:Sparrow");
    r.keys(&["H", "H", "T", "2", "T", "P", "8", "D"]);
    let mut want = vec![SET_REQ, 7];
    want.extend_from_slice(b"Sparrow");
    want.extend_from_slice(&[2, 0, 8, 4, 1]);
    assert_eq!(r.sent(), vec![want]);
}

// --- #416: the window from the keyboard alone ------------------------------

const REMOVE_REQ: u8 = 0x03;

/// The window takes an editing capture (lua-client-api 0.17.0), so Enter,
/// Delete and the arrows reach it.
#[test]
fn the_window_takes_an_editing_capture() {
    let r = open_with(&list(&[], &[]));
    assert!(r.script.api().has_capture());
    assert!(r.script.api().has_edit_capture());
}

/// A bot added with the arrows, digits and Enter alone: the arrows move the
/// > marker between fields and Left/Right step a choice.
#[test]
fn a_bot_is_added_from_the_keyboard_alone() {
    let mut r = open_with(&list(&[], &[]));
    r.key("A");
    assert!(
        r.shows(" > Ship"),
        "the arrows start on the ship: {:?}",
        r.texts
    );
    assert!(r.shows("Up/Down field"), "a key hint: {:?}", r.texts);
    // Ship: Right to the Javelin. Behaviour: Right from roam to chase.
    r.keys(&["Right", "Down", "Right"]);
    assert!(r.shows("2 Javelin") && r.shows("chase"), "{:?}", r.texts);
    // Team: digits type it and Enter keeps it. Priority: Right from 5 to 6.
    r.keys(&["Down", "1", "2", "Enter", "Down", "Right"]);
    // Skill and senses as they are; the name: Enter starts it, Enter keeps it.
    r.keys(&["Down", "Down", "Down"]);
    assert!(r.shows(" > Name"), "{:?}", r.texts);
    assert!(r.shows("Enter edit"), "{:?}", r.texts);
    r.keys(&["Enter", "S", "K", "Y", "Enter"]);
    assert!(r.sent().is_empty(), "nothing sent yet");
    // Up to the senses, then Enter deploys.
    r.keys(&["Up", "Enter"]);
    let mut want = vec![ADD_REQ, 2, 3, 12, 0, 6, 3];
    want.extend_from_slice(b"Sky");
    want.push(0);
    assert_eq!(r.sent(), vec![want]);
    assert!(r.shows("Bots in"), "back to the list: {:?}", r.texts);
}

/// Esc puts back what was there before the edit; outside an edit it goes
/// back to the list.
#[test]
fn esc_undoes_an_edit_and_then_goes_back() {
    let mut r = open_with(&list(&[], &[]));
    r.key("A");
    r.keys(&["Down", "Down", "1", "2", "Enter"]);
    assert!(r.shows(" > Team       12"), "{:?}", r.texts);
    r.keys(&["4", "Esc"]);
    assert!(
        r.shows(" > Team       12"),
        "the team as it was: {:?}",
        r.texts
    );
    // The name, by its letter: Esc puts back the empty name.
    r.keys(&["N", "Q", "Esc"]);
    assert!(r.shows("(the zone picks)"), "{:?}", r.texts);
    // Delete clears the team, and Esc puts it back too.
    r.keys(&["Up", "Up", "Up", "Up", "Delete"]);
    assert!(
        r.shows(" > Team       _") || r.shows(" > Team        "),
        "{:?}",
        r.texts
    );
    r.key("Esc");
    assert!(r.shows(" > Team       12"), "{:?}", r.texts);
    r.key("Esc");
    assert!(r.shows("Bots in"), "{:?}", r.texts);
    assert!(r.sent().is_empty());
}

/// The client ends the capture on Esc; after an Esc that undid an edit, the
/// window's key takes the keys back instead of closing the window.
#[test]
fn after_an_esc_the_windows_key_takes_the_keys_again() {
    let mut r = open_with(&list(&[], &[]));
    r.key("A");
    r.keys(&["N", "Q", "Esc"]);
    let o = r.script.release_keys(oss_sandbox::Release::Esc, r.now);
    r.take(&o);
    r.run(10);
    assert!(!r.script.api().has_capture());
    assert!(r.shows("B takes the keys again"), "{:?}", r.texts);
    r.key("B");
    assert!(r.script.api().has_edit_capture(), "taken again");
    assert!(r.shows("-= New bot =-"), "still open: {:?}", r.texts);
    // Held again, B closes it.
    r.key("B");
    assert!(r.texts.is_empty(), "{:?}", r.texts);
}

/// In the list Up/Down pick a bot, Delete asks before removing it, and
/// Enter opens its Set form.
#[test]
fn the_list_picks_removes_and_sets_a_bot_by_key() {
    let mut r = open_with(&list(&["Ann", "Bo"], &[]));
    assert!(r.row("Ann").starts_with("+>"), "{}", r.row("Ann"));
    assert!(r.shows("Del remove"), "{:?}", r.texts);
    r.key("Down");
    assert!(r.row("Bo").starts_with("+>"), "{}", r.row("Bo"));
    assert!(r.row("Ann").starts_with("+ "), "{}", r.row("Ann"));
    // Delete asks; N keeps the bot.
    r.key("Delete");
    assert!(r.shows("Remove Bo from this arena?"), "{:?}", r.texts);
    r.key("N");
    assert!(r.sent().is_empty());
    // Delete and Enter remove it.
    r.keys(&["Delete", "Enter"]);
    let mut want = vec![REMOVE_REQ, 2];
    want.extend_from_slice(b"Bo");
    assert_eq!(r.sent(), vec![want]);
    // The zone's new list: the pick, on the bot gone, falls back to Ann.
    // Enter opens her form, Right raises the priority and Enter applies it.
    r.ext(&list(&["Ann"], &[]));
    assert!(r.row("Ann").starts_with("+>"), "{}", r.row("Ann"));
    r.key("Enter");
    assert!(r.shows("-= Ann =-"), "{:?}", r.texts);
    r.keys(&["Down", "Right", "Enter"]);
    let mut want = vec![SET_REQ, 3];
    want.extend_from_slice(b"Ann");
    want.extend_from_slice(&[1, 0, 6, 0]);
    assert_eq!(r.sent(), vec![want]);
}

/// A list the player may only look at: no marker, and Delete and Enter do
/// nothing.
#[test]
fn a_view_only_list_takes_no_edits() {
    let mut payload = list(&["Ann"], &[]);
    payload[1] = 0;
    let mut r = open_with(&payload);
    assert!(r.row("Ann").starts_with("+ "), "{}", r.row("Ann"));
    r.keys(&["Down", "Delete", "Enter"]);
    assert!(r.sent().is_empty());
    assert!(r.shows("Bots in"), "{:?}", r.texts);
    assert!(r.shows("Esc close"), "{:?}", r.texts);
}

/// Every button drawn at 640x400, as (button, panel) rectangles.
fn boxes_at_640(r: &mut Run) -> Vec<([f64; 4], [f64; 4])> {
    let o = r
        .script
        .draw(Layer::Hud, Screen::new(640.0, 400.0, 1.0), r.now);
    let mut panel = [0.0; 4];
    let mut out = Vec::new();
    for e in &o.effects {
        if let Effect::Draw { op, .. } = e {
            match op {
                DrawOp::Panel { x, y, w, h, .. } => panel = [*x, *y, *w, *h],
                DrawOp::Button { x, y, w, h, .. } => out.push(([*x, *y, *w, *h], panel)),
                _ => {}
            }
        }
    }
    out
}

/// #416: at 640 wide the new-bot form's nine foot buttons wrap onto a
/// second row inside the window instead of running off its right edge.
#[test]
fn the_foot_buttons_stay_inside_the_window_at_640() {
    let mut r = open_with(&list(&["Ann"], &[]));
    for view in [None, Some("A"), Some("Esc"), Some("M")] {
        if let Some(k) = view {
            r.key(k);
        }
        let boxes = boxes_at_640(&mut r);
        assert!(!boxes.is_empty());
        for ([x, y, w, h], [px, py, pw, ph]) in boxes {
            assert!(
                x >= px && x + w <= px + pw && y >= py && y + h <= py + ph,
                "{view:?}: button {:?} outside the window {:?}",
                [x, y, w, h],
                [px, py, pw, ph]
            );
        }
    }
}

/// #416: with the zone's senses shown, a list row is longer than the
/// window's usual width; the window widens, so no row runs under its Set
/// and Remove buttons.
#[test]
fn the_set_and_remove_buttons_never_cover_a_row() {
    let mut r = open_with(&list4(1, &["Kestrel", "Sparrow"], &[0x00], 0));
    let o = r
        .script
        .draw(Layer::Hud, Screen::new(640.0, 400.0, 1.0), r.now);
    let mut rows = Vec::new();
    let mut sets = Vec::new();
    for e in &o.effects {
        if let Effect::Draw { op, .. } = e {
            match op {
                DrawOp::Text { x, y, text, .. }
                    if text.contains("Javelin") || text.contains("Spider") =>
                {
                    rows.push((*x, *y, text.clone()))
                }
                DrawOp::Button { x, label, .. } if label == "Set" => sets.push(*x),
                _ => {}
            }
        }
    }
    assert_eq!((rows.len(), sets.len()), (2, 2), "{rows:?} {sets:?}");
    // The sandbox's text is 8 pixels a character.
    for (x, _, text) in &rows {
        let end = x + 8.0 * text.chars().count() as f64;
        assert!(
            sets.iter().all(|s| end <= *s),
            "{text:?} ends at {end}, Set at {sets:?}"
        );
    }
}

// --- #427: patrol points by where you are and by map square ---------------

/// The patrol `ADD_REQ` for the form's defaults (a Warbird on team 0,
/// priority 5, no name) with `route` in tiles, at the arena's level.
fn patrol_add(route: &[(u16, u16)]) -> Vec<u8> {
    let mut want = vec![ADD_REQ, 1, 4, 0, 0, 5, 0, route.len() as u8];
    for (x, y) in route {
        want.extend_from_slice(&x.to_le_bytes());
        want.extend_from_slice(&y.to_le_bytes());
    }
    want.push(0);
    want
}

/// A new patrol, its route being typed.
fn typing_route() -> Run {
    let mut r = open_with(&list(&[], &[]));
    r.keys(&["A", "R", "R", "W"]);
    assert!(r.shows("patrol"), "{:?}", r.texts);
    r
}

/// Y adds where the player is, in tiles, in a ship and spectating; the form
/// shows where that is while the route is typed, and follows the player.
#[test]
fn here_adds_the_players_own_position() {
    let mut r = typing_route();
    r.at(8848.0, 8976.0, 1);
    assert!(r.shows("You: K11 (tile 553,561)"), "{:?}", r.texts);
    r.key("Y");
    // Spectating, somewhere else: the line follows, and Here is a button too.
    r.at(1000.0, 15000.0, 8);
    assert!(r.shows("You: B19 (tile 62,937)"), "{:?}", r.texts);
    r.click("here");
    assert!(
        r.shows("K11 (553,561)  B19 (62,937)"),
        "the route shows both: {:?}",
        r.texts
    );
    r.keys(&["W", "D"]);
    assert_eq!(r.sent(), vec![patrol_add(&[(553, 561), (62, 937)])]);
}

/// Without a position yet, Y says so and adds nothing.
#[test]
fn here_without_a_position_says_so() {
    let mut r = typing_route();
    assert!(r.shows("You: not known yet"), "{:?}", r.texts);
    r.key("Y");
    assert!(r.shows("not known"), "{:?}", r.texts);
    r.keys(&["W", "D"]);
    assert!(r.sent().is_empty(), "no route, no bot");
    assert!(r.shows("A patrol needs a waypoint"), "{:?}", r.texts);
}

/// A map square is its centre tile; a tile pair still works, with Enter or
/// Right between x and y; a square's letter ends the waypoint before it,
/// so letters alone make a route (a client before the editing capture).
#[test]
fn squares_and_tile_pairs_make_waypoints() {
    let mut r = typing_route();
    r.keys(&[
        "G", "7", "Enter", "5", "1", "2", "Enter", "3", "0", "0", "Enter",
    ]);
    r.keys(&["1", "0", "Right", "2", "0"]);
    assert!(
        r.shows("G7 (332,332)  K6 (512,300)  10,20"),
        "{:?}",
        r.texts
    );
    r.keys(&["Enter", "T", "2", "0", "A", "1", "W", "D"]);
    assert_eq!(
        r.sent(),
        vec![patrol_add(&[
            (332, 332),
            (512, 300),
            (10, 20),
            (998, 998),
            (25, 25)
        ])]
    );
}

/// Enter with nothing typed ends the route, as W does; Backspace takes the
/// last waypoint back to be typed again.
#[test]
fn enter_ends_the_route_and_backspace_takes_one_back() {
    let mut r = typing_route();
    r.keys(&["G", "7", "Enter", "H", "1", "2", "Enter", "Backspace"]);
    assert!(r.shows("G7 (332,332)  H12"), "{:?}", r.texts);
    r.keys(&["Backspace", "0", "Enter", "Enter"]);
    assert!(
        r.shows("Route      G7 (332,332)  H10 (384,486)"),
        "{:?}",
        r.texts
    );
    assert!(!r.shows("You:"), "the route is no longer being typed");
    r.key("D");
    assert_eq!(r.sent(), vec![patrol_add(&[(332, 332), (384, 486)])]);
}

/// A number over 1023 says what it looks like and keeps nothing of it,
/// rather than silently cutting it short; a square off the map says so.
#[test]
fn out_of_range_input_says_so() {
    let mut r = typing_route();
    r.keys(&["8", "1", "9", "2"]);
    assert!(
        r.shows("Tiles go up to 1023 (8192 looks like pixels: tile 512)"),
        "{:?}",
        r.texts
    );
    r.keys(&["5", "1", "2", "Enter", "9", "9", "9", "9"]);
    assert!(r.shows("9999 looks like pixels: tile 624"), "{:?}", r.texts);
    r.keys(&["4", "Enter", "G", "2", "5"]);
    assert!(r.shows("Map squares go A-T and 1-20"), "{:?}", r.texts);
    r.keys(&["W", "D"]);
    // G2 stands: the 5 was refused.
    assert_eq!(r.sent(), vec![patrol_add(&[(512, 4), (332, 76)])]);
}

/// A route holds 16 waypoints; the 17th is refused, with a reason.
#[test]
fn a_route_holds_sixteen_waypoints() {
    let mut r = typing_route();
    r.at(8848.0, 8976.0, 1);
    for _ in 0..17 {
        r.key("Y");
    }
    assert!(r.shows("up to 16 waypoints"), "{:?}", r.texts);
    r.keys(&["W", "D"]);
    assert_eq!(r.sent(), vec![patrol_add(&[(553, 561); 16])]);
}

/// From the arrows: Enter on the route starts typing it, and the route
/// keeps what it had.
#[test]
fn the_route_is_typed_from_the_arrows() {
    let mut r = typing_route();
    r.keys(&["G", "7", "W"]);
    // Up to the name and back down to the route.
    r.keys(&["Up", "Down"]);
    assert!(r.shows(" > Route      G7 (332,332)"), "{:?}", r.texts);
    assert!(r.shows("Enter edit"), "{:?}", r.texts);
    r.keys(&["Enter", "B", "2", "Enter", "Enter", "D"]);
    assert_eq!(r.sent(), vec![patrol_add(&[(332, 332), (76, 76)])]);
}

// --- #540: the match (team size) option says what it does ------------------

const MATCH_REQ: u8 = 0x06;
const RESULT: u8 = 0x11;

/// The zone's yes to `request`: a `RESULT` with code 0.
fn result_ok(request: u8) -> Vec<u8> {
    vec![RESULT, request, 0]
}

/// A `LIST` that lets the player manage bots, with no bots and the zone's
/// match sizes as (team, size) pairs.
fn list_with_sizes(sizes: &[(u16, u8)]) -> Vec<u8> {
    let mut out = vec![LIST, 1, 8, 0, sizes.len() as u8];
    for (team, size) in sizes {
        out.extend_from_slice(&team.to_le_bytes());
        out.push(*size);
    }
    out
}

/// A `LIST` that lets the player manage bots: `bots` as (state byte, team,
/// name) — 1 joining, 2 playing, 3 leaving, 4 waiting — and the zone's
/// match sizes as (team, size) pairs.
fn list_of(bots: &[(u8, u16, &str)], sizes: &[(u16, u8)]) -> Vec<u8> {
    let mut out = vec![LIST, 1, 8, bots.len() as u8];
    for (state, team, name) in bots {
        out.extend_from_slice(&[*state, 3, 2]);
        out.extend_from_slice(&team.to_le_bytes());
        out.extend_from_slice(&[5, name.len() as u8]);
        out.extend_from_slice(name.as_bytes());
    }
    out.push(sizes.len() as u8);
    for (team, size) in sizes {
        out.extend_from_slice(&team.to_le_bytes());
        out.push(*size);
    }
    out
}

/// #540: the list's M key is named for what it sets, the form says in plain
/// words that a size limits how many of the team's bots join its pilots and
/// that the zone adds no bots, and the request carries the team and size.
#[test]
fn the_team_size_form_says_what_a_size_does() {
    let mut r = open_with(&list_with_sizes(&[]));
    assert!(
        r.labels.iter().any(|l| l == "M Team sizes"),
        "the list's key hint for M: {:?}",
        r.labels
    );
    r.key("M");
    for line in [
        "-= Team size =-",
        "Size S limits how many of team T's bots join its pilots:",
        "they fill the places pilots leave, by priority, and the",
        "rest wait out of the arena. The zone adds no bots: A adds",
        "them. S 0 removes the size.",
    ] {
        assert!(r.shows(line), "the form says {line:?}: {:?}", r.texts);
    }
    for promise in ["join or leave", "fields"] {
        assert!(!r.shows(promise), "no {promise:?}: {:?}", r.texts);
    }
    r.keys(&["T", "1", "T", "S", "4", "S", "D"]);
    assert_eq!(r.sent(), vec![vec![MATCH_REQ, 1, 0, 4]]);
}

/// #540: the zone's yes says the new size and how the team's bots compare
/// with it, counting only that team's bots; the list shows the same for
/// each size, under a line saying who comes first.
#[test]
fn a_new_size_says_how_the_team_s_bots_compare_with_it() {
    let bots = [(2, 1, "Vega"), (2, 1, "Lyra"), (2, 2, "Rhea")];
    let mut r = open_with(&list_of(&bots, &[]));
    r.keys(&["M", "T", "1", "T", "S", "1", "S", "D"]);
    assert_eq!(r.sent(), vec![vec![MATCH_REQ, 1, 0, 1]]);
    r.ext(&result_ok(MATCH_REQ));
    assert!(
        r.shows("Team 1's size is 1 now: 2 bots, at most 1 plays"),
        "the status line: {:?}",
        r.texts
    );
    r.ext(&list_of(
        &[(2, 1, "Vega"), (3, 1, "Lyra"), (2, 2, "Rhea")],
        &[(1, 1)],
    ));
    assert!(
        r.shows("Team sizes: pilots play first, then bots by priority"),
        "{:?}",
        r.texts
    );
    assert!(
        r.shows("Team 1, size 1: 2 bots, at most 1 plays"),
        "the list: {:?}",
        r.texts
    );
}

/// #540: the window goes by the count of the team's bots, not by the
/// states in the zone's list. After a size is raised, a bot due back still
/// shows waiting for a few seconds; the window does not say it is left out.
#[test]
fn a_raised_size_is_not_read_from_a_bot_still_waiting() {
    let mut r = open_with(&list_of(&[(2, 1, "Vega"), (4, 1, "Lyra")], &[(1, 1)]));
    assert!(
        r.shows("Team 1, size 1: 2 bots, at most 1 plays"),
        "{:?}",
        r.texts
    );
    r.keys(&["M", "T", "1", "T", "S", "2", "S", "D"]);
    r.ext(&result_ok(MATCH_REQ));
    assert!(
        r.shows("Team 1's size is 2 now: 2 bots, as many as its size"),
        "{:?}",
        r.texts
    );
    // The zone's next list: the new size, and Lyra still waiting, due back.
    r.ext(&list_of(&[(2, 1, "Vega"), (4, 1, "Lyra")], &[(1, 2)]));
    assert!(
        r.shows("Team 1, size 2: 2 bots, as many as its size"),
        "{:?}",
        r.texts
    );
    assert!(!r.shows("at most"), "{:?}", r.texts);
}

/// #540: a team with fewer bots than its size, or none, says so, with no
/// number of places, which would depend on its pilots (the window cannot
/// count them).
#[test]
fn a_size_above_the_team_s_bots_says_it_has_fewer() {
    let mut r = open_with(&list_of(&[(2, 1, "Vega")], &[]));
    r.keys(&["M", "T", "1", "T", "S", "4", "S", "D"]);
    r.ext(&result_ok(MATCH_REQ));
    assert!(
        r.shows("Team 1's size is 4 now: 1 bot, fewer than its size"),
        "{:?}",
        r.texts
    );
    r.run(6000);
    r.keys(&["M", "T", "7", "T", "S", "2", "S", "D"]);
    r.ext(&result_ok(MATCH_REQ));
    assert!(r.shows("Team 7's size is 2 now: no bots"), "{:?}", r.texts);
    r.ext(&list_of(&[(2, 1, "Vega")], &[(1, 4), (7, 2)]));
    assert!(
        r.shows("Team 1, size 4: 1 bot, fewer than its size"),
        "{:?}",
        r.texts
    );
    assert!(r.shows("Team 7, size 2: no bots"), "{:?}", r.texts);
    assert!(!r.shows("room for"), "{:?}", r.texts);
}

/// #540: a size of 0 removes it, and the yes says the team's bots can all
/// play; the list then shows no sizes.
#[test]
fn a_size_of_0_removes_it() {
    let mut r = open_with(&list_of(&[(2, 1, "Vega"), (4, 1, "Lyra")], &[(1, 1)]));
    r.keys(&["M", "T", "1", "T", "S", "0", "S", "D"]);
    assert_eq!(r.sent(), vec![vec![MATCH_REQ, 1, 0, 0]]);
    r.ext(&result_ok(MATCH_REQ));
    assert!(
        r.shows("Team 1 has no size now: all its bots can play."),
        "{:?}",
        r.texts
    );
    r.run(6000);
    r.ext(&list_of(&[(2, 1, "Vega"), (4, 1, "Lyra")], &[]));
    assert!(!r.shows("Team sizes"), "{:?}", r.texts);
    assert!(!r.shows("Team 1, size"), "{:?}", r.texts);
}

/// #540: the window says what a size means only once the zone took it: a
/// refused one says why, and nothing more.
#[test]
fn a_refused_size_is_not_reported() {
    let mut r = open_with(&list_of(&[(2, 1, "Vega")], &[]));
    r.keys(&["M", "T", "1", "T", "S", "4", "S", "D"]);
    r.ext(&[RESULT, MATCH_REQ, 9]);
    assert!(
        r.shows("This arena has match sizes for 8 teams already."),
        "{:?}",
        r.texts
    );
    assert!(!r.shows("size is"), "{:?}", r.texts);
    r.ext(&list_of(&[(2, 1, "Vega")], &[]));
    assert!(!r.shows("Team 1, size"), "{:?}", r.texts);
}

/// #540: a refused size keeps its reason on the status line.
#[test]
fn a_refused_match_size_shows_its_reason() {
    let mut r = open_with(&list(&[], &[]));
    r.keys(&["M", "T", "2", "T", "S", "4", "S", "D"]);
    assert_eq!(r.sent(), vec![vec![MATCH_REQ, 2, 0, 4]]);
    // Code 9: the arena has match sizes for 8 teams already.
    r.ext(&[RESULT, MATCH_REQ, 9]);
    assert!(
        r.shows("This arena has match sizes for 8 teams already."),
        "{:?}",
        r.texts
    );
}

/// A 0.5.0 `LIST` with `flags`, the bots `names` (each as [`bot`] has it, on
/// team 1), the last `fill` of them the zone's fill bots, and `sizes` as
/// `(team, size)`; every bot at the arena's skill and human senses.
fn list5(flags: u8, names: &[&str], fill: u8, sizes: &[(u16, u8)]) -> Vec<u8> {
    let mut out = vec![LIST, flags, 8, names.len() as u8];
    for n in names {
        out.extend(bot(n));
    }
    out.push(sizes.len() as u8);
    for (team, size) in sizes {
        out.extend(team.to_le_bytes());
        out.push(*size);
    }
    out.extend(std::iter::repeat_n(0, names.len().div_ceil(2)));
    out.extend([0, 0, fill]);
    out
}

const FILL_TEAMS: u8 = 0b1001;

/// oss-client#608: the zone's fill bots are listed as the zone's, with no
/// Set or Remove, the arrows pass them by, and the count is of the bots
/// players added.
#[test]
fn fill_bots_show_as_the_zones_and_cannot_be_changed() {
    let mut r = open_with(&list5(FILL_TEAMS, &["Ann", "Bo", "Bot1", "Bot2"], 2, &[]));
    assert!(r.row("Bot1").contains("t1    zone "), "{}", r.row("Bot1"));
    assert!(r.row("Ann").contains("t1    5    "), "{}", r.row("Ann"));
    assert!(r.shows("zone: the zone's own bot"), "{:?}", r.texts);
    assert!(r.shows("2 of 8 bots, 2 of the zone's"), "{:?}", r.texts);
    assert!(r.buttons.contains(&"rm:Ann".to_string()), "{:?}", r.buttons);
    for id in ["set:Bot1", "rm:Bot1", "set:Bot2", "rm:Bot2"] {
        assert!(!r.buttons.iter().any(|b| b == id), "{id}: {:?}", r.buttons);
    }
    // The arrows go round Ann and Bo only.
    r.keys(&["Down", "Down", "Down"]);
    assert!(r.row("Bo").starts_with("+>"), "{:?}", r.texts);
    r.key("Delete");
    assert!(r.shows("Remove Bo from this arena?"), "{:?}", r.texts);
    r.key("N");
    r.key("X");
    assert!(r.shows("Remove all 2 bots players added?"), "{:?}", r.texts);
    r.key("N");

    // Only fill bots: nothing to pick, change or remove.
    r.ext(&list5(FILL_TEAMS, &["Bot1"], 1, &[]));
    assert!(r.shows("0 of 8 bots, 1 of the zone's"), "{:?}", r.texts);
    assert!(!r.row("Bot1").starts_with("+>"), "{}", r.row("Bot1"));
    assert!(
        !r.labels.iter().any(|l| l.contains("Remove all")),
        "{:?}",
        r.labels
    );
    r.keys(&["Enter", "Delete", "X"]);
    assert!(
        r.shows("Bots in Arena One"),
        "still the list: {:?}",
        r.texts
    );
    assert!(r.sent().is_empty());

    // A list without the fill byte has none.
    r.ext(&list(&["Ann", "Bot1"], &[]));
    assert!(!r.shows("zone: the zone's own"), "{:?}", r.texts);
    assert!(r.shows("2 of 8 bots"), "{:?}", r.texts);
}

/// The team-size text says the zone fills the team when the arena fills
/// teams, and otherwise that the size only caps it, counting only the bots
/// players added.
#[test]
fn team_size_text_says_whether_the_zone_fills_the_team() {
    let mut r = open_with(&list5(
        FILL_TEAMS,
        &["Ann", "Bot1", "Bot2"],
        2,
        &[(1, 3), (2, 2)],
    ));
    assert!(
        r.shows("Team 1, size 3: 1 bot, the zone fills the rest"),
        "{:?}",
        r.texts
    );
    assert!(
        r.shows("Team 2, size 2: the zone fills it"),
        "{:?}",
        r.texts
    );
    r.key("M");
    assert!(r.shows("The zone fills places still"), "{:?}", r.texts);
    assert!(!r.shows("The zone adds no bots"), "{:?}", r.texts);
    r.key("Esc");

    r.ext(&list5(0b0001, &["Ann"], 0, &[(1, 3), (2, 2)]));
    assert!(
        r.shows("Team 1, size 3: 1 bot, fewer than its size"),
        "{:?}",
        r.texts
    );
    assert!(r.shows("Team 2, size 2: no bots"), "{:?}", r.texts);
    r.key("M");
    assert!(r.shows("The zone adds no bots"), "{:?}", r.texts);
    assert!(!r.shows("The zone fills places"), "{:?}", r.texts);
}

/// The bots page's `LIST` decode vectors (0.5.0), each read by the pack:
/// one the page calls malformed leaves the window showing the last good
/// list; any other shows each bot's row, each team size, the count and
/// whether the player may manage, as the vector expects.
#[test]
fn the_pack_reads_the_pages_list_vectors() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/bots/messages.json");
    let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(doc["spec_version"], "0.5.0");
    let hex = |s: &str| -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let pad = |s: &str, n: usize| format!("{s:<n$.n$}");
    let ships = [
        "Warbird",
        "Javelin",
        "Spider",
        "Leviathan",
        "Terrier",
        "Weasel",
        "Lancaster",
        "Shark",
    ];
    let baseline = list(&["Baseline"], &[]);
    let mut r = open_with(&baseline);
    let mut ran = 0;
    for case in doc["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        if case["op"] != "decode"
            || !id.starts_with("decode-list")
            || id.starts_with("decode-list-req")
        {
            continue;
        }
        ran += 1;
        r.ext(&baseline);
        assert!(r.shows("Baseline"), "{id}: {:?}", r.texts);
        r.ext(&hex(case["input"]["payload_hex"].as_str().unwrap()));
        let Some(ok) = case["expect"].get("ok") else {
            assert!(r.shows("Baseline"), "{id}: dropped whole: {:?}", r.texts);
            continue;
        };
        let manage = ok["manage"].as_bool().unwrap();
        let bots = ok["bots"].as_array().unwrap();
        let fill = bots.iter().filter(|b| b["fill"] == true).count();
        let own = bots.len() - fill;
        let mut sel = true;
        for b in bots {
            let is_fill = b["fill"] == true;
            let mark = match b["state"].as_str().unwrap() {
                "joining" => '>',
                "playing" => '+',
                "leaving" => '<',
                _ => '-',
            };
            let picked = manage && !is_fill && std::mem::take(&mut sel);
            let skill = match b["skill"].as_str().unwrap_or("default") {
                "default" => "arena",
                s => s,
            };
            let prio = if is_fill {
                "zone".to_string()
            } else {
                b["priority"].to_string()
            };
            let mut row = format!(
                "{mark}{} {}{}{}{}{}",
                if picked { '>' } else { ' ' },
                pad(b["name"].as_str().unwrap(), 21),
                pad(b["behaviour"].as_str().unwrap(), 7),
                pad(ships[b["ship"].as_u64().unwrap() as usize - 1], 10),
                pad(&format!("t{}", b["team"]), 6),
                pad(&prio, 5),
            );
            match b["senses"].as_str() {
                Some(senses) => row.push_str(&format!("{}{senses}", pad(skill, 7))),
                None => row.push_str(skill),
            }
            assert!(
                r.texts.contains(&row),
                "{id}: no row {row:?} in {:?}",
                r.texts
            );
            let name = b["name"].as_str().unwrap();
            let has_buttons = r.buttons.contains(&format!("rm:{name}"));
            assert_eq!(has_buttons, manage && !is_fill, "{id}: {row}");
        }
        assert!(!r.shows("Baseline"), "{id}: {:?}", r.texts);
        for m in ok["matches"].as_array().unwrap() {
            let line = format!("Team {}, size {}: ", m["team"], m["size"]);
            assert!(
                r.texts.iter().any(|t| t.starts_with(&line)),
                "{id}: {line:?} {:?}",
                r.texts
            );
        }
        let mut count = format!("{own} of {} bots", ok["max"]);
        if fill > 0 {
            count.push_str(&format!(", {fill} of the zone's"));
        }
        if !manage {
            count.push_str("  (view only)");
        }
        assert!(r.texts.contains(&count), "{id}: {count:?} {:?}", r.texts);
        assert_eq!(r.shows("zone: the zone's own"), fill > 0, "{id}");
    }
    assert!(ran >= 46, "{ran} cases");
}
