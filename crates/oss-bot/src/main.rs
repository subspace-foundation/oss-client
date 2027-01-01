//! `oss-bot`: a headless SubSpace client for tests and load swarms.
//!
//! Connects (negotiating its encryption exactly as the graphical client does: the
//! automatic order, read from the mechanism registry by strength), logs in, enters
//! an arena, takes the settings and map (cached), answers security checks, and
//! either sits in spectator mode or flies a simulated ship around, sending
//! positions (and optionally firing). Many bots can run in one process.
//!
//! A bot that asks for extensions also takes the zone's packs and runs their
//! scripts headless (see [`oss_bot::packs`]); `--key` presses keys for them,
//! and `--pack` runs a pack from a folder or zip in place of the zone's.

use oss_session::security::{
    Identities, MechanismRegistry, SecurityMode, client_handshake, context, fingerprint,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oss_bot::aim::{AimKnobs, Arms};
use oss_bot::arena;
use oss_bot::behave::{self, Behaviour, Brain};
use oss_bot::dodge::{DodgeKnobs, Dodger};
use oss_bot::drawlog::{self, DrawLog};
use oss_bot::packs::{BotPacks, LOCAL_PACK_IDX, Out};
use oss_bot::perception::{Knobs, Overrides, Perception, Senses};
use oss_bot::probe::{self, Manoeuvre, PHASE_TICKS, Trace};
use oss_bot::skill::{Level, Skill};
use oss_sandbox::client::{PackSettings, Player as PackPlayer};
use oss_session::map::{MapCache, default_cache_dir};
use oss_session::pack::Pack;
use oss_session::pack::PackCache;
use oss_session::sim::{arena_world, own_position, weapon_for};
use oss_session::udp::UdpDriver;
use oss_session::{
    MAX_NAME, SPECTATOR, Session, SessionConfig, SessionEvent, State, chat_type, name_refusal,
};
use oss_sim::fixed::Rng;
use oss_sim::{Pos, ShipInput, Vel, World};

/// The `--help` text for the mechanisms in `mechanisms`: the words `--security`
/// accepts, and the order `auto` tries, are read from them.
fn usage(mechanisms: &MechanismRegistry) -> String {
    let security =
        oss_session::security::usage(mechanisms, "Bots do not remember server keys.", 25, 80);
    USAGE.replace("{security}", &security)
}

/// The lines the bot logs at start about its security, read from its
/// mechanisms: what it supports, weakest first, and the order `auto` tries.
fn startup_lines(mechanisms: &MechanismRegistry) -> [String; 2] {
    oss_session::security::startup_lines(mechanisms)
}

/// The `--help` text, with `{security}` for the part read from the mechanisms.
const USAGE: &str = "\
Usage: oss-bot --server <host:port> [options]
       oss-bot bench --pilot <pilot> --pilot <pilot> [options]
                         (offline bot fights; oss-bot bench --help)

Options:
  --server <host:port>   Zone to connect to (required)
  --name <name>          Login name (default oss-bot; numbered when --count > 1)
  --password <pw>        Password (default empty; without it, the OSS_BOT_PASSWORD
                         environment variable, which other users can't list)
  --arena <name>         Arena to enter (default: any public arena)
  --ship <1-8|spec>      Ship to fly (default spec)
  --count <n>            Run n bots (default 1)
  --fly                  Fly around (needs a ship): thrust, turn and shoot at random
  --chase                Fly after the nearest enemy and fire at it, or fly around
                         when there is none (needs a ship)
  --patrol <x,y;x,y;…>   Fly to each waypoint (pixels) in turn and loop, up to 64,
                         firing at enemies ahead on the way (needs a ship)
  --guard <region>       Stay in the map region of that name (from the map's eLVL
                         regions) and go after enemies inside it (needs a ship)
  --commands             Ask the zone for its command list once in the arena, and
                         print it each time it arrives
  --chat <text>          Say this in public chat once in the arena; :name:text
                         sends it privately to that player once they're here
  --new-user             Create the name when the zone offers to (it does not
                         know it). Without this a bot declines and disconnects.
                         Subgame forgets its accounts when the zone restarts, so a
                         bot needs this against a zone that has just come up
  --no-client-features   Send the plain 444 in the login, advertising no client
                         features (batched positions), as the original client
                         does: for a zone that objects to them
  --no-extensions        Send no extension CAPS after login: stay a classic
                         client, for a zone that objects to the unknown packet
  --no-pack-list         Offer extensions without pack_list, as a client from
                         before it: the zone lists only the packs that fit in
                         its CAPS_ACK
  --no-packs             Offer the extensions (faster position updates, larger
                         datagrams) but download and run none of the zone's
                         packs. A zone holds a client out of an arena that
                         requires a pack it hasn't fetched, so a bot the zone
                         listed a required pack that still hasn't entered 5 s
                         after logging in says so and leaves
  --duration <secs>      Disconnect after this long (default: run until Ctrl+C)
  --map-cache <dir>      Where downloaded maps are kept
  --pack-cache <dir>     Where downloaded packs are kept; a pack found there
                         is not downloaded again (default: none, download
                         every time)
  --pack <dir|zip>       Run this pack (a folder or zip, checked like a
                         downloaded one) in place of the zone's pack with the
                         same pack_id, on that pack's index, so its DATA
                         reaches the zone. A pack the zone does not list runs
                         too, but its DATA goes nowhere. Repeatable.
  --key <secs>:<key>     Press a key for the zone's pack scripts that many
                         seconds after entering the arena, e.g. --key 1:F3
                         --key 1.5:2 opens the Voice Menu and asks for clip 2
                         (repeatable). A bot binds no keys of its own
  --security <mode>      {security}
  --identity <file>      Offer an OpenSec identity key, one per bot number and
                         zone, kept in <file> (made if missing); a renamed bot
                         keeps its key
  --manoeuvre <how>      Fly a scripted manoeuvre instead of the random walk
                         (needs --ship): stationary, straight, turning,
                         thrusting, weave, or cycle (each in turn, 3 s each)
  --fire-every <ticks>   With --manoeuvre: fire the gun every n ticks
  --start <x>,<y>        With --manoeuvre: start there (pixels), and go back
                         there when a phase ends more than 600 pixels away
  --die-every <secs>     Report a death every n seconds, killed by the first
                         other player in the arena (for timing kill messages)
  --skill <level>        easy, normal, hard or expert: sets the senses (for
                         human senses), aim, dodging and pathing together.
                         Each of those flags given goes over it. Without
                         it, every knob has its own default
  --skill-file <file>    The knobs one by one, name = value a line (a
                         skill line starts from that level), for tuning
  --senses <how>         human (default): the brain learns what the network
                         says late and reacts like a player, so it can be
                         snuck up on; machine: no added delay or reaction
                         time, and every ship the zone sends. Either way it
                         never sees a cloaked enemy, nor a stealthed one off
                         screen. Each setting below goes over the profile:
  --perceive-ms <ms>     How late the brain learns what the network says
                         (human 100, machine 0)
  --react-ms <ms>        How long before the brain acts on a ship coming into
                         view or changing course (human 300, machine 0)
  --react-spread-ms <ms> How much the reaction time varies, either way
                         (human 80, machine 0)
  --aware-px <px>        How far the brain sees other ships (human 900,
                         machine as far as the zone sends)
  --radar-px <px>        Hunting radius in pixels (default whole map)
  --aim-error <headings> Error added to each shot's aim, up to this many of
                         the 40 headings either way (default 0)
  --lead <share>         How much of the computed lead the aim uses, 0 to 1
                         (default 1)
  --accel <on|off>       Whether the lead adds the target's acceleration
                         (default on)
  --reserve <share>      Energy kept back, as a share of the maximum
                         (default 0.3)
  --weapons <which>      gun, gun,bombs (bombs when no gun shot is good) or
                         value (the most damage per energy; default)
  --bounces <n>          Wall bounces a bounce shot may make, where shots
                         bounce: 0 (none) to 2 (default 2)
  --dodge-ms <ms>        How far ahead the brain looks to dodge shots and
                         walls, 0 (no dodging) to 2000 (default 600)
  --dodge-candidates <n> How many manoeuvres it tries, 2 to 16 (default 16)
  --goals on|off         Whether the brain chooses goals: engage, evade,
                         retreat and recharge, reposition (default on)
  --pathing on|off       Whether the brain routes round walls and holds
                         shots a wall would stop (default on)
  --draw-log <file>      Write what the packs draw, each time a drawing changes,
                         and the pack settings the zone gives them, values and
                         all, one JSON object a line (see docs/testing.md).
                         Without it a bot logs only the settings' keys, and
                         how many calls a drawing has at RUST_LOG=debug
  --trace <file>         Write every position sent and received, with the
                         wall clock, as CSV (one bot only; see
                         docs/latency-audit.md)
  --poll-ms <ms>         Sleep this long between polls (default 5)
  -v, --verbose          Log every bot's events (default: bot 1 only)
  -h, --help             Show this help
  --version              Show the version and exit";

/// What the command line asks for.
enum Parsed {
    /// Run the bots with these options.
    Run(Box<Options>),
    /// `-h` / `--help`.
    Help,
    /// `--version`.
    Version,
}

/// The line `--version` prints: the program's name and version, as the first
/// line of `--help` also gives them.
fn version_line() -> String {
    format!("oss-bot {}", env!("CARGO_PKG_VERSION"))
}

struct Options {
    server: String,
    name: String,
    password: String,
    arena: Option<String>,
    ship: u8,
    count: usize,
    fly: bool,
    commands: bool,
    chat: Option<String>,
    duration: Option<Duration>,
    map_cache: Option<PathBuf>,
    pack_cache: Option<PathBuf>,
    /// `--pack` paths, in order.
    packs: Vec<PathBuf>,
    /// The `--pack` packs, loaded by `main` before any bot connects.
    local_packs: Vec<(PathBuf, Pack)>,
    keys: Vec<(f32, String)>,
    verbose: bool,
    security: SecurityMode,
    identity: Option<PathBuf>,
    new_user: bool,
    no_client_features: bool,
    no_extensions: bool,
    no_pack_list: bool,
    no_packs: bool,
    manoeuvre: Option<Manoeuvre>,
    /// `--chase`, `--patrol` or `--guard`.
    behaviour: Option<Behaviour>,
    fire_every: u32,
    start: Option<(i32, i32)>,
    die_every: Option<Duration>,
    /// How the brain senses the arena (`--senses`), and each setting given
    /// over it (`--perceive-ms`, `--react-ms`, `--react-spread-ms`, `--aware-px`, `--radar-px`).
    senses: Senses,
    senses_over: Overrides,
    /// The human senses of its skill level (`--skill`, `--skill-file`).
    human: Knobs,
    skill: Option<Skill>,
    skill_file: Option<PathBuf>,
    /// How the brain aims and fires (`--aim-error`, `--lead`, `--accel`,
    /// `--reserve`, `--weapons`).
    aim: AimKnobs,
    /// How the brain looks ahead to dodge (`--dodge-ms`, `--dodge-candidates`).
    dodge: DodgeKnobs,
    /// Whether the brain chooses goals (`--goals`).
    goals: bool,
    /// Whether the brain routes round walls (`--pathing`).
    pathing: bool,
    trace: Option<PathBuf>,
    /// `--draw-log`.
    draw_log: Option<PathBuf>,
    poll: Duration,
}

impl Options {
    /// The perception settings: the `--senses` profile, with each setting
    /// given on its own over it.
    fn perception(&self) -> Knobs {
        // Machine senses are the same at every level.
        let base = match self.senses {
            Senses::Machine => Senses::Machine.knobs(),
            Senses::Human => self.human,
        };
        self.senses_over.over(base)
    }
}

/// A whole number of milliseconds, at most 10 seconds.
fn ms(v: &str, flag: &str) -> Result<u32, String> {
    v.parse()
        .ok()
        .filter(|&ms| ms <= 10_000)
        .ok_or_else(|| format!("{flag} must be milliseconds, 0 to 10000"))
}

/// The environment variable a password can come in instead of `--password`.
/// A program that starts bots (oss-server's `bots` module) puts a bot's
/// one-time pass here, since any local user can list a command line.
const PASSWORD_ENV: &str = "OSS_BOT_PASSWORD";

/// How long a `--no-packs` bot that the zone listed a required pack waits
/// to enter its arena after logging in before it takes the zone to be
/// holding it for that pack, and leaves. Entry normally takes well under a
/// second. oss-server holds a client that was listed a required pack and
/// never asks for it for `Extensions:PackWaitSeconds` (30 by default); at 0
/// it holds such a client for ever. (Its 30 s fallback at 0 is only for a
/// pack the zone hasn't announced yet, which isn't this case.)
const PACK_HOLD_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether a bot should give up on entering: it runs no packs, the zone
/// listed one or more as required, and it has waited `waited` since logging
/// in without entering an arena.
fn held_for_packs(
    no_packs: bool,
    required: &[String],
    waited: Option<std::time::Duration>,
    entered: bool,
) -> bool {
    no_packs && !required.is_empty() && !entered && waited.is_some_and(|w| w >= PACK_HOLD_LIMIT)
}

/// The password to log in with: `--password` when given, else the
/// environment's.
fn password_or_env(given: String, env: Option<String>) -> String {
    if given.is_empty() {
        env.unwrap_or_default()
    } else {
        given
    }
}

fn parse_args(
    mut args: impl Iterator<Item = String>,
    mechanisms: &MechanismRegistry,
) -> Result<Parsed, String> {
    let mut o = Options {
        server: String::new(),
        name: "oss-bot".into(),
        password: String::new(),
        arena: None,
        ship: SPECTATOR,
        count: 1,
        fly: false,
        commands: false,
        chat: None,
        duration: None,
        map_cache: None,
        pack_cache: None,
        packs: Vec::new(),
        local_packs: Vec::new(),
        keys: Vec::new(),
        verbose: false,
        security: SecurityMode::Auto,
        identity: None,
        new_user: false,
        no_client_features: false,
        no_extensions: false,
        no_pack_list: false,
        no_packs: false,
        manoeuvre: None,
        behaviour: None,
        fire_every: 0,
        start: None,
        die_every: None,
        senses: Senses::Human,
        senses_over: Overrides::default(),
        human: Knobs::default(),
        skill: None,
        skill_file: None,
        aim: AimKnobs::default(),
        dodge: DodgeKnobs::default(),
        goals: true,
        pathing: true,
        trace: None,
        draw_log: None,
        poll: Duration::from_millis(5),
    };
    let mut knob_sets: Vec<(String, String)> = Vec::new();
    while let Some(a) = args.next() {
        let mut value = |n: &str| args.next().ok_or_else(|| format!("{n} needs a value"));
        match a.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "--version" => return Ok(Parsed::Version),
            "--server" => o.server = value("--server")?,
            "--name" => o.name = value("--name")?,
            "--password" => o.password = value("--password")?,
            "--arena" => o.arena = Some(value("--arena")?),
            "--new-user" => o.new_user = true,
            "--no-client-features" => o.no_client_features = true,
            "--no-extensions" => o.no_extensions = true,
            "--no-pack-list" => o.no_pack_list = true,
            "--no-packs" => o.no_packs = true,
            "--ship" => {
                let v = value("--ship")?;
                o.ship = if v.eq_ignore_ascii_case("spec") {
                    SPECTATOR
                } else {
                    v.parse::<u8>()
                        .ok()
                        .filter(|s| (1..=8).contains(s))
                        .ok_or("--ship must be 1-8 or spec")?
                        - 1
                }
            }
            "--count" => {
                o.count = value("--count")?
                    .parse()
                    .ok()
                    .filter(|&n| (1..=1000).contains(&n))
                    .ok_or("--count must be 1-1000")?
            }
            "--fly" => o.fly = true,
            "--chase" => {
                set_behaviour(&mut o, Behaviour::Chase)?;
            }
            "--patrol" => {
                let v = value("--patrol")?;
                let b = Behaviour::patrol(&v)
                    .ok_or("--patrol must be 1-64 waypoints x,y;x,y;... in pixels (0-16383)")?;
                set_behaviour(&mut o, b)?;
            }
            "--guard" => {
                let v = value("--guard")?;
                if v.trim().is_empty() {
                    return Err("--guard must name a region of the map".into());
                }
                set_behaviour(&mut o, Behaviour::Guard(v.trim().to_owned()))?;
            }
            "--commands" => o.commands = true,
            "--security" => {
                let word = value("--security")?;
                o.security = SecurityMode::parse(&word, mechanisms).map_err(|_| {
                    format!(
                        "--security must be {}, not `{word}`",
                        oss_session::security::words(mechanisms)
                    )
                })?
            }
            "--identity" => o.identity = Some(value("--identity")?.into()),
            "--chat" => o.chat = Some(value("--chat")?),
            "--duration" => {
                let s: f64 = value("--duration")?
                    .parse()
                    .map_err(|_| "--duration must be seconds")?;
                o.duration = Some(Duration::from_secs_f64(s.max(0.0)));
            }
            "--map-cache" => o.map_cache = Some(PathBuf::from(value("--map-cache")?)),
            "--pack-cache" => o.pack_cache = Some(PathBuf::from(value("--pack-cache")?)),
            "--pack" => o.packs.push(PathBuf::from(value("--pack")?)),
            "--key" => {
                let v = value("--key")?;
                let (at, key) = v
                    .split_once(':')
                    .and_then(|(t, k)| Some((t.parse::<f32>().ok()?, k)))
                    .filter(|(t, k)| t.is_finite() && *t >= 0.0 && !k.is_empty())
                    .ok_or("--key must be <secs>:<key>, e.g. 1.5:F3")?;
                o.keys.push((at, key.to_string()));
            }
            "--manoeuvre" => {
                let v = value("--manoeuvre")?;
                o.manoeuvre = Some(Manoeuvre::parse(&v).ok_or(
                    "--manoeuvre must be stationary, straight, turning, thrusting, weave or cycle",
                )?);
                o.fly = true;
            }
            "--fire-every" => {
                o.fire_every = value("--fire-every")?
                    .parse()
                    .map_err(|_| "--fire-every must be ticks")?
            }
            "--start" => {
                let v = value("--start")?;
                o.start = Some(
                    v.split_once(',')
                        .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
                        .filter(|&(x, y): &(i32, i32)| {
                            (0..16384).contains(&x) && (0..16384).contains(&y)
                        })
                        .ok_or("--start must be <x>,<y> in pixels")?,
                )
            }
            "--die-every" => {
                let s: f64 = value("--die-every")?
                    .parse()
                    .ok()
                    .filter(|s: &f64| s.is_finite() && *s > 0.0)
                    .ok_or("--die-every must be seconds")?;
                o.die_every = Some(Duration::from_secs_f64(s));
            }
            "--senses" => {
                o.senses =
                    Senses::parse(&value("--senses")?).ok_or("--senses must be human or machine")?
            }
            "--perceive-ms" => {
                o.senses_over.perceive_ms = Some(ms(&value("--perceive-ms")?, "--perceive-ms")?)
            }
            "--react-ms" => o.senses_over.react_ms = Some(ms(&value("--react-ms")?, "--react-ms")?),
            "--react-spread-ms" => {
                o.senses_over.react_spread_ms =
                    Some(ms(&value("--react-spread-ms")?, "--react-spread-ms")?)
            }
            "--aware-px" | "--radar-px" => {
                let setting = if a == "--aware-px" {
                    &mut o.senses_over.aware_px
                } else {
                    &mut o.senses_over.radar_px
                };
                *setting = value(&a)?
                    .parse()
                    .ok()
                    .filter(|&px: &u32| (1..=16384).contains(&px))
                    .map(f64::from)
                    .map(Some)
                    .ok_or_else(|| format!("{a} must be pixels, 1 to 16384"))?
            }
            "--aim-error" | "--lead" | "--accel" | "--reserve" | "--weapons" | "--bounces"
            | "--dodge-ms" | "--dodge-candidates" => {
                // Checked now, set over the skill level once all are read.
                let (k, v) = (a[2..].replace('-', "_"), value(&a)?);
                Level::default()
                    .set(&k, &v)
                    .map_err(|e| format!("--{}", e.replace('_', "-")))?;
                knob_sets.push((k, v));
            }
            "--goals" | "--pathing" => {
                let v = value(&a)?;
                if v != "on" && v != "off" {
                    return Err(format!("{a} must be on or off"));
                }
                knob_sets.push((a[2..].to_string(), v));
            }
            "--skill" => {
                o.skill = Some(
                    Skill::parse(&value("--skill")?)
                        .ok_or("--skill must be easy, normal, hard or expert")?,
                )
            }
            "--skill-file" => o.skill_file = Some(PathBuf::from(value("--skill-file")?)),
            "--trace" => o.trace = Some(PathBuf::from(value("--trace")?)),
            "--draw-log" => o.draw_log = Some(PathBuf::from(value("--draw-log")?)),
            "--poll-ms" => {
                o.poll = Duration::from_millis(
                    value("--poll-ms")?
                        .parse()
                        .ok()
                        .filter(|&ms| ms <= 100)
                        .ok_or("--poll-ms must be 0-100")?,
                )
            }
            "-v" | "--verbose" => o.verbose = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if o.server.is_empty() {
        return Err("--server is required".into());
    }
    if o.no_packs && !o.packs.is_empty() {
        return Err("--pack does not go with --no-packs".into());
    }
    if o.behaviour.is_some() && o.manoeuvre.is_some() {
        return Err("--manoeuvre does not go with --chase, --patrol or --guard".into());
    }
    if o.trace.is_some() && o.count != 1 {
        return Err("--trace is for one bot (--count 1)".into());
    }
    // The client's name box stops at MAX_NAME, and a zone is never sent a
    // longer name. The numbered names are checked too: the number goes on the
    // end, so the last bot's is the longest.
    let longest = if o.count > 1 {
        format!("{}{}", o.name, o.count)
    } else {
        o.name.clone()
    };
    if longest.chars().count() > MAX_NAME {
        return Err(format!(
            "the name {longest:?} is longer than {MAX_NAME} characters"
        ));
    }
    if let Some(why) = name_refusal(&o.name) {
        return Err(format!("--name: {why}"));
    }
    // The level, the skill file over it, then each knob given on its own.
    let mut level = o.skill.map_or_else(Level::default, Skill::level);
    if let Some(path) = &o.skill_file {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("--skill-file {}: {e}", path.display()))?;
        level = Level::read(&text, level)
            .map_err(|e| format!("--skill-file {}: {e}", path.display()))?;
    }
    for (k, v) in &knob_sets {
        level
            .set(k, v)
            .map_err(|e| format!("--{}", e.replace('_', "-")))?;
    }
    o.human = level.senses;
    o.aim = level.aim;
    o.dodge = level.dodge;
    o.goals = level.goals;
    o.pathing = level.pathing;
    Ok(Parsed::Run(Box::new(o)))
}

/// Takes one of `--chase`, `--patrol` and `--guard` (which also mean `--fly`).
fn set_behaviour(o: &mut Options, b: Behaviour) -> Result<(), String> {
    if o.behaviour.is_some() {
        return Err("give one of --chase, --patrol and --guard".into());
    }
    o.behaviour = Some(b);
    o.fly = true;
    Ok(())
}

/// One bot: a session, its socket, and (when flying) a simulation of its ship.
struct Bot {
    label: String,
    session: Session,
    driver: UdpDriver,
    loud: bool,
    map: Option<Vec<u8>>,
    green_seed: u32,
    /// How its brain aims, and the seed for its aim errors.
    aim: (AimKnobs, u32),
    /// How its brain looks ahead to dodge ([`oss_bot::dodge`]).
    dodger: Dodger,
    /// Whether its brain chooses goals ([`oss_bot::goals`]).
    goals: bool,
    /// Whether its brain routes round walls ([`oss_bot::path`]).
    pathing: bool,
    world: Option<World>,
    rng: Rng,
    chatted: bool,
    last_step_ms: u64,
    /// The zone's packs, running headless.
    packs: BotPacks,
    /// When the bot reached the arena, for `--key`.
    playing_since: Option<Instant>,
    /// How many `--key` presses are done.
    keys_done: usize,
    last_pack_tick: Instant,
    /// When the packs last drew (they draw 10 times a second).
    last_pack_draw: Instant,
    /// Players killed who have not moved since: packs don't see them.
    dead: std::collections::BTreeSet<i16>,
    /// `--manoeuvre`'s state and `--trace`'s file.
    probe: Probe,
    /// `--draw-log`'s file, shared by every bot.
    draw_log: Option<Rc<RefCell<DrawLog>>>,
    /// `--chase`, `--patrol` or `--guard`, once flying. `Err` when it cannot be done (a
    /// `--guard` region the map lacks): the ship then holds still.
    brain: Option<Result<Brain, ()>>,
    /// The brain's only view of the other players.
    perception: Perception,
    /// When it logged in, and whether it has entered an arena since.
    logged_in_at: Option<Instant>,
    entered: bool,
    /// Required packs the zone listed that `--no-packs` won't fetch.
    required_unfetched: Vec<String>,
}

/// What a measuring bot keeps (see [`oss_bot::probe`]).
#[derive(Default)]
struct Probe {
    trace: Option<Trace>,
    /// The controls of the last tick, as trace bits.
    last_input: u8,
    /// Wall-clock microseconds at session millisecond 0.
    wall_base_us: i64,
    last_death: Option<Instant>,
}

impl Probe {
    fn line(&mut self, args: std::fmt::Arguments) {
        if let Some(t) = self.trace.as_mut() {
            t.line(args);
        }
    }

    /// The wall clock at session time `ms`, in microseconds.
    fn wall(&self, ms: u64) -> i64 {
        self.wall_base_us + ms as i64 * 1000
    }
}

impl Bot {
    fn log(&self, msg: impl std::fmt::Display) {
        if self.loud {
            log::info!("[{}] {msg}", self.label);
        }
    }

    /// The transport limits the connection sends and accepts with now (see
    /// `max_datagram` in the extension spec), for logs and end-to-end checks.
    fn log_limits(&self) {
        let (accept, send) = self.session.connection().limits();
        self.log(format_args!(
            "transport: sends datagrams up to {} B with {} reliables in flight; accepts up to {} B",
            send.max_datagram, send.window, accept.max_datagram
        ));
    }

    /// The `COMPRESSED` frames this bot received and sent (spec page
    /// `compression`), for logs and end-to-end checks.
    fn log_compression(&self) {
        let c = self.session.compression();
        self.log(format_args!(
            "compressed: {} frame(s) in, {} B on the wire for {} B; {} out, {} B for {} B; {} dropped",
            c.frames_in, c.wire_in, c.raw_in, c.frames_out, c.wire_out, c.raw_out, c.dropped
        ));
    }

    fn handle_events(&mut self, opts: &Options, cache: &MapCache) {
        while let Some(ev) = self.session.poll_event() {
            match ev {
                SessionEvent::Connected => {
                    let cipher = self.session.cipher_name().unwrap_or("?");
                    self.log(format!("connected ({cipher})"));
                }
                SessionEvent::LoginFailed {
                    message, zone_text, ..
                } => {
                    let why = zone_text.as_deref().unwrap_or(message);
                    log::warn!("[{}] login failed: {why}", self.label)
                }
                // Only reached without --new-user: with it the session says yes
                // by itself. A bot has nobody to ask, so it declines.
                SessionEvent::NewUserRequired { name, .. } => {
                    log::warn!(
                        "[{}] the zone does not know {name:?}; pass --new-user to create it",
                        self.label
                    );
                    self.session.disconnect();
                }
                // A bot fills in no forms: sending none is legal, and the zone
                // lets it in either way.
                SessionEvent::RegistrationWanted => {
                    self.log("the zone asks for a registration form; skipping it");
                    self.session.skip_registration();
                }
                SessionEvent::LoggedIn => {
                    self.logged_in_at = Some(Instant::now());
                    self.log("logged in")
                }
                SessionEvent::EnteredArena { pid } => {
                    self.entered = true;
                    self.probe.line(format_args!("me,{pid}"));
                    self.log(format_args!("entering arena as pid {pid}"));
                    // The session dropped the last arena's pack settings.
                    let out = self.packs.settings(None, None);
                    self.carry(out);
                }
                SessionEvent::PackSettings { pack_idx } => {
                    let Some(held) = self.session.pack_settings(pack_idx) else {
                        continue;
                    };
                    let settings = PackSettings {
                        revision: held.revision,
                        entries: held.entries.clone(),
                        can_configure: held.can_write,
                    };
                    // Keys only: a value may be anything the zone keeps.
                    let keys: Vec<&str> = settings.entries.keys().map(String::as_str).collect();
                    self.log(format_args!(
                        "pack settings for pack_idx {pack_idx}: revision {}, {} key(s){}{}{}",
                        settings.revision,
                        keys.len(),
                        if keys.is_empty() { "" } else { ": " },
                        keys.join(" "),
                        if settings.can_configure {
                            ", may configure"
                        } else {
                            ""
                        }
                    ));
                    if let Some(log) = &self.draw_log {
                        log.borrow_mut().line(&drawlog::settings_line(
                            probe::wall_us() / 1000,
                            &self.label,
                            pack_idx,
                            &settings,
                        ));
                    }
                    let out = self.packs.settings(Some(pack_idx), Some(settings));
                    self.carry(out);
                }
                SessionEvent::PackConfigured { pack_idx, status } => {
                    self.log(format_args!(
                        "pack settings change for pack_idx {pack_idx}: {status}"
                    ));
                    let out = self.packs.configured(pack_idx, status);
                    self.carry(out);
                }
                SessionEvent::MapNeeded { name, checksum } => {
                    if cache
                        .load(&name)
                        .is_some_and(|d| self.session.use_cached_map(&d))
                    {
                        self.log(format_args!("map {name} from cache"));
                    } else {
                        self.log(format_args!("downloading map {name} (crc {checksum:08x})"));
                        self.session.download_map();
                    }
                }
                SessionEvent::MapReady {
                    name,
                    data,
                    downloaded,
                } => {
                    if downloaded && let Err(e) = cache.store(&name, &data) {
                        log::warn!("[{}] couldn't cache map {name}: {e}", self.label);
                    }
                    self.log(format_args!("map {name} ready ({} bytes)", data.len()));
                    self.log_limits();
                    self.map = Some(data);
                }
                SessionEvent::MapRejected { name, reason } => log::error!(
                    "[{}] map {name} {reason}; left the zone rather than answer its \
                     checks with it",
                    self.label
                ),
                SessionEvent::Refused { reason } => {
                    log::error!("[{}] {reason}; left the zone", self.label)
                }
                SessionEvent::Seeds { green_seed, .. } => self.green_seed = green_seed,
                SessionEvent::ExtGranted { ref grant, .. } => {
                    match grant.caps.max_datagram {
                        Some(n) => self.log(format_args!("max_datagram {n} granted")),
                        None => self.log("max_datagram not granted"),
                    }
                    if grant.caps.compress.is_empty() {
                        self.log("compress not granted");
                    } else {
                        self.log("compress (zstd) granted");
                    }
                    self.log_limits();
                }
                SessionEvent::PackReady {
                    listing,
                    pack,
                    cached,
                } => {
                    let from = if cached {
                        "from the cache"
                    } else {
                        "downloaded"
                    };
                    log::info!(
                        "[{}] pack {} {} ready ({from})",
                        self.label,
                        pack.manifest.pack_id,
                        pack.manifest.version
                    );
                    if !self.start_local(opts, &pack.manifest.pack_id, listing.pack_idx) {
                        let out = self.packs.start(&pack, listing.pack_idx);
                        self.carry(out);
                    }
                }
                SessionEvent::PackFailed { listing, .. } if opts.no_packs && listing.required => {
                    log::info!(
                        "[{}] the zone lists pack {} as required; --no-packs runs none, so an \
                         arena that needs it will hold this bot out",
                        self.label,
                        listing.pack.id
                    );
                    self.required_unfetched.push(listing.pack.id);
                }
                SessionEvent::PackFailed { listing, reason } => {
                    log::warn!(
                        "[{}] pack {} inactive: {reason}",
                        self.label,
                        listing.pack.id
                    );
                    self.start_local(opts, &listing.pack.id, listing.pack_idx);
                }
                SessionEvent::ExtData { pack_idx, payload } => {
                    let out = self.packs.ext(pack_idx, &payload);
                    self.carry(out);
                }
                SessionEvent::Playing => {
                    self.playing_since.get_or_insert_with(Instant::now);
                    // A --pack pack the zone did not list (none of its listings
                    // started it) still runs, on an index the zone never grants.
                    for (_, pack) in &opts.local_packs {
                        if !self.packs.has(&pack.manifest.pack_id) {
                            self.start_local(opts, &pack.manifest.pack_id, LOCAL_PACK_IDX);
                        }
                    }
                    let n = self.session.players().count();
                    self.log(format_args!("in the arena with {n} player(s)"));
                    self.packs.set_view(self.pack_me(), self.pack_visible());
                    let arena = self.session.config().arena.clone().unwrap_or_default();
                    let out = self.packs.arena(Some(&arena));
                    self.carry(out);
                    if opts.commands && !self.session.want_commands() {
                        self.log(format_args!(
                            "the zone did not grant command discovery: no list to print"
                        ));
                    }
                    // Servers start you as a spectator; ask for the ship.
                    let current = self.session.me().map(|p| p.ship).unwrap_or(SPECTATOR);
                    if opts.ship != SPECTATOR && current != opts.ship {
                        self.session.set_ship(opts.ship);
                    } else if opts.fly && opts.ship != SPECTATOR {
                        self.start_flying(opts.ship, opts.start, opts.behaviour.as_ref());
                    }
                }
                SessionEvent::PlayerEntered(pid) => {
                    let me = self.me_id();
                    if let (Some(w), Some(p)) = (self.world.as_mut(), self.session.player(pid)) {
                        arena::set_player_ship(w, me, pid, p.ship, p.freq);
                    }
                    if let Some(p) = self.session.player(pid) {
                        self.log(format_args!(
                            "{} entered (ship {}, freq {})",
                            p.name,
                            p.ship + 1,
                            p.freq
                        ));
                    }
                }
                SessionEvent::PlayerLeft(pid) => {
                    self.dead.remove(&pid);
                    self.perception.forget(pid);
                    let me = self.me_id();
                    if let Some(w) = self.world.as_mut() {
                        arena::remove_player(w, me, pid);
                    }
                    self.log(format_args!("pid {pid} left"))
                }
                SessionEvent::ShipChanged { pid, ship, freq }
                    if Some(pid) == self.session.pid() =>
                {
                    self.log(format_args!("now in ship {} on freq {freq}", ship + 1));
                    if opts.fly && ship != SPECTATOR && self.world.is_none() {
                        self.start_flying(ship, opts.start, opts.behaviour.as_ref());
                    }
                }
                SessionEvent::ShipChanged { pid, ship, freq } => {
                    // A new ship is a new sight: it shows with its next report.
                    self.perception.forget(pid);
                    let me = self.me_id();
                    if let Some(w) = self.world.as_mut() {
                        arena::set_player_ship(w, me, pid, ship, freq);
                    }
                }
                SessionEvent::FreqChanged { pid, freq } => {
                    if let Some(w) = self.world.as_mut() {
                        arena::set_player_freq(w, pid, freq);
                    }
                }
                SessionEvent::Chat {
                    kind, name, text, ..
                } => {
                    let who = name.unwrap_or_default();
                    self.log(format_args!("chat({kind}) {who}> {text}"));
                }
                SessionEvent::Kill { killer, killed, .. } => {
                    self.dead.insert(killed);
                    let now = self.driver.now_ms() as f64;
                    self.perception.killed(killed, now);
                    let me = self.me_id();
                    if let Some(w) = self.world.as_mut() {
                        arena::player_killed(w, me, killed, killer);
                    }
                    self.probe
                        .line(format_args!("kill,{},{killer},{killed}", probe::wall_us()));
                    self.log(format_args!("{killer} killed {killed}"))
                }
                // A dead player's next position means they are back.
                SessionEvent::PlayerMoved { pid, pos } => {
                    self.dead.remove(&pid);
                    let (me, age) = (self.me_id(), self.report_age(&pos));
                    if pid as u16 != me
                        && let Some(p) = self.session.player(pid)
                    {
                        let now = self.driver.now_ms() as f64;
                        self.perception
                            .report(pid, p.freq, p.ship, &pos, age * 10, now);
                    }
                    if let Some(w) = self.world.as_mut() {
                        arena::apply_report(w, me, pid, &pos, age, &mut Vec::new());
                    }
                }
                SessionEvent::LateWeapon { pid, pos } => {
                    let (me, age) = (self.me_id(), self.report_age(&pos));
                    if let Some(w) = self.world.as_mut() {
                        arena::fire_late(w, me, pid, &pos, age, &mut Vec::new());
                    }
                }
                SessionEvent::Commands => {
                    let list = self.session.commands().iter().map(pack_command).collect();
                    let out = self.packs.set_commands(list);
                    self.carry(out);
                    if opts.commands {
                        if self.session.commands_current() {
                            self.print_commands();
                        } else {
                            self.log(format_args!("the command list changed"));
                            self.session.want_commands();
                        }
                    }
                }
                SessionEvent::ShipReset => {
                    if let Some(w) = self.world.as_mut()
                        && !w.ships.is_empty()
                    {
                        w.respawn(0);
                    }
                }
                SessionEvent::Closed(reason) => {
                    log::warn!("[{}] disconnected: {reason:?}", self.label);
                    self.log_compression();
                }
                // The session has already hung up. A bot is pointed at one zone
                // on purpose, so it says where it was sent rather than going.
                SessionEvent::Redirected { server, arena, .. } => log::warn!(
                    "[{}] the zone redirects to {server}{}; run again with --server {server}",
                    self.label,
                    arena.map(|a| format!(", arena {a:?}")).unwrap_or_default()
                ),
                _ => {}
            }
        }
    }

    /// Starts the `--pack` pack with this `pack_id`, if there is one, on
    /// `pack_idx`. Whether there was.
    fn start_local(&mut self, opts: &Options, pack_id: &str, pack_idx: u16) -> bool {
        let Some((path, pack)) = opts
            .local_packs
            .iter()
            .find(|(_, p)| p.manifest.pack_id == pack_id)
        else {
            return false;
        };
        let on = if pack_idx == LOCAL_PACK_IDX {
            "the zone does not list it, so its DATA goes nowhere".to_string()
        } else {
            format!("in place of the zone's, on pack index {pack_idx}")
        };
        log::info!(
            "[{}] pack {} {} from {} ({on})",
            self.label,
            pack_id,
            pack.manifest.version,
            path.display()
        );
        let out = self.packs.start(pack, pack_idx);
        self.carry(out);
        true
    }

    /// Carries out what the packs did: sends go to the zone, the rest is
    /// logged (always, whatever `--verbose` says: a test reads these lines).
    fn carry(&mut self, out: Vec<Out>) {
        for o in out {
            match o {
                Out::Send { pack_idx, payload } => {
                    if !self.session.send_ext_data(pack_idx, &payload) {
                        log::warn!(
                            "[{}] pack DATA on {pack_idx}: the zone did not grant it",
                            self.label
                        );
                    }
                }
                Out::Configure {
                    pack,
                    pack_idx,
                    changes,
                } => {
                    let keys = changes.keys().cloned().collect::<Vec<_>>().join(" ");
                    match self.session.configure_pack(pack_idx, &changes) {
                        Ok(()) => log::info!(
                            "[{}] pack {pack} configures the zone's settings: {keys}",
                            self.label
                        ),
                        Err(e) => {
                            log::warn!(
                                "[{}] pack {pack} settings change not sent: {}",
                                self.label,
                                e.name()
                            );
                            let out = self.packs.configured(pack_idx, e.name());
                            self.carry(out);
                        }
                    }
                }
                Out::Played { pack, asset } => {
                    log::info!("[{}] pack {pack} plays {asset}", self.label)
                }
                Out::Print { pack, line } => log::info!("[{}] [{pack}] {line}", self.label),
                Out::Burst { pack, burst } => log::debug!(
                    "[{}] pack {pack} bursts {} particles",
                    self.label,
                    burst.count
                ),
                Out::ChatLine { pack, text } => {
                    log::info!("[{}] pack {pack} fills the chat line: {text}", self.label)
                }
                Out::Error { pack, message } => {
                    log::warn!("[{}] pack {pack}: {message}", self.label)
                }
                // A bot has no screen; RUST_LOG=debug shows how much is
                // drawn, and --draw-log what.
                Out::Drew { pack, layer, ops } => {
                    log::debug!(
                        "[{}] pack {pack} draws {} call(s) on the {layer:?} layer",
                        self.label,
                        ops.len()
                    );
                    if let Some(log) = &self.draw_log {
                        log.borrow_mut().line(&drawlog::drawing_line(
                            probe::wall_us() / 1000,
                            &self.label,
                            &pack,
                            layer,
                            &ops,
                        ));
                    }
                }
            }
        }
    }

    /// The bot as `oss.me()` shows it, placed where its ship is when it flies.
    fn pack_me(&self) -> Option<PackPlayer> {
        let me = self.session.me()?;
        let pos = self
            .world
            .as_ref()
            .and_then(|w| w.ships.first())
            .map(|s| s.pos.pixels())
            .map(|p| (p.x as f64, p.y as f64))
            .or_else(|| me.position.map(|p| (p.x as f64, p.y as f64)));
        Some(PackPlayer {
            pid: Some(me.pid as i64),
            name: Some(me.name.clone()),
            ship: Some(me.ship as i64),
            freq: Some(me.freq as i64),
            x: pos.map(|p| p.0),
            y: pos.map(|p| p.1),
            ..PackPlayer::default()
        })
    }

    /// The zone's command list, one line each: `?name args  (targets) summary`.
    fn print_commands(&self) {
        let list = self.session.commands();
        self.log(format_args!("{} command(s):", list.len()));
        for c in list {
            let args = if c.args.is_empty() {
                String::new()
            } else {
                format!(" {}", c.args)
            };
            let mut how = Vec::new();
            for (bit, word) in [
                (oss_session::commands::targets::NONE, "public"),
                (oss_session::commands::targets::PLAYER, "player"),
                (oss_session::commands::targets::TEAM, "team"),
                (oss_session::commands::targets::ARENA, "arena"),
            ] {
                if c.targets & bit != 0 {
                    how.push(word);
                }
            }
            let category = if c.category.is_empty() {
                String::new()
            } else {
                format!(" [{}]", c.category)
            };
            self.log(format_args!(
                "  ?{}{args}  ({}){category} {}",
                c.name,
                how.join(","),
                c.summary
            ));
        }
    }

    /// The players a pack sees in view ([`oss_bot::packs::visible_players`]).
    fn pack_visible(&self) -> Vec<PackPlayer> {
        oss_bot::packs::visible_players(self.pack_me(), self.session.players(), &self.dead)
    }

    /// Presses the `--key` keys that are due and runs the packs' ticks.
    fn run_packs(&mut self, keys: &[(f32, String)]) {
        // A pack that reads the command list keeps it current.
        if self.packs.wants_commands() {
            self.session.want_commands();
        }
        if let Some(since) = self.playing_since {
            let t = since.elapsed().as_secs_f32();
            while let Some((at, key)) = keys.get(self.keys_done) {
                if *at > t {
                    break;
                }
                self.keys_done += 1;
                self.log(format_args!("key {key}"));
                let out = self.packs.key(key);
                self.carry(out);
            }
        }
        let dt = self.last_pack_tick.elapsed().as_secs_f64();
        self.last_pack_tick = Instant::now();
        if self.packs.any() {
            self.packs.set_view(self.pack_me(), self.pack_visible());
            let out = self.packs.tick(dt);
            self.carry(out);
            if self.last_pack_draw.elapsed() >= Duration::from_millis(100) {
                self.last_pack_draw = Instant::now();
                let out = self.packs.draw();
                self.carry(out);
            }
        }
    }

    fn start_flying(&mut self, ship: u8, start: Option<(i32, i32)>, b: Option<&Behaviour>) {
        let (Some(map), Some(settings)) = (self.map.as_ref(), self.session.settings()) else {
            return;
        };
        let (mut world, _) = arena_world(map, settings, self.green_seed);
        world.prize_seed = self.green_seed;
        let pid = self.session.pid().unwrap_or(0) as u16;
        let freq = self.session.me().map(|p| p.freq).unwrap_or(0) as u16;
        world.add_ship(pid, ship, freq);
        if let Some((x, y)) = start {
            world.ships[0].pos = Pos::from_pixels(x, y);
            world.ships[0].vel = Vel::default();
        }
        // Everyone else in a ship, placed by their next report.
        for p in self.session.players() {
            arena::set_player_ship(&mut world, pid, p.pid, p.ship, p.freq);
        }
        let s = &world.ships[0];
        let arms = Arms::new(&world.settings, s.kind, s.guns, s.bombs)
            .bouncing(s.has(oss_sim::cap::BOUNCING_BULLETS));
        let radius = world.settings.ships[usize::from(s.kind.min(7))].radius_pixels();
        self.perception.set_ships(&world.settings, world.prize_seed);
        let tiles = Arc::new(world.map.clone());
        let map = self.goals.then(|| tiles.clone());
        // The path grid, once per map.
        let grid = self
            .pathing
            .then(|| Arc::new(oss_bot::path::PathGrid::new(&tiles, radius)));
        let pathing = self.pathing;
        self.world = Some(world);
        let (knobs, seed) = self.aim;
        self.brain = b.map(|b| {
            Brain::new(b.clone(), self.map.as_deref())
                .map(|b| b.with_arms(arms, knobs, seed))
                .map(|b| match map {
                    Some(m) => b.with_goals(Some(m)),
                    None => b,
                })
                .map(|b| if pathing { b.with_map(tiles, grid) } else { b })
                .map_err(|e| {
                    // Every bot says it: each may be in a different arena.
                    log::error!("{}: {e}; holding still", self.label);
                })
        });
    }

    /// The bot's player id, as its world knows it.
    fn me_id(&self) -> u16 {
        self.session.pid().unwrap_or(0) as u16
    }

    /// How old a report is at the world's current time.
    fn report_age(&self, pos: &oss_session::RemotePosition) -> u32 {
        arena::report_age(self.session.server_ticks(self.last_step_ms), pos)
    }

    /// Advances the simulated ship to `now` and sends positions/weapons.
    fn fly(&mut self, now: u64, opts: &Options) {
        let Some(world) = self.world.as_mut() else {
            return;
        };
        let mut fired = None;
        // The other players as the brain may know them now.
        self.perception.advance(now as f64);
        let others: Vec<behave::Other> = match self.brain {
            Some(Ok(_)) => {
                let p = world.ships[0].pos.pixels();
                let freq = self.session.me().map_or(0, |p| p.freq);
                self.perception
                    .others(f64::from(p.x), f64::from(p.y), freq, now as f64)
            }
            _ => Vec::new(),
        };
        let freq = self.session.me().map_or(0, |p| p.freq);
        // And the enemies on its radar, for a chasing bot to hunt.
        if let Some(Ok(brain)) = &mut self.brain {
            let p = world.ships[0].pos.pixels();
            brain.set_radar(self.perception.radar(
                f64::from(p.x),
                f64::from(p.y),
                freq,
                now as f64,
            ));
        }
        while self.last_step_ms + 10 <= now {
            self.last_step_ms += 10;
            let t = world.tick;
            let r = self.rng.next_u32();
            let input = match (&mut self.brain, opts.manoeuvre) {
                (Some(Ok(brain)), _) => {
                    let s = &world.ships[0];
                    brain.set_arms(
                        Arms::new(&world.settings, s.kind, s.guns, s.bombs)
                            .bouncing(s.has(oss_sim::cap::BOUNCING_BULLETS)),
                    );
                    let me = behave::Me::in_world(world, 0, freq);
                    brain.set_threat(self.dodger.dodging());
                    // A chasing bot with no enemy, near or on its radar, roams.
                    let chosen = brain
                        .input(&me, &others)
                        .unwrap_or_else(|| behave::roam(t, r));
                    // Then it looks ahead, to dodge and keep off walls.
                    self.dodger.adjust(world, 0, chosen)
                }
                (Some(Err(())), _) => {
                    world.ships[0].vel = Vel::default();
                    ShipInput::default()
                }
                (None, Some(m)) => {
                    if t.is_multiple_of(PHASE_TICKS) {
                        steer(
                            world,
                            m.at(t),
                            t,
                            opts.start,
                            &mut self.probe,
                            self.last_step_ms,
                        );
                    }
                    m.input(t, opts.fire_every)
                }
                (None, None) => behave::roam(t, r),
            };
            // Whatever its brain, dodger or random walk chose, a bot never
            // fires in a safe zone: that stops it dead (oss_bot::safety).
            let input = if opts.manoeuvre.is_none() {
                let me = behave::Me::in_world(world, 0, freq);
                oss_bot::safety::hold_fire(&world.map, me.x, me.y, me.vx, me.vy, input)
            } else {
                input
            };
            if opts
                .manoeuvre
                .is_some_and(|m| m.at(t) == Manoeuvre::Stationary)
            {
                world.ships[0].vel = Vel::default();
            }
            let bits = probe::input_bits(&input);
            if bits != self.probe.last_input {
                self.probe.last_input = bits;
                let at = self.probe.wall(self.last_step_ms);
                self.probe.line(format_args!("in,{at},{bits}"));
            }
            self.session.set_steering(&input);
            let events = world.step(&[input]);
            for ev in &events {
                if fired.is_none() {
                    fired = weapon_for(ev, &world.ships[0]);
                }
                // A hit seen to land on another ship, for its energy.
                if let oss_sim::Event::ShipHit { ship, damage, .. } = *ev
                    && ship != world.ships[0].id
                {
                    self.perception
                        .hit(ship as i16, f64::from(damage), self.last_step_ms as f64);
                }
            }
            let me = world.ships[0].id;
            if let Some((killer, bounty)) = arena::own_death(world, me, &events) {
                // As a client does: the zone hears of the death from the one who died.
                self.session.send_death(killer, bounty);
                self.probe
                    .line(format_args!("death,{},{killer}", probe::wall_us()));
                log::info!("[{}] killed by pid {killer}", self.label);
            }
            if self.probe.trace.is_some() {
                let s = &world.ships[0];
                let (p, v) = (s.pos.pixels(), s.vel.to_wire());
                let phase = opts.manoeuvre.map_or(0, |m| m.at(t).number());
                let at = self.probe.wall(self.last_step_ms);
                self.probe.line(format_args!(
                    "self,{at},{t},{},{},{},{},{},{bits},{phase}",
                    p.x,
                    p.y,
                    v.x,
                    v.y,
                    s.direction()
                ));
            }
        }
        let ship = &world.ships[0];
        if fired.is_some() || self.session.position_due(now) {
            let pos = own_position(ship, fired);
            self.session.send_position(now, &pos);
            let time = self.session.server_ticks(now);
            self.probe.line(format_args!(
                "tx,{},{},{},{},{},{},{time},{}",
                probe::wall_us(),
                pos.x,
                pos.y,
                pos.x_speed,
                pos.y_speed,
                pos.rotation,
                pos.weapon.kind()
            ));
        }
        if let Some(every) = opts.die_every {
            let last = *self.probe.last_death.get_or_insert_with(Instant::now);
            let me = self.session.pid();
            let killer = self
                .session
                .players()
                .map(|p| p.pid)
                .find(|&p| Some(p) != me);
            if last.elapsed() >= every
                && let Some(killer) = killer
            {
                self.probe.last_death = Some(Instant::now());
                self.session.send_death(killer, 0);
                self.probe
                    .line(format_args!("death,{},{killer}", probe::wall_us()));
            }
        }
    }

    /// Logs every position update decoded since the last call.
    fn trace_received(&mut self, now: u64) {
        if self.probe.trace.is_none() {
            return;
        }
        let at = probe::wall_us();
        let ticks = self.session.server_ticks(now);
        for t in self.session.take_traced_positions() {
            let p = t.pos;
            let w = p.weapon.map_or(0, |w| w.kind());
            self.probe.line(format_args!(
                "rx,{at},{},{},{},{},{},{},{},{w},{ticks},{}",
                t.pid, p.x, p.y, p.x_speed, p.y_speed, p.rotation, p.server_ticks, p.uplink
            ));
        }
    }
}

/// At the start of a `--manoeuvre` phase: a ship that has wandered more than
/// 600 pixels from `--start` is put back there, and the straight phase starts
/// at a steady speed, the other way each cycle so it comes back.
fn steer(
    world: &mut World,
    m: Manoeuvre,
    tick: u32,
    start: Option<(i32, i32)>,
    probe: &mut Probe,
    step_ms: u64,
) {
    let ship = &mut world.ships[0];
    if let Some((x, y)) = start {
        let p = ship.pos.pixels();
        if (p.x - x).abs().max((p.y - y).abs()) > 600 {
            ship.pos = Pos::from_pixels(x, y);
            ship.prev_pos = ship.pos;
            ship.vel = Vel::default();
            probe.line(format_args!("warp,{}", probe.wall(step_ms)));
        }
    }
    ship.vel = match m {
        Manoeuvre::Straight => {
            let cycle = tick / (PHASE_TICKS * 5);
            let sign = if cycle.is_multiple_of(2) { 1 } else { -1 };
            Vel::from_wire(sign * 1500, 0)
        }
        _ => Vel::default(),
    };
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    if std::env::args().nth(1).as_deref() == Some("bench") {
        match oss_bot::bench::cli(std::env::args().skip(2)) {
            Ok(Some(oss_bot::bench::ladder::Outcome::Report(report))) => print!("{report}"),
            Ok(Some(oss_bot::bench::ladder::Outcome::Failed(report))) => {
                print!("{report}");
                std::process::exit(1);
            }
            Ok(None) => println!("{}", oss_bot::bench::USAGE),
            Err(e) => {
                eprintln!("error: {e}\n\n{}", oss_bot::bench::USAGE);
                std::process::exit(2);
            }
        }
        return;
    }
    let mechanisms = MechanismRegistry::builtin();
    let mut opts = match parse_args(std::env::args().skip(1), &mechanisms) {
        Ok(Parsed::Run(o)) => *o,
        Ok(Parsed::Help) => {
            println!("{}\n\n{}", version_line(), usage(&mechanisms));
            return;
        }
        Ok(Parsed::Version) => {
            println!("{}", version_line());
            return;
        }
        Err(e) => {
            eprintln!("error: {e}\n\n{}", usage(&mechanisms));
            std::process::exit(2);
        }
    };
    opts.password = password_or_env(
        std::mem::take(&mut opts.password),
        std::env::var(PASSWORD_ENV).ok(),
    );
    for line in startup_lines(&mechanisms) {
        log::info!("{line}");
    }
    for path in &opts.packs {
        match oss_session::pack::load_local(path) {
            Ok(pack) => opts.local_packs.push((path.clone(), pack)),
            Err(e) => {
                eprintln!("error: {}: {e}", path.display());
                std::process::exit(1);
            }
        }
    }
    let cache = MapCache::new(
        opts.map_cache
            .clone()
            .unwrap_or_else(|| default_cache_dir(&opts.server)),
    );

    let draw_log = opts
        .draw_log
        .as_ref()
        .map(|path| match DrawLog::create(path) {
            Ok(log) => Rc::new(RefCell::new(log)),
            Err(e) => {
                eprintln!("error: --draw-log {}: {e}", path.display());
                std::process::exit(1);
            }
        });
    let mut bots = Vec::new();
    for i in 0..opts.count {
        let name = if opts.count > 1 {
            format!("{}{}", opts.name, i + 1)
        } else {
            opts.name.clone()
        };
        let driver = match UdpDriver::connect(&opts.server) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("error: {}: {e}", opts.server);
                std::process::exit(1);
            }
        };
        let cfg = SessionConfig {
            name: name.clone(),
            password: opts.password.clone(),
            arena: opts.arena.clone(),
            ship: opts.ship,
            machine_id: bot_machine_id(i),
            new_user: opts.new_user,
            client_features: if opts.no_client_features {
                0
            } else {
                oss_session::SUPPORTED_CLIENT_FEATURES
            },
            extensions: if opts.no_extensions {
                None
            } else {
                SessionConfig::default()
                    .extensions
                    .map(|c| oss_proto::ext::Capabilities {
                        pack_list: c.pack_list && !opts.no_pack_list,
                        // a bot plays no sound: it takes no pack cues
                        pack_cues: false,
                        ..c
                    })
            },
            ..Default::default()
        };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1)
            .wrapping_add(i as u32 * 7919);
        // One identity per bot number and zone, kept across runs and renames.
        let identity = opts.identity.as_deref().map(|path| {
            let id = Identities::load(path)
                .for_server(&format!("bot{}@{}", i + 1, opts.server))
                .unwrap_or_else(|e| {
                    eprintln!("error: {}: {e}", path.display());
                    std::process::exit(1);
                });
            if i == 0 || opts.verbose {
                println!("[{name}] identity {}", fingerprint(&id.public()));
            }
            id
        });
        // Bots remember no server keys, so nothing is pinned.
        let negotiation =
            match client_handshake(&mechanisms, &opts.security, &context(seed, None, identity)) {
                Ok(n) => n,
                Err(e) => {
                    eprintln!("error: --security {}: {e}", opts.security);
                    std::process::exit(2);
                }
            };
        let mut session = Session::with_negotiation(cfg, driver.now_ms(), negotiation);
        let mut probe = Probe {
            wall_base_us: probe::wall_us() as i64 - driver.now_ms() as i64 * 1000,
            ..Default::default()
        };
        if let Some(path) = &opts.trace {
            match Trace::create(path) {
                Ok(t) => probe.trace = Some(t),
                Err(e) => {
                    eprintln!("error: --trace {}: {e}", path.display());
                    std::process::exit(1);
                }
            }
            session.trace_positions(true);
        }
        session.set_pack_cache(opts.pack_cache.clone().map(PackCache::new));
        session.set_fetch_packs(!opts.no_packs);
        bots.push(Bot {
            label: name,
            session,
            driver,
            loud: i == 0 || opts.verbose,
            map: None,
            green_seed: 0,
            aim: (opts.aim, seed.rotate_left(13) | 1),
            goals: opts.goals,
            pathing: opts.pathing,
            dodger: Dodger::new(opts.dodge, {
                let k = opts.perception();
                f64::from(k.perceive_ms + k.react_ms)
            }),
            world: None,
            rng: Rng::new(seed | 1),
            chatted: false,
            last_step_ms: 0,
            packs: BotPacks::default(),
            playing_since: None,
            keys_done: 0,
            last_pack_tick: Instant::now(),
            last_pack_draw: Instant::now(),
            dead: Default::default(),
            probe,
            draw_log: draw_log.clone(),
            brain: None,
            perception: Perception::new(opts.perception(), seed.rotate_left(7) | 1),
            logged_in_at: None,
            entered: false,
            required_unfetched: Vec::new(),
        });
    }
    log::info!("{} bot(s) connecting to {}", bots.len(), opts.server);

    let start = Instant::now();
    loop {
        let mut open = 0;
        for bot in &mut bots {
            if bot.session.state() == State::Closed {
                continue;
            }
            open += 1;
            if let Err(e) = bot.driver.pump(&mut bot.session) {
                log::warn!("[{}] socket error: {e}", bot.label);
                bot.session.disconnect();
            }
            bot.trace_received(bot.driver.now_ms());
            bot.handle_events(&opts, &cache);
            if held_for_packs(
                opts.no_packs,
                &bot.required_unfetched,
                bot.logged_in_at.map(|t| t.elapsed()),
                bot.entered,
            ) {
                log::warn!(
                    "[{}] the zone is holding this bot out of its arena for required pack(s) {}, \
                     which --no-packs does not run: leaving",
                    bot.label,
                    // taken, so the bot leaves once
                    std::mem::take(&mut bot.required_unfetched).join(", ")
                );
                bot.session.disconnect();
                let _ = bot.driver.send_pending(&mut bot.session);
                continue;
            }
            let now = bot.driver.now_ms();
            if bot.world.is_none() {
                bot.last_step_ms = now;
            }
            if bot.session.state() == State::Playing {
                if let Some(text) = opts.chat.as_ref().filter(|_| !bot.chatted) {
                    match private_chat(text) {
                        // :name:text waits until that player is in the arena.
                        Some((to, msg)) => {
                            let pid = bot
                                .session
                                .players()
                                .find(|p| p.name.eq_ignore_ascii_case(to))
                                .map(|p| p.pid);
                            if let Some(pid) = pid {
                                bot.session.send_chat(chat_type::PRIVATE, pid, msg);
                                bot.chatted = true;
                            }
                        }
                        None => {
                            bot.session.send_chat(chat_type::PUBLIC, 0, text);
                            bot.chatted = true;
                        }
                    }
                }
                bot.run_packs(&opts.keys);
                if bot.world.is_some() {
                    bot.fly(now, &opts);
                } else if bot.session.position_due(now) {
                    // Spectators still report in so the server knows they're alive.
                    bot.session.send_position(now, &Default::default());
                }
            }
            let _ = bot.driver.send_pending(&mut bot.session);
        }
        if open == 0 {
            log::info!("all bots disconnected");
            break;
        }
        if opts.duration.is_some_and(|d| start.elapsed() >= d) {
            for bot in &mut bots {
                bot.log_compression();
                bot.session.disconnect();
                let _ = bot.driver.send_pending(&mut bot.session);
            }
            log::info!("time is up; disconnected");
            break;
        }
        std::thread::sleep(opts.poll);
    }
    for bot in bots {
        if let Some(t) = bot.probe.trace
            && let Err(e) = t.finish()
        {
            eprintln!("error: writing the trace: {e}");
            std::process::exit(1);
        }
    }
    if let Some(log) = draw_log.and_then(|l| Rc::try_unwrap(l).ok())
        && let Err(e) = log.into_inner().finish()
    {
        eprintln!("error: writing the draw log: {e}");
        std::process::exit(1);
    }
}

/// `:name:text` → (name, text), Continuum's private-message syntax.
/// Bot `i`'s machine id: one of its own, so a zone can tell the bots of a
/// swarm apart and a ban on one does not reach the rest. Not the computer's,
/// which every bot would otherwise share.
fn bot_machine_id(i: usize) -> u32 {
    0x0B07_0000 + i as u32
}

fn private_chat(text: &str) -> Option<(&str, &str)> {
    let (to, msg) = text.strip_prefix(':')?.split_once(':')?;
    (!to.is_empty()).then_some((to, msg))
}

/// A zone command as `oss.commands()` gives it.
fn pack_command(c: &oss_session::commands::CommandEntry) -> oss_sandbox::client::Command {
    use oss_session::commands::targets;
    oss_sandbox::client::Command {
        name: c.name.clone(),
        args: c.args.clone(),
        summary: c.summary.clone(),
        category: c.category.clone(),
        help: c.help.clone(),
        targets: [
            (targets::NONE, "none"),
            (targets::PLAYER, "player"),
            (targets::TEAM, "team"),
            (targets::ARENA, "arena"),
        ]
        .into_iter()
        .filter(|(bit, _)| c.targets & bit != 0)
        .map(|(_, w)| w.to_string())
        .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--key` takes `<secs>:<key>` and repeats; `--pack-cache` a directory.
    #[test]
    fn pack_keys_and_cache_are_taken_from_the_command_line() {
        let o = parse("--server x:1 --pack-cache packs --key 1:F3 --key 1.5:2")
            .unwrap()
            .unwrap();
        assert_eq!(o.pack_cache, Some(PathBuf::from("packs")));
        assert!(o.packs.is_empty());
        assert_eq!(o.keys, [(1.0, "F3".to_string()), (1.5, "2".to_string())]);
        assert_eq!(o.draw_log, None, "off by default");
        let o = parse("--server x:1 --draw-log d.jsonl").unwrap().unwrap();
        assert_eq!(o.draw_log, Some(PathBuf::from("d.jsonl")));
        assert!(parse("--server x:1 --draw-log").is_err());
        for bad in ["--key F3", "--key x:F3", "--key 1:", "--key -1:F3"] {
            assert!(parse(&format!("--server x:1 {bad}")).is_err(), "{bad}");
        }
    }

    /// Without `--password` the password comes from the environment, and a
    /// value that starts with `-` is still the value of the flag before it.
    #[test]
    fn the_password_may_come_from_the_environment_and_values_may_start_with_a_dash() {
        let o = parse("--server x:1 --name Kestrel --arena -x")
            .unwrap()
            .unwrap();
        assert_eq!(o.arena.as_deref(), Some("-x"));
        assert_eq!(o.password, "");
        assert_eq!(password_or_env(o.password, Some("pass".into())), "pass");
        let o = parse("--server x:1 --password given").unwrap().unwrap();
        assert_eq!(password_or_env(o.password, Some("pass".into())), "given");
        assert_eq!(password_or_env(String::new(), None), "");
    }

    /// `--pack` repeats and keeps its order.
    #[test]
    fn local_packs_are_taken_from_the_command_line() {
        let o = parse("--server x:1 --pack mine --pack other.zip")
            .unwrap()
            .unwrap();
        assert_eq!(o.packs, [PathBuf::from("mine"), PathBuf::from("other.zip")]);
        assert!(parse("--server x:1 --pack").is_err());
    }

    #[test]
    fn each_bot_keeps_its_own_machine_id() {
        assert_eq!(bot_machine_id(0), 0x0B07_0000);
        assert_eq!(bot_machine_id(1), 0x0B07_0001);
        assert_eq!(bot_machine_id(41), 0x0B07_0029);
    }

    use oss_session::security::{Era, MechanismInUse};
    use oss_session::test_zone::dummy_mechanism;

    fn parse(s: &str) -> Result<Option<Options>, String> {
        match parse_args(
            s.split_whitespace().map(String::from),
            &MechanismRegistry::builtin(),
        )? {
            Parsed::Run(o) => Ok(Some(*o)),
            Parsed::Help | Parsed::Version => Ok(None),
        }
    }

    impl Parsed {
        /// The options to run with, where the line asks to run.
        fn options(self) -> Options {
            match self {
                Parsed::Run(o) => *o,
                Parsed::Help | Parsed::Version => panic!("the help or the version, not a run"),
            }
        }
    }

    /// What `s` asks for, by name, or `None` for a command-line error.
    fn asks(s: &str) -> Option<&'static str> {
        match parse_args(
            s.split_whitespace().map(String::from),
            &MechanismRegistry::builtin(),
        ) {
            Ok(Parsed::Run(_)) => Some("run"),
            Ok(Parsed::Help) => Some("help"),
            Ok(Parsed::Version) => Some("version"),
            Err(_) => None,
        }
    }

    /// `--no-client-features` is the switch for a zone that objects to the
    /// feature bits in the login; without it a bot advertises them.
    #[test]
    fn client_features_can_be_switched_off() {
        assert!(!parse("--server x:1").unwrap().unwrap().no_client_features);
        assert!(
            parse("--server x:1 --no-client-features")
                .unwrap()
                .unwrap()
                .no_client_features
        );
        assert!(usage(&MechanismRegistry::builtin()).contains("\n  --no-client-features "));
    }

    /// `--no-extensions` keeps a bot classic: no `CAPS` after login.
    #[test]
    fn extensions_can_be_switched_off() {
        assert!(!parse("--server x:1").unwrap().unwrap().no_extensions);
        assert!(
            parse("--server x:1 --no-extensions")
                .unwrap()
                .unwrap()
                .no_extensions
        );
        assert!(usage(&MechanismRegistry::builtin()).contains("\n  --no-extensions "));
        assert!(
            parse("--server x:1 --no-pack-list")
                .unwrap()
                .unwrap()
                .no_pack_list
        );
        assert!(usage(&MechanismRegistry::builtin()).contains("\n  --no-pack-list "));
    }

    /// A `--no-packs` bot leaves only when a required pack was listed and it
    /// still hasn't entered once the hold limit has passed since logging in.
    #[test]
    fn a_no_packs_bot_leaves_only_when_held_for_a_required_pack() {
        let req = ["example.voice-menu".to_string()];
        let long = Some(PACK_HOLD_LIMIT);
        let short = Some(PACK_HOLD_LIMIT / 2);
        assert!(held_for_packs(true, &req, long, false));
        assert!(!held_for_packs(true, &req, short, false), "not yet");
        assert!(!held_for_packs(true, &req, long, true), "it got in");
        assert!(!held_for_packs(true, &[], long, false), "nothing required");
        assert!(!held_for_packs(false, &req, long, false), "fetching packs");
        assert!(!held_for_packs(true, &req, None, false), "not logged in");
    }

    /// `--no-packs` keeps the extensions but runs no pack, so it refuses a
    /// `--pack` to run.
    #[test]
    fn packs_can_be_switched_off_without_the_extensions() {
        let o = parse("--server x:1 --no-packs").unwrap().unwrap();
        assert!(o.no_packs && !o.no_extensions && !o.no_pack_list);
        assert!(!parse("--server x:1").unwrap().unwrap().no_packs);
        assert!(usage(&MechanismRegistry::builtin()).contains("\n  --no-packs "));
        match parse("--server x:1 --no-packs --pack mine") {
            Err(e) => assert!(e.contains("--no-packs"), "{e}"),
            Ok(_) => panic!("--pack with --no-packs was taken"),
        }
    }

    /// `--version` is the version, wherever it comes on the line, as `--help`
    /// is the help; the help lists it.
    #[test]
    fn version_is_its_own_answer() {
        assert_eq!(asks("--version"), Some("version"));
        assert_eq!(asks("--server x:1 --version"), Some("version"));
        assert_eq!(asks("--help"), Some("help"));
        assert_eq!(asks("--server x:1"), Some("run"));
        assert_eq!(
            version_line(),
            format!("oss-bot {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(usage(&MechanismRegistry::builtin()).contains("\n  --version "));
    }

    /// A bot's name is held to the client's 23 characters, numbered names
    /// included: the number goes on the end, so ten bots of a 22-character
    /// name would end with a 24-character one.
    #[test]
    fn a_name_longer_than_23_characters_is_refused() {
        let o = parse("--server x:1 --name Abcdefghijklmnopqrs1234")
            .unwrap()
            .unwrap();
        assert_eq!(o.name, "Abcdefghijklmnopqrs1234");
        assert!(parse("--server x:1 --name Abcdefghijklmnopqrs12345").is_err());
        assert!(
            parse("--server x:1 --name Abcdefghijklmnopqrs123 --count 9")
                .unwrap()
                .is_some()
        );
        assert_eq!(
            parse("--server x:1 --name a:b").err().as_deref(),
            Some("--name: Player name cannot contain a colon.")
        );
        assert_eq!(
            parse("--server x:1 --name Abcdefghijklmnopqrs123 --count 10")
                .err()
                .as_deref(),
            Some("the name \"Abcdefghijklmnopqrs12310\" is longer than 23 characters")
        );
    }

    /// The bot negotiates exactly as the client does: `auto` unless told
    /// otherwise, the order read from its mechanisms by strength, so a
    /// mechanism of middle strength lands between OpenSecurity and Subspace.
    /// Naming one mechanism still works.
    #[test]
    fn the_default_is_the_automatic_order_as_in_the_client() {
        let o = parse("--server x:1").unwrap().unwrap();
        assert_eq!(o.security, SecurityMode::Auto);

        let mut mechanisms = MechanismRegistry::builtin();
        mechanisms
            .register(dummy_mechanism(
                "middle@example.org",
                "Middle",
                Era::Modern,
                2000,
            ))
            .unwrap();
        let o = parse_args(
            ["--server", "x:1"].into_iter().map(String::from),
            &mechanisms,
        )
        .unwrap()
        .options();
        let negotiation =
            client_handshake(&mechanisms, &o.security, &context(1, None, None)).unwrap();
        let MechanismInUse::Automatic(progress) = negotiation.mechanism else {
            panic!("the automatic order")
        };
        let rungs: Vec<&str> = progress.rungs().map(|id| id.as_str()).collect();
        assert_eq!(rungs, ["opensec", "middle@example.org", "vie"]);
        assert_eq!(
            startup_lines(&mechanisms)[1],
            "Automatic order: OpenSecurity, then Middle, then Subspace"
        );

        // By name, the old default among them.
        for word in ["vie", "middle@example.org", "none", "OPENSEC"] {
            let o = parse_args(
                ["--server", "x:1", "--security", word]
                    .into_iter()
                    .map(String::from),
                &mechanisms,
            )
            .unwrap()
            .options();
            let negotiation =
                client_handshake(&mechanisms, &o.security, &context(1, None, None)).unwrap();
            assert_eq!(
                negotiation.mechanism.id().map(|id| id.as_str()),
                Some(word.to_ascii_lowercase().as_str())
            );
        }
        assert_eq!(
            parse("--server x:1 --security middle@example.org").err(),
            Some(
                "--security must be auto, none, vie or opensec, not `middle@example.org`"
                    .to_owned()
            )
        );
    }

    /// The start-up lines, exactly, and the help read from the same mechanisms.
    #[test]
    fn the_start_up_lines_and_help_come_from_the_mechanisms() {
        let builtin = MechanismRegistry::builtin();
        assert_eq!(
            startup_lines(&builtin),
            [
                "Mechanisms supported: None, Subspace, OpenSecurity",
                "Automatic order: OpenSecurity, then Subspace",
            ]
        );
        let help = usage(&builtin);
        let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(
                "--security <mode> auto (the default) tries the automatic order, \
                 OpenSecurity, then Subspace,"
            ),
            "{help}"
        );
        assert!(
            flat.contains("Or name one mechanism: none, vie or opensec."),
            "{help}"
        );
        assert!(!help.contains("{security}"));
        // The lines written for `--security` fit, each after the first indented
        // under the option's description.
        let security: Vec<&str> = help
            .lines()
            .skip_while(|l| !l.starts_with("  --security"))
            .take_while(|l| !l.starts_with("  --identity"))
            .collect();
        assert!(security.len() > 1, "{help}");
        for line in &security {
            assert!(line.len() <= 80, "{line:?}");
        }
        for line in &security[1..] {
            assert!(line.starts_with(&" ".repeat(25)), "{line:?}");
        }

        let mut more = MechanismRegistry::builtin();
        more.register(dummy_mechanism(
            "middle@example.org",
            "Middle",
            Era::Modern,
            2000,
        ))
        .unwrap();
        assert_eq!(
            startup_lines(&more)[0],
            "Mechanisms supported: None, Subspace, Middle, OpenSecurity"
        );
        assert!(usage(&more).contains("middle@example.org"));
    }

    #[test]
    fn parses_options() {
        let o = parse("--server 127.0.0.1:5000 --ship 3 --count 20 --fly --duration 1.5")
            .unwrap()
            .unwrap();
        assert_eq!((o.ship, o.count, o.fly), (2, 20, true));
        assert_eq!(o.duration, Some(Duration::from_millis(1500)));
        assert_eq!(
            parse("--server x:1 --ship spec").unwrap().unwrap().ship,
            SPECTATOR
        );
        assert!(parse("--ship 2").is_err());
        assert!(parse("--server x:1 --ship 9").is_err());
        assert!(parse("--help").unwrap().is_none());
    }

    #[test]
    fn goals_are_on_unless_turned_off() {
        assert!(parse("--server x:1").unwrap().unwrap().goals);
        assert!(!parse("--server x:1 --goals off").unwrap().unwrap().goals);
        assert!(parse("--server x:1 --goals on").unwrap().unwrap().goals);
        assert!(parse("--server x:1 --goals maybe").is_err());
        assert!(parse("--server x:1").unwrap().unwrap().pathing);
        let o = parse("--server x:1 --pathing off --bounces 1")
            .unwrap()
            .unwrap();
        assert!(!o.pathing);
        assert_eq!(o.aim.bounces, 1);
        assert!(parse("--server x:1 --bounces 3").is_err());
    }

    #[test]
    fn perception_defaults_to_human_and_takes_each_setting_over_its_profile() {
        let o = parse("--server x:1").unwrap().unwrap();
        assert_eq!(o.perception(), Knobs::default());
        let o =
            parse("--server x:1 --perceive-ms 50 --react-ms 0 --react-spread-ms 0 --aware-px 1200")
                .unwrap()
                .unwrap();
        assert_eq!(
            o.perception(),
            Knobs {
                perceive_ms: 50,
                react_ms: 0,
                react_spread_ms: 0,
                aware_px: 1200.0,
                radar_px: f64::INFINITY,
            }
        );
        let machine = parse("--server x:1 --senses machine").unwrap().unwrap();
        assert_eq!(machine.perception(), Knobs::machine());
        // A setting goes over the profile, given before it or after.
        for args in [
            "--server x:1 --react-ms 200 --senses machine",
            "--server x:1 --senses machine --react-ms 200",
        ] {
            let k = parse(args).unwrap().unwrap().perception();
            assert_eq!((k.react_ms, k.perceive_ms), (200, 0), "{args}");
        }
        assert!(parse("--server x:1 --senses robot").is_err());
        assert!(parse("--server x:1 --react-ms 10001").is_err());
        assert!(parse("--server x:1 --perceive-ms -5").is_err());
        let limited = parse("--server x:1 --radar-px 500 --senses machine")
            .unwrap()
            .unwrap();
        assert_eq!(limited.perception().radar_px, 500.0);
        assert!(parse("--server x:1 --radar-px 0").is_err());
        assert!(parse("--server x:1 --aware-px 0").is_err());
    }

    #[test]
    fn a_skill_level_sets_the_knobs_and_each_flag_goes_over_it() {
        let hard = Skill::Hard.level();
        let o = parse("--server x:1 --skill hard").unwrap().unwrap();
        assert_eq!(o.perception(), hard.senses);
        assert_eq!((o.aim, o.dodge), (hard.aim, hard.dodge));
        let o = parse("--server x:1 --aim-error 0.9 --skill hard --react-ms 250 --pathing off")
            .unwrap()
            .unwrap();
        assert_eq!(o.aim.aim_error, 0.9);
        assert_eq!(o.perception().react_ms, 250);
        assert_eq!(o.perception().perceive_ms, hard.senses.perceive_ms);
        assert!(!o.pathing);
        // Machine senses stay the same at every level.
        for s in Skill::ALL {
            let o = parse(&format!(
                "--server x:1 --senses machine --skill {}",
                s.name()
            ))
            .unwrap()
            .unwrap();
            assert_eq!(o.perception(), Knobs::machine(), "{}", s.name());
            assert_eq!(o.aim, s.level().aim);
        }
        assert!(parse("--server x:1 --skill godlike").is_err());
    }

    #[test]
    fn a_skill_file_sets_knobs_over_the_level() {
        let dir = std::env::temp_dir().join(format!("oss-bot-skill-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tune.toml");
        std::fs::write(&file, "skill = \"easy\"\ndodge_ms = 250 # a little\n").unwrap();
        let args = format!(
            "--server x:1 --skill-file {} --dodge-ms 100",
            file.display()
        );
        let o = parse(&args).unwrap().unwrap();
        assert_eq!(o.aim, Skill::Easy.level().aim);
        // The flag goes over the file.
        assert_eq!(o.dodge.horizon_ms, 100);
        std::fs::write(&file, "dodge_ms = lots\n").unwrap();
        let Err(err) = parse(&format!("--server x:1 --skill-file {}", file.display())) else {
            panic!("a bad value is refused");
        };
        assert!(err.contains("line 1"), "{err}");
        assert!(parse("--server x:1 --skill-file /no/such/file.toml").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_behaviours_are_taken_one_at_a_time_and_mean_flying() {
        let o = parse("--server x:1 --ship 1 --chase").unwrap().unwrap();
        assert_eq!((o.behaviour, o.fly), (Some(Behaviour::Chase), true));
        let o = parse("--server x:1 --ship 1 --patrol 100,200;300,400")
            .unwrap()
            .unwrap();
        assert_eq!(
            o.behaviour,
            Some(Behaviour::Patrol(vec![(100, 200), (300, 400)]))
        );
        let o = parse("--server x:1 --ship 1 --guard Base")
            .unwrap()
            .unwrap();
        assert_eq!(o.behaviour, Some(Behaviour::Guard("Base".into())));
        assert!(o.fly);
        for bad in [
            "--server x:1 --chase --guard Base",
            "--server x:1 --patrol 1,1 --chase",
            "--server x:1 --chase --manoeuvre stationary",
            "--server x:1 --patrol 1,2;3",
            "--server x:1 --patrol 99999,1",
            "--server x:1 --patrol",
            "--server x:1 --guard",
        ] {
            assert_eq!(asks(bad), None, "{bad}");
        }
        // The flying already there stays as it was.
        let o = parse("--server x:1 --ship 1 --manoeuvre stationary")
            .unwrap()
            .unwrap();
        assert_eq!(
            (o.manoeuvre, o.behaviour, o.fly),
            (Some(Manoeuvre::Stationary), None, true)
        );
        let o = parse("--server x:1 --ship 1 --fly").unwrap().unwrap();
        assert_eq!((o.manoeuvre, o.behaviour), (None, None));
    }

    #[test]
    fn a_brain_sees_the_ship_in_pixels_and_turns() {
        let mut world = World::new(
            oss_sim::TileMap::empty(),
            oss_sim::ArenaSettings::sandbox(),
            1,
        );
        world.add_ship(1, 0, 3);
        let ship = &mut world.ships[0];
        ship.pos = Pos::from_pixels(512, 640);
        ship.vel = Vel::from_wire(1500, -300);
        ship.rotation = 10_000;
        let me = behave::Me::in_world(&world, 0, 3);
        assert_eq!((me.x, me.y, me.freq), (512.0, 640.0, 3));
        assert_eq!((me.vx, me.vy), (150.0, -30.0));
        assert!((me.heading - 0.25).abs() < 1e-9, "a quarter turn: right");
    }

    /// The brain flying a ship in the simulation, by the arena's settings, as a bot does.
    fn fly_for(brain: &mut Brain, ticks: u32, others: &[behave::Other]) -> World {
        let mut world = World::new(
            oss_sim::TileMap::empty(),
            oss_sim::ArenaSettings::sandbox(),
            1,
        );
        world.add_ship(1, 0, 0);
        world.ships[0].pos = Pos::from_pixels(8000, 8000);
        world.ships[0].vel = Vel::default();
        for _ in 0..ticks {
            let input = brain
                .input(&behave::Me::in_world(&world, 0, 0), others)
                .unwrap_or_default();
            world.step(&[input]);
        }
        world
    }

    #[test]
    fn a_patrol_flown_in_the_simulation_goes_round_its_waypoints() {
        let points = vec![(8600, 8000), (8600, 8600), (8000, 8600), (8000, 8000)];
        let mut brain = Brain::new(Behaviour::Patrol(points), None).expect("brain");
        let mut rounds = 0;
        let mut last = brain.waypoint();
        let mut world = World::new(
            oss_sim::TileMap::empty(),
            oss_sim::ArenaSettings::sandbox(),
            1,
        );
        world.add_ship(1, 0, 0);
        world.ships[0].pos = Pos::from_pixels(8000, 8000);
        world.ships[0].vel = Vel::default();
        for _ in 0..12_000 {
            let input = brain
                .input(&behave::Me::in_world(&world, 0, 0), &[])
                .unwrap_or_default();
            world.step(&[input]);
            if brain.waypoint() != last {
                last = brain.waypoint();
                rounds += 1;
            }
        }
        assert!(rounds >= 4, "reached only {rounds} waypoints in 2 minutes");
    }

    #[test]
    fn a_chase_flown_in_the_simulation_closes_on_the_enemy() {
        let enemy = behave::Other {
            pid: 7,
            freq: 1,
            x: 9000.0,
            y: 7400.0,
            vx: 0.0,
            vy: 0.0,
            turn: 0.0,
            ..Default::default()
        };
        let mut brain = Brain::new(Behaviour::Chase, None).expect("brain");
        let world = fly_for(&mut brain, 3_000, &[enemy]);
        let p = world.ships[0].pos.pixels();
        let d = (f64::from(p.x) - enemy.x).hypot(f64::from(p.y) - enemy.y);
        assert!(d < 400.0, "still {d:.0} pixels away after 30 s");
    }

    #[test]
    fn the_help_lists_the_behaviours() {
        let help = usage(&MechanismRegistry::builtin());
        for flag in [
            "--chase",
            "--patrol <x,y;x,y;…>",
            "--guard <region>",
            "--fly",
            "--manoeuvre",
        ] {
            assert!(help.contains(flag), "{flag}");
        }
    }

    #[test]
    fn private_chat_syntax() {
        assert_eq!(private_chat(":Bob:?ban -t 5"), Some(("Bob", "?ban -t 5")));
        assert_eq!(private_chat("hello :there:"), None);
        assert_eq!(private_chat("::x"), None);
        let o = parse("--server x:1 --identity ids.txt").unwrap().unwrap();
        assert_eq!(o.identity, Some(PathBuf::from("ids.txt")));
    }
}
