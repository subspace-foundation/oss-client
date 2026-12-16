//! What a flying bot does with its ship, besides the random walk and the scripted manoeuvres:
//! `--chase` the nearest enemy, `--patrol` a loop of waypoints, or `--guard` a named region of
//! the map (bots 0.2.0, which oss-server's `bots` module launches).
//!
//! A [`Brain`] turns what the bot knows each tick (its own ship, and the other players it has
//! positions for) into the keys a player would press. It only chooses inputs: the ship still
//! flies by the arena's settings in the simulation, as any player's does. Its arithmetic is
//! floating point, which is fine here, since nothing has to match the server: the zone sees
//! only the positions that come of it.

use std::sync::Arc;

use crate::aim::{Aim, AimKnobs, Arms, fire};
use crate::goals::{CHOOSE_TICKS, Goal, SHIP_RADIUS, Situation, retreat_point, sight_spot};
use crate::path::{CELL_PX, PathGrid, crosses_safe, flyable, next_visible};
use crate::safety::{exit, hold_fire, safe_at};
use oss_formats::RegionBitmap;
use oss_sim::{ShipInput, TileMap};

/// The most waypoints `--patrol` takes.
pub const MAX_WAYPOINTS: usize = 64;
/// How near a waypoint counts as reaching it, in pixels.
pub const WAYPOINT_REACHED: f64 = 64.0;
/// Closer than this to its target, a chasing bot stops thrusting, so it does not ram it.
pub const CHASE_CLOSE: f64 = 160.0;
/// The bot fires when its target is nearer than this and in front of it.
pub const FIRE_RANGE: f64 = 640.0;
/// Within this of the heading it wants (in turns), the bot stops turning. A ship turns in
/// steps of 1/40 of a turn, so a finer tolerance would only make it waver.
pub const AIMED: f64 = 1.0 / 40.0;
/// It thrusts only when facing within this of where it wants to go (in turns).
pub const THRUST_ARC: f64 = 1.0 / 8.0;
/// Slower than this (pixels per second), a guarding bot at rest in its region stops braking.
pub const AT_REST: f64 = 40.0;
/// The fastest a bot means to fly, in pixels per second (the ship's own top speed may be lower).
pub const CRUISE: f64 = 400.0;
/// Nearing where it is going, a bot means to fly this many pixels per second for each pixel
/// left, so it slows down and stops there.
pub const ARRIVE_RATE: f64 = 1.0;
/// Within this of the velocity it wants (pixels per second), a bot stops thrusting.
pub const MATCHED: f64 = 30.0;
/// The map is 1024 tiles of 16 pixels each way.
pub const MAP_PIXELS: i32 = 1024 * 16;

/// What a bot does once it is flying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Behaviour {
    /// `--chase`: go after the nearest enemy and fire at it; with no enemy, roam.
    Chase,
    /// `--patrol x,y;x,y;…`: fly to each waypoint (pixels) in turn, and loop, firing at enemies
    /// in front of it on the way without leaving the route.
    Patrol(Vec<(i32, i32)>),
    /// `--guard <region>`: stay in the map region of that name, and go after enemies in it.
    Guard(String),
}

impl Behaviour {
    /// Reads `--patrol`'s waypoints: `x,y` pairs in pixels, separated by `;`, 1 to
    /// [`MAX_WAYPOINTS`] of them, each on the map.
    pub fn patrol(text: &str) -> Option<Self> {
        let points: Option<Vec<(i32, i32)>> = text
            .split(';')
            .map(|p| {
                let (x, y) = p.trim().split_once(',')?;
                let (x, y) = (x.trim().parse().ok()?, y.trim().parse().ok()?);
                ((0..MAP_PIXELS).contains(&x) && (0..MAP_PIXELS).contains(&y)).then_some((x, y))
            })
            .collect();
        points
            .filter(|p| (1..=MAX_WAYPOINTS).contains(&p.len()))
            .map(Behaviour::Patrol)
    }
}

/// The bot's own ship, as the brain sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Me {
    /// Position in pixels.
    pub x: f64,
    pub y: f64,
    /// Velocity in pixels per second.
    pub vx: f64,
    pub vy: f64,
    /// Heading in turns, 0 = up, clockwise, in `[0, 1)`.
    pub heading: f64,
    pub freq: i16,
    /// Energy now and at most, in points.
    pub energy: f64,
    pub max_energy: f64,
}

impl Me {
    /// What a brain sees of its own ship, on team `freq`.
    pub fn from_ship(ship: &oss_sim::Ship, freq: i16) -> Self {
        let (p, v) = (ship.pos.pixels(), ship.vel.to_wire());
        Self {
            x: f64::from(p.x),
            y: f64::from(p.y),
            // The wire's speeds are in pixels per 10 seconds.
            vx: f64::from(v.x) / 10.0,
            vy: f64::from(v.y) / 10.0,
            heading: f64::from(ship.rotation % 40_000) / 40_000.0,
            freq,
            energy: f64::from(ship.energy.max(0)) / 1000.0,
            max_energy: f64::from(ship.stats.max_energy),
        }
    }
}

/// The random walk, which is how a bot roams (`--fly`, and `--chase` with no enemy): mostly
/// thrust, turn in bursts, shoot now and then (`t` is the tick, `r` this tick's random number).
pub fn roam(t: u32, r: u32) -> ShipInput {
    ShipInput {
        forward: t % 400 < 300,
        left: (t / 150).is_multiple_of(3),
        right: (t / 150) % 3 == 1,
        gun: r.is_multiple_of(40),
        bomb: r % 600 == 1,
        afterburner: t % 1000 < 100,
        ..Default::default()
    }
}

/// Another player as the bot perceives them ([`crate::perception`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Other {
    pub pid: i16,
    pub freq: i16,
    /// Position in pixels.
    pub x: f64,
    pub y: f64,
    /// Velocity in pixels per second.
    pub vx: f64,
    pub vy: f64,
    /// How fast its velocity turns, in radians per second, estimated from
    /// its reports: positive turns `(vx, vy)` towards `(-vy, vx)` (clockwise
    /// on screen, where y grows down).
    pub turn: f64,
    /// Its energy as the bot reckons it, when it knows the ships' settings.
    pub energy: Option<EnemyEnergy>,
    /// How long ago it was last seen to fire, in milliseconds.
    pub fired_ms_ago: Option<f64>,
}

/// Another ship's energy as the bot reckons it, in points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EnemyEnergy {
    /// The best guess.
    pub points: f64,
    /// How far off the guess may be, either way.
    pub band: f64,
    /// Its ship's maximum.
    pub max: f64,
}

/// A `--guard` region, read from the map.
#[derive(Debug, Clone)]
struct Region {
    tiles: RegionBitmap,
    /// Where to go back to: the region's tile nearest its centre, in pixels (the centre itself
    /// may be outside a region that is not convex).
    home: (f64, f64),
}

impl Region {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= 0.0
            && y >= 0.0
            && x < f64::from(MAP_PIXELS)
            && y < f64::from(MAP_PIXELS)
            && self.tiles.contains((x / 16.0) as u32, (y / 16.0) as u32)
    }
}

/// Chooses a flying bot's inputs each tick.
#[derive(Debug, Clone)]
pub struct Brain {
    behaviour: Behaviour,
    /// `--patrol`: the waypoint it is flying to.
    next: usize,
    region: Option<Region>,
    /// Its ship's weapons and how it aims them. Without them it fires
    /// straight at an enemy in front of it.
    arms: Option<(Arms, Aim)>,
    /// Ticks since its aim error was last drawn.
    since_draw: u32,
    /// Its goals ([`crate::goals`]); without them it keeps to its behaviour.
    goals: Option<Goals>,
    /// The map, for shots walls stop and bounce shots.
    map: Option<Arc<TileMap>>,
    /// Its routes round walls ([`crate::path`]); without, it flies straight.
    nav: Option<Nav>,
}

/// A brain's route round walls.
#[derive(Debug, Clone)]
struct Nav {
    grid: Arc<PathGrid>,
    /// The point routed to, and the way there.
    to: (f64, f64),
    route: Vec<(f64, f64)>,
    /// Ticks since it was routed.
    age: u32,
}

/// Ticks a route is kept before it is found again (from where it is now).
const REROUTE_TICKS: u32 = 50;

/// A brain's goal, and what it chooses it from.
#[derive(Debug, Clone)]
struct Goals {
    goal: Goal,
    /// Ticks until it chooses again.
    choose_in: u32,
    map: Option<Arc<TileMap>>,
    /// A shot is coming at it, as its dodger last said.
    threat: bool,
    /// The enemy it last fought, which it keeps its aim on while evading.
    aim_at: Option<i16>,
    /// Ticks spent on each goal: behaviour, engage, evade, retreat,
    /// reposition.
    ticks: [u32; 5],
}

impl Brain {
    /// A brain for `behaviour`. `--guard` reads its region from `map` (the arena's level file),
    /// by its exact name as the zone matches it; only when no region has that exact name, one
    /// whose name differs only in case (a convenience for `--guard` typed by hand). A map with
    /// neither is an error that lists the regions it has.
    pub fn new(behaviour: Behaviour, map: Option<&[u8]>) -> Result<Self, String> {
        let region = match &behaviour {
            Behaviour::Guard(name) => Some(find_region(map, name)?),
            _ => None,
        };
        Ok(Self {
            behaviour,
            next: 0,
            region,
            arms: None,
            since_draw: 0,
            goals: None,
            map: None,
            nav: None,
        })
    }

    /// Chooses goals by utility ([`crate::goals`]) a few times a second:
    /// engage, evade, retreat and recharge, reposition, or its behaviour's
    /// own. `map` is for line of sight and room to retreat.
    pub fn with_goals(mut self, map: Option<Arc<TileMap>>) -> Self {
        self.goals = Some(Goals {
            goal: Goal::Behaviour,
            choose_in: 0,
            map,
            threat: false,
            aim_at: None,
            ticks: [0; 5],
        });
        self
    }

    /// Knows the arena's `map`: it takes no shot a wall would stop, and
    /// tries bounce shots ([`crate::aim`]). With a `grid` it routes round
    /// walls ([`crate::path`]) to where its goals or behaviour take it.
    pub fn with_map(mut self, map: Arc<TileMap>, grid: Option<Arc<PathGrid>>) -> Self {
        self.map = Some(map);
        self.nav = grid.map(|grid| Nav {
            grid,
            to: (f64::NAN, f64::NAN),
            route: Vec::new(),
            age: 0,
        });
        self
    }

    /// Where to steer for `(x, y)`: straight there if it can fly there,
    /// else the furthest point of its route there that it can fly to.
    fn travel(&mut self, me: &Me, x: f64, y: f64) -> (f64, f64) {
        let (Some(nav), Some(map)) = (&mut self.nav, &self.map) else {
            return (x, y);
        };
        let at = (me.x, me.y);
        // Straight there, unless that crosses a safe zone it is neither in
        // nor bound for: then the route, which goes round when it can.
        let detour =
            crosses_safe(map, at, (x, y)) && !safe_at(map, me.x, me.y) && !safe_at(map, x, y);
        if !detour && flyable(map, at, (x, y), SHIP_RADIUS) {
            nav.route.clear();
            return (x, y);
        }
        nav.age += 1;
        let moved = (nav.to.0 - x).hypot(nav.to.1 - y) > CELL_PX;
        if nav.route.is_empty() || moved || nav.age > REROUTE_TICKS {
            nav.route = nav.grid.route(at, (x, y)).unwrap_or_default();
            nav.to = (x, y);
            nav.age = 0;
        }
        // Drop the points it has reached.
        while nav.route.len() > 1
            && (nav.route[0].0 - at.0).hypot(nav.route[0].1 - at.1) < CELL_PX / 2.0
        {
            nav.route.remove(0);
        }
        next_visible(map, at, &nav.route, SHIP_RADIUS).unwrap_or((x, y))
    }

    /// Fly to a point, round walls with a route.
    fn go(&mut self, me: &Me, x: f64, y: f64) -> ShipInput {
        let (sx, sy) = self.travel(me, x, y);
        go_to(me, sx, sy, 0.0)
    }

    /// A shot is coming at it (or not), for the evade goal.
    pub fn set_threat(&mut self, threat: bool) {
        if let Some(g) = &mut self.goals {
            g.threat = threat;
        }
    }

    /// Its goal now, with goals.
    pub fn goal(&self) -> Option<Goal> {
        self.goals.as_ref().map(|g| g.goal)
    }

    /// With goals, the ticks it spent on each: behaviour, engage, evade,
    /// retreat, reposition.
    pub fn goal_ticks(&self) -> Option<[u32; 5]> {
        self.goals.as_ref().map(|g| g.ticks)
    }

    /// Aims with lead and fires with discipline ([`crate::aim`]), with its
    /// ship's `arms`; `seed` draws its aim errors.
    pub fn with_arms(mut self, arms: Arms, knobs: AimKnobs, seed: u32) -> Self {
        self.arms = Some((arms, Aim::new(knobs, seed)));
        self
    }

    /// Updates its ship's weapons (after a ship change or a prize).
    pub fn set_arms(&mut self, arms: Arms) {
        if let Some((a, _)) = &mut self.arms {
            *a = arms;
        }
    }

    /// Fight `e`: with arms, lead aim and discipline; without, today's aim.
    fn attack(&mut self, me: &Me, e: &Other) -> ShipInput {
        let Some((arms, aim)) = &mut self.arms else {
            return attack(me, e);
        };
        let f = fire(me, e, arms, &aim.knobs, aim.error(), self.map.as_deref());
        let (wx, wy) = towards(me, e.x, e.y, CHASE_CLOSE);
        let mut input = match f.heading {
            // A shot can reach it: aim first, and thrust (forward or back)
            // only when facing along the way it needs to change course anyway:
            // backing off brakes while it keeps its aim.
            Some(heading) => {
                let (cx, cy) = (wx - me.vx, wy - me.vy);
                let along = (cx.atan2(-cy) / std::f64::consts::TAU).rem_euclid(1.0);
                let needed = cx.hypot(cy) >= MATCHED;
                let mut i = face(me, heading, false);
                i.forward = needed && turn(heading, along).abs() < THRUST_ARC;
                i.backward = needed && turn(heading, along + 0.5).abs() < THRUST_ARC;
                i
            }
            None => fly_at(me, wx, wy, Some(bearing(me, e.x, e.y))),
        };
        input.gun = f.gun;
        input.bomb = f.bomb;
        self.fired(f.gun || f.bomb);
        input
    }

    /// Fire at an enemy in its sights without turning (`--patrol` keeps its course).
    fn fire_in_passing<'a>(
        &mut self,
        me: &Me,
        enemies: impl Iterator<Item = &'a Other>,
    ) -> (bool, bool) {
        let Some((arms, aim)) = &mut self.arms else {
            let mut enemies = enemies;
            return (enemies.any(|e| in_sights(me, e)), false);
        };
        let map = self.map.as_deref();
        let f = enemies
            .map(|e| fire(me, e, arms, &aim.knobs, aim.error(), map))
            .find(|f| f.gun || f.bomb)
            .unwrap_or_default();
        self.fired(f.gun || f.bomb);
        (f.gun, f.bomb)
    }

    /// Draws a new aim error after each shot (at most every quarter second,
    /// as a held trigger keeps firing).
    fn fired(&mut self, firing: bool) {
        self.since_draw = self.since_draw.saturating_add(1);
        if firing && self.since_draw >= 25 {
            if let Some((_, aim)) = &mut self.arms {
                aim.redraw();
            }
            self.since_draw = 0;
        }
    }

    /// `--patrol`: the index of the waypoint being flown to.
    pub fn waypoint(&self) -> usize {
        self.next
    }

    /// The energy it keeps back, as a share of its maximum.
    fn reserve(&self) -> f64 {
        self.arms.as_ref().map_or(0.3, |(_, a)| a.knobs.reserve)
    }

    /// The inputs for this tick, by its goal.
    fn goal_input(&mut self, me: &Me, others: &[Other]) -> Option<ShipInput> {
        let enemies: Vec<Other> = others
            .iter()
            .filter(|o| o.freq != me.freq)
            .copied()
            .collect();
        let friends: Vec<Other> = others
            .iter()
            .filter(|o| o.freq == me.freq)
            .copied()
            .collect();
        let targets: Vec<Other> = match &self.region {
            Some(r) => enemies
                .iter()
                .filter(|e| r.contains(e.x, e.y))
                .copied()
                .collect(),
            None => enemies.clone(),
        };
        let reserve = self.reserve();
        let shot_damage = self.arms.as_ref().map_or(0.0, |(a, _)| {
            a.gun
                .map_or(0.0, |w| w.damage)
                .max(a.bomb.map_or(0.0, |w| w.damage))
        });
        let g = self.goals.as_mut().expect("goals are on");
        let map = g.map.clone();
        if g.choose_in == 0 {
            let s = Situation {
                me,
                targets: &targets,
                enemies: &enemies,
                friends: &friends,
                reserve,
                shot_damage,
                threat: g.threat,
                map: map.as_deref(),
            };
            g.goal = s.choose(g.goal);
            g.choose_in = CHOOSE_TICKS;
        }
        g.choose_in -= 1;
        let goal = g.goal;
        g.ticks[match goal {
            Goal::Behaviour => 0,
            Goal::Engage(_) => 1,
            Goal::Evade => 2,
            Goal::Retreat => 3,
            Goal::Reposition(_) => 4,
        }] += 1;
        let find = |pid: Option<i16>| {
            pid.and_then(|p| targets.iter().find(|t| t.pid == p))
                .or_else(|| nearest(me, targets.iter()))
                .copied()
        };
        match goal {
            Goal::Engage(pid) => {
                let Some(t) = find(Some(pid)) else {
                    return self.behaviour_input(me, others);
                };
                if t.pid != pid {
                    // Its target is gone: it chooses again next tick.
                    self.goals.as_mut().expect("on").choose_in = 0;
                }
                self.goals.as_mut().expect("on").aim_at = Some(t.pid);
                Some(self.attack(me, &t))
            }
            Goal::Evade => {
                let aim_at = self.goals.as_ref().and_then(|g| g.aim_at);
                // It keeps its aim, if it has a target, and holds its course:
                // the dodger moves it.
                let mut i = match find(aim_at) {
                    Some(t) => self.attack(me, &t),
                    None => ShipInput::default(),
                };
                i.forward = false;
                i.backward = false;
                i.afterburner = false;
                Some(i)
            }
            Goal::Retreat => {
                let (x, y) = retreat_point(me, &enemies, map.as_deref());
                // The retreat point is picked for the room to fly to it, so
                // it is not routed: a route there, round walls, kept it in
                // the fight longer in the bench.
                let Some(e) = nearest(me, enemies.iter()).copied() else {
                    return Some(go_to(me, x, y, 0.0));
                };
                // It backs away facing the nearest enemy, so it can turn
                // its guns on it, and holds fire, to recharge.
                let mut i = self.attack(me, &e);
                let (cx, cy) = ((x - me.x) - me.vx, (y - me.y) - me.vy);
                let along = (cx.atan2(-cy) / std::f64::consts::TAU).rem_euclid(1.0);
                i.forward = turn(me.heading, along).abs() < THRUST_ARC;
                i.backward = turn(me.heading, along + 0.5).abs() < 0.25;
                i.gun = false;
                i.bomb = false;
                Some(i)
            }
            Goal::Reposition(pid) => {
                let Some(t) = find(Some(pid)) else {
                    return self.behaviour_input(me, others);
                };
                match map.as_deref().and_then(|m| sight_spot(me, &t, m)) {
                    Some((x, y)) => {
                        let mut i = self.go(me, x, y);
                        (i.gun, i.bomb) = self.fire_in_passing(me, targets.iter());
                        Some(i)
                    }
                    None => Some(self.attack(me, &t)),
                }
            }
            Goal::Behaviour => self.behaviour_input(me, others),
        }
    }

    /// What its behaviour does with no enemy to fight.
    fn behaviour_input(&mut self, me: &Me, others: &[Other]) -> Option<ShipInput> {
        match &self.behaviour {
            Behaviour::Chase => None,
            Behaviour::Guard(_) => {
                let region = self.region.as_ref()?;
                if region.contains(me.x, me.y) {
                    return Some(brake(me));
                }
                let home = region.home;
                Some(self.go(me, home.0, home.1))
            }
            Behaviour::Patrol(_) => self.plain_input(me, others),
        }
    }

    /// The inputs for this tick; `None` when the bot is to roam (a chasing bot with no enemy
    /// in the arena), which the caller flies as its random walk.
    ///
    /// With a map that has safe zones ([`crate::safety`]): an enemy in a safe
    /// tile, who can't be hurt there, is not a target; a bot in a safe tile
    /// with an enemy to go after flies out by the nearest way first (a
    /// patrol keeps its route, which a waypoint may put inside); and it
    /// never fires in a safe tile, or on the tick it enters one.
    pub fn input(&mut self, me: &Me, others: &[Other]) -> Option<ShipInput> {
        let map = self
            .map
            .clone()
            .or_else(|| self.goals.as_ref().and_then(|g| g.map.clone()));
        let Some(map) = map else {
            return self.decide(me, others);
        };
        let seen: Vec<Other> = others
            .iter()
            .filter(|o| o.freq == me.freq || !safe_at(&map, o.x, o.y))
            .copied()
            .collect();
        let leave = safe_at(&map, me.x, me.y)
            && !matches!(self.behaviour, Behaviour::Patrol(_))
            && seen.iter().any(|o| o.freq != me.freq);
        let chosen = match leave.then(|| exit(&map, me.x, me.y)).flatten() {
            Some((x, y)) => Some(self.go(me, x, y)),
            None => self.decide(me, &seen),
        };
        chosen.map(|i| hold_fire(&map, me.x, me.y, me.vx, me.vy, i))
    }

    /// [`Brain::input`] without the safe-zone rules.
    fn decide(&mut self, me: &Me, others: &[Other]) -> Option<ShipInput> {
        if self.goals.is_none() {
            return self.plain_input(me, others);
        }
        if let Behaviour::Patrol(_) = self.behaviour {
            // A patrol keeps its route; with goals, it holds fire under its
            // reserve, to recharge.
            let low = me.max_energy > 0.0 && me.energy < self.reserve() * me.max_energy;
            let mut i = self.plain_input(me, others)?;
            if low {
                (i.gun, i.bomb) = (false, false);
            }
            return Some(i);
        }
        self.goal_input(me, others)
    }

    /// The inputs for this tick without goals.
    fn plain_input(&mut self, me: &Me, others: &[Other]) -> Option<ShipInput> {
        let enemies = others.iter().filter(|o| o.freq != me.freq);
        Some(match &self.behaviour {
            Behaviour::Chase => {
                let e = *nearest(me, enemies)?;
                self.attack(me, &e)
            }
            Behaviour::Patrol(points) => {
                let (x, y) = points[self.next % points.len()];
                let (x, y) = (f64::from(x), f64::from(y));
                if distance(me, x, y) < WAYPOINT_REACHED {
                    self.next = (self.next + 1) % points.len();
                }
                let (x, y) = points[self.next];
                let mut input = self.go(me, f64::from(x), f64::from(y));
                // It fires at an enemy it meets, but keeps its course: only one in range and
                // already in its sights.
                (input.gun, input.bomb) = self.fire_in_passing(me, enemies);
                input
            }
            Behaviour::Guard(_) => {
                let Some(region) = &self.region else {
                    return Some(ShipInput::default());
                };
                let inside = enemies.filter(|e| region.contains(e.x, e.y));
                if let Some(e) = nearest(me, inside).copied() {
                    return Some(self.attack(me, &e));
                }
                if region.contains(me.x, me.y) {
                    brake(me)
                } else {
                    let home = region.home;
                    self.go(me, home.0, home.1)
                }
            }
        })
    }
}

fn find_region(map: Option<&[u8]>, name: &str) -> Result<Region, String> {
    let level = map
        .map(oss_formats::Level::parse)
        .transpose()
        .map_err(|e| format!("--guard: the arena's map could not be read: {e}"))?
        .unwrap_or_default();
    let regions: Vec<_> = level.metadata.iter().flat_map(|m| m.regions()).collect();
    let found = regions.iter().find(|r| r.name() == Some(name)).or_else(|| {
        regions
            .iter()
            .find(|r| r.name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    });
    let Some(found) = found else {
        let names: Vec<&str> = regions.iter().filter_map(|r| r.name()).collect();
        return Err(if names.is_empty() {
            format!("--guard {name}: the arena's map has no regions")
        } else {
            format!(
                "--guard {name}: the arena's map has no region of that name; it has {}",
                names.join(", ")
            )
        });
    };
    let tiles = found
        .tiles()
        .map_err(|e| format!("--guard {name}: the region's tiles could not be read: {e}"))?;
    if tiles.is_empty() {
        return Err(format!("--guard {name}: the region has no tiles"));
    }
    let n = tiles.count() as f64;
    let (sx, sy) = tiles.iter().fold((0.0, 0.0), |(sx, sy), (x, y)| {
        (sx + f64::from(x), sy + f64::from(y))
    });
    let (cx, cy) = (sx / n, sy / n);
    let (hx, hy) = tiles
        .iter()
        .min_by(|a, b| {
            let d = |(x, y): (u32, u32)| (f64::from(x) - cx).powi(2) + (f64::from(y) - cy).powi(2);
            d(*a).total_cmp(&d(*b))
        })
        .unwrap_or((0, 0));
    Ok(Region {
        tiles,
        home: (f64::from(hx) * 16.0 + 8.0, f64::from(hy) * 16.0 + 8.0),
    })
}

fn distance(me: &Me, x: f64, y: f64) -> f64 {
    (x - me.x).hypot(y - me.y)
}

fn nearest<'a>(me: &Me, of: impl Iterator<Item = &'a Other>) -> Option<&'a Other> {
    of.min_by(|a, b| distance(me, a.x, a.y).total_cmp(&distance(me, b.x, b.y)))
}

/// The heading (turns, 0 = up, clockwise) from the bot to a point.
fn bearing(me: &Me, x: f64, y: f64) -> f64 {
    let t = (x - me.x).atan2(-(y - me.y)) / std::f64::consts::TAU;
    t.rem_euclid(1.0)
}

/// How far to turn from `from` to `to`, in turns, in `(-0.5, 0.5]`: negative is left.
fn turn(from: f64, to: f64) -> f64 {
    let d = (to - from).rem_euclid(1.0);
    if d > 0.5 { d - 1.0 } else { d }
}

/// Face towards `heading`; thrust when facing near enough and `thrust` says so.
fn face(me: &Me, heading: f64, thrust: bool) -> ShipInput {
    let d = turn(me.heading, heading);
    ShipInput {
        left: d < -AIMED / 2.0,
        right: d > AIMED / 2.0,
        forward: thrust && d.abs() < THRUST_ARC,
        ..Default::default()
    }
}

/// Steer to fly at the velocity `(wx, wy)` (pixels per second). Space has no drag, so a ship
/// that only thrusts at where it is going overshoots and circles it: this thrusts along the
/// difference between the velocity wanted and the one it has instead, which also brakes. When
/// the two are near enough, it turns to face `settled` (or stays as it is) and does not thrust.
fn fly_at(me: &Me, wx: f64, wy: f64, settled: Option<f64>) -> ShipInput {
    let (cx, cy) = (wx - me.vx, wy - me.vy);
    if cx.hypot(cy) < MATCHED {
        return match settled {
            Some(h) => face(me, h, false),
            None => ShipInput::default(),
        };
    }
    let heading = cx.atan2(-cy) / std::f64::consts::TAU;
    face(me, heading.rem_euclid(1.0), true)
}

/// The velocity that takes the bot to a point and stops it `stop` pixels short: towards it, at
/// most [`CRUISE`], slower as it nears.
fn towards(me: &Me, x: f64, y: f64, stop: f64) -> (f64, f64) {
    let dist = distance(me, x, y);
    let left = (dist - stop).max(0.0);
    if dist < 1.0 {
        return (0.0, 0.0);
    }
    let speed = (left * ARRIVE_RATE).min(CRUISE);
    ((x - me.x) / dist * speed, (y - me.y) / dist * speed)
}

/// Fly to a point.
fn go_to(me: &Me, x: f64, y: f64, stop: f64) -> ShipInput {
    let (wx, wy) = towards(me, x, y, stop);
    fly_at(me, wx, wy, Some(bearing(me, x, y)))
}

/// Whether an enemy is in range and the bot faces it.
fn in_sights(me: &Me, e: &Other) -> bool {
    distance(me, e.x, e.y) < FIRE_RANGE && turn(me.heading, bearing(me, e.x, e.y)).abs() <= AIMED
}

/// Close on an enemy, and fire when it is in front and in range.
fn attack(me: &Me, e: &Other) -> ShipInput {
    let heading = bearing(me, e.x, e.y);
    let (wx, wy) = towards(me, e.x, e.y, CHASE_CLOSE);
    let mut input = fly_at(me, wx, wy, Some(heading));
    input.gun = in_sights(me, e);
    input
}

/// Come to rest where it is.
fn brake(me: &Me) -> ShipInput {
    if me.vx.hypot(me.vy) < AT_REST {
        return ShipInput::default();
    }
    fly_at(me, 0.0, 0.0, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_formats::elvl::{Chunk, Metadata, Region as ElvlRegion};

    fn me(x: f64, y: f64, heading: f64) -> Me {
        Me {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
            heading,
            freq: 0,
            energy: 1000.0,
            max_energy: 1000.0,
        }
    }

    fn enemy(pid: i16, x: f64, y: f64) -> Other {
        Other {
            pid,
            freq: 1,
            x,
            y,
            vx: 0.0,
            vy: 0.0,
            turn: 0.0,
            ..Default::default()
        }
    }

    #[test]
    fn headings_are_turns_from_up_clockwise() {
        let m = me(100.0, 100.0, 0.0);
        assert!((bearing(&m, 100.0, 0.0) - 0.0).abs() < 1e-9, "up");
        assert!((bearing(&m, 200.0, 100.0) - 0.25).abs() < 1e-9, "right");
        assert!((bearing(&m, 100.0, 200.0) - 0.5).abs() < 1e-9, "down");
        assert!((bearing(&m, 0.0, 100.0) - 0.75).abs() < 1e-9, "left");
        assert!((turn(0.9, 0.1) - 0.2).abs() < 1e-9, "the short way, over 0");
        assert!((turn(0.1, 0.9) + 0.2).abs() < 1e-9);
    }

    #[test]
    fn a_chasing_bot_turns_to_the_nearest_enemy_and_fires_when_it_faces_it() {
        let mut b = Brain::new(Behaviour::Chase, None).expect("brain");
        let far = enemy(2, 100.0, 3000.0);
        let near = enemy(3, 600.0, 100.0); // to the right
        let friend = Other {
            pid: 4,
            freq: 0,
            x: 100.0,
            y: 120.0,
            vx: 0.0,
            vy: 0.0,
            turn: 0.0,
            ..Default::default()
        };
        let i = b
            .input(&me(100.0, 100.0, 0.0), &[far, near, friend])
            .expect("input");
        assert!(i.right && !i.left, "turns right, towards the nearest enemy");
        assert!(!i.forward && !i.gun, "not facing it yet");
        let i = b
            .input(&me(100.0, 100.0, 0.25), &[far, near, friend])
            .expect("input");
        assert!(i.forward && i.gun && !i.left && !i.right, "{i:?}");
        // Out of range: closes in without firing.
        let i = b.input(&me(100.0, 100.0, 0.5), &[far]).expect("input");
        assert!(i.forward && !i.gun);
        // Close: stops thrusting so it does not ram.
        let i = b
            .input(&me(100.0, 100.0, 0.25), &[enemy(5, 200.0, 100.0)])
            .expect("input");
        assert!(!i.forward && i.gun);
        // Only its own team, or nobody: it roams.
        assert_eq!(b.input(&me(100.0, 100.0, 0.0), &[friend]), None);
        assert_eq!(b.input(&me(100.0, 100.0, 0.0), &[]), None);
    }

    #[test]
    fn waypoints_are_read_in_pixels_on_the_map() {
        assert_eq!(
            Behaviour::patrol("100,200; 300,400"),
            Some(Behaviour::Patrol(vec![(100, 200), (300, 400)]))
        );
        assert_eq!(
            Behaviour::patrol("0,0"),
            Some(Behaviour::Patrol(vec![(0, 0)]))
        );
        for bad in ["", "1", "1,2;", "1,2;3", "-1,5", "16384,5", "a,b", "1.5,2"] {
            assert_eq!(Behaviour::patrol(bad), None, "{bad:?}");
        }
        let many = vec!["1,1"; MAX_WAYPOINTS + 1].join(";");
        assert_eq!(Behaviour::patrol(&many), None);
        let most = vec!["1,1"; MAX_WAYPOINTS].join(";");
        assert!(Behaviour::patrol(&most).is_some());
    }

    #[test]
    fn a_patrolling_bot_flies_to_each_waypoint_in_turn_and_loops() {
        let points = vec![(1000, 100), (1000, 1000), (100, 1000)];
        let mut b = Brain::new(Behaviour::Patrol(points), None).expect("brain");
        let i = b.input(&me(100.0, 100.0, 0.25), &[]).expect("input");
        assert!(
            i.forward && !i.left && !i.right && !i.gun,
            "faces the first"
        );
        assert_eq!(b.waypoint(), 0);
        // Reaching it, it turns for the next one (down from there).
        let i = b.input(&me(990.0, 100.0, 0.25), &[]).expect("input");
        assert_eq!(b.waypoint(), 1);
        assert!(i.right && !i.forward, "{i:?}");
        b.input(&me(1000.0, 990.0, 0.5), &[]);
        assert_eq!(b.waypoint(), 2);
        b.input(&me(110.0, 1000.0, 0.75), &[]);
        assert_eq!(b.waypoint(), 0, "and back to the first");
    }

    #[test]
    fn a_patrolling_bot_fires_at_an_enemy_it_meets_without_leaving_its_route() {
        let points = vec![(1000, 100), (1000, 1000)];
        let mut b = Brain::new(Behaviour::Patrol(points.clone()), None).expect("brain");
        // Flying up towards (1000, 100), facing up.
        let at = me(1000.0, 900.0, 0.0);
        let alone = b.input(&at, &[]).expect("input");
        assert!(alone.forward && !alone.gun, "{alone:?}");
        // An enemy ahead and in range: it fires, and flies just as it would have.
        let ahead = enemy(2, 1000.0, 700.0);
        let i = b.input(&at, &[ahead]).expect("input");
        assert!(i.gun, "{i:?}");
        assert_eq!(ShipInput { gun: false, ..i }, alone, "same course");
        assert_eq!(b.waypoint(), 0, "and the same waypoint");
        // One off to the side, behind, out of range or on its own team: no shot, no turn.
        let friend = Other { freq: 0, ..ahead };
        for other in [
            enemy(3, 1300.0, 900.0),
            enemy(4, 1000.0, 1100.0),
            enemy(5, 1000.0, 100.0),
            friend,
        ] {
            let i = b.input(&at, &[other]).expect("input");
            assert_eq!(i, alone, "{other:?}");
        }
    }

    /// A map with no tiles and an eLVL section holding these regions.
    fn map_with(regions: &[(&str, &[(u32, u32)])]) -> Vec<u8> {
        let mut meta = Metadata::default();
        for (name, tiles) in regions {
            let mut bits = RegionBitmap::new();
            for &(x, y) in *tiles {
                bits.set(x, y, true);
            }
            meta.chunks
                .push(Chunk::Region(ElvlRegion::new(*name, &bits)));
        }
        let body = meta.to_bytes();
        // A bitmap header whose reserved word points at the eLVL section after it.
        let header_len = 14 + 40;
        let mut map = Vec::new();
        map.extend(b"BM");
        map.extend(((header_len + body.len()) as u32).to_le_bytes());
        map.extend((header_len as u32).to_le_bytes());
        map.extend((header_len as u32).to_le_bytes());
        map.resize(header_len, 0);
        map.extend(body);
        map
    }

    #[test]
    fn a_guard_region_comes_from_the_map_by_name() {
        let map = map_with(&[("Base", &[(10, 10), (11, 10)]), ("Centre", &[(500, 500)])]);
        let level = oss_formats::Level::parse(&map).expect("map");
        assert!(
            level.metadata.is_some(),
            "the test map has its eLVL section"
        );
        assert!(Brain::new(Behaviour::Guard("base".into()), Some(&map)).is_ok());
        // An exact name wins over one that differs only in case.
        let two = map_with(&[("gate", &[(10, 10)]), ("Gate", &[(500, 500)])]);
        let mut b = Brain::new(Behaviour::Guard("Gate".into()), Some(&two)).expect("brain");
        let i = b.input(&me(8008.0, 9000.0, 0.0), &[]).expect("input");
        assert!(
            i.forward && !i.left && !i.right,
            "flies up, to Gate at (500, 500): {i:?}"
        );
        let mut b = Brain::new(Behaviour::Guard("gate".into()), Some(&two)).expect("brain");
        let i = b.input(&me(168.0, 1000.0, 0.0), &[]).expect("input");
        assert!(
            i.forward && !i.left && !i.right,
            "flies up, to gate at (10, 10): {i:?}"
        );
        let e = Brain::new(Behaviour::Guard("flagroom".into()), Some(&map)).expect_err("none");
        assert!(e.contains("Base, Centre"), "{e}");
        let e = Brain::new(Behaviour::Guard("base".into()), None).expect_err("no map");
        assert!(e.contains("no regions"), "{e}");
    }

    #[test]
    fn a_guarding_bot_goes_back_to_its_region_and_engages_only_enemies_inside_it() {
        // A region of 3x3 tiles around tile (100, 100): pixels 1584..1632.
        let tiles: Vec<(u32, u32)> = (99..=101)
            .flat_map(|x| (99..=101).map(move |y| (x, y)))
            .collect();
        let map = map_with(&[("Gate", &tiles)]);
        let mut b = Brain::new(Behaviour::Guard("gate".into()), Some(&map)).expect("brain");
        // Outside, below it: flies up, back to the region's centre tile.
        let i = b.input(&me(1608.0, 3000.0, 0.0), &[]).expect("input");
        assert!(i.forward && !i.left && !i.right, "{i:?}");
        // An enemy outside the region is left alone.
        let i = b
            .input(&me(1608.0, 3000.0, 0.0), &[enemy(2, 1608.0, 2900.0)])
            .expect("input");
        assert!(!i.gun && i.forward);
        // Inside and at rest: nothing to do.
        let at_home = me(1608.0, 1608.0, 0.0);
        assert_eq!(b.input(&at_home, &[]), Some(ShipInput::default()));
        // Inside but drifting right: turns against the drift and brakes.
        let drifting = Me {
            vx: 300.0,
            heading: 0.75,
            ..at_home
        };
        let i = b.input(&drifting, &[]).expect("input");
        assert!(
            i.forward && !i.left && !i.right,
            "faces left and thrusts: {i:?}"
        );
        // An enemy inside the region: attacks it, even from outside.
        let i = b
            .input(&me(1608.0, 2000.0, 0.0), &[enemy(3, 1608.0, 1600.0)])
            .expect("input");
        assert!(i.gun && i.forward, "{i:?}");
    }

    /// An open map with safe tiles 500..520 each way (pixels 8000..8320).
    fn safe_square() -> Arc<TileMap> {
        let mut m = TileMap::empty();
        for y in 500..520 {
            for x in 500..520 {
                m.set(x, y, oss_sim::tile::SAFE);
            }
        }
        Arc::new(m)
    }

    #[test]
    fn an_enemy_in_a_safe_zone_is_not_a_target() {
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(safe_square(), None);
        let up = me(6000.0, 8160.0, 0.0);
        let resting = enemy(2, 8160.0, 8160.0); // to the right, in the zone
        let outside = enemy(3, 3500.0, 8160.0); // further, to the left
        let i = b.input(&up, &[resting, outside]).expect("input");
        assert!(i.left && !i.right, "turns to the one it can hurt: {i:?}");
        // Only the resting one: nothing to fight, so it roams.
        assert_eq!(b.input(&up, &[resting]), None);
    }

    #[test]
    fn a_bot_in_a_safe_zone_with_an_enemy_outside_flies_out_by_the_nearest_way() {
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(safe_square(), None);
        // Three tiles in from the west edge; the enemy is far to the east.
        let (x, y) = (503.0 * 16.0 + 8.0, 510.0 * 16.0 + 8.0);
        let far_east = enemy(2, 12000.0, y);
        let i = b.input(&me(x, y, 0.0), &[far_east]).expect("input");
        assert!(i.left && !i.right, "turns west, to the way out: {i:?}");
        let i = b.input(&me(x, y, 0.75), &[far_east]).expect("input");
        assert!(i.forward && !i.gun, "and flies out, holding fire: {i:?}");
    }

    #[test]
    fn a_bot_never_fires_in_a_safe_zone() {
        // On the zone's east edge, facing an enemy just outside, in range.
        let (x, y) = (519.0 * 16.0 + 8.0, 510.0 * 16.0 + 8.0);
        let target = enemy(2, x + 300.0, y);
        let mut chase = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(safe_square(), None);
        let i = chase.input(&me(x, y, 0.25), &[target]).expect("input");
        assert!(!i.gun && !i.bomb, "{i:?}");
        // A patrol keeps its route through the zone, and holds fire there too.
        let mut patrol = Brain::new(Behaviour::Patrol(vec![(9000, y as i32)]), None)
            .expect("brain")
            .with_map(safe_square(), None);
        let i = patrol.input(&me(x, y, 0.25), &[target]).expect("input");
        assert!(!i.gun && !i.bomb, "{i:?}");
        // Out of the zone, the same shot is taken.
        let i = chase
            .input(&me(x + 100.0, y, 0.25), &[enemy(2, x + 400.0, y)])
            .expect("input");
        assert!(i.gun, "{i:?}");
    }
}
