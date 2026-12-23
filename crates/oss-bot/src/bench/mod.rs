//! `oss-bot bench`: bot fights run offline, in one process, with no network and
//! no server, so a change to how bots fly and fight is judged on the same
//! fights before and after (oss-server `docs/design/bots-skill.md`, "Measuring
//! good").
//!
//! One `oss-sim` world holds every ship, each driven by a [`pilot`]: the
//! bot's brain, a scripted manoeuvre or a recorded player. Every ship takes
//! damage, dies and respawns in that world, as it would in the zone. A brain
//! sees the others only through its [`Perception`], as it does live, fed by
//! position reports every [`SEND_TICKS`] carried over a simulated network
//! (delay, jitter and loss). The world, each brain and the network are seeded
//! from the fight's seed, so the same seed gives the same fight.

pub mod conf;
pub mod ladder;
pub mod maps;
pub mod pilot;
pub mod report;

use std::collections::{BTreeMap, BTreeSet};

use oss_proto::WeaponInfo;
use oss_session::RemotePosition;
use oss_session::sim::{remote_state, remote_weapon, weapon_for};
use oss_sim::fixed::Rng;
use oss_sim::{ArenaSettings, Event, Fired, ShipInput, TileMap, World, fire_cost};

use crate::behave::{self, Brain, Me};
use crate::dodge::Dodger;
use crate::path::PathGrid;
use crate::perception::Perception;
pub use pilot::{PilotKind, PilotSpec, Script};
pub use report::{Metrics, Report};

/// A position report from each ship every this many ticks (100 ms), as a
/// client sends them.
pub const SEND_TICKS: u32 = 10;
/// An enemy shot that comes this near a ship (pixels) and misses it counts as
/// dodged.
pub const NEAR_PX: i64 = 48;
/// How far a pilot with no perception counts an enemy as in view, for
/// reaction times (pixels).
const VIEW_PX: f64 = 900.0;

/// The simulated network between the pilots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Net {
    /// One-way delay, and how far it varies either way (milliseconds).
    pub delay_ms: u32,
    pub jitter_ms: u32,
    /// The share of position reports lost, 0 to 1. Kills always arrive.
    pub loss: f64,
    /// Whether reports carry the ship's energy, as a zone may send it.
    pub energy: bool,
}

impl Default for Net {
    fn default() -> Self {
        Self {
            delay_ms: 50,
            jitter_ms: 10,
            loss: 0.0,
            energy: false,
        }
    }
}

/// Where the fights happen.
#[derive(Clone)]
pub struct Arena {
    pub map: TileMap,
    pub settings: ArenaSettings,
    /// Spawn centre and radius in tiles; `None` keeps the world's own.
    pub spawn: Option<((i32, i32), i32)>,
    /// Every ship has bouncing bullets (`--bouncing-bullets`).
    pub bouncing: bool,
    /// Use spawn prizes in configured fights. The sandbox ladder
    /// historically flies without using its random item prizes.
    pub items: bool,
}

impl Arena {
    /// A built-in map ([`maps::NAMES`]) with these settings.
    pub fn built(name: &str, settings: ArenaSettings) -> Option<Self> {
        let b = maps::built(name)?;
        Some(Self {
            map: b.map,
            items: settings != ArenaSettings::sandbox(),
            settings,
            spawn: Some(b.spawn),
            bouncing: false,
        })
    }
}

/// `fights` fights of `seconds` each, with seeds `seed`, `seed + 1`, …,
/// summed per pilot.
pub fn run(
    arena: &Arena,
    pilots: &[PilotSpec],
    net: Net,
    seconds: u32,
    seed: u32,
    fights: u32,
) -> Report {
    let mut total = vec![Metrics::default(); pilots.len()];
    for f in 0..fights {
        for (t, m) in total
            .iter_mut()
            .zip(fight(arena, pilots, net, seconds, seed.wrapping_add(f)))
        {
            t.add(&m);
        }
    }
    Report {
        fights,
        seconds,
        pilots: pilots.iter().map(|p| p.label.clone()).zip(total).collect(),
    }
}

/// `oss-bot bench --help`.
pub const USAGE: &str = "\
Usage: oss-bot bench --pilot <pilot> --pilot <pilot> [options]

Runs bot fights offline, with no server, and prints each pilot's results.
The same seed gives the same fights.

  --pilot <pilot>     A ship and who flies it; two or more. A pilot is a kind,
                      then ,key=value options:
                        brain             the bot's brain (it chases)
                        straight, circle, jink, stand
                                          scripted pilots (stand is a turret)
                        probe:<manoeuvre> stationary, straight, turning,
                                          thrusting, weave or cycle
                        replay:<file>     a recorded player (.ossr replay)
                      Options: ship=1..8 (default 1), freq=<team> (default
                      the pilot's number: everyone fights everyone), at=X:Y
                      (the tile it starts and restarts at, at rest), and for
                      a brain senses=human|machine, perceive_ms, react_ms,
                      react_spread_ms, aware_px, radar_px, aim=lead|plain, the aim
                      settings (aim_error, lead, accel, reserve, weapons),
                      dodge_ms, dodge_candidates, goals=on|off and
                      pathing=on|off, items=on|off (bounces is an aim setting).
  --map <map>         open (default), pillars, corridors, bounce, safe (open
                      with a safe zone in the middle), find (a large room
                      split by a wall, to find an enemy across), or a .lvl
  --conf <file>       Arena settings from a zone's .conf (default: the
                      simulation's own, with item use off)
  --seconds <s>       Each fight's length (default 60)
  --fights <n>        How many fights, seeds seed, seed+1, ... (default 10)
  --seed <n>          The first fight's seed (default 1)
  --delay-ms <ms>     The network's one-way delay between pilots (default 50)
  --jitter-ms <ms>    How much it varies either way (default 10)
  --loss <share>      The share of position reports lost, 0 to 1 (default 0)
  --report-energy     Reports carry each ship's energy, as some zones send
                      it (by default brains estimate it)
  --bouncing-bullets  Every ship has bouncing bullets (the bench reports
                      hits after a bounce)
  -h, --help          Show this help

oss-bot bench ladder rates pilots against each other: oss-bot bench ladder --help";

/// Runs `oss-bot bench` with its arguments (after `bench`): what it printed,
/// or what was wrong with them. `Ok(None)` is `--help`.
pub fn cli(args: impl IntoIterator<Item = String>) -> Result<Option<ladder::Outcome>, String> {
    let mut args = args.into_iter().peekable();
    if args.peek().map(String::as_str) == Some("ladder") {
        args.next();
        return ladder::cli(args);
    }
    let mut pilots = Vec::new();
    let (mut map, mut conf) = ("open".to_string(), None::<String>);
    let (mut seconds, mut fights, mut seed) = (60u32, 10u32, 1u32);
    let mut net = Net::default();
    let mut bouncing = false;
    while let Some(a) = args.next() {
        let mut value = |n: &str| args.next().ok_or_else(|| format!("{n} needs a value"));
        let num = |v: String, n: &str, max: u32| {
            v.parse::<u32>()
                .ok()
                .filter(|&x| x <= max)
                .ok_or_else(|| format!("{n} must be a whole number up to {max}"))
        };
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "--pilot" => {
                let v = value("--pilot")?;
                pilots.push(PilotSpec::parse(&v, pilots.len())?);
            }
            "--map" => map = value("--map")?,
            "--conf" => conf = Some(value("--conf")?),
            "--seconds" => seconds = num(value("--seconds")?, "--seconds", 3600)?.max(1),
            "--fights" => fights = num(value("--fights")?, "--fights", 100_000)?.max(1),
            "--seed" => seed = num(value("--seed")?, "--seed", u32::MAX)?,
            "--delay-ms" => net.delay_ms = num(value("--delay-ms")?, "--delay-ms", 10_000)?,
            "--jitter-ms" => net.jitter_ms = num(value("--jitter-ms")?, "--jitter-ms", 10_000)?,
            "--loss" => {
                net.loss = value("--loss")?
                    .parse::<f64>()
                    .ok()
                    .filter(|l| (0.0..=1.0).contains(l))
                    .ok_or("--loss must be 0 to 1")?
            }
            "--report-energy" => net.energy = true,
            "--bouncing-bullets" => bouncing = true,
            other => return Err(format!("bench: unknown argument {other}")),
        }
    }
    if pilots.len() < 2 {
        return Err("bench: give two --pilot or more".into());
    }
    if pilots.len() > 64 {
        return Err("bench: at most 64 pilots".into());
    }
    let mut notes = String::new();
    let settings = match &conf {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("--conf {path}: {e}"))?;
            let loaded = conf::load(&text).map_err(|e| format!("--conf {path}: {e}"))?;
            if !loaded.unused.is_empty() {
                notes = format!(
                    "{} setting(s) in {path} are not in the client's settings and were not used\n",
                    loaded.unused.len()
                );
            }
            loaded.settings
        }
        None => ArenaSettings::sandbox(),
    };
    let mut arena = match Arena::built(&map, settings.clone()) {
        Some(a) => a,
        None => {
            let data = std::fs::read(&map).map_err(|e| {
                format!(
                    "--map {map}: not one of {}, {} nor a file: {e}",
                    maps::NAMES.join(", "),
                    maps::SCENARIOS.join(", ")
                )
            })?;
            if oss_formats::Level::parse(&data).is_err() {
                return Err(format!("--map {map}: not a level file"));
            }
            let (world, _) =
                oss_session::sim::arena_world(&data, &settings.to_client_settings(), 1);
            Arena {
                map: world.map,
                settings,
                spawn: None,
                bouncing: false,
                items: true,
            }
        }
    };
    arena.bouncing = bouncing;
    arena.items = conf.is_some();
    let report = run(&arena, &pilots, net, seconds, seed, fights);
    Ok(Some(ladder::Outcome::Report(format!(
        "{notes}map {map}, seed {seed}, network {} ms ± {} ms, {:.0}% lost\n{}",
        net.delay_ms,
        net.jitter_ms,
        net.loss * 100.0,
        report.table()
    ))))
}

/// What a pilot needs between ticks.
struct Driver {
    brain: Option<(Brain, Perception)>,
    /// A brain's look-ahead, when it dodges.
    dodge: Option<Dodger>,
    items: bool,
    /// A brain's own controls this tick, before any dodge: what reaction is
    /// measured on.
    chosen: Option<ShipInput>,
    rng: Rng,
    /// [`Script::Jink`]: the turn held, and until when.
    jink: (i8, u32),
    /// Replays: the next point to play, and when to respawn after a death.
    next_point: usize,
    respawn_at: Option<u32>,
    /// A brain's controls this tick had it seen no one: what it would do
    /// anyway, so a difference is a reaction to someone.
    blind: Option<ShipInput>,
    /// Last tick the brain acted on no one (its controls were the blind ones).
    was_blind: bool,
    /// An enemy came into view at this tick, and the brain has not reacted yet.
    seen_since: Option<u32>,
    enemies_in_view: bool,
    life_start: u32,
    hit_this_life: bool,
}

/// Something on its way to a brain.
enum Msg {
    Report {
        pid: u16,
        freq: u16,
        ship: u8,
        pos: RemotePosition,
        sent: u32,
    },
    Killed(u16),
    /// A hit was seen to land on the ship: damage in points.
    Hit {
        pid: u16,
        damage: u32,
    },
}

/// Which of [`Metrics::walls_by_mode`] a wall hit counts in: 0 while its dodger has changed
/// its course, else 1 thrusting backwards (or braking, with both keys), 2 thrusting forwards,
/// 3 neither (drifting).
pub fn wall_mode(dodging: bool, input: &ShipInput) -> usize {
    if dodging {
        0
    } else if input.backward {
        1
    } else if input.forward {
        2
    } else {
        3
    }
}

/// One fight; each pilot's counts, in the order given.
pub fn fight(
    arena: &Arena,
    pilots: &[PilotSpec],
    net: Net,
    seconds: u32,
    seed: u32,
) -> Vec<Metrics> {
    let mut world = World::new(arena.map.clone(), arena.settings.clone(), seed);
    if let Some((c, r)) = arena.spawn {
        world.spawn_center = c;
        world.spawn_radius = r;
    }
    let mut drivers = Vec::with_capacity(pilots.len());
    // The map, shared by the brains, for sight and room, and its path grid
    // if a brain routes.
    let map = std::sync::Arc::new(world.map.clone());
    let mut grids = BTreeMap::new();
    for (i, p) in pilots.iter().enumerate() {
        let id = i as u16;
        let index = match &p.kind {
            PilotKind::Replay(_) => {
                let index = world.add_remote_ship(id, p.ship, p.freq);
                // A recorded player can be hit here like anyone else.
                world.ships[index].takes_damage = true;
                index
            }
            _ => world.add_ship(id, p.ship, p.freq),
        };
        debug_assert_eq!(index, i);
        place(&mut world, i, p);
        let pilot_seed = seed ^ (i as u32 + 1).wrapping_mul(0x9E37_79B9);
        let items = match &p.kind {
            PilotKind::Brain { items, .. } => items.unwrap_or(arena.items),
            _ => false,
        };
        drivers.push(Driver {
            items,
            brain: match &p.kind {
                PilotKind::Brain {
                    behaviour,
                    knobs,
                    aim,
                    goals,
                    pathing,
                    ..
                } => Some((
                    {
                        let mut b =
                            Brain::new(behaviour.clone(), None).expect("chase needs no map");
                        if *goals {
                            b = b.with_goals(Some(map.clone()));
                        }
                        if *pathing {
                            let radius = arena.settings.ships[usize::from(p.ship)].radius_pixels();
                            let grid = grids.entry(radius).or_insert_with(|| {
                                std::sync::Arc::new(PathGrid::new(&map, radius))
                            });
                            b = b.with_map(map.clone(), Some(grid.clone()));
                        }
                        match aim {
                            Some(k) => b.with_arms(
                                arms_of(&world, index),
                                *k,
                                pilot_seed.rotate_left(13) | 1,
                            ),
                            None => b,
                        }
                    },
                    Perception::new(*knobs, pilot_seed.rotate_left(7) | 1)
                        .with_ships(&world.settings, world.prize_seed),
                )),
                _ => None,
            },
            rng: Rng::new(pilot_seed | 1),
            jink: (0, 0),
            next_point: 0,
            respawn_at: None,
            dodge: match &p.kind {
                PilotKind::Brain { knobs, dodge, .. } if dodge.is_on() || items => Some(
                    Dodger::new(*dodge, f64::from(knobs.perceive_ms + knobs.react_ms)),
                ),
                _ => None,
            },
            chosen: None,
            blind: None,
            was_blind: false,
            seen_since: None,
            enemies_in_view: false,
            life_start: 0,
            hit_this_life: false,
        });
    }
    let mut metrics = vec![
        Metrics {
            lives: 1,
            ..Default::default()
        };
        pilots.len()
    ];
    let mut net_rng = Rng::new((seed ^ 0x5BD1_E995) | 1);
    let mut inbox: BTreeMap<(u32, u64), (usize, Msg)> = BTreeMap::new();
    let mut seq = 0u64;
    // Enemy shots that came near a ship: (projectile id, ship index) → the
    // shot's owner.
    let mut near: BTreeMap<(u32, usize), usize> = BTreeMap::new();
    // Shots that have bounced off a wall.
    let mut bounced: BTreeSet<u32> = BTreeSet::new();
    let enter_delay = world.settings.enter_delay;

    for t in 0..seconds * 100 {
        let now_ms = f64::from(t) * 10.0;
        // What the network brings this tick.
        while let Some(entry) = inbox.first_entry() {
            if entry.key().0 > t {
                break;
            }
            let (to, msg) = entry.remove();
            if let Some((_, perception)) = drivers[to].brain.as_mut() {
                match msg {
                    Msg::Report {
                        pid,
                        freq,
                        ship,
                        pos,
                        sent,
                    } => perception.report(
                        pid as i16,
                        freq as i16,
                        ship,
                        &pos,
                        (t - sent) * 10,
                        now_ms,
                    ),
                    Msg::Killed(pid) => perception.killed(pid as i16, now_ms),
                    Msg::Hit { pid, damage } => {
                        perception.hit(pid as i16, f64::from(damage), now_ms)
                    }
                }
            }
        }

        // Replays move as recorded.
        let mut events = Vec::new();
        for (i, p) in pilots.iter().enumerate() {
            let PilotKind::Replay(track) = &p.kind else {
                continue;
            };
            let d = &mut drivers[i];
            // Dead, it waits out the enter delay; its next point brings it
            // back where the recording is then.
            if let Some(at) = d.respawn_at
                && at <= t
            {
                d.respawn_at = None;
                begin_life(d, &mut metrics[i], t);
            }
            // The recording plays round and round, a second's pause between.
            let start = track.points[0].0;
            let elapsed = (t * 10) % (track.duration_ms() + 1000);
            if elapsed < 10 {
                d.next_point = 0;
            }
            while d.next_point < track.points.len()
                && track.points[d.next_point].0 - start <= elapsed
            {
                let (_, pos) = track.points[d.next_point];
                d.next_point += 1;
                if d.respawn_at.is_some() || pos.x < 0 || pos.y < 0 {
                    continue;
                }
                let st = remote_state(&pos);
                world.set_remote_state(i, &st, 0);
                if let Some(w) = pos.weapon.and_then(remote_weapon) {
                    metrics[i].shots += 1;
                    world.fire_remote(i, &st, w, 0, &mut events);
                }
            }
        }

        // Everyone's controls.
        let mut inputs = Vec::with_capacity(pilots.len());
        for (i, p) in pilots.iter().enumerate() {
            let started = std::time::Instant::now();
            let input = pilot_input(&world, i, p, &mut drivers[i], t, now_ms);
            if drivers[i].brain.is_some() {
                metrics[i].think.0 += started.elapsed();
            }
            count_safety(&world, i, &input, &mut metrics[i]);
            inputs.push(input);
        }
        // Shots as they were, to see which bounce and which hit after.
        let before: BTreeMap<u32, (usize, i32, i32, bool, u8)> = world
            .projectiles
            .iter()
            .map(|p| {
                let v = (p.vel.x.signum(), p.vel.y.signum());
                (
                    p.id,
                    (p.owner as usize, v.0, v.1, p.bouncing, p.bounces_left),
                )
            })
            .collect();
        events.extend(world.step(&inputs));
        let mut gone_bounced: BTreeMap<usize, u32> = BTreeMap::new();
        {
            let now: BTreeMap<u32, (i32, i32, u8)> = world
                .projectiles
                .iter()
                .map(|p| (p.id, (p.vel.x.signum(), p.vel.y.signum(), p.bounces_left)))
                .collect();
            for (id, &(owner, sx, sy, bouncing, left)) in &before {
                match now.get(id) {
                    // A bouncing bullet turned back, or a bomb used a bounce.
                    Some(&(nx, ny, now_left))
                        if (bouncing && ((nx != 0 && nx == -sx) || (ny != 0 && ny == -sy)))
                            || now_left < left =>
                    {
                        bounced.insert(*id);
                    }
                    None if bounced.remove(id) => *gone_bounced.entry(owner).or_default() += 1,
                    _ => {}
                }
            }
        }
        if arena.bouncing {
            for s in &mut world.ships {
                s.caps |= oss_sim::cap::BOUNCING_BULLETS;
            }
        }

        // What happened.
        let mut hit_by: BTreeSet<(usize, usize)> = BTreeSet::new();
        // A ship that fires sends a report with the weapon at once.
        let mut fired_now: BTreeMap<usize, WeaponInfo> = BTreeMap::new();
        for e in &events {
            for (i, s) in world.ships.iter().enumerate() {
                if let Some(w) = weapon_for(e, s) {
                    fired_now.insert(i, w);
                }
            }
        }
        for e in &events {
            match *e {
                Event::FiredGun {
                    ship,
                    level,
                    multifire,
                } => fired(
                    &world,
                    &mut metrics,
                    ship,
                    Fired::Bullet { level, multifire },
                ),
                Event::FiredBomb { ship, level } => {
                    fired(&world, &mut metrics, ship, Fired::Bomb { level })
                }
                Event::LaidMine { ship, level } => {
                    fired(&world, &mut metrics, ship, Fired::Mine { level })
                }
                Event::ShipHit {
                    ship,
                    shooter,
                    damage,
                } => {
                    let (s, o) = (ship as usize, shooter as usize);
                    metrics[s].damage_taken += u64::from(damage);
                    if s == o {
                        metrics[s].self_damage += u64::from(damage);
                    }
                    hit_by.insert((s, o));
                    // Every brain sees the hit land (if it sees the ship).
                    for (j, d) in drivers.iter().enumerate() {
                        if j != s && d.brain.is_some() {
                            seq += 1;
                            let at = t + net.delay_ms.div_ceil(10);
                            inbox.insert((at, seq), (j, Msg::Hit { pid: ship, damage }));
                        }
                    }
                    if s != o && o < metrics.len() {
                        if let Some(n) = gone_bounced.get_mut(&o).filter(|n| **n > 0) {
                            *n -= 1;
                            metrics[o].bounce_hits += 1;
                        }
                        metrics[s].near_hits += 1;
                        metrics[o].damage_dealt += u64::from(damage);
                        metrics[o].hits += 1;
                        let d = &mut drivers[o];
                        if !d.hit_this_life {
                            d.hit_this_life = true;
                            metrics[o].first_hit_ticks += u64::from(t - d.life_start);
                            metrics[o].first_hit_lives += 1;
                        }
                    }
                }
                Event::ShipKilled { ship, killer, .. } => {
                    let s = ship as usize;
                    metrics[s].deaths += 1;
                    if killer != ship && (killer as usize) < metrics.len() {
                        metrics[killer as usize].kills += 1;
                    }
                    if matches!(pilots[s].kind, PilotKind::Replay(_)) {
                        drivers[s].respawn_at = Some(t + enter_delay.max(1));
                    }
                    // Kills come reliably, after the delay.
                    for (j, d) in drivers.iter().enumerate() {
                        if j != s && d.brain.is_some() {
                            seq += 1;
                            let at = t + net.delay_ms.div_ceil(10);
                            inbox.insert((at, seq), (j, Msg::Killed(ship)));
                        }
                    }
                }
                Event::Repelled { ship, .. } => metrics[ship as usize].repels += 1,
                Event::Respawned { ship } => {
                    let s = ship as usize;
                    place(&mut world, s, &pilots[s]);
                    begin_life(&mut drivers[s], &mut metrics[s], t);
                }
                Event::WallBounce { ship, .. } => {
                    let i = ship as usize;
                    let dodging = drivers[i].dodge.as_ref().is_some_and(Dodger::dodging);
                    let mode = wall_mode(dodging, &inputs[i]);
                    metrics[i].wall_hits += 1;
                    metrics[i].walls_by_mode[mode] += 1;
                }
                _ => {}
            }
        }

        // Shots that came near a ship and are gone now: dodged, unless their
        // owner hit that ship this tick (every hit already counts as a near
        // shot that hit).
        let alive: BTreeSet<u32> = world.projectiles.iter().map(|p| p.id).collect();
        near.retain(|&(id, s), &mut owner| {
            if alive.contains(&id) {
                return true;
            }
            if !hit_by.contains(&(s, owner)) {
                metrics[s].dodged += 1;
            }
            false
        });
        for p in &world.projectiles {
            let pp = p.pos.pixels();
            for (s, ship) in world.ships.iter().enumerate() {
                if ship.freq == p.freq || !ship.is_alive() {
                    continue;
                }
                let sp = ship.pos.pixels();
                let (dx, dy) = (i64::from(pp.x - sp.x), i64::from(pp.y - sp.y));
                if dx * dx + dy * dy <= NEAR_PX * NEAR_PX {
                    near.entry((p.id, s)).or_insert(p.owner as usize);
                }
            }
        }

        // Reactions, for brains: while it acts on no one, an enemy comes into
        // view; then its controls first differ from what it would do seeing no
        // one.
        for (i, d) in drivers.iter_mut().enumerate() {
            let me = &world.ships[i];
            if me.is_alive() {
                metrics[i].alive_ticks += 1;
            }
            let view = d
                .brain
                .as_ref()
                .map_or(VIEW_PX, |(_, p)| p.knobs().aware_px);
            let in_view = me.is_alive()
                && world.ships.iter().enumerate().any(|(j, o)| {
                    j != i && o.freq != me.freq && o.is_alive() && {
                        let (a, b) = (me.pos.pixels(), o.pos.pixels());
                        f64::from(a.x - b.x).hypot(f64::from(a.y - b.y)) <= view
                    }
                });
            // The first contact of the fight.
            if in_view && metrics[i].contacts == 0 {
                metrics[i].contacts = 1;
                metrics[i].contact_ticks = u64::from(t);
            }
            if in_view && !d.enemies_in_view && d.was_blind {
                d.seen_since = Some(t);
            }
            if !in_view {
                d.seen_since = None;
            }
            d.enemies_in_view = in_view;
            let chosen = d.chosen.unwrap_or(inputs[i]);
            if let Some(since) = d.seen_since
                && d.blind.is_some_and(|b| b != chosen)
            {
                metrics[i].reaction_ticks += u64::from(t - since);
                metrics[i].reactions += 1;
                d.seen_since = None;
            }
            d.was_blind = d.blind.is_some_and(|b| b == chosen);
            if d.brain.is_none() {
                d.seen_since = None;
            }
        }

        // Position reports, staggered by ship, over the network.
        for (i, ship) in world.ships.iter().enumerate() {
            let weapon = fired_now.get(&i).copied();
            if !(t + i as u32).is_multiple_of(SEND_TICKS) && weapon.is_none() {
                continue;
            }
            let pos = report_of(ship, weapon, net.energy);
            for (j, d) in drivers.iter().enumerate() {
                if j == i || d.brain.is_none() {
                    continue;
                }
                if net.loss > 0.0 && f64::from(net_rng.below(1_000_000)) < net.loss * 1e6 {
                    continue;
                }
                let jitter = if net.jitter_ms == 0 {
                    0
                } else {
                    i64::from(net_rng.below(2 * net.jitter_ms + 1)) - i64::from(net.jitter_ms)
                };
                let delay = (i64::from(net.delay_ms) + jitter).max(0) as u32;
                seq += 1;
                inbox.insert(
                    (t + delay.div_ceil(10), seq),
                    (
                        j,
                        Msg::Report {
                            pid: ship.id,
                            freq: ship.freq,
                            ship: ship.kind,
                            pos,
                            sent: t,
                        },
                    ),
                );
            }
        }
    }
    for (m, d) in metrics.iter_mut().zip(&drivers) {
        m.dodges = d.dodge.as_ref().map_or(0, |dg| dg.dodges);
    }
    metrics
}

fn begin_life(d: &mut Driver, m: &mut Metrics, t: u32) {
    d.life_start = t;
    d.hit_this_life = false;
    m.lives += 1;
}

fn fired(world: &World, metrics: &mut [Metrics], ship: u16, what: Fired) {
    let Some(s) = world.ships.get(ship as usize) else {
        return;
    };
    let m = &mut metrics[ship as usize];
    m.shots += 1;
    let cost = fire_cost(&world.settings.ships[s.kind as usize], what);
    m.energy_spent += (cost.max(0) / 1000) as u64;
}

/// A ship as its position report says it, with the `weapon` it fired and,
/// with `energy`, its energy: dead ships are nowhere.
fn report_of(ship: &oss_sim::Ship, weapon: Option<WeaponInfo>, energy: bool) -> RemotePosition {
    if !ship.is_alive() {
        return RemotePosition {
            x: -1,
            y: -1,
            ..Default::default()
        };
    }
    let p = oss_session::sim::own_position(ship, None);
    RemotePosition {
        x: p.x,
        y: p.y,
        x_speed: p.x_speed,
        y_speed: p.y_speed,
        rotation: p.rotation,
        status: p.status,
        bounty: p.bounty,
        energy: energy.then(|| ship.energy_points().clamp(0, i32::from(u16::MAX)) as u16),
        weapon,
        ..Default::default()
    }
}

/// The weapons of ship `i` as they are now.
fn arms_of(world: &World, i: usize) -> crate::aim::Arms {
    let s = &world.ships[i];
    crate::aim::Arms::new(&world.settings, s.kind, s.guns, s.bombs)
        .bouncing(s.has(oss_sim::cap::BOUNCING_BULLETS))
}

/// The controls pilot `i` holds this tick.
fn pilot_input(
    world: &World,
    i: usize,
    p: &PilotSpec,
    d: &mut Driver,
    t: u32,
    now_ms: f64,
) -> ShipInput {
    let ship = &world.ships[i];
    d.blind = None;
    if !ship.is_alive() {
        return ShipInput::default();
    }
    match &p.kind {
        PilotKind::Brain { .. } => {
            let r = d.rng.next_u32();
            let (brain, perception) = d.brain.as_mut().expect("a brain pilot has one");
            brain.set_arms(arms_of(world, i));
            brain.set_threat(d.dodge.as_ref().is_some_and(Dodger::dodging));
            perception.advance(now_ms);
            let mut me = Me::in_world(world, i, ship.freq as i16);
            if !d.items {
                me.multifire = None;
            }
            let others = perception.others(me.x, me.y, me.freq, now_ms);
            brain.set_radar(perception.radar(me.x, me.y, me.freq, now_ms));
            let blind = brain
                .clone()
                .input(&me, &[])
                .unwrap_or_else(|| behave::roam(t, r));
            d.blind = Some(blind);
            let chosen = brain.input(&me, &others).unwrap_or(blind);
            d.chosen = Some(chosen);
            let input = match &mut d.dodge {
                Some(dodger) if !d.items => dodger.dodge(world, i, chosen),
                Some(dodger) => dodger.adjust(world, i, chosen),
                None => chosen,
            };
            // As the live bot: never fire in a safe zone.
            let ship = &world.ships[i];
            let me = Me::in_world(world, i, ship.freq as i16);
            crate::safety::hold_fire(&world.map, me.x, me.y, me.vx, me.vy, input)
        }
        PilotKind::Script(s) => {
            if *s == Script::Jink && t >= d.jink.1 {
                d.jink = (d.rng.below(3) as i8 - 1, t + 20 + d.rng.below(41));
            }
            let aim = (*s == Script::Stand)
                .then(|| nearest_enemy(world, i))
                .flatten();
            pilot::script_input(*s, t, aim, d.jink.0)
        }
        PilotKind::Probe(m) => m.input(t, 50),
        PilotKind::Replay(_) => ShipInput::default(),
    }
}

/// How far round (turns, negative left) and how far away (pixels) the nearest
/// live enemy of ship `i` is.
fn nearest_enemy(world: &World, i: usize) -> Option<(f64, f64)> {
    let me = Me::in_world(world, i, 0);
    world
        .ships
        .iter()
        .enumerate()
        .filter(|(j, o)| *j != i && o.freq != world.ships[i].freq && o.is_alive())
        .map(|(_, o)| {
            let p = o.pos.pixels();
            let (x, y) = (f64::from(p.x), f64::from(p.y));
            let bearing = ((x - me.x).atan2(-(y - me.y)) / std::f64::consts::TAU).rem_euclid(1.0);
            let mut turn = (bearing - me.heading).rem_euclid(1.0);
            if turn > 0.5 {
                turn -= 1.0;
            }
            (turn, (x - me.x).hypot(y - me.y))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// A pilot with `at` starts, and starts again after each death, at the
/// centre of that tile, at rest.
fn place(world: &mut World, i: usize, p: &PilotSpec) {
    if let Some((x, y)) = p.at {
        let s = &mut world.ships[i];
        s.pos = oss_sim::Pos::from_pixels(x * 16 + 8, y * 16 + 8);
        s.vel = oss_sim::Vel::default();
    }
}

/// Speeds below this, in pixels a second, count as still.
const STILL_PX_S: f64 = 2.0;

/// Time in a safe tile, time nearly still there, and ticks it pressed a
/// weapon there (which stops a ship dead instead of firing).
fn count_safety(world: &World, i: usize, input: &ShipInput, m: &mut Metrics) {
    let ship = &world.ships[i];
    if !ship.is_alive() {
        return;
    }
    let me = Me::in_world(world, i, ship.freq as i16);
    if !crate::safety::safe_at(&world.map, me.x, me.y) {
        return;
    }
    m.safe_ticks += 1;
    if me.vx.hypot(me.vy) < STILL_PX_S {
        m.safe_still_ticks += 1;
    }
    if input.gun || input.bomb || input.mine || input.burst || input.thor || input.decoy {
        m.safe_fire_ticks += 1;
    }
}

#[cfg(test)]
mod tests;
