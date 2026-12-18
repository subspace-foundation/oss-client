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
use crate::goals::{CHOOSE_TICKS, Goal, Situation, retreat_point, sight_spot};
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
/// Fallback range in pixels without weapon settings.
pub const FIRE_RANGE: f64 = 640.0;
/// Within this of the heading it wants (in turns), the bot stops turning. A ship turns in
/// steps of 1/40 of a turn, so a finer tolerance would only make it waver.
pub const AIMED: f64 = 1.0 / 40.0;
/// It thrusts only when facing within this of where it wants to go (in turns).
pub const THRUST_ARC: f64 = 1.0 / 8.0;
/// Slower than this (pixels per second), a guarding bot at rest in its region stops braking.
pub const AT_REST: f64 = 40.0;
/// Fallback speed in pixels per second when the ship's top speed is unknown.
pub const CRUISE: f64 = 400.0;
/// The top speed CRUISE was tuned for, in pixels per second: a Warbird's afterburner speed.
/// A ship cruises at the same share of its own top speed, CRUISE / CRUISE_TUNED_FOR.
pub const CRUISE_TUNED_FOR: f64 = 325.0;
/// Velocity gain for tracking a moving target or a route without engine settings.
pub const ARRIVE_RATE: f64 = 1.0;
/// The furthest ahead a chasing bot leads its target, in seconds: past this the target's
/// course is a guess.
pub const MAX_LEAD_S: f64 = 2.0;
/// A target flying at the bot within this of straight at it (the cosine of the angle) is
/// head-on: the bot flies at where it is, not where it will be.
pub const HEAD_ON: f64 = 0.7;
/// A chasing bot afterburns only with this much more than its energy reserve (a share of its
/// maximum) left, so it still has the energy to fight when it gets there.
pub const BURN_MARGIN: f64 = 0.2;
/// The energy a bot without aim settings keeps back, as a share of its maximum.
const DEFAULT_RESERVE: f64 = 0.3;
/// The most a bot adds to its fighting distance as its energy runs out below its reserve, in
/// pixels.
pub const LOW_ENERGY_ROOM: f64 = 240.0;
/// How far ahead, in seconds, a bot keeping its range checks that the way it is going is
/// clear of walls.
pub const WALL_LOOK_S: f64 = 0.6;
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
    /// MaximumSpeed in pixels per second, or zero when unknown.
    pub top_speed: f64,
    /// Afterburner speed if it improves on the current engine, otherwise zero.
    pub burner_speed: f64,
    /// How fast its engine speeds it up, in pixels per second per second; 0 when not known.
    pub thrust: f64,
    /// Half its ship's width, in pixels, from the arena's settings.
    pub radius: i32,
    pub multifire: Option<crate::aim::Multifire>,
}

impl Me {
    /// What a brain sees of its own ship, on team `freq`, with its ship's `settings` (the
    /// arena's, for its kind of ship).
    pub fn from_ship(ship: &oss_sim::Ship, settings: &oss_sim::ShipSettings, freq: i16) -> Self {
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
            // Settings speeds are in pixels per 10 seconds, like the wire's.
            top_speed: f64::from(settings.maximum_speed) / 10.0,
            burner_speed: if ship.stats.speed < settings.maximum_speed {
                f64::from(settings.maximum_speed) / 10.0
            } else {
                0.0
            },
            // Thrust is the speed gained per 10 ms tick, in pixels per 10 seconds.
            thrust: f64::from(ship.stats.thrust) * 10.0,
            radius: settings.radius_pixels(),
            multifire: crate::aim::Multifire::available(ship, settings),
        }
    }

    /// What a brain sees of ship `i` of `world`, on team `freq`.
    pub fn in_world(world: &oss_sim::World, i: usize, freq: i16) -> Self {
        let ship = &world.ships[i];
        Self::from_ship(ship, &world.settings.ships[ship.kind as usize], freq)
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

/// An enemy on the bot's radar ([`crate::perception::Perception::radar`]):
/// where it was last reported, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blip {
    pub pid: i16,
    pub x: f64,
    pub y: f64,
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
    /// The enemies on its radar ([`Brain::set_radar`]), and the one it is
    /// hunting with ticks until it chooses again.
    radar: Vec<Blip>,
    hunt: Option<i16>,
    hunt_in: u32,
    /// Whether it is stuck on a wall ([`Brain::unstick`]).
    stuck: Stuck,
}

/// Ticks a hunting bot keeps to the enemy it chose before choosing again.
const HUNT_TICKS: u32 = 100;
/// It hunts another enemy only if that one is this much nearer to fly to.
const HUNT_KEEP: f64 = 0.8;

/// A bot that has wanted to move for [`STUCK_TICKS`] (on most of them) but
/// stayed within [`STUCK_PX`] is stuck: it backs off for [`BACK_TICKS`],
/// against the way it was pushing, and finds its route again.
const STUCK_TICKS: u32 = 100;
const STUCK_PX: f64 = 16.0;
const BACK_TICKS: u32 = 30;
/// It is on a wall when one is this near its edge, in pixels.
const WALL_NEAR_PX: i32 = 8;

#[derive(Debug, Clone, Copy, Default)]
struct Stuck {
    /// Where it was when this watch began, and ticks since.
    anchor: (f64, f64),
    ticks: u32,
    /// Ticks since then it thrust forward, and backward.
    forward: u32,
    backward: u32,
    /// Ticks left backing off, and which way: forward when it was pushing
    /// backward.
    backing: u32,
    back_forward: bool,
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
            radar: Vec::new(),
            hunt: None,
            hunt_in: 0,
            stuck: Stuck::default(),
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
        if !detour && flyable(map, at, (x, y), me.radius) {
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
        next_visible(map, at, &nav.route, me.radius).unwrap_or((x, y))
    }

    /// Fly to a point, round walls with a route.
    fn go(&mut self, me: &Me, x: f64, y: f64) -> ShipInput {
        let (sx, sy) = self.travel(me, x, y);
        if !matches!(self.behaviour, Behaviour::Chase) && me.thrust > 0.0 {
            return arrive(me, sx, sy);
        }
        go_to(me, sx, sy, 0.0)
    }

    /// The enemies on its radar now ([`crate::perception::Perception::radar`]):
    /// a chasing bot with no enemy it is aware of hunts the nearest of them.
    pub fn set_radar(&mut self, blips: Vec<Blip>) {
        self.radar = blips;
    }

    /// The map, from pathing or goals.
    fn known_map(&self) -> Option<Arc<TileMap>> {
        self.map
            .clone()
            .or_else(|| self.goals.as_ref().and_then(|g| g.map.clone()))
    }

    /// How far it would fly to each of `to` round the walls, with a route
    /// grid and more than one to choose from; else `None`, and straight-line
    /// distance serves. Nothing further than `limit` pixels is looked for.
    fn flying_distances(&self, me: &Me, to: &[(f64, f64)], limit: f64) -> Option<Vec<Option<f64>>> {
        let nav = self.nav.as_ref()?;
        (to.len() > 1).then(|| nav.grid.lengths((me.x, me.y), to, limit))
    }

    /// Hunts by radar: flies, round the walls, towards the enemy on its
    /// radar that is nearest to fly to, outside safe zones, keeping to it
    /// for a while unless another is much nearer. `None` with no one on its
    /// radar, or until it has recharged well past its energy reserve. Without a
    /// route grid (`pathing=off`) it hunts only one it can fly straight to,
    /// and walks at random rather than into a wall.
    fn hunt(&mut self, me: &Me) -> Option<ShipInput> {
        // As after a retreat: well past its reserve before it goes looking.
        let ready = (self.reserve() + crate::goals::RECOVER).min(0.95);
        if me.max_energy > 0.0 && me.energy < ready * me.max_energy {
            return None;
        }
        let map = self.known_map();
        let routes = self.nav.is_some();
        let blips: Vec<Blip> = self
            .radar
            .iter()
            .filter(|b| {
                map.as_deref().is_none_or(|m| {
                    !safe_at(m, b.x, b.y)
                        && (routes || flyable(m, (me.x, me.y), (b.x, b.y), me.radius))
                })
            })
            .copied()
            .collect();
        if blips.is_empty() {
            self.hunt = None;
            return None;
        }
        let current = self
            .hunt
            .and_then(|p| blips.iter().position(|b| b.pid == p));
        if self.hunt_in == 0 || current.is_none() {
            let points: Vec<(f64, f64)> = blips.iter().map(|b| (b.x, b.y)).collect();
            let straight: Vec<f64> = points.iter().map(|p| distance(me, p.0, p.1)).collect();
            let limit = straight.iter().copied().fold(0.0, f64::max) * 3.0 + 2.0 * CELL_PX;
            let far: Vec<f64> = match self.flying_distances(me, &points, limit) {
                Some(l) => l.iter().map(|d| d.unwrap_or(f64::INFINITY)).collect(),
                None => straight,
            };
            let best = (0..blips.len())
                .min_by(|&a, &b| far[a].total_cmp(&far[b]))
                .expect("some");
            let keep = current.filter(|&c| far[best] >= far[c] * HUNT_KEEP);
            self.hunt = Some(blips[keep.unwrap_or(best)].pid);
            self.hunt_in = HUNT_TICKS;
        }
        self.hunt_in -= 1;
        let b = *blips.iter().find(|b| Some(b.pid) == self.hunt)?;
        Some(self.go(me, b.x, b.y))
    }

    /// The enemy of `enemies` nearest to fly to: round the walls with a
    /// route grid, else in a straight line.
    fn nearest_to_fly<'a>(&self, me: &Me, enemies: &[&'a Other]) -> Option<&'a Other> {
        let points: Vec<(f64, f64)> = enemies.iter().map(|e| (e.x, e.y)).collect();
        let straight: Vec<f64> = points.iter().map(|p| distance(me, p.0, p.1)).collect();
        let limit = straight.iter().copied().fold(0.0, f64::max) * 3.0 + 2.0 * CELL_PX;
        let far = match self.flying_distances(me, &points, limit) {
            Some(l) => l.iter().map(|d| d.unwrap_or(f64::INFINITY)).collect(),
            None => straight,
        };
        (0..enemies.len())
            .min_by(|&a, &b| far[a].total_cmp(&far[b]))
            .map(|i| enemies[i])
    }

    /// Watches for being stuck on a wall: when it has wanted to move for
    /// [`STUCK_TICKS`] but stayed within [`STUCK_PX`], with a wall of the
    /// map within [`WALL_NEAR_PX`] of it, it backs off along
    /// the reverse of the way it was pushing for [`BACK_TICKS`], and finds
    /// its route again. Its aim and fire are left as they are.
    fn unstick(&mut self, me: &Me, input: ShipInput) -> ShipInput {
        let s = &mut self.stuck;
        let back = |s: &Stuck| ShipInput {
            forward: s.back_forward,
            backward: !s.back_forward,
            left: false,
            right: false,
            afterburner: false,
            ..input
        };
        if s.backing > 0 {
            s.backing -= 1;
            let i = back(s);
            if s.backing == 0 {
                s.anchor = (me.x, me.y);
            }
            return i;
        }
        if (me.x - s.anchor.0).hypot(me.y - s.anchor.1) > STUCK_PX || s.ticks >= STUCK_TICKS {
            *s = Stuck {
                anchor: (me.x, me.y),
                ..Stuck::default()
            };
        }
        s.ticks += 1;
        s.forward += u32::from(input.forward);
        s.backward += u32::from(input.backward);
        // Wanting to move on most of a second, and still here, against a
        // wall: not a bot holding its ground in a fight.
        if s.ticks < STUCK_TICKS || 5 * (s.forward + s.backward) < 4 * STUCK_TICKS {
            return input;
        }
        let on_wall = self
            .known_map()
            .is_some_and(|m| m.box_collides(me.x as i32, me.y as i32, me.radius + WALL_NEAR_PX));
        let s = &mut self.stuck;
        if !on_wall {
            s.ticks = STUCK_TICKS;
            return input;
        }
        s.back_forward = s.backward > s.forward;
        s.backing = BACK_TICKS - 1;
        let i = back(s);
        if let Some(nav) = &mut self.nav {
            nav.route.clear();
        }
        i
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
            let mut input = attack(me, e, self.keeps_back());
            input.toggle_multifire = me
                .multifire
                .is_some_and(|m| m.toggle(distance(me, e.x, e.y)));
            return input;
        };
        let f = fire(me, e, arms, &aim.knobs, aim.error(), self.map.as_deref());
        let range = fire_range(arms);
        let reserve = aim.knobs.reserve;
        let keeps = self.keeps_back();
        let (ix, iy) = intercept(me, e);
        let (wx, wy) = hold_range(me, e, ix, iy, keeps);
        let (wx, wy) = match self.map.as_deref() {
            Some(map) => clear_of_walls(me, map, wx, wy),
            None => (wx, wy),
        };
        let mut input = match f.heading {
            // A shot can reach it: aim first, and thrust (forward or back)
            // only when facing along the way it needs to change course anyway:
            // backing off, in reverse, keeps its aim.
            Some(heading) => facing(me, heading, wx, wy),
            None => fly_at(me, wx, wy, Some(bearing(me, e.x, e.y))),
        };
        if input.backward && self.map.as_ref().is_some_and(|map| !reverse_clear(me, map)) {
            input.backward = false;
        }
        input.afterburner = input.forward && burns(me, e, reserve, range);
        input.gun = f.gun && distance(me, e.x, e.y) <= range;
        input.bomb = f.bomb;
        input.toggle_multifire = f.toggle_multifire;
        self.fired(input.gun || input.bomb);
        input
    }

    /// Fire at an enemy in its sights without turning (`--patrol` keeps its course).
    fn fire_in_passing<'a>(
        &mut self,
        me: &Me,
        enemies: impl Iterator<Item = &'a Other>,
    ) -> (bool, bool, bool) {
        let Some((arms, aim)) = &mut self.arms else {
            let mut enemies = enemies;
            let target = enemies.find(|e| in_sights(me, e));
            return (
                target.is_some(),
                false,
                target.is_some_and(|e| {
                    me.multifire
                        .is_some_and(|m| m.toggle(distance(me, e.x, e.y)))
                }),
            );
        };
        let map = self.map.as_deref();
        let range = fire_range(arms);
        let f = enemies
            .map(|e| {
                let mut f = fire(me, e, arms, &aim.knobs, aim.error(), map);
                f.gun &= distance(me, e.x, e.y) <= range;
                f
            })
            .find(|f| f.gun || f.bomb)
            .unwrap_or_default();
        self.fired(f.gun || f.bomb);
        (f.gun, f.bomb, f.toggle_multifire)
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
        self.arms
            .as_ref()
            .map_or(DEFAULT_RESERVE, |(_, a)| a.knobs.reserve)
    }

    /// The energy it keeps back in a fight, by fighting from further off as it runs low: its
    /// reserve with goals (which retreat under it), and none without, which fight to the end.
    fn keeps_back(&self) -> f64 {
        if self.goals.is_some() {
            self.reserve()
        } else {
            0.0
        }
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
        // How far it would fly to each target, when it is time to choose and
        // there is a choice; no further than a target scores as near.
        let reach: Vec<(i16, Option<f64>)> =
            if self.goals.as_ref().is_some_and(|g| g.choose_in == 0) {
                let points: Vec<(f64, f64)> = targets.iter().map(|t| (t.x, t.y)).collect();
                self.flying_distances(me, &points, crate::goals::NEAR_PX)
                    .map(|l| targets.iter().map(|t| t.pid).zip(l).collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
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
                reach: &reach,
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
                        (i.gun, i.bomb, i.toggle_multifire) =
                            self.fire_in_passing(me, targets.iter());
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
            // With an enemy in view it chose not to fight (it is recharging,
            // say), it keeps off as before; with none, it hunts.
            Behaviour::Chase if others.iter().any(|o| o.freq != me.freq) => None,
            Behaviour::Chase => self.hunt(me),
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
    /// it is aware of and none on its radar), which the caller flies as its random walk.
    ///
    /// A chasing bot with no enemy it is aware of hunts one on its radar
    /// ([`Brain::set_radar`]); of several enemies it goes for the nearest to
    /// fly to, round the walls. A bot that has wanted to move for a second
    /// but stayed put backs off and finds its route again.
    ///
    /// With a map that has safe zones ([`crate::safety`]): an enemy in a safe
    /// tile, who can't be hurt there, is not a target; a bot in a safe tile
    /// with an enemy to go after flies out by the nearest way first (a
    /// patrol keeps its route, which a waypoint may put inside); and it
    /// never fires in a safe tile, or on the tick it enters one.
    pub fn input(&mut self, me: &Me, others: &[Other]) -> Option<ShipInput> {
        let i = self.safe_input(me, others)?;
        Some(self.unstick(me, i))
    }

    /// [`Brain::input`] before it looks to see whether it is stuck.
    fn safe_input(&mut self, me: &Me, others: &[Other]) -> Option<ShipInput> {
        let Some(map) = self.known_map() else {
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
                let enemies: Vec<&Other> = enemies.collect();
                match self.nearest_to_fly(me, &enemies).copied() {
                    Some(e) => self.attack(me, &e),
                    None => return self.hunt(me),
                }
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
                (input.gun, input.bomb, input.toggle_multifire) = self.fire_in_passing(me, enemies);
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

/// Leave five percent of the projectile lifetime in reserve.
fn fire_range(arms: &Arms) -> f64 {
    arms.gun
        .or(arms.bomb)
        .map_or(FIRE_RANGE, |weapon| weapon.speed * weapon.life_s * 0.95)
}

/// The same share of the ship's top speed that CRUISE is of CRUISE_TUNED_FOR (400 px/s
/// for a 325 px/s Warbird). The sim caps actual speed.
fn cruise(me: &Me) -> f64 {
    if me.top_speed > 0.0 {
        me.top_speed * (CRUISE / CRUISE_TUNED_FOR)
    } else {
        CRUISE
    }
}

/// The velocity that takes the bot to a point and stops it `stop` pixels short: towards it, at
/// most its cruise speed, slower as it nears.
fn towards(me: &Me, x: f64, y: f64, stop: f64) -> (f64, f64) {
    let dist = distance(me, x, y);
    let left = (dist - stop).max(0.0);
    if dist < 1.0 {
        return (0.0, 0.0);
    }
    let speed = (left * ARRIVE_RATE).min(cruise(me));
    ((x - me.x) / dist * speed, (y - me.y) / dist * speed)
}

/// Brake for a fixed waypoint. Use
/// reverse thrust when already facing the destination, avoiding a half turn.
fn arrive(me: &Me, x: f64, y: f64) -> ShipInput {
    let dist = distance(me, x, y);
    // Aim just inside the waypoint, allowing for whole-pixel positions
    // and the distance covered on the tick braking starts.
    let left = (dist - WAYPOINT_REACHED / 4.0).max(0.0);
    let speed = (2.0 * me.thrust * left).sqrt().min(cruise(me));
    let scale = speed / dist.max(1.0);
    let (wx, wy) = ((x - me.x) * scale, (y - me.y) * scale);
    let heading = bearing(me, x, y);
    if turn(me.heading, heading).abs() <= AIMED {
        let h = me.heading * std::f64::consts::TAU;
        let along = me.vx * h.sin() - me.vy * h.cos();
        if along > speed + me.thrust / 200.0 {
            return ShipInput {
                backward: true,
                ..Default::default()
            };
        }
    }
    fly_at(me, wx, wy, Some(heading))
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

/// Where to fly to catch an enemy: where it will be when the bot gets there, flying at its
/// own top speed, at most [`MAX_LEAD_S`] ahead; where it is when it flies at the bot.
fn intercept(me: &Me, e: &Other) -> (f64, f64) {
    let dist = distance(me, e.x, e.y);
    let speed = e.vx.hypot(e.vy);
    // A velocity not known (NaN or infinite) is no lead.
    if dist < 1.0 || !(speed.is_finite() && speed >= 1.0) {
        return (e.x, e.y);
    }
    let towards_me = (e.vx * (me.x - e.x) + e.vy * (me.y - e.y)) / dist;
    if towards_me > HEAD_ON * speed {
        return (e.x, e.y);
    }
    let own = if me.top_speed > 0.0 {
        me.top_speed
    } else {
        CRUISE
    };
    let t = (dist / (own + speed)).min(MAX_LEAD_S);
    let edge = f64::from(MAP_PIXELS - 1);
    (
        (e.x + e.vx * t).clamp(0.0, edge),
        (e.y + e.vy * t).clamp(0.0, edge),
    )
}

/// Turn to `heading`, and thrust (forward or back) only when facing along the way it needs to
/// change course to fly at velocity `(wx, wy)`.
fn facing(me: &Me, heading: f64, wx: f64, wy: f64) -> ShipInput {
    let (cx, cy) = (wx - me.vx, wy - me.vy);
    let along = (cx.atan2(-cy) / std::f64::consts::TAU).rem_euclid(1.0);
    let needed = cx.hypot(cy) >= MATCHED;
    let mut i = face(me, heading, false);
    i.forward = needed && turn(heading, along).abs() < THRUST_ARC;
    i.backward = needed && turn(heading, along + 0.5).abs() < THRUST_ARC;
    i
}

/// How fast the bot and `e` close, in pixels per second (negative as they part).
fn closing_speed(me: &Me, e: &Other) -> f64 {
    let dist = distance(me, e.x, e.y).max(1.0);
    ((me.vx - e.vx) * (e.x - me.x) + (me.vy - e.vy) * (e.y - me.y)) / dist
}

/// How far from `e` a bot fights: [`CHASE_CLOSE`], plus the distance it needs to brake from
/// the speed they close at, plus up to [`LOW_ENERGY_ROOM`] as its energy runs out below its
/// `reserve` (a share of its maximum).
fn fighting_distance(me: &Me, e: &Other, reserve: f64) -> f64 {
    let closing = closing_speed(me, e);
    let braking = if me.thrust > 0.0 && closing > 0.0 {
        // Near top speed in a head-on pass the enemy contributes to closing speed.
        // Limit braking so we don't reverse too early if it turns away.
        let closing = if me.top_speed > 0.0 && me.vx.hypot(me.vy) >= 0.9 * me.top_speed {
            closing.min(1.35 * me.top_speed)
        } else {
            closing
        };
        closing * closing / (2.0 * me.thrust)
    } else {
        0.0
    };
    let spent = if me.max_energy > 0.0 && reserve > 0.0 {
        ((reserve - me.energy / me.max_energy) / reserve).clamp(0.0, 1.0)
    } else {
        0.0
    };
    CHASE_CLOSE + braking + spent * LOW_ENERGY_ROOM
}

/// The velocity that fights `e` from its fighting distance, flying at `(x, y)` (where it is
/// headed): closer in when further, and backing off when nearer while they still close.
fn hold_range(me: &Me, e: &Other, x: f64, y: f64, reserve: f64) -> (f64, f64) {
    let keep = fighting_distance(me, e, reserve);
    let dist = distance(me, x, y);
    if dist < 1.0 {
        return (0.0, 0.0);
    }
    if dist >= keep || closing_speed(me, e) <= 0.0 {
        return towards(me, x, y, keep);
    }
    let speed = ((dist - keep) * ARRIVE_RATE).max(-cruise(me));
    ((x - me.x) / dist * speed, (y - me.y) / dist * speed)
}

/// Whether reverse thrust is clear of walls for the next [`WALL_LOOK_S`]: the way the ship
/// would go thrusting backwards from its heading (which, while it turns, may not be the way
/// its brain wants to go), drifting on at its velocity and speeding up at its full thrust,
/// with a tile to spare to stop or turn. With its thrust not known (0) it looks only that
/// tile and its drift ahead.
fn reverse_clear(me: &Me, map: &TileMap) -> bool {
    let (s, c) = (me.heading * std::f64::consts::TAU).sin_cos();
    let back = 16.0 + 0.5 * me.thrust * WALL_LOOK_S.powi(2);
    let end = (
        me.x + me.vx * WALL_LOOK_S - s * back,
        me.y + me.vy * WALL_LOOK_S + c * back,
    );
    crate::path::flyable(map, (me.x, me.y), end, me.radius)
}

/// A velocity near `(wx, wy)` that does not carry the ship into a wall in the next
/// [`WALL_LOOK_S`]: the wanted one if the way is clear, else the least turn off it (an eighth,
/// a quarter, then three eighths of a turn, either way) that is clear, else stopping. Backing
/// off a target in reverse, the ship cannot see what is behind it.
fn clear_of_walls(me: &Me, map: &TileMap, wx: f64, wy: f64) -> (f64, f64) {
    // Speeding up evenly from its velocity now to the wanted one.
    let clear = |vx: f64, vy: f64| {
        let ahead = (
            me.x + (me.vx + vx) * 0.5 * WALL_LOOK_S,
            me.y + (me.vy + vy) * 0.5 * WALL_LOOK_S,
        );
        crate::path::flyable(map, (me.x, me.y), ahead, me.radius)
    };
    if wx.hypot(wy) < 1.0 || clear(wx, wy) {
        return (wx, wy);
    }
    for eighths in [1.0, -1.0, 2.0, -2.0, 3.0, -3.0] {
        let (s, c) = (eighths * std::f64::consts::FRAC_PI_4).sin_cos();
        let (vx, vy) = (wx * c - wy * s, wx * s + wy * c);
        if clear(vx, vy) {
            return (vx, vy);
        }
    }
    (0.0, 0.0)
}

/// Whether a bot chasing `e` afterburns: when it is out of range and getting away, the
/// afterburner is faster than the ship, and the bot has energy to spare over its `reserve`
/// (a share of its maximum).
fn burns(me: &Me, e: &Other, reserve: f64, range: f64) -> bool {
    let dist = distance(me, e.x, e.y);
    if dist <= range || me.burner_speed <= 0.0 || me.max_energy <= 0.0 {
        return false;
    }
    let opening = ((e.vx - me.vx) * (e.x - me.x) + (e.vy - me.vy) * (e.y - me.y)) / dist;
    opening > 0.0 && me.energy > me.max_energy * (reserve + BURN_MARGIN)
}

/// Close on an enemy, and fire when it is in front and in range, keeping back `keeps` of its
/// energy ([`fighting_distance`]).
fn attack(me: &Me, e: &Other, keeps: f64) -> ShipInput {
    let heading = bearing(me, e.x, e.y);
    let (ix, iy) = intercept(me, e);
    let (wx, wy) = hold_range(me, e, ix, iy, keeps);
    // Inside its fighting distance it keeps facing the enemy (backing off in
    // reverse); further out it turns to fly where it needs to.
    let mut input = if distance(me, e.x, e.y) < fighting_distance(me, e, keeps) {
        facing(me, heading, wx, wy)
    } else {
        fly_at(me, wx, wy, Some(heading))
    };
    input.afterburner = input.forward && burns(me, e, DEFAULT_RESERVE, FIRE_RANGE);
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
            top_speed: 0.0,
            burner_speed: 0.0,
            thrust: 0.0,
            radius: 14,
            multifire: None,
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
    fn backing_off_checks_the_direction_of_reverse_thrust() {
        let at = Me {
            thrust: 150.0,
            ..warbird(8000.0, 8110.0, 0.0)
        };
        let coming = Other {
            vy: 300.0,
            ..enemy(1, at.x, at.y - 150.0)
        };
        let mut brain = Brain::new(Behaviour::Chase, None).unwrap().with_arms(
            Arms::new(&oss_sim::ArenaSettings::sandbox(), 0, 1, 0),
            AimKnobs::default(),
            1,
        );
        assert!(brain.attack(&at, &coming).backward);
        let mut map = TileMap::empty();
        map.set(500, 510, 1);
        brain = brain.with_map(Arc::new(map), None);
        assert!(!brain.attack(&at, &coming).backward);
        assert!(!reverse_clear(&at, brain.map.as_ref().unwrap()));
        // Turned to face right, it would reverse to the left: a tile there
        // blocks it, and the one below no longer does.
        let right = Me {
            heading: 0.25,
            ..at
        };
        let mut left = TileMap::empty();
        left.set(497, 506, 1);
        assert!(!reverse_clear(&right, &left));
        let mut below = TileMap::empty();
        below.set(500, 510, 1);
        assert!(reverse_clear(&right, &below));
    }

    #[test]
    fn backing_off_with_a_wall_close_behind_it_slides_along_it() {
        // A wall 60 px below the ship, across 40 tiles.
        let mut map = TileMap::empty();
        for x in 480..520 {
            map.set(x, 510, 1);
        }
        let m = me(8000.0, 8100.0, 0.0);
        let (vx, vy) = clear_of_walls(&m, &map, 0.0, 300.0);
        assert!(vy.abs() < 1.0 && vx.abs() > 200.0, "({vx}, {vy})");
        assert!(crate::path::flyable(
            &map,
            (m.x, m.y),
            (m.x + vx * 0.3, m.y + vy * 0.3),
            m.radius
        ));
        // In the open, or going away from the wall, it keeps the way it wants.
        assert_eq!(clear_of_walls(&m, &map, 0.0, -300.0), (0.0, -300.0));
        assert_eq!(
            clear_of_walls(&m, &TileMap::empty(), 0.0, 300.0),
            (0.0, 300.0)
        );
    }

    #[test]
    fn hemmed_in_backing_off_it_stops() {
        // Walls below, left and right, close by.
        let mut map = TileMap::empty();
        for x in 490..512 {
            map.set(x, 504, 1);
        }
        for y in 490..505 {
            map.set(496, y, 1);
            map.set(503, y, 1);
        }
        let m = me(8000.0, 8000.0, 0.0);
        assert_eq!(clear_of_walls(&m, &map, 0.0, 300.0), (0.0, 0.0));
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

    /// A Warbird's speeds: 201 px/s, 325 on afterburner.
    fn warbird(x: f64, y: f64, heading: f64) -> Me {
        Me {
            top_speed: 201.0,
            burner_speed: 325.0,
            ..me(x, y, heading)
        }
    }

    #[test]
    fn cruise_scales_with_ship_speed_in_both_directions() {
        for top_speed in [250.0, 400.0] {
            let at = Me {
                top_speed,
                vx: 100.0,
                thrust: 5.0,
                ..me(0.0, 0.0, 0.0)
            };
            let expected = CRUISE * top_speed / CRUISE_TUNED_FOR;
            assert!((towards(&at, 1000.0, 0.0, 0.0).0 - expected).abs() < 1e-9);
            let e = enemy(1, 50.0, 0.0);
            assert!((hold_range(&at, &e, e.x, e.y, 0.0).0 + expected).abs() < 1e-9);
        }
    }

    #[test]
    fn each_ship_uses_its_own_engine_and_gun() {
        use oss_sim::{ArenaSettings, Pos, Vel, World};
        let mut settings = ArenaSettings::sandbox();
        for (i, s) in settings.ships.iter_mut().enumerate() {
            s.maximum_speed = 2500 + i as u32 * 100;
            s.bullet_speed = 2000 + i as u32 * 100;
            s.maximum_thrust = 15 + i as u32;
        }
        let mut world = World::new(TileMap::empty(), settings, 1);
        for kind in 0..8 {
            let index = world.add_ship(kind as u16, kind, 0);
            world.step(&vec![ShipInput::default(); index + 1]);
            let s = &world.settings.ships[index];
            let ship = &mut world.ships[index];
            ship.pos = Pos::from_pixels(8192, 8192);
            ship.rotation = 10000;
            ship.vel = Vel::from_wire(s.maximum_speed as i32, 0);
            let mut start = Me::in_world(&world, index, 0);
            start.burner_speed = 500.0;
            assert_eq!(
                cruise(&start),
                f64::from(s.maximum_speed) / 10.0 * (CRUISE / CRUISE_TUNED_FOR)
            );
            let arms = Arms::new(&world.settings, kind, 1, 0);
            let reach =
                f64::from(s.bullet_speed) * f64::from(world.settings.bullet_alive_time) / 1000.0;
            assert!((fire_range(&arms) - 0.95 * reach).abs() < 1e-8);
            let mut inputs = vec![ShipInput::default(); index + 1];
            let mut brain = Brain::new(Behaviour::Patrol(vec![(8792, 8192)]), None).unwrap();
            for _ in 0..600 {
                let at = Me::in_world(&world, index, 0);
                assert!(at.x <= 8792.0, "ship {kind} overshot: {at:?}");
                inputs[index] = brain.input(&at, &[]).unwrap();
                world.step(&inputs);
            }
            let at = Me::in_world(&world, index, 0);
            assert!(
                distance(&at, 8792.0, 8192.0) < WAYPOINT_REACHED && at.vx.abs() < 2.0,
                "ship {kind}: {at:?}"
            );
        }
    }

    #[test]
    fn a_gunless_ship_uses_bomb_reach() {
        let settings = oss_sim::ArenaSettings::sandbox();
        let arms = Arms::new(&settings, 1, 0, 1);
        let bomb = arms.bomb.unwrap();
        assert_eq!(fire_range(&arms), bomb.speed * bomb.life_s * 0.95);
    }

    #[test]
    fn warbird_cruises_at_about_400() {
        let settings = oss_sim::ArenaSettings::sandbox();
        let at = Me {
            top_speed: f64::from(settings.ships[0].maximum_speed) / 10.0,
            ..me(0.0, 0.0, 0.0)
        };
        assert!((cruise(&at) - 400.0).abs() < 1.0);
    }

    #[test]
    fn unknown_top_speed_falls_back_to_400() {
        assert_eq!(cruise(&me(0.0, 0.0, 0.0)), 400.0);
    }

    #[test]
    fn a_chasing_bot_flies_at_where_a_crossing_enemy_will_be() {
        // An enemy 1000 px up, crossing to the right at 200 px/s: at 201 px/s the
        // bot gets there in about 2.5 s, so it leads by the most, 2 s (400 px).
        let at = warbird(1000.0, 2000.0, 0.0);
        let e = Other {
            vx: 200.0,
            ..enemy(1, 1000.0, 1000.0)
        };
        let (x, y) = intercept(&at, &e);
        assert!(
            (x - 1400.0).abs() < 1e-6 && (y - 1000.0).abs() < 1e-6,
            "{x},{y}"
        );
        // Nearer, it leads by less: 300 px away, 300 / 401 of a second.
        let e = Other {
            vx: 200.0,
            ..enemy(1, 1000.0, 1700.0)
        };
        let (x, _) = intercept(&at, &e);
        assert!((x - (1000.0 + 200.0 * 300.0 / 401.0)).abs() < 1e-6, "{x}");
        // Its heading leads too: it turns right of straight up.
        let i = attack(
            &at,
            &Other {
                vx: 200.0,
                ..enemy(1, 1000.0, 1000.0)
            },
            DEFAULT_RESERVE,
        );
        assert!(i.right && !i.left, "{i:?}");
    }

    #[test]
    fn a_bot_backs_off_in_reverse_from_an_enemy_closing_in_still_facing_it_and_firing() {
        // Facing an enemy 150 px up, which flies at it at 300 px/s: too fast to stop
        // inside CHASE_CLOSE, so it thrusts backwards, keeps its heading, and fires.
        let at = Me {
            thrust: 150.0,
            ..warbird(1000.0, 2000.0, 0.0)
        };
        let coming = Other {
            vy: 300.0,
            ..enemy(1, 1000.0, 1850.0)
        };
        assert!(fighting_distance(&at, &coming, DEFAULT_RESERVE) > 400.0);
        let i = attack(&at, &coming, DEFAULT_RESERVE);
        assert!(i.backward && !i.forward, "{i:?}");
        assert!(!i.left && !i.right, "it keeps facing it: {i:?}");
        assert!(i.gun, "{i:?}");
        // The same enemy at rest is held at CHASE_CLOSE: no backing off from it.
        let still = enemy(1, 1000.0, 1850.0);
        assert_eq!(fighting_distance(&at, &still, DEFAULT_RESERVE), CHASE_CLOSE);
        assert!(!attack(&at, &still, DEFAULT_RESERVE).backward);
    }

    #[test]
    fn a_bot_low_on_energy_fights_from_further_off() {
        let e = enemy(1, 1000.0, 1000.0);
        let full = warbird(1000.0, 2000.0, 0.0);
        let at_reserve = Me {
            energy: 300.0,
            ..full
        };
        let low = Me {
            energy: 150.0,
            ..full
        };
        let empty = Me {
            energy: 0.0,
            ..full
        };
        let d = |m: &Me| fighting_distance(m, &e, DEFAULT_RESERVE);
        assert_eq!(d(&full), CHASE_CLOSE);
        assert_eq!(d(&at_reserve), CHASE_CLOSE);
        assert!(d(&low) > CHASE_CLOSE && d(&low) < d(&empty), "{}", d(&low));
        assert_eq!(d(&empty), CHASE_CLOSE + LOW_ENERGY_ROOM);
        // Keeping nothing back (a brain without goals), it fights as close at any energy.
        assert_eq!(fighting_distance(&empty, &e, 0.0), CHASE_CLOSE);
    }

    #[test]
    fn a_target_whose_velocity_is_not_known_is_not_led() {
        let at = warbird(1000.0, 2000.0, 0.0);
        let e = Other {
            vx: f64::NAN,
            ..enemy(1, 1000.0, 1000.0)
        };
        assert_eq!(intercept(&at, &e), (1000.0, 1000.0));
        let e = Other {
            vy: f64::INFINITY,
            ..enemy(1, 1000.0, 1000.0)
        };
        assert_eq!(intercept(&at, &e), (1000.0, 1000.0));
    }

    #[test]
    fn a_chasing_bot_flies_straight_at_an_enemy_coming_at_it_or_at_rest() {
        let at = warbird(1000.0, 2000.0, 0.0);
        let coming = Other {
            vx: 50.0,
            vy: 200.0,
            ..enemy(1, 1000.0, 1000.0)
        };
        assert_eq!(intercept(&at, &coming), (1000.0, 1000.0));
        assert_eq!(intercept(&at, &enemy(1, 1000.0, 1000.0)), (1000.0, 1000.0));
    }

    #[test]
    fn a_chasing_bot_afterburns_only_after_an_enemy_getting_away_with_energy_to_spare() {
        let at = warbird(1000.0, 2000.0, 0.0);
        let away = Other {
            vy: -200.0,
            ..enemy(1, 1000.0, 1000.0)
        };
        let i = attack(&at, &away, DEFAULT_RESERVE);
        assert!(i.forward && i.afterburner, "{i:?}");
        // Not when the enemy comes back, nor in range, nor low on energy, nor
        // when the afterburner is no faster, nor when not thrusting.
        let back = Other { vy: 200.0, ..away };
        assert!(!attack(&at, &back, DEFAULT_RESERVE).afterburner);
        let near = Other { y: 1500.0, ..away };
        assert!(!attack(&at, &near, DEFAULT_RESERVE).afterburner);
        let low = Me {
            energy: 450.0,
            ..at
        };
        assert!(!attack(&low, &away, DEFAULT_RESERVE).afterburner);
        let unknown = me(1000.0, 2000.0, 0.0);
        assert!(!attack(&unknown, &away, DEFAULT_RESERVE).afterburner);
        let turned = warbird(1000.0, 2000.0, 0.5);
        let i = attack(&turned, &away, DEFAULT_RESERVE);
        assert!(!i.forward && !i.afterburner, "{i:?}");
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

    fn blip(pid: i16, x: f64, y: f64) -> Blip {
        Blip { pid, x, y }
    }

    #[test]
    fn a_chasing_bot_stops_hunting_when_the_enemy_leaves_radar_range() {
        use crate::perception::{Knobs, Perception};
        use oss_session::RemotePosition;

        let mut p = Perception::new(
            Knobs {
                radar_px: 500.0,
                ..Knobs::machine()
            },
            1,
        );
        p.report(
            2,
            1,
            0,
            &RemotePosition {
                x: 8300,
                y: 8400,
                ..Default::default()
            },
            0,
            0.0,
        );
        p.advance(0.0);
        let mut brain = Brain::new(Behaviour::Chase, None).expect("brain");
        let at = me(8000.0, 8000.0, 0.0);
        brain.set_radar(p.radar(at.x, at.y, at.freq, 0.0));
        assert!(brain.input(&at, &[]).is_some(), "hunts at the radius");

        let away = me(7999.0, 8000.0, 0.0);
        let radar = p.radar(away.x, away.y, away.freq, 0.0);
        assert!(radar.is_empty());
        brain.set_radar(radar);
        let others = p.others(away.x, away.y, away.freq, 0.0);
        assert!(others.is_empty(), "machine awareness respects the radius");
        assert!(brain.input(&away, &others).is_none(), "roams again");
    }

    #[test]
    fn a_chasing_bot_with_no_enemy_in_view_hunts_the_nearest_on_its_radar() {
        for goals in [false, true] {
            let mut b = Brain::new(Behaviour::Chase, None).expect("brain");
            if goals {
                b = b.with_goals(None);
            }
            let at = me(8000.0, 8000.0, 0.0);
            assert!(
                b.clone().input(&at, &[]).is_none(),
                "nothing on its radar: it roams"
            );
            // 4000 px south, and 3000 px east.
            b.set_radar(vec![blip(2, 8000.0, 12000.0), blip(3, 11000.0, 8000.0)]);
            let low = Me {
                energy: 100.0,
                ..at
            };
            assert!(
                b.clone().input(&low, &[]).is_none(),
                "goals {goals}: low on energy, it recharges first"
            );
            let i = b.input(&at, &[]).expect("it hunts");
            assert!(i.right && !i.left, "goals {goals}: turns east: {i:?}");
            let i = b.input(&me(8000.0, 8000.0, 0.25), &[]).expect("hunts");
            assert!(
                i.forward && !i.gun && !i.afterburner,
                "goals {goals}: cruises there: {i:?}"
            );
            // A little nearer is not enough to change its mind, even when it
            // chooses again (moving on meanwhile, so as not to be stuck)...
            b.set_radar(vec![blip(2, 8000.0, 10900.0), blip(3, 11000.0, 8000.0)]);
            for t in 0..HUNT_TICKS {
                let i = b.input(&me(8000.0 + f64::from(t), 8000.0, 0.25), &[]);
                let i = i.expect("hunts");
                assert!(!i.left && !i.right, "goals {goals}: {t}: {i:?}");
            }
            // ...but much nearer is, once it chooses again.
            b.set_radar(vec![blip(2, 8000.0, 10000.0), blip(3, 11000.0, 8000.0)]);
            let turned = (0..=HUNT_TICKS).find(|&t| {
                let i = b.input(&me(8000.0, 8000.0 - f64::from(t), 0.25), &[]);
                i.expect("hunts").right
            });
            assert!(turned.is_some(), "goals {goals}: turns south");
        }
    }

    /// A wall down x = 8192..8208 px from y = 7680 to 8320, with a slit at
    /// y = 8000..8016 a shot or a look gets through but a ship doesn't.
    fn slit_wall() -> (Arc<TileMap>, Arc<PathGrid>) {
        let mut m = TileMap::empty();
        for y in 480..520 {
            if y != 500 {
                m.set(512, y, 1);
            }
        }
        let grid = Arc::new(PathGrid::new(&m, crate::goals::SHIP_RADIUS));
        (Arc::new(m), grid)
    }

    #[test]
    fn of_two_enemies_it_goes_for_the_nearer_to_fly_to() {
        let (map, grid) = slit_wall();
        let at = me(8000.0, 8008.0, 0.0);
        // 400 px east through the slit, but a long way round to fly; and
        // 600 px west in the open.
        let behind = enemy(2, 8400.0, 8008.0);
        let open = enemy(3, 7400.0, 8008.0);
        // Without goals it attacks the one nearer to fly to.
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(map.clone(), Some(grid.clone()));
        let i = b.input(&at, &[behind, open]).expect("input");
        assert!(i.left && !i.right, "turns west: {i:?}");
        // With goals, it engages it.
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_goals(Some(map.clone()))
            .with_map(map.clone(), Some(grid.clone()));
        b.input(&at, &[behind, open]);
        assert_eq!(b.goal(), Some(Goal::Engage(3)));
        // On its radar alike: it hunts the one nearer to fly to.
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(map.clone(), Some(grid));
        b.set_radar(vec![blip(2, 8400.0, 8008.0), blip(3, 7400.0, 8008.0)]);
        let i = b.input(&at, &[]).expect("hunts");
        assert!(i.left && !i.right, "turns west: {i:?}");
        // Without routes, it hunts no one behind a wall: it would only push
        // on the wall.
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_goals(Some(map));
        b.set_radar(vec![blip(2, 8400.0, 8008.0)]);
        assert!(b.input(&at, &[]).is_none(), "it walks at random");
    }

    #[test]
    fn it_hunts_no_one_resting_in_a_safe_zone() {
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(safe_square(), None);
        let at = me(6000.0, 8160.0, 0.0);
        // In the safe square 2160 px east; and 3000 px north, outside it.
        b.set_radar(vec![blip(2, 8160.0, 8160.0)]);
        assert!(b.clone().input(&at, &[]).is_none(), "no one to hunt");
        b.set_radar(vec![blip(2, 8160.0, 8160.0), blip(3, 6000.0, 5160.0)]);
        let i = b.input(&at, &[]).expect("hunts");
        assert!(i.forward && !i.left && !i.right, "flies north: {i:?}");
    }

    #[test]
    fn a_bot_pushing_on_a_wall_for_a_second_backs_off_then_goes_again() {
        // A wall just east of it, at x = 8016..8032 px.
        let mut m = TileMap::empty();
        for y in 490..510 {
            m.set(501, y, 1);
        }
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(Arc::new(m), None);
        // Facing east at an enemy beyond it, and going nowhere.
        let at = me(8000.0, 8000.0, 0.25);
        let target = enemy(2, 8600.0, 8000.0);
        for t in 0..STUCK_TICKS - 1 {
            let i = b.input(&at, &[target]).expect("input");
            assert!(i.forward && !i.backward, "tick {t}: pushes on: {i:?}");
        }
        for t in 0..BACK_TICKS {
            let i = b.input(&at, &[target]).expect("input");
            assert!(
                i.backward && !i.forward && !i.left && !i.right,
                "tick {t}: backs off: {i:?}"
            );
        }
        let i = b.input(&at, &[target]).expect("input");
        assert!(i.forward && !i.backward, "then goes again: {i:?}");
        // Holding its ground in the open, with no wall near, is not stuck.
        let mut b = Brain::new(Behaviour::Chase, None)
            .expect("brain")
            .with_map(Arc::new(TileMap::empty()), None);
        for t in 0..3 * STUCK_TICKS {
            let i = b.input(&at, &[target]).expect("input");
            assert!(i.forward && !i.backward, "tick {t}: {i:?}");
        }
        // A bot that gets somewhere is never stuck, however long it thrusts.
        let mut b = Brain::new(Behaviour::Chase, None).expect("brain");
        for t in 0..200 {
            let m = me(8000.0 + f64::from(t) * 2.0, 8000.0, 0.25);
            let i = b.input(&m, &[target]).expect("input");
            assert!(i.forward && !i.backward, "tick {t}: {i:?}");
        }
    }

    /// Held at `at` (going nowhere), `b` pushes on for [`STUCK_TICKS`], backs
    /// off for [`BACK_TICKS`], then pushes on again.
    fn backs_off_then_pushes_on(b: &mut Brain, at: &Me, what: &str) {
        for t in 0..STUCK_TICKS - 1 {
            let i = b.input(at, &[]).expect("input");
            assert!(
                i.forward && !i.backward,
                "{what}: tick {t}: pushes on: {i:?}"
            );
        }
        for t in 0..BACK_TICKS {
            let i = b.input(at, &[]).expect("input");
            assert!(
                i.backward && !i.forward && !i.left && !i.right,
                "{what}: tick {t}: backs off: {i:?}"
            );
        }
        let i = b.input(at, &[]).expect("input");
        assert!(i.forward && !i.backward, "{what}: then goes on: {i:?}");
    }

    #[test]
    fn a_patrol_stuck_on_a_wall_backs_off_and_carries_on_to_the_same_waypoint() {
        // A wall just east of it, at x = 8016..8032 px, and its waypoint beyond.
        let mut m = TileMap::empty();
        for y in 490..510 {
            m.set(501, y, 1);
        }
        let m = Arc::new(m);
        let at = me(8000.0, 8000.0, 0.25);
        for goals in [false, true] {
            let points = vec![(8600, 8000), (8600, 9000)];
            let mut b = Brain::new(Behaviour::Patrol(points), None)
                .expect("brain")
                .with_map(m.clone(), None);
            if goals {
                b = b.with_goals(Some(m.clone()));
            }
            backs_off_then_pushes_on(&mut b, &at, &format!("patrol, goals {goals}"));
            assert_eq!(b.waypoint(), 0, "goals {goals}: still bound for the first");
        }
    }

    #[test]
    fn a_guard_stuck_on_a_wall_on_its_way_home_backs_off_and_goes_home() {
        // Its region round tile (100, 100); it is below it, facing up, with a
        // wall just above it (tiles 95..=105 on row 186, y = 2976..2992 px).
        let tiles: Vec<(u32, u32)> = (99..=101)
            .flat_map(|x| (99..=101).map(move |y| (x, y)))
            .collect();
        let level = map_with(&[("Gate", &tiles)]);
        let mut m = TileMap::empty();
        for x in 95..=105 {
            m.set(x, 186, 1);
        }
        let m = Arc::new(m);
        let at = me(1608.0, 3008.0, 0.0);
        for goals in [false, true] {
            let mut b = Brain::new(Behaviour::Guard("Gate".into()), Some(&level))
                .expect("brain")
                .with_map(m.clone(), None);
            if goals {
                b = b.with_goals(Some(m.clone()));
            }
            backs_off_then_pushes_on(&mut b, &at, &format!("guard, goals {goals}"));
        }
    }

    #[test]
    fn items_toggle_multifire_only_when_crossing_range() {
        let mut w = oss_sim::World::new(TileMap::empty(), oss_sim::ArenaSettings::sandbox(), 1);
        w.add_ship(1, 0, 0);
        w.ships[0].caps &= !oss_sim::cap::MULTIFIRE;
        let mut brain = Brain::new(Behaviour::Chase, None).unwrap().with_arms(
            Arms::new(&w.settings, 0, 1, 0),
            AimKnobs::default(),
            1,
        );
        let mut toggle = |w: &oss_sim::World, distance| {
            let me = Me::in_world(w, 0, 0);
            brain
                .input(&me, &[enemy(2, me.x, me.y - distance)])
                .unwrap()
                .toggle_multifire
        };
        assert!(!toggle(&w, 400.0));
        w.ships[0].caps |= oss_sim::cap::MULTIFIRE;
        assert!(!toggle(&w, 60.0));
        assert!(toggle(&w, 400.0));
        w.ships[0].multifire = true;
        assert!(!toggle(&w, 400.0));
        assert!(toggle(&w, 60.0));
    }
}
