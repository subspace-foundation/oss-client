//! The benchmark's own maps. Each is a walled room at the centre of the map,
//! built from code so the bench needs no map files, with the spawn area inside
//! it: a fight stays in the room instead of drifting apart in open space.

use oss_sim::TileMap;

/// The tile the rooms are built of (an ordinary wall).
const WALL: u8 = 1;
/// The map's centre, in tiles.
const C: i32 = 512;

/// The built-in maps the ladder fights on, by name.
pub const NAMES: [&str; 4] = ["open", "pillars", "corridors", "bounce"];
/// Built-in maps for one scenario each, not fought on by the ladder.
pub const SCENARIOS: [&str; 2] = ["safe", "find"];
/// The safe patch in the `safe` map: tiles this far from the centre each way.
pub const SAFE_HALF: i32 = 6;
/// The `find` room: tiles from the centre each way, and its dividing wall's
/// column and top end.
pub const FIND_HALF: i32 = 128;
pub const FIND_WALL_X: i32 = C + 16;
pub const FIND_WALL_TOP: i32 = C - 40;

/// A built-in map: the tiles, and where ships spawn (centre and radius, in tiles).
pub struct Built {
    pub map: TileMap,
    pub spawn: ((i32, i32), i32),
}

/// The map of that name, if there is one:
///
/// - `open`: a room 128 tiles across with nothing in it;
/// - `pillars`: the same room with 3x3 pillars every 16 tiles, cover to fight around;
/// - `corridors`: the room split by walls across it every 16 tiles, each with an 8-tile gap
///   at alternate ends, so ships meet in lanes and turn corners;
/// - `bounce`: a room 48 tiles across with an open cross in the middle, where ships and shots
///   meet the walls all the time;
/// - `safe`: the `open` room with a safe zone 12 tiles across in the middle (a pilot placed
///   there with `at=512:512` rests where it can't be hurt), for bots and safe zones;
/// - `find`: a room 256 tiles across (4096 pixels: far beyond a bot's awareness),
///   split from its bottom wall most of the way up by a wall, so two pilots placed
///   either side low down (`at=416:600` and `at=624:600`) are 3600 pixels apart in a
///   straight line and further to fly, round the wall's top: for finding an enemy.
pub fn built(name: &str) -> Option<Built> {
    let mut map = TileMap::empty();
    let half = match name {
        "bounce" => 24,
        "open" | "pillars" | "corridors" | "safe" => 64,
        "find" => FIND_HALF,
        _ => return None,
    };
    room(&mut map, half);
    match name {
        "pillars" => {
            for y in (C - half + 8..C + half - 8).step_by(16) {
                for x in (C - half + 8..C + half - 8).step_by(16) {
                    // Leave the middle clear for the spawn.
                    if (x - C).abs() > 8 || (y - C).abs() > 8 {
                        fill(&mut map, x - 1, y - 1, x + 1, y + 1);
                    }
                }
            }
        }
        "corridors" => {
            for (i, y) in (C - half + 16..C + half).step_by(16).enumerate() {
                if (y - C).abs() < 4 {
                    continue;
                }
                let (from, to) = if i % 2 == 0 {
                    (C - half + 8, C + half)
                } else {
                    (C - half, C + half - 8)
                };
                fill(&mut map, from, y, to, y);
            }
        }
        "bounce" => {
            // A cross with its middle open, for the spawn.
            fill(&mut map, C - 12, C, C - 4, C);
            fill(&mut map, C + 4, C, C + 12, C);
            fill(&mut map, C, C - 12, C, C - 4);
            fill(&mut map, C, C + 4, C, C + 12);
        }
        "safe" => {
            for y in C - SAFE_HALF..C + SAFE_HALF {
                for x in C - SAFE_HALF..C + SAFE_HALF {
                    map.set(x, y, oss_sim::tile::SAFE);
                }
            }
        }
        "find" => fill(
            &mut map,
            FIND_WALL_X,
            FIND_WALL_TOP,
            FIND_WALL_X,
            C + FIND_HALF,
        ),
        _ => {}
    }
    let spawn = if name == "bounce" { 14 } else { 24 };
    Some(Built {
        map,
        spawn: ((C, C), spawn),
    })
}

/// The walls of a square room `half` tiles from the centre each way.
fn room(map: &mut TileMap, half: i32) {
    let (lo, hi) = (C - half, C + half);
    fill(map, lo, lo, hi, lo);
    fill(map, lo, hi, hi, hi);
    fill(map, lo, lo, lo, hi);
    fill(map, hi, lo, hi, hi);
}

fn fill(map: &mut TileMap, x0: i32, y0: i32, x1: i32, y1: i32) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            map.set(x, y, WALL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_map_is_a_closed_room_with_a_clear_spawn() {
        for name in NAMES.iter().chain(&SCENARIOS) {
            let b = built(name).expect(name);
            let ((cx, cy), r) = b.spawn;
            assert!(!b.map.is_solid(cx, cy), "{name}: the centre is clear");
            // Walk out from the centre: a wall comes before the spawn radius is
            // left far behind, every way.
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let hit = (1..200).find(|k| b.map.is_solid(cx + dx * k, cy + dy * k));
                let room = if *name == "find" { FIND_HALF } else { 64 };
                assert!(
                    hit.is_some_and(|k| k <= room),
                    "{name}: closed towards {dx},{dy}"
                );
            }
            assert!(r > 0);
        }
        assert!(built("moon").is_none());
        let safe = built("safe").unwrap().map;
        assert_eq!(safe.get(C, C), oss_sim::tile::SAFE);
        assert_eq!(safe.get(C + SAFE_HALF, C), 0, "the zone ends");
        let find = built("find").unwrap().map;
        assert!(
            find.is_solid(FIND_WALL_X, 600),
            "the wall divides the room low down"
        );
        assert!(
            !find.is_solid(FIND_WALL_X, FIND_WALL_TOP - 1),
            "and ends below the top"
        );
    }

    #[test]
    fn the_maps_differ() {
        let walls = |n| {
            let m = built(n).unwrap().map;
            (C - 70..C + 70)
                .flat_map(|y| (C - 70..C + 70).map(move |x| (x, y)))
                .filter(|&(x, y)| m.is_solid(x, y))
                .count()
        };
        let counts: Vec<usize> = NAMES.iter().map(|n| walls(n)).collect();
        assert!(counts[1] > counts[0] && counts[2] > counts[0], "{counts:?}");
        assert!(
            counts[3] < counts[0],
            "the bounce room is smaller: {counts:?}"
        );
    }
}
