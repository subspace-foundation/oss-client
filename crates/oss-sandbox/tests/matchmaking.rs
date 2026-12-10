#![cfg(feature = "lua")]
//! The `example.matchmaking` example pack (`examples/matchmaking`, spec page
//! `matchmaking` 0.2.0) run against the client API with a pretend clock. Its
//! decoder and its requests pass the spec's vectors (`vectors/matchmaking/`).
//! A scripted session joins a queue, joins a group, readies in a match, plays
//! it, sees its end and takes a sub offer; a 0.1.0 zone gets no ready or group
//! controls; and what a zone sends cannot stop the pack. Every name is
//! invented.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen, UiEvent};
use oss_sandbox::widgets::{Action, Kind};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const IDX: u16 = 3;

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/matchmaking")
}

/// Every file of the pack, by pack path.
fn files() -> BTreeMap<String, Vec<u8>> {
    let dir = example();
    let mut files = BTreeMap::new();
    for sub in ["scripts", "sounds"] {
        for e in std::fs::read_dir(dir.join(sub)).unwrap() {
            let path = e.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            files.insert(format!("{sub}/{name}"), std::fs::read(&path).unwrap());
        }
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
    ["messages.json", "errors.json"]
        .iter()
        .flat_map(|f| {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/vectors/matchmaking")
                .join(f);
            let v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            v["cases"].as_array().unwrap().clone()
        })
        .collect()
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
    assert_eq!(n, 102, "decode cases");
}

/// The client's messages the pack writes, against the encode vectors for
/// them, refusals included. (The server's messages are the server's to
/// write.)
#[test]
fn the_requests_pass_the_spec_vectors() {
    let client = [
        "status_req",
        "join",
        "leave",
        "sub_accept",
        "ready",
        "group",
    ];
    let mut w = wire();
    let (mut ok, mut refused) = (0, 0);
    for case in &cases() {
        let m = &case["input"]["message"];
        if case["op"] != "encode" || !client.contains(&m["msg"].as_str().unwrap_or("")) {
            continue;
        }
        let id = case["id"].as_str().unwrap();
        let o = w.call("encode", &[value(m)], 0);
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
    assert_eq!((ok, refused), (13, 3), "request cases");
}

// ---- the server's messages ----------------------------------------------------

fn str8(out: &mut Vec<u8>, s: &str) {
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

struct Q {
    name: &'static str,
    description: &'static str,
    queued: u16,
    est_wait: u16,
    state: u8,
    wait: u16,
}

fn queues(qs: &[Q], hold: Option<u16>) -> Vec<u8> {
    let mut out = vec![0x11, qs.len() as u8];
    for q in qs {
        str8(&mut out, q.name);
        str8(&mut out, q.description);
        out.push(3);
        out.extend_from_slice(&q.queued.to_le_bytes());
        out.extend_from_slice(&q.est_wait.to_le_bytes());
        out.push(q.state);
        out.extend_from_slice(&q.wait.to_le_bytes());
    }
    if let Some(h) = hold {
        out.extend_from_slice(&h.to_le_bytes());
    }
    out
}

fn two_queues(state: u8, wait: u16, hold: Option<u16>) -> Vec<u8> {
    queues(
        &[
            Q {
                name: "2v2",
                description: "Two on two.",
                queued: 3,
                est_wait: 60,
                state,
                wait,
            },
            Q {
                name: "duel",
                description: "",
                queued: 0,
                est_wait: 0xFFFF,
                state: 0,
                wait: 0,
            },
        ],
        hold,
    )
}

fn group_state(members: &[&str], invite: &str, ticks: u32) -> Vec<u8> {
    let mut out = vec![0x16, members.len() as u8];
    for m in members {
        str8(&mut out, m);
    }
    str8(&mut out, invite);
    out.extend_from_slice(&ticks.to_le_bytes());
    out
}

/// A slot: name, ship, flags (ready 1, lagged out 2, sub wanted 4), lag-outs.
type Slot = (&'static str, u8, u8, u8);

fn match_state(id: u32, phase: u8, ticks: u32, teams: &[(u16, u16, &[Slot])]) -> Vec<u8> {
    let mut out = vec![0x12];
    out.extend_from_slice(&id.to_le_bytes());
    str8(&mut out, "2v2");
    out.push(phase);
    out.extend_from_slice(&ticks.to_le_bytes());
    out.push(teams.len() as u8);
    for (freq, score, slots) in teams {
        out.extend_from_slice(&freq.to_le_bytes());
        out.extend_from_slice(&score.to_le_bytes());
        out.extend_from_slice(&512u16.to_le_bytes());
        out.push(if *freq == 100 { 55 } else { 45 });
        out.push(slots.len() as u8);
        for (name, ship, flags, lagouts) in slots.iter() {
            str8(&mut out, name);
            out.push(*ship);
            out.push(255);
            out.push(*flags);
            out.push(*lagouts);
            out.extend_from_slice(&500u16.to_le_bytes());
        }
    }
    out
}

fn ready_check(me_ready: bool) -> Vec<u8> {
    let flags = u8::from(me_ready);
    match_state(
        42,
        2,
        3000,
        &[
            (100, 0, &[("Pilot", 0, flags, 0), ("Rook", 1, 1, 0)]),
            (101, 0, &[("Vega", 2, 0, 0), ("Orion", 3, 0, 0)]),
        ],
    )
}

fn match_end(id: u32, winner: u16, reason: u8, changes: &[(&str, u16, i16)]) -> Vec<u8> {
    let mut out = vec![0x13];
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&winner.to_le_bytes());
    out.push(reason);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(changes.len() as u8);
    for (name, freq, change) in changes {
        str8(&mut out, name);
        out.extend_from_slice(&freq.to_le_bytes());
        out.extend_from_slice(&change.to_le_bytes());
    }
    out
}

fn sub_offer(id: u32, freq: u16, expires: u32) -> Vec<u8> {
    let mut out = vec![0x14];
    out.extend_from_slice(&id.to_le_bytes());
    str8(&mut out, "2v2");
    out.extend_from_slice(&freq.to_le_bytes());
    out.push(8);
    out.extend_from_slice(&expires.to_le_bytes());
    out
}

fn result(req: u16, action: u8, status: u8, message: &str) -> Vec<u8> {
    let mut out = vec![0x15];
    out.extend_from_slice(&req.to_le_bytes());
    out.push(action);
    out.push(status);
    str8(&mut out, message);
    out
}

// ---- a session ----------------------------------------------------------------

struct Run {
    script: Script<ClientApi>,
    now: u64,
    sends: Vec<Vec<u8>>,
    sounds: Vec<String>,
    texts: Vec<String>,
    buttons: Vec<(String, String)>,
    widgets: Vec<(String, &'static str)>,
}

impl Run {
    fn new() -> Self {
        let files = files();
        let sounds = files
            .keys()
            .filter(|p| p.ends_with(".wav"))
            .cloned()
            .collect();
        let source = files["scripts/main.lua"].clone();
        let api = ClientApi::new(ClientState {
            pack_idx: IDX,
            me: Some(Player {
                pid: Some(1),
                name: Some("Pilot".into()),
                ship: Some(8),
                freq: Some(8025),
                ..Player::default()
            }),
            arena_name: Some("2v2".into()),
            api_version: 2,
            sounds,
            ..ClientState::default()
        });
        let (script, load) = Script::load(api, &source, files, limits(), 0);
        let mut run = Self {
            script,
            now: 0,
            sends: Vec::new(),
            sounds: Vec::new(),
            texts: Vec::new(),
            buttons: Vec::new(),
            widgets: Vec::new(),
        };
        run.take(&load);
        run.hud();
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
                Effect::Sound { asset, .. } => self.sounds.push(asset.clone()),
                Effect::Print(p) => panic!("the pack printed {p:?}"),
                _ => {}
            }
        }
    }

    /// Runs the client for `ms` milliseconds: a tick every 10 ms and a HUD
    /// run every 100 ms.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.tick(0.01, self.now);
            self.take(&o);
            let o = self.script.advance_to(self.now);
            self.take(&o);
            if self.now.is_multiple_of(100) {
                self.hud();
            }
        }
    }

    fn hud(&mut self) {
        let o = self
            .script
            .draw(Layer::Hud, Screen::new(1024.0, 768.0, 1.0), self.now);
        self.take(&o);
        self.texts.clear();
        self.buttons.clear();
        self.widgets.clear();
        for e in &o.effects {
            if let Effect::Draw { op, .. } = e {
                match op {
                    DrawOp::Text { text, .. } => self.texts.push(text.clone()),
                    DrawOp::Button {
                        id: Some(id),
                        label,
                        ..
                    } => self.buttons.push((id.clone(), label.clone())),
                    DrawOp::Widget(w) => self.widgets.push((
                        w.id.clone(),
                        match w.kind {
                            Kind::Window { .. } => "window",
                            Kind::Input { .. } => "input",
                            _ => "other",
                        },
                    )),
                    _ => {}
                }
            }
        }
    }

    fn ext(&mut self, payload: &[u8]) {
        let o = self.script.ext(payload, self.now);
        self.take(&o);
        self.hud();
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
            self.take(&o);
        }
        self.hud();
    }

    fn click(&mut self, id: &str) {
        assert!(self.has_button(id), "no button {id}: {:?}", self.buttons);
        let o = self
            .script
            .ui_event(&UiEvent::Click { id: id.into() }, self.now);
        self.take(&o);
        self.hud();
    }

    fn widget(&mut self, id: &str, action: Action) {
        let o = self.script.widget(id, &action, self.now);
        self.take(&o);
        self.hud();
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
}

#[test]
fn a_session_from_queue_to_match_end() {
    let mut r = Run::new();
    assert_eq!(r.sent(), vec![vec![0x01]], "STATUS_REQ on entering");

    // The queues. The window is closed and there is nothing to report yet.
    r.ext(&two_queues(0, 0, Some(0)));
    assert!(
        r.texts.is_empty() && r.buttons.is_empty(),
        "{:?}",
        r.buttons
    );
    r.key("F9");
    r.sees("Queues");
    r.sees("2v2  Two on two.");
    r.sees("3 searching, about 1:00");
    r.sees("0 searching, wait unknown");
    assert_eq!(r.widgets[0], ("mm".into(), "window"));
    assert!(r.widgets.contains(&("invite".into(), "input")));

    // Joining. The zone answers, and the wait counts up between messages.
    r.click("join:2v2");
    assert_eq!(r.sent(), vec![hex("02010003327632")]);
    r.ext(&result(1, 1, 0, ""));
    r.ext(&two_queues(1, 12, Some(0)));
    r.sees("You: 0:12");
    assert!(r.has_button("leave:2v2") && r.has_button("leave_all"));
    r.run(3000);
    r.sees("You: 0:15");

    // Closed, the window leaves one line at the top that opens it.
    r.key("F9");
    assert_eq!(r.label("open"), "Searching: 2v2 0:15  (F9)");
    r.click("open");
    r.sees("Queues");

    // A group invite, accepted.
    r.ext(&group_state(&[], "Rook", 6000));
    r.sees("Rook invites you to their group (1:00).");
    r.click("g_accept");
    assert_eq!(r.sent(), vec![hex("0602000204526f6f6b")]);
    r.ext(&group_state(&["Rook", "Pilot"], "", 0xFFFF_FFFF));
    r.sees("Rook (leads), Pilot");
    assert!(r.has_button("g_leave"));
    assert!(!r.has_button("g_disband"), "only the leader disbands");
    assert!(
        !r.widgets.iter().any(|(id, _)| id == "invite"),
        "only the leader invites"
    );

    // A match is found: a sound, and the window opens on the match card.
    r.key("F9");
    r.ext(&ready_check(false));
    assert_eq!(r.sounds, vec!["sounds/found.wav"]);
    r.sees("Match 42: 2v2");
    r.sees("Ready check, 0:30 left");
    r.sees("Freq 100, score 0, rating 512, 55% to win");
    r.sees("Freq 101, score 0, rating 512, 45% to win");
    r.sees("  Rook  Javelin  ready  500");
    r.click("ready");
    assert_eq!(r.sent(), vec![hex("05030001")]);
    r.ext(&ready_check(true));
    r.sees("You're ready.");
    r.click("unready");
    assert_eq!(r.sent(), vec![hex("05040000")]);
    r.run(2000);
    r.sees("Ready check, 0:28 left");

    // Playing, with a lag-out and an open slot on the other team.
    r.ext(&match_state(
        42,
        4,
        0xFFFF_FFFF,
        &[
            (100, 3, &[("Pilot", 0, 0, 0), ("Rook", 1, 0, 0)]),
            (101, 1, &[("Vega", 2, 2, 1), ("", 8, 4, 0)]),
        ],
    ));
    assert_eq!(r.sounds.last().map(String::as_str), Some("sounds/go.wav"));
    r.sees("Playing");
    r.sees("  Vega  Spider  lagged out  1x lag-out  500");
    r.sees("  (open slot)  spectator  needs a sub  500");
    assert!(!r.has_button("ready") && !r.has_button("unready"));

    // The end, with each player's rating change.
    r.ext(&match_end(
        42,
        100,
        1,
        &[("Pilot", 100, 12), ("Vega", 101, -9)],
    ));
    assert_eq!(r.sounds.last().map(String::as_str), Some("sounds/end.wav"));
    r.sees("Match 42 (2v2) is over: freq 100 won.");
    r.sees("  Pilot  +12");
    r.sees("  Vega  -9");
    assert!(!r.shows("Ready check") && !r.shows("Playing"));
    r.click("close_end");
    assert!(!r.shows("is over"));
}

#[test]
fn a_sub_offer_is_taken_or_lost() {
    let mut r = Run::new();
    r.sent();
    r.ext(&two_queues(1, 5, Some(0)));
    r.ext(&sub_offer(77, 101, 2000));
    r.sees("A 2v2 match needs a substitute on freq 101");
    r.sees("in any ship. 0:20 to take it.");
    r.click("sub");
    assert_eq!(
        r.sent(),
        vec![hex("0401004d000000")],
        "SUB_ACCEPT, req 1, match 77"
    );
    r.ext(&result(1, 3, 6, ""));
    r.sees("That slot was taken, or the offer withdrawn.");
    assert!(!r.has_button("sub"));

    // An offer nobody takes goes when it expires.
    r.ext(&sub_offer(78, 100, 300));
    assert!(r.has_button("sub"));
    r.run(3100);
    assert!(!r.has_button("sub"));
}

#[test]
fn refusals_and_holds_are_shown_in_plain_words() {
    let mut r = Run::new();
    r.sent();
    r.ext(&two_queues(0, 0, Some(90)));
    r.key("F9");
    r.sees("You can search again in 1:30.");
    r.click("join:duel");
    r.ext(&result(
        1,
        1,
        5,
        "You left a match: wait 1:30 before searching.",
    ));
    r.sees("You left a match: wait 1:30 before searching.");
    r.ext(&result(1, 1, 2, ""));
    r.sees("That queue doesn't take you now.");
    r.ext(&result(1, 5, 99, ""));
    r.sees("The zone refused.");
    r.run(9000);
    assert!(!r.shows("refused"), "a note fades");
    r.sees("You can search again in 1:21.");

    // Inviting by name, from the field once the player clicks it.
    let o = r.script.focus(Some("invite"), r.now);
    r.take(&o);
    r.widget("invite", Action::Type("Vega".into()));
    r.widget("invite", Action::Enter);
    let sent = r.sent();
    assert_eq!(sent.last(), Some(&hex("060200010456656761")));
}

#[test]
fn a_zone_at_0_1_0_gets_no_ready_or_group_controls() {
    let mut r = Run::new();
    r.sent();
    r.ext(&two_queues(1, 4, None));
    r.key("F9");
    r.sees("This zone's matchmaking is older: use ?ready and ?group.");
    assert!(!r.shows("Group"));
    assert!(!r.widgets.iter().any(|(id, _)| id == "invite"));
    r.ext(&ready_check(false));
    r.sees("Ready check");
    assert!(!r.has_button("ready"), "a 0.1.0 zone ignores READY");
    // Joining and leaving still work there.
    r.click("leave_all");
    assert_eq!(r.sent(), vec![hex("03010000")]);
}

#[test]
fn what_a_zone_sends_cannot_stop_the_pack() {
    let mut r = Run::new();
    r.sent();
    let junk: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x11],
        vec![0x11, 9],
        vec![0x12, 1, 2, 3],
        vec![0x13; 600],
        vec![0x16, 2, 1, b'a', 1, b'a', 0, 0, 0, 0, 0],
        vec![0x15, 0, 0, 7, 0, 0],
        vec![0x14, 0, 0, 0, 0, 1, 0xff],
        vec![0x7f, 1, 2],
        // The client's own messages, from the server: dropped.
        hex("02070003327632"),
        hex("05090001"),
        // Bytes past a message's fields are ignored.
        [two_queues(0, 0, Some(0)), vec![1, 2, 3, 4, 5]].concat(),
    ];
    for p in &junk {
        r.ext(p);
    }
    for b in 0..=255u8 {
        r.ext(&[b]);
        r.ext(&[b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    }
    assert!(r.sent().is_empty());
    assert!(r.sounds.is_empty());
    r.key("F9");
    r.sees("2v2  Two on two.");
}

/// Where the pack drew the button `id` on a HUD of `screen`, if it did.
fn button_at(run: &mut Run, screen: Screen, id: &str) -> Option<(f64, f64, f64, f64)> {
    let o = run.script.draw(Layer::Hud, screen, run.now);
    run.take(&o);
    o.effects.iter().find_map(|e| match e {
        Effect::Draw {
            op:
                DrawOp::Button {
                    x,
                    y,
                    w,
                    h,
                    id: Some(b),
                    ..
                },
            ..
        } if b == id => Some((*x, *y, *w, *h)),
        _ => None,
    })
}

#[test]
fn ready_stays_on_screen_in_the_largest_match_at_any_scale() {
    let mut r = Run::new();
    const NAMES: [&str; 8] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight",
    ];
    let qs: Vec<Q> = NAMES
        .iter()
        .enumerate()
        .map(|(i, n)| Q {
            name: n,
            description: "A queue with a long description",
            queued: 7,
            est_wait: 90,
            state: if i == 0 { 2 } else { u8::from(i % 2 == 1) },
            wait: 30,
        })
        .collect();
    r.ext(&queues(&qs, Some(0)));
    r.ext(&group_state(&["Pilot", "Rook", "Vega"], "Orion", 3000));
    const A: [&str; 8] = [
        "Pilot", "Rook", "Vega", "Orion", "Lyra", "Draco", "Ara", "Cetus",
    ];
    const B: [&str; 8] = [
        "Hydra", "Pyxis", "Norma", "Mensa", "Volans", "Crux", "Musca", "Indus",
    ];
    let a: Vec<Slot> = A.iter().map(|n| (*n, 1, 0, 1)).collect();
    let b: Vec<Slot> = B.iter().map(|n| (*n, 2, 2, 3)).collect();
    r.ext(&match_state(42, 2, 3000, &[(100, 0, &a), (101, 0, &b)]));
    r.ext(&match_end(
        41,
        100,
        1,
        &[("Pilot", 100, 12), ("Hydra", 101, -12)],
    ));
    assert!(r.has_button("ready"), "{:?}", r.buttons);
    // a 1024x768 window, at UI scale 1 and at the largest: the client's own
    // scale plus the most `ui_scale` adds (4)
    for scale in [1.0, 2.0, 5.0] {
        let (w, h) = (1024.0 / scale, 768.0 / scale);
        let (x, y, bw, bh) = button_at(&mut r, Screen::new(w, h, scale), "ready")
            .unwrap_or_else(|| panic!("no Ready at scale {scale}"));
        assert!(
            x >= 0.0 && x + bw <= w,
            "Ready across the edge at scale {scale}: x {x}"
        );
        assert!(
            y >= 0.0 && y + bh <= h,
            "Ready below the HUD at scale {scale}: y {y} of {h}"
        );
    }
}
