//! Safe zones (tile 171) and what a bot does about them.
//!
//! A ship in a safe tile takes no damage and isn't repelled, and one that
//! fires there is stopped dead instead (oss-sim does what Continuum does).
//! So a bot:
//!
//! - never fires while it is in a safe tile, or will be next tick
//!   ([`hold_fire`]), whatever its brain, dodger or random walk chose;
//! - doesn't attack a ship in a safe tile: the brain drops such enemies
//!   from what it sees ([`crate::behave::Brain::input`]);
//! - leaves a safe zone by the nearest way out ([`exit`]) when it has an
//!   enemy to go after;
//! - routes round safe zones when it can ([`crate::path::PathGrid`] makes
//!   their cells costly, not walls).
//!
//! Arenas without safe tiles are unaffected.

use oss_sim::{ShipInput, TileMap, tile};

/// One simulation tick, in seconds.
const TICK: f64 = 0.01;

/// The most tiles [`exit`] looks through: a 128×128-tile square's worth.
const EXIT_SEARCH: usize = 128 * 128;

/// Whether the pixel `(x, y)` is in a safe tile.
pub fn safe_at(map: &TileMap, x: f64, y: f64) -> bool {
    map.tile_at_pixel(x.floor() as i32, y.floor() as i32) == tile::SAFE
}

/// `input` with every weapon that would stop the ship let go, when the ship
/// at `(x, y)` moving at `(vx, vy)` px/s is in a safe tile now or will be
/// next tick.
pub fn hold_fire(
    map: &TileMap,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    mut input: ShipInput,
) -> ShipInput {
    if safe_at(map, x, y) || safe_at(map, x + vx * TICK, y + vy * TICK) {
        input.gun = false;
        input.bomb = false;
        input.mine = false;
        input.burst = false;
        input.thor = false;
        input.decoy = false;
        input.repel = false;
    }
    input
}

/// Whether tile `(tx, ty)` and the eight round it are all open and none is
/// safe: a ship centred there is clear of the zone.
fn clear_of_safety(map: &TileMap, tx: i32, ty: i32) -> bool {
    (-1..=1).all(|dy| {
        (-1..=1).all(|dx| {
            let (x, y) = (tx + dx, ty + dy);
            !map.is_solid(x, y) && map.get(x, y) != tile::SAFE
        })
    })
}

/// The nearest point, in pixels, where a ship at `(x, y)` is clear of the
/// safe zone it is in: the centre of the first tile, by a breadth-first
/// search over open tiles, that is open and not safe, with its eight
/// neighbours the same. `None` when
/// the ship isn't in a safe tile, or no way out is found nearby.
pub fn exit(map: &TileMap, x: f64, y: f64) -> Option<(f64, f64)> {
    if !safe_at(map, x, y) {
        return None;
    }
    let n = oss_sim::MAP_TILES as i32;
    let start = ((x / 16.0).floor() as i32, (y / 16.0).floor() as i32);
    let mut seen = std::collections::HashSet::from([start]);
    let mut queue = std::collections::VecDeque::from([start]);
    while let Some((tx, ty)) = queue.pop_front() {
        if clear_of_safety(map, tx, ty) {
            return Some((f64::from(tx) * 16.0 + 8.0, f64::from(ty) * 16.0 + 8.0));
        }
        if seen.len() > EXIT_SEARCH {
            break;
        }
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let next = (tx + dx, ty + dy);
            if (0..n).contains(&next.0)
                && (0..n).contains(&next.1)
                && !map.is_solid(next.0, next.1)
                && seen.insert(next)
            {
                queue.push_back(next);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An open map with a safe square of tiles `x0..x1` × `y0..y1`.
    fn with_safe(x0: i32, x1: i32, y0: i32, y1: i32) -> TileMap {
        let mut m = TileMap::empty();
        for y in y0..y1 {
            for x in x0..x1 {
                m.set(x, y, tile::SAFE);
            }
        }
        m
    }

    fn firing() -> ShipInput {
        ShipInput {
            forward: true,
            gun: true,
            bomb: true,
            mine: true,
            burst: true,
            thor: true,
            decoy: true,
            ..Default::default()
        }
    }

    #[test]
    fn no_fire_in_a_safe_tile_or_on_the_tick_it_enters_one() {
        let m = with_safe(500, 510, 500, 510);
        let quiet = |i: ShipInput| !(i.gun || i.bomb || i.mine || i.burst || i.thor || i.decoy);
        // inside
        let i = hold_fire(&m, 505.0 * 16.0, 505.0 * 16.0, 0.0, 0.0, firing());
        assert!(quiet(i) && i.forward, "{i:?}");
        // outside, entering next tick: 2 px short of the edge at 400 px/s
        let i = hold_fire(&m, 500.0 * 16.0 - 2.0, 505.0 * 16.0, 400.0, 0.0, firing());
        assert!(quiet(i), "{i:?}");
        // outside, flying away
        let i = hold_fire(&m, 500.0 * 16.0 - 2.0, 505.0 * 16.0, -400.0, 0.0, firing());
        assert_eq!(i, firing());
        // an arena with no safe tiles
        let i = hold_fire(&TileMap::empty(), 8000.0, 8000.0, 0.0, 0.0, firing());
        assert_eq!(i, firing());
    }

    #[test]
    fn the_exit_is_the_nearest_way_out() {
        // a 20-tile-wide zone; the ship is 3 tiles from its west edge
        let m = with_safe(500, 520, 500, 520);
        let (x, y) = exit(&m, 503.0 * 16.0 + 8.0, 510.0 * 16.0 + 8.0).expect("a way out");
        assert!(!safe_at(&m, x, y));
        assert_eq!(
            ((x / 16.0) as i32, (y / 16.0) as i32),
            (498, 510),
            "west, clear by a tile"
        );
        // not in a safe tile: no exit to take
        assert_eq!(exit(&m, 100.0, 100.0), None);
    }

    #[test]
    fn the_exit_goes_round_walls() {
        // walled on the west, north and south, so the way out is east
        let mut m = with_safe(500, 520, 500, 520);
        for i in 499..=520 {
            m.set(499, i, 1);
            m.set(i, 499, 1);
            m.set(i, 520, 1);
        }
        let (x, _) = exit(&m, 503.0 * 16.0, 510.0 * 16.0).expect("a way out");
        assert!(x > 520.0 * 16.0, "{x}");
    }
}
