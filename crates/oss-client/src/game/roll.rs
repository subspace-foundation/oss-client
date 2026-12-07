//! Ship roll (spec page `ship-visual`, "Choosing the roll frame"): a ship
//! that thrusts with its nose turned across its travel is drawn banked, from
//! its roll image (a stock `<ship>roll.bm2`, or a pack sheet's `roll_asset`).
//!
//! Drawing only: nothing here touches the simulation, collisions or anything
//! sent.

use std::collections::HashMap;

use oss_sim::fixed::{DIRECTION_HEADINGS, VEL_SCALE, Vel};
use oss_sim::ship::Ship;

/// The most roll, in steps of 9 degrees either way: 45 degrees.
pub const MAX_STEP: i8 = 5;

/// Ticks (of 10 ms) between one roll step and the next: a full roll of 45
/// degrees takes 200 ms.
pub const TICKS_PER_STEP: u8 = 4;

/// Below this speed (100 pixels per 10 seconds) a ship is drawn level: its
/// direction of travel means little.
const MIN_SPEED: f64 = 100.0 * VEL_SCALE as f64;

/// The roll step a ship heads for: `round(5 × sin φ)`, where `φ` is the angle
/// clockwise on screen from its velocity to its heading, while it thrusts
/// (forward or in reverse); 0 otherwise. Positive rolls right (right wing
/// down).
pub fn target_step(vel: Vel, direction: u8, thrusting: bool) -> i8 {
    let (vx, vy) = (f64::from(vel.x), f64::from(vel.y));
    let speed = vx.hypot(vy);
    if !thrusting || speed < MIN_SPEED {
        return 0;
    }
    let h = DIRECTION_HEADINGS[direction as usize % 40];
    let (hx, hy) = (f64::from(h.x), f64::from(h.y));
    let len = hx.hypot(hy);
    if len == 0.0 {
        return 0;
    }
    // y grows down the screen, so this cross product is positive when the
    // heading is clockwise of the velocity.
    let sin = (vx * hy - vy * hx) / (speed * len);
    (f64::from(MAX_STEP) * sin)
        .round()
        .clamp(-f64::from(MAX_STEP), f64::from(MAX_STEP)) as i8
}

/// The block of a roll image that holds roll step `step`: blocks run left 45
/// (0) to left 9 (4), then right 9 (5) to right 45 (9). `None` for level
/// (the main sheet) or a step out of range.
pub fn block(step: i8) -> Option<u32> {
    match step {
        -5..=-1 => Some((step + 5) as u32),
        1..=5 => Some((step + 4) as u32),
        _ => None,
    }
}

/// One ship's drawn roll, eased towards its target one step every
/// [`TICKS_PER_STEP`] ticks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Roll {
    /// The roll step drawn now, -5 to 5.
    pub step: i8,
    /// Ticks spent heading for a target this roll hasn't reached.
    ticks: u8,
    /// Other players: the velocity on the last tick, and the tick of the
    /// position report it came from.
    last_vel: Vel,
    last_report: Option<u32>,
    /// Other players: whether the last report showed thrust.
    thrust_guess: bool,
}

impl Roll {
    /// One tick towards `target`.
    pub fn ease(&mut self, target: i8) {
        if self.step == target {
            self.ticks = 0;
            return;
        }
        self.ticks += 1;
        if self.ticks >= TICKS_PER_STEP {
            self.ticks = 0;
            self.step += (target - self.step).signum();
        }
    }

    /// Whether `ship` is thrusting. The local simulation knows for ships it
    /// steers; for other players the position packets don't say, so a report
    /// whose velocity changed along the ship's heading counts as thrust, until
    /// the next report.
    fn thrusting(&mut self, ship: &Ship) -> bool {
        if !ship.remote {
            return ship.thrusting != 0;
        }
        if ship.last_report_tick != self.last_report {
            self.last_report = ship.last_report_tick;
            let h = DIRECTION_HEADINGS[ship.direction() as usize % 40];
            let dvx = i64::from(ship.vel.x) - i64::from(self.last_vel.x);
            let dvy = i64::from(ship.vel.y) - i64::from(self.last_vel.y);
            let along =
                (dvx * i64::from(h.x) + dvy * i64::from(h.y)) / i64::from(oss_sim::fixed::UNIT_ONE);
            self.thrust_guess = along.abs() >= i64::from(VEL_SCALE);
        }
        self.thrust_guess
    }
}

/// Every ship's roll, by player id.
#[derive(Debug, Clone, Default)]
pub struct Rolls(HashMap<u16, Roll>);

impl Rolls {
    /// One tick for every ship: dead ships go level at once, ships that left
    /// are forgotten.
    pub fn tick(&mut self, ships: &[Ship]) {
        self.0.retain(|id, _| ships.iter().any(|s| s.id == *id));
        for ship in ships {
            let roll = self.0.entry(ship.id).or_default();
            if !ship.is_alive() {
                *roll = Roll::default();
                continue;
            }
            let thrusting = roll.thrusting(ship);
            roll.ease(target_step(ship.vel, ship.direction(), thrusting));
            roll.last_vel = ship.vel;
        }
    }

    /// The roll step to draw player `id`'s ship with.
    pub fn step(&self, id: u16) -> i8 {
        self.0.get(&id).map_or(0, |r| r.step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A velocity of `speed` pixels per 10 seconds towards heading `dir`.
    fn vel(dir: u8, speed: i64) -> Vel {
        let h = DIRECTION_HEADINGS[dir as usize];
        let one = i64::from(oss_sim::fixed::UNIT_ONE);
        Vel::new(
            (i64::from(h.x) * speed * i64::from(VEL_SCALE) / one) as i32,
            (i64::from(h.y) * speed * i64::from(VEL_SCALE) / one) as i32,
        )
    }

    /// Travelling up (heading 0) at a good speed: the spec page's examples.
    #[test]
    fn target_follows_the_nose_off_travel() {
        let up = vel(0, 2000);
        assert_eq!(target_step(up, 10, true), 5, "nose right: right 45");
        assert_eq!(target_step(up, 4, true), 3, "36 degrees right: right 27");
        assert_eq!(target_step(up, 30, true), -5, "nose left: left 45");
        assert_eq!(target_step(up, 36, true), -3, "36 degrees left");
        assert_eq!(target_step(up, 0, true), 0, "nose first: level");
        assert_eq!(target_step(up, 20, true), 0, "tail first: level");
        assert_eq!(target_step(up, 1, true), 1, "9 degrees: 0.78 rounds to 1");
        // Past square the roll comes back down.
        assert_eq!(target_step(up, 14, true), 4, "126 degrees: 4.05");
    }

    #[test]
    fn target_turns_with_the_travel() {
        // Travelling right (heading 10): a nose pointing down (20) is 90
        // degrees clockwise of it.
        assert_eq!(target_step(vel(10, 2000), 20, true), 5);
        assert_eq!(target_step(vel(10, 2000), 0, true), -5);
        // The same angle off at another heading gives the same roll.
        for t in 0..40u8 {
            assert_eq!(target_step(vel(t, 1500), (t + 10) % 40, true), 5, "{t}");
            assert_eq!(target_step(vel(t, 1500), (t + 30) % 40, true), -5, "{t}");
        }
    }

    #[test]
    fn no_thrust_or_slow_ships_stay_level() {
        assert_eq!(target_step(vel(0, 2000), 10, false), 0);
        assert_eq!(target_step(vel(0, 99), 10, true), 0, "under 100 px/10s");
        assert_eq!(target_step(vel(0, 101), 10, true), 5);
        assert_eq!(target_step(Vel::default(), 10, true), 0);
    }

    #[test]
    fn blocks_run_left_45_to_right_45() {
        assert_eq!(block(-5), Some(0));
        assert_eq!(block(-1), Some(4));
        assert_eq!(block(1), Some(5));
        assert_eq!(block(5), Some(9));
        assert_eq!(block(0), None);
        assert_eq!(block(6), None);
        assert_eq!(block(-6), None);
    }

    #[test]
    fn roll_eases_one_step_per_40_ms() {
        let mut r = Roll::default();
        let mut steps = Vec::new();
        for _ in 0..24 {
            r.ease(5);
            steps.push(r.step);
        }
        // A step every 4 ticks: full roll after 20 ticks (200 ms).
        assert_eq!(&steps[..8], &[0, 0, 0, 1, 1, 1, 1, 2]);
        assert_eq!(steps[19], 5);
        assert_eq!(steps[23], 5);
        // And back to level the same way.
        for _ in 0..19 {
            r.ease(0);
        }
        assert_eq!(r.step, 1);
        r.ease(0);
        assert_eq!(r.step, 0);
        // Straight across from right to left passes through level.
        let mut r = Roll {
            step: 2,
            ..Default::default()
        };
        let mut seen = Vec::new();
        for _ in 0..16 {
            r.ease(-2);
            seen.push(r.step);
        }
        assert_eq!(seen[3], 1);
        assert_eq!(seen[7], 0);
        assert_eq!(seen[15], -2);
    }

    fn ship(id: u16, remote: bool) -> Ship {
        let settings = oss_sim::settings::ArenaSettings::default();
        let mut s = Ship::new(id, 0, 0, &settings.ships[0]);
        s.remote = remote;
        s
    }

    #[test]
    fn our_ship_rolls_while_it_thrusts_across_its_travel() {
        let mut rolls = Rolls::default();
        let mut me = ship(1, false);
        me.vel = vel(0, 2000);
        me.rotation = 10_000; // nose right
        me.thrusting = 1;
        for _ in 0..20 {
            rolls.tick(std::slice::from_ref(&me));
        }
        assert_eq!(rolls.step(1), 5);
        me.thrusting = -1;
        rolls.tick(std::slice::from_ref(&me));
        assert_eq!(rolls.step(1), 5, "reverse thrust rolls the same way");
        me.thrusting = 0;
        for _ in 0..20 {
            rolls.tick(std::slice::from_ref(&me));
        }
        assert_eq!(rolls.step(1), 0, "level again once the thrust stops");
        assert_eq!(rolls.step(2), 0, "unknown player: level");
    }

    #[test]
    fn other_players_roll_when_a_report_shows_thrust() {
        let mut rolls = Rolls::default();
        let mut other = ship(2, true);
        other.rotation = 10_000; // nose right
        other.vel = vel(0, 2000);
        other.last_report_tick = Some(100);
        rolls.tick(std::slice::from_ref(&other));
        // The next report: the velocity gained along the nose.
        other.vel.x += 50 * VEL_SCALE;
        other.last_report_tick = Some(110);
        for _ in 0..20 {
            rolls.tick(std::slice::from_ref(&other));
        }
        assert_eq!(rolls.step(2), 5, "held until the next report");
        // A report with no change along the nose: coasting, so level.
        other.last_report_tick = Some(130);
        for _ in 0..20 {
            rolls.tick(std::slice::from_ref(&other));
        }
        assert_eq!(rolls.step(2), 0);
    }

    #[test]
    fn dead_ships_go_level_and_leavers_are_forgotten() {
        let mut rolls = Rolls::default();
        let mut me = ship(1, false);
        me.vel = vel(0, 2000);
        me.rotation = 10_000;
        me.thrusting = 1;
        for _ in 0..20 {
            rolls.tick(std::slice::from_ref(&me));
        }
        assert_eq!(rolls.step(1), 5);
        me.state = oss_sim::ship::ShipState::Dead { respawn_tick: 0 };
        rolls.tick(std::slice::from_ref(&me));
        assert_eq!(rolls.step(1), 0);
        rolls.tick(&[]);
        assert!(rolls.0.is_empty());
    }
}
