//! Aiming and firing: lead aim, fire discipline and weapon choice.
//!
//! A shot leaves the ship along one of its 40 headings (the ship's rotation,
//! rounded down to a fortieth of a turn), at the weapon's speed plus the
//! ship's own velocity. So the brain works out where the target will be when
//! a shot could reach it, turns to the heading nearest that point, and fires
//! only when a shot along the heading it has now would pass close enough to
//! hit. It solves `|p + d(t)| = s·t`, where `p` is the target's position
//! from the bot, `d(t)` how far it moves in `t` relative to the bot (keeping
//! its speed while its velocity turns at the rate its reports show: its
//! acceleration across its path), and `s` the weapon's speed.
//!
//! Firing is held back below a hit-chance threshold and while energy would
//! fall under a reserve, and the weapon is chosen by expected damage per
//! energy at the range. Each of these is a knob ([`AimKnobs`]), for the skill
//! levels to set.
//!
//! With the map, it takes no straight shot at a target out of sight behind a
//! wall. Where the shots bounce (bouncing bullets, or bombs with `BombBounceCount`), the brain
//! with the target out of sight tries each of the 40 headings, flying the shot
//! off the walls as the simulation does (each axis reflected as it enters a
//! solid tile), up to the `bounces` knob's number of bounces, and takes the
//! one that passes nearest the target.

use crate::behave::{Me, Other};
use oss_sim::fixed::Rng;
use oss_sim::{ArenaSettings, Fired, TileMap, fire_cost};

/// Headings a shot can leave along.
pub const HEADINGS: f64 = 40.0;
/// A target's radius when its ship is not known, in pixels (a warbird's).
pub const TARGET_RADIUS: f64 = 14.0;
/// How much farther than the target's radius a predicted miss may be and
/// still count, in pixels: reports are 100 ms apart, so where a target is is
/// never exact.
pub const TOLERANCE: f64 = 6.0;
/// How long a target is predicted to keep turning, in seconds.
pub const TURN_HOLD_S: f64 = 0.5;
/// The least hit chance worth a shot.
pub const MIN_CHANCE: f64 = 0.12;
/// A shot's chance halves for each this many seconds it is in flight: the
/// longer it flies, the more the target can turn away.
pub const CHANCE_HALF_S: f64 = 1.0;
/// A bomb is not fired when the bot would be nearer where it goes off than
/// its blast plus this, in pixels, so the bot is not caught in it.
pub const BOMB_SAFE: f64 = 64.0;

/// Which weapons a bot uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weapons {
    /// Guns only.
    Gun,
    /// Guns, and bombs when no gun shot is good.
    GunBombs,
    /// The weapon with the most expected damage per energy at the range.
    Value,
}

impl Weapons {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "gun" => Some(Self::Gun),
            "gun,bombs" | "gun+bombs" | "all" => Some(Self::GunBombs),
            "value" => Some(Self::Value),
            _ => None,
        }
    }
}

/// How well a bot aims and when it fires.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimKnobs {
    /// Error added to each shot's aim, in headings (1 is 9°): each shot is
    /// aimed off by up to this much either way.
    pub aim_error: f64,
    /// How much of the computed lead it uses, 0 to 1.
    pub lead: f64,
    /// Whether the lead follows the target's estimated turn (its
    /// acceleration across its path); without, it leads in a straight line.
    pub accel: bool,
    /// Energy kept back, as a share of the maximum.
    pub reserve: f64,
    pub weapons: Weapons,
    /// How many wall bounces a bounce shot may make, 0 to 2 (0: none).
    pub bounces: u8,
}

impl Default for AimKnobs {
    /// Full lead, no added error, a third of the energy kept back, and the
    /// weapon chosen by value.
    fn default() -> Self {
        Self {
            aim_error: 0.0,
            lead: 1.0,
            accel: true,
            reserve: 0.3,
            weapons: Weapons::Value,
            bounces: 2,
        }
    }
}

impl AimKnobs {
    /// The knob names [`AimKnobs::set`] takes.
    pub const NAMES: [&str; 6] = [
        "aim_error",
        "lead",
        "accel",
        "reserve",
        "weapons",
        "bounces",
    ];

    /// Sets the knob `key` from `value`: `aim_error` in headings (0–5),
    /// `lead` and `reserve` as shares (0–1), `accel` `on` or `off`,
    /// `weapons` `gun`, `gun,bombs` or `value`, and `bounces` 0 to 2.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let share = |max: f64| {
            value
                .parse::<f64>()
                .ok()
                .filter(|v| (0.0..=max).contains(v))
                .ok_or_else(|| format!("{key} must be 0 to {max}"))
        };
        match key {
            "aim_error" => self.aim_error = share(5.0)?,
            "lead" => self.lead = share(1.0)?,
            "bounces" => {
                self.bounces = value
                    .parse()
                    .ok()
                    .filter(|b| *b <= 2)
                    .ok_or("bounces must be 0 to 2")?
            }
            "reserve" => self.reserve = share(1.0)?,
            "accel" => {
                self.accel = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err("accel must be on or off".into()),
                }
            }
            "weapons" => {
                self.weapons =
                    Weapons::parse(value).ok_or("weapons must be gun, gun,bombs or value")?
            }
            _ => return Err(format!("no aim knob {key}")),
        }
        Ok(())
    }
}

/// What a weapon does, for the bot's ship.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weapon {
    /// Side shot angle in radians, zero for single fire.
    pub spread: f64,
    /// Pixels per second.
    pub speed: f64,
    /// Seconds a shot lives.
    pub life_s: f64,
    /// Energy points per shot.
    pub cost: f64,
    /// Damage to a ship hit (at the centre of a bomb's blast).
    pub damage: f64,
    /// A bomb's blast radius, in pixels; 0 for a bullet.
    pub blast: f64,
    /// Wall bounces a shot makes before it ends on a wall (`u8::MAX` for
    /// bouncing bullets, which bounce until they die).
    pub bounces: u8,
}

/// A dodge by one ship width clears the centre bullet. Use that lateral
/// offset of a side bullet as the centre of the switching band.
const DODGE_ROOM: f64 = 2.0 * TARGET_RADIUS;
// Keep the current mode within 10% of that offset to avoid toggling on range jitter.
const MULTIFIRE_ON: f64 = 1.1 * DODGE_ROOM;
const MULTIFIRE_OFF: f64 = 0.9 * DODGE_ROOM;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Multifire {
    on: bool,
    spread: f64,
    cost: f64,
}

impl Multifire {
    pub fn available(ship: &oss_sim::Ship, s: &oss_sim::ShipSettings) -> Option<Self> {
        if !ship.has(oss_sim::cap::MULTIFIRE) || ship.guns == 0 || s.multi_fire_angle == 0 {
            return None;
        }
        let shot = Fired::Bullet {
            level: ship.guns - 1,
            multifire: true,
        };
        Some(Self {
            on: ship.multifire,
            spread: (f64::from(s.multi_fire_angle) / 111.0).to_radians(),
            cost: f64::from(fire_cost(s, shot)) / 1000.0,
        })
    }

    pub fn toggle(self, dist: f64) -> bool {
        let offset = dist * self.spread.sin();
        if self.on {
            offset < MULTIFIRE_OFF
        } else {
            offset > MULTIFIRE_ON
        }
    }
}

/// The weapons of the bot's ship, read from the arena's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arms {
    pub gun: Option<Weapon>,
    pub bomb: Option<Weapon>,
}

impl Arms {
    /// The weapons of ship `kind` (0–7) at gun level `guns` and bomb level
    /// `bombs` (1 is level 1; 0 is none).
    pub fn new(settings: &ArenaSettings, kind: u8, guns: u8, bombs: u8) -> Self {
        let s = &settings.ships[usize::from(kind.min(7))];
        let a = settings;
        let points = |f: Fired| f64::from(fire_cost(s, f)) / 1000.0;
        let gun = (guns > 0).then(|| {
            let level = guns - 1;
            Weapon {
                spread: 0.0,
                speed: f64::from(s.bullet_speed) / 10.0,
                life_s: f64::from(a.bullet_alive_time) / 100.0,
                cost: points(Fired::Bullet {
                    level,
                    multifire: false,
                }),
                damage: f64::from(
                    a.bullet_damage_level + a.bullet_damage_upgrade * u32::from(level),
                ),
                blast: 0.0,
                bounces: 0,
            }
        });
        let bomb = (bombs > 0).then(|| {
            let level = bombs - 1;
            Weapon {
                spread: 0.0,
                speed: f64::from(s.bomb_speed) / 10.0,
                life_s: f64::from(a.bomb_alive_time) / 100.0,
                cost: points(Fired::Bomb { level }),
                damage: f64::from(a.bomb_damage_level),
                blast: f64::from(a.bomb_explode_pixels * (1 + u32::from(level))),
                bounces: s.bomb_bounce_count,
            }
        });
        Self {
            gun: gun.filter(|w| w.speed > 0.0 && w.life_s > 0.0),
            bomb: bomb.filter(|w| w.speed > 0.0 && w.life_s > 0.0),
        }
    }

    /// With bouncing bullets (the prize), or without.
    pub fn bouncing(mut self, on: bool) -> Self {
        if let Some(g) = &mut self.gun {
            g.bounces = if on { u8::MAX } else { 0 };
        }
        self
    }
}

/// A shot the bot could take now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chance {
    /// Seconds until it is nearest the target.
    pub time_s: f64,
    /// How far it passes from the target's centre, in pixels.
    pub miss: f64,
    /// Its chance to hit, 0 to 1.
    pub chance: f64,
}

/// The direction (0–39) a ship with `heading` (turns) fires along.
pub fn direction(heading: f64) -> u8 {
    ((heading.rem_euclid(1.0) * HEADINGS).floor() as u8) % 40
}

/// The heading, in turns, to hold to fire along `direction`: the middle of
/// its fortieth, so a little drift does not change it.
pub fn holding(direction: u8) -> f64 {
    (f64::from(direction) + 0.5) / HEADINGS
}

/// A unit vector along `direction` (0 is up, clockwise; y grows down).
fn best_ray(w: &Weapon, direction: u8, trace: impl Fn((f64, f64)) -> (Chance, u8)) -> (Chance, u8) {
    let t = f64::from(direction) / HEADINGS * std::f64::consts::TAU;
    let mut best = trace((t.sin(), -t.cos()));
    if w.spread > 0.0 {
        for side in [t - w.spread, t + w.spread] {
            let shot = trace((side.sin(), -side.cos()));
            if shot.0.chance > best.0.chance {
                best = shot;
            }
        }
    }
    best
}

/// Where the bot predicts `e` will be `t` seconds from now, relative to
/// where a shot fired now would be carried by the bot's own velocity: the
/// target keeps its speed while its velocity turns at its estimated rate
/// (with `accel`), and `lead` of that motion is taken into account.
fn predict(me: &Me, e: &Other, knobs: &AimKnobs, t: f64) -> (f64, f64) {
    let w = if knobs.accel { e.turn } else { 0.0 };
    let (dx, dy, _, _) = arc(e.vx, e.vy, w, t);
    let l = knobs.lead.clamp(0.0, 1.0);
    (
        e.x - me.x + l * (dx - me.vx * t),
        e.y - me.y + l * (dy - me.vy * t),
    )
}

/// How far a ship moving at `(vx, vy)` goes in `t` seconds if its velocity
/// turns at `turn` radians per second for at most [`TURN_HOLD_S`] and then
/// goes straight on (players do not hold a turn for long), and its velocity
/// then: `(dx, dy, vx, vy)`. Positive `turn` turns `(vx, vy)` towards
/// `(-vy, vx)`.
pub fn arc(vx: f64, vy: f64, turn: f64, t: f64) -> (f64, f64, f64, f64) {
    let held = t.clamp(0.0, TURN_HOLD_S);
    // The integral of the velocity turned at w: sin(wt)/w along it, and
    // (1 - cos(wt))/w across it; then straight on at the turned velocity.
    let (along, across) = if (turn * held).abs() < 1e-6 {
        (held, turn * held * held / 2.0)
    } else {
        (
            (turn * held).sin() / turn,
            (1.0 - (turn * held).cos()) / turn,
        )
    };
    let (c, s) = ((turn * held).cos(), (turn * held).sin());
    let (ux, uy) = (vx * c - vy * s, vy * c + vx * s);
    let rest = (t - held).max(0.0);
    (
        vx * along - vy * across + ux * rest,
        vy * along + vx * across + uy * rest,
        ux,
        uy,
    )
}

/// The heading (turns) to aim at to hit `e` with `w`, or `None` if no shot
/// can reach it within the weapon's life.
pub fn lead_heading(me: &Me, e: &Other, w: &Weapon, knobs: &AimKnobs) -> Option<f64> {
    // Solve |predict(t)| = s t by fixed-point steps from the time a shot
    // takes to where it is now. It converges while the shot is faster than
    // the target closes or opens the range.
    let s = w.speed;
    let mut t = {
        let (x, y) = predict(me, e, knobs, 0.0);
        x.hypot(y) / s
    };
    for _ in 0..12 {
        let (x, y) = predict(me, e, knobs, t);
        let next = x.hypot(y) / s;
        if (next - t).abs() < 1e-4 {
            t = next;
            break;
        }
        t = next;
    }
    if !(t.is_finite() && t <= w.life_s) {
        return None;
    }
    let (x, y) = predict(me, e, knobs, t);
    Some((x.atan2(-y) / std::f64::consts::TAU).rem_euclid(1.0))
}

/// A shot with `w` along `direction`, now, at `e`, as the bot predicts it.
pub fn chance(me: &Me, e: &Other, w: &Weapon, direction: u8, knobs: &AimKnobs) -> Chance {
    best_ray(w, direction, |u| (along(me, e, w, u, knobs), 0)).0
}

fn along(me: &Me, e: &Other, w: &Weapon, u: (f64, f64), knobs: &AimKnobs) -> Chance {
    // How far the shot is from the target at time t (the shot carries the
    // bot's velocity, which `predict` already takes off).
    let dist2 = |t: f64| {
        let (x, y) = predict(me, e, knobs, t);
        let (mx, my) = (w.speed * u.0 * t - x, w.speed * u.1 * t - y);
        mx * mx + my * my
    };
    // The closest approach along the (curved) path: the best of a coarse
    // scan over the shot's life, then narrowed between its neighbours.
    const STEPS: u32 = 32;
    let step = w.life_s / f64::from(STEPS);
    let k = (0..=STEPS)
        .min_by(|&i, &j| dist2(f64::from(i) * step).total_cmp(&dist2(f64::from(j) * step)))
        .unwrap_or(0);
    let (mut lo, mut hi) = (
        (f64::from(k) - 1.0).max(0.0) * step,
        (f64::from(k) + 1.0).min(f64::from(STEPS)) * step,
    );
    for _ in 0..20 {
        let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if dist2(m1) <= dist2(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    let t = (lo + hi) / 2.0;
    let miss = dist2(t).sqrt();
    let reach = TARGET_RADIUS + TOLERANCE + w.blast / 2.0;
    let near = (1.0 - miss / reach).clamp(0.0, 1.0);
    let flight = 0.5f64.powf(t / CHANCE_HALF_S);
    Chance {
        time_s: t,
        miss,
        chance: near.sqrt() * flight,
    }
}

/// The longest a bounce shot is flown, in seconds: further, it is a long
/// shot anyway ([`CHANCE_HALF_S`]).
pub const BOUNCE_HORIZON_S: f64 = 2.0;
/// How far short of the target the bot checks its sight of it, in pixels: a
/// target estimated just past a wall it bounces off is still in sight.
pub const WALL_SLACK: f64 = 48.0;

/// The chance a bounce shot needs for the bot to turn its aim to it from
/// the target's lead (where the target may come into sight).
pub const BOUNCE_TURN_CHANCE: f64 = 0.3;

/// A shot with `w` along `direction`, now, at `e`, flown on `map` as the
/// simulation flies it: each axis reflected as it enters a solid tile, up to
/// `bounces` times, and ended at the next wall. Its chance, and the bounces
/// it made before it came nearest the target.
#[allow(clippy::too_many_arguments)]
pub fn traced(
    map: &TileMap,
    me: &Me,
    e: &Other,
    w: &Weapon,
    direction: u8,
    knobs: &AimKnobs,
    bounces: u8,
    horizon_s: f64,
) -> (Chance, u8) {
    best_ray(w, direction, |u| {
        trace_ray(map, me, e, w, u, knobs, bounces, horizon_s)
    })
}

#[allow(clippy::too_many_arguments)]
fn trace_ray(
    map: &TileMap,
    me: &Me,
    e: &Other,
    w: &Weapon,
    u: (f64, f64),
    knobs: &AimKnobs,
    bounces: u8,
    horizon_s: f64,
) -> (Chance, u8) {
    let (mut x, mut y) = (me.x, me.y);
    let (mut vx, mut vy) = (w.speed * u.0 + me.vx, w.speed * u.1 + me.vy);
    // Steps short enough not to pass through a tile.
    let dt = (8.0 / vx.hypot(vy).max(1.0)).min(0.01);
    let reach = TARGET_RADIUS + TOLERANCE + w.blast / 2.0;
    let solid = |x: f64, y: f64| map.is_solid((x / 16.0).floor() as i32, (y / 16.0).floor() as i32);
    let (mut used, mut t) = (0u8, 0.0);
    let (mut miss, mut at, mut by) = (f64::INFINITY, 0.0, 0u8);
    let end = horizon_s.min(w.life_s);
    while t < end {
        t += dt;
        let nx = x + vx * dt;
        if solid(nx, y) {
            if used >= bounces {
                break;
            }
            vx = -vx;
            used += 1;
        } else {
            x = nx;
        }
        let ny = y + vy * dt;
        if solid(x, ny) {
            if used >= bounces {
                break;
            }
            vy = -vy;
            used += 1;
        } else {
            y = ny;
        }
        // Where the target is then (`predict` takes the bot's own motion off).
        let (px, py) = predict(me, e, knobs, t);
        let d = (x - (me.x + px + me.vx * t)).hypot(y - (me.y + py + me.vy * t));
        if d < miss {
            (miss, at, by) = (d, t, used);
        }
        if d < TARGET_RADIUS {
            // It hits here.
            break;
        }
    }
    let near = (1.0 - miss / reach).clamp(0.0, 1.0);
    let flight = 0.5f64.powf(at / CHANCE_HALF_S);
    (
        Chance {
            time_s: at,
            miss,
            chance: near.sqrt() * flight,
        },
        by,
    )
}

/// The best bounce shot at `e` with `w`, of up to `bounces` bounces: its
/// direction and chance. Only shots that bounce before they reach it.
pub fn bounce_shot(
    map: &TileMap,
    me: &Me,
    e: &Other,
    w: &Weapon,
    knobs: &AimKnobs,
    bounces: u8,
) -> Option<(u8, Chance)> {
    (0..HEADINGS as u8)
        .filter_map(|d| {
            let (c, by) = traced(map, me, e, w, d, knobs, bounces, BOUNCE_HORIZON_S);
            (by > 0 && c.chance >= MIN_CHANCE).then_some((d, c))
        })
        .max_by(|a, b| a.1.chance.total_cmp(&b.1.chance))
}

/// How a bot fires at `e` this tick: the heading to turn to (with its aim
/// error), and whether to fire the gun or a bomb along the heading it has.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Firing {
    pub heading: Option<f64>,
    pub gun: bool,
    pub bomb: bool,
    pub toggle_multifire: bool,
}

/// Aims at `e` and decides what to fire. `error` is this shot's aim error
/// in headings (drawn by [`Aim`]). With the `map` and the target out of
/// sight behind a wall, it takes no straight shot, and looks for a bounce
/// shot.
pub fn fire(
    me: &Me,
    e: &Other,
    arms: &Arms,
    knobs: &AimKnobs,
    error: f64,
    map: Option<&TileMap>,
) -> Firing {
    let dist = (e.x - me.x).hypot(e.y - me.y);
    let mut arms = *arms;
    let mut toggle = false;
    if let (Some(m), Some(gun)) = (me.multifire, &mut arms.gun) {
        toggle = m.toggle(dist);
        if m.on != toggle {
            gun.cost = m.cost;
            gun.spread = m.spread;
        }
    }
    let mut firing = choose_fire(me, e, &arms, knobs, error, map, dist);
    firing.toggle_multifire = toggle;
    firing
}

fn choose_fire(
    me: &Me,
    e: &Other,
    arms: &Arms,
    knobs: &AimKnobs,
    error: f64,
    map: Option<&TileMap>,
    dist: f64,
) -> Firing {
    let bomb = arms
        .bomb
        .filter(|b| knobs.weapons != Weapons::Gun && dist > b.blast + BOMB_SAFE);
    let usable: Vec<(bool, Weapon)> = [(true, arms.gun), (false, bomb)]
        .into_iter()
        .filter_map(|(g, w)| Some((g, w?)))
        .collect();
    // Turn towards the lead for the gun if there is one, else the bomb: to
    // the heading nearest it, shifted by the aim error.
    let Some(ideal) = usable
        .iter()
        .find_map(|(_, w)| lead_heading(me, e, w, knobs))
    else {
        return Firing::default();
    };
    let nearest = |h: f64| direction(h + 0.5 / HEADINGS);
    let floor = knobs.reserve.clamp(0.0, 1.0) * me.max_energy;
    if let Some(map) = map
        && !in_sight(map, me, e)
    {
        let lead = Some(holding(nearest(ideal)));
        let mut f = bounce_firing(me, e, &usable, knobs, error, map, floor).unwrap_or_default();
        f.heading = f.heading.or(lead);
        return f;
    }
    let aimed = nearest(ideal + error / HEADINGS);
    let mut out = Firing {
        heading: Some(holding(aimed)),
        ..Firing::default()
    };
    // Fire only once it faces that heading, judging the shot as if it were
    // the right one (the bot does not know its error, so an error is a miss),
    // with a good enough chance, and keeping the reserve.
    if direction(me.heading) != aimed {
        return out;
    }
    let dir = nearest(ideal);
    let worth: Vec<(bool, f64, f64)> = usable
        .iter()
        .map(|(g, w)| {
            let c = chance(me, e, w, dir, knobs);
            // A bomb goes off where the target will be: not if the bot, still
            // flying as it is, will be inside the blast then.
            let full = AimKnobs {
                lead: 1.0,
                ..*knobs
            };
            let (x, y) = predict(me, e, &full, c.time_s);
            let unsafe_bomb = !*g && x.hypot(y) < w.blast + BOMB_SAFE;
            let c = if unsafe_bomb { 0.0 } else { c.chance };
            (*g, c, c * w.damage / w.cost.max(1.0))
        })
        .filter(|(g, c, _)| {
            let w = if *g { arms.gun } else { bomb };
            *c >= MIN_CHANCE && w.is_some_and(|w| me.energy - w.cost >= floor)
        })
        .collect();
    let pick = match knobs.weapons {
        Weapons::Value => worth
            .iter()
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(g, _, _)| *g),
        _ => worth.first().map(|(g, _, _)| *g),
    };
    match pick {
        Some(true) => out.gun = true,
        Some(false) => out.bomb = true,
        None => {}
    }
    out
}

/// Whether the bot sees `e`: no wall on the way to [`WALL_SLACK`] short of
/// it (its estimated place may be just past a wall it bounces off).
fn in_sight(map: &TileMap, me: &Me, e: &Other) -> bool {
    let (dx, dy) = (e.x - me.x, e.y - me.y);
    let d = dx.hypot(dy);
    if d <= WALL_SLACK {
        return true;
    }
    let f = (d - WALL_SLACK) / d;
    crate::goals::clear(map, (me.x, me.y), (me.x + dx * f, me.y + dy * f))
}

/// With the target out of sight: it turns to the best bounce shot of the
/// weapons that bounce (with the aim error), and fires when the heading it
/// has now makes a good one, as it does a straight shot.
fn bounce_firing(
    me: &Me,
    e: &Other,
    usable: &[(bool, Weapon)],
    knobs: &AimKnobs,
    error: f64,
    map: &TileMap,
    floor: f64,
) -> Option<Firing> {
    let bouncing: Vec<(bool, Weapon, u8)> = usable
        .iter()
        .filter(|(_, w)| knobs.bounces > 0 && w.bounces > 0)
        .map(|(g, w)| (*g, *w, knobs.bounces.min(w.bounces)))
        .collect();
    let best = bouncing
        .iter()
        .filter_map(|(g, w, b)| Some((*g, bounce_shot(map, me, e, w, knobs, *b)?, w)))
        .filter(|(_, (_, c), _)| c.chance >= BOUNCE_TURN_CHANCE)
        .max_by(|a, b| (a.1.1.chance * a.2.damage).total_cmp(&(b.1.1.chance * b.2.damage)));
    let mut out = Firing {
        heading: best.map(|(_, (dir, _), _)| holding(direction(holding(dir) + error / HEADINGS))),
        ..Firing::default()
    };
    // Along the heading it has now (the bot does not know its error).
    let now = direction(me.heading);
    let full = AimKnobs {
        lead: 1.0,
        ..*knobs
    };
    let shot = bouncing.iter().find(|(gun, w, b)| {
        let (c, by) = traced(map, me, e, w, now, knobs, *b, BOUNCE_HORIZON_S);
        // A bomb that would go off near the bot is not fired.
        let (x, y) = predict(me, e, &full, c.time_s);
        by > 0
            && c.chance >= MIN_CHANCE
            && (*gun || x.hypot(y) >= w.blast + BOMB_SAFE)
            && me.energy - w.cost >= floor
    });
    if let Some((gun, _, _)) = shot {
        out.gun = *gun;
        out.bomb = !*gun;
    }
    (out.heading.is_some() || out.gun || out.bomb).then_some(out)
}

/// A bot's aim error: drawn afresh for each shot, so a bot with error does
/// not miss the same way twice.
#[derive(Debug, Clone)]
pub struct Aim {
    pub knobs: AimKnobs,
    rng: Rng,
    error: f64,
}

impl Aim {
    pub fn new(knobs: AimKnobs, seed: u32) -> Self {
        let mut a = Self {
            knobs,
            rng: Rng::new(seed | 1),
            error: 0.0,
        };
        a.redraw();
        a
    }

    /// This shot's error, in headings.
    pub fn error(&self) -> f64 {
        self.error
    }

    /// After a shot: the next one gets a new error.
    pub fn redraw(&mut self) {
        let e = self.knobs.aim_error.max(0.0);
        self.error = if e == 0.0 {
            0.0
        } else {
            (f64::from(self.rng.below(2001)) / 1000.0 - 1.0) * e
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn target(x: f64, y: f64, vx: f64, vy: f64) -> Other {
        Other {
            pid: 2,
            freq: 1,
            x,
            y,
            vx,
            vy,
            turn: 0.0,
            ..Default::default()
        }
    }

    fn gun() -> Weapon {
        Weapon {
            spread: 0.0,
            speed: 500.0,
            life_s: 2.0,
            cost: 20.0,
            damage: 200.0,
            blast: 0.0,
            bounces: 0,
        }
    }

    #[test]
    fn the_lead_meets_a_crossing_target_where_the_shot_gets_to() {
        // 400 px straight up, crossing to the right at 200 px/s.
        let (m, e) = (me(0.0, 0.0, 0.0), target(0.0, -400.0, 200.0, 0.0));
        let k = AimKnobs::default();
        let h = lead_heading(&m, &e, &gun(), &k).expect("in reach");
        assert!(h > 0.0 && h < 0.25, "ahead of it, to the right: {h}");
        // Where the shot along h gets to when it has flown t is where the
        // target is then.
        let (s, c) = (
            (h * std::f64::consts::TAU).sin(),
            (h * std::f64::consts::TAU).cos(),
        );
        let t = 400.0 / (500.0 * c);
        assert!((500.0 * s * t - 200.0 * t).abs() < 1.0);
        // No lead: straight at it; and none at all out of reach.
        let none = AimKnobs { lead: 0.0, ..k };
        assert!(lead_heading(&m, &e, &gun(), &none).unwrap().abs() < 1e-9);
        let short = Weapon {
            life_s: 0.5,
            ..gun()
        };
        assert_eq!(lead_heading(&m, &e, &short, &k), None);
    }

    #[test]
    fn a_shot_along_the_lead_heading_hits_and_one_beside_it_misses() {
        let (m, e) = (me(0.0, 0.0, 0.0), target(0.0, -400.0, 0.0, 0.0));
        let k = AimKnobs::default();
        let on = chance(&m, &e, &gun(), 0, &k);
        assert!(on.miss < 1.0 && (on.time_s - 0.8).abs() < 0.01, "{on:?}");
        assert!(on.chance > MIN_CHANCE);
        // One heading off is 9°: about 63 px wide at 400.
        let off = chance(&m, &e, &gun(), 1, &k);
        assert!(off.miss > 50.0 && off.chance == 0.0, "{off:?}");
    }

    #[test]
    fn a_turning_target_is_led_along_its_turn() {
        // Turning at a quarter turn a second, it keeps its speed.
        let (dx, dy, vx, vy) = arc(100.0, 0.0, std::f64::consts::FRAC_PI_2, 0.4);
        assert!((vx.hypot(vy) - 100.0).abs() < 1e-9);
        assert!(dx > 0.0 && dy > 0.0, "turning towards +y: {dx} {dy}");
        // Without a turn, a straight line; and a turn is held for at most
        // TURN_HOLD_S.
        assert_eq!(arc(100.0, 50.0, 0.0, 2.0), (200.0, 100.0, 100.0, 50.0));
        let (_, _, vx, vy) = arc(100.0, 0.0, 1.0, 10.0);
        assert!((vy.atan2(vx) - TURN_HOLD_S).abs() < 1e-9);
        // Leading a turning target aims further round than a straight one.
        let m = me(0.0, 0.0, 0.0);
        let straight = target(0.0, -400.0, 200.0, 0.0);
        let turning = Other {
            turn: 2.0,
            ..straight
        };
        let k = AimKnobs::default();
        let (a, b) = (
            lead_heading(&m, &straight, &gun(), &k).unwrap(),
            lead_heading(&m, &turning, &gun(), &k).unwrap(),
        );
        assert!(
            b < a,
            "turning down towards the bot, so less far right: {a} {b}"
        );
        let flat = AimKnobs { accel: false, ..k };
        assert_eq!(lead_heading(&m, &turning, &gun(), &flat), Some(a));
    }

    #[test]
    fn it_fires_only_facing_the_shot_and_keeping_its_reserve() {
        let arms = Arms {
            gun: Some(gun()),
            bomb: Some(Weapon {
                spread: 0.0,
                speed: 400.0,
                life_s: 2.0,
                cost: 100.0,
                damage: 800.0,
                blast: 40.0,
                bounces: 0,
            }),
        };
        let e = target(0.0, -400.0, 0.0, 0.0);
        let k = AimKnobs::default();
        let facing = me(0.0, 0.0, holding(0));
        let f = fire(&facing, &e, &arms, &k, 0.0, None);
        assert_eq!(f.heading, Some(holding(0)));
        assert!(f.gun || f.bomb, "{f:?}");
        // Turned away, it turns and holds fire.
        let away = fire(&me(0.0, 0.0, 0.3), &e, &arms, &k, 0.0, None);
        assert!(!away.gun && !away.bomb && away.heading == Some(holding(0)));
        // Under its reserve, it holds fire.
        let low = Me {
            energy: 310.0,
            ..facing
        };
        let held = fire(&low, &e, &arms, &k, 0.0, None);
        assert!(!held.gun && !held.bomb, "{held:?}");
        // Guns only: never a bomb; and an aim error turns it off the shot.
        let guns = AimKnobs {
            weapons: Weapons::Gun,
            ..k
        };
        assert_eq!(
            fire(&facing, &e, &arms, &guns, 0.0, None),
            Firing {
                toggle_multifire: false,
                heading: Some(holding(0)),
                gun: true,
                bomb: false
            }
        );
        let erring = fire(&facing, &e, &arms, &k, 1.2, None);
        assert_eq!(erring.heading, Some(holding(1)));
        // No bomb at an enemy inside its blast.
        let close = target(0.0, -50.0, 0.0, 0.0);
        assert!(!fire(&facing, &close, &arms, &k, 0.0, None).bomb);
    }

    #[test]
    fn the_knobs_are_set_by_name() {
        let mut k = AimKnobs::default();
        k.set("aim_error", "0.8").unwrap();
        k.set("lead", "0.7").unwrap();
        k.set("accel", "off").unwrap();
        k.set("reserve", "0.1").unwrap();
        k.set("weapons", "gun,bombs").unwrap();
        k.set("bounces", "1").unwrap();
        assert_eq!(
            k,
            AimKnobs {
                aim_error: 0.8,
                lead: 0.7,
                accel: false,
                reserve: 0.1,
                weapons: Weapons::GunBombs,
                bounces: 1,
            }
        );
        for (key, v) in [
            ("bounces", "3"),
            ("lead", "2"),
            ("accel", "yes"),
            ("weapons", "lasers"),
            ("aim", "1"),
        ] {
            assert!(k.set(key, v).is_err(), "{key}={v}");
        }
        // Errors are drawn within the knob, and differ from shot to shot.
        let mut a = Aim::new(
            AimKnobs {
                aim_error: 1.5,
                ..k
            },
            7,
        );
        let draws: Vec<f64> = (0..50)
            .map(|_| {
                a.redraw();
                a.error()
            })
            .collect();
        assert!(draws.iter().all(|e| e.abs() <= 1.5));
        assert!(draws.windows(2).any(|w| w[0] != w[1]));
        assert_eq!(Aim::new(AimKnobs::default(), 7).error(), 0.0);
    }

    #[test]
    fn the_arms_come_from_the_settings() {
        let settings = ArenaSettings::sandbox();
        let arms = Arms::new(&settings, 0, 1, 1);
        let gun = arms.gun.expect("a warbird has guns");
        assert!(gun.speed > 0.0 && gun.cost > 0.0 && gun.damage > 0.0);
        assert!(Arms::new(&settings, 0, 0, 0).gun.is_none());
    }

    /// A wall between the bot at (8000, 8000) and a target 400 px above it.
    fn walled() -> TileMap {
        let mut map = TileMap::empty();
        // Tiles 496..=504 across, at y 7808..7824 px.
        for x in 496..=504 {
            map.set(x, 488, 1);
        }
        // A side wall to bounce off, at x 8144 px.
        for y in 470..=505 {
            map.set(509, y, 1);
        }
        map
    }

    #[test]
    fn a_target_behind_a_wall_is_not_shot_at_straight() {
        let map = walled();
        let arms = Arms {
            gun: Some(gun()),
            bomb: None,
        };
        let k = AimKnobs {
            bounces: 0,
            ..AimKnobs::default()
        };
        let facing = me(8000.0, 8000.0, holding(0));
        let e = target(8000.0, 7600.0, 0.0, 0.0);
        assert!(
            fire(&facing, &e, &arms, &k, 0.0, None).gun,
            "blind, it fires"
        );
        assert!(
            !fire(&facing, &e, &arms, &k, 0.0, Some(&map)).gun,
            "it sees the wall"
        );
        let (c, by) = traced(&map, &facing, &e, &gun(), 0, &k, 0, 2.0);
        assert_eq!(by, 0);
        assert!(c.miss > 150.0, "{c:?}");
    }

    #[test]
    fn a_bounce_shot_off_a_side_wall_finds_a_target_behind_cover() {
        let map = walled();
        let bouncing = Arms {
            gun: Some(gun()),
            bomb: None,
        }
        .bouncing(true);
        let k = AimKnobs::default();
        let m = me(8000.0, 8000.0, 0.0);
        let e = target(8000.0, 7600.0, 0.0, 0.0);
        let (dir, c) = bounce_shot(&map, &m, &e, &bouncing.gun.unwrap(), &k, 1).expect("a bounce");
        // Up and to the right, off the side wall.
        assert!((1..10).contains(&dir), "{dir}");
        assert!(c.miss < TARGET_RADIUS + TOLERANCE, "{c:?}");
        // Facing it, it fires; without bouncing bullets, it holds.
        let facing = me(8000.0, 8000.0, holding(dir));
        let f = fire(&facing, &e, &bouncing, &k, 0.0, Some(&map));
        assert!(f.gun, "{f:?}");
        let plain = Arms {
            gun: Some(gun()),
            bomb: None,
        };
        assert!(!fire(&facing, &e, &plain, &k, 0.0, Some(&map)).gun);
        let none = AimKnobs { bounces: 0, ..k };
        assert!(!fire(&facing, &e, &bouncing, &none, 0.0, Some(&map)).gun);
    }

    #[test]
    fn multifire_holds_its_state_when_range_jitters() {
        let mut m = Multifire {
            on: false,
            spread: 5.0_f64.to_radians(),
            cost: 1.0,
        };
        let range = DODGE_ROOM / m.spread.sin();
        for factor in [1.2, 0.8] {
            assert!(m.toggle(factor * range));
            m.on = !m.on;
            for jitter in [0.98, 1.02, 0.98, 1.02] {
                assert!(!m.toggle(jitter * range));
            }
        }
    }

    #[test]
    fn items_count_a_side_shot_that_the_centre_misses() {
        let mut w = oss_sim::World::new(TileMap::empty(), ArenaSettings::sandbox(), 1);
        w.add_ship(1, 0, 0);
        w.ships[0].caps &= !oss_sim::cap::MULTIFIRE;
        w.ships[0].rotation = 0;
        let arms = Arms::new(&w.settings, 0, 1, 0);
        let shoots = |w: &oss_sim::World| {
            let me = Me::in_world(w, 0, 0);
            let e = target(me.x + 28.0, me.y - 400.0, 0.0, 0.0);
            fire(&me, &e, &arms, &AimKnobs::default(), 0.0, None).gun
        };
        assert!(!shoots(&w));
        w.ships[0].caps |= oss_sim::cap::MULTIFIRE;
        w.ships[0].multifire = true;
        assert!(shoots(&w));
    }
}
