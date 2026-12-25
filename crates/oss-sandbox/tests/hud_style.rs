//! HUD styles (lua-client-api 0.18.0, "HUD styles"): a pack the player
//! picks for the whole HUD runs the HUD part of the API only. Its zone and
//! key functions and its widgets are `nil`, `oss.burst` draws on the HUD
//! only, it gets only the nine HUD hooks (never `on_draw_world`, `on_chat`,
//! `on_kill`, `on_ext`, `on_ui_event` and the rest), and its slot requests
//! rank third, after the player's pins and the zone's required packs.

#![cfg(feature = "lua")]

use oss_sandbox::client::{
    ChatKind, ClientApi, ClientState, GameEvent, HUD_STYLE_HOOKS, HUD_STYLE_NIL, Player, Screen,
    UiEvent,
};
use oss_sandbox::hud_slots::{Anchor, Board, Classic, Pin, Place, Rank, Rect, Slot, State};
use oss_sandbox::{Layer, Limits, Script, Value};

const SCREEN: Screen = Screen::new(640.0, 480.0, 1.0);

/// Records which hooks ran, and says what `oss` and `ui` hold.
const PROBES: &str = r#"
ran = {}
local function mark(name) ran[#ran + 1] = name end
function on_draw_hud(ui)
  mark('hud')
  widgets = {}
  for _, n in ipairs({'window', 'toggle', 'slider', 'input', 'list', 'text', 'slot'}) do
    widgets[#widgets + 1] = n .. '=' .. type(ui[n])
  end
end
function on_draw_world(g) mark('world') end
function on_draw_under(g) mark('under') end
function on_ext(payload) mark('ext') end
function on_ui_event(ev) mark('ui ' .. ev.kind) end
function on_tick(dt) mark('tick') end
function on_chat(ev) mark('chat') end
function on_kill(ev) mark('kill') end
function on_goal(ev) mark('goal') end
function on_flag_victory(ev) mark('flag_victory') end
function on_commands() mark('commands') end
function burst(layer) return tostring(oss.burst({ layer = layer, x = 1, y = 1 })) end
function ran_all() return table.concat(ran, ' ') end
function widgets_all() return table.concat(widgets or {}, ' ') end
function kind_of(name) return type(oss[name]) end
heard = {}
function on_hud_slot(name, ev)
  heard[#heard + 1] = name .. ' ' .. ev.kind .. (ev.why and (' ' .. ev.why) or '')
end
function heard_all() return table.concat(heard, '; ') end
function take(name)
  local ok, why = oss.hud_take(name)
  return tostring(ok) .. (why and (' ' .. why) or '')
end
"#;

/// A classic HUD on a 640 x 480 screen.
fn classic() -> Classic {
    let mut rects = [Rect::default(); 10];
    rects[Slot::Radar as usize] = Rect::new(526, 366, 114, 114);
    rects[Slot::Chat as usize] = Rect::new(0, 400, 400, 64);
    Classic {
        screen: (640, 480),
        rects,
        radar_text: (-80, -16),
        chat_line: 16,
    }
}

fn board() -> Board {
    let b = Board::default();
    b.set_view(classic(), &State::default());
    b
}

/// An API 2 pack `id` on `board` at `order` and `rank`, a HUD style or not.
fn pack(board: &Board, id: &str, order: u16, rank: Rank, hud_style: bool) -> Script<ClientApi> {
    let api = ClientApi::new(ClientState {
        api_version: 2,
        hud_style,
        ..ClientState::default()
    });
    api.join_hud(board, id, order, rank);
    let limits = Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    };
    let (script, out) = Script::load(api, PROBES.as_bytes(), Default::default(), limits, 0);
    out.result.expect("the pack loads");
    script
}

fn text(script: &mut Script<ClientApi>, f: &str, args: &[Value]) -> String {
    match script
        .call(f, args, 0)
        .result
        .expect("the probe runs")
        .first()
    {
        Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
        other => panic!("{f}: {other:?}"),
    }
}

/// Delivers the board's `on_hud_slot` calls to the packs they are for.
fn deliver(board: &Board, packs: &mut [(&str, &mut Script<ClientApi>)]) {
    for e in board.take_events() {
        if let Some((_, s)) = packs.iter_mut().find(|(id, _)| *id == e.pack) {
            let why = (!e.got).then(|| e.why.map_or("", |w| w.name()));
            s.hud_slot(e.slot.name(), why, 0)
                .result
                .expect("on_hud_slot runs");
        }
    }
}

/// Runs every hook a host would call, as it would.
fn every_hook(script: &mut Script<ClientApi>) {
    for layer in [Layer::Hud, Layer::World, Layer::Under] {
        script.draw(layer, SCREEN, 0).result.expect("draws");
    }
    script.ext(b"hi", 0).result.expect("on_ext");
    let click = UiEvent::Click { id: "b".into() };
    script.ui_event(&click, 0).result.expect("on_ui_event");
    script.tick(0.1, 0).result.expect("on_tick");
    let someone = Player {
        pid: Some(7),
        ..Player::default()
    };
    for ev in [
        GameEvent::Kill {
            killer: someone.clone(),
            killed: someone.clone(),
            bounty: 5,
            flags: 0,
        },
        GameEvent::Chat {
            kind: ChatKind::Public,
            from: Some(someone),
            text: "hello".into(),
        },
        GameEvent::Goal {
            freq: 1,
            pid: Some(7),
        },
        GameEvent::FlagVictory { freq: 1, points: 9 },
    ] {
        script.game(&ev, 0).result.expect("a game event");
    }
    script.commands_changed(0).result.expect("on_commands");
}

#[test]
fn a_style_has_no_zone_key_or_widget_functions() {
    let b = board();
    let mut style = pack(&b, "test.style", 1, Rank::Style, true);
    let mut plain = pack(&b, "test.plain", 2, Rank::Pack, false);
    for name in HUD_STYLE_NIL {
        let arg = [Value::str(name)];
        assert_eq!(text(&mut style, "kind_of", &arg), "nil", "oss.{name}");
        // The same pack as anything but a style has it.
        assert_eq!(text(&mut plain, "kind_of", &arg), "function", "oss.{name}");
    }
    for name in [
        "send",
        "configure",
        "chat_input",
        "bind_key",
        "capture_keys",
    ] {
        assert!(HUD_STYLE_NIL.contains(&name), "{name}");
    }
    // The HUD part stays.
    for name in [
        "hud_take",
        "hud_release",
        "hud_panel",
        "settings",
        "look",
        "save",
        "me",
    ] {
        let arg = [Value::str(name)];
        assert_eq!(text(&mut style, "kind_of", &arg), "function", "oss.{name}");
    }
    style.draw(Layer::Hud, SCREEN, 0).result.expect("draws");
    assert_eq!(
        text(&mut style, "widgets_all", &[]),
        "window=nil toggle=nil slider=nil input=nil list=nil text=function slot=function"
    );
    plain.draw(Layer::Hud, SCREEN, 0).result.expect("draws");
    assert_eq!(
        text(&mut plain, "widgets_all", &[]),
        "window=function toggle=function slider=function input=function list=function \
         text=function slot=function"
    );
}

#[test]
fn a_style_gets_only_the_hud_hooks() {
    assert_eq!(HUD_STYLE_HOOKS.len(), 9);
    for hook in [
        "on_draw_hud",
        "on_tick",
        "on_hud_slot",
        "on_look",
        "on_settings",
    ] {
        assert!(HUD_STYLE_HOOKS.contains(&hook), "{hook}");
    }
    let b = board();
    let mut style = pack(&b, "test.style", 1, Rank::Style, true);
    every_hook(&mut style);
    assert_eq!(text(&mut style, "ran_all", &[]), "hud tick");
    assert!(!style.takes_ui_events());
    // The same script as a plain pack gets them all.
    let mut plain = pack(&b, "test.plain", 2, Rank::Pack, false);
    every_hook(&mut plain);
    assert_eq!(
        text(&mut plain, "ran_all", &[]),
        "hud world under ext ui click tick kill chat goal flag_victory commands"
    );
    assert!(plain.takes_ui_events());
}

#[test]
fn a_styles_bursts_stay_on_the_hud() {
    let b = board();
    let mut style = pack(&b, "test.style", 1, Rank::Style, true);
    let mut plain = pack(&b, "test.plain", 2, Rank::Pack, false);
    for (layer, want) in [("world", "false"), ("under", "false"), ("hud", "true")] {
        assert_eq!(
            text(&mut style, "burst", &[Value::str(layer)]),
            want,
            "{layer}"
        );
        assert_eq!(
            text(&mut plain, "burst", &[Value::str(layer)]),
            "true",
            "{layer}"
        );
    }
}

#[test]
fn a_style_beats_a_pack_and_loses_to_a_required_one_and_the_player() {
    let b = board();
    let mut plain = pack(&b, "test.plain", 1, Rank::Pack, false);
    assert_eq!(text(&mut plain, "take", &[Value::str("radar")]), "true");
    // The style loads later, yet ranks ahead of a plain pack.
    let mut style = pack(&b, "test.style", 2, Rank::Style, true);
    assert_eq!(text(&mut style, "take", &[Value::str("radar")]), "true");
    deliver(
        &b,
        &mut [("test.plain", &mut plain), ("test.style", &mut style)],
    );
    assert_eq!(text(&mut plain, "heard_all", &[]), "radar lost style");
    // A pack the zone requires ranks ahead of the style.
    let mut zone = pack(&b, "test.zone", 3, Rank::Required, false);
    assert_eq!(text(&mut zone, "take", &[Value::str("radar")]), "true");
    deliver(
        &b,
        &mut [
            ("test.plain", &mut plain),
            ("test.style", &mut style),
            ("test.zone", &mut zone),
        ],
    );
    assert_eq!(text(&mut style, "heard_all", &[]), "radar lost zone_pack");
    // The player's own place for a part holds over a style's request: the
    // style can't lock what the player has set.
    assert_eq!(text(&mut style, "take", &[Value::str("chat")]), "true");
    let mut state = State::default();
    state.pins.insert(
        "chat".into(),
        Pin {
            place: Some(Place {
                anchor: Anchor::TL,
                dx: 0,
                dy: 40,
            }),
            ..Pin::default()
        },
    );
    b.set_view(classic(), &state);
    deliver(&b, &mut [("test.style", &mut style)]);
    assert_eq!(
        text(&mut style, "heard_all", &[]),
        "radar lost zone_pack; chat lost player"
    );
}
