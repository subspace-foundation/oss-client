# oss-bot

**A SubSpace client with no window.** It connects to a zone, logs in, enters an arena, takes the
arena's settings and map, answers the zone's security checks, and then either sits in spectator
mode or flies a ship around — thrusting, turning and firing — sending its position as a player
would. Many bots can run in one process.

It is for people who run or build zones: checking that a zone is up and accepting players,
watching a new arena from inside, or putting a load of players on a server before real ones
arrive. It is built on `oss-session`, the same session layer the graphical
[oss-client](https://github.com/osubspace/oss-client) uses, so what it proves about a server
applies to the client too.

It draws nothing and plays no sound, so it needs no graphics or sound files. A zone's
[packs](../../examples/voice-menu) still run in it: the bot downloads them (or takes them from
`--pack-cache`), runs their scripts in the same sandbox as the graphical client, presses the keys
`--key` names for them, and logs each sound a pack plays instead of playing it.

## Run it

```sh
oss-bot --server 127.0.0.1:5000 --name MyBot --password secret
```

Replace the address with the zone's, and the name and password with an account the zone accepts.
On a zone that does not know the name -- one that has just started and keeps no accounts, say --
add `--new-user`: when the zone offers to create the name, the bot says yes. Without it the bot
declines and disconnects, since it has nobody to ask. The bot prints each step as it happens — connected, logged
in, entering the arena, downloading the map — so a zone that stops it part-way shows where.

**`oss-bot --help` lists the options the program you have accepts** — not every build of the bot
takes every option below, and the list it prints is the one to trust. The main ones:

| option | what it does |
|---|---|
| `--server <host:port>` | the zone to connect to (required) |
| `--name <name>`, `--password <pw>` | the account to log in with; without `--password`, the password is read from `OSS_BOT_PASSWORD`, which keeps it off the command line |
| `--arena <name>` | the arena to enter; otherwise any public one |
| `--ship <1-8\|spec>` | the ship to fly, or spectator mode (the default) |
| `--fly` | fly around and fire at random (needs a ship) |
| `--chase` | fly after the nearest enemy (another freq) and fire when it is in front and in range; with no enemy in the arena, fly around as `--fly` does |
| `--patrol <x,y;x,y;…>` | fly to each waypoint in turn, in pixels (0–16383), and loop; up to 64. It fires at an enemy in front of it and in range, without leaving its route |
| `--guard <region>` | stay in the map region of that name (the map's eLVL regions, by exact name, or in any case if no region has the exact name), braking to a stop inside it, and go after enemies that come into it; a map without that region is reported and the ship holds still |
| `--count <n>` | run *n* bots in one process; their names are numbered |
| `--chat <text>` | say this once in the arena |
| `--duration <secs>` | leave after this long, instead of running until Ctrl+C |
| `--security <mode>` | which encryption to use: `auto` (the default) negotiates exactly as the graphical client does, trying the automatic order and stepping down when a server does not answer; a mechanism's name (`vie`, `opensec`, `none`) uses that one alone. `--help` lists the names this build has |
| `--pack-cache <dir>` | keep downloaded packs here; a pack already there is not downloaded again |
| `--key <secs>:<key>` | press a key for the packs' scripts that long after entering the arena (repeatable) |
| `--no-extensions` | stay a classic client: ask for no packs |
| `--no-packs` | keep the extensions (faster position updates, as players get) but download and run none of the zone's packs. A zone holds a client out of an arena that requires a pack it hasn't fetched, so a bot the zone listed a required pack that still hasn't entered its arena 5 s after logging in logs which pack and leaves. Use it in arenas that require no pack |
| `--version` | print the program's name and version, and leave |

`--chase`, `--patrol` and `--guard` (one at a time) fly the ship as a player would, by the arena's
settings: the bot only chooses the keys. Space has no drag, so it steers on its velocity rather
than straight at its target, and slows to arrive. oss-server's `bots` module starts bots with
these options.

A flying bot sees the other players' ships and shots as a client does: each position is carried
forward by its age, and each weapon fired is recreated in the bot's simulation. So its ship is hit
by the shots that would hit a player there, loses energy, and dies; it then tells the zone who
killed it, as a client does, and comes back after the arena's `EnterDelay`. As for a player, a safe
zone takes no damage.

The brain sees the other ships only through a perception layer, and by default (`--senses human`)
it knows no more than a player would, and no sooner: what comes from the network reaches it
`--perceive-ms` late (100), since a bot on the zone's own host would otherwise see everything
first; a ship coming into view or changing course changes its plan only after `--react-ms` (300,
varying by `--react-spread-ms`, 80); and it sees ships only within `--aware-px` (900). To fight the
bot at its fastest instead, `--senses machine` adds no delay or reaction time and sees every ship
the zone sends. Either way it never sees a cloaked enemy, nor a stealthed one off screen, as no
client shows them, and each setting can be given on its own over either profile.

By default bots hunt across the whole map. Set `--radar-px 2400` (or `radar_px=2400` in a
bench pilot) to hunt only enemies within 2400 pixels of the bot. The radius also limits enemies
in direct view, even with machine senses. Omit it for whole-map hunting.

Beyond its awareness a bot has its radar, as a player does with Alt: every enemy the zone has
reported, at its last reported place, but none cloaked or stealthed, nor one not heard of for 5 s.
A chasing bot with no enemy in view hunts by it: it flies, round the walls, towards the enemy on
its radar that is nearest to fly to (not resting in a safe zone), and fights once that enemy comes
into view. It hunts only once recharged well past its energy reserve, and without pathing (`easy`) only an enemy it
can fly straight to. It walks at random only when its radar is empty. A bot that has wanted to move
for a second but stayed within 16 pixels, stuck on a wall, backs off for a moment and finds its
route again.

A swarm of three ships flying around a local zone:

```sh
oss-bot --server 127.0.0.1:5000 --ship 1 --count 3 --fly --new-user
```

## Bench: offline bot fights

`oss-bot bench` runs fights in one process, with no server and no network, and prints what each
pilot did. A change to how bots fly and fight counts only if it does better on the same fights, and
the same seed always gives the same fights:

```bash
oss-bot bench --pilot brain --pilot brain,senses=machine --pilot jink --pilot stand --map pillars --fights 20
```

Each `--pilot` is a ship and who flies it:

- `brain`: the bot's brain, seeing the others through its perception. Its options set the senses, the aim (`aim_error`, `lead`, `accel`, `reserve`, `weapons`, `bounces`, as the bot's own `--aim-error` and so on) the dodging (`dodge_ms`, `dodge_candidates`), the goals (`goals=on|off`) and the pathing (`pathing=on|off`), and `aim=plain` gives the plain aim from before lead aim, to compare against;
- `straight`, `circle` or `jink`: scripted pilots;
- `stand`: a turret;
- `probe:<manoeuvre>`: a `--manoeuvre`;
- `replay:<file>`: a recorded player, played back from a replay's own position packets.

The maps are built in: `open`, `pillars`, `corridors` and `bounce`, each a closed room, and `safe`,
the `open` room with a safe zone 12 tiles across in the middle. `at=X:Y` starts a pilot on a tile
(and restarts it there after a death): `--map safe --pilot brain --pilot stand,at=512:512` sets a
bot on a target resting in safety, which it can't hurt and shouldn't chase. `find` is a room 256
tiles across split most of the way up by a wall: `--map find --pilot brain,at=416:600 --pilot
probe:weave,at=624:600` sets a bot to find an enemy 3600 pixels away, beyond its awareness. A `.lvl`
file works too, and `--conf` takes a zone's arena settings. Position reports cross a simulated
network (`--delay-ms`, `--jitter-ms`, `--loss`). A ship that fires sends a report with the weapon at
once, as a client does, and `--report-energy` makes reports carry each ship's energy, as some zones
send it.

For each pilot the report shows:

- kills, deaths and K/D;
- damage dealt and taken;
- shots, accuracy and damage per energy spent;
- mean life and time to first hit;
- dodge rate: enemy shots that came within 48 pixels and missed;
- for brains, measured reaction: from an enemy coming into view, while the brain acts on no one,
  to its first controls that differ from what it would do seeing no one;
- wall hits;
- for brains, dodges (look-ahead plans that changed course) and the share of a CPU core its
  thinking took;
- time in a safe tile, time nearly still there, and ticks it pressed a weapon there (`sfire`),
  which stops a ship dead instead of firing: a bot should show none;
- for the fights in which an enemy came within its awareness (`found`), the mean time until one
  first did (`find s`).

`oss-bot bench --help` lists every option.

### Dodging

After the brain picks its controls, it looks ahead: every 50 ms it flies its own ship forward in a
copy of the world, for `--dodge-ms` (default 600), first with those controls and, if they end in a
hit or a wall, with up to `--dodge-candidates` other manoeuvres (default 16), and flies the one that
costs least: damage, then walls, then straying from where it meant to go. The copy holds only shots
the bot could know of: its own, and others' once they are older than its perception delay and
reaction time, so a slower bot dodges later. While one of its own bombs is in flight it looks far
enough ahead to keep out of the blast, and it holds back a bomb that would go off on itself.
`--dodge-ms 0` turns dodging off. It costs well under 1% of a core per bot.

### Goals

A brain picks a goal about every 100 ms. It scores each one from what it believes, and the goal it
already has gets a small bonus so the bot doesn't flip between two:

- **Engage** a target: it has energy above its reserve, or the target is weak enough to finish.
  The target is the best mix of near (by how far it would fly there, round the walls), low on
  estimated energy, alone, and having fired at it lately.
- **Retreat and recharge:**
  - when it triggers:
    - its energy falls under its reserve;
    - it is outnumbered near it;
    - or, under half energy, its target clearly has more energy than it.
  - what it does: it backs away from the nearest enemy, still facing it, and holds fire until it
    has recharged well past its reserve.
- **Reposition:** with its target behind a wall, it flies to a nearby spot that can see it.
- **Evade:** with a shot coming and no target to aim at, it holds its course and lets the dodger move
  it. With a target, it fights on while the dodger dodges.
- **Its behaviour:** hunt by radar (roam with no one on it), or for `--guard`, keep to its region. `--guard` engages only enemies in its
  region. `--patrol` keeps its route and holds fire under its reserve.

Enemy energy is estimated as a player would reckon it:
- a report's energy field, when the zone sends one, is used as it is;
- otherwise a ship starts full when it spawns, with the prizes ships spawn with;
- it loses the cost of each weapon it is seen to fire, and the damage of each hit seen to land;
- it recharges by its ship's settings.

The estimate has an uncertainty band, which grows while the ship is out of view. `--goals off`
keeps a brain to its behaviour alone.

### Pathing and bounce shots

Once per map, a brain builds a coarse grid of the map, a cell for every 4×4 tiles. A cell is
passable if a ship fits somewhere in it, and the bot can step to a neighbouring cell only if it can
fly straight between them. To fly somewhere it cannot reach in a straight line, it finds a route by
A* on that grid and steers to the furthest point of the route it can fly to straight, so its course
is smooth. Its goals and behaviour use routes for:

- moving to see a target behind a wall;
- a patrol's waypoints;
- a guard's way home.

A retreat is not routed: its point is already chosen for open room, and routing it kept bots in the
fight longer in the bench. Doors and bricks are not on the grid: the dodger's look-ahead keeps it off them.

The map also shapes its shots:

- **Blocked shots:** it holds a shot that a wall would stop.
- **Bounce shots:** where shots bounce (bouncing bullets, or a `BombBounceCount`) and the target is
  out of sight, it flies each of the 40 headings off the walls, as the simulation does, up to
  `bounces` bounces (0 to 2). It turns to a good one and fires when the heading it has makes one.

`--pathing off` (bench `pathing=off`) flies straight and shoots without the map, as before.
`--bounces 0` turns bounce shots off. In the bench, `--bouncing-bullets` gives every ship bouncing
bullets, and the `bounce` column counts hits after a bounce.

### Skill levels

`--skill easy|normal|hard|expert` (bench `skill=`) sets the brain's knobs together. The levels
differ mostly in reaction and aim, which players read as fair, rather than in what the bot knows:

| Knob | Easy | Normal | Hard | Expert |
|---|---|---|---|---|
| `perceive_ms` | 150 | 100 | 70 | 40 |
| `react_ms` ± `react_spread_ms` | 450 ± 120 | 300 ± 80 | 200 ± 50 | 110 ± 20 |
| `aware_px` | 600 | 900 | 1200 | all the zone sends |
| `aim_error` | 1.5 | 0.8 | 0.4 | 0.15 |
| `lead` | 0.45 | 0.7 | 1.0 | 1.0 |
| `reserve` | 0.1 | 0.3 | 0.3 | 0.2 |
| `weapons` | gun | gun,bombs | gun,bombs | value |
| `bounces` | 0 | 0 | 1 | 2 |
| `dodge_ms` / `dodge_candidates` | off | 300 / 6 | 450 / 10 | 900 / 16 |
| `pathing` | off | on | on | on |

The senses in the table are the human senses: with `--senses machine` a bot keeps the machine's
senses at every level, and the level sets the rest. Each knob flag given goes over the level.
Without `--skill`, every knob keeps its own default.

The levels were tuned on the ladder so that each beats the one below it 70–80% of the time (400
fights a pair: expert beats hard 79%, hard beats normal 78%, normal beats easy 79%). For tuning,
`--skill-file <file>` sets the knobs one by one, `name = value` a line, with a `skill = "hard"` line
to start from a level and `#` for comments:

```toml
skill = "hard"
react_ms = 250
aim_error = 0.6
```

### The ladder and the CI suite

`oss-bot bench ladder` has every entrant fight every other one on one, many times. It prints each
entrant's rating (Elo scale, centred on 1000), a win-rate table, and how each entrant does against
the one rated just below it. The target between skill levels is 70–80%.

With no options it runs the CI suite: seven entrants, 48 fights a pair of 30 s, on every built-in
map. The entrants are the brain at each skill level, and three scripted pilots as fixed marks. The suite also runs as a test, `the_suite_holds_the_baseline`, which
fails when an entrant is rated more than 75 below its rating in `src/bench/baseline.txt`. Between
seeds the suite's ratings vary by about 20, so a change that only reshuffles the fights passes.

When a change is meant to move the ratings, take a new baseline from a long ladder and commit it
with the change, with the report in the PR:

```bash
cargo run --release -p oss-bot -- bench ladder --games 400 --baseline-out crates/oss-bot/src/bench/baseline.txt
```

`--check` runs the same test from the command line, and `--entrant name=pilot` sets other entrants.

## Building it from source

From a checkout of [oss-client](https://github.com/osubspace/oss-client), with
[oss-core](https://github.com/osubspace/oss-core) checked out beside it:

```sh
cargo build --release -p oss-bot
```

[`docs/testing.md`](../../docs/testing.md) shows the bot driving a local zone, alongside the
other ways this project tests a server.

## Licence

GPL-2.0-or-later, as the rest of `oss-client`. The full text is in `LICENSE` beside this file in
a download, and in [`LICENSE`](../../LICENSE) at the top of the repository.

SubSpace and Continuum are the names of the original games; this project is an independent,
compatible implementation and is not affiliated with their authors.
