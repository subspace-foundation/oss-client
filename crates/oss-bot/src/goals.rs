//! What a brain is out to do, chosen a few times a second: the design's
//! goals, scored by utility.
//!
//! Every [`CHOOSE_TICKS`] the brain scores each goal from what it believes
//! (its own energy, the enemies it sees and their estimated energy, whether
//! a shot is coming) and takes the best, with a little [`HYSTERESIS`] for the
//! goal it has, so that it does not flap between two:
//!
//! | Goal | Scores high when |
//! |---|---|
//! | Engage *target* | an enemy is in view, its energy is above the reserve, and the target is weak or alone |
//! | Evade | a shot will reach it within the dodge horizon ([`crate::dodge`]) and it has no target to aim at |
//! | Retreat and recharge | its energy is under the reserve, it is outnumbered near it, or its target has clearly more energy than it |
//! | Reposition | its target is out of line of sight |
//! | Behaviour | what the bot was added to do: chase's roam, guard's region |
//!
//! The target is the enemy with the best mix of nearness, low estimated
//! energy, being alone, and threat (it fired lately, near the bot).

use oss_sim::TileMap;

use crate::behave::{Me, Other};

/// How often goals are chosen, in ticks of 10 ms.
pub const CHOOSE_TICKS: u32 = 10;
/// What the goal it has gains, against flapping.
pub const HYSTERESIS: f64 = 0.15;
/// What the target it has gains: little, so that it turns to a nearer enemy
/// soon enough.
pub const TARGET_HYSTERESIS: f64 = 0.05;
/// Under this share of its maximum, it retreats from a target with clearly
/// more energy than it…
pub const BEHIND_SHARE: f64 = 0.5;
/// …more by this share of its maximum, at the least.
pub const BEHIND_MARGIN: f64 = 0.12;
/// Retreating, it recharges to its reserve plus this share of its maximum
/// before it fights again.
pub const RECOVER: f64 = 0.35;
/// Enemies this near count for being outnumbered, and for a target not
/// being alone (pixels).
pub const CROWD_PX: f64 = 600.0;
/// A target that fired this lately, this near, is a threat (ms, pixels).
pub const THREAT_MS: f64 = 1500.0;
pub const THREAT_PX: f64 = 900.0;
/// Nearness counts down to nothing at this distance (pixels).
pub const NEAR_PX: f64 = 1200.0;

/// What the brain is out to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Goal {
    /// What the bot was added to do.
    #[default]
    Behaviour,
    /// Fight the enemy with this pid.
    Engage(i16),
    /// Keep its aim on the target while the dodger moves it.
    Evade,
    /// Get away from the enemies and recharge.
    Retreat,
    /// Fly to where it can see the enemy with this pid.
    Reposition(i16),
}

impl Goal {
    /// Its name, for reports.
    pub fn name(self) -> &'static str {
        match self {
            Goal::Behaviour => "behaviour",
            Goal::Engage(_) => "engage",
            Goal::Evade => "evade",
            Goal::Retreat => "retreat",
            Goal::Reposition(_) => "reposition",
        }
    }
}

/// What the goals are scored from.
pub struct Situation<'a> {
    pub me: &'a Me,
    /// The enemies it may engage (for `--guard`, those in its region).
    pub targets: &'a [Other],
    /// Every enemy it sees.
    pub enemies: &'a [Other],
    /// Its teammates it sees.
    pub friends: &'a [Other],
    /// The energy it keeps back, as a share of its maximum.
    pub reserve: f64,
    /// The damage of its best single shot, in points.
    pub shot_damage: f64,
    /// A shot is coming at it.
    pub threat: bool,
    /// The map, for line of sight.
    pub map: Option<&'a TileMap>,
    /// How far it would fly to each target round the walls, by pid
    /// ([`crate::path::PathGrid::lengths`]); `None` for one it can't reach.
    /// A target not listed is as far as in a straight line.
    pub reach: &'a [(i16, Option<f64>)],
}

impl Situation<'_> {
    fn energy_share(&self) -> f64 {
        if self.me.max_energy > 0.0 {
            self.me.energy / self.me.max_energy
        } else {
            1.0
        }
    }

    fn distance(&self, o: &Other) -> f64 {
        (o.x - self.me.x).hypot(o.y - self.me.y)
    }

    /// Whether the target could be finished with two shots, by its energy
    /// at most.
    fn finishable(&self, o: &Other) -> bool {
        o.energy
            .is_some_and(|e| self.shot_damage > 0.0 && e.points + e.band <= 2.0 * self.shot_damage)
    }

    /// Whether no other enemy is near `o`.
    fn alone(&self, o: &Other) -> bool {
        !self
            .enemies
            .iter()
            .any(|e| e.pid != o.pid && (e.x - o.x).hypot(e.y - o.y) < CROWD_PX)
    }

    /// Enemies near it, less teammates near it.
    fn outnumbered_by(&self) -> i32 {
        let near = |o: &&Other| self.distance(o) < CROWD_PX;
        self.enemies.iter().filter(near).count() as i32
            - self.friends.iter().filter(near).count() as i32
    }

    /// Whether it can see `o` past the walls.
    pub fn sees(&self, o: &Other) -> bool {
        self.map
            .is_none_or(|m| clear(m, (self.me.x, self.me.y), (o.x, o.y)))
    }

    /// How far it would fly to `o`: round the walls, when it knows.
    fn flying_distance(&self, o: &Other) -> f64 {
        match self.reach.iter().find(|(pid, _)| *pid == o.pid) {
            Some((_, Some(d))) => d.max(self.distance(o)),
            Some((_, None)) => f64::INFINITY,
            None => self.distance(o),
        }
    }

    /// How good a target `o` is. Nearer is better, by how far it would fly
    /// there: someone close behind a wall is further than they look.
    fn target_score(&self, o: &Other) -> f64 {
        let near = 1.0 - (self.flying_distance(o) / NEAR_PX).min(1.0);
        // An unknown energy counts as middling.
        let low = o
            .energy
            .filter(|e| e.max > 0.0)
            .map_or(0.5, |e| 1.0 - (e.points / e.max).clamp(0.0, 1.0));
        let alone = if self.alone(o) { 1.0 } else { 0.0 };
        let threat =
            if o.fired_ms_ago.is_some_and(|ms| ms < THREAT_MS) && self.distance(o) < THREAT_PX {
                1.0
            } else {
                0.0
            };
        near + 0.3 * low + 0.1 * alone + 0.2 * threat
    }

    /// The enemy to fight: the best target, the one it has by a margin.
    pub fn target(&self, current: Option<i16>) -> Option<&Other> {
        self.targets
            .iter()
            .map(|o| {
                let keep = if Some(o.pid) == current {
                    TARGET_HYSTERESIS
                } else {
                    0.0
                };
                (self.target_score(o) + keep, o)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, o)| o)
    }

    /// The goal to have now, given the one it has.
    pub fn choose(&self, current: Goal) -> Goal {
        let share = self.energy_share();
        let current_target = match current {
            Goal::Engage(p) | Goal::Reposition(p) => Some(p),
            _ => None,
        };
        let target = self.target(current_target);
        let mut options: Vec<(Goal, f64)> = vec![(Goal::Behaviour, 0.3)];
        if let Some(t) = target {
            let finish = self.finishable(t);
            let low = t
                .energy
                .filter(|e| e.max > 0.0)
                .map_or(0.5, |e| 1.0 - (e.points / e.max).clamp(0.0, 1.0));
            let mut engage = if share > self.reserve { 1.0 } else { 0.25 };
            engage += 0.3 * low + if self.alone(t) { 0.2 } else { 0.0 };
            if finish {
                engage = engage.max(1.6);
            }
            if self.sees(t) {
                options.push((Goal::Engage(t.pid), engage));
            } else {
                options.push((Goal::Engage(t.pid), engage * 0.5));
                if share > self.reserve {
                    options.push((Goal::Reposition(t.pid), 0.9));
                }
            }
        }
        // With a target, it fights on and the dodger dodges; with none to aim
        // at, it holds its course and lets the dodger move it.
        if self.threat {
            options.push((Goal::Evade, 0.5));
        }
        let mut retreat = f64::NEG_INFINITY;
        if !self.enemies.is_empty() {
            if share < self.reserve {
                retreat = 1.2 + (self.reserve - share);
            } else if self.outnumbered_by() >= 2 {
                retreat = 1.1;
            } else if share < BEHIND_SHARE
                && target.and_then(|t| t.energy).is_some_and(|e| {
                    e.points - e.band > self.me.energy + BEHIND_MARGIN * self.me.max_energy
                })
            {
                // Behind on energy: it backs off to recharge.
                retreat = 1.45;
            }
            // Once retreating, it recharges before it fights again.
            if current == Goal::Retreat && share < (self.reserve + RECOVER).min(0.95) {
                retreat = retreat.max(1.4);
            }
        }
        options.push((Goal::Retreat, retreat));
        options
            .into_iter()
            .map(|(g, v)| {
                let keep = if same_kind(g, current) {
                    HYSTERESIS
                } else {
                    0.0
                };
                (g, v + keep)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(Goal::Behaviour, |(g, _)| g)
    }
}

fn same_kind(a: Goal, b: Goal) -> bool {
    std::mem::discriminant(&a) == std::mem::discriminant(&b)
}

/// A ship's half-size against walls, in pixels.
pub const SHIP_RADIUS: i32 = 14;
/// How far ahead a retreat looks for room, in pixels.
pub const RETREAT_PX: f64 = 400.0;

/// Where to retreat to: away from the enemies near it (all it sees, if none
/// is near), the way with the most room.
pub fn retreat_point(me: &Me, enemies: &[Other], map: Option<&TileMap>) -> (f64, f64) {
    let near: Vec<&Other> = enemies
        .iter()
        .filter(|o| (o.x - me.x).hypot(o.y - me.y) < NEAR_PX)
        .collect();
    let from: Vec<&Other> = if near.is_empty() {
        enemies.iter().collect()
    } else {
        near
    };
    let n = from.len().max(1) as f64;
    let (cx, cy) = from
        .iter()
        .fold((0.0, 0.0), |(x, y), o| (x + o.x / n, y + o.y / n));
    let (ax, ay) = (me.x - cx, me.y - cy);
    let len = ax.hypot(ay);
    let away = if len > 1.0 {
        (ax / len, ay / len)
    } else {
        (0.0, -1.0)
    };
    let (dir, reach) = (0..16)
        .map(|k| {
            let a = f64::from(k) * std::f64::consts::TAU / 16.0;
            let d = (a.sin(), -a.cos());
            let reach = map.map_or(RETREAT_PX, |m| {
                room(m, (me.x, me.y), d, SHIP_RADIUS, RETREAT_PX)
            });
            let score = d.0 * away.0 + d.1 * away.1 + reach / RETREAT_PX;
            (score, d, reach)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, d, r)| (d, r))
        .expect("16 ways");
    let go = reach.max(48.0);
    (me.x + dir.0 * go, me.y + dir.1 * go)
}

/// Somewhere near `t` that can see it and that the bot can fly to
/// straight, nearest the bot first; `None` if there is none.
pub fn sight_spot(me: &Me, t: &Other, map: &TileMap) -> Option<(f64, f64)> {
    [300.0, 450.0, 600.0]
        .iter()
        .flat_map(|r| {
            (0..16).map(move |k| {
                let a = f64::from(k) * std::f64::consts::TAU / 16.0;
                (t.x + r * a.sin(), t.y - r * a.cos())
            })
        })
        .filter(|&(x, y)| {
            !map.box_collides(x as i32, y as i32, SHIP_RADIUS) && clear(map, (x, y), (t.x, t.y))
        })
        .map(|p| {
            let far = (p.0 - me.x).hypot(p.1 - me.y);
            // One it cannot fly to straight counts as much further.
            let cost = if clear(map, (me.x, me.y), p) {
                far
            } else {
                far + 4000.0
            };
            (cost, p)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p)| p)
}

/// Whether the straight line from `a` to `b` (pixels) crosses no wall.
pub fn clear(map: &TileMap, a: (f64, f64), b: (f64, f64)) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let steps = (dx.hypot(dy) / 8.0).ceil().max(1.0) as i32;
    (0..=steps).all(|k| {
        let f = f64::from(k) / f64::from(steps);
        let (x, y) = (a.0 + dx * f, a.1 + dy * f);
        !map.is_solid((x / 16.0).floor() as i32, (y / 16.0).floor() as i32)
    })
}

/// How far from `from` it may fly along `(ux, uy)` (a unit vector) before a
/// ship of `radius` meets a wall, up to `most` pixels.
pub fn room(map: &TileMap, from: (f64, f64), (ux, uy): (f64, f64), radius: i32, most: f64) -> f64 {
    let mut d = 0.0;
    while d < most {
        let (x, y) = (from.0 + ux * (d + 8.0), from.1 + uy * (d + 8.0));
        if map.box_collides(x as i32, y as i32, radius) {
            break;
        }
        d += 8.0;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::behave::EnemyEnergy;

    fn me(energy: f64) -> Me {
        Me {
            x: 8000.0,
            y: 8000.0,
            vx: 0.0,
            vy: 0.0,
            heading: 0.0,
            freq: 0,
            energy,
            max_energy: 1000.0,
            top_speed: 0.0,
            burner_speed: 0.0,
            thrust: 0.0,
            radius: 14,
            multifire: None,
        }
    }

    fn enemy(pid: i16, x: f64, y: f64, energy: Option<f64>) -> Other {
        Other {
            pid,
            freq: 1,
            x,
            y,
            energy: energy.map(|points| EnemyEnergy {
                points,
                band: 0.0,
                max: 1000.0,
            }),
            ..Default::default()
        }
    }

    fn situation<'a>(me: &'a Me, enemies: &'a [Other], map: Option<&'a TileMap>) -> Situation<'a> {
        Situation {
            me,
            targets: enemies,
            enemies,
            friends: &[],
            reserve: 0.3,
            shot_damage: 200.0,
            threat: false,
            map,
            reach: &[],
        }
    }

    #[test]
    fn with_energy_it_engages_and_under_its_reserve_it_retreats() {
        let enemies = [enemy(2, 8400.0, 8000.0, Some(900.0))];
        let full = me(900.0);
        assert_eq!(
            situation(&full, &enemies, None).choose(Goal::Behaviour),
            Goal::Engage(2)
        );
        let low = me(200.0);
        assert_eq!(
            situation(&low, &enemies, None).choose(Goal::Engage(2)),
            Goal::Retreat
        );
        // With no one about, it does what it was added to do.
        assert_eq!(
            situation(&low, &[], None).choose(Goal::Retreat),
            Goal::Behaviour
        );
    }

    #[test]
    fn retreating_it_recharges_before_it_fights_again() {
        let enemies = [enemy(2, 8400.0, 8000.0, Some(500.0))];
        // Over the reserve, but not by enough.
        let some = me(450.0);
        assert_eq!(
            situation(&some, &enemies, None).choose(Goal::Retreat),
            Goal::Retreat
        );
        assert_eq!(
            situation(&some, &enemies, None).choose(Goal::Behaviour),
            Goal::Engage(2)
        );
        let recharged = me(700.0);
        assert_eq!(
            situation(&recharged, &enemies, None).choose(Goal::Retreat),
            Goal::Engage(2)
        );
    }

    #[test]
    fn behind_on_energy_it_backs_off() {
        let strong = [enemy(2, 8400.0, 8000.0, Some(900.0))];
        let weak = [enemy(2, 8400.0, 8000.0, Some(400.0))];
        let some = me(450.0);
        assert_eq!(
            situation(&some, &strong, None).choose(Goal::Engage(2)),
            Goal::Retreat
        );
        assert_eq!(
            situation(&some, &weak, None).choose(Goal::Engage(2)),
            Goal::Engage(2)
        );
    }

    #[test]
    fn a_target_it_can_finish_is_engaged_even_low() {
        let enemies = [enemy(2, 8400.0, 8000.0, Some(150.0))];
        let low = me(200.0);
        assert_eq!(
            situation(&low, &enemies, None).choose(Goal::Retreat),
            Goal::Engage(2)
        );
    }

    #[test]
    fn outnumbered_it_retreats() {
        let enemies = [
            enemy(2, 8300.0, 8000.0, Some(1000.0)),
            enemy(3, 8000.0, 8300.0, Some(1000.0)),
        ];
        let full = me(1000.0);
        assert_eq!(
            situation(&full, &enemies, None).choose(Goal::Behaviour),
            Goal::Retreat
        );
    }

    #[test]
    fn the_target_is_the_weak_and_the_alone_over_the_near() {
        let m = me(1000.0);
        let near_full = enemy(2, 8300.0, 8000.0, Some(1000.0));
        let far_weak = enemy(3, 8500.0, 8000.0, Some(100.0));
        let pair = [near_full, far_weak];
        assert_eq!(
            situation(&m, &pair, None).target(None).map(|o| o.pid),
            Some(3)
        );
        // A threat close by counts too.
        let shooting = Other {
            fired_ms_ago: Some(200.0),
            ..near_full
        };
        let pair = [shooting, far_weak];
        assert_eq!(
            situation(&m, &pair, None).target(None).map(|o| o.pid),
            Some(2)
        );
    }

    #[test]
    fn the_nearer_target_is_the_one_nearer_to_fly_to() {
        let m = me(1000.0);
        // Alike but for where they are: 300 px straight, and 600 px.
        let close = enemy(2, 8300.0, 8000.0, Some(1000.0));
        let open = enemy(3, 7400.0, 8000.0, Some(1000.0));
        let pair = [close, open];
        let straight = situation(&m, &pair, None);
        assert_eq!(straight.target(None).map(|o| o.pid), Some(2));
        // Behind a wall, the close one is 1100 px of flying away.
        let reach = [(2, Some(1100.0)), (3, Some(600.0))];
        let walled = Situation {
            reach: &reach,
            ..situation(&m, &pair, None)
        };
        assert_eq!(walled.target(None).map(|o| o.pid), Some(3));
        // One it can't reach at all is no target while another is.
        let reach = [(2, None), (3, Some(600.0))];
        let sealed = Situation {
            reach: &reach,
            ..situation(&m, &pair, None)
        };
        assert_eq!(sealed.target(None).map(|o| o.pid), Some(3));
    }

    #[test]
    fn a_coming_shot_is_evaded_and_a_hidden_target_is_sought() {
        let enemies = [enemy(2, 8400.0, 8000.0, Some(900.0))];
        let full = me(900.0);
        let mut s = situation(&full, &enemies, None);
        s.threat = true;
        // With a target, it fights on (the dodger dodges)...
        assert_eq!(s.choose(Goal::Engage(2)), Goal::Engage(2));
        // ...and with none, it evades.
        let mut s = situation(&full, &[], None);
        s.threat = true;
        assert_eq!(s.choose(Goal::Behaviour), Goal::Evade);
        // A wall between: it goes where it can see the target.
        let mut map = TileMap::empty();
        for y in 490..510 {
            map.set(512, y, 1);
        }
        let s = situation(&full, &enemies, Some(&map));
        assert!(!s.sees(&enemies[0]));
        assert_eq!(s.choose(Goal::Engage(2)), Goal::Reposition(2));
    }

    #[test]
    fn walls_block_sight_and_room() {
        let mut map = TileMap::empty();
        map.set(505, 500, 1);
        assert!(!clear(&map, (8000.0, 8008.0), (8200.0, 8008.0)));
        assert!(clear(&map, (8000.0, 7900.0), (8200.0, 7900.0)));
        let r = room(&map, (8000.0, 8008.0), (1.0, 0.0), 14, 400.0);
        assert!(r < 80.0, "{r}");
        assert_eq!(room(&map, (8000.0, 7700.0), (1.0, 0.0), 14, 400.0), 400.0);
    }
}
