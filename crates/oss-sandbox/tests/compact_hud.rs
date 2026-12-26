//! The `foundation.compact-hud` example pack (`examples/compact-hud`), a HUD
//! style, on the HUD slots board as the client runs it (lua-client-api
//! 0.18.0, "HUD slots"): where it puts each slot, the energy bar it draws in
//! the slot it holds, and its fall-back when another owner takes a slot.

#![cfg(feature = "lua")]

use std::path::Path;

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen, publish_hud_refs};
use oss_sandbox::hud_slots::{
    Anchor, Board, Classic, Pin, Place, Rank, Rect, Seen, Slot, State, energy_half_width, refs,
    resolve,
};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Script};

const PACK: &str = "foundation.compact-hud";

/// The classic HUD on a `w` x `h` screen, as the client's `hud::classic`
/// gives it for a ship with four-digit energy, the list open and a chat of
/// four lines up to 64 columns wide.
fn classic(w: i32, h: i32) -> Classic {
    // The item and weapon columns: 7 and 6 icons, 25 apart, 26 wide.
    let icons_top = ((h as f32 * 0.57 + 1.0 - 100.0).floor() - 20.0) as i32;
    // The small radar: a sixth of the width, in steps of 4, 6 from the edges.
    let radar = (w / 6) / 4 * 4;
    let mut rects = [Rect::default(); 10];
    for (slot, r) in [
        (Slot::EnergyBar, Rect::new(w / 2 - 120, 0, 240, 28)),
        (Slot::EnergyNumber, Rect::new(w - 64, 0, 64, 24)),
        (Slot::Effects, Rect::new(w - 154, 77, 154, 92)),
        (Slot::Status, Rect::new(w - 216, 29, 216, 44)),
        (Slot::Items, Rect::new(0, icons_top, 26, 175)),
        (Slot::Weapons, Rect::new(w - 26, icons_top, 26, 150)),
        (
            Slot::Radar,
            Rect::new(w - radar - 6, h - radar - 6, radar, radar),
        ),
        (Slot::StatBox, Rect::new(0, 0, 160, 100)),
        (Slot::Chat, Rect::new(0, h - 84, 516.min(w - 8), 80)),
        (
            Slot::CentreNote,
            Rect::new(w / 2 - 100, h / 2 - 40, 200, 16),
        ),
    ] {
        rects[slot as usize] = r;
    }
    Classic {
        screen: (w, h),
        rects,
        radar_text: (-80, -16),
        chat_line: 16,
    }
}

/// The style running as the player's HUD style on a `w` x `h` HUD, with
/// `energy` in the player's ship.
struct Run {
    board: Board,
    classic: Classic,
    /// The player's pins, as the client gives the board each frame.
    state: State,
    script: Script<ClientApi>,
    screen: Screen,
    prints: Vec<String>,
}

impl Run {
    fn new(w: i32, h: i32) -> Run {
        Run::with(w, h, |_| {})
    }

    /// As [`Run::new`], with the player's pins on the board.
    fn pinned(w: i32, h: i32, pins: &[(&str, Anchor, i32, i32)]) -> Run {
        let state = State {
            pins: pins
                .iter()
                .map(|&(name, anchor, dx, dy)| {
                    let pin = Pin {
                        place: Some(Place { anchor, dx, dy }),
                        ..Pin::default()
                    };
                    (name.to_string(), pin)
                })
                .collect(),
            ..State::default()
        };
        let mut run = Run::with(w, h, |board| board.set_view(classic(w, h), &state));
        run.state = state;
        run
    }

    /// As [`Run::new`], with `before` run on the board before the style
    /// starts: another pack's requests, for one.
    fn with(w: i32, h: i32, before: impl FnOnce(&Board)) -> Run {
        let board = Board::default();
        board.set_view(classic(w, h), &State::default());
        before(&board);
        let api = ClientApi::new(ClientState {
            api_version: 2,
            me: Some(Player {
                pid: Some(1),
                ship: Some(0),
                energy: Some(1000),
                ..Player::default()
            }),
            ..ClientState::default()
        });
        api.join_hud(&board, PACK, 1, Rank::Style);
        let source = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/compact-hud/scripts/main.lua"),
        )
        .expect("the example's script");
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (script, out) = Script::load(api, &source, Default::default(), limits, 0);
        out.result.as_ref().expect("the style loads");
        let mut run = Run {
            board,
            classic: classic(w, h),
            state: State::default(),
            script,
            screen: Screen::new(w as f64, h as f64, 1.0),
            prints: Vec::new(),
        };
        run.keep_prints(out.effects);
        run
    }

    fn keep_prints(&mut self, effects: Vec<Effect>) {
        self.prints
            .extend(effects.into_iter().filter_map(|e| match e {
                Effect::Print(line) => Some(line),
                _ => None,
            }));
    }

    /// The host's side of `on_hud_slot`: the board's calls for the style.
    fn deliver(&mut self) {
        for e in self.board.take_events() {
            if e.pack != PACK {
                continue;
            }
            let why = (!e.got).then(|| e.why.map_or("", |w| w.name()));
            let out = self.script.hud_slot(e.slot.name(), why, 0);
            out.result.as_ref().expect("on_hud_slot runs");
            self.keep_prints(out.effects);
        }
    }

    /// One HUD frame, as the client draws it: the style's calls, then the
    /// draw. Gives what it drew.
    fn frame(&mut self) -> Vec<DrawOp> {
        self.board.set_view(self.classic, &self.state);
        self.deliver();
        // `ui.ref`'s points, as the client publishes them from the board.
        let resolved = resolve(&self.classic, &self.board.state());
        let points = refs(&self.classic, &resolved).map(|(x, y)| (x as f32, y as f32));
        publish_hud_refs(points, energy_half_width(&resolved) as f32);
        let out = self.script.draw(Layer::Hud, self.screen, 0);
        out.result.as_ref().expect("the style draws");
        let mut ops = Vec::new();
        let mut rest = Vec::new();
        for e in out.effects {
            match e {
                Effect::Draw { op, .. } => ops.push(op),
                e => rest.push(e),
            }
        }
        self.keep_prints(rest);
        self.deliver();
        ops
    }

    /// Frames until the layout stops changing: a slot placed against
    /// another moves when that one does.
    fn settle(&mut self) -> Vec<DrawOp> {
        self.frame();
        for _ in 0..8 {
            let before = self.board.changes();
            let ops = self.frame();
            if self.board.changes() == before {
                return ops;
            }
        }
        panic!("the layout keeps changing");
    }

    fn slot(&self, slot: Slot) -> Rect {
        self.view(slot).rect
    }

    fn view(&self, slot: Slot) -> oss_sandbox::hud_slots::View {
        self.board
            .slot(PACK, slot.name())
            .expect("a slot in the table")
    }

    fn set_energy(&mut self, energy: i64) {
        self.script.api().update(|s| {
            if let Some(me) = s.me.as_mut() {
                me.energy = Some(energy);
            }
        });
    }

    /// The player dies (`alive` false) or respawns (true).
    fn set_alive(&mut self, alive: bool) {
        self.script.api().update(|s| {
            if let Some(me) = s.me.as_mut() {
                me.alive = Some(alive);
            }
        });
    }
}

const ALL: [Slot; 10] = [
    Slot::EnergyBar,
    Slot::EnergyNumber,
    Slot::Effects,
    Slot::Status,
    Slot::Items,
    Slot::Weapons,
    Slot::Radar,
    Slot::StatBox,
    Slot::Chat,
    Slot::CentreNote,
];

/// Every slot is placed as the style says, on a wide screen and a narrow
/// one, and no two shown slots overlap.
#[test]
fn it_puts_every_slot_in_its_place() {
    for (w, h) in [(1280, 800), (640, 480), (600, 600)] {
        let mut run = Run::new(w, h);
        run.settle();
        let at = |s| run.slot(s);
        let (radar, chat) = (at(Slot::Radar), at(Slot::Chat));
        let (items, weapons) = (at(Slot::Items), at(Slot::Weapons));
        let (list, number) = (at(Slot::StatBox), at(Slot::EnergyNumber));
        let (status, effects, bar) = (at(Slot::Status), at(Slot::Effects), at(Slot::EnergyBar));
        let size = format!("{w} x {h}");

        // The radar at the bottom left, the chat on it, above the line of
        // text over the radar (16 units, as `classic` has it).
        assert_eq!((radar.x, radar.y + radar.h), (4, h - 4), "radar, {size}");
        assert_eq!(
            (chat.x, chat.y + chat.h),
            (4, radar.y - 16 - 4),
            "chat, {size}"
        );
        // Items and weapons as rows, centred along the bottom.
        assert!(items.w > items.h && weapons.w > weapons.h, "rows, {size}");
        assert_eq!(items.y + items.h, h - 4, "items, {size}");
        assert_eq!(weapons.y + weapons.h, items.y - 4, "weapons, {size}");
        assert_eq!(items.x, (w - items.w) / 2, "items centred, {size}");
        assert_eq!(weapons.x, (w - weapons.w) / 2, "weapons centred, {size}");
        // The player list at the top right.
        assert_eq!((list.x + list.w, list.y), (w - 4, 4), "player list, {size}");
        // The energy number beside the list where the bar has room, under
        // it where it has not; the status lines and the effects under them.
        if w >= 640 {
            assert_eq!(
                (number.x + number.w, number.y),
                (list.x - 4, 4),
                "beside, {size}"
            );
            assert_eq!(status.y, list.y + list.h + 4, "status, {size}");
            assert!(
                bar.x + bar.w <= number.x - 4,
                "the bar leaves the number room"
            );
        } else {
            assert_eq!(
                (number.x + number.w, number.y),
                (w - 4, list.y + list.h + 4),
                "under, {size}"
            );
            assert_eq!(status.y, number.y + number.h + 4, "status, {size}");
        }
        assert_eq!(status.x + status.w, w - 4, "status, {size}");
        assert_eq!(
            (effects.x + effects.w, effects.y),
            (w - 4, status.y + status.h + 4),
            "effects, {size}"
        );
        // The bar stays centred at the top.
        assert_eq!(bar.x + bar.w / 2, w / 2, "bar centred, {size}");

        for s in ALL[..9].iter().copied() {
            assert_eq!(
                run.view(s).by,
                Seen::You,
                "{} is the style's, {size}",
                s.name()
            );
        }
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                assert!(
                    !at(*a).overlaps(&at(*b)),
                    "{} {:?} and {} {:?} overlap, {size}",
                    a.name(),
                    at(*a),
                    b.name(),
                    at(*b)
                );
            }
        }
        assert!(run.prints.is_empty(), "nothing to say: {:?}", run.prints);
    }
}

/// One drawn rect: x, y, w, h, and whether it is lit.
type Segment = (f64, f64, f64, f64, bool);

/// The energy bar's rects, and its number.
fn bar_ops(ops: &[DrawOp]) -> (Vec<Segment>, Vec<String>) {
    let mut rects = Vec::new();
    let mut texts = Vec::new();
    for op in ops {
        match op {
            // A lit segment is one of the game's colours; an unlit one is
            // grey, a hex colour.
            DrawOp::Rect {
                x, y, w, h, color, ..
            } => rects.push((*x, *y, *w, *h, color.is_some())),
            DrawOp::Text { text, .. } => texts.push(text.clone()),
            _ => {}
        }
    }
    (rects, texts)
}

/// Twenty segments inside the slot, lit up to the share of the ship's full
/// energy, and the number under them.
#[test]
fn it_draws_the_energy_bar_inside_its_slot() {
    let mut run = Run::new(1280, 800);
    run.settle();
    run.set_energy(750);
    let ops = run.frame();
    let bar = run.slot(Slot::EnergyBar);
    let (rects, texts) = bar_ops(&ops);
    assert_eq!(rects.len(), 20, "{ops:?}");
    assert_eq!(
        rects.iter().filter(|r| r.4).count(),
        15,
        "three quarters lit: {ops:?}"
    );
    for (x, y, w, h, _) in &rects {
        assert!(
            *x >= bar.x as f64
                && *y >= bar.y as f64
                && x + w <= (bar.x + bar.w) as f64
                && y + h <= (bar.y + bar.h) as f64,
            "a segment outside {bar:?}: {ops:?}"
        );
    }
    assert_eq!(texts, ["750"]);
    let in_bar = ops.iter().any(|o| {
        matches!(o, DrawOp::Text { x, y, .. }
            if *x >= bar.x as f64 && *x <= (bar.x + bar.w) as f64
                && *y >= bar.y as f64 && y + 12.0 <= (bar.y + bar.h) as f64)
    });
    assert!(
        in_bar,
        "the number under the segments, in the slot: {ops:?}"
    );
}

/// A pack the zone requires takes the energy bar: the style draws nothing
/// there, and says nothing. When the pack lets it go, the bar is back.
#[test]
fn losing_the_energy_bar_draws_nothing_there() {
    let mut run = Run::new(1280, 800);
    run.settle();
    run.board.join("zone.bar", 0, Rank::Required);
    run.board
        .take("zone.bar", Slot::EnergyBar, Default::default());
    let ops = run.frame();
    assert!(bar_ops(&ops).0.is_empty(), "nothing drawn: {ops:?}");
    assert_eq!(run.view(Slot::EnergyBar).by, Seen::Pack);
    assert!(run.prints.is_empty(), "{:?}", run.prints);

    run.board.release("zone.bar", "energy_bar");
    let ops = run.frame();
    let ops = if bar_ops(&ops).0.is_empty() {
        run.frame()
    } else {
        ops
    };
    assert_eq!(bar_ops(&ops).0.len(), 20, "back: {ops:?}");
}

/// The radar goes to a pack the zone requires: the style says so once, to
/// its log, and not again when it gets the radar back and loses it again.
#[test]
fn losing_the_radar_is_said_once() {
    let mut run = Run::new(1280, 800);
    run.settle();
    run.board.join("zone.radar", 0, Rank::Required);
    for _ in 0..2 {
        run.board
            .take("zone.radar", Slot::Radar, Default::default());
        run.frame();
        run.board.release("zone.radar", "radar");
        run.frame();
    }
    assert_eq!(
        run.prints,
        ["Compact HUD: the radar is not in this style's corner: a pack the zone requires has it."]
    );
}

/// A radar already held when the style starts is said too, from
/// `oss.hud_take`'s answer, since no `on_hud_slot` call comes for it.
#[test]
fn a_radar_held_from_the_start_is_said() {
    let run = Run::with(1280, 800, |b| {
        b.join("zone.radar", 0, Rank::Required);
        b.take("zone.radar", Slot::Radar, Default::default());
    });
    assert_eq!(
        run.prints,
        ["Compact HUD: the radar is not in this style's corner: a pack the zone requires has it."]
    );
}

/// With the radar held elsewhere, the chat takes the corner, but stays
/// above the two rows along the bottom.
#[test]
fn without_the_radar_the_chat_stays_above_the_rows() {
    let mut run = Run::with(1280, 800, |b| {
        b.join("zone.radar", 0, Rank::Required);
        b.take("zone.radar", Slot::Radar, Default::default());
    });
    run.settle();
    let (chat, weapons) = (run.slot(Slot::Chat), run.slot(Slot::Weapons));
    assert_eq!(run.view(Slot::Radar).by, Seen::Pack);
    assert_eq!((chat.x, chat.y + chat.h), (4, weapons.y - 4));
}

/// The bottom of `r`.
fn bottom(r: Rect) -> i32 {
    r.y + r.h
}

/// The player pinned the items to the top of the screen: they are not the
/// style's row any more, so the weapons keep the bottom edge and the chat
/// stays on the radar, rather than following the items up.
#[test]
fn pinned_items_leave_the_weapons_and_the_chat_at_the_bottom() {
    let (w, h) = (1280, 800);
    let mut run = Run::pinned(w, h, &[("items", Anchor::TC, 0, 40)]);
    run.settle();
    let (items, weapons) = (run.slot(Slot::Items), run.slot(Slot::Weapons));
    let (radar, chat) = (run.slot(Slot::Radar), run.slot(Slot::Chat));
    assert_eq!(run.view(Slot::Items).by, Seen::Player);
    assert!(items.y < h / 2, "the items are where the player put them");
    assert_eq!(bottom(weapons), h - 4, "weapons at the bottom");
    assert_eq!(weapons.x, (w - weapons.w) / 2, "weapons centred");
    assert_eq!(
        (chat.x, bottom(chat)),
        (4, radar.y - 16 - 4),
        "chat on the radar"
    );
}

/// A pack the zone requires holds the items as the classic column, half way
/// down the left edge: the weapons do not climb on top of it, and the chat
/// does not move up to it.
#[test]
fn zone_held_items_leave_the_weapons_and_the_chat_at_the_bottom() {
    let (w, h) = (1280, 800);
    let mut run = Run::with(w, h, |b| {
        b.join("zone.items", 0, Rank::Required);
        b.take("zone.items", Slot::Items, Default::default());
    });
    run.settle();
    let (items, weapons) = (run.slot(Slot::Items), run.slot(Slot::Weapons));
    let (radar, chat) = (run.slot(Slot::Radar), run.slot(Slot::Chat));
    assert_eq!(run.view(Slot::Items).by, Seen::Pack);
    assert!(items.h > items.w, "the classic column");
    assert_eq!(bottom(weapons), h - 4, "weapons at the bottom");
    assert_eq!(
        (chat.x, bottom(chat)),
        (4, radar.y - 16 - 4),
        "chat on the radar"
    );
}

/// The player pinned the player list to the left: the energy number, the
/// status lines and the effects keep the top right corner, stacked, rather
/// than following the list.
#[test]
fn a_pinned_list_leaves_the_corner_to_the_rest() {
    let (w, h) = (1280, 800);
    let mut run = Run::pinned(w, h, &[("stat_box", Anchor::ML, 4, 0)]);
    run.settle();
    let at = |s| run.slot(s);
    let (list, number) = (at(Slot::StatBox), at(Slot::EnergyNumber));
    let (status, effects, bar) = (at(Slot::Status), at(Slot::Effects), at(Slot::EnergyBar));
    assert_eq!(run.view(Slot::StatBox).by, Seen::Player);
    assert!(list.x < w / 2, "the list is where the player put it");
    assert_eq!((number.x + number.w, number.y), (w - 4, 4), "number");
    assert_eq!(
        (status.x + status.w, status.y),
        (w - 4, bottom(number) + 4),
        "status"
    );
    assert_eq!(
        (effects.x + effects.w, effects.y),
        (w - 4, bottom(status) + 4),
        "effects"
    );
    assert!(
        bar.x + bar.w <= number.x - 4,
        "the bar leaves the number room"
    );
    for (i, a) in [
        Slot::EnergyBar,
        Slot::EnergyNumber,
        Slot::Status,
        Slot::Effects,
        Slot::StatBox,
    ]
    .iter()
    .enumerate()
    {
        for b in &[
            Slot::EnergyBar,
            Slot::EnergyNumber,
            Slot::Status,
            Slot::Effects,
            Slot::StatBox,
        ][i + 1..]
        {
            assert!(
                !at(*a).overlaps(&at(*b)),
                "{} and {} overlap",
                a.name(),
                b.name()
            );
        }
    }
}

/// The share is of the most energy seen since the ship changed or the
/// player died: after a respawn into a ship with less full energy (a ship
/// upgrade lost, say), the full bar is the new full energy.
#[test]
fn a_death_starts_the_count_again() {
    let mut run = Run::new(1280, 800);
    run.settle();
    let lit = |ops: &[DrawOp]| bar_ops(ops).0.iter().filter(|r| r.4).count();
    assert_eq!(lit(&run.frame()), 20, "full at 1000");
    run.set_alive(false);
    run.set_energy(0);
    run.frame();
    run.set_alive(true);
    run.set_energy(800);
    assert_eq!(lit(&run.frame()), 20, "full again at 800 after the respawn");
}

/// The player pinned the status lines to the left: the effects keep the
/// corner under the list, rather than following the status lines.
#[test]
fn pinned_status_lines_leave_the_effects_under_the_list() {
    let (w, h) = (1280, 800);
    let mut run = Run::pinned(w, h, &[("status", Anchor::ML, 4, 0)]);
    run.settle();
    let (list, effects) = (run.slot(Slot::StatBox), run.slot(Slot::Effects));
    assert_eq!(run.view(Slot::Status).by, Seen::Player);
    assert!(
        run.slot(Slot::Status).x < w / 2,
        "where the player put them"
    );
    assert_eq!(
        (effects.x + effects.w, effects.y),
        (w - 4, bottom(list) + 4)
    );
}

/// A pack the zone requires holds the status lines at their classic place,
/// near the top: the effects do not go there with them, over the list.
#[test]
fn zone_held_status_lines_leave_the_effects_under_the_list() {
    let (w, h) = (1280, 800);
    let mut run = Run::with(w, h, |b| {
        b.join("zone.status", 0, Rank::Required);
        b.take("zone.status", Slot::Status, Default::default());
    });
    run.settle();
    let (list, effects) = (run.slot(Slot::StatBox), run.slot(Slot::Effects));
    assert_eq!(run.view(Slot::Status).by, Seen::Pack);
    assert_eq!(
        (effects.x + effects.w, effects.y),
        (w - 4, bottom(list) + 4)
    );
    assert!(!effects.overlaps(&list), "effects clear of the list");
}

/// The player pinned the energy number to the left: on a wide screen and a
/// narrow one, it takes no room in the corner. The bar has the room up to
/// the list, and the status lines go straight under the list.
#[test]
fn a_pinned_energy_number_takes_no_room_in_the_corner() {
    for (w, h) in [(1280, 800), (600, 600)] {
        let mut run = Run::pinned(w, h, &[("energy_number", Anchor::ML, 4, 0)]);
        run.settle();
        let at = |s| run.slot(s);
        let (list, status, bar) = (at(Slot::StatBox), at(Slot::Status), at(Slot::EnergyBar));
        let size = format!("{w} x {h}");
        assert_eq!(run.view(Slot::EnergyNumber).by, Seen::Player, "{size}");
        assert!(
            at(Slot::EnergyNumber).x < w / 2,
            "where the player put it, {size}"
        );
        assert_eq!(status.y, bottom(list) + 4, "status, {size}");
        // The room up to the list, less the style's margin on each side.
        let room = (list.x - 8) - w / 2;
        assert_eq!(bar.w / 2, room.min(240), "bar, {size}");
        assert!(bar.x + bar.w <= list.x - 4, "bar clear of the list, {size}");
    }
}
