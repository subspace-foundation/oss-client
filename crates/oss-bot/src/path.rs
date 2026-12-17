//! Routes round walls: a coarse grid of the map, and A* on it.
//!
//! Once per map, [`PathGrid::new`] marks each cell of [`CELL_TILES`]×
//! [`CELL_TILES`] tiles that a ship of the bot's radius can pass, and keeps a
//! spot in it the ship fits at. On demand, [`PathGrid::route`] finds a way
//! from one point to another by A* over the cells (eight ways, no corner
//! cutting, and only where the ship can fly straight from one cell's spot to
//! the next, so a thin wall is not crossed), and a bot steers to the furthest point of the route it can fly
//! to straight ([`next_visible`]), so its course is smooth. Doors and bricks
//! are not on the grid: it only routes, and the look-ahead
//! ([`crate::dodge`]) has them. A cell with a safe tile in it costs more to
//! enter ([`SAFE_STEP`]), so a route goes round a safe zone when the way
//! round isn't much longer, and through it only when it must. A cell near a
//! wall costs more to enter too ([`WALL_STEP`], less the further the wall), so
//! a route keeps to the middle of a corridor and gives corners a wide berth.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use oss_sim::TileMap;

/// Tiles a cell is across.
pub const CELL_TILES: i32 = 4;
/// Pixels a cell is across.
pub const CELL_PX: f64 = (CELL_TILES * 16) as f64;
/// Cells the map is across.
pub const CELLS: i32 = 1024 / CELL_TILES;
/// The most cells A* looks at for one route.
pub const MAX_EXPANDED: usize = 40_000;
/// What entering a cell with a safe tile in it adds to a route, in tenths of
/// a cell: as much as four more cells of open space.
pub const SAFE_STEP: u32 = 40;
/// What entering a cell next to one with a wall in it (or the map's edge) adds
/// to a route, in tenths of a cell; a cell further off adds less, falling off
/// linearly with distance, and one [`CLEAR_CELLS`] or more away
/// nothing.
pub const WALL_STEP: u32 = 4;
/// Extra room for steering past corners when taking a shortcut, in pixels.
const SHORTCUT_MARGIN: i32 = 32;
/// How far, in cells, a wall makes a cell cost more to enter.
pub const CLEAR_CELLS: u8 = 3;

/// Which cells a ship can pass, and where in each it fits.
#[derive(Debug, Clone)]
pub struct PathGrid {
    /// For each cell, a spot (pixels) a ship fits at, if any.
    spots: Vec<Option<(f32, f32)>>,
    /// Extra cost of entering each cell near walls or in a safe zone.
    extra: Vec<u32>,
    map: TileMap,
    radius: i32,
}

fn index(cx: i32, cy: i32) -> usize {
    (cy * CELLS + cx) as usize
}

impl PathGrid {
    /// The grid of `map` for a ship of half-size `radius` pixels: a cell is
    /// passable if the ship fits at the centre of one of its tiles, the one
    /// nearest the cell's centre first.
    pub fn new(map: &TileMap, radius: i32) -> Self {
        let spots = spots(map, radius);
        let (safe, walled) = tiles(map);
        let extra = clearance(&spots, &walled)
            .into_iter()
            .zip(safe)
            .map(|(d, safe)| {
                let wall = WALL_STEP * u32::from(CLEAR_CELLS - d) / u32::from(CLEAR_CELLS - 1);
                wall + if safe { SAFE_STEP } else { 0 }
            })
            .collect();
        Self {
            spots,
            extra,
            map: map.clone(),
            radius,
        }
    }

    /// The cell a point (pixels) is in.
    pub fn cell(x: f64, y: f64) -> (i32, i32) {
        let c = |v: f64| ((v / CELL_PX).floor() as i32).clamp(0, CELLS - 1);
        (c(x), c(y))
    }

    /// Where a ship fits in cell `(cx, cy)`, if it does.
    pub fn spot(&self, cx: i32, cy: i32) -> Option<(f64, f64)> {
        if !(0..CELLS).contains(&cx) || !(0..CELLS).contains(&cy) {
            return None;
        }
        self.spots[index(cx, cy)].map(|(x, y)| (f64::from(x), f64::from(y)))
    }

    pub fn passable(&self, cx: i32, cy: i32) -> bool {
        self.spot(cx, cy).is_some()
    }

    /// The passable cell nearest `c`, within a few cells.
    fn nearest_passable(&self, c: (i32, i32)) -> Option<(i32, i32)> {
        (0..=4).find_map(|r: i32| {
            (-r..=r)
                .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
                .filter(|(dx, dy)| dx.abs().max(dy.abs()) == r)
                .map(|(dx, dy)| (c.0 + dx, c.1 + dy))
                .filter(|&(x, y)| self.passable(x, y))
                .min_by_key(|&(x, y)| (x - c.0).pow(2) + (y - c.1).pow(2))
        })
    }

    /// The cells a ship can go to from `(cx, cy)`, and what each step costs
    /// in tenths of a cell: eight ways, no corner cutting, no thin wall
    /// crossed, and more near walls or into a cell with a safe tile.
    fn steps(&self, cx: i32, cy: i32) -> impl Iterator<Item = (i32, i32, u32)> + '_ {
        const WAYS: [(i32, i32); 8] = [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ];
        WAYS.into_iter().filter_map(move |(dx, dy)| {
            let (nx, ny) = (cx + dx, cy + dy);
            if !self.passable(nx, ny) {
                return None;
            }
            // No cutting a wall's corner.
            if dx != 0 && dy != 0 && !(self.passable(cx + dx, cy) && self.passable(cx, cy + dy)) {
                return None;
            }
            // Nor a thin wall between them.
            let (a, b) = (self.spot(cx, cy), self.spot(nx, ny));
            if !a
                .zip(b)
                .is_some_and(|(a, b)| flyable(&self.map, a, b, self.radius))
            {
                return None;
            }
            let step = if dx != 0 && dy != 0 { 14 } else { 10 } + self.extra[index(nx, ny)];
            Some((nx, ny, step))
        })
    }

    /// How far a ship flies from `from` to each of `to` (pixels) by the
    /// grid, walls and safe zones costing as [`route`](Self::route) counts them; `None`
    /// for a point it can't reach, or not within `limit` pixels of flying.
    /// One search from `from` serves them all.
    pub fn lengths(&self, from: (f64, f64), to: &[(f64, f64)], limit: f64) -> Vec<Option<f64>> {
        let mut found = vec![None; to.len()];
        let Some(start) = self.nearest_passable(Self::cell(from.0, from.1)) else {
            return found;
        };
        let goals: Vec<Option<usize>> = to
            .iter()
            .map(|p| {
                self.nearest_passable(Self::cell(p.0, p.1))
                    .map(|c| index(c.0, c.1))
            })
            .collect();
        let mut left = goals.iter().filter(|g| g.is_some()).count();
        let limit = (limit / CELL_PX * 10.0).min(f64::from(u32::MAX)) as u32;
        let mut cost = vec![u32::MAX; (CELLS * CELLS) as usize];
        let mut open = BinaryHeap::new();
        cost[index(start.0, start.1)] = 0;
        open.push(Reverse((0u32, start.0, start.1)));
        let mut expanded = 0;
        while let Some(Reverse((g, cx, cy))) = open.pop() {
            if left == 0 || g > limit {
                break;
            }
            let at = index(cx, cy);
            if g > cost[at] {
                continue;
            }
            for (i, goal) in goals.iter().enumerate() {
                if *goal == Some(at) && found[i].is_none() {
                    found[i] = Some(f64::from(g) * CELL_PX / 10.0);
                    left -= 1;
                }
            }
            expanded += 1;
            if expanded > MAX_EXPANDED {
                break;
            }
            for (nx, ny, step) in self.steps(cx, cy) {
                let ng = g + step;
                let ni = index(nx, ny);
                if ng < cost[ni] {
                    cost[ni] = ng;
                    open.push(Reverse((ng, nx, ny)));
                }
            }
        }
        found
    }

    /// A way from `from` to `to` (pixels): the spots of the cells between,
    /// then `to` itself. `None` if there is no way within [`MAX_EXPANDED`]
    /// cells.
    pub fn route(&self, from: (f64, f64), to: (f64, f64)) -> Option<Vec<(f64, f64)>> {
        let start = self.nearest_passable(Self::cell(from.0, from.1))?;
        let goal = self.nearest_passable(Self::cell(to.0, to.1))?;
        // Costs in tenths of a cell: 10 straight, 14 diagonal.
        let h = |c: (i32, i32)| {
            let (dx, dy) = ((c.0 - goal.0).abs(), (c.1 - goal.1).abs());
            (10 * dx.max(dy) + 4 * dx.min(dy)) as u32
        };
        let n = (CELLS * CELLS) as usize;
        let mut cost = vec![u32::MAX; n];
        let mut came = vec![u32::MAX; n];
        let mut open = BinaryHeap::new();
        cost[index(start.0, start.1)] = 0;
        open.push(Reverse((h(start), 0u32, start.0, start.1)));
        let mut expanded = 0;
        while let Some(Reverse((_, g, cx, cy))) = open.pop() {
            if (cx, cy) == goal {
                break;
            }
            if g > cost[index(cx, cy)] {
                continue;
            }
            expanded += 1;
            if expanded > MAX_EXPANDED {
                return None;
            }
            for (nx, ny, step) in self.steps(cx, cy) {
                let ng = g + step;
                let ni = index(nx, ny);
                if ng < cost[ni] {
                    cost[ni] = ng;
                    came[ni] = index(cx, cy) as u32;
                    open.push(Reverse((ng + h((nx, ny)), ng, nx, ny)));
                }
            }
        }
        if cost[index(goal.0, goal.1)] == u32::MAX {
            return None;
        }
        let mut cells = vec![goal];
        let mut at = index(goal.0, goal.1);
        while at != index(start.0, start.1) {
            at = came[at] as usize;
            cells.push(((at as i32) % CELLS, (at as i32) / CELLS));
        }
        cells.reverse();
        let mut points: Vec<(f64, f64)> = cells
            .into_iter()
            .skip(1)
            .filter_map(|(x, y)| self.spot(x, y))
            .collect();
        points.pop();
        points.push(to);
        Some(points)
    }
}

/// For each cell, a spot a ship of half-size `radius` fits at: the centre of
/// one of its tiles, the one nearest the cell's centre first.
fn spots(map: &TileMap, radius: i32) -> Vec<Option<(f32, f32)>> {
    let mut order: Vec<(i32, i32)> = (0..CELL_TILES)
        .flat_map(|y| (0..CELL_TILES).map(move |x| (x, y)))
        .collect();
    let mid = f64::from(CELL_TILES - 1) / 2.0;
    order.sort_by(|a, b| {
        let d = |p: &(i32, i32)| (f64::from(p.0) - mid).hypot(f64::from(p.1) - mid);
        d(a).total_cmp(&d(b))
    });
    (0..CELLS * CELLS)
        .map(|i| {
            let (cx, cy) = (i % CELLS, i / CELLS);
            order.iter().find_map(|&(tx, ty)| {
                let (px, py) = (
                    (cx * CELL_TILES + tx) * 16 + 8,
                    (cy * CELL_TILES + ty) * 16 + 8,
                );
                (!map.box_collides(px, py, radius)).then_some((px as f32, py as f32))
            })
        })
        .collect()
}

/// For each cell, whether a tile in it is safe, and whether one is solid: one
/// pass over the map's tiles, row by row, a cell's width at a time.
fn tiles(map: &TileMap) -> (Vec<bool>, Vec<bool>) {
    let n = (CELLS * CELLS) as usize;
    let (mut safe, mut solid) = (vec![false; n], vec![false; n]);
    let width = CELL_TILES as usize;
    for (ty, row) in map
        .cells()
        .as_chunks::<{ oss_sim::MAP_TILES }>()
        .0
        .iter()
        .enumerate()
    {
        let cells = (ty / width) * CELLS as usize;
        for (cx, run) in row.chunks_exact(width).enumerate() {
            if run.iter().all(|&id| id == 0) {
                continue;
            }
            let c = cells + cx;
            for &id in run {
                safe[c] |= id == oss_sim::tile::SAFE;
                solid[c] |= oss_sim::is_solid_id(id);
            }
        }
    }
    (safe, solid)
}

/// For each cell, how far (in cells, eight ways) the nearest cell with a wall
/// in it is (a solid tile, or no spot for a ship), the map's edge counting as
/// one just outside it, up to [`CLEAR_CELLS`]. A wall cell is 0, and a ship
/// may still pass it if the wall is thin. Two sweeps over the grid, once per
/// map: down and right from the walls above and to the left, then up and left
/// from those below and to the right.
fn clearance(spots: &[Option<(f32, f32)>], solid: &[bool]) -> Vec<u8> {
    // The grid with a border of wall cells round it: the map's edge.
    let side = (CELLS + 2) as usize;
    let mut d = vec![0u8; side * side];
    for cy in 0..CELLS as usize {
        for cx in 0..CELLS as usize {
            let i = cy * CELLS as usize + cx;
            if spots[i].is_some() && !solid[i] {
                d[(cy + 1) * side + cx + 1] = CLEAR_CELLS;
            }
        }
    }
    for y in 1..side - 1 {
        for x in 1..side - 1 {
            let i = y * side + x;
            let near = d[i - 1]
                .min(d[i - side - 1])
                .min(d[i - side])
                .min(d[i - side + 1]);
            d[i] = d[i].min(near + 1);
        }
    }
    for y in (1..side - 1).rev() {
        for x in (1..side - 1).rev() {
            let i = y * side + x;
            let near = d[i + 1]
                .min(d[i + side + 1])
                .min(d[i + side])
                .min(d[i + side - 1]);
            d[i] = d[i].min(near + 1);
        }
    }
    (1..side - 1)
        .flat_map(|y| d[y * side + 1..y * side + side - 1].iter().copied())
        .collect()
}

/// Whether the straight line from `a` to `b` (pixels) passes through a safe
/// tile, checked every 8 pixels.
pub fn crosses_safe(map: &TileMap, a: (f64, f64), b: (f64, f64)) -> bool {
    let steps = ((b.0 - a.0).hypot(b.1 - a.1) / 8.0).ceil().max(1.0) as i32;
    (0..=steps).any(|i| {
        let t = f64::from(i) / f64::from(steps);
        crate::safety::safe_at(map, a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    })
}

/// Whether a ship of half-size `radius` can fly straight from `a` to `b`
/// (pixels) without touching a wall.
pub fn flyable(map: &TileMap, a: (f64, f64), b: (f64, f64), radius: i32) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let steps = (dx.hypot(dy) / 8.0).ceil().max(1.0) as i32;
    (1..=steps).all(|k| {
        let f = f64::from(k) / f64::from(steps);
        !map.box_collides((a.0 + dx * f) as i32, (a.1 + dy * f) as i32, radius)
    })
}

/// The furthest visible point ahead with room to turn, falling back to
/// ordinary visibility, then the first point if none is visible.
pub fn next_visible(
    map: &TileMap,
    from: (f64, f64),
    route: &[(f64, f64)],
    radius: i32,
) -> Option<(f64, f64)> {
    // Limit how far a shortcut can skip ahead on a wide turn.
    // Prefer a shortcut with room to turn. In a tight passage the ship
    // may only fit at its actual radius.
    let visible = |r| {
        route
            .iter()
            .take(10)
            .rev()
            .find(|&&p| flyable(map, from, p, r))
    };
    visible(radius + SHORTCUT_MARGIN)
        .or_else(|| visible(radius))
        .or(route.first())
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall across x = 8192..8208 px from y = 7680 to 8320, with open map
    /// round its ends.
    fn wall() -> TileMap {
        let mut map = TileMap::empty();
        for y in 480..520 {
            map.set(512, y, 1);
        }
        map
    }

    /// A corridor 32 tiles (8 cells) wide, between walls along tile rows 400
    /// and 432, from tile column 300 to 700.
    fn corridor() -> TileMap {
        let mut map = TileMap::empty();
        for x in 300..700 {
            map.set(x, 400, 1);
            map.set(x, 432, 1);
        }
        map
    }

    #[test]
    fn a_route_along_a_corridor_keeps_to_its_middle() {
        let grid = PathGrid::new(&corridor(), 14);
        // From one end to the other, both points close by the upper wall.
        let y = 404.0 * 16.0;
        let route = grid.route((320.0 * 16.0, y), (680.0 * 16.0, y)).unwrap();
        // Along its middle stretch the route keeps to the corridor's middle
        // cells (rows 103 to 105), clear of both walls, not along the wall.
        let middle: Vec<f64> = route
            .iter()
            .filter(|p| (400.0 * 16.0..600.0 * 16.0).contains(&p.0))
            .map(|p| p.1)
            .collect();
        assert!(!middle.is_empty(), "{route:?}");
        for y in middle {
            assert!(
                (103.0 * CELL_PX..106.0 * CELL_PX).contains(&y),
                "{y} in {route:?}"
            );
        }
    }

    #[test]
    fn lengths_charge_for_both_a_wall_and_a_safe_tile() {
        let mut map = corridor();
        map.set(404, 404, oss_sim::tile::SAFE);
        let grid = PathGrid::new(&map, 14);
        let from = grid.spot(100, 101).unwrap();
        let to = grid.spot(101, 101).unwrap();
        let cost = f64::from(10 + WALL_STEP + SAFE_STEP) * CELL_PX / 10.0;
        assert_eq!(grid.lengths(from, &[to], 1000.0), [Some(cost)]);
    }

    #[test]
    fn shortcuts_leave_room_to_turn_when_possible() {
        let map = wall();
        let from = (8000.0, 7650.0);
        let route = [(8160.0, 7550.0), (8400.0, 7650.0)];
        assert_eq!(next_visible(&map, from, &route, 14), Some(route[0]));
        let tight = [(8160.0, 7650.0), route[1]];
        assert_eq!(next_visible(&map, from, &tight, 14), Some(tight[1]));
    }

    #[test]
    fn weighing_the_walls_takes_the_grid_under_twice_as_long_to_build() {
        // A 1024 x 1024 map with walls every 16 tiles. The grid as it was took
        // a copy of the map, the spots, and a look at each cell's tiles for a
        // safe one; with the
        // walls weighed (that look also notes solid tiles, then a sweep out
        // from them), it takes under twice that.
        let mut map = TileMap::empty();
        for i in (0..1024).step_by(16) {
            for j in 0..1024 {
                if j % 64 > 8 {
                    map.set(i, j, 1);
                    map.set(j, i, 1);
                }
            }
        }
        let best = |f: &mut dyn FnMut()| {
            (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    f();
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let built = best(&mut || {
            std::hint::black_box(PathGrid::new(&map, 14));
        });
        let before = best(&mut || {
            std::hint::black_box(map.clone());
            std::hint::black_box(spots(&map, 14));
            let safe: Vec<bool> = (0..CELLS * CELLS)
                .map(|i| {
                    let (cx, cy) = (i % CELLS, i / CELLS);
                    (0..CELL_TILES).any(|ty| {
                        (0..CELL_TILES).any(|tx| {
                            map.get(cx * CELL_TILES + tx, cy * CELL_TILES + ty)
                                == oss_sim::tile::SAFE
                        })
                    })
                })
                .collect();
            std::hint::black_box(safe);
        });
        // The grid that stored distances and priced each step during search.
        let distances = best(&mut || {
            let spots = spots(&map, 14);
            let (safe, solid) = tiles(&map);
            let clearance = clearance(&spots, &solid);
            std::hint::black_box((spots, safe, clearance, map.clone()));
        });
        eprintln!("grid {built:?}, distances {distances:?}, unweighted {before:?}");
        assert!(
            built < distances * 2,
            "grid {built:?}, distances {distances:?}"
        );
        assert!(built < before * 2, "grid {built:?}, before {before:?}");
    }

    #[test]
    fn a_route_goes_round_a_wall_and_steering_takes_the_furthest_point_in_sight() {
        let map = wall();
        let grid = PathGrid::new(&map, 14);
        let (from, to) = ((8000.0, 8000.0), (8400.0, 8000.0));
        assert!(!flyable(&map, from, to, 14));
        let route = grid.route(from, to).expect("a way round");
        assert_eq!(*route.last().unwrap(), to);
        // It goes round an end of the wall.
        assert!(
            route.iter().any(|p| p.1 < 7680.0 || p.1 > 8320.0),
            "{route:?}"
        );
        // Every leg is flyable.
        let mut at = from;
        for &p in &route {
            assert!(
                flyable(&map, at, p, 14) || PathGrid::cell(at.0, at.1) == PathGrid::cell(p.0, p.1),
                "{at:?} to {p:?}"
            );
            at = p;
        }
        let next = next_visible(&map, from, &route, 14).unwrap();
        assert!(flyable(&map, from, next, 14));
        assert_ne!(next, route[0], "it looks past the first point");
    }

    #[test]
    fn lengths_are_by_the_way_round_not_the_straight_line() {
        let map = wall();
        let grid = PathGrid::new(&map, 14);
        let from = (8000.0, 8000.0);
        // Behind the wall, nearer in a straight line; and in the open, further.
        let behind = (8400.0, 8000.0);
        let open = (7500.0, 8000.0);
        let l = grid.lengths(from, &[behind, open], 10_000.0);
        let (behind_l, open_l) = (l[0].expect("a way round"), l[1].expect("in the open"));
        assert!(
            (450.0..=600.0).contains(&open_l),
            "about the straight line: {open_l}"
        );
        assert!(behind_l > 700.0, "round an end of the wall: {behind_l}");
        assert!(behind_l > open_l);
        // The same as a route's own length, give or take a cell.
        let route = grid.route(from, behind).unwrap();
        let mut at = from;
        let mut flown = 0.0;
        for p in route {
            flown += (p.0 - at.0).hypot(p.1 - at.1);
            at = p;
        }
        assert!(
            (behind_l - flown).abs() < 2.0 * CELL_PX,
            "{behind_l} vs {flown}"
        );
        // Beyond the limit, or sealed off: none.
        assert_eq!(grid.lengths(from, &[behind], 500.0), vec![None]);
        let mut sealed = TileMap::empty();
        for i in 590..=610 {
            sealed.set(i, 590, 1);
            sealed.set(i, 610, 1);
            sealed.set(590, i, 1);
            sealed.set(610, i, 1);
        }
        let g = PathGrid::new(&sealed, 14);
        assert_eq!(g.lengths(from, &[(9600.0, 9600.0)], 50_000.0), vec![None]);
    }

    #[test]
    fn walled_cells_are_not_passable_and_a_sealed_room_has_no_way_in() {
        let mut map = TileMap::empty();
        for i in 490..=510 {
            map.set(i, 490, 1);
            map.set(i, 510, 1);
            map.set(490, i, 1);
            map.set(510, i, 1);
        }
        let grid = PathGrid::new(&map, 14);
        assert!(grid.passable(
            PathGrid::cell(8000.0, 8000.0).0,
            PathGrid::cell(8000.0, 8000.0).1
        ));
        assert!(grid.route((8000.0, 8000.0), (9000.0, 9000.0)).is_none());
        assert!(grid.route((8000.0, 8000.0), (8050.0, 8100.0)).is_some());
    }

    #[test]
    fn a_route_goes_round_a_safe_zone_but_through_one_it_must_cross() {
        // Safe tiles 500..520 each way (pixels 8000..8320), open round them.
        let mut map = TileMap::empty();
        for y in 500..520 {
            for x in 500..520 {
                map.set(x, y, oss_sim::tile::SAFE);
            }
        }
        let g = PathGrid::new(&map, 14);
        let (from, to) = ((7800.0, 8160.0), (8520.0, 8160.0));
        assert!(crosses_safe(&map, from, to));
        let r = g.route(from, to).expect("a way");
        let mut at = from;
        for &p in &r {
            assert!(!crosses_safe(&map, at, p), "{at:?} -> {p:?} in {r:?}");
            at = p;
        }
        // In a closed corridor through it, the only way is through: still found.
        for x in 480..=540 {
            map.set(x, 499, 1);
            map.set(x, 520, 1);
        }
        for y in 499..=520 {
            map.set(480, y, 1);
            map.set(540, y, 1);
        }
        let g = PathGrid::new(&map, 14);
        assert!(g.route((7800.0, 8160.0), (8520.0, 8160.0)).is_some());
    }
}
