//! The client's game-hud decoder (`oss_sandbox::game_hud`) against the spec's
//! vectors: every `decode` case for `HUD_STATE` and `HUD_TIMER`, and the
//! payload cases. The other message types are the packs' to decode, so their
//! cases are checked only to come back as another type. The `encode` cases
//! are the server's.

use std::path::Path;

use oss_sandbox::game_hud::{ANCHORS, GameClock, LOOKS, Message, PHASES, decode, reads_timers};
use serde_json::{Value as Json, json};

fn cases(file: &str) -> Vec<Json> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/game-hud")
        .join(file);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let doc: Json = serde_json::from_str(&text).unwrap();
    doc["cases"].as_array().unwrap().clone()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// A decoded message in the shape of the page's `decode` operation.
fn shape(m: &Message) -> Option<Json> {
    Some(match m {
        Message::State(s) => json!({
            "msg": "state",
            "phase": PHASES[s.phase as usize],
            "round": s.round,
            "timer": s.timer.map(|t| json!({ "ms": t.ms, "running": t.running, "up": t.up })),
            "objective": s.objective,
            "scores": s.scores.iter().map(|&(f, v)| json!({ "freq": f, "score": v })).collect::<Vec<_>>(),
        }),
        Message::TimerSet(t) => json!({
            "msg": "timer",
            "op": "set",
            "id": t.id,
            "ms": t.ms,
            "total_ms": t.total_ms,
            "running": t.running,
            "place": { "anchor": ANCHORS[t.anchor as usize], "dx": t.dx, "dy": t.dy },
            "look": LOOKS[t.look as usize],
            "colour": format!("#{:02x}{:02x}{:02x}", t.colour[0], t.colour[1], t.colour[2]),
            "freq": t.freq,
            "label": t.label,
        }),
        Message::TimerClear { id } => json!({ "msg": "timer", "op": "clear", "id": id }),
        Message::Other(_) => return None,
    })
}

fn check(file: &str) -> usize {
    let mut ours = 0;
    for c in cases(file) {
        if c["op"] != "decode" {
            continue;
        }
        let id = c["id"].as_str().unwrap();
        let got = decode(&hex(c["input"]["payload_hex"].as_str().unwrap()));
        let ok = &c["expect"]["ok"];
        let msg = ok["msg"].as_str();
        if ok.is_object() && !matches!(msg, Some("state" | "timer")) {
            assert!(matches!(got, Ok(Message::Other(_))), "{id}: {got:?}");
            continue;
        }
        let section = c["section"].as_str().unwrap();
        let ours_section = section.starts_with("hud_state") || section.starts_with("hud_timer");
        if !ok.is_object() && !ours_section && section != "payload" {
            continue; // another type's malformed case: the pack's to find
        }
        ours += 1;
        match got {
            Ok(m) => assert_eq!(shape(&m).as_ref(), Some(ok), "{id}"),
            Err(e) => assert_eq!(c["expect"]["error"], e.code(), "{id}"),
        }
    }
    ours
}

#[test]
fn hud_state_and_the_payload_rules() {
    assert!(
        check("messages.json") >= 20,
        "the HUD_STATE cases were read"
    );
}

/// `HUD_STATE`, the page's worked example: six minutes left, running.
const STATE: &str =
    "01020300407e05000316436170747572652074686520656e656d7920666c616702010002000000000001000000";
/// `HUD_TIMER` `set`, the page's worked example: "wave", five minutes.
const TIMER_SET: &str =
    "0e010477617665e0930400e093040001010000300000ffc83cffff094e6578742077617665";
/// `HUD_TIMER` `clear` of "wave".
const TIMER_CLEAR: &str = "0e000477617665";

/// Which packs' `DATA` the client reads (lua-client-api 0.24.0, "The game
/// clock"; game-hud, "Compatibility"): `HUD_STATE` from a pack with a valid
/// `game_hud` field, whatever its version; `HUD_TIMER` only from one with
/// 0.4.0 or later and the page's major number. No vector covers this: the
/// run host has no manifest.
#[test]
fn only_a_game_hud_pack_s_data_is_read() {
    let state = hex(STATE);
    let set = hex(TIMER_SET);
    // No field, or one of another form (the manifest reads it as None):
    // nothing is read.
    let mut g = GameClock::default();
    assert!(!g.data("p", None, &state, 0));
    assert!(!g.data("p", None, &set, 0));
    assert_eq!(g.clock(0), None);
    assert!(g.timers(0).is_empty());

    // Any valid version reads HUD_STATE.
    for v in [[0, 1, 0], [0, 2, 0], [0, 3, 9], [1, 0, 0]] {
        let mut g = GameClock::default();
        assert!(g.data("p", Some(v), &state, 0), "{v:?}");
        let c = g.clock(1000).expect("a clock");
        assert_eq!((c.seconds, c.up, c.running), (359.0, false, true), "{v:?}");
    }

    // HUD_TIMER: 0.4.0 and later with major 0 only.
    for (v, reads) in [
        ([0, 3, 0], false),
        ([0, 3, 99], false),
        ([0, 4, 0], true),
        ([0, 4, 2], true),
        ([0, 12, 0], true),
        ([1, 4, 0], false),
        ([1, 0, 0], false),
    ] {
        assert_eq!(reads_timers(Some(v)), reads, "{v:?}");
        let mut g = GameClock::default();
        assert_eq!(g.data("p", Some(v), &set, 0), reads, "{v:?}");
        assert_eq!(g.timers(0).len(), usize::from(reads), "{v:?}");
    }
    assert!(!reads_timers(None));

    // A clear is read on the same terms.
    let mut g = GameClock::default();
    g.data("p", Some([0, 4, 0]), &set, 0);
    assert!(!g.data("p", Some([0, 3, 0]), &hex(TIMER_CLEAR), 0));
    assert_eq!(g.timers(0).len(), 1, "a 0.3 pack's clear is not read");
    assert!(g.data("p", Some([0, 4, 0]), &hex(TIMER_CLEAR), 0));
    assert!(g.timers(0).is_empty());

    // Not decoded, or another type: nothing changes.
    let mut g = GameClock::default();
    assert!(!g.data("p", Some([0, 4, 0]), &state[..5], 0), "truncated");
    assert!(
        !g.data("p", Some([0, 4, 0]), &[0x02, 0x00], 0),
        "another type"
    );
    assert!(!g.data("p", Some([0, 4, 0]), &[], 0), "empty");
    assert_eq!(g, GameClock::default());
}

#[test]
fn hud_timer() {
    assert!(check("timers.json") >= 30, "the HUD_TIMER cases were read");
}

/// A draw hook that reads either runs again on every tick (lua-client-api
/// 0.24.0): both are live reads, as `oss.scores()` is.
#[cfg(feature = "lua")]
#[test]
fn a_draw_hook_reading_either_is_a_live_read() {
    use oss_sandbox::client::{ClientApi, ClientState, Screen};
    use oss_sandbox::{Layer, Limits, Script};
    for read in ["oss.game_clock()", "oss.arena_timers()", "1"] {
        let api = ClientApi::new(ClientState {
            api_version: 2,
            ..ClientState::default()
        });
        let source = format!("function on_draw_hud(ui) local _ = {read} end");
        let (mut script, out) = Script::load(
            api,
            source.as_bytes(),
            Default::default(),
            Limits::default(),
            0,
        );
        assert!(out.result.is_ok(), "{read}");
        let drawn = script.draw(Layer::Hud, Screen::new(1024.0, 768.0, 1.0), 0);
        assert!(drawn.result.is_ok(), "{read}");
        assert_eq!(script.api().read_live(), read != "1", "{read}");
    }
}
