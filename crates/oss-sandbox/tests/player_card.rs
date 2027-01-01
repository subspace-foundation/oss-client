#![cfg(feature = "lua")]
//! The `example.player-card` example pack (`examples/player-card`, spec page
//! `player-card` 0.1.0) run against the client API. Its decoder and encoder
//! pass the spec's vectors (`vectors/player-card/`). A scripted session
//! selects ships and feeds the zone's answers through `on_ext`: a card with
//! titles and stats at the right edge, "hidden" and "not here", a stale
//! answer dropped, PM into the chat line, a friend saved and ringed on
//! screen, a full friends list, the card dragged and kept where it was
//! dropped, and what a zone sends cannot stop the pack. Every name is
//! invented.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen, UiEvent};
use oss_sandbox::store::Saved;
use oss_sandbox::widgets::{Action, Kind};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const IDX: u16 = 4;

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/player-card")
}

/// Every file of the pack, by pack path.
fn files() -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for e in std::fs::read_dir(example().join("scripts")).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        files.insert(format!("scripts/{name}"), std::fs::read(&path).unwrap());
    }
    files
}

fn limits() -> Limits {
    Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    }
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// A value from the script as JSON, numbers as floats. An empty table is a
/// list.
fn json(v: &Value) -> serde_json::Value {
    match v {
        Value::Nil => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Number(n) => serde_json::json!(*n),
        Value::String(s) => serde_json::Value::String(String::from_utf8(s.clone()).unwrap()),
        Value::Array(a) => serde_json::Value::Array(a.iter().map(json).collect()),
        Value::Object(o) if o.is_empty() => serde_json::Value::Array(Vec::new()),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), json(v))).collect(),
    }
}

/// The vectors' JSON as the script can give it back: numbers as floats, and
/// no `null` fields, since a Lua table cannot hold `nil`.
fn lua_shaped(v: &serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Number(n) => serde_json::json!(n.as_f64().unwrap()),
        serde_json::Value::Array(a) => serde_json::Value::Array(a.iter().map(lua_shaped).collect()),
        serde_json::Value::Object(o) => o
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), lua_shaped(v)))
            .collect(),
        other => other.clone(),
    }
}

/// JSON as a value to pass to the script.
fn value(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => Value::Number(n.as_f64().unwrap()),
        serde_json::Value::String(s) => Value::String(s.as_bytes().to_vec()),
        serde_json::Value::Array(a) => Value::Array(a.iter().map(value).collect()),
        serde_json::Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), value(v)))
                .collect(),
        ),
    }
}

/// The pack's `wire` module behind two globals, for the vectors.
fn wire() -> Script<ClientApi> {
    let source = b"local wire = require('wire')\n\
        function decode(p) return wire.decode(p) end\n\
        function encode(m) return wire.encode(m) end\n";
    let wire = files()
        .into_iter()
        .filter(|(k, _)| k == "scripts/wire.lua")
        .collect();
    let api = ClientApi::new(ClientState {
        pack_idx: IDX,
        api_version: 2,
        ..ClientState::default()
    });
    let (script, load) = Script::load(api, source, wire, limits(), 0);
    assert!(load.result.is_ok(), "{load:?}");
    script
}

fn cases() -> Vec<serde_json::Value> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/player-card/messages.json");
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(v["spec_version"], "0.1.0");
    v["cases"].as_array().unwrap().clone()
}

/// Every decode vector through the pack's own decoder: each message it
/// accepts, field for field, and each error by name.
#[test]
fn the_decoder_passes_the_spec_vectors() {
    let mut w = wire();
    let mut n = 0;
    for case in &cases() {
        if case["op"] != "decode" {
            continue;
        }
        n += 1;
        let id = case["id"].as_str().unwrap();
        let payload = hex(case["input"]["payload_hex"].as_str().unwrap());
        let o = w.call("decode", &[Value::String(payload)], 0);
        let got = o.result.unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let want = &case["expect"];
        if let Some(err) = want.get("error") {
            assert_eq!(got.first(), Some(&Value::Nil), "{id}: {got:?}");
            assert_eq!(got.get(1).and_then(Value::as_str), err.as_str(), "{id}");
            continue;
        }
        let got = json(got.first().unwrap_or(&Value::Nil));
        assert_eq!(got, lua_shaped(&want["ok"]), "{id}");
    }
    assert_eq!(n, 29, "decode cases");
}

/// Every encode vector through the pack's encoder, refusals included: the
/// pack sends only `CARD_REQ`, but its encoder writes the whole page.
#[test]
fn the_encoder_passes_the_spec_vectors() {
    let mut w = wire();
    let (mut ok, mut refused) = (0, 0);
    for case in &cases() {
        if case["op"] != "encode" {
            continue;
        }
        let id = case["id"].as_str().unwrap();
        let o = w.call("encode", &[value(&case["input"]["message"])], 0);
        let got = o.result.unwrap_or_else(|e| panic!("{id}: {e:?}"));
        match case["expect"].get("ok") {
            Some(want) => {
                ok += 1;
                let Some(Value::String(bytes)) = got.first() else {
                    panic!("{id}: {got:?}")
                };
                assert_eq!(*bytes, hex(want["payload_hex"].as_str().unwrap()), "{id}");
            }
            None => {
                refused += 1;
                assert_eq!(got.first(), Some(&Value::Nil), "{id}: {got:?}");
                let err = case["expect"]["error"].as_str();
                assert_eq!(got.get(1).and_then(Value::as_str), err, "{id}");
            }
        }
    }
    assert_eq!(ok + refused, 15, "encode cases");
    assert!(ok > 0 && refused > 0);
}

// ---- the zone's answers ---------------------------------------------------------

fn str8(out: &mut Vec<u8>, s: &str) {
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

/// A stats row: game type, rating (`0xFFFF` none), wins, losses, matches,
/// rank (0 unranked).
type Row = (&'static str, u16, u16, u16, u16, u16);

fn card(req: u16, pid: u16, name: &str, flags: u8, titles: &[&str], rows: &[Row]) -> Vec<u8> {
    let mut out = vec![0x11];
    out.extend_from_slice(&req.to_le_bytes());
    out.extend_from_slice(&pid.to_le_bytes());
    str8(&mut out, name);
    out.push(flags);
    out.push(titles.len() as u8);
    for t in titles {
        str8(&mut out, t);
    }
    out.push(rows.len() as u8);
    for (game_type, rating, wins, losses, matches, rank) in rows {
        str8(&mut out, game_type);
        for n in [rating, wins, losses, matches, rank] {
            out.extend_from_slice(&n.to_le_bytes());
        }
    }
    out
}

fn card_none(req: u16, pid: u16, reason: u8) -> Vec<u8> {
    let mut out = vec![0x12];
    out.extend_from_slice(&req.to_le_bytes());
    out.extend_from_slice(&pid.to_le_bytes());
    out.push(reason);
    out
}

fn card_req(req: u16, pid: u16) -> Vec<u8> {
    let mut out = vec![0x01];
    out.extend_from_slice(&req.to_le_bytes());
    out.extend_from_slice(&pid.to_le_bytes());
    out
}

// ---- a session ----------------------------------------------------------------

fn ship(pid: i64, name: &str, x: f64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(name.into()),
        ship: Some(1),
        freq: Some(1),
        x: Some(x),
        y: Some(300.0),
        on_screen: Some(true),
        // The name's box under the ship, in HUD units.
        label: Some([x - 20.0, 330.0, 40.0, 12.0]),
        ..Player::default()
    }
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    sends: Vec<Vec<u8>>,
    chat: Vec<String>,
    texts: Vec<String>,
    buttons: Vec<(String, String)>,
    /// The card window's place: x, y, w, h.
    window: Option<[f64; 4]>,
    /// The pids the world layer rings.
    rings: Vec<u16>,
    /// The HUD's size.
    screen: (f64, f64),
}

impl Run {
    fn new() -> Self {
        let files = files();
        let source = files["scripts/main.lua"].clone();
        let api = ClientApi::new(ClientState {
            pack_idx: IDX,
            me: Some(Player {
                pid: Some(1),
                name: Some("Pilot".into()),
                ship: Some(0),
                freq: Some(0),
                ..Player::default()
            }),
            visible_players: vec![
                ship(1, "Pilot", 512.0),
                ship(7, "Vega", 300.0),
                ship(8, "Rook", 700.0),
                // Names a private message can't be started to.
                ship(11, "Ace:Two", 600.0),
                ship(12, "#squad", 650.0),
                // A ship the game shows without a name.
                Player {
                    name: None,
                    ..ship(10, "", 800.0)
                },
                {
                    let mut p = ship(9, "Orion", 0.0);
                    p.on_screen = Some(false);
                    p.label = None;
                    p
                },
            ],
            arena_name: Some("public".into()),
            api_version: 2,
            ..ClientState::default()
        });
        let (script, load) = Script::load(api, &source, files, limits(), 0);
        let mut run = Self {
            script,
            now: 0,
            sends: Vec::new(),
            chat: Vec::new(),
            texts: Vec::new(),
            buttons: Vec::new(),
            window: None,
            rings: Vec::new(),
            screen: (1024.0, 768.0),
        };
        run.take(&load);
        run.draw();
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
                Effect::ChatInput(text) => self.chat.push(text.clone()),
                Effect::Print(p) => panic!("the pack printed {p:?}"),
                _ => {}
            }
        }
    }

    fn draw(&mut self) {
        self.now += 10;
        let o = self.script.draw(
            Layer::Hud,
            Screen::new(self.screen.0, self.screen.1, 1.0),
            self.now,
        );
        self.take(&o);
        self.texts.clear();
        self.buttons.clear();
        self.window = None;
        for e in &o.effects {
            if let Effect::Draw { op, .. } = e {
                match op {
                    DrawOp::Text { text, .. } => self.texts.push(text.clone()),
                    DrawOp::Button {
                        id: Some(id),
                        label,
                        ..
                    } => self.buttons.push((id.clone(), label.clone())),
                    DrawOp::Widget(w) if w.id == "card" => {
                        if let Kind::Window { x, y, w, h, .. } = w.kind {
                            self.window = Some([x, y, w, h]);
                        }
                    }
                    _ => {}
                }
            }
        }
        let o = self.script.draw(
            Layer::World,
            Screen::new(self.screen.0, self.screen.1, 1.0),
            self.now,
        );
        self.take(&o);
        self.rings = o
            .effects
            .iter()
            .filter_map(|e| match e {
                Effect::Draw {
                    op: DrawOp::Rect { .. },
                    style: Some(s),
                    ..
                } => s.follow,
                _ => None,
            })
            .collect();
    }

    fn select(&mut self, pid: Option<i64>) {
        let o = self.script.select(pid, self.now);
        self.take(&o);
        self.draw();
    }

    fn ext(&mut self, payload: &[u8]) {
        let o = self.script.ext(payload, self.now);
        self.take(&o);
        self.draw();
    }

    fn click(&mut self, id: &str) {
        assert!(self.has_button(id), "no button {id}: {:?}", self.buttons);
        let o = self
            .script
            .ui_event(&UiEvent::Click { id: id.into() }, self.now);
        self.take(&o);
        self.draw();
    }

    fn has_button(&self, id: &str) -> bool {
        self.buttons.iter().any(|(b, _)| b == id)
    }

    fn label(&self, id: &str) -> String {
        self.buttons
            .iter()
            .find(|(b, _)| b == id)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| panic!("no button {id}: {:?}", self.buttons))
    }

    fn shows(&self, what: &str) -> bool {
        self.texts.iter().any(|t| t.contains(what))
    }

    #[track_caller]
    fn sees(&self, what: &str) {
        assert!(self.shows(what), "{what:?} not in {:#?}", self.texts);
    }

    fn sent(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.sends)
    }

    fn saved_friends(&self) -> Option<String> {
        match self.script.api().store().get(b"friends") {
            Some(Saved::Text(t)) => Some(String::from_utf8(t.clone()).unwrap()),
            None => None,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_card_with_pm_and_a_friend() {
    let mut r = Run::new();
    assert!(r.sent().is_empty(), "nothing selected, nothing asked");
    assert!(r.window.is_none());

    // Selecting Vega asks for the card, and the card waits for the answer.
    r.select(Some(7));
    assert_eq!(r.sent(), vec![card_req(1, 7)]);
    r.sees("Asking the zone");

    // The card: name as the title, titles and one row per game type. An
    // unrated type says so, and a count the zone could not fit says "+".
    r.ext(&card(
        1,
        7,
        "Vega",
        0,
        &["Veteran", "Cup winner"],
        &[
            ("2v2", 1234, 12, 8, 21, 3),
            ("duel", 0xFFFF, 0xFFFF, 0, 0xFFFF, 0),
        ],
    ));
    r.sees("Veteran, Cup winner");
    r.sees("2v2: rating 1234, 12-8, 21 played, #3");
    r.sees("duel: unrated, 65535+-0, 65535+ played");
    assert!(!r.shows("duel: unrated, 65535+-0, 65535+ played, #"));
    // At the right edge, out of the way, not beside the ship.
    let [x, y, w, _] = r.window.expect("the card is drawn");
    assert!(x + w >= 1024.0 - 12.0 && x + w <= 1024.0, "{x} {w}");
    assert_eq!(y, (768.0f64 * 0.3).floor());

    // PM starts a private message in the chat line, and sends nothing.
    r.click("card_pm");
    assert_eq!(r.chat, vec![":Vega:".to_string()]);
    assert!(r.sent().is_empty());

    // Add friend keeps the name on this machine, and rings Vega's ship.
    assert!(r.rings.is_empty());
    assert_eq!(r.label("card_friend"), "Add friend");
    r.click("card_friend");
    assert_eq!(r.saved_friends().as_deref(), Some("Vega"));
    assert_eq!(r.rings, vec![7], "only the friend's ship is ringed");
    assert_eq!(r.label("card_friend"), "Unfriend");
    r.sees("Vega is a friend now.");
    assert!(r.sent().is_empty(), "friends are never sent");

    // A friend is kept through a restart of the pack.
    let store = r.script.api().store();
    let mut again = Run::new();
    assert!(again.saved_friends().is_none());
    again.script.api().update(|s| s.store = store.clone());
    let o = again.script.call("on_load", &[], again.now);
    again.take(&o);
    again.draw();
    assert_eq!(again.rings, vec![7]);

    // Unfriend takes the name off, and the store is emptied.
    r.click("card_friend");
    assert_eq!(r.saved_friends(), None);
    assert!(r.rings.is_empty());

    // Clearing the selection closes the card.
    r.select(None);
    assert!(r.window.is_none());
}

#[test]
fn hidden_not_here_own_and_stale_answers() {
    let mut r = Run::new();

    // Hidden: no stats, but PM and Add friend still work from the name the
    // game shows.
    r.select(Some(7));
    r.sent();
    r.ext(&card_none(1, 7, 1));
    r.sees("This pilot keeps their card hidden.");
    assert!(r.has_button("card_pm") && r.has_button("card_friend"));

    // A new selection asks again, and only the answer to the latest request
    // for the selected player is shown: not an earlier request's for the
    // same player, nor one for another player with the latest request's id.
    r.select(Some(9));
    r.select(Some(7));
    assert_eq!(r.sent(), vec![card_req(2, 9), card_req(3, 7)]);
    r.ext(&card(1, 7, "Vega", 0, &[], &[]));
    r.sees("Asking the zone");
    r.ext(&card(3, 9, "Orion", 0, &[], &[]));
    r.sees("Asking the zone");

    // Too many requests: Refresh asks again.
    r.ext(&card_none(3, 7, 2));
    r.sees("Asked too often");
    r.click("card_refresh");
    assert_eq!(r.sent(), vec![card_req(4, 7)]);

    // Orion is only on the radar: the card is where it always is.
    r.select(Some(9));
    assert_eq!(r.sent(), vec![card_req(5, 9)]);
    r.ext(&card_none(5, 9, 0));
    r.sees("Not in this arena.");
    let [x, _, w, _] = r.window.unwrap();
    assert!(x + w >= 1024.0 - 12.0, "{x} {w}");

    // The player's own ship: no PM or Add friend, from before the zone
    // answers, and when it answers without a card.
    r.select(Some(1));
    assert_eq!(r.sent(), vec![card_req(6, 1)]);
    r.sees("Asking the zone");
    assert!(!r.has_button("card_pm") && !r.has_button("card_friend"));
    r.ext(&card_none(6, 1, 2));
    assert!(!r.has_button("card_pm") && !r.has_button("card_friend"));
    r.click("card_refresh");
    assert_eq!(r.sent(), vec![card_req(7, 1)]);

    // A hidden flag without the own flag is ignored, as the page says.
    r.ext(&card(7, 1, "Pilot", 0b10, &[], &[]));
    assert!(!r.shows("?card on"));
    r.click("card_refresh");
    assert_eq!(r.sent(), vec![card_req(8, 1)]);

    // The player's own card, hidden: a way back.
    r.ext(&card(8, 1, "Pilot", 0b11, &[], &[]));
    r.sees("This is your card.");
    r.sees("?card on");
    r.sees("No games played yet.");
    assert!(!r.has_button("card_pm") && !r.has_button("card_friend"));
    // Nor does a click that reaches the pack anyway add the player as a
    // friend of their own, or start a message to themselves.
    for id in ["card_pm", "card_friend"] {
        let o = r.script.ui_event(&UiEvent::Click { id: id.into() }, r.now);
        r.take(&o);
    }
    assert!(r.chat.is_empty() && r.saved_friends().is_none());

    // Closing the card keeps it closed until the selection changes.
    let o = r.script.widget("card", &Action::Close, r.now);
    r.take(&o);
    r.draw();
    assert!(r.window.is_none());
    r.select(Some(7));
    assert!(r.window.is_some());
}

/// Whatever the zone sends, the pack keeps running and keeps what it shows:
/// a message the server should not send, an unknown or malformed one, and
/// names with markup-like text drawn as they are.
#[test]
fn what_the_zone_sends_cannot_stop_the_pack() {
    let mut r = Run::new();
    r.select(Some(7));
    r.sent();
    for bad in [
        vec![],
        vec![0x7f],
        card_req(1, 7),
        vec![0x11, 1, 0],
        card_none(1, 7, 9),
        vec![0x11; 600],
        card(1, 7, "Vega", 0, &["x"; 9], &[]),
        card(
            1,
            7,
            "Vega",
            0,
            &[],
            &[("2v2", 1, 1, 1, 1, 1), ("2v2", 1, 1, 1, 1, 1)],
        ),
    ] {
        r.ext(&bad);
        r.sees("Asking the zone");
    }
    r.ext(&card(1, 7, "Vega", 0, &["<b>%s</b>"], &[]));
    r.sees("<b>%s</b>");

    // A name with control characters in the card is shown, but PM and Add
    // friend use the name the game shows: the chat line takes no control
    // character, and a new line would split the saved friends list.
    r.select(Some(8));
    r.sent();
    r.ext(&card(2, 8, "Ro\nok\t", 0, &[], &[]));
    r.click("card_pm");
    assert_eq!(r.chat, vec![":Rook:".to_string()]);
    r.click("card_friend");
    assert_eq!(r.saved_friends().as_deref(), Some("Rook"));

    // With no name from the game, the card's is used only if it is plain.
    r.select(Some(10));
    r.sent();
    r.ext(&card(3, 10, "Ne\nw", 0, &[], &[]));
    assert!(!r.has_button("card_pm"), "no name to message");
    r.select(Some(8));
    r.select(Some(10));
    r.sent();
    r.ext(&card(5, 10, "Nova", 0, &[], &[]));
    r.click("card_pm");
    assert_eq!(r.chat.last().map(String::as_str), Some(":Nova:"));
}

/// A full set of titles wraps over lines inside the card, rather than
/// running past it.
#[test]
fn many_titles_wrap_inside_the_card() {
    let mut r = Run::new();
    r.select(Some(7));
    r.sent();
    let title = "Twenty-four byte title!!";
    assert_eq!(title.len(), 24);
    r.ext(&card(1, 7, "Vega", 0, &[title; 8], &[]));
    let lines: Vec<&String> = r.texts.iter().filter(|t| t.contains(title)).collect();
    assert!(lines.len() > 1, "{lines:?}");
    assert_eq!(
        lines
            .iter()
            .map(|l| l.matches(title).count())
            .sum::<usize>(),
        8
    );
    let [x, _, w, _] = r.window.unwrap();
    assert!(x >= 0.0 && x + w <= 1024.0, "{x} {w}");
}

/// The encoder refuses a rank of 0 as a number, as it refuses a rating of
/// 0xFFFF: the decoded shape gives both as no value.
#[test]
fn the_encoder_refuses_the_none_values_as_numbers() {
    let mut w = wire();
    for (rating, rank) in [(Some(0xFFFF), None), (None, Some(0))] {
        let mut row = serde_json::json!({
            "game_type": "2v2", "wins": 1, "losses": 1, "matches": 2,
        });
        if let Some(n) = rating {
            row["rating"] = n.into();
        }
        if let Some(n) = rank {
            row["rank"] = n.into();
        }
        let m = serde_json::json!({
            "msg": "card", "req": 1, "pid": 2, "name": "Vega",
            "own": false, "hidden": false, "titles": [], "stats": [row],
        });
        let got = w.call("encode", &[value(&m)], 0).result.unwrap();
        assert_eq!(got.first(), Some(&Value::Nil), "{m}");
        assert_eq!(got.get(1).and_then(Value::as_str), Some("malformed"));
    }
}

/// The player drags the card, and it stays where they dropped it: for
/// another selection, while the selected ship moves, and after the pack is
/// loaded again in the same zone with the places the client keeps for the
/// pack there (the client keeps them per zone and pack). The pack keeps no
/// place of its own.
#[test]
fn a_dropped_card_stays_put() {
    let mut r = Run::new();
    r.select(Some(7));
    r.sent();
    r.ext(&card(1, 7, "Vega", 0, &[], &[("2v2", 1234, 12, 8, 21, 3)]));
    let [x0, y0, _, _] = r.window.unwrap();

    let o = r.script.widget("card", &Action::Drop(120.0, 80.0), r.now);
    r.take(&o);
    r.draw();
    let [x, y, _, _] = r.window.unwrap();
    assert_eq!((x, y), (120.0, 80.0), "dropped, from ({x0}, {y0})");

    // Another selection, with a card of a different size.
    r.select(Some(8));
    r.sent();
    r.ext(&card(2, 8, "Rook", 0, &["Veteran", "Cup winner"], &[]));
    let [x, y, _, _] = r.window.unwrap();
    assert_eq!((x, y), (120.0, 80.0));

    // The selected ship flies across the screen.
    r.script.api().update(|s| {
        let rook = s.visible_players.iter_mut().find(|p| p.pid == Some(8));
        let rook = rook.unwrap();
        rook.x = Some(100.0);
        rook.label = Some([80.0, 500.0, 40.0, 12.0]);
    });
    r.draw();
    let [x, y, _, _] = r.window.unwrap();
    assert_eq!((x, y), (120.0, 80.0));

    // The pack saved nothing for it; the client kept the drop.
    assert!(r.saved_friends().is_none() && r.script.api().store().is_empty());
    let places = r
        .script
        .api()
        .take_window_places()
        .expect("the drop is kept");

    // Loaded again in the same zone, with the places the client
    // keeps for the pack.
    let mut again = Run::new();
    again.script.api().update(|s| s.windows = places.clone());
    again.select(Some(7));
    let [x, y, _, _] = again.window.unwrap();
    assert_eq!((x, y), (120.0, 80.0));

    // On a smaller screen, a place kept from a larger one is brought back
    // on screen, and held there from frame to frame.
    let mut big = Run::new();
    big.select(Some(7));
    let o = big
        .script
        .widget("card", &Action::Drop(960.0, 700.0), big.now);
    big.take(&o);
    let kept = big.script.api().take_window_places().expect("kept");
    let mut small = Run::new();
    small.screen = (640.0, 480.0);
    small.script.api().update(|s| s.windows = kept.clone());
    small.select(Some(7));
    small.ext(&card(2, 7, "Vega", 0, &[], &[]));
    let [x, y, w, _] = small.window.unwrap();
    assert!(x + 16.0 <= 640.0 && y + 16.0 <= 480.0, "{x} {y}");
    assert!(x + w > 0.0 && y >= 0.0, "{x} {y}");
    small.draw();
    assert_eq!(small.window.unwrap()[..2], [x, y]);
}

/// The card is one width whatever it shows: asking, an answer with long
/// titles and stat rows, or a short one. Only its height changes.
#[test]
fn the_card_keeps_its_width() {
    let mut r = Run::new();
    r.select(Some(7));
    r.sent();
    let [x, _, w, _] = r.window.unwrap();
    r.sees("Asking the zone");
    r.ext(&card(
        1,
        7,
        "Twenty_char_name_xyz",
        0,
        &["A rather long title 24ch"; 8],
        &[("a game type 16ch", 65534, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFE)],
    ));
    let [x2, _, w2, _] = r.window.unwrap();
    assert_eq!((x2, w2), (x, w));
    r.select(Some(8));
    r.sent();
    r.ext(&card_none(2, 8, 2));
    let [x3, _, w3, _] = r.window.unwrap();
    assert_eq!((x3, w3), (x, w));
}

/// Every line fits inside the card: titles and stat rows wrap between their
/// parts, and the pack's own messages between words, on a screen too small
/// for the card's usual width too. Glyphs are 8 wide in the sandbox.
#[test]
fn every_line_fits_inside_the_card() {
    fn fits(r: &Run) {
        let [_, _, w, _] = r.window.unwrap();
        for t in &r.texts {
            assert!(8.0 * t.chars().count() as f64 <= w - 16.0, "{t:?} in {w}");
        }
    }
    let mut r = Run::new();
    r.select(Some(7));
    r.sent();
    r.ext(&card(
        1,
        7,
        "Vega",
        0,
        &[],
        &[("a game type 16ch", 65534, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFE)],
    ));
    assert!(r.texts.len() > 1, "{:?}", r.texts);
    fits(&r);

    // Two titles that fill a line to the last column (14 + 2 + 22 = 38, the
    // 304 units inside the card): the comma a break leaves would be the
    // 39th, so the second title starts the next line instead.
    r.ext(&card(
        1,
        7,
        "Vega",
        0,
        &["Fourteen chars", "Twenty-two characters!", "Third"],
        &[],
    ));
    assert!(
        r.texts.iter().any(|t| t == "Fourteen chars,"),
        "{:?}",
        r.texts
    );
    fits(&r);

    let mut small = Run::new();
    small.screen = (300.0, 400.0);
    small.select(Some(7));
    small.sent();
    small.ext(&card_none(1, 7, 2));
    small.sees("Asked too often:");
    fits(&small);
}

/// PM is offered only for a name the chat line reads as one player: not one
/// with a colon, which ends the name early, nor one starting with `#`, a
/// squad. Add friend still is.
#[test]
fn pm_only_for_a_name_the_chat_line_reads_whole() {
    let mut r = Run::new();
    for pid in [11, 12] {
        r.select(Some(pid));
        r.sent();
        assert!(!r.has_button("card_pm"), "pid {pid}: {:?}", r.buttons);
        assert!(r.has_button("card_friend"));
        let o = r.script.ui_event(
            &UiEvent::Click {
                id: "card_pm".into(),
            },
            r.now,
        );
        r.take(&o);
    }
    assert!(r.chat.is_empty());
}

/// A full list of friends, well past the 2 KiB a pattern may run on, loads
/// whole; a friend that would take the saved data past 16 KiB is not added,
/// and the card says the list is full.
#[test]
fn a_full_friends_list_says_so() {
    let mut r = Run::new();
    // Names of 20 bytes, Vega's among them, filling 16384 bytes less the key
    // to the byte.
    let room = 16384 - "friends".len();
    let mut names = vec!["Vega".to_string()];
    let mut len = 4;
    let mut i = 0;
    while len + 21 <= room {
        names.push(format!("Wingmate{i:012}"));
        len += 21;
        i += 1;
    }
    names.push("z".repeat(room - len - 1));
    let full = names.join("\n");
    assert_eq!(full.len(), room);
    r.script.api().update(|s| {
        assert!(
            s.store
                .set(b"friends", Some(Saved::Text(full.clone().into_bytes())))
        );
    });
    let o = r.script.call("on_load", &[], r.now);
    r.take(&o);
    r.draw();
    assert_eq!(r.rings, vec![7], "Vega, in the full list, is ringed");
    r.select(Some(8));
    r.sent();
    r.click("card_friend");
    r.sees("Your friends list is full.");
    assert_eq!(r.label("card_friend"), "Add friend");
    assert_eq!(r.saved_friends().as_deref(), Some(full.as_str()));
}
