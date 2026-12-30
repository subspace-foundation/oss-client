//! The client's game-hud decoder (`oss_sandbox::game_hud`) against the spec's
//! vectors: every `decode` case for `HUD_STATE` and `HUD_TIMER`, and the
//! payload cases. The other message types are the packs' to decode, so their
//! cases are checked only to come back as another type. The `encode` cases
//! are the server's.

use std::path::Path;

use oss_sandbox::game_hud::{ANCHORS, LOOKS, Message, PHASES, decode};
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
