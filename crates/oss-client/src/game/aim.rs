//! Optional mouse aim: the pointer turns the ship.
//!
//! The pointer never sets the ship's direction outright. Each tick it presses
//! left or right, exactly as the arrow keys do, until the ship faces the
//! pointer. The simulation turns the ship at its own `Rotation` rate, so a
//! position packet (C2S `0x03`) never reports more turn than the keyboard
//! could make, and the server's anti-cheat rotation check sees nothing new.
//! The pointer never fires. Thrust, weapons and everything else stay on their
//! keys.
//!
//! It is off unless the player turns it on (`[controls] mouse_aim` in the
//! settings file, or `--mouse-aim`). A held turn key always wins over the
//! pointer.
//!
//! **A zone can forbid it per arena** with bit 0 of the arena settings byte
//! [`ZONE_FLAGS_KEY`]. Every server that sends the arena settings packet can
//! set it from its own configuration, with no code:
//!
//! ```ini
//! [ Unused ]
//! Unused7 = 1   ; bit 0: clients turn mouse aim off in this arena
//! ```
//!
//! Continuum ignores that byte. A server that never sets it allows mouse aim.

use oss_proto::settings::{BYTE_KEYS, ClientSettings};
use oss_sim::ShipInput;

/// The arena settings byte that carries client option flags, by its
/// configuration name.
///
/// It is a byte with no 16-bit namesake, so setting it changes nothing else in
/// the packet.
pub const ZONE_FLAGS_KEY: &str = "Unused:Unused7";

/// Bit of [`ZONE_FLAGS_KEY`] that forbids mouse aim.
pub const NO_MOUSE_AIM: u8 = 0x01;

/// Within this distance of the ship (game pixels), the pointer turns nothing,
/// so a pointer resting on the ship doesn't spin it.
pub const DEAD_ZONE: f32 = 24.0;

/// Whether the arena forbids mouse aim.
pub fn forbidden(cs: &ClientSettings) -> bool {
    BYTE_KEYS
        .iter()
        .position(|k| *k == ZONE_FLAGS_KEY)
        .and_then(|i| cs.bytes.get(i))
        .is_some_and(|b| b & NO_MOUSE_AIM != 0)
}

/// The direction (0–39, 0 up, clockwise) that points at an offset from the
/// ship, in game pixels with y down. `None` inside [`DEAD_ZONE`].
pub fn direction_to(offset: (f32, f32)) -> Option<u8> {
    let (dx, dy) = offset;
    if !(dx.is_finite() && dy.is_finite()) || dx.hypot(dy) < DEAD_ZONE {
        return None;
    }
    let degrees = dx.atan2(-dy).to_degrees().rem_euclid(360.0);
    Some(((degrees / 9.0).round() as u32 % 40) as u8)
}

/// Which way to turn, as `(left, right)`, for a ship facing `facing` to face
/// the pointer at `offset`. Both false when it already faces it, or the
/// pointer is in the dead zone. A pointer exactly behind the ship turns it
/// right.
pub fn turn(offset: (f32, f32), facing: u8) -> (bool, bool) {
    let Some(want) = direction_to(offset) else {
        return (false, false);
    };
    let diff = (i32::from(want) - i32::from(facing % 40)).rem_euclid(40);
    (diff > 20, (1..=20).contains(&diff))
}

/// Applies mouse aim to one tick of ship input: when the player holds no turn
/// key and the pointer is outside the dead zone, it presses left or right
/// toward the pointer. Nothing else in `input` changes.
pub fn steer(input: &mut ShipInput, pointer: Option<(f32, f32)>, facing: u8) {
    if input.left || input.right {
        return;
    }
    if let Some(offset) = pointer {
        (input.left, input.right) = turn(offset, facing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_match_the_game() {
        assert_eq!(direction_to((0.0, -100.0)), Some(0), "up");
        assert_eq!(direction_to((100.0, 0.0)), Some(10), "right");
        assert_eq!(direction_to((0.0, 100.0)), Some(20), "down");
        assert_eq!(direction_to((-100.0, 0.0)), Some(30), "left");
        assert_eq!(direction_to((100.0, -100.0)), Some(5), "up-right");
        assert_eq!(
            direction_to((-1.0, -100.0)),
            Some(0),
            "just left of up rounds to up"
        );
        assert_eq!(direction_to((-10.0, -100.0)), Some(39));
        assert_eq!(direction_to((5.0, 5.0)), None, "dead zone");
        assert_eq!(direction_to((f32::NAN, 50.0)), None);
    }

    #[test]
    fn turns_the_short_way() {
        assert_eq!(turn((100.0, 0.0), 0), (false, true), "up to right");
        assert_eq!(turn((-100.0, 0.0), 0), (true, false), "up to left");
        assert_eq!(turn((0.0, -100.0), 0), (false, false), "already facing");
        assert_eq!(turn((0.0, 100.0), 0), (false, true), "behind: right");
        assert_eq!(turn((0.0, -100.0), 39), (false, true), "across 0");
        assert_eq!(
            turn((-10.0, -100.0), 1),
            (true, false),
            "across 0 the other way"
        );
        assert_eq!(turn((1.0, 1.0), 7), (false, false), "dead zone");
    }

    #[test]
    fn keys_win_and_nothing_else_changes() {
        let mut i = ShipInput {
            left: true,
            gun: false,
            ..Default::default()
        };
        steer(&mut i, Some((100.0, 0.0)), 0);
        assert!(i.left && !i.right, "a held key wins");

        let mut i = ShipInput {
            forward: true,
            ..Default::default()
        };
        steer(&mut i, Some((100.0, 0.0)), 0);
        assert!(i.right && i.forward);
        assert!(!i.gun && !i.bomb, "the pointer never fires");

        let mut i = ShipInput::default();
        steer(&mut i, None, 0);
        assert_eq!(i, ShipInput::default(), "no pointer, no change");
    }

    /// The anti-cheat side: a pointer that jumps around every few ticks, and
    /// ships that turn slowly, never make a position the server's rotation
    /// check (`oss_sim::check_motion`, used by oss-server) would flag, tick by
    /// tick or over longer gaps. Pointing the ship at the pointer outright
    /// would be flagged at once.
    #[test]
    fn steered_turns_pass_the_rotation_check() {
        use oss_sim::{
            ArenaSettings, Context, Limits, MotionMap, Sample, TileMap, Tolerance, World,
            check_motion,
        };
        let strict = Tolerance {
            percent: 0,
            ..Tolerance::default()
        };
        let map = TileMap::empty();
        let motion = MotionMap::new(&map);
        for (kind, rotation) in [(0u8, 150u32), (2, 400), (5, 1000), (7, 2500)] {
            let mut settings = ArenaSettings::default();
            settings.ships[kind as usize].initial_rotation = rotation;
            settings.ships[kind as usize].maximum_rotation = rotation;
            let limits = Limits::new(&settings.ships[kind as usize], &settings);
            let mut world = World::new(TileMap::empty(), settings, 1);
            let me = world.add_ship(1, kind, 0);
            let sample = |w: &World, time: u32| Sample {
                time,
                x: 8000,
                y: 8000,
                rotation: w.ships[me].direction(),
                energy: limits.max_energy,
                ..Sample::default()
            };
            let mut seed = 0x1234_5678u32 ^ u32::from(kind);
            let mut pointer = (100.0, 0.0);
            let mut history = vec![sample(&world, 0)];
            for t in 1..=3000u32 {
                if t % 37 == 0 && t < 2500 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let a = (seed >> 8) as f32 / (1u32 << 24) as f32 * std::f32::consts::TAU;
                    pointer = (a.sin() * 200.0, -a.cos() * 200.0);
                }
                let mut input = ShipInput::default();
                steer(&mut input, Some(pointer), world.ships[me].direction());
                world.step(&[input]);
                history.push(sample(&world, t));
            }
            for gap in [1usize, 5, 10, 50] {
                for pair in history.windows(gap + 1) {
                    let (prev, next) = (pair[0], pair[gap]);
                    let v = check_motion(
                        &limits,
                        &motion,
                        &prev,
                        &next,
                        &Context::new(u32::MAX),
                        &strict,
                    );
                    assert!(
                        v.rotation_percent <= 100,
                        "ship {kind} rotation {rotation}: {prev:?} -> {next:?}: {v:?}"
                    );
                }
            }
            // It does reach the pointer: the last one stays put for 500 ticks, and
            // by the end the ship faces it.
            let want = direction_to(pointer).unwrap();
            let facing = world.ships[me].direction();
            let off = (i32::from(want) - i32::from(facing)).rem_euclid(40);
            assert!(
                off <= 1 || off >= 39,
                "ship {kind} faces {facing}, pointer at {want}"
            );

            // The control: snapping straight to a far direction is flagged, on a
            // ship slow enough that the check's own slack (10 ticks) can't
            // cover a half turn.
            if rotation > 400 {
                continue;
            }
            let mut snapped = history[100];
            snapped.time += 1;
            snapped.rotation = (history[100].rotation + 20) % 40;
            let v = check_motion(
                &limits,
                &motion,
                &history[100],
                &snapped,
                &Context::new(u32::MAX),
                &strict,
            );
            assert!(v.rotation_percent > 100, "ship {kind}: {v:?}");
        }
    }

    #[test]
    fn the_zone_flag() {
        let mut cs = ClientSettings::default();
        assert!(!forbidden(&cs));
        let i = BYTE_KEYS.iter().position(|k| *k == ZONE_FLAGS_KEY).unwrap();
        cs.bytes[i] = NO_MOUSE_AIM;
        assert!(forbidden(&cs));
        cs.bytes[i] = 0xFE;
        assert!(!forbidden(&cs), "only bit 0 counts");
        // The byte is the settings packet's own slot for that name and no other.
        assert_eq!(
            BYTE_KEYS.iter().filter(|k| **k == ZONE_FLAGS_KEY).count(),
            1
        );
    }
}
