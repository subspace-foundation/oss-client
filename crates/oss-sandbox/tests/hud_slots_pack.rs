//! HUD slots through packs (lua-client-api 0.18.0, "HUD slots"): the
//! `oss.hud_take`, `oss.hud_release` and `oss.hud_panel` calls, `ui.slot`
//! and `on_hud_slot`, on one board shared by every pack, as the client
//! runs them.

#![cfg(feature = "lua")]

use oss_sandbox::client::{ClientApi, ClientState, FlagSeen, GameEvent, Player, Screen};
use oss_sandbox::hud_slots::{
    Anchor, Board, Classic, Pin, Place, Rank, Rect, Slot, State, energy_half_width, refs, resolve,
};
use oss_sandbox::{Align, DrawOp, Effect, ErrorClass, Layer, Limits, Script, Value};

const SCREEN: Screen = Screen::new(640.0, 480.0, 1.0);

/// A classic HUD on a 640 x 480 screen.
fn classic() -> Classic {
    let mut rects = [Rect::default(); 10];
    for (slot, r) in [
        (Slot::EnergyBar, Rect::new(200, 4, 240, 24)),
        (Slot::EnergyNumber, Rect::new(560, 4, 76, 16)),
        (Slot::Effects, Rect::new(560, 24, 76, 32)),
        (Slot::Status, Rect::new(520, 60, 116, 40)),
        (Slot::Items, Rect::new(0, 180, 32, 120)),
        (Slot::Weapons, Rect::new(608, 180, 32, 120)),
        (Slot::Radar, Rect::new(526, 366, 114, 114)),
        (Slot::StatBox, Rect::new(0, 0, 160, 100)),
        (Slot::Chat, Rect::new(0, 400, 400, 64)),
        (Slot::CentreNote, Rect::new(220, 200, 200, 16)),
    ] {
        rects[slot as usize] = r;
    }
    Classic {
        screen: (640, 480),
        rects,
        radar_text: (-80, -16),
        chat_line: 16,
    }
}

/// The source every pack here starts with: probes the tests call, and a
/// record of what `on_hud_slot` heard.
const PROBES: &str = r#"
heard = {}
function on_hud_slot(name, ev)
  heard[#heard + 1] = name .. ' ' .. ev.kind .. (ev.why and (' ' .. ev.why) or '')
end
function heard_all() return table.concat(heard, '; ') end
function say(ok, why) return tostring(ok) .. (why and (' ' .. why) or '') end
function take(name) return say(oss.hud_take(name)) end
function release(name) return tostring(oss.hud_release(name)) end
want = {}
function set_want(list)
  want = {}
  for n in string.gmatch(list, "[^ ]+") do want[#want + 1] = n end
end
seen = {}
function on_draw_hud(ui)
  seen = {}
  for _, n in ipairs(want) do
    local s = ui.slot(n)
    seen[#seen + 1] = s and string.format('%s %d %d %d %d %s %s%s', n, s.x, s.y, s.w, s.h,
      tostring(s.shown), s.by, s.frame and (' ' .. s.frame) or '') or (n .. ' nil')
  end
end
function seen_all() return table.concat(seen, '; ') end
"#;

/// A pack `id` on `board`, at `order` with `rank`, running [`PROBES`] then
/// `extra`.
fn pack(board: &Board, id: &str, order: u16, rank: Rank, extra: &str) -> Script<ClientApi> {
    let api = ClientApi::new(ClientState {
        api_version: 2,
        ..ClientState::default()
    });
    api.join_hud(board, id, order, rank);
    let limits = Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    };
    let source = format!("{PROBES}\n{extra}");
    let (script, out) = Script::load(api, source.as_bytes(), Default::default(), limits, 0);
    out.result.expect("the pack loads");
    script
}

fn s(v: &str) -> Value {
    Value::str(v)
}

/// Calls `f` and gives back the string it returns.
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

/// Draws the HUD and gives back what `ui.slot` said of each name.
fn draw_seen(script: &mut Script<ClientApi>, names: &[&str]) -> String {
    script
        .call("set_want", &[s(&names.join(" "))], 0)
        .result
        .expect("set_want");
    script.draw(Layer::Hud, SCREEN, 0).result.expect("draws");
    text(script, "seen_all", &[])
}

/// The board on the classic HUD, nothing pinned and packs allowed.
fn board() -> Board {
    let b = Board::default();
    b.set_view(classic(), &State::default());
    b
}

/// The host's side of `on_hud_slot`: delivers the board's calls to the
/// packs they are for.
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

/// The player's side with one pin, `part` placed at `anchor`, `dy` down.
fn pinned(part: &str, anchor: Anchor, dy: i32) -> State {
    let mut state = State::default();
    state.pins.insert(
        part.into(),
        Pin {
            place: Some(Place { anchor, dx: 0, dy }),
            ..Pin::default()
        },
    );
    state
}

#[test]
fn the_players_pin_beats_a_pack_the_zone_requires() {
    let b = board();
    let mut zone = pack(&b, "zone.hud", 1, Rank::Required, "");
    assert_eq!(text(&mut zone, "take", &[s("radar")]), "true");
    assert_eq!(
        draw_seen(&mut zone, &["radar"]),
        "radar 526 366 114 114 true you"
    );
    // The player pins the radar: the pack is told it lost it to them.
    b.set_view(classic(), &pinned("radar", Anchor::TL, 120));
    deliver(&b, &mut [("zone.hud", &mut zone)]);
    assert_eq!(text(&mut zone, "heard_all", &[]), "radar lost player");
    assert_eq!(
        draw_seen(&mut zone, &["radar"]),
        "radar 0 120 114 114 true player"
    );
    // Asked again, it says the same, and nothing is heard for the call.
    assert_eq!(text(&mut zone, "take", &[s("radar")]), "false player");
    // Unpinned, the request still stands and gets the slot back.
    b.set_view(classic(), &State::default());
    deliver(&b, &mut [("zone.hud", &mut zone)]);
    assert_eq!(
        text(&mut zone, "heard_all", &[]),
        "radar lost player; radar got"
    );
}

#[test]
fn packs_off_is_player_off_and_a_policy_is_zone_rule() {
    let b = board();
    let mut p = pack(&b, "test.a", 1, Rank::Pack, "");
    b.set_view(
        classic(),
        &State {
            packs_on: false,
            ..State::default()
        },
    );
    assert_eq!(text(&mut p, "take", &[s("chat")]), "false player_off");
    // The zone keeps packs off everything but the energy bar (bit 0).
    b.set_view(
        classic(),
        &State {
            pack_slots: Some(1),
            ..State::default()
        },
    );
    deliver(&b, &mut [("test.a", &mut p)]);
    assert_eq!(text(&mut p, "take", &[s("chat")]), "false zone_rule");
    assert_eq!(text(&mut p, "take", &[s("energy_bar")]), "true");
    // Lost for one reason and then another is not told again.
    assert_eq!(text(&mut p, "heard_all", &[]), "");
}

#[test]
fn a_later_pack_loses_to_an_earlier_one_then_gets_the_slot_when_it_is_released() {
    let b = board();
    // Started in the other order: the order packs start in decides.
    let mut later = pack(&b, "test.later", 2, Rank::Pack, "");
    let mut first = pack(&b, "test.first", 1, Rank::Pack, "");
    assert_eq!(text(&mut first, "take", &[s("chat")]), "true");
    assert_eq!(text(&mut later, "take", &[s("chat")]), "false earlier");
    deliver(
        &b,
        &mut [("test.first", &mut first), ("test.later", &mut later)],
    );
    // Neither call is answered with on_hud_slot: their returns said it.
    assert_eq!(text(&mut first, "heard_all", &[]), "");
    assert_eq!(text(&mut later, "heard_all", &[]), "");
    assert_eq!(text(&mut first, "release", &[s("chat")]), "true");
    assert_eq!(text(&mut first, "release", &[s("chat")]), "false");
    deliver(
        &b,
        &mut [("test.first", &mut first), ("test.later", &mut later)],
    );
    assert_eq!(text(&mut later, "heard_all", &[]), "chat got");
    assert_eq!(text(&mut first, "heard_all", &[]), "");
}

#[test]
fn a_pack_that_stops_gives_its_slots_back() {
    let b = board();
    let mut first = pack(&b, "test.first", 1, Rank::Pack, "");
    let mut later = pack(&b, "test.later", 2, Rank::Pack, "");
    assert_eq!(text(&mut first, "take", &[s("radar")]), "true");
    assert_eq!(text(&mut later, "take", &[s("radar")]), "false earlier");
    b.leave("test.first");
    deliver(&b, &mut [("test.later", &mut later)]);
    assert_eq!(text(&mut later, "heard_all", &[]), "radar got");
}

#[test]
fn a_reload_that_asks_again_changes_nothing_for_the_others() {
    let b = board();
    let mut first = pack(&b, "test.first", 1, Rank::Pack, "");
    let mut later = pack(&b, "test.later", 2, Rank::Pack, "");
    assert_eq!(text(&mut first, "take", &[s("radar")]), "true");
    assert_eq!(text(&mut later, "take", &[s("radar")]), "false earlier");
    // What the host does around a reload: the old version's requests go,
    // the new `on_load` asks again, then the board resolves.
    b.forget("test.first");
    assert_eq!(text(&mut first, "take", &[s("radar")]), "true");
    b.settle();
    deliver(
        &b,
        &mut [("test.first", &mut first), ("test.later", &mut later)],
    );
    assert_eq!(text(&mut later, "heard_all", &[]), "");
    // A new version that asks for nothing gives the slot up.
    b.forget("test.first");
    b.settle();
    deliver(
        &b,
        &mut [("test.first", &mut first), ("test.later", &mut later)],
    );
    assert_eq!(text(&mut later, "heard_all", &[]), "radar got");
}

/// A reload sets the old version's requests aside before the new main
/// chunk runs: what the new chunk asks for at its top level stays, and if
/// it fails, the old requests come back and what it asked for before
/// failing goes (#568 review).
#[test]
fn a_reload_keeps_the_new_chunks_requests_or_the_old_ones() {
    let b = board();
    let mut p = pack(&b, "test.watch", 1, Rank::Pack, "");
    assert_eq!(text(&mut p, "take", &[s("radar")]), "true");
    // The new version takes the chat and adds a panel at its top level.
    let new = format!(
        "{PROBES}\noss.hud_take('chat')\n\
         oss.hud_panel('flags', {{ w = 96, h = 24, place = {{ anchor = 'tr' }} }})"
    );
    p.try_reload(new.as_bytes(), None, 0)
        .expect("the new version runs");
    b.settle();
    assert_eq!(
        draw_seen(&mut p, &["radar", "chat"]).replace(char::is_numeric, ""),
        "radar     true classic; chat     true you",
        "the old radar request went, the new chat one stayed"
    );
    assert_eq!(b.state().panels.len(), 1, "its panel too");
    // A version whose main chunk asks for the radar, adds a panel and fails.
    let broken = format!(
        "{PROBES}\noss.hud_take('radar')\n\
         oss.hud_panel('score', {{ w = 96, h = 24, place = {{ anchor = 'tc' }} }})\n\
         error('boom')"
    );
    assert!(p.try_reload(broken.as_bytes(), None, 0).is_err());
    let st = b.state();
    let slots: Vec<&str> = st.claims.iter().map(|c| c.slot.name()).collect();
    assert_eq!(slots, ["chat"], "the running version's requests, only");
    assert_eq!(st.panels.len(), 1, "and its panel");
    assert_eq!(st.panels[0].name, "flags", "not the failed one's");
    assert!(b.take_events().is_empty(), "nothing changed for anyone");
}

/// The old version's unload hook runs after the new main chunk: what it
/// gives up or takes is its own business and leaves the new version's
/// requests and panels as they are (#569 review).
#[test]
fn the_old_unload_hook_leaves_the_new_versions_requests() {
    let b = board();
    let mut p = pack(
        &b,
        "test.unload",
        1,
        Rank::Pack,
        "function on_unload()\n\
           oss.hud_release('chat')\n\
           oss.hud_release('flags')\n\
           oss.hud_take('items')\n\
         end",
    );
    assert_eq!(text(&mut p, "take", &[s("chat")]), "true");
    let new = format!(
        "{PROBES}\noss.hud_take('chat')\n\
         oss.hud_panel('flags', {{ w = 96, h = 24, place = {{ anchor = 'tr' }} }})"
    );
    p.try_reload(new.as_bytes(), None, 0)
        .expect("the new version runs");
    let st = b.state();
    let slots: Vec<&str> = st.claims.iter().map(|c| c.slot.name()).collect();
    assert_eq!(slots, ["chat"], "the new chat request, and no items");
    assert_eq!(st.panels.len(), 1, "the new panel");
    assert!(b.take_events().is_empty(), "nothing changed for anyone");
}

/// While the old unload hook runs, the board holds the old version's
/// requests: what it gives up there, it had (#569 review).
#[test]
fn the_old_unload_hook_sees_its_own_requests() {
    let b = board();
    let mut p = pack(
        &b,
        "test.own",
        1,
        Rank::Pack,
        "function on_unload()\n\
           oss.send('radar ' .. tostring(oss.hud_release('radar')))\n\
         end",
    );
    assert_eq!(text(&mut p, "take", &[s("radar")]), "true");
    let new = format!("{PROBES}\noss.hud_take('chat')");
    let out = p
        .try_reload(new.as_bytes(), None, 0)
        .expect("the new version runs");
    let sent: Vec<String> = out
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send { payload, .. } => Some(String::from_utf8_lossy(payload).into_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(sent, ["radar true"], "the old version still held the radar");
    let st = b.state();
    let slots: Vec<&str> = st.claims.iter().map(|c| c.slot.name()).collect();
    assert_eq!(slots, ["chat"], "and the new version holds the chat only");
}

/// A call still owed to the running version stays owed when a reload
/// fails (#569 review).
#[test]
fn a_failed_reload_keeps_what_the_pack_is_owed() {
    let b = board();
    let mut p = pack(&b, "test.owed", 1, Rank::Pack, "");
    assert_eq!(text(&mut p, "take", &[s("radar")]), "true");
    // The player pins the radar: `lost` is owed, not yet delivered.
    b.set_view(classic(), &pinned("radar", Anchor::TL, 120));
    let broken = format!("{PROBES}\nerror('boom')");
    assert!(p.try_reload(broken.as_bytes(), None, 0).is_err());
    deliver(&b, &mut [("test.owed", &mut p)]);
    assert_eq!(text(&mut p, "heard_all", &[]), "radar lost player");
}

#[test]
fn the_energy_bar_drawn_own_keeps_its_energy_below_ref() {
    let b = board();
    let mut p = pack(
        &b,
        "test.bar",
        1,
        Rank::Pack,
        "function own() return say(oss.hud_take('energy_bar', { draw = 'own', size = { half = 100 } })) end\n\
         function hide() return say(oss.hud_take('energy_bar', { draw = 'hidden' })) end",
    );
    assert_eq!(text(&mut p, "own", &[]), "true");
    // Kept centred at its home, 200 wide, and the pack's to draw.
    assert_eq!(
        draw_seen(&mut p, &["energy_bar"]),
        "energy_bar 220 4 200 24 true you"
    );
    let r = resolve(&classic(), &b.state());
    assert_eq!(refs(&classic(), &r)[6], (320, 28), "energy_below");
    assert_eq!(energy_half_width(&r), 100, "half_width while shown");
    // Hidden, it has no half width.
    assert_eq!(text(&mut p, "hide", &[]), "true");
    let r = resolve(&classic(), &b.state());
    assert_eq!(energy_half_width(&r), 0);
}

/// `size.scale` through `oss.hud_take` (lua-client-api 0.21.0): the status
/// slot at scale 2 is its classic rect doubled, its top right where it was;
/// asked for 9 it gets the largest that fits, 4; and the energy bar, which
/// has its own size field, ignores it.
#[test]
fn hud_take_scales_a_slot_by_its_size_scale() {
    let b = board();
    let mut p = pack(
        &b,
        "test.scale",
        1,
        Rank::Pack,
        "function take_at(n) return say(oss.hud_take('status', { draw = 'own', size = { scale = n } })) end\n\
         function bar() return say(oss.hud_take('energy_bar', { size = { scale = 3 } })) end",
    );
    let status = |b: &Board| resolve(&classic(), &b.state()).slots[Slot::Status as usize].clone();
    assert_eq!(text(&mut p, "take_at", &[Value::Number(2.0)]), "true");
    let s = status(&b);
    assert_eq!((s.rect, s.scale), (Rect::new(404, 60, 232, 80), 2));
    assert_eq!(
        draw_seen(&mut p, &["status"]),
        "status 404 60 232 80 true you"
    );
    assert_eq!(text(&mut p, "take_at", &[Value::Number(9.0)]), "true");
    let s = status(&b);
    assert_eq!((s.rect, s.scale), (Rect::new(172, 60, 464, 160), 4));
    assert_eq!(text(&mut p, "bar", &[]), "true");
    let bar = resolve(&classic(), &b.state()).slots[Slot::EnergyBar as usize].clone();
    assert_eq!((bar.rect, bar.scale), (Rect::new(200, 4, 240, 24), 1));
}

#[test]
fn a_panel_is_kept_clear_of_the_energy_bar_and_the_status_lines_then_pinned() {
    let b = board();
    let mut p = pack(
        &b,
        "test.ctf",
        1,
        Rank::Pack,
        "function panels()\n\
           return say(oss.hud_panel('flags', { w = 96, h = 24, place = { anchor = 'tr' }, frame = 'box' }))\n\
             .. ', ' .. say(oss.hud_panel('score', { w = 100, h = 20, place = { anchor = 'tc' } }))\n\
         end",
    );
    assert_eq!(text(&mut p, "panels", &[]), "true, true");
    let seen = draw_seen(&mut p, &["test.ctf:flags", "test.ctf:score"]);
    // At the top right the energy number, effects and status lines are in
    // the way: it moves down past the status lines, 4 below them. At the
    // top centre the energy bar is: it moves along the top, past it, to just
    // left of the flags panel.
    assert_eq!(
        seen,
        "test.ctf:flags 544 104 96 24 true you box; test.ctf:score 440 0 100 20 true you none"
    );
    let r = resolve(&classic(), &b.state());
    for (key, placed) in &r.panels {
        for slot in [
            Slot::EnergyBar,
            Slot::EnergyNumber,
            Slot::Effects,
            Slot::Status,
        ] {
            let other = r.slots[slot as usize].rect;
            assert!(!placed.rect.overlaps(&other), "{key} on {slot:?}");
        }
    }
    // The player places it: kept where they put it, and theirs.
    b.set_view(classic(), &pinned("test.ctf:flags", Anchor::BC, 0));
    assert_eq!(
        draw_seen(&mut p, &["test.ctf:flags"]),
        "test.ctf:flags 272 456 96 24 true player box"
    );
    // Another pack's panel and an unknown name read as nil.
    let mut other = pack(&b, "test.other", 2, Rank::Pack, "");
    assert_eq!(
        draw_seen(&mut other, &["test.ctf:flags", "nothing"]),
        "test.ctf:flags nil; nothing nil"
    );
}

#[test]
fn ui_slot_is_nil_on_the_world_context() {
    let b = board();
    let mut p = pack(
        &b,
        "test.world",
        1,
        Rank::Pack,
        "function on_draw_world(ui) world_slot = tostring(ui.slot) end\n\
         function world() return world_slot end",
    );
    p.draw(Layer::World, SCREEN, 0).result.expect("draws");
    assert_eq!(text(&mut p, "world", &[]), "nil");
}

#[test]
fn the_seventeenth_panel_is_too_many() {
    let b = board();
    let mut p = pack(
        &b,
        "test.many",
        1,
        Rank::Pack,
        "function add(name) return say(oss.hud_panel(name, { w = 8, h = 8, place = { anchor = 'bl' } })) end",
    );
    for i in 1..=16 {
        assert_eq!(text(&mut p, "add", &[s(&format!("p{i}"))]), "true", "p{i}");
    }
    assert_eq!(text(&mut p, "add", &[s("p17")]), "false too_many");
    // Changing one it has is no new panel.
    assert_eq!(text(&mut p, "add", &[s("p1")]), "true");
    // Removed, there is room again.
    assert_eq!(text(&mut p, "release", &[s("p1")]), "true");
    assert_eq!(text(&mut p, "add", &[s("p17")]), "true");
}

#[test]
fn hud_take_on_a_panels_name_is_unknown_slot() {
    let b = board();
    let mut p = pack(
        &b,
        "test.score",
        1,
        Rank::Pack,
        "function add() return say(oss.hud_panel('score', { w = 40, h = 20, place = { anchor = 'tl' } })) end",
    );
    assert_eq!(text(&mut p, "add", &[]), "true");
    assert_eq!(text(&mut p, "take", &[s("score")]), "false unknown_slot");
    assert_eq!(
        text(&mut p, "take", &[s("test.score:score")]),
        "false unknown_slot"
    );
    assert_eq!(text(&mut p, "take", &[s("minimap")]), "false unknown_slot");
}

#[test]
fn wrong_values_are_runtime_errors() {
    const CASES: [&str; 18] = [
        "oss.hud_take(7)",
        "oss.hud_take('radar', 'own')",
        "oss.hud_take('radar', { draw = 'mine' })",
        "oss.hud_take('radar', { place = { anchor = 'top' } })",
        "oss.hud_take('radar', { place = { anchor = 'tl', dx = 1001 } })",
        "oss.hud_take('radar', { place = { anchor = 'tl', dy = 0.5 } })",
        "oss.hud_take('radar', { size = { side = 'big' } })",
        "oss.hud_take('items', { row = 1 })",
        "oss.hud_release(nil)",
        "oss.hud_panel('Score', { w = 40, h = 20, place = { anchor = 'tl' } })",
        "oss.hud_panel('radar', { w = 40, h = 20, place = { anchor = 'tl' } })",
        "oss.hud_panel(string.rep('a', 33), { w = 40, h = 20, place = { anchor = 'tl' } })",
        "oss.hud_panel('score', { w = 7, h = 20, place = { anchor = 'tl' } })",
        "oss.hud_panel('score', { w = 40, place = { anchor = 'tl' } })",
        "oss.hud_panel('score', { w = 40, h = 20 })",
        "oss.hud_panel('score', { w = 40, h = 20, min_w = 41, place = { anchor = 'tl' } })",
        "oss.hud_panel('score', { w = 40, h = 20, max_h = 19, place = { anchor = 'tl' } })",
        "oss.hud_panel('score', { w = 40, h = 20, frame = 'border', place = { anchor = 'tl' } })",
    ];
    let cases: Vec<String> = CASES
        .iter()
        .map(|c| format!("function() {c} end"))
        .collect();
    let extra = format!(
        "cases = {{ {} }}\nfunction case(i) cases[i]() end\n\
         function big() return say(oss.hud_take('radar', {{ size = {{ side = 9999 }} }})) end",
        cases.join(",\n")
    );
    let b = board();
    let mut p = pack(&b, "test.bad", 1, Rank::Pack, &extra);
    for (i, code) in CASES.iter().enumerate() {
        let out = p.call("case", &[Value::Number((i + 1) as f64)], 0);
        assert_eq!(out.error(), Some(ErrorClass::Runtime), "{code}");
    }
    // A size out of its range is kept within it, not refused.
    assert_eq!(text(&mut p, "big", &[]), "true");
    assert_eq!(
        draw_seen(&mut p, &["radar"]),
        "radar 469 309 171 171 true you"
    );
}

#[test]
fn an_api_1_pack_has_no_hud_slots() {
    let api = ClientApi::new(ClientState {
        api_version: 1,
        ..ClientState::default()
    });
    api.join_hud(&board(), "test.old", 1, Rank::Pack);
    let (mut script, out) = Script::load(
        api,
        b"function names() return tostring(oss.hud_take) .. tostring(oss.hud_panel) .. tostring(oss.hud_release) end",
        Default::default(),
        Limits::default(),
        0,
    );
    out.result.expect("loads");
    assert_eq!(text(&mut script, "names", &[]), "nilnilnil");
}

/// `examples/hud-panels` draws every text inside the slot it belongs to:
/// its panels at their default size, at the narrowest the player can make
/// them, and at the widest and tallest, with three-digit counts, and the
/// energy number inside its slot (#570 review).
#[test]
fn the_hud_panels_example_draws_inside_its_slots() {
    const ID: &str = "example.hud-panels";
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hud-panels");
    let source = std::fs::read(dir.join("scripts/main.lua")).expect("the example's script");
    let me = Player {
        pid: Some(1),
        name: Some("Pilot1".into()),
        freq: Some(0),
        energy: Some(1234),
        ..Player::default()
    };
    let other = Player {
        pid: Some(2),
        name: Some("Other".into()),
        freq: Some(1),
        ..Player::default()
    };
    let flag = |id: i64, freq: Option<i64>| FlagSeen {
        id,
        x: 0.0,
        y: 0.0,
        freq,
    };
    // The most flags a pack is shown: 100 ours, 100 theirs and 55 free.
    let flags = (0..255)
        .map(|i| flag(i, [Some(0), Some(1), None][(i / 100) as usize]))
        .collect();
    let api = ClientApi::new(ClientState {
        api_version: 2,
        me: Some(me.clone()),
        flags,
        ..ClientState::default()
    });
    let b = board();
    api.join_hud(&b, ID, 1, Rank::Pack);
    let limits = Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    };
    let (mut p, out) = Script::load(api, &source, Default::default(), limits, 0);
    out.result.expect("the example loads");
    for (killer, killed) in [(&me, &other), (&other, &me)] {
        for _ in 0..120 {
            let ev = GameEvent::Kill {
                killer: killer.clone(),
                killed: killed.clone(),
                bounty: 0,
                flags: 0,
            };
            p.game(&ev, 0).result.expect("on_kill runs");
        }
    }
    let sized = |w: i32, h: Option<i32>| Pin {
        size: oss_sandbox::hud_slots::Size {
            w: Some(w),
            h,
            ..Default::default()
        },
        ..Pin::default()
    };
    // Each layout, and the sizes the score and flags panels take in it.
    let layouts = [
        ("default", State::default(), [(112, 36), (112, 50)]),
        (
            "narrowest",
            {
                let mut st = State::default();
                st.pins.insert(format!("{ID}:score"), sized(96, None));
                st.pins.insert(format!("{ID}:flags"), sized(96, None));
                st
            },
            [(96, 36), (96, 50)],
        ),
        (
            "widest",
            {
                let mut st = State::default();
                st.pins.insert(format!("{ID}:score"), sized(200, None));
                st.pins.insert(format!("{ID}:flags"), sized(200, Some(80)));
                st
            },
            [(200, 36), (200, 80)],
        ),
    ];
    for (layout, pins, sizes) in layouts {
        b.set_view(classic(), &pins);
        let out = p.draw(Layer::Hud, SCREEN, 0);
        out.result.expect("draws");
        let rects: Vec<(&str, Rect)> = ["score", "flags", "energy_number"]
            .into_iter()
            .map(|n| {
                let name = if n == "energy_number" {
                    n.to_string()
                } else {
                    format!("{ID}:{n}")
                };
                let v = b.slot(ID, &name).expect("the slot");
                assert!(v.shown, "{layout}: {name} shown");
                (n, v.rect)
            })
            .collect();
        // The pins took effect: the panels are the sizes asked for.
        let size = |i: usize| (rects[i].1.w, rects[i].1.h);
        assert_eq!([size(0), size(1)], sizes, "{layout}: score and flags sizes");
        let mut drawn = Vec::new();
        for e in &out.effects {
            let Effect::Draw { op, .. } = e else { continue };
            let DrawOp::Text {
                x, y, text, align, ..
            } = op
            else {
                panic!("{layout}: only text is drawn, not {op:?}");
            };
            let w = text.chars().count() as f64 * SCREEN.glyph_width;
            let left = match align {
                Some(Align::Right) => x - w,
                Some(Align::Center) => x - w / 2.0,
                _ => *x,
            };
            let inside = |r: &Rect| {
                left >= f64::from(r.x)
                    && left + w <= f64::from(r.x + r.w)
                    && *y >= f64::from(r.y)
                    && y + 12.0 <= f64::from(r.y + r.h)
            };
            let (slot, _) = rects.iter().find(|(_, r)| inside(r)).unwrap_or_else(|| {
                panic!("{layout}: {text:?} at {left},{y} is in no slot: {rects:?}")
            });
            drawn.push(format!("{slot} {text}"));
        }
        assert_eq!(
            drawn,
            [
                "score Kills",
                "score 120",
                "score Deaths",
                "score 120",
                "flags Ours",
                "flags 100",
                "flags Theirs",
                "flags 100",
                "flags Free",
                "flags 55",
                "energy_number 1234",
            ],
            "{layout}: every line drawn"
        );
    }
}
