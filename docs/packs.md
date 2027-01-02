# Making a pack

A pack is how a zone adds a feature to the client without a new client: a zip holding a
`manifest.toml`, Lua scripts that run in the client's sandbox, and sounds and images. The
zone lists its packs when a player arrives, the client downloads them once and keeps them
in its cache, and a classic client never sees any of it.

`oss-pack` is the tool for making one. It has five commands:

| Command | What it does |
|---|---|
| `oss-pack new <template> <dir>` | Makes a new pack folder from a template |
| `oss-pack validate <dir\|zip>` | Checks a pack exactly as the client checks it |
| `oss-pack pack <dir>` | Fills in `[files]` in `manifest.toml` and writes the zip |
| `oss-pack pack sign <zip>` / `pack verify <zip>` | Signs a pack's zip, or checks its signature |
| `oss-pack run <dir\|zip>` | Runs the pack's script, offline or in a bot in a zone |
| `oss-pack stubs <dir>` | Writes the API stubs an editor completes from (`new` does it too) |

`oss-pack help <command>` prints the details of each one.

## Building it

From the root of this repository:

```bash
cargo build --release -p oss-pack -p oss-bot
```

That puts `oss-pack` and `oss-bot` in `target/release/`. `oss-pack run --server` starts
`oss-bot`, and looks for it beside `oss-pack` first. The examples below assume
`target/release` is on your `PATH`; otherwise write `target/release/oss-pack`.

## Script language

Pack scripts run in Luau. The LuaLS check assumes Lua 5.1. To work in both:

- Luau has no bitwise operators (`&`, `|`, `~`, `<<`, `>>`), and the sandbox has no
  `bit32`. Use arithmetic, such as `n % 2` to read the lowest bit.
- The sandbox has no `utf8` library. Use `string.byte` and `string.sub` for byte
  operations. A UTF-8 character can span several bytes.
- There is no `string.pack` or `string.unpack`. Build binary strings with
  `string.char` and read them with `string.byte`.
- Floor division (`a // b`) runs in Luau but fails the LuaLS check. Use
  `math.floor(a / b)`.

## 1. Start from a template

```bash
oss-pack new blank my-pack
```

This makes the folder `my-pack` with everything a valid pack needs. The templates are:

- `blank`: a `manifest.toml` and a `scripts/main.lua` that binds a free key (F8, F9 or F10)
  and prints a line when it is pressed. Start here for something new.
- `voice-menu`: the example Voice Menu. A key opens a menu, a digit asks the zone to play
  one of three clips to the arena, and the zone's answer plays it. It needs a zone that
  runs the `voice` module, as the zone in `oss-server` does.

- `arena-clock`: the example Arena Clock, a small HUD panel. Start here for something
  on screen.
- `chimes`: the example Chimes, short tones on game events, with the generated sounds.
  Start here for a pack that plays sounds.
- `kill-streak`: the example Kill Streak, a banner and a tone for kills in a row. Start
  here for a pack that reacts to kills (`on_kill`) or chat (`on_chat`).
- `zone-commands`: the example Zone Commands, the zone's commands in a panel on a key.
  Start here for a pack that reads the zone's command list (`oss.commands()`).

[examples/README.md](../examples/README.md) describes the example packs, with the
SHA-256 of each zip. `oss-pack help new` always has the current list.

The pack's id (`pack_id`) is taken from the folder's name: `my-pack` here. Ids are lower
case letters, digits, `.`, `_` and `-`. Give `--id` to choose another one, such as
`--id myzone.scoreboard`. Before you share the pack, open `my-pack/manifest.toml` and set
`name`, `description` and `authors`.

A pack folder looks like this:

```
my-pack/
  manifest.toml        required: the pack's id, version, name, description...
  scripts/main.lua     the script that runs when the pack loads
  sounds/...           .wav or .wa2 (and .ogg in an API 2 pack)
  assets/...           .png, .bmp, .bm2, .wav, .wa2, .json, .txt
  .luarc.json          editor settings (see below); not part of the pack
  .luals/              the API stubs the editor completes from; not part of the pack
```

Nothing else may be in it: file names are lower case, and every file sits under
`scripts/`, `sounds/` or `assets/`, except `manifest.toml`. Hidden files and folders
(names starting with `.`, such as `.luarc.json`, `.git` or `.DS_Store`) are not part of
the pack: the client and `oss-pack` skip them, and `pack` leaves them out of the zip.

### Editor completion

Open the pack folder in an editor that has the Lua language server: in VS Code, install
the "Lua" extension (`sumneko.lua`). With the `.luarc.json` and `.luals/` that `new`
wrote, it completes and explains the whole pack API as you type: the hooks
(`on_load`, `on_draw_hud`, `on_kill`, ...), every `oss.` function with its arguments, the
drawing functions and their options, colour and key names, and the fields of `oss.me()`,
events and commands. A misspelt name is underlined.

The stubs follow the extension spec's API pages, and a test keeps them matched to them.
For a pack made before the API changed, `oss-pack stubs my-pack` writes the current ones
(it keeps a `.luarc.json` you have changed). A zone's Lua server module gets the server
API (`on`, `server`, `store`) with `oss-pack stubs --server <folder>`.

## 2. Check it

```bash
oss-pack validate my-pack
```

`validate` runs the client's own checks, the same ones a downloaded pack goes through.
They follow the pack-format page of the extension spec and pass its conformance tests. A
pack `validate` accepts is one the client will load.

When something is wrong it prints one line: the file the problem is in, then what is wrong,
naming the field when the problem is in `manifest.toml`. It stops at the first problem.

```
error: my-pack/manifest.toml: version "1.0" is not a version like "1.0.0" (each part at most 65535).
error: my-pack/scripts/Main.lua: scripts/Main.lua is not a valid pack path: use relative paths with "/" and only lowercase letters, digits, ".", "_" and "-".
```

Run it again after every change. It works on a zip too: `oss-pack validate my-pack-0.1.0.zip`.

## 3. Try it

```bash
oss-pack run my-pack --key 1:F8
```

`run` checks the pack, then runs its script in the client's sandbox with no window, and
prints everything the script does: its `print` lines, the data it sends the zone, the
sounds it plays and the errors it hits. `--key <secs>:<key>` presses a key that many
seconds in (repeat it for more keys). `--ext <secs>:<hex>` hands the script data as if the
zone had sent it. For the Voice Menu:

```bash
oss-pack new voice-menu my-menu
oss-pack run my-menu --key 1:F3 --key 1.5:2 --ext 2:02020700
```

```
[  0.00s] starts scripts/main.lua
[  1.00s] key F3
[  1.50s] key 2
[  1.50s] sends the zone DATA 01 02
[  2.00s] the zone sends DATA 02 02 07 00
[  2.00s] plays sounds/clip2.wav
[  4.00s] done
```

It exits with status 1 if the script hit an error, so it can go in a script of your own.

Offline, there is no game unless you give one. By default `oss.me()` is `nil`,
`oss.visible_players()` is empty and `oss.arena_name()` is `nil`. To give one:
- `--me x,y,ship,freq` is the player (pid 0, with the `--name` name).
- `--player name,x,y,ship,freq` is another player in view (repeat it).
- `--arena <name>` starts the run in an arena, so `on_arena_enter` runs.

The draw hooks run 10 times a second on a 1024 by 768 screen. What each one draws is
printed when it changes, as the drawing calls it made, and an error in drawing code
fails the run:

```bash
oss-pack run my-hud --me 8192,8192,1,0 --player Rival,8300,8150,3,1 --arena 0
```

```
[  0.00s] starts scripts/main.lua
[  0.00s] enters arena 0
[  0.00s] on_draw_hud draws panel(437, 36, 150, 52, "0"), text(445, 52, "Here 0:00"), text(445, 68, "1 in view")
[  1.09s] on_draw_hud draws panel(437, 36, 150, 52, "0"), text(445, 52, "Here 0:01"), text(445, 68, "1 in view")
```

To see the pack on screen, load the folder in the client. It is checked the same way, and
works offline or in a zone:

```bash
cargo run --release -p oss-client -- --sandbox --pack my-pack --pack-watch
```

`--pack-watch` reloads the pack whenever a file in it changes.

In the client, every error a script raises (with its line number) appears in red in a console
at the top of the screen for a few seconds. `print()` is for you while you make the pack, not
for players, so you see what a script prints in three places:

- **Under `--pack-watch`**, prints appear in that console at the top as they come, beside the
  errors, each with the pack's name.
- **The Packs menu's Console page** (Esc, P, then O), in the desktop and browser clients alike,
  keeps the last 500 lines from every pack, prints and errors, newest at the bottom. Up, Down,
  Page Up, Page Down, Home and End scroll it, E shows errors only, and Esc goes back.
- **The log**, as `oss_client::game::packs` lines (`RUST_LOG=info`).

Without `--pack-watch`, players never see prints unless they open the Console page. Tell
players things in the pack's own UI; its keys are listed in the Esc menu, so there is no need
to print a key hint when it loads.

To try your pack in a local zone with other ships, `scripts/playtest.sh` starts one, with two
bots flying in it. Pass your folder to its client after `--`:

```bash
scripts/playtest.sh -- --pack my-pack --pack-watch
```

(`--pack-dev` loads a copy of the Voice Menu instead, for trying the reload.)

## 4. Try it in a local zone

With `--server`, `run` starts `oss-bot`, which logs in to the zone, enters an arena and
runs your pack there:

```bash
oss-pack run my-menu --server 127.0.0.1:5000 --key 3:F3 --key 3.5:2
```

A pack's data only reaches the zone if the zone offers a pack with the same `pack_id` (any
version): the bot then runs your folder in place of the zone's copy, on that pack's index.
In the bot, `oss.me()` is the bot, with who and where only (no velocity, rotation, energy,
bounty or `alive`), and `oss.is_wall` is `nil`. `oss.visible_players()` lists the bot and every player in
a ship whose position it knows (a bot has no screen to limit it), except players who are
cloaked or dead (killed and not seen moving since). A pack that starts once the bot is in
the arena still gets `on_arena_enter`. The draw hooks run as offline, and their errors are
printed, once until the error changes or the hook draws without it; set `RUST_LOG=debug`
to also see how much they draw.
A pack the zone does not offer still runs, but the data it sends goes nowhere, and the bot
says so. The bot runs until `--duration <secs>` or Ctrl+C. `--name` sets its login name
(default `oss-pack`; the bot creates the name if the zone does not know it). Anything
after `--` goes to `oss-bot` unchanged, for example `-- --arena 2`.

To make a local `oss-server` zone offer your pack, first make the zip (step 5), then:

1. copy the zip into the zone's `packs/` folder (make it if it is not there). Keep the name
   `pack` gives it, `<pack_id>-<version>.zip`;
2. in the zone's `conf/global.conf`, under `[Packs]`, list it as
   `Optional = <pack_id> <version>` (`Directory`, left as it is, means `packs/`);
3. restart the zone.

From then on you only need to change the folder and run `oss-pack run` again. The bot uses
your folder, not the zip in the zone, so there is no need to repack between tries until
the version the zone serves should change.

`scripts/voice-menu-e2e.sh` does all of this for the Voice Menu, with several bots.

## 5. Make the zip

```bash
oss-pack pack my-pack
```

```
Filled in [files] in my-pack/manifest.toml.
Wrote my-pack-0.1.0.zip (983 bytes): pack my-pack 0.1.0, 1 file(s).
  identity (the zip's SHA-256): 317a9d08c44d6a38e0dc1e886fdcec4cbe2966523ddd90d0912bd6511d8a7250
```

`pack` does three things:

1. It lists every file with its SHA-256 in the `[files]` table of `manifest.toml`. A zip
   without that table, or with a hash that does not match, is refused by every client.
2. It writes the zip, by default `<pack_id>-<version>.zip` in the current folder, which
   is the name a zone's `packs/` folder uses. Use `-o <file.zip>` to choose another.
3. It checks the zip exactly as a client checks a download, and writes nothing if that
   fails.

Hidden files and folders, such as `.DS_Store` and `.git`, are left out of the zip, and `pack`
says which.

The zip's SHA-256 is the pack's identity: it is how a zone names the pack and how the
client's cache finds it. The same files always make the same zip, byte for byte, so the
identity only changes when a file does. **Raise `version` in `manifest.toml` whenever you
publish a change**, so players and zones can tell the two apart.

### `[files]` while you work

Once `[files]` is filled in, a change to any file makes the folder fail its checks until
you pack again:

```
error: my-pack/scripts/main.lua: scripts/main.lua does not match its hash in [files].
  [files] lists the files as they were when the pack was last packed; run `oss-pack pack my-pack` to list them again, or delete [files] while you work.
```

A folder does not need `[files]` at all, so you can delete the table while you work, and
`pack` puts it back. A new pack from `oss-pack new` starts without one.

### Sign it

A player can set the client's **Zone scripts** to "Signed only", so that only packs signed
by a publisher they trust run their scripts ([Zone scripts and
signatures](#zone-scripts-and-signatures)). A pack's signature is a small file beside its
zip, `<pack_id>-<version>.pack.sig`. It signs the zip's SHA-256, so signing never changes
the zip. A zone that holds the file can send it with the pack.

Packs are signed with the same kind of key as feature bundles, made once with `oss-pack
feature keygen` ([Making a feature bundle](feature-bundles.md#sign-it) says how to keep it
safe):

```bash
oss-pack feature keygen ~/keys/my-pack.key       # once: prints the public key
oss-pack pack sign my-pack-0.1.0.zip --key ~/keys/my-pack.key
```

```
Signed: my-pack-0.1.0.pack.sig (key 060309c7a132027f37f003fd4d2874fbf4f0874ddf9d9f474cf452522d0d0ec7).
```

`pack sign` writes the signature beside the zip; `-o <file.pack.sig>` writes it somewhere
else. It never writes over the key file or the zip it signs, nor a link to either:

```
error: keys/my-pack.key: Not written: that is keys/my-pack.key, and writing here would replace it.
  Give -o a different file.
```

`pack verify` checks a signature the way the client does, against the public keys you
give it with `--trust` (64 hex digits each, as many as you like). It needs at least one:
a signature is only worth the keys you chose to trust, never a key that came with the
pack.

```bash
oss-pack pack verify my-pack-0.1.0.zip --trust 060309c7a132027f37f003fd4d2874fbf4f0874ddf9d9f474cf452522d0d0ec7
```

```
  signed by 060309c7a132027f37f003fd4d2874fbf4f0874ddf9d9f474cf452522d0d0ec7, a trusted key
```

It reads `<pack_id>-<version>.pack.sig` beside the zip, or the file given with `--sig`.
A signature that does not check is refused with the spec's code: `[untrusted_key]` for a
key you did not trust, `[bad_signature]` for a signature that is not this zip's, and
`[bad_signature_file]` for a file that is not a pack signature.

`sign` and `verify` follow `pack`, so to pack a folder that is itself named `sign` or
`verify`, write it as `./sign` or `./verify`: `oss-pack pack ./sign`.

A feature bundle that holds a pack signs that pack too: `feature sign`, and `feature build
--key`, write its `.pack.sig` beside the bundle's signature ([Making a feature
bundle](feature-bundles.md#sign-it)). A bundle can also carry the pack's signature inside
it, built with `feature build --pack-sig`, and `pack verify <bundle.feature.zip> --trust
<key>` checks that one ([Carry the pack's signature](feature-bundles.md#carry-the-packs-signature)).

## Kills and chat

A pack can react to what happens in the arena. `on_kill(ev)` runs for every kill the client
is told about, with `ev.killer`, `ev.killed`, `ev.bounty` and `ev.flags`. The player's
own death is a kill whose `ev.killed.pid` is `oss.me().pid`. `on_chat(ev)` runs for public,
team, freq and arena messages, with `ev.kind`, `ev.from` (`nil` for an arena message) and
`ev.text`. The `kill-streak` template uses both.

Some things never reach a pack. Event players have a `pid`, `name`, `ship` and `freq` but
no position; use `oss.visible_players()` for where they are. Packs never see private
messages, messages from other zones, chat channels, moderator messages, or the commands
the player types (`?` or `*`). A pack can send what it reads to its zone, so it only ever
reads what everyone in the arena could.

## Your ship and the map

`oss.me()` gives the player's own state as their screen shows it: `pid`, `name`, `ship`,
`freq`, `x`, `y`, and while in a ship `vx` and `vy` (world pixels a second), `rotation`
(0 to 39, 0 pointing up, 9 degrees clockwise a step), `energy`, `bounty` and `alive`
(`false` from a death until the respawn). A spectator has none of the last six.

`oss.visible_players()` lists the players the client shows right now, on screen or on the
radar, where it shows them: the player while in a ship, and others unless they are cloaked
(on screen) or stealthy (on the radar) and X-radar is off. Others never carry velocity,
energy or bounty.

`oss.is_wall(x, y)` says whether the map tile under world pixel (`x`, `y`) stops the
player's ship now, as the client's own collision sees it: walls, doors while closed, and
other teams' bricks. Outside the map, and for a coordinate that is not a finite number, it
is `true`; before the client has the arena's map it is `nil`.

## Saved data

`oss.save(key, value)` keeps a string or a number on the player's machine, and
`oss.load(key)` gives it back, with its type, or `nil`. Saving `nil` deletes. Keys are
strings of 1 to 64 bytes. It lasts through reloads, leaving the zone and restarting the
client: a best time or a "tips seen" flag belongs here.

Each pack has its own store per zone (the address and port the client connects to), so
another pack, or the same pack in another zone, sees none of it. A new version of the pack
keeps it. All of a pack's keys and values together are at most 16 KiB, counting each key and
string's bytes and 8 per number. A save that would go over returns `false` and changes
nothing.

The client writes the store beside its settings file, in `pack-data/<zone>/pack-<pack id>.dat`,
within two seconds of a change and when the pack stops. The Packs menu shows each pack's
saved size, and D (pressed twice) deletes it for the current zone. Offline, the zone is
`offline`. The browser client keeps it in the page's storage instead (IndexedDB, the
`pack-data` area, never evicted), with the same limits; a private window keeps it for the visit. In oss-bot and `oss-pack run` the store lasts only the run. The zone never sees
it unless the pack sends it.

## Drawing and keys

`on_draw_hud(ui)` draws in HUD units: the window's pixels divided by the player's UI scale,
so `ui.width` by `ui.height`, the same look at every scale. `on_draw_world(g)` draws in the
map's pixels. Besides `panel`, `text`, `button` and `image`, both contexts have:

- `ui.rect(x, y, w, h, {color = "red", fill = true})`, an outline one unit wide unless
  `fill` is true, and `ui.line(x1, y1, x2, y2, {color = "green"})`, one unit wide.
- `ui.text(x, y, text, {color = "yellow", align = "center"})`. Colours are the game's
  text colours by name: `"white"` (the default), `"yellow"`, `"green"`, `"blue"` and
  `"red"`, drawn in the player's palette. `align` is `"left"`, `"center"` or `"right"`.
- `ui.text_width(text)`, the width the client's font gives the text: centre or size things
  with it rather than assuming 8 units a character.
- `ui.from_world(x, y)`, where a world pixel is on the HUD this frame (off screen too), to
  draw a HUD marker or an edge arrow toward something in the world. The hook places it,
  and runs again only on a tick, so above 100 frames a second it lags a moving camera by
  up to a tick. A shape that marks a point in the world belongs on the world layer (see
  "Marking a place in the world" below).

An option the API does not have is ignored; one with a wrong value is an error. `text_width`
and `from_world` do not count toward the 1000 drawing calls per hook.

`oss.bind_key` takes the key names the API lists (`F1` to `F12`, `A` to `Z`, `0` to `9`,
`Numpad 0` to `Numpad 9` and the keypad's operators and Enter, the arrows, `Insert`,
`Delete`, `Home`, `End`, `PgUp`, `PgDn`, `Space`, `Enter`, `Tab`, `Backspace`, `Esc`,
`Shift`, `Ctrl`, `Alt`), spelled exactly, and refuses the keys chat typing uses. It
always refuses `Esc`, `Enter`, `Tab`, `Shift`, `Ctrl` and `Alt`, so in practice a pack binds
function and editing keys: `oss.bind_key('F8') or oss.bind_key('F9')`. A pack
that starts or is reloaded while the player is in an arena gets `on_arena_enter(name)`
right after `on_load`, so it needs no separate start-up path.

## Graphics (API 2)

A pack whose manifest says `api_version = 2` can look like a modern game rather
than the 1998 HUD. Everything below is drawn by the client every frame from
what the hook drew, so the script still runs only on ticks and events. The
spec's "Graphics (API 2)" section has every option and range.

Need art for frames, buttons or icons? The [pack-art tool](../tools/pack-art)
makes one PNG from a prompt, at the exact size and with clean transparency,
and keeps a ledger so a pack's paid image calls stay within a budget.

- **Colour and glow.** `color = "#ffb040"` (or `"#rrggbbaa"`) on text, rects and
  lines. `alpha = 0.6` on anything. `blend = "add"` adds a shape to what is beneath
  it, so a soft image over the dark field becomes a glow. Keep the colour
  names for meaning (your team, other teams, warnings): they follow the
  player's palette.
- **Rotation and scale.** `rotate` (radians, clockwise), `scale` (0 to 16)
  and `pivot = {px, py}` (fractions of the shape's box; default the centre)
  on images, rects, panels and text.
- **Sprite sheets.** `ui.image(asset, x, y, w, h, {src = {x, y, w, h}})`
  draws part of an image. `tint` multiplies a colour in, and
  `ui.image_size(asset)` gives an image's size.
- **Your own font.** `font = "fonts/display.png"` on `ui.text`: an image of
  16 × 6 cells holding the characters 32 to 127 in order. Draw the font in
  white and colour it with `color`. `ui.text_width(text, {font = ..., scale = ...})`
  measures with it.
- **Motion.** Give a shape a `key` and the client keeps it as an element:
  - `ease = 0.25` glides it to wherever the next hook run draws it;
  - `from = {x = ..., alpha = 0}` is where a new element starts, so it
    slides or fades in;
  - `spin` turns it continuously;
  - `pulse = {rate = 2, alpha = 0.4}` makes it breathe.

  To fade an element out, keep drawing it at `alpha = 0` with `ease`.
- **Following a ship.** `follow = pid` on a world or under shape makes its
  `x`, `y` relative to that player's ship, and the client places it every
  frame. It isn't drawn while the client doesn't draw that ship, and is
  dropped when the player leaves. Not on the HUD.
- **Marking a place in the world.** Draw it in `on_draw_world` (or
  `on_draw_under`, beneath ships), not on the HUD with `ui.from_world`.
  World and under shapes are in world pixels, and the client places them
  with each frame's camera, so they stay on their point at any frame rate
  and the hook doesn't have to run again while the camera moves. Their
  sizes are still HUD units, so a ring or a label is the same size at any
  zoom. For a ship, use `follow = pid`: `oss.me()` and
  `oss.visible_players()` give positions as of the last tick, a little
  ahead of the drawn sprite. Keep `ui.from_world` for what really belongs
  to the screen, such as an arrow at its edge pointing to something off
  screen. `examples/hill` draws its ring on the world layer and its arrow on
  the HUD.
- **When draw hooks run.** An API 2 pack's draw hooks run after a call to
  the pack (a hook, a timer, `DATA`, an event or input), a screen change or
  an arena change. They run on every tick only while their last run read
  something that changes each tick (`oss.visible_players()`, `oss.me()`
  and the like, or `ui.from_world`). The client keeps drawing what they
  drew, with its motion and followed shapes. So a pack that draws with
  `follow` and keyed motion, and does its work in a timer, costs nothing on
  the ticks between (see `examples/name-fx`).
- **Particles.** `oss.burst{x = ..., y = ..., image = "img/spark.png", count = 40,
  speed = {60, 220}, life = {0.4, 0.9}, alpha = {1, 0}, blend = "add"}` from any
  hook. `layer = "world"` places it in world pixels. A pack may start 8 bursts a
  second and have 512 particles alive.

The client also caps each pack's drawing at four screens of area a frame, so
big scales and stacked glows cannot slow the game. `oss-pack validate`
accepts `api_version = 2`; a client that only knows API 1 refuses such a pack,
so offer a v2 pack where the zone's players run a current client.

## Game state (API 2)

An API 2 pack can also read more of the game, but only what the client is
already showing this player. A cloaked ship, a flag off screen or anything the
client knows but does not draw never reaches a pack, and nothing here lets a
pack move the ship or press keys. The spec's "Game state (API 2)" section
says where each value is shown.

- **`oss.players()`**: every player in the arena as the stat box lists them
  in its current view, spectators included, in the order its rows are drawn:
  `{pid, name, freq, kills, deaths, points}`, the numbers only in views that
  draw them (Points, Point Sort and Team Sort draw points; Full draws kills
  and deaths). The list is empty while the box is hidden or in the Frequency
  view, which draws team totals. No ship, no position.
- **`oss.visible_players()`** gains `on_screen` (`false` for a radar dot,
  which also has no `ship`, since the radar does not show it)
  and, for a ship drawn on screen, `rotation` and `label`, the box of the
  name under it in HUD units. That is where a name effect goes.
- **`oss.flags()`** and **`oss.balls()`**: the flags and balls drawn now. A
  ball's `carrier` is set only when that ship is visible; a ball carried by
  a ship you cannot see is not listed at all.
- **`oss.scores()`**: the team scores and timer the client shows. This
  client draws neither yet, so `teams` is empty and `timer` is `nil`.
- **`oss.me().flags`**: the carried flags the HUD counts.
- **`on_goal(ev)`** and **`on_flag_victory(ev)`**: the announcements the
  client writes in the chat. A goal's `pid` is `nil` here, since the
  announcement names no scorer.
- **The under layer.** `on_draw_under(g)` draws in world pixels after the
  map and before ships, shots and names, and `oss.burst{layer = "under"}`
  puts particles there: glows that sit beneath a ship or a name instead of
  over it.

## Widgets (API 2)

An API 2 pack can draw controls on the HUD that the client runs: windows,
toggles, sliders, text fields and lists. They exist on the HUD context only
(`on_draw_hud`). The spec's "Widgets (API 2)" section has every option.

```lua
local feed, size, name = true, 20, ''

function on_draw_hud(ui)
  local x, y = ui.window('settings', 40, 40, 220, 120,
    { title = 'Kill feed', draggable = true, closable = true })
  if not x then return end -- collapsed
  local _, h = ui.toggle('feed', x, y, 'Show the feed', feed)
  ui.slider('size', x, y + h + 6, 140, size, { min = 10, max = 30, step = 1 })
  ui.input('name', x, y + h + 30, 140, name, { placeholder = 'Filter by name' })
end

function on_ui_event(ev)
  if ev.kind == 'change' and ev.id == 'feed' then feed = ev.value end
  if ev.kind == 'change' and ev.id == 'size' then size = ev.value end
  if ev.kind == 'change' and ev.id == 'name' then name = ev.value end
end
```

- **The pack holds every value.** A widget shows what the pack draws it
  with. The player's change arrives as an event (`change`, `submit`,
  `pick`, `move`, `close`, `collapse`, `focus`) and the pack draws the new
  value next time. A pack that ignores the event keeps the old value.
- **Place things by what the calls return**, never by constants: each client
  uses its own font. `ui.window` returns its content box (or `nil` while
  collapsed); `toggle`, `slider` and `input` return their width and height.
- **Windows.** The player may drag a `draggable` window. It stays where it
  was dropped while the pack keeps drawing it at the same `x, y`, and the
  client remembers the place for the pack and window `id`, held on screen.
  Drawing it at a different `x, y` moves it there, except when the HUD has
  just moved under it: its size changed (a window resize, fullscreen or a
  UI-scale change), or a `ui.ref` point or `ui.slot` rect the pack read in
  its last `on_draw_hud` call gives something else now (the player moved
  that part of the HUD). In that call and the next, a new `x, y` keeps the
  player's place, so a window anchored to an edge, a point or a slot stays
  where it was dropped. A point or slot the pack didn't read moving changes
  nothing. A slot the pack read also moves without the player when the
  HUD lays itself out again: the stat box growing, the energy number
  widening or narrowing with the ship's maximum energy, or the pack
  resizing a panel of its own. So a pack that
  moves a dropped window in the same call as such a change, or the call
  after, leaves it where the player put it; to move it on purpose, it does
  so when nothing it read has just changed. The first two calls after a
  pack starts count as such a change too, and a `--pack-watch` reload of a
  running pack neither counts nor carries one over.
- **Text fields and focus.** A field takes keys only while it has focus. The
  player gives it focus with a click. A pack can give it focus with
  `focus = true` only in the first `on_draw_hud` after the player pressed
  one of the pack's bound keys, and never while the chat line is open. Enter
  submits and gives focus back; Esc or a click elsewhere (the arena list
  and links in the chat included) gives it back. The
  focused field takes only the keys the chat line would: flying and firing
  keys still fly and fire. The client outlines it and shows the pack's name
  beside it. A pack never sees what the player types in the chat line.
- **The player's way past.** A widget drawn with `alpha` below 0.05 takes no
  clicks, nor do a pack's widgets past half of the HUD's area. One key
  (Ctrl+H by default, `hide_pack_widgets` in the settings) hides every
  pack's widgets. If the player's settings already use Ctrl+H, the key
  falls back to Ctrl+J, Ctrl+K, Ctrl+U or Ctrl+Y, whichever is free, and the
  client says which in its log; the help page shows the key in use.
- **The wheel** scrolls a pack's list only while the pointer is over the
  list, and never while a client menu or the help is up.
- **Style.** Widgets take `color` (the accent), `alpha`, `font` and
  `font_advance`. Motion, `rotate` and the rest are ignored, so a widget is
  always where it is clicked.
- **Limits.** At most 64 widgets, 8 of them windows, in one hook call, each
  counting as one of the 1000 drawing calls. A list holds at most 1000 rows
  and draws only the ones in view.

## HUD slots (API 2)

The client draws its HUD as named slots (`energy_bar`, `radar`, `chat` and
the rest of the spec's slot table), and the player can move, resize, hide
and reset each one from the HUD menu (Esc, then H). An API 2 pack can read
where a slot is, take one, and add panels of its own that the player can
move like the game's parts. The spec's "HUD slots (API 2)" section has
every field and rule.

```lua
function on_load()
  -- A panel: kept clear of the rest of the HUD at its default place.
  oss.hud_panel('flags', { w = 96, h = 24, place = { anchor = 'tr' }, frame = 'box' })
  -- Draw the energy bar yourself, in the slot's rect.
  local ok, why = oss.hud_take('energy_bar', { draw = 'own' })
end

function on_draw_hud(ui)
  local p = ui.slot('example.flags:flags') -- the pack's id, then the panel's
  if p and p.shown then ui.text(p.x + 6, p.y + 6, 'Flags 2:1') end
end

function on_hud_slot(name, ev)
  -- ev.kind is 'got' or 'lost'; a lost slot has ev.why
end
```

- **Read slots in each `on_draw_hud`**, never keep them. `ui.slot(name)`
  gives `{x, y, w, h, shown, by}` for a slot in the table or one of your
  own panels (`<pack id>:<name>`), and `nil` for any other name. `by` is
  `you` while it is yours. The hook runs again whenever a slot moves.
- **The player comes first.** A slot the player pinned is theirs, and so is
  every slot while "Let packs change my HUD" is off. Then come a pack the
  zone requires, then the player's HUD style, and then other packs in the
  order they started.
  `oss.hud_take` returns `false` and why while another owner has the slot.
  The request stays in force, and `on_hud_slot` says `got` when the slot
  comes free.
- **A panel is always yours.** Another pack can't take it, but the player
  can move, resize (within `min_w`..`max_w` and `min_h`..`max_h`), hide
  and reset it. `frame = 'box'` has the client draw its own box under
  what you draw.
- **A pack that stops** gives back every slot it took and removes its panels.

### From the manifest

A pack can ask for slots and add panels in `manifest.toml` too, so a pack of
art and a manifest, with no script, can move the radar or add a panel
(pack-format "HUD slots and panels"):

```toml
[[hud_slot]]
name = "radar"
place = { anchor = "tl", dx = 4, dy = 40 }
size = { side = 120 }

[[hud_slot]]
name = "items"
row = true

[[hud_panel]]
name = "score"
w = 160
h = 24
place = { anchor = "tc", dy = 32 }
frame = "box"
```

- **Each `[[hud_slot]]` is an `oss.hud_take(name, how)`** with the same
  fields, and each `[[hud_panel]]` an `oss.hud_panel(name, spec)`. The
  client makes them when the pack starts, slots first, in the manifest's
  order, and before your script runs. Your `on_load` finds them made, and
  can read, change or release them. A reload makes them again, from the new
  manifest, before the new version runs.
- **They rank as your pack does**, whatever its `api_version`, with or
  without a script.
- **A bad entry is skipped; the others still apply.** The pack stays valid.
  The client writes each skipped entry to the Packs menu's Console page,
  and `oss-pack validate` and `oss-pack pack` print it as a warning, with
  what does apply:

  ```text
    HUD slots: radar
    warning: hud_slot.2.name: hud_slot 2 name "minimap" is not a HUD slot. [hud_slot_unknown] The pack stays valid; the client skips this entry.
  ```

## Sound and music (API 2)

An API 2 pack can shape its sounds and play music. The player's levels always come
first: pack sounds play under the Weapons level, as a share of it ("Pack sounds");
music has its own "Pack music" level, 30 by default; and "Allow pack music" turns all
pack music off. A pack never learns any of them.

```lua
-- A hum that a new start replaces instead of stacking, a little higher.
oss.sound('sounds/hum.wav', { key = 'hum', pitch = 1.2, volume = 0.5 })
oss.stop_sound('hum')
-- A track that fades in over 2 seconds; a later one crossfades it out.
oss.music('sounds/theme.ogg', { volume = 0.6, fade = 2 })
oss.music('sounds/calm.ogg', { crossfade = 3 })
oss.music(nil, { fade = 2 })   -- fade the music out
```

- `pitch` is 0.5 to 2. `key` is 1 to 64 bytes and belongs to the pack.
- A placed sound (`x`, `y`) is heard from the nearest edge of the screen when it is
  off screen.
- At most 16 of a pack's sounds play at once, and the oldest stops first. When the
  mixer is full, the game's own sounds take a pack's voice.
- Each pack has one track. Of all packs' tracks, the one started most recently is
  heard, and the others play on in silence. At most 2 music changes a second.
- Music may be Ogg Vorbis (`.ogg`), which only an API 2 pack may contain
  (`needs_api_2` otherwise). A sound is at most 10 seconds, 1 or 2 channels, 8 to
  48 kHz; a pack's decoded sounds are at most 16 MiB. Music has no length limit: it
  is decoded as it plays.
- A pack's sounds and music stop when it stops or reloads.

A pack whose manifest says `cosmetic = true` only changes how players look (name
effects, ship auras). For the player that means:
- it is always optional: a zone that lists it as required gets it as optional, and the
  Packs menu can turn it off like any optional pack;
- Settings, Video, **Show cosmetics** (on by default; `[effects] show_cosmetics` in the
  settings file) turns off all of them at once, along with ship skins. With it off, no
  cosmetic pack from the zone (or a `--pack`) runs, ones that arrive later don't start,
  and the Packs menu shows them as "off: Show cosmetics is off". Turning it back on starts
  them again, except any the player turned off one by one. The player's own personal
  packs aren't affected.

The flag is the pack's own claim; it gives the pack no extra trust.

## The selected ship and the chat line

A click on a ship the game shows, on screen or on the radar, selects it; a click on
nothing clears it. Clicks go to the arena list, links and pack buttons first. Moving the
selection in the player list (Page Up and Page Down) selects that player too. Only a ship
the game shows can be selected, so a cloaked or far-off ship cannot be found this way;
when the selected player is no longer shown, the selection clears.

`oss.selected()` returns the selected player's `pid`, or `nil`. When it changes, every
pack's `on_ui_event` gets `{ kind = "select", pid = pid }` (`pid` is `nil` when cleared).
The selection belongs to the client: a pack reads it but cannot set it.

`oss.chat_input(text)` puts `text` in the player's chat line, replacing it, and never
sends it: the player presses Enter, edits it or deletes it. A pack may call it only while
it handles the player's own key or click in `on_ui_event`, so it can start a private
message (`:name:`) or a command the player then sends. Anywhere else it is an error, and
so is text over 250 bytes or with a control character.

The chat line comes before a pack's key capture. `oss.capture_keys()` returns `false`,
and takes nothing, while the player is writing a message: text on the chat line, or a
character typed earlier in the same frame. A pack's bound key still reaches the pack then,
so it can say why; Time Trial asks the player to finish the message first. A pack that
already holds the capture keeps it, and calling again returns `true`. When text reaches
the chat line from another pack's `oss.chat_input` while a capture is held, the capture
ends first, with `release` reason `client`, and the new text then takes the line. During
that release `oss.chat_input` is an error, so what the holder had captured is dropped
rather than put over the new text. Nor can a pack take the capture back in its own
`typing` release, since the player is writing a message then.

## Zone commands

A zone that supports command discovery sends the client the commands the player may use.
`oss.commands()` returns that list, sorted by name: one table per command with `name`,
`args` (`<name>` required, `[queue]` optional), `summary`, `category` (empty for none),
`help` (lines separated by `\n`, empty when the summary says it all) and `targets`, the
ways it may be sent, as words: `"none"` (typed publicly), `"player"`, `"team"` and
`"arena"`. With no list it is empty. The client keeps each zone's list between visits, so
the list can be there before the zone answers.

`on_commands()` runs when what `oss.commands()` returns changes: the zone's list arrived,
or changed because the player entered another arena or was given other permissions. A
pack that has read the list keeps it current: the client asks the zone again when it
changes. The text is the zone's, so show it as plain text. A pack cannot run a command:
the player still types it and presses Enter. The `zone-commands` template shows the list
in a panel.

## Zone settings

A zone that supports pack settings (spec page `pack-settings`; oss-server's `packsettings`
module) keeps a small table for each pack in each arena that its staff change in game: a
race's gates, a game's ring, a shop's stock. Every player running the pack in that arena gets
the same table. Saved data (`oss.save`) is the player's own; settings are the zone's.

- `oss.settings()` returns a copy, key to value (both strings), or `nil` while the client
  holds none: outside an arena, before the zone's settings arrive, or in a zone or client
  without them. Run on your own defaults until `on_settings()` runs.
- `oss.can_configure()` is `true` while the zone lets this player change them. Use it to offer
  a setup mode; the zone checks every change itself.
- `oss.configure(changes)` asks the zone to change them: a key to a string sets it, to `false`
  or `""` deletes it, and keys not named stay. It returns `true`, or `false` and why nothing
  was sent (`"unavailable"`, `"denied"`, `"busy"`, `"invalid"`, `"too_large"`). Keys are 1 to
  32 of `a`-`z`, `0`-`9`, `.`, `_` and `-`; a value is at most 8192 bytes, and the table at
  most 64 keys and 16384 bytes.
- `on_configured(ok, reason)` gives the zone's answer, or `"timeout"` after 10 seconds. On
  success the new settings arrive first, with `on_settings()`.

Staff of any version of the pack may have written a value, so check what you read and put a
format version in it. A client older than this has no `oss.settings`: check
`if oss.settings then` in a pack meant to run there. Time Trial keeps its zone courses this
way: see `examples/time-trial`.

## Ship sheets

A pack can carry larger or different ship sprites for a zone to use (spec page
`ship-visual`). Each is a PNG under `assets/` holding the 40 rotation frames of one ship in
10 columns and 4 rows, frame 0 pointing up and turning clockwise, declared in the manifest:

```toml
[[ship_sheet]]
id = 1                          # 1 to 65535, used once in the pack
asset = "assets/big-ship.png"
frame_width = 56                # optional, with frame_height: 8 to 1024
frame_height = 56
```

Without the frame size, it is the image's width over 10 and height over 4. `oss-pack
validate` lists each sheet, or says that one is invalid; an invalid sheet doesn't stop the
pack, and ships that would use it are drawn stock. The zone decides which players get a
sheet and a collision radius, and sends it with `SHIP_VISUAL` to clients that hold the pack
(oss-server's `shipvisual` module does it from an arena's `[ShipVisual]` section). The
[Big Ship](../examples/big-ship) example has one sheet, drawn by
`scripts/example-ship.py`. Give a sheet a frame size close to twice the radius the zone
uses with it. A sheet too large for the client's 4096-pixel texture atlas is drawn stock.

### Roll frames

Classic ships bank: a ship that thrusts with its nose turned across its travel is drawn
rolled, up to 45 degrees, towards the side its nose is turned to, and eases back to level
when the thrust stops. The client draws the stock roll files (`wbroll.bm2` to `shroll.bm2`)
for ships with stock graphics, and a pack sheet can have its own roll image:

```toml
[[ship_sheet]]
id = 1
asset = "assets/big-ship.png"
roll_asset = "assets/big-ship-roll.png"  # optional
```

The roll image holds the 40 headings at 10 roll angles, each a block laid out like the sheet,
stacked top to bottom: left 45, 36, 27, 18 and 9 degrees, then right 9 to 45 (left means the
left wing goes down). So it is 10 frames wide and 40 high, at the sheet's frame size, and its
frames may be at most 64 pixels. The [ship kit](../tools/ship-kit) writes one with
`--roll-sheet`. A roll image that breaks a rule, or doesn't fit the atlas, is not used: the
ship is drawn level. `oss-pack validate` says which. Roll is drawing only and changes
nothing in the game.

### Skins

A skin changes how one player's ship looks to everyone in the arena, and nothing else: the
ship keeps its radius, physics and settings (spec page `ship-visual`, "Skins"). The zone
decides who wears which skin and tells clients with `SHIP_VISUAL`; oss-server's `skins` module
does it from the zone's `[Skins]` settings. A skin is a sheet with `skin_ships`, the ships
(0 Warbird to 7 Shark) that may wear it, and usually a `name`:

```toml
[[ship_sheet]]
id = 1
asset = "assets/ships/ember.png"            # 360 x 144
roll_asset = "assets/ships/ember-roll.png"  # optional
skin_ships = [0]
name = "Ember"
```

So that a skin can't hide or disguise a ship, every client checks it before drawing it:

- its frames are the stock 36 x 36 pixels;
- every frame, of the roll image too, has at least 200 opaque pixels (alpha 128 or more),
  whose centre is at most 5 pixels from the frame's centre;
- it is drawn only on a ship it lists, and only while that ship has its stock radius.

A sheet that breaks a rule is drawn stock (a roll image that breaks one is drawn level), and
`oss-pack validate` says why. A skinned ship's name, team colour, radar dot and everything
else are drawn as for the stock ship. Players who would rather not see skins turn on "Stock
ships only" in the Video settings (`stock_ships` under `[effects]`). The
[ship kit](../tools/ship-kit) writes skins with `--pack ... --skin-ships warbird`, and checks
the rules as it does; `examples/skins` has three.

## Lighting

A pack with a `[lighting]` table turns on the client's lighting in the zone that offers it:
shots, explosions and ships light the walls and map objects round them (spec page
`lighting`). It needs no script. The table may name a look file under `assets/` and, per
sheet, an emissive mask that makes some pixels glow:

```toml
[lighting]
look = "assets/lighting.txt"
emissive = { tiles = "assets/tiles.glow.png" }
```

The [Lighting](../examples/lighting) example writes out the client's own look.
[lighting.md](lighting.md) has the look file's keys, the mask rules and the player's caps.

Which pack lights the zone: a running [personal pack](#personal-packs) with the table first,
the first by entry name, and only for the player; then the first of the zone's packs, in the
zone's order, that is loaded and enabled. A HUD style never lights it.

## Stock sheets

A pack can replace the game's standard images (the ships, bombs, explosions, flag and so
on) on the screen of each player whose client runs it, the way a zone's level files
replace them for everyone in an arena (pack-format "Stock sheets"). It needs no script.
The manifest names each replacement:

```toml
[stock_sheets]
ship3 = "assets/graphics/ship3.png"
bombs = "assets/graphics/heavy-bombs.bmp"
```

Each key is a stock sheet's name, and each value is a PNG, BMP or BM2 under `assets/` of
exactly that sheet's size: 360×144 for `ship1` to `ship8`, 360×1152 for `ships` (all eight,
one 144-pixel band each), 160×208 for `bombs`. The pack-format page has every sheet's
size. Black is drawn see-through, as in the stock images. An entry that breaks a rule is
left out, and the player is told which pack, which sheet and why. The pack and its other
entries still work.

For each sheet the client draws the first of these that replaces it: the player's HUD
style, then one of the player's own personal packs that runs here, the first by the byte
order of its file or folder name, then a running pack the zone offered, the first in the
zone's order, then the zone's level files, then the stock image. A personal pack's
replacements are drawn only while it runs: offline, or in a zone whose grant covers it (`all`;
`hud_style` runs HUD styles only). In a zone that grants none they change nothing, and the zone's packs, level files and stock
images are drawn as if the pack weren't there. A HUD style replaces HUD sheets only (`hlthbar`,
`engyfont`, `icons`, `icondoor`, `led`, `radarh` and `radarv`). Its entry for any other
sheet is left out, and the player is told. A ship comes from the first of these that replaces its own sheet or `ships`, and is
drawn level, with no roll frames, since the stock roll images match only the stock art.
A zone's pack whose only job is new graphics should say `cosmetic = true`: its graphics
then go away while Show cosmetics is off. A personal pack's graphics stay, since the player
chose it. Nothing is sent to the zone, and other players keep
seeing the standard images. The HUD sheets `led`, `radarh` and `radarv` are accepted but
not drawn yet: this client draws its radar and LEDs itself.

## Zone scripts and signatures

Settings, Video, **Zone scripts** (`[effects] zone_scripts` in the settings file) decides
which of the zone's packs may run their scripts:

- **All** (the default): every pack the zone sends runs its script.
- **Signed only**: only packs signed by a publisher this client trusts. The SubSpace
  Foundation's key is the one it trusts.
- **Off**: no pack the zone sends runs its script.

A pack whose script is held back still loads. Its stock sheets, lighting and banners
still show, and the Packs menu marks it "art only". Its sounds play only through its
script, so they are quiet too. Packs you load yourself with `--pack` are yours, not the
zone's, and always run. The zone is told nothing. The first time a zone's script is held
back, the chat says "This zone's own scripts are off: settings", once per zone.
Changing the setting stops or starts the scripts at once. An optional pack whose script
is held back can still be turned off in the Packs menu, which drops its art as well.

A pack counts as signed only if all of these hold (pack-format, "Where a signature
travels"):

- the zone sent a signature with the pack's entry;
- the signature verifies against a key the client trusts, never one the zone sent;
- the archive is one the client hashed itself and found equal to the entry's hash;
- the archive passed every check, and its manifest names the entry's pack id and version.

To sign a pack, write `<pack_id>-<version>.pack.sig` beside the archive with `oss-pack
pack sign` ([Sign it](#sign-it); pack-format, "Signature file"). A zone that holds the
file may send it with the pack
(extension-packet, "Signed pack entries"). A zone that sends no signatures gets "Signed
only" treated as "Off" for its packs.

## Personal packs

A player can keep a pack for themselves in the `personal-packs` folder beside the settings
file (pack-format, "Personal packs"; [playing.md](playing.md#your-own-packs)). It is
checked like any pack and runs as the player's own, so "Zone scripts" doesn't hold it
back. Offline it runs; on a zone, only if the zone grants personal packs (`all`, or
`hud_style` for HUD styles only), and never under the id of a pack the zone lists. A
personal pack has no channel to the zone: `oss.send` returns false and `on_ext` is never
called, so a pack meant for both has to work without its zone half. Its saved data and Look
overrides are kept per zone, as a zone pack's are.

The browser client has no folder: the play page's "Your packs" keeps the player's packs in
the page's storage instead (the `personal-packs` area; [web/README.md](../web/README.md#your-packs)),
one `.zip` a pack under its file name, checked before it is kept. The game reads that area
as it reads the folder (its `.zip` entries only), so the order, packs sharing an id, the
zone's grant and "Your packs" in the menu are the same. The Packs menu's choices are kept
between visits too, as `packs.txt` in the page's `settings` area.

The folder is read again each time the Packs menu opens, so you can try a change to a
personal pack without restarting: save it in the folder and open the menu. A personal
pack's [stock sheets](#stock-sheets) are drawn while it runs, ahead of the zone's packs,
on the player's screen only: no zone or other player sees them, and the pack is never
listed in `CAPS`. A personal pack's [lighting](#lighting) lights the zone for the player
while it runs, ahead of the zone's packs; a zone that grants `hud_style` only keeps its own.
A cosmetic personal pack's banners (`[[banner]]` tables) are offered to the
banner editor's From pack, whether the pack runs or not and whatever the zone grants (spec
page `banners`, "A player's own sequence from a personal pack"): the banner the player saves
is their own sequence, checked by the art rules and the zone's limits as a drawing is, and
sent as one, so every player sees it and nothing about the pack goes to the zone. A pack
that is both a HUD style and cosmetic offers its banners too: taking one is the player's own
choice. A personal
pack's ship visuals and ready-made (worn) banners are never used. A personal HUD style
(`hud_style = true`) runs only as the player's HUD style, under the `all` or the `hud_style`
grant: the HUD menu offers it after the zone's styles, and the pick is kept per zone as
`personal:<entry name>`. It gets the HUD part of the API only, its HUD sheets come first (see
[Stock sheets](#stock-sheets)), and it doesn't run in an arena whose `HUD_POLICY` disallows
personal styles.

## Limits

The checks enforce the spec's limits. A pack is at most 4 MiB zipped and 16 MiB unpacked,
with at most 256 files and no script over 256 KiB. `api_version` must be one the client
supports (1 or 2 today). The pack-format page of the extension spec has every field and rule;
`validate` tells you which one a pack breaks.

While it runs, a script gets the spec's sandbox budget: about 100 000 instructions per call
and 1 000 000 a second across its calls. These count work, not time, so a pack gets the
same room on a busy or slow computer as on a fast one. Wall-clock time is only a backstop
for a script that holds the game far longer than any healthy pack does: a call may take
50 ms and a second's calls 200 ms. Three overruns within a minute stop the pack, and the
client says so ("it used too much time"). The client calls the hooks at the game's logic rate,
not once per frame, so a light pack stays well inside the budget at any frame rate:

- `on_tick(dt)` runs at most 100 times a second. `dt` is the time since its last run.
- Timers fire on those ticks.
- `on_draw_world` and `on_draw_hud` run when something may have changed: after a tick, a
  key, a click or zone `DATA`. Between runs, the client keeps drawing what the hook last
  drew.
