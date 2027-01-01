# Headless clients and local test servers

Everything here runs without a zone operator's permission and without graphics, which makes
it the right way to try things, reproduce a bug, or put load on a server you run.

## `oss-bot` — a client with no window

```sh
cargo run --release -p oss-bot -- --server 127.0.0.1:5000 --ship 1 --count 3 --fly --chat "hi"
```

```
Mechanisms supported: None, Subspace, OpenSecurity
Automatic order: OpenSecurity, then Subspace
3 bot(s) connecting to 127.0.0.1:5000
[oss-bot1] connected (vie)
[oss-bot1] logged in
[oss-bot1] entering arena as pid 0
[oss-bot1] downloading map smallmap.lvl (crc b2fb5159)
[oss-bot1] in the arena with 3 player(s)
[oss-bot1] chat(2) oss-bot2> hi
```

`--count n` runs *n* of them in one process for a load swarm (names are numbered),
`--duration secs` makes them leave on their own, `--security <mode>` picks the
cipher (`auto`, the default, negotiates exactly as the graphical client does; a mechanism's
name, such as `vie`, `opensec` or `none`, uses that one alone, and `--help` lists them;
`none` sends the password in the clear and only reaches a zone whose
`Security:AllowUnencrypted` is set, so it is for a zone you run yourself),
`--new-user` says yes when a zone offers to create a name it does not know (without it a
bot declines), and `--identity
<file>` gives each bot number its own OpenSec identity. `--help` lists the rest.

`oss-bot` is built on `oss-session`, the same session layer the graphical client uses, so
what it proves about a server applies to the client too.

### Packs in a bot

A bot that asks for extensions takes the zone's packs and runs their scripts headless.
`--pack-cache <dir>` keeps them between runs; `--key <secs>:<key>` presses a key for them that
many seconds after the bot reaches the arena. A pack's sound is a log line:

```sh
oss-bot --server 127.0.0.1:5000 --new-user --pack-cache /tmp/packs --key 2:F3 --key 2.5:2
```

```
[oss-bot] pack example.voice-menu 1.0.1 ready (downloaded)
[oss-bot] key F3
[oss-bot] key 2
[oss-bot] pack example.voice-menu plays sounds/clip2.wav
```

The bot logs the pack settings the zone gives each pack, keys only
(`pack settings for pack_idx 3: revision 2, 1 key(s): feature.layout`). A bot has no
screen, so it does not log what a pack draws. `--draw-log <file>` writes it: each time a
pack's drawing on a layer changes, one JSON line with the wall-clock time, the bot, the
pack, the layer (`hud`, `world` or `under`) and the draw calls, each with its `kind` and
the position, size, text and colour the pack gave. The settings go in the same file, with
their values:

```sh
oss-bot --server 127.0.0.1:5000 --new-user --arena 0 --duration 10 --draw-log /tmp/draws.jsonl
```

```
{"t_ms":1765400000100,"bot":"oss-bot","settings":{"pack_idx":3,"revision":2,"can_configure":false,"entries":{"feature.layout":"big-score"}}}
{"t_ms":1765400000123,"bot":"oss-bot","pack":"foundation.ctf-hud","layer":"hud","ops":[{"kind":"text","x":12,"y":40,"text":"big-score","color":"yellow"}]}
```

So a test can check which layout a HUD pack drew, not only that it drew something
(`grep '"pack":"foundation.ctf-hud"' /tmp/draws.jsonl | tail -1`). A settings value that is
not UTF-8 is written as `{"hex":"…"}`. `oss-pack run --server` passes it on after `--`:
`oss-pack run my-hud --server 127.0.0.1:5000 -- --draw-log /tmp/hud.jsonl`.

### The Voice Menu end to end

`scripts/voice-menu-e2e.sh` runs the Voice Menu pack against a local
[oss-server](https://github.com/osubspace/oss-server), with bots for clients. It needs an
oss-server checkout (with oss-core beside it, as for this repository), `zip` and `unzip`:

```sh
OSS_SERVER_DIR=../oss-server scripts/voice-menu-e2e.sh /tmp/voice-e2e
```

It builds `oss-bot` and `oss-server`, copies the server's sample zone into the work directory,
offers `examples/voice-menu.zip` in its catalog, and checks that:

1. two clients holding the pack both play clip 2 when one of them opens the menu and asks for
   it, and a classic client (`--no-extensions`) in the same arena gets nothing and stays on;
2. an empty pack cache downloads the pack, and a reconnect with the same hash takes it from the
   cache;
3. a new version (1.0.1) is downloaded again.

It stops at the first failed check, naming the log to read; the zone's and every bot's logs stay
in the work directory. `VOICE_E2E_PORT` picks the zone's port (default 5350).

### Larger datagrams (`max_datagram`) end to end

`scripts/max-datagram-e2e.sh` checks the negotiated `max_datagram` (spec page
`extension-packet`, "Core transport with `max_datagram`") between bots and a local oss-server,
through `scripts/lossy-udp-proxy.py`, a UDP proxy that drops 2% of datagrams each way and records
the largest it saw. It needs an oss-server checkout, as above, and `python3`:

```sh
OSS_SERVER_DIR=../oss-server scripts/max-datagram-e2e.sh /tmp/max-datagram-e2e
```

It checks that:

1. ten clients offering `max_datagram` (the default) are granted 1200 bytes and switch to the
   larger limits; the zone's datagrams to them exceed 512 bytes and never 1200; and each
   downloads the `scf` arena's 145 KB map through the proxy, intact, with at least one large
   datagram lost and resent on the way;
2. three `--no-extensions` clients are granted nothing, keep the 512-byte limits, and get the
   same map, with no datagram from the zone over 512 bytes.

`MAXDG_E2E_PORT` picks the zone's port (default 5360; the proxy listens 10 above it) and
`MAXDG_E2E_LOSS` the loss (default 2%).

### Compressed large reliables (`compress`) end to end

`scripts/compress-e2e.sh` checks `compress` (spec page `compression`) between bots and a local
oss-server. It needs an oss-server checkout, as above:

```sh
OSS_SERVER_DIR=../oss-server scripts/compress-e2e.sh /tmp/compress-e2e
```

It checks that:

1. a bot offering `compress` (the default) is granted zstd; the zone's large reliable packets,
   the arena settings among them, reach it as `COMPRESSED` frames, each smaller on the wire than
   the packet inside; the `scf` arena's map still arrives as the original zlib transfer, intact
   and never compressed; and no frame is dropped. The bot's counts line (`compressed: …`) agrees
   with the frames the session logged;
2. a `--no-extensions` bot is granted nothing, sees no `COMPRESSED` frame at all, and gets the
   same map.

`COMPRESS_E2E_PORT` picks the zone's port (default 5380).

`examples/voice-menu.zip` is the `examples/voice-menu` directory zipped, and a test checks they
hold the same files. After changing a file there, put its new SHA-256 in the manifest's
`[files]` table and zip the directory again from inside it:

```sh
cd examples/voice-menu && zip -X -D -r ../voice-menu.zip manifest.toml scripts sounds
```

### Movement and combat latency

`scripts/latency-audit.sh` measures how late two bots see each other's positions, shots and
kills, stage by stage, through `scripts/latency-proxy.py` (delay, jitter and loss each way) at
four network profiles and three position encodings. Bots take `--manoeuvre`, `--fire-every`,
`--start`, `--die-every`, `--poll-ms` and `--trace` for it. Method, results and the fixes they
led to are in `docs/latency-audit.md`.

## A play test by hand

`scripts/playtest.sh` starts a zone of your own and joins the graphical client to it, with two
bots flying there, so the new pieces can be tried by hand. It needs an
[oss-server](https://github.com/osubspace/oss-server) checkout beside this one (or named by
`OSS_SERVER_DIR`), with oss-core beside both as they expect:

```sh
OSS_SERVER_DIR=../oss-server scripts/playtest.sh
```

If oss-server's `main` does not build against the oss-core in use, check out the commit in
[`oss-server.rev`](../oss-server.rev): it is the one CI's `playtest-smoke` job builds, and it is
bumped together with `oss-core.rev`.

It builds oss-server, oss-bot and the client (release), copies the server's sample zone into a
work directory (default `$TMPDIR/oss-playtest`, kept between runs), offers
`examples/voice-menu.zip` in its catalog and turns on extended positions (`PositionsExt`).
Then it starts the zone and two bots, Bot-Alpha and Bot-Beta, that fly and shoot at random
(Bot-Alpha asks the Voice Menu for a clip every 30 seconds), prints what to try, and opens the
client in a ship. Closing the client stops the zone and the bots.

| Option | Does |
|---|---|
| `--classic` | Start the client with `--no-extensions`: the zone's original protocol, for an A/B. F12's net graph shows which position encoding arrives |
| `--pack-version <v>` | Serve the Voice Menu as version `<v>`: a new version is downloaded again, the one already in the cache is not |
| `--pack-dev` | Also load a copy of `examples/voice-menu` (in the work directory) with `--pack-watch`: edit its Lua and the client reloads it on save |
| `--no-client` | No window: run the zone and the bots for `--seconds` (default 20), check they stayed up and hold the pack, and stop. CI runs this |

The client's map and pack caches (`cache/open-subspace/packs`) and its settings folder
(`config/open-subspace`) go in the work directory too, so a play test neither uses nor fills
the usual ones: the zone's OpenSec key is pinned in the play test's own `known_servers.txt`.
The settings start as a copy of yours, made on the first run. The zone is copied afresh each
run, but its `data` folder, which holds its key, is kept, so the pin keeps matching; delete the
whole work directory to start over. `PLAYTEST_PORT` picks the zone's port
(default 5360) and `PLAYTEST_NAME` your name (default Playtester). The zone, each bot, the
client and the builds keep a log in the work directory; if a build fails, or the zone or a
bot stops before the client is closed, the script exits non-zero and names the log to read.

## A minimal relay zone

For tests that should not need a real server — login, one arena, map download, position and
chat relay, and nothing else:

```sh
cargo run -p oss-session --example test_zone -- --bind 127.0.0.1:5000 path/to/map.lvl
```

```
test zone on 127.0.0.1:5000 serving smallmap.lvl
```

It is deliberately not a game server: no scoring, no flags, no modules. Use
[oss-server](https://github.com/osubspace/oss-server) for anything beyond a smoke test.

## A local directory server

To try the zone browser without contacting anybody:

```sh
cargo run -p oss-session --example test_directory -- "Local Zone=127.0.0.1:5000"
cargo run --release -p oss-client -- --directory 127.0.0.1:4990 --zones
```

It lists only the zones you name on its command line, binds to localhost by default, and
contacts nothing itself. The client fills in the player counts and pings by pinging the zones
directly, as it does with a real directory.

## Driving the client without hands

For screenshots, soak tests and CI:

| Flag | Does |
|---|---|
| `--screenshot <file.png>` | Save a frame and exit |
| `--screenshot-at <secs>` | When to take it (default 2 s) |
| `--autopilot` | Fly and shoot automatically |
| `--send <secs>:<line>` | Type a line in game that many seconds after the arena loads, exactly as if you had typed it (repeatable) |
| `--follow <name>` | Spectate, following that player |
| `--record` / `--replay` | See [playing.md](playing.md#replays) |

```sh
oss-client --server 127.0.0.1:5000 --name Pilot --password "" --ship 1 \
  --autopilot --screenshot shot.png --screenshot-at 30
```

A scripted run names its password, even an empty one: with no `--password`, the client looks
for the one saved for that name and zone, and stops on the start-up screen when there is none.

The screenshots in [the README](../README.md) were taken this way, against the zone that
ships in [oss-server](https://github.com/osubspace/oss-server).

**Use `--screenshot`, not Print Screen, for anything you intend to publish.** Print Screen
prints the full path of the file they just wrote into the chat log, so the *next* frame you
take shows a local path — `C:\Users\<name>\AppData\Roaming\OpenSubSpace\screenshots\…` or
its equivalent — in the bottom-left corner. That is how a machine path reaches a public
repository. `--screenshot` writes the file and exits without announcing it, and a frame
taken in a fresh session has an empty chat log anyway.
