//! Dodging and wall avoidance by looking ahead in the simulation.
//!
//! About every 50 ms the bot flies its brain's chosen controls (the goal) a
//! few hundred milliseconds ahead in a copy of its own world. If that copy
//! shows it taking damage or hitting a wall, it tries a handful of other
//! manoeuvres (hold, thrust, reverse, turn and thrust, afterburner) and flies
//! the one that takes the least damage, then hits the fewest walls, then ends
//! nearest where the goal would have. A manoeuvre that ends heading into a
//! wall (one it would hit coasting on for [`ROOM_S`]) counts as a wall hit
//! too; near a wall, with a short look-ahead ([`SHORT_LOOK_TICKS`]), it looks
//! twice as far and pays less the later it would hit, so a course that buys
//! time to brake or turn wins. Ending within a few pixels of a wall breaks
//! near ties. Ending with no room ahead is itself a reason to change course
//! unless the brain is thrusting straight on, away from walls: then it is
//! steering and sees where it goes. The bot keeps to the manoeuvre it is
//! flying unless another is clearly better ([`KEEP_COURSE`]), but not, near a
//! wall, one that hits it or ends with no room. The same search keeps it out
//! of its own bombs' blasts.
//!
//! The copy holds what the bot's world holds: the ships, drifting with no
//! controls (they are there so that bombs go off near them, as they will),
//! its own shots, and others' shots it has seen for long enough to have
//! noticed them (its perceived delay plus its reaction time,
//! [`crate::perception::Knobs`]). The bot's own world holds other ships where
//! their reports put them; the bench's holds them where they are.

use std::time::{Duration, Instant};

use oss_sim::{Event, ShipInput, World};

/// Ticks between plans (50 ms).
pub const PLAN_TICKS: u32 = 5;
/// The look-ahead world is cloned afresh this often, in ticks, so its doors
/// and bricks follow the real one (between, only ships and shots are copied).
pub const RESYNC_TICKS: u32 = 1000;
/// How far ahead a bomb the brain wants to fire is checked, in ms: long
/// enough for it to reach a target in range and go off.
pub const BOMB_CHECK_MS: u32 = 1500;
/// How much a wall hit counts against a manoeuvre, in damage points.
pub const WALL_COST: f64 = 40.0;
/// How far past the end of the look-ahead, in seconds of coasting on at the
/// speed it ends with, a manoeuvre's way is checked for walls: twice as far,
/// in three graded steps, when a short look-ahead starts near a wall
/// ([`SHORT_LOOK_TICKS`]).
pub const ROOM_S: f64 = 0.3;
/// A look-ahead of at most this many ticks is short: it may end mid-turn, so
/// near a wall (within [`NEAR_WALL_PX`]) its room is checked further, and
/// room counts whatever the brain is doing. Longer look-aheads see the turn
/// through, and a wall further off can wait for the next plan. Of the skill
/// levels, `normal` (300 ms) looks this short.
pub const SHORT_LOOK_TICKS: u32 = 30;
/// How close to a wall, in pixels, a short look-ahead starts "near" it.
pub const NEAR_WALL_PX: i32 = 128;
/// How much less, in damage points, the manoeuvre it is already flying
/// counts: so that it keeps to one of two near-equal ones rather than
/// switching between them every plan and doing neither.
pub const KEEP_COURSE: f64 = 10.0;
/// How much dying counts, in damage points.
pub const DEATH_COST: f64 = 100_000.0;
/// How far from where the goal would end a manoeuvre may end for the same
/// cost as a point of damage, in pixels.
pub const PX_PER_POINT: f64 = 4.0;

/// How far ahead and how widely a bot looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DodgeKnobs {
    /// How far ahead, in milliseconds; 0 is no dodging.
    pub horizon_ms: u32,
    /// How many manoeuvres it tries, the goal included (2 to 16).
    pub candidates: u8,
}

impl Default for DodgeKnobs {
    /// 600 ms and 16 manoeuvres, the most the design's levels use: it costs
    /// well under 1% of a core per bot.
    fn default() -> Self {
        Self {
            horizon_ms: 600,
            candidates: 16,
        }
    }
}

impl DodgeKnobs {
    /// No dodging.
    pub const OFF: Self = Self {
        horizon_ms: 0,
        candidates: 0,
    };

    /// The knob names [`DodgeKnobs::set`] takes.
    pub const NAMES: [&str; 2] = ["dodge_ms", "dodge_candidates"];

    /// Sets `dodge_ms` (0, no dodging, to 2000) or `dodge_candidates` (2 to
    /// 16) from `value`.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let n = value.parse::<u32>().ok();
        match key {
            "dodge_ms" => {
                self.horizon_ms = n
                    .filter(|&v| v <= 2000)
                    .ok_or("dodge_ms must be 0 to 2000")?
            }
            "dodge_candidates" => {
                self.candidates =
                    n.filter(|v| (2..=16).contains(v))
                        .ok_or("dodge_candidates must be 2 to 16")? as u8
            }
            _ => return Err(format!("no dodge knob {key}")),
        }
        Ok(())
    }

    pub fn is_on(&self) -> bool {
        self.horizon_ms > 0 && self.candidates >= 2
    }
}

/// The manoeuvres tried after the goal, in order: the first
/// `candidates - 1` are used. Each sets the movement keys for the whole
/// look-ahead; the goal's fire keys are kept.
const MANOEUVRES: [(bool, bool, bool, bool, bool); 15] = [
    // (forward, backward, left, right, afterburner)
    (false, false, false, false, false), // hold
    (true, false, false, false, false),  // thrust
    (false, true, false, false, false),  // reverse
    (true, false, true, false, false),   // left and thrust
    (true, false, false, true, false),   // right and thrust
    (true, false, false, false, true),   // afterburner
    (false, true, true, false, false),   // left and reverse
    (false, true, false, true, false),   // right and reverse
    (true, false, true, false, true),    // left, afterburner
    (true, false, false, true, true),    // right, afterburner
    (false, false, true, false, false),  // turn left
    (false, false, false, true, false),  // turn right
    (false, true, false, false, true),   // reverse, afterburner
    (true, true, true, false, false),    // brake turning left
    (true, true, false, true, false),    // brake turning right
];

fn with_moves(goal: ShipInput, m: (bool, bool, bool, bool, bool)) -> ShipInput {
    ShipInput {
        forward: m.0,
        backward: m.1,
        left: m.2,
        right: m.3,
        afterburner: m.4,
        ..goal
    }
}

/// What a manoeuvre came to in the look-ahead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outcome {
    pub damage: f64,
    pub died: bool,
    pub walls: u32,
    /// Whether coasting on from the end, for [`ROOM_S`] (twice that near a
    /// wall with a short look-ahead), would hit a wall.
    pub cornered: bool,
    /// What being cornered costs: [`WALL_COST`], or near a wall with a short
    /// look-ahead three quarters, a half or a quarter of it as the hit comes
    /// later. The least of these equals [`KEEP_COURSE`], which near a wall is
    /// not given to a cornered manoeuvre.
    room_cost: f64,
    /// Within 24 pixels of a wall at the end.
    cramped: bool,
    /// Where the ship ended, in pixels.
    pub end: (f64, f64),
}

impl Outcome {
    fn cost(&self, goal_end: (f64, f64)) -> f64 {
        let off = (self.end.0 - goal_end.0).hypot(self.end.1 - goal_end.1);
        self.damage
            + if self.died { DEATH_COST } else { 0.0 }
            + f64::from(self.walls) * WALL_COST
            + self.room_cost
            // One point breaks near ties without outweighing a hit.
            + if self.cramped { 1.0 } else { 0.0 }
            + off / PX_PER_POINT
    }

    /// Whether it avoids damage, death and wall hits, with room ahead if requested.
    fn clean(&self, room: bool) -> bool {
        self.damage == 0.0 && !self.died && self.walls == 0 && !(room && self.cornered)
    }
}

/// One bot's dodging.
#[derive(Debug, Clone)]
pub struct Dodger {
    pub knobs: DodgeKnobs,
    /// How long after a shot is fired the bot may know of it, in ms.
    notice_ms: f64,
    scratch: Option<World>,
    synced_tick: u32,
    /// The movement it flies until the next plan, if not the goal's.
    plan: Option<(bool, bool, bool, bool, bool)>,
    next_plan: u32,
    last_repel: Option<u32>,
    /// Time spent planning, and plans made (for the bench's CPU cost).
    pub spent: Duration,
    pub plans: u32,
    /// Plans that changed course.
    pub dodges: u32,
    /// Bombs held back because they would have hurt the bot.
    pub held_bombs: u32,
}

impl Dodger {
    /// `notice_ms` is how long after a shot is fired the bot may know of it.
    pub fn new(knobs: DodgeKnobs, notice_ms: f64) -> Self {
        Self {
            knobs,
            notice_ms,
            scratch: None,
            synced_tick: 0,
            plan: None,
            next_plan: 0,
            last_repel: None,
            spent: Duration::ZERO,
            plans: 0,
            dodges: 0,
            held_bombs: 0,
        }
    }

    /// Whether its last plan changed course: a shot or a wall is coming.
    pub fn dodging(&self) -> bool {
        self.plan.is_some()
    }

    /// The controls to fly this tick: `goal`, or a manoeuvre that dodges.
    /// `me` is the bot's ship's index in `world`.
    pub fn adjust(&mut self, world: &World, me: usize, goal: ShipInput) -> ShipInput {
        if !world.ships.get(me).is_some_and(|s| s.is_alive()) {
            self.plan = None;
            return goal;
        }
        let input = if self.knobs.is_on() {
            self.dodge(world, me, goal)
        } else {
            self.plan = None;
            goal
        };
        if self.lethal_volley(world, me, input) {
            self.last_repel = Some(world.tick);
            return ShipInput {
                repel: true,
                gun: false,
                bomb: false,
                ..input
            };
        }
        input
    }

    fn lethal_volley(&mut self, world: &World, me: usize, input: ShipInput) -> bool {
        let ship = &world.ships[me];
        let settings = &world.settings;
        if ship.items.repels == 0
            || settings.repel_distance == 0
            || settings.repel_speed == 0
            || world.projectiles.is_empty()
            || !oss_sim::ship::tick_after(world.tick.wrapping_add(1), ship.next_repel_tick)
            || self
                .last_repel
                .is_some_and(|t| world.tick.wrapping_sub(t) < settings.repel_time.max(50))
        {
            return false;
        }
        // Count only noticed enemy fire the repel can reach now. Like
        // the sim, measure reach along each axis.
        let mut base = Snapshot::of(world, me, self.notice_ms);
        let center = ship.pos.pixels();
        base.shots.retain(|p| {
            let pos = p.pos.pixels();
            p.freq != ship.freq
                && p.owner != ship.id
                && matches!(
                    p.kind,
                    oss_sim::ProjectileKind::Bullet | oss_sim::ProjectileKind::Bomb
                )
                && pos.x.abs_diff(center.x) <= settings.repel_distance
                && pos.y.abs_diff(center.y) <= settings.repel_distance
        });
        if base.shots.is_empty() {
            return false;
        }
        // 400 ms is about five tiles at sandbox bullet speed.
        let course = ShipInput {
            gun: false,
            bomb: false,
            toggle_multifire: false,
            ..input
        };
        let outcome = fly(self.scratch(world), &base, course, course, 40);
        outcome.damage * 1000.0 > f64::from(ship.energy)
    }

    pub(crate) fn dodge(&mut self, world: &World, me: usize, goal: ShipInput) -> ShipInput {
        if world.tick.wrapping_sub(self.next_plan) < u32::MAX / 2 {
            let started = Instant::now();
            self.plan = self.choose(world, me, goal);
            self.next_plan = world.tick.wrapping_add(PLAN_TICKS);
            self.spent += started.elapsed();
            self.plans += 1;
            if self.plan.is_some() {
                self.dodges += 1;
            }
        }
        let mut input = match self.plan {
            Some(m) => with_moves(goal, m),
            None => goal,
        };
        if input.bomb && self.bomb_hurts(world, me, input) {
            input.bomb = false;
            self.held_bombs += 1;
        }
        input
    }

    /// Whether a bomb fired now, flying on as `input` does, would hurt the
    /// bot: flown [`BOMB_CHECK_MS`] ahead with and without it.
    fn bomb_hurts(&mut self, world: &World, me: usize, input: ShipInput) -> bool {
        let started = Instant::now();
        let base = Snapshot::of(world, me, self.notice_ms);
        let scratch = self.scratch(world);
        let ticks = BOMB_CHECK_MS / 10;
        let moving = ShipInput {
            gun: false,
            bomb: false,
            ..input
        };
        let with = fly(scratch, &base, input, moving, ticks);
        let without = fly(scratch, &base, moving, moving, ticks);
        self.spent += started.elapsed();
        with.damage > without.damage || (with.died && !without.died)
    }

    /// The look-ahead world, cloned afresh from `world` now and then.
    fn scratch(&mut self, world: &World) -> &mut World {
        let stale = self
            .scratch
            .as_ref()
            .is_none_or(|_| world.tick.wrapping_sub(self.synced_tick) >= RESYNC_TICKS);
        if stale {
            self.scratch = Some(world.clone());
            self.synced_tick = world.tick;
        }
        self.scratch.as_mut().expect("just made")
    }

    /// Plans from now: `None` to fly the goal.
    fn choose(
        &mut self,
        world: &World,
        me: usize,
        goal: ShipInput,
    ) -> Option<(bool, bool, bool, bool, bool)> {
        let base = Snapshot::of(world, me, self.notice_ms);
        // While one of its own bombs is in flight it looks far enough ahead
        // to see where that goes off, in time to keep out of the blast.
        let id = world.ships[me].id;
        let own_bomb = base
            .shots
            .iter()
            .any(|p| p.owner == id && p.kind == oss_sim::ProjectileKind::Bomb);
        let horizon = if own_bomb {
            self.knobs.horizon_ms.max(BOMB_CHECK_MS)
        } else {
            self.knobs.horizon_ms
        };
        let ticks = (horizon / 10).max(1);
        let tries = usize::from(self.knobs.candidates.saturating_sub(1)).min(MANOEUVRES.len());
        let flying = self.plan;
        let scratch = self.scratch(world);
        let goal_input = ShipInput {
            gun: false,
            bomb: false,
            ..goal
        };
        let near = base.short_near_wall(ticks);
        let g = fly(scratch, &base, goal_input, goal_input, ticks);
        // Thrusting straight on (not turning or braking) the brain is steering
        // and sees where it goes, so ending with no room ahead is no reason to
        // dodge, unless it starts or ends close to a wall.
        let straight =
            goal_input.forward && !goal_input.backward && !goal_input.left && !goal_input.right;
        if g.clean(near || !straight || g.cramped) {
            return None;
        }
        let mut best = (g.cost(g.end), None);
        for &m in &MANOEUVRES[..tries] {
            let continuing = flying == Some(m);
            let m = with_moves(goal_input, m);
            let o = fly(scratch, &base, m, m, ticks);
            let keep = continuing && (!near || (o.walls == 0 && !o.cornered));
            let c = o.cost(g.end) - if keep { KEEP_COURSE } else { 0.0 };
            if c < best.0 {
                best = (
                    c,
                    Some((m.forward, m.backward, m.left, m.right, m.afterburner)),
                );
            }
        }
        best.1
    }
}

/// What the look-ahead starts from: the ships, its own shots, and others'
/// shots it may know of.
struct Snapshot {
    near_wall: bool,
    tick: u32,
    ships: Vec<oss_sim::Ship>,
    me: usize,
    shots: Vec<oss_sim::Projectile>,
}

impl Snapshot {
    /// Whether a look-ahead of `ticks` is short and starts near a wall
    /// ([`SHORT_LOOK_TICKS`]): then its room is checked further, room always
    /// counts, and a cornered manoeuvre gets no [`KEEP_COURSE`].
    fn short_near_wall(&self, ticks: u32) -> bool {
        self.near_wall && ticks <= SHORT_LOOK_TICKS
    }

    fn of(world: &World, me: usize, notice_ms: f64) -> Self {
        let ship = &world.ships[me];
        let p = ship.pos.pixels();
        let notice_ticks = (notice_ms / 10.0).ceil() as u32;
        let shots = world
            .projectiles
            .iter()
            .filter(|p| p.owner == ship.id || world.tick.wrapping_sub(p.spawn_tick) >= notice_ticks)
            .cloned()
            .collect();
        Self {
            tick: world.tick,
            near_wall: world.map.box_collides(p.x, p.y, NEAR_WALL_PX),
            ships: world.ships.clone(),
            me,
            shots,
        }
    }
}

/// Flies `first` for one tick and then `then` for the rest of `ticks` from
/// `base`, in `scratch` (a world kept for the purpose: cloning a `World`
/// copies its tile map, a megabyte, so only the ship, the shots and the tick
/// are reset): what came of it.
fn fly(
    scratch: &mut World,
    base: &Snapshot,
    first: ShipInput,
    then: ShipInput,
    ticks: u32,
) -> Outcome {
    scratch.tick = base.tick;
    scratch.ships.clone_from(&base.ships);
    scratch.projectiles.clone_from(&base.shots);
    let id = base.ships[base.me].id;
    let mut inputs = vec![ShipInput::default(); base.ships.len()];
    let mut out = Outcome {
        damage: 0.0,
        died: false,
        walls: 0,
        cornered: false,
        room_cost: 0.0,
        cramped: false,
        end: (0.0, 0.0),
    };
    for k in 0..ticks {
        inputs[base.me] = if k == 0 { first } else { then };
        for e in scratch.step(&inputs) {
            match e {
                Event::ShipHit { ship, damage, .. } if ship == id => {
                    out.damage += f64::from(damage);
                }
                Event::ShipKilled { ship, .. } if ship == id => out.died = true,
                Event::WallBounce { ship, .. } if ship == id => out.walls += 1,
                _ => {}
            }
        }
        if out.died {
            break;
        }
    }
    let ship = &scratch.ships[base.me];
    let (p, v) = (ship.pos.pixels(), ship.vel.to_wire());
    out.end = (f64::from(p.x), f64::from(p.y));
    // The wire's speeds are in pixels per 10 seconds.
    let radius = scratch.settings.ships[usize::from(ship.kind.min(7))].radius_pixels();
    // When every course points at a wall, prefer one that buys time to
    // brake or turn on the next plan; a hit within the look-ahead costs
    // more still. Near a wall the graded costs are less than a plain
    // cornered ending's: there, some room is often all there is.
    let (steps, seconds) = if base.short_near_wall(ticks) {
        (3, 2.0 * ROOM_S)
    } else {
        (1, ROOM_S)
    };
    let step = seconds / f64::from(steps) / 10.0;
    let mut from = out.end;
    for remaining in (1..=steps).rev().take_while(|_| !out.died) {
        let to = (
            from.0 + f64::from(v.x) * step,
            from.1 + f64::from(v.y) * step,
        );
        if !crate::path::flyable(&scratch.map, from, to, radius) {
            out.cornered = true;
            out.room_cost = if steps == 1 {
                WALL_COST
            } else {
                WALL_COST * f64::from(remaining) / 4.0
            };
            break;
        }
        from = to;
    }
    out.cramped = scratch.map.box_collides(p.x, p.y, radius + 24);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_sim::{ArenaSettings, Pos, TileMap, Vel};

    /// Ship 1 at (8000, 8000) holding still; ship 2, an enemy, 300 px above
    /// it, facing down at it. With `wall`, a wall across 10 tiles below ship 1.
    fn world(wall: bool) -> World {
        let mut map = TileMap::empty();
        if wall {
            for x in 480..520 {
                map.set(x, 510, 1);
            }
        }
        let mut w = World::new(map, ArenaSettings::sandbox(), 1);
        w.add_ship(1, 0, 0);
        w.add_ship(2, 0, 1);
        w.ships[0].pos = Pos::from_pixels(8000, 8000);
        w.ships[1].pos = Pos::from_pixels(8000, 7700);
        w.ships[1].rotation = 20_000; // down
        for s in &mut w.ships {
            s.vel = Vel::default();
        }
        w
    }

    /// Ship 2 fires once; then `ticks` more ticks pass with no one moving.
    fn shot_at(w: &mut World, ticks: u32) {
        w.step(&[
            ShipInput::default(),
            ShipInput {
                gun: true,
                ..Default::default()
            },
        ]);
        for _ in 0..ticks {
            w.step(&[]);
        }
        assert!(!w.projectiles.is_empty(), "the shot is on its way");
    }

    fn damage_flying(w: &mut World, dodger: &mut Dodger, goal: ShipInput, ticks: u32) -> u64 {
        let mut taken = 0;
        for _ in 0..ticks {
            let input = dodger.adjust(w, 0, goal);
            for e in w.step(&[input]) {
                if let Event::ShipHit {
                    ship: 1, damage, ..
                } = e
                {
                    taken += u64::from(damage);
                }
            }
        }
        taken
    }

    #[test]
    fn a_shot_coming_straight_at_it_is_dodged() {
        let mut held = world(false);
        shot_at(&mut held, 5);
        let mut dodging = held.clone();
        let mut off = Dodger::new(DodgeKnobs::OFF, 0.0);
        let mut on = Dodger::new(DodgeKnobs::default(), 0.0);
        let still = ShipInput::default();
        assert!(
            damage_flying(&mut held, &mut off, still, 150) > 0,
            "holding still, it is hit"
        );
        assert_eq!(damage_flying(&mut dodging, &mut on, still, 150), 0);
        assert!(on.dodges > 0 && on.plans > 0);
    }

    #[test]
    fn a_shot_too_new_to_have_been_noticed_is_not_dodged() {
        let mut w = world(false);
        shot_at(&mut w, 2);
        // The shot takes 1.5 s to arrive; this bot would notice shots only
        // after 2 s.
        let mut slow = Dodger::new(DodgeKnobs::default(), 2000.0);
        assert!(damage_flying(&mut w, &mut slow, ShipInput::default(), 150) > 0);
        assert_eq!(slow.dodges, 0);
    }

    #[test]
    fn it_keeps_off_a_wall_it_is_flying_at() {
        let fly = |knobs: DodgeKnobs| {
            let mut w = world(true);
            w.ships[0].vel = Vel::new(0, 1500 * 1000); // down, slow enough to stop
            let mut d = Dodger::new(knobs, 0.0);
            let mut walls = 0;
            for _ in 0..150 {
                let input = d.adjust(&w, 0, ShipInput::default());
                for e in w.step(&[input, ShipInput::default()]) {
                    if let Event::WallBounce { ship: 1, .. } = e {
                        walls += 1;
                    }
                }
            }
            walls
        };
        assert!(fly(DodgeKnobs::OFF) > 0, "drifting, it hits the wall");
        assert_eq!(fly(DodgeKnobs::default()), 0);
    }

    /// A bot at `y`, flying down at `speed` px/s towards the wall below
    /// (its top at 8160 px), facing down.
    fn flying_down(y: i32, speed: i32) -> World {
        let mut w = world(true);
        w.ships[0].pos = Pos::from_pixels(8000, y);
        w.ships[0].rotation = 20_000; // down
        w.ships[0].vel = Vel::new(0, speed * 10 * 1000);
        w
    }

    /// Whether, in a 300 ms look-ahead, it changes course from `goal`.
    fn dodges(w: &World, goal: ShipInput) -> bool {
        let knobs = DodgeKnobs {
            horizon_ms: 300,
            candidates: 16,
        };
        let mut d = Dodger::new(knobs, 0.0);
        d.adjust(w, 0, goal);
        d.dodges > 0
    }

    #[test]
    fn thrusting_straight_on_with_no_room_ahead_is_left_to_the_brain() {
        let on = ShipInput {
            forward: true,
            ..Default::default()
        };
        let coasting_turn = ShipInput {
            left: true,
            ..Default::default()
        };
        // Away from the wall: thrusting on, or coasting while it turns, it
        // ends with no room ahead but hits nothing in the look-ahead, and
        // reversing would end in the open.
        let far = flying_down(8020, 230);
        let base = Snapshot::of(&far, 0, 0.0);
        assert!(!base.near_wall);
        let mut scratch = far.clone();
        for goal in [on, coasting_turn] {
            let o = fly(&mut scratch, &base, goal, goal, 30);
            assert!(o.walls == 0 && o.cornered, "{o:?}");
        }
        let back = with_moves(on, (false, true, false, false, false));
        assert!(fly(&mut scratch, &base, back, back, 30).clean(true));
        // Thrusting straight on, the brain is steering: no dodge.
        assert!(!dodges(&far, on));
        // Coasting while it turns, it is not: it changes course.
        assert!(dodges(&far, coasting_turn));
        // Starting near the wall, room counts whatever it is doing.
        let near = flying_down(8040, 120);
        assert!(Snapshot::of(&near, 0, 0.0).near_wall);
        assert!(dodges(&near, on));
    }

    #[test]
    fn a_near_wall_breaks_a_tie_between_safe_dodges() {
        let mut w = world(true);
        let input = ShipInput::default();
        let mut scratch = w.clone();
        let open = fly(&mut scratch, &Snapshot::of(&w, 0, 0.0), input, input, 30);
        w.ships[0].pos = Pos::from_pixels(8000, 8136);
        let close = fly(&mut scratch, &Snapshot::of(&w, 0, 0.0), input, input, 30);
        assert!(open.clean(true) && close.clean(true));
        let goal = (8000.0, 8068.0);
        assert!(open.cost(goal) < close.cost(goal));
    }

    #[test]
    fn a_dodge_that_buys_time_to_brake_beats_an_imminent_hit() {
        let mut w = world(true);
        let mut scratch = w.clone();
        let input = ShipInput::default();
        let mut coast = |y| {
            w.ships[0].pos = Pos::from_pixels(8000, y);
            w.ships[0].vel = Vel::new(0, 2000 * 1000);
            fly(&mut scratch, &Snapshot::of(&w, 0, 0.0), input, input, 30)
        };
        let later = coast(8036);
        let soon = coast(8060);
        let hit = coast(8100);
        assert!(later.cornered && soon.cornered && hit.walls > 0);
        let cost = |o: Outcome| o.cost(o.end);
        assert!(cost(later) < cost(soon) && cost(soon) < cost(hit));
    }

    #[test]
    fn a_course_that_ends_heading_into_a_wall_loses_to_one_that_ends_in_the_open() {
        // Drifting down at 200 px/s, it would reach the wall 146 px below
        // just after its 600 ms look-ahead: no hit within it, but no room.
        let mut w = world(true);
        w.ships[0].vel = Vel::new(0, 2000 * 1000);
        let base = Snapshot::of(&w, 0, 0.0);
        let mut scratch = w.clone();
        let drift = fly(
            &mut scratch,
            &base,
            ShipInput::default(),
            ShipInput::default(),
            60,
        );
        assert_eq!(drift.walls, 0, "no hit within the look-ahead");
        assert!(drift.cornered, "but it ends heading into the wall");
        let mut d = Dodger::new(DodgeKnobs::default(), 0.0);
        let input = d.adjust(&w, 0, ShipInput::default());
        assert_eq!(d.dodges, 1, "it changes course");
        let chosen = fly(&mut scratch, &base, input, input, 60);
        assert!(!chosen.cornered && chosen.walls == 0, "{chosen:?}");
    }

    #[test]
    fn a_bomb_that_would_go_off_on_it_is_held() {
        // The enemy 60 px ahead: a bomb would catch the bot in its blast.
        let mut w = world(false);
        w.ships[0].rotation = 0; // up, at the enemy
        w.ships[0].bombs = 1;
        w.ships[1].pos = Pos::from_pixels(8000, 7940);
        let mut d = Dodger::new(DodgeKnobs::default(), 0.0);
        let bomb = ShipInput {
            bomb: true,
            ..Default::default()
        };
        assert!(!d.adjust(&w, 0, bomb).bomb);
        assert_eq!(d.held_bombs, 1);
        // Far away it may fire.
        w.ships[1].pos = Pos::from_pixels(8000, 7000);
        assert!(
            Dodger::new(DodgeKnobs::default(), 0.0)
                .adjust(&w, 0, bomb)
                .bomb
        );
    }

    #[test]
    fn the_knobs_are_set_by_name() {
        let mut k = DodgeKnobs::default();
        k.set("dodge_ms", "300").unwrap();
        k.set("dodge_candidates", "6").unwrap();
        assert_eq!(
            k,
            DodgeKnobs {
                horizon_ms: 300,
                candidates: 6
            }
        );
        assert!(k.set("dodge_ms", "5000").is_err());
        assert!(k.set("dodge_candidates", "1").is_err());
        assert!(k.set("dodge", "1").is_err());
        k.set("dodge_ms", "0").unwrap();
        assert!(!k.is_on());
        // Off, it passes the goal through.
        let w = world(false);
        let goal = ShipInput {
            forward: true,
            ..Default::default()
        };
        assert_eq!(Dodger::new(k, 0.0).adjust(&w, 0, goal), goal);
    }

    #[test]
    fn items_repel_a_lethal_bomb_once() {
        let mut w = world(false);
        w.ships[1].pos = Pos::from_pixels(8000, 7930);
        w.step(&[
            ShipInput::default(),
            ShipInput {
                bomb: true,
                ..Default::default()
            },
        ]);
        assert!(!w.projectiles.is_empty());
        w.ships[0].items.repels = 0;
        w.ships[0].energy = 50_000;
        let mut d = Dodger::new(DodgeKnobs::default(), 0.0);
        let still = ShipInput::default();
        assert!(!d.adjust(&w, 0, still).repel);
        w.ships[0].items.repels = 2;
        let input = d.adjust(&w, 0, still);
        assert!(input.repel);
        let mut same = w.clone();
        same.tick += 60;
        assert!(!d.adjust(&same, 0, still).repel);
        assert!(
            w.step(&[input])
                .iter()
                .any(|e| matches!(e, Event::Repelled { ship: 1, .. }))
        );
        assert_eq!(w.ships[0].items.repels, 1);
    }

    #[test]
    fn items_ignore_one_bullet_but_sum_the_volley() {
        let mut w = world(false);
        w.ships[1].pos = Pos::from_pixels(8000, 7940);
        w.settings.exact_damage = true;
        w.ships[1].guns = 1;
        shot_at(&mut w, 0);
        w.ships[0].items.repels = 1;
        w.ships[0].energy = (w.settings.bullet_damage_level * 1000) as i32;
        let mut d = Dodger::new(DodgeKnobs::default(), 0.0);
        assert!(!d.adjust(&w, 0, ShipInput::default()).repel);
        let mut second = w.projectiles[0].clone();
        second.id += 1;
        w.projectiles.push(second);
        assert!(d.adjust(&w, 0, ShipInput::default()).repel);
    }
}
