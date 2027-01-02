//! oss-client#680: a window the player dropped keeps its place when the
//! place the pack asks for changes only because the HUD's size changed (a
//! window resize, fullscreen or a UI-scale change). A pack that moves its
//! window with no such change still takes it back from the player.
//!
//! oss-client#685: the same when what the window is anchored to moves: a
//! `ui.ref` point, or a slot the player moves on the HUD slots board.
#![cfg(feature = "lua")]

use std::collections::BTreeMap;

use oss_sandbox::client::{ClientApi, ClientState, Screen, publish_hud_refs};
use oss_sandbox::hud_slots::{Anchor, Board, Classic, Pin, Place, Rank, Rect, Slot, State};
use oss_sandbox::widgets::{Action, Kind, Places};
use oss_sandbox::{DrawOp, Effect, Layer, Limits, Script};

/// A draggable window anchored to the right edge, 10 units in; in the
/// arena named "moved" the pack moves it 50 units left.
const SOURCE: &str = "function on_draw_hud(ui)
  local moved = oss.arena_name() == 'moved'
  local x = ui.width - 210 - (moved and 50 or 0)
  ui.window('w', x, 40, 200, 100, { title = 'Test', draggable = true })
end";

struct Run {
    script: Script<ClientApi>,
    now: u64,
}

impl Run {
    fn new(windows: Places) -> Self {
        Self::with(SOURCE, windows)
    }

    fn with(source: &str, windows: Places) -> Self {
        Self::joined(source, windows, None)
    }

    /// As [`Run::with`], the pack on `board` as an ordinary pack if given.
    fn joined(source: &str, windows: Places, board: Option<&Board>) -> Self {
        let api = ClientApi::new(ClientState {
            api_version: 2,
            windows,
            ..ClientState::default()
        });
        if let Some(board) = board {
            api.join_hud(board, "test.window", 1, Rank::Pack);
        }
        let files = BTreeMap::from([("scripts/main.lua".to_string(), source.as_bytes().to_vec())]);
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (script, load) = Script::load(api, source.as_bytes(), files, limits, 0);
        assert!(load.result.is_ok(), "{load:?}");
        Self { script, now: 0 }
    }

    /// Window `w`'s place after one `on_draw_hud` call on this screen.
    fn draw(&mut self, screen: Screen) -> (f64, f64) {
        self.draw_all(screen)["w"]
    }

    /// Every window's place, by id, after one `on_draw_hud` call.
    fn draw_all(&mut self, screen: Screen) -> BTreeMap<String, (f64, f64)> {
        self.now += 10;
        let o = self.script.draw(Layer::Hud, screen, self.now);
        assert!(o.result.is_ok(), "{o:?}");
        o.effects
            .iter()
            .filter_map(|e| match e {
                Effect::Draw {
                    op: DrawOp::Widget(w),
                    ..
                } => match w.kind {
                    Kind::Window { x, y, .. } => Some((w.id.clone(), (x, y))),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn drop_at(&mut self, at: (f64, f64)) {
        let o = self.script.widget("w", &Action::Drop(at.0, at.1), self.now);
        assert!(o.result.is_ok(), "{o:?}");
    }

    fn stored(&self) -> Option<(f64, f64)> {
        let places = self.script.api().take_window_places()?;
        places.get("w")
    }

    /// Tells the pack to move its window, or not.
    fn moved(&mut self, moved: bool) {
        self.script
            .api()
            .update(|s| s.arena_name = moved.then(|| "moved".to_string()));
    }
}

fn screen(w: f64, h: f64) -> Screen {
    Screen::new(w, h, 1.0)
}

/// A drop, then the game's window made smaller and larger again: the
/// window stays where it was dropped (held on screen while the screen is
/// too small for it), and the stored place stays the drop.
#[test]
fn a_resize_keeps_the_drop() {
    let mut r = Run::new(Places::default());
    assert_eq!(r.draw(screen(1024.0, 768.0)), (814.0, 40.0));
    r.drop_at((300.0, 200.0));
    assert_eq!(r.draw(screen(1024.0, 768.0)), (300.0, 200.0));
    assert_eq!(r.stored(), Some((300.0, 200.0)));

    // Smaller: the pack asks for x = 430 now; the drop is kept.
    assert_eq!(r.draw(screen(640.0, 480.0)), (300.0, 200.0));
    assert_eq!(r.draw(screen(640.0, 480.0)), (300.0, 200.0));
    assert_eq!(r.draw(screen(640.0, 480.0)), (300.0, 200.0), "and after");
    assert_eq!(r.stored(), None, "nothing to store again");

    // Smaller than the drop: held on screen, frame after frame.
    let held = r.draw(screen(320.0, 180.0));
    assert!(held.0 + 16.0 <= 320.0 && held.1 + 16.0 <= 180.0, "{held:?}");
    assert_eq!(r.draw(screen(320.0, 180.0)), held);

    // Back to full size: the drop itself again.
    assert_eq!(r.draw(screen(1024.0, 768.0)), (300.0, 200.0));
    assert_eq!(r.stored(), None);
}

/// A UI-scale change halves the HUD's size in HUD units, as a smaller
/// window does: the drop is kept.
#[test]
fn a_ui_scale_change_keeps_the_drop() {
    let mut r = Run::new(Places::default());
    r.draw(Screen::new(1024.0, 768.0, 1.0));
    r.drop_at((100.0, 100.0));
    assert_eq!(r.draw(Screen::new(1024.0, 768.0, 1.0)), (100.0, 100.0));
    assert_eq!(r.draw(Screen::new(512.0, 384.0, 2.0)), (100.0, 100.0));
    assert_eq!(r.draw(Screen::new(512.0, 384.0, 2.0)), (100.0, 100.0));
}

/// The pack moving its window with no change of size takes it back from
/// the player, as before: the drop is forgotten, and so is the stored
/// place. So is a move made well after a resize.
#[test]
fn a_move_without_a_resize_forgets_the_drop() {
    let mut r = Run::new(Places::default());
    r.draw(screen(1024.0, 768.0));
    r.drop_at((300.0, 200.0));
    r.draw(screen(1024.0, 768.0));
    assert_eq!(r.stored(), Some((300.0, 200.0)));
    r.moved(true);
    assert_eq!(r.draw(screen(1024.0, 768.0)), (764.0, 40.0));
    let stored = r.script.api().take_window_places().expect("forgotten");
    assert_eq!(stored.get("w"), None, "the stored place is forgotten");
    let places = {
        r.drop_at((50.0, 60.0));
        r.draw(screen(1024.0, 768.0));
        r.stored()
    };
    assert_eq!(places, Some((50.0, 60.0)));

    // A resize and the call after it, then a move: forgotten.
    r.draw(screen(800.0, 600.0));
    r.draw(screen(800.0, 600.0));
    r.moved(false);
    assert_eq!(r.draw(screen(800.0, 600.0)), (590.0, 40.0));
}

/// Restarted after a resize, on the new screen: the stored place is the
/// drop, and the window opens there.
#[test]
fn a_restart_after_a_resize_opens_at_the_drop() {
    let mut r = Run::new(Places::default());
    r.draw(screen(1024.0, 768.0));
    r.drop_at((300.0, 200.0));
    r.draw(screen(1024.0, 768.0));
    let stored = r.script.api().take_window_places().expect("the drop");
    r.draw(screen(800.0, 600.0));
    r.draw(screen(800.0, 600.0));
    assert!(r.script.api().take_window_places().is_none(), "unchanged");

    let mut again = Run::new(stored);
    assert_eq!(again.draw(screen(800.0, 600.0)), (300.0, 200.0));
}

/// A pack that lays its window out from the HUD's size at its last call,
/// so it asks for the new place one call after the resize: the drop is
/// kept through that call too.
#[test]
fn a_pack_a_call_behind_keeps_the_drop() {
    const BEHIND: &str = "local width = nil
function on_draw_hud(ui)
  local x = (width or ui.width) - 210
  width = ui.width
  ui.window('w', x, 40, 200, 100, { title = 'Test', draggable = true })
end";
    let mut r = Run::with(BEHIND, Places::default());
    r.draw(screen(1024.0, 768.0));
    r.drop_at((300.0, 200.0));
    assert_eq!(r.draw(screen(1024.0, 768.0)), (300.0, 200.0));
    assert_eq!(r.stored(), Some((300.0, 200.0)));
    assert_eq!(
        r.draw(screen(640.0, 480.0)),
        (300.0, 200.0),
        "asks as before"
    );
    assert_eq!(r.draw(screen(640.0, 480.0)), (300.0, 200.0), "asks anew");
    assert_eq!(r.draw(screen(640.0, 480.0)), (300.0, 200.0));
    assert_eq!(r.stored(), None);
}

/// A window the player never moved follows the pack through a resize, as
/// before: only a drop is kept.
#[test]
fn an_undragged_window_follows_a_resize() {
    let mut r = Run::new(Places::default());
    assert_eq!(r.draw(screen(1024.0, 768.0)), (814.0, 40.0));
    assert_eq!(r.draw(screen(640.0, 480.0)), (430.0, 40.0));
    assert_eq!(r.draw(screen(640.0, 480.0)), (430.0, 40.0));
    assert_eq!(r.stored(), None);
}

/// A window the player never moved is drawn exactly where the pack asks,
/// frame after frame, even partly off screen or narrower than the part the
/// client keeps on screen for a dropped one.
#[test]
fn an_undragged_window_stays_where_asked() {
    const EDGE: &str = "function on_draw_hud(ui)
  ui.window('w', ui.width - 20, ui.height - 8, 200, 100, { title = 'Peek' })
  ui.window('badge', 0, 0, 20, 20)
end";
    let mut r = Run::with(EDGE, Places::default());
    for _ in 0..3 {
        let at = r.draw_all(screen(1024.0, 768.0));
        assert_eq!(at["w"], (1004.0, 760.0));
        assert_eq!(at["badge"], (0.0, 0.0));
    }
}

/// A window placed against the radar's `ui.ref` point, 210 left of it and
/// 110 above; in the arena named "moved" the pack moves it 50 further left.
const REF_SOURCE: &str = "function on_draw_hud(ui)
  local x, y = ui.ref('radar')
  local moved = oss.arena_name() == 'moved'
  ui.window('w', x - 210 - (moved and 50 or 0), y - 110, 200, 100,
    { title = 'Test', draggable = true })
end";

/// Publishes the `ui.ref` points with the radar's at `radar`, the rest at
/// the origin, as the client does before each HUD frame.
fn radar_at(radar: (f32, f32)) {
    points(radar, (0.0, 0.0));
}

/// As [`radar_at`], with the radar text's point (which the test packs
/// never read) at `text`.
fn points(radar: (f32, f32), text: (f32, f32)) {
    let mut points = [(0.0, 0.0); 12];
    points[8] = radar;
    points[9] = text;
    publish_hud_refs(points, 0.0);
}

/// oss-client#685: the player moves the radar, so the `ui.ref` point the
/// pack places its window against moves: the window stays where the player
/// dropped it, through the call that sees the point move and the next, and
/// the stored place stays the drop.
#[test]
fn a_moved_ref_point_keeps_the_drop() {
    let mut r = Run::with(REF_SOURCE, Places::default());
    let s = screen(1024.0, 768.0);
    radar_at((900.0, 600.0));
    assert_eq!(r.draw(s), (690.0, 490.0));
    r.drop_at((100.0, 100.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    assert_eq!(r.stored(), Some((100.0, 100.0)));

    // The radar moves: the pack asks for (290, 490) now.
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0), "and after");
    assert_eq!(r.stored(), None, "nothing to store again");
}

/// The same points published each frame move nothing: the pack moving its
/// window then takes it back from the player, as with no points at all.
#[test]
fn unchanged_ref_points_dont_keep_a_drop_the_pack_moves() {
    let mut r = Run::with(REF_SOURCE, Places::default());
    let s = screen(1024.0, 768.0);
    radar_at((900.0, 600.0));
    r.draw(s);
    r.drop_at((100.0, 100.0));
    for _ in 0..3 {
        radar_at((900.0, 600.0));
        assert_eq!(r.draw(s), (100.0, 100.0));
    }
    r.moved(true);
    radar_at((900.0, 600.0));
    assert_eq!(r.draw(s), (640.0, 490.0));
    let places = r.script.api().take_window_places().expect("forgotten");
    assert_eq!(places.get("w"), None);
}

/// The grace is that call and the next, no longer: a pack that moves its
/// window in the second call after the point moved keeps the drop, and one
/// that moves it in the third takes it back.
#[test]
fn a_moved_ref_point_keeps_the_drop_for_two_calls_only() {
    let mut r = Run::with(REF_SOURCE, Places::default());
    let s = screen(1024.0, 768.0);
    radar_at((900.0, 600.0));
    r.draw(s);
    r.drop_at((100.0, 100.0));
    radar_at((900.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    assert_eq!(r.stored(), Some((100.0, 100.0)));

    // The radar moves: the first call of the grace.
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    // The second: the pack moves its window too, and the drop is kept.
    r.moved(true);
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0), "the second call");
    assert!(
        r.script.api().take_window_places().is_none(),
        "the drop stays stored"
    );
    // The third: a deliberate move takes it back.
    r.moved(false);
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (290.0, 490.0), "after the grace");
    let places = r.script.api().take_window_places().expect("forgotten");
    assert_eq!(places.get("w"), None);
}

/// A reload is not the HUD moving: what the old version read is not
/// compared with the new version's first call, so a point that moved
/// across the reload keeps no drop the new version moves.
#[test]
fn a_reload_compares_nothing_with_the_old_versions_reads() {
    let mut r = Run::with(REF_SOURCE, Places::default());
    let s = screen(1024.0, 768.0);
    radar_at((900.0, 600.0));
    r.draw(s);
    r.drop_at((100.0, 100.0));
    for _ in 0..3 {
        radar_at((900.0, 600.0));
        assert_eq!(r.draw(s), (100.0, 100.0));
    }
    r.now += 10;
    let o = r.script.reload(REF_SOURCE.as_bytes(), r.now);
    assert!(o.result.is_ok(), "{o:?}");
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (290.0, 490.0));
}

/// Nor does a grace the old version was in carry over: the radar moves,
/// the pack reloads in the call after, and the new version moving the
/// window at once takes it back from the player.
#[test]
fn a_reload_ends_the_old_versions_grace() {
    let mut r = Run::with(REF_SOURCE, Places::default());
    let s = screen(1024.0, 768.0);
    radar_at((900.0, 600.0));
    r.draw(s);
    r.drop_at((100.0, 100.0));
    radar_at((900.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (100.0, 100.0), "the grace's first call");
    r.now += 10;
    let o = r.script.reload(REF_SOURCE.as_bytes(), r.now);
    assert!(o.result.is_ok(), "{o:?}");
    r.moved(true);
    radar_at((500.0, 600.0));
    assert_eq!(r.draw(s), (240.0, 490.0));
}

/// A point the pack doesn't read moving is nothing to its window: the
/// radar text's point moves as its clock ticks over, and the pack moving
/// its window in that very call still takes it back from the player.
#[test]
fn a_point_the_pack_doesnt_read_doesnt_keep_the_drop() {
    let mut r = Run::with(REF_SOURCE, Places::default());
    let s = screen(1024.0, 768.0);
    points((900.0, 600.0), (820.0, 580.0));
    r.draw(s);
    r.drop_at((100.0, 100.0));
    for _ in 0..3 {
        points((900.0, 600.0), (820.0, 580.0));
        assert_eq!(r.draw(s), (100.0, 100.0));
    }
    r.moved(true);
    points((900.0, 600.0), (812.0, 580.0));
    assert_eq!(r.draw(s), (640.0, 490.0));
    let places = r.script.api().take_window_places().expect("forgotten");
    assert_eq!(places.get("w"), None);
}

/// The classic HUD on a 1024 x 768 screen with the radar at the bottom
/// right, 120 square, and the chat at the bottom left; the other slots are
/// empty and play no part here.
fn classic() -> Classic {
    let mut rects = [Rect::default(); 10];
    rects[Slot::Radar as usize] = Rect::new(898, 642, 120, 120);
    rects[Slot::Chat as usize] = Rect::new(0, 684, 516, 80);
    Classic {
        screen: (1024, 768),
        rects,
        radar_text: (-80, -16),
        chat_line: 16,
    }
}

/// The player's pins: the radar at the top left, or none.
fn radar_pinned(pinned: bool) -> State {
    pinned_at_top_left(if pinned { &["radar"] } else { &[] })
}

/// The player's pins: each of `slots` at the top left.
fn pinned_at_top_left(slots: &[&str]) -> State {
    let mut state = State::default();
    for slot in slots {
        let pin = Pin {
            place: Some(Place {
                anchor: Anchor::TL,
                dx: 4,
                dy: 40,
            }),
            ..Pin::default()
        };
        state.pins.insert(slot.to_string(), pin);
    }
    state
}

/// A window beside the radar's slot; in the arena named "moved" the pack
/// moves it 50 further left.
const SLOT_SOURCE: &str = "function on_draw_hud(ui)
  local r = ui.slot('radar')
  local moved = oss.arena_name() == 'moved'
  ui.window('w', r.x - 210 - (moved and 50 or 0), r.y, 200, 100,
    { title = 'Test', draggable = true })
end";

/// oss-client#685: a window placed beside the radar's slot, read with
/// `ui.slot`, keeps the player's drop when the player moves the radar in
/// the HUD editor.
#[test]
fn a_moved_slot_keeps_the_drop() {
    let board = Board::default();
    board.set_view(classic(), &radar_pinned(false));
    let mut r = Run::joined(SLOT_SOURCE, Places::default(), Some(&board));
    let s = screen(1024.0, 768.0);
    assert_eq!(r.draw(s), (688.0, 642.0));
    r.drop_at((100.0, 100.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    assert_eq!(r.stored(), Some((100.0, 100.0)));

    // The player pins the radar at the top left: the pack asks elsewhere.
    board.set_view(classic(), &radar_pinned(true));
    assert_eq!(r.draw(s), (100.0, 100.0));
    assert_eq!(r.draw(s), (100.0, 100.0));
    assert_eq!(r.draw(s), (100.0, 100.0), "and after");
    assert_eq!(r.stored(), None, "nothing to store again");
}

/// A slot the pack doesn't read moving is nothing to its window: the
/// player moves the chat, and the pack moving its window in that very call
/// still takes it back from the player.
#[test]
fn a_slot_the_pack_doesnt_read_doesnt_keep_the_drop() {
    let board = Board::default();
    board.set_view(classic(), &pinned_at_top_left(&[]));
    let mut r = Run::joined(SLOT_SOURCE, Places::default(), Some(&board));
    let s = screen(1024.0, 768.0);
    r.draw(s);
    r.drop_at((100.0, 100.0));
    for _ in 0..3 {
        assert_eq!(r.draw(s), (100.0, 100.0));
    }
    let changes = board.changes();
    board.set_view(classic(), &pinned_at_top_left(&["chat"]));
    assert_ne!(board.changes(), changes, "the board moved");
    r.moved(true);
    assert_eq!(r.draw(s), (638.0, 642.0));
    let places = r.script.api().take_window_places().expect("forgotten");
    assert_eq!(places.get("w"), None);
}
