#![cfg(feature = "lua")]
//! The `foundation.compact-hud` example pack (`examples/compact-hud`), a HUD
//! style: it draws the energy bar of the slot it holds, draws nothing there
//! when the layout takes the slot away, and says once when it loses the radar
//! to another pack.
//!
//! The layout is not in this client yet (the places are draft H3's, the system
//! that hands them out draft H4), so nothing calls `on_hud_slot` by itself:
//! these tests send the event the way the layout will, `{slot, held, by}`, and
//! draw again after it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen};
use oss_sandbox::{Align, Color, DrawOp, Effect, Layer, Limits, Script, Value};

/// The screen the bar is drawn on: 1280 by 800 HUD units, at scale 1, where
/// `ui.ref('energy_below')` is the centre, 28 down and 240 half wide — the
/// place this client draws the bar.
const SCREEN: Screen = Screen::new(1280.0, 800.0, 1.0);

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/compact-hud")
}

struct Run {
    script: Script<ClientApi>,
    now: u64,
    prints: Vec<String>,
}

impl Run {
    fn new() -> Self {
        Self::with_me(Some(Player {
            pid: Some(1),
            name: Some("Tester".into()),
            ship: Some(0),
            freq: Some(0),
            x: Some(8192.0),
            y: Some(8192.0),
            energy: Some(750),
            ..Player::default()
        }))
    }

    fn with_me(me: Option<Player>) -> Self {
        let source = std::fs::read(example().join("scripts/main.lua")).unwrap();
        let api = ClientApi::new(ClientState {
            pack_idx: 1,
            me,
            arena_name: Some("Arena One".into()),
            api_version: 2,
            ..ClientState::default()
        });
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (script, load) = Script::load(api, &source, Default::default(), limits, 0);
        assert!(load.result.is_ok(), "{load:?}");
        let run = Self {
            script,
            now: 0,
            prints: Vec::new(),
        };
        assert!(run.script.has_function("on_draw_hud"), "the style draws");
        assert!(
            run.script.has_function("on_hud_slot"),
            "the style falls back"
        );
        run
    }

    /// One HUD draw: what the hook drew, and everything else it asked for.
    fn draw(&mut self) -> (Vec<DrawOp>, Vec<Effect>) {
        let out = self.script.draw(Layer::Hud, SCREEN, self.now);
        assert!(out.result.is_ok(), "{out:?}");
        let (draws, rest): (Vec<_>, Vec<_>) = out
            .effects
            .into_iter()
            .partition(|e| matches!(e, Effect::Draw { .. }));
        let ops = draws
            .into_iter()
            .map(|e| match e {
                Effect::Draw { op, .. } => op,
                _ => unreachable!("a draw"),
            })
            .collect();
        (ops, rest)
    }

    /// What it drew, and what it printed.
    fn bars(&mut self) -> (Vec<DrawOp>, Vec<Effect>) {
        let (ops, rest) = self.draw();
        self.prints.extend(
            rest.iter()
                .filter_map(|e| match e {
                    Effect::Print(line) => Some(line.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        );
        (ops, rest)
    }

    /// The layout gives a slot to this style (`held`) or to another pack
    /// (`by`, the pack that holds it).
    fn slot(&mut self, name: &str, held: bool, by: Option<&str>) {
        let mut ev = BTreeMap::new();
        ev.insert("slot".to_string(), Value::str(name));
        ev.insert("held".to_string(), Value::Bool(held));
        if let Some(by) = by {
            ev.insert("by".to_string(), Value::str(by));
        }
        let out = self
            .script
            .call("on_hud_slot", &[Value::Object(ev)], self.now);
        assert!(out.result.is_ok(), "{out:?}");
        self.prints.extend(
            out.effects
                .into_iter()
                .filter_map(|e| match e {
                    Effect::Print(line) => Some(line),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        );
    }

    fn rects(&self, ops: &[DrawOp]) -> Vec<DrawOp> {
        ops.iter()
            .filter(|o| matches!(o, DrawOp::Rect { .. }))
            .cloned()
            .collect()
    }
}

/// The bar it draws itself: 24 segments across the slot's rect, 18 of them
/// lit at 750 of 1000 energy, and the number under them.
#[test]
fn it_draws_the_energy_bar_of_the_slot_it_holds() {
    let mut r = Run::new();
    let (ops, rest) = r.bars();
    assert!(rest.is_empty(), "{rest:?}");
    let rects = r.rects(&ops);
    assert_eq!(rects.len(), 24, "{ops:?}");
    assert_eq!(
        rects[0],
        DrawOp::Rect {
            x: 401.0,
            y: 10.0,
            w: 18.0,
            h: 6.0,
            color: Some(Color::Green),
            fill: Some(true),
        },
        "the first segment, half a gap from the left of the slot"
    );
    assert_eq!(
        rects[23],
        DrawOp::Rect {
            x: 861.0,
            y: 10.0,
            w: 18.0,
            h: 6.0,
            color: None,
            fill: Some(true),
        },
        "the last segment, empty: the track"
    );
    assert_eq!(
        rects
            .iter()
            .filter(|o| matches!(
                o,
                DrawOp::Rect {
                    color: Some(Color::Green),
                    ..
                }
            ))
            .count(),
        18,
        "750 of 1000: {ops:?}"
    );
    assert_eq!(
        ops.iter()
            .filter(|o| matches!(o, DrawOp::Text { .. }))
            .collect::<Vec<_>>(),
        vec![&DrawOp::Text {
            x: 640.0,
            y: 18.0,
            text: "750".into(),
            color: Some(Color::White),
            align: Some(Align::Center),
        }],
        "the number under the bar"
    );
}

/// Losing the bar's slot draws nothing there, and having it back draws it
/// again. The other slots are none of its business.
#[test]
fn losing_the_bar_draws_nothing() {
    let mut r = Run::new();
    assert_eq!(r.bars().0.len(), 25);
    r.slot("energy_bar", false, None);
    let (ops, rest) = r.bars();
    assert!(ops.is_empty(), "{ops:?}");
    assert!(rest.is_empty(), "{rest:?}");
    r.slot("energy_bar", true, None);
    assert_eq!(r.bars().0.len(), 25, "it draws again");
    // a slot it does not draw is not its business
    r.slot("radar", false, Some("foundation.zone-radar"));
    r.slot("stat_box", false, None);
    assert_eq!(r.bars().0.len(), 25);
}

/// Losing the radar is said once, and says which pack has it. A pack cannot
/// post to chat from here, so the line goes to its log.
#[test]
fn losing_the_radar_is_said_once() {
    let mut r = Run::new();
    r.slot("radar", false, Some("foundation.zone-radar"));
    assert_eq!(
        r.prints,
        vec!["Compact HUD: foundation.zone-radar holds the radar; this style draws none."],
        "{:?}",
        r.prints
    );
    // once, not every time the layout repeats itself or the radar goes and comes
    r.slot("radar", false, Some("foundation.zone-radar"));
    r.slot("radar", true, None);
    r.slot("radar", false, Some("example.some-radar"));
    assert_eq!(r.prints.len(), 1, "{:?}", r.prints);
    // and the bar is drawn all the same
    assert_eq!(r.bars().0.len(), 25);
}

/// Without a player there is no energy to show: the bar is still drawn, empty.
#[test]
fn an_empty_bar_is_still_a_bar() {
    let mut r = Run::with_me(None);
    let (ops, _) = r.bars();
    let rects = r.rects(&ops);
    assert_eq!(rects.len(), 24);
    assert!(
        rects
            .iter()
            .all(|o| matches!(o, DrawOp::Rect { color: None, .. })),
        "every segment is the track: {ops:?}"
    );
    assert!(
        ops.iter()
            .any(|o| matches!(o, DrawOp::Text { text, .. } if text == "0")),
        "{ops:?}"
    );
}
