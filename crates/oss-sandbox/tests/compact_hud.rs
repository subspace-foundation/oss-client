//! The `foundation.compact-hud` example pack (`examples/compact-hud`), a HUD
//! style, on the HUD slots board as the client runs it (lua-client-api
//! 0.18.0, "HUD slots"): where it puts each slot, the energy bar it draws in
//! the slot it holds, and its fall-back when another owner takes a slot.

#![cfg(feature = "lua")]

use std::path::Path;

use oss_sandbox::client::{ClientApi, ClientState, Player, Screen, publish_hud_refs};
use oss_sandbox::hud_slots::{
    Board, Classic, Rank, Rect, Seen, Slot, State, energy_half_width, refs, resolve,
};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Script};

const PACK: &str = "foundation.compact-hud";

/// The classic HUD on a `w` x `h` screen: each part where the client puts
/// it, its size as on a 640 x 480 screen.
fn classic(w: i32, h: i32) -> Classic {
    let mut rects = [Rect::default(); 10];
    for (slot, r) in [
        (Slot::EnergyBar, Rect::new(w / 2 - 120, 4, 240, 24)),
        (Slot::EnergyNumber, Rect::new(w - 80, 4, 76, 16)),
        (Slot::Effects, Rect::new(w - 80, 24, 76, 32)),
        (Slot::Status, Rect::new(w - 120, 60, 116, 40)),
        (Slot::Items, Rect::new(0, h / 2 - 60, 32, 120)),
        (Slot::Weapons, Rect::new(w - 32, h / 2 - 60, 32, 120)),
        (Slot::Radar, Rect::new(w - 114, h - 114, 114, 114)),
        (Slot::StatBox, Rect::new(0, 0, 160, 100)),
        (Slot::Chat, Rect::new(0, h - 80, 400, 64)),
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
    script: Script<ClientApi>,
    screen: Screen,
    prints: Vec<String>,
}

impl Run {
    fn new(w: i32, h: i32) -> Run {
        Run::with(w, h, |_| {})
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
    for (w, h) in [(1280, 800), (640, 480)] {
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
        if w == 1280 {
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
