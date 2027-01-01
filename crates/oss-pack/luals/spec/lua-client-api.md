---
id: lua-client-api
title: Lua client pack API
version: 0.24.1
status: draft
ops: [run, hud_slots, item_rows]
errors: []
---

# Lua client pack API

What a client pack's script can do: the hooks the client calls, the `oss`
functions it can call, and how it draws and receives input. Scripts run in the
[Lua sandbox](lua-sandbox.md), which sets the language, globals and limits.
This page adds the `client` profile. Clients implement it; the
[server module API](lua-server-api.md) is separate and shares only the
sandbox.

## Compatibility

The API is versioned by the manifest's `api_version`. This page is API 1,
and API 2 is API 1 plus [Graphics (API 2)](#graphics-api-2),
[Game state (API 2)](#game-state-api-2), [Widgets (API 2)](#widgets-api-2),
[Sound and music (API 2)](#sound-and-music-api-2) and
[HUD slots (API 2)](#hud-slots-api-2). A client refuses
a pack written for an API it does not implement
([pack format](pack-format.md#compatibility-gates)). Within an API, new
functions and hooks may be added; existing ones do not change meaning. A
client that implements API 2 runs API 1 packs exactly as API 1 says.

The script is a view and a request: it draws, plays sounds and asks the server
for things. The server decides everything that affects play. A script never
sees more than the client is already allowed to draw, and never sends as
another pack.

## Hooks

The client calls these globals when the script defines them, each as one call
with its own budget. All are optional.

| Hook | When | Arguments |
|---|---|---|
| `on_load()` | After the main chunk, when the pack starts. | |
| `on_unload()` | Before the pack stops or is replaced by a reload. | |
| `on_arena_enter(name)` | The player entered an arena. | arena name |
| `on_arena_leave()` | The player left the arena. | |
| `on_tick(dt)` | Every client frame or logic tick. | seconds since the last tick |
| `on_draw_world(g)` | While the world is drawn, in world pixels. | drawing context |
| `on_draw_under(g)` | API 2: while the world is drawn, [beneath ships and names](#the-under-layer), in world pixels. | drawing context |
| `on_draw_hud(ui)` | While the HUD is drawn, in [HUD units](#units). | [drawing context](#drawing) |
| `on_ui_event(ev)` | [Input](#input) for this pack, the [selection](#selecting-a-ship) changed, the pack's [key capture](#menu-keys-and-key-capture) ended, or the player used one of the pack's [widgets](#widgets-api-2). | event table |
| `on_ext(payload)` | `DATA` arrived for this pack. | payload string |
| `on_kill(ev)` | A player in the arena was killed. | [kill event](#game-events) |
| `on_chat(ev)` | A chat message the player can see. | [chat event](#game-events) |
| `on_commands()` | What `oss.commands()` returns changed. | |
| `on_settings()` | What [`oss.settings()` or `oss.can_configure()`](#pack-settings) returns changed. | |
| `on_configured(ok, reason)` | The zone answered the pack's [`oss.configure`](#pack-settings). | `true`, or `false` and a reason |
| `on_look(changed)` | A value of the pack's [look](#look) changed. | list of keys |
| `on_goal(ev)` | API 2: a goal was [announced](#events-api-2). | `{ freq, pid }` |
| `on_flag_victory(ev)` | API 2: a team's flag victory was [announced](#events-api-2). | `{ freq, points }` |
| `on_hud_slot(name, ev)` | API 2: the pack [got or lost](#hud-slot-events) a HUD slot it asked for. | slot name, `{ kind, why }` |

An error in `on_load` is reported, and the pack keeps running; a failure in
the main chunk means the pack never starts. On [reload](lua-sandbox.md#reload)
the new main chunk runs first, then the old `on_unload`, then the new
`on_load`.

**Starting inside an arena.** When a pack starts, or is reloaded, while the
player is already in an arena, the host calls `on_arena_enter(name)` right
after `on_load`, as if the player had just entered. A pack enabled in the
middle of a game, reloaded while its author works on it, or started by a bot
already in an arena sees the same hooks as one loaded before the player
entered. Outside an arena it is not called.

**Unknown options and fields.** A host ignores an option name, or a field of
a table a pack passes, that this page does not define, so a pack written for
a later API 1 version still runs on an older client (without the newer
option's effect). A defined option with a value of the wrong type, or outside
its listed values, is a runtime error.

## The oss table

| Function | Returns |
|---|---|
| `oss.send(payload)` | `true` if queued, `false` if over quota. |
| `oss.sound(asset, volume?, x?, y?)` | `true` if played, `false` otherwise. API 2 also takes `oss.sound(asset, opts)`: [sound options](#sound-options). |
| `oss.me()` | The player's own state, or `nil`. |
| `oss.visible_players()` | A list of visible players. |
| `oss.arena_name()` | The arena name, or `nil`. |
| `oss.commands()` | The zone's [commands](#commands) the player may use. |
| `oss.selected()` | The [selected](#selecting-a-ship) player's `pid`, or `nil`. |
| `oss.chat_input(text)` | `true`: `text` is now in the [chat line](#the-chat-line), unsent. |
| `oss.is_wall(x, y)` | Whether the map stops a ship at a world pixel, or `nil`. |
| `oss.bind_key(key)` | `true` if the key is now bound to the pack. |
| `oss.action(id, opts)` | Since 0.19.0: `true` if the [action](#actions) is declared or updated, `false` otherwise. |
| `oss.remove_action(id)` | Since 0.19.0: `true` if the [action](#actions) was declared and is now removed. |
| `oss.action_key(id)` | Since 0.19.0: the key the [action](#actions) is bound to now, or `nil`. |
| `oss.bind_menu_key(key)` | `true` if the key now [opens the pack's menu](#menu-keys-and-key-capture). |
| `oss.capture_keys(opts?)` | `true` if the pack now [holds the keyboard's letters](#menu-keys-and-key-capture); `opts.edit` (since 0.17.0) asks for Enter, Delete and the arrow keys too. |
| `oss.release_keys()` | `true` if the pack held the capture and gave it back. |
| `oss.read(asset)` | The text of one of the pack's [data files](#reading-the-packs-files), or `nil`. |
| `oss.save(key, value)` | `true` if saved, `false` if over the size cap. |
| `oss.load(key)` | The saved value, or `nil`. |
| `oss.settings()` | The zone's [settings](#pack-settings) for this pack in this arena, or `nil`. |
| `oss.can_configure()` | Whether the zone lets this player change them. |
| `oss.configure(changes)` | `true` if the change was sent, or `false` and a reason. |
| `oss.burst(spec)` | API 2: `true` if the [burst](#particles) started. |
| `oss.players()` | API 2: the arena's [player list](#what-a-pack-can-see), as the stat box shows it. |
| `oss.flags()` | API 2: the [flags the client draws](#what-a-pack-can-see). |
| `oss.balls()` | API 2: the [balls the client draws](#what-a-pack-can-see). |
| `oss.scores()` | API 2: the [scores the client shows](#what-a-pack-can-see). |
| `oss.game_clock()` | API 2, since 0.24.0: the game mode's [clock](#the-game-clock), or `nil`. |
| `oss.arena_timers()` | API 2, since 0.24.0: the arena's [named timers](#the-game-clock). |
| `oss.stop_sound(key)` | API 2: nothing; stops the pack's [keyed sound](#sound-options). |
| `oss.music(asset, opts?)` | API 2: `true` if the pack's [music](#music) changed, `false` otherwise. |
| `oss.hud_take(name, how)` | API 2: `true` if the pack [has the HUD slot](#reading-and-taking-a-slot) now, or `false` and a reason. |
| `oss.hud_release(name)` | API 2: `true` if the pack had a request for the slot, or the [panel](#pack-panels), and gave it up. |
| `oss.hud_panel(name, spec)` | API 2: `true` if the pack's [panel](#pack-panels) was added or changed, or `false` and a reason. |

A wrong argument type is a runtime error in every function. Client scripts
have no `server`, `on` or `store` globals; `oss.save` and `oss.load` are
their [saved data](#saved-data).

### Send and receive

`oss.send(payload)` sends `payload` (a string of raw bytes) to the server as an
extension [`DATA`](extension-packet.md#data-both-0x10) frame. The host stamps
the frame with the pack's own `pack_idx`. No function takes a pack index, and
extra arguments are ignored, so a script cannot send as another pack.

- The payload is at most 472 bytes, the default frame limit minus the header.
  More is a `limit` error.
- At most 20 sends per pack per second of host time, counted in whole
  seconds (0–999 ms, 1000–1999 ms, …). Further sends in that second return
  `false` and send nothing.

`on_ext(payload)` receives the payload of each `DATA` frame on the pack's own
`pack_idx`, as a string. It never receives another pack's data.

### Sound

`oss.sound(asset, volume, x, y)` plays one of the pack's sounds. `asset` is
the sound's pack path. `volume` defaults to 1 and is clamped to 0–1. `x` and
`y`, when given, place the sound in the world in pixels; otherwise it plays
without position. It returns `false`, without error, for a path the pack does
not contain, and after 8 sounds in a second of host time.

A pack's sounds play under the player's sound-effects volume, times the
client's "Pack sounds" level, so `volume` only ever makes a sound quieter. A
placed sound is held to the part of the world the screen shows: one placed
off screen is heard at the nearest edge of the screen. Sounds are bound by
the [sound limits](pack-format.md#sound-limits). API 2 adds
[options, keyed sounds and music](#sound-and-music-api-2).

### Reading the pack's files

`oss.read(asset)` returns the content of one of the pack's own files as a
string: a file under `assets/` whose extension is `txt` or `json`. For any
other path, or a file the pack does not contain, it returns `nil`. A pack
keeps tables (a phrase list, a layout) as data files this way instead of as
Lua source. It reads only its own pack. A non-string `asset` is a runtime
error.

### Game state

All of these return copies. Changing a returned table changes nothing in the
client.

- `oss.me()` returns the player's own state, or `nil` before the client knows
  the player. A field is `nil` when the client does not know it (a spectator
  has no `vx` or `energy`, for example). Every field is something the player's
  own screen already shows.

  | Field | Meaning |
  |---|---|
  | `pid`, `name`, `ship`, `freq` | Who the player is. `ship` 0–7, or 8 for a spectator. |
  | `x`, `y` | Position in [world pixels](#units). |
  | `vx`, `vy` | Velocity in world pixels per second. |
  | `flags` | API 2: the flags the player carries, as the HUD shows them. |
  | `rotation` | 0–39: 0 points up, each step is 9 degrees clockwise. |
  | `energy`, `bounty` | As the HUD shows them. |
  | `alive` | `false` from the player's death until they respawn, else `true`. |

- `oss.visible_players()` returns `{ pid, name, ship, freq, x, y }` for every
  player the client shows right now, on screen or on the radar, at the
  position it shows them. Players it shows nowhere (out of radar range, in
  another arena, spectators) are not listed: no more than the client draws
  without any pack. The list includes the player while the player is in a
  ship; skip `oss.me().pid` to get the others. Other players' velocity,
  energy and bounty are never given.
- `oss.is_wall(x, y)` returns `true` if the arena's map tile at world pixel
  (`x`, `y`) stops a ship, as the client's own collision sees it now (walls,
  and doors while closed), and `false` otherwise. The tile is
  (`math.floor(x / 16)`, `math.floor(y / 16)`); points outside the
  1024 × 1024 tile map are walls, and so is a coordinate that is NaN or
  infinite. It returns `nil` before the client has the arena's map.
- `oss.arena_name()` returns the arena name, or `nil` outside an arena.

### Commands

A zone that supports [command discovery](commands.md) tells the client which
commands the player may use. `oss.commands()` returns a copy of the list the
client holds, sorted by name, one table per command:

| Field | Meaning |
|---|---|
| `name` | The name, as typed after `?` or `*`. |
| `args` | The arguments, such as `<name>` (required) or `[queue]` (optional). |
| `summary` | One line saying what it does. |
| `category` | A label to group it by, or `""`. |
| `help` | The full help, lines separated by `"\n"`, or `""` when the summary says it all. |
| `targets` | How it may be sent, as a list of words in this order: `"none"` (typed publicly), `"player"`, `"team"`, `"arena"`: the [`targets` bits](commands.md#command-entry) that are set. |

With no list it returns an empty list, never `nil`. The client MAY keep a
zone's list between visits, so a pack can see a list before the zone has
answered in this session.

`on_commands()` runs when what `oss.commands()` returns changes: the list
arrived, or the zone sent another one (the player entered another arena, or
was given other permissions). A new list equal to the one the client holds is
not a change. A pack that starts while the client holds a list sees it from
its main chunk; `on_commands` is not called for it. Once a pack has called
`oss.commands()`, the client SHOULD keep the list current, asking the zone
again when it [says the list changed](commands.md#refreshing).

The text is the zone's: show it as plain text. A pack cannot run a command:
the player still types it and presses Enter.

## Game events

`on_kill` and `on_chat` tell a pack what happened in the arena, as the
player sees it in the kill and chat lines. They carry nothing the player
could not already read on screen.

Each takes one table, so later API 1 versions can add fields without
changing the hook. The players in it are `{ pid, name, ship, freq }`, as the
client knows them at that moment. They have no `x` or `y`: an event never
says where a player is. Use `oss.visible_players()` for that.

**Kill.** `on_kill(ev)` runs for every kill the client is told about, in
the player's arena:

| Field | Value |
|---|---|
| `killer` | The player who made the kill. |
| `killed` | The player who died. May be the same player as `killer`. |
| `bounty` | The bounty the kill was worth, as the server reported it. |
| `flags` | How many flags passed to the killer (0 in most arenas). |

The player's own death is a kill whose `killed.pid` is `oss.me().pid`. There
is no separate death hook.

**Chat.** `on_chat(ev)` runs for these messages only:

| `kind` | Message |
|---|---|
| `"public"` | Public chat in the arena, macros included. |
| `"team"` | A message to the player's team (its own frequency). |
| `"freq"` | A message from another frequency to the player's. |
| `"arena"` | A message from the zone to the whole arena. `from` is `nil`. |

`ev` is `{ kind, from, text }`:
- `from` is the sender, or `nil` for an `"arena"` message or a sender the
  client no longer knows.
- `text` is the message as the client shows it, in UTF-8.

The player's own public, team and freq messages are delivered too, with
`from` being the player. Some are never delivered: any message the player
sends, of any kind, that starts with `?` or `*` (a command to the server), private
messages, messages from other zones, chat channels, and moderator messages.
Those are the player's own conversations with particular people or with the
zone, not something everyone in the arena reads.

**Order.** Events are delivered to every running pack in the order the
client received them, each once. They are delivered between hook calls,
never during one. An event that arrives before a pack has started is not
replayed to it.

## Drawing

`on_draw_hud(ui)` receives a drawing context. The same functions are on the
world context `g` of `on_draw_world`, in world pixels with the game's camera.

| Function | Draws or returns |
|---|---|
| `ui.panel(x, y, w, h, opts?)` | A panel. |
| `ui.text(x, y, text, opts?)` | Text. |
| `ui.button(x, y, w, h, label, opts?)` | A button. |
| `ui.image(asset, x, y, w?, h?, opts?)` | One of the pack's images. `opts` is [API 2](#more-options). |
| `ui.rect(x, y, w, h, opts?)` | A rectangle, outlined or filled. |
| `ui.line(x1, y1, x2, y2, opts?)` | A straight line, one unit wide. |
| `ui.text_width(text, opts?)` | The width `text` takes when drawn, in the context's units. It counts characters (UTF-8), not bytes. `opts` is [API 2](#more-options). |
| `ui.from_world(x, y)` | Where world pixel (`x`, `y`) is on this context: two numbers. |
| `ui.image_size(asset)` | API 2: an image's width and height in pixels, or `nil` ([more options](#more-options)). |
| `ui.window`, `ui.toggle`, `ui.slider`, `ui.input`, `ui.list` | API 2, HUD context only: [widgets](#widgets-api-2). |
| `ui.ref(name)` | HUD context only: where a part of the game's own HUD is this frame ([the game's HUD places](#the-games-hud-places)). |
| `ui.slot(name)` | API 2, HUD context only: where a [HUD slot](#reading-and-taking-a-slot) is, whether it is shown, and who has it. |
| `ui.item_row(icon, opts?)` | API 2, HUD context only, since 0.20.0: a row the client adds to its item column, in its own art ([item rows](#item-rows)). |

The options, all optional:

| Function | Option | Values |
|---|---|---|
| `panel` | `title` | A string shown as the panel's title. |
| `text` | `color` | A [colour name](#colours); default `"white"`. |
| `text` | `align` | `"left"` (default), `"center"` or `"right"`: `x` is the text's left edge, its centre or its right edge. `y` is always its top. |
| `button` | `id` | A string naming the button in [click events](#input). |
| `rect` | `color` | A [colour name](#colours); default `"white"`. |
| `rect` | `fill` | `true` to fill the rectangle; default `false`, an outline one unit wide inside it. |
| `line` | `color` | A [colour name](#colours); default `"white"`. |

As for [any table](#hooks), an option this page does not list is ignored, and
a listed option with a value of the wrong type, or outside its values, is a
runtime error.

`ui.text_width` measures with the client's own font, so a pack centres or
right-aligns text, or sizes a panel to it, without assuming a glyph width.
Clients' fonts differ: a pack uses this, never a constant.

There is no circle: an image (a ring, an arrow) is the way to draw one.

### Units

- **HUD units.** The HUD context's coordinates are the window's pixels divided
  by the player's UI scale. `ui.width` and `ui.height` are the HUD's size in
  those units and `ui.scale` is the scale: a 2560 × 1600 window at scale 2 is
  a 1280 × 800 HUD. (0, 0) is the top left corner. A pack that sizes things
  in HUD units looks the same at every scale.
- **World pixels.** The world context's coordinates are the map's pixels,
  16 to a tile, (0, 0) at the map's top left. `g.width`, `g.height` and
  `g.scale` are the same values as the HUD's.
- **Between the two.** `ui.from_world(x, y)` returns where a world pixel is
  drawn on the HUD this frame, with the game's camera and zoom. It may be
  outside 0 to `ui.width` or `ui.height` when the point is off screen; an
  arrow at the screen's edge toward something off screen starts from that.
  On the world context, `g.from_world(x, y)` returns `x, y` unchanged.

### The game's HUD places

Since 0.16.0, in API 1 and API 2. `ui.ref(name)` returns `x, y`: where a
part of the game's own HUD is this frame, in HUD units, so a pack can place
something beside it (a bar under the energy bar, a line above the radar)
rather than guess where the client draws it. For `"energy_below"` it returns
a third value, `half_width`: half the width of the energy bar as drawn this
frame, 0 when it is not drawn. A client with [HUD slots](#hud-slots-api-2)
gives the `energy_bar` slot's `w // 2` instead, and 0 while the slot is not
shown, whoever draws it.

The names are the reference points of LVZ screen objects, and a client
returns the same point it places those objects by:

| Name | LVZ | Where |
|---|---|---|
| `"top_left"` | (none) | The top left corner of the screen. |
| `"center"` | `C` | The centre of the screen. |
| `"bottom_right"` | `B` | The bottom right corner of the screen. |
| `"stat_box"` | `S` | The bottom right corner of the stat box (the player list) as drawn. |
| `"specials_top"` | `G` | The top right of the item column on the left. |
| `"specials_bottom"` | `F` | The bottom right of the item column on the left. |
| `"energy_below"` | `E` | The centre, just below the energy bar. |
| `"chat_top"` | `T` | The top left of the chat lines. |
| `"radar"` | `R` | The top left of the radar. |
| `"radar_text"` | `O` | The top left of the text above the radar. |
| `"weapons_top"` | `W` | The top left of the weapon column on the right. |
| `"weapons_bottom"` | `V` | The bottom left of the weapon column on the right. |

These places move with the HUD: the stat box changes size, the chat gains
lines, the text above the radar changes width. A pack reads them in each
`on_draw_hud` run rather than keeping them. They describe only the player's
own screen, never the game. A name not in the table, or a value that is not
a string, is a runtime error. On the world context, `ref` is `nil`.

### Colours

Colour names are the game's text colours:

| Name | Use in the game |
|---|---|
| `"white"` | Ordinary text. |
| `"yellow"` | Your team. |
| `"green"` | Good news, arena messages. |
| `"blue"` | Other teams. |
| `"red"` | Warnings. |

The client draws them in its own palette, which a player may change. In API 1
a pack names a colour, never an RGB value; API 2 adds
[hex colours](#more-options) for a pack's own art.

- A context is valid only during the hook it was passed to. Using a saved
  context later is a runtime error.
- At most 1000 drawing calls per hook call; more is a `limit` error.
  `text_width` and `from_world` draw nothing and do not count.
- Drawing is immediate: what the hook draws this frame is what is shown this
  frame, except for the [motion](#motion) an API 2 pack asks the client for.
  In an API 1 pack the draw hooks run whenever the client draws. An API 2
  pack's run as [When draw hooks run](#when-draw-hooks-run) says, and what
  one drew is shown until it runs again.

## Graphics (API 2)

A pack whose manifest says `api_version = 2` gets everything on this page,
plus the drawing below. It adds:

- colour of the pack's own choosing, and opacity;
- rotation and scale;
- sprite-sheet frames;
- an additive glow;
- motion the client runs every frame;
- particles;
- fonts made from the pack's own images.

A client that implements this section supports API 2. A client that does not
refuses the pack ([pack format](pack-format.md#compatibility-gates)).

**In an API 1 pack** none of this exists:
- an option this section adds is [ignored](#hooks), as any unknown option is;
- a colour that is not a name is still a runtime error;
- `oss.burst` and `ui.image_size` are `nil`.

The script's budgets do not change. Everything that moves between hook runs is
run by the client, from what the hook drew, at no cost to the script.

### More options

In API 2, these options are added to the [drawing](#drawing) functions. All
are optional. `ui.image` takes them as a sixth argument:
`ui.image(asset, x, y, w?, h?, opts?)`. `ui.text_width` takes `font`, `font_advance` and
`scale` as a second argument: `ui.text_width(text, opts?)`.

| Option | On | Values |
|---|---|---|
| `color` | `text`, `rect`, `line` | A [colour name](#colours), or `"#rrggbb"` or `"#rrggbbaa"` in hex digits (either case). |
| `alpha` | all | 0 to 1, default 1: multiplied into the shape's opacity. |
| `blend` | all | `"normal"` (default) or `"add"`: the shape's colour, times its opacity, is added to what is beneath it. |
| `rotate` | `panel`, `text`, `image`, `rect` | Radians, any finite number; positive turns clockwise on screen. Default 0. |
| `scale` | `panel`, `text`, `image`, `rect`, `text_width` | 0 to 16, default 1. |
| `pivot` | `panel`, `text`, `image`, `rect` | `{px, py}`, finite numbers: the point that `rotate` and `scale` keep still, as a fraction of the shape's box. Default `{0.5, 0.5}`, its centre. |
| `tint` | `image` | A hex colour as for `color`: multiplied into the image's pixels. Default white. |
| `src` | `image` | `{x, y, w, h}` in the image's pixels, `x` and `y` at least 0, `w` and `h` above 0: draw only that part of the image. The part is clipped to the image; a part that lies wholly outside it draws nothing. |
| `font` | `text`, `text_width` | A pack path of an image that is a [grid font](#grid-fonts). |
| `font_advance` | `text`, `text_width` | 1 to 256: the units a character moves the next one, at scale 1. Default: the grid cell's width. |
| `width` | `line` | 1 to 8, default 1: the line's width in the context's units. |
| `key` | all | A string of 1 to 64 bytes naming the shape as [the same element](#motion) from one hook run to the next. |
| `ease` | all | 0 to 2 seconds, default 0: how the [element](#motion) moves to new values. |
| `from` | all | A table of some of `x`, `y`, `alpha`, `scale` and `rotate` (values as above; `x` and `y` finite): where a new [element](#motion) starts. |
| `spin` | all | Radians a second, −50 to 50, default 0: the client keeps turning the [element](#motion). Only the shapes that take `rotate` turn; on a `line` or `button` it does nothing. |
| `follow` | all, in the world and under contexts | A player's `pid`, an integer 0 to 65535: the shape's place is [relative to that player's ship](#following-a-ship). In the HUD context, a runtime error. |
| `pulse` | all | `{rate = r, alpha = a, scale = s}`. `rate` is 0.05 to 20 cycles a second and is required, with `alpha` or `scale` or both: the [element](#motion) swings between its own value and these. `scale` swings only the shapes that take `scale`; on a `line` or `button` only `alpha` does. |

A wrong type, or a value outside its range, is a runtime error. That includes:
- a `pivot` or `src` that is not a list of 2 or 4 numbers;
- `pulse` without `rate`, or with neither `alpha` nor `scale`.

An option given to a function it is not listed for is ignored.

**The shape's box.** Here is the box of each shape. `rotate`, `scale` and
`pivot` apply to that box, and to everything inside it:

| Shape | Box |
|---|---|
| `panel` | `x`, `y`, `w`, `h`. |
| `rect` | `x`, `y`, `w`, `h`. |
| `image` | `x`, `y`, `w`, `h`. `w` and `h` default to the size of `src`, or of the whole image. |
| `text` | Its left edge after `align`, its top `y`, as wide as `text_width` (without `scale`) and as tall as the font's line. |

`scale` on text grows it about the pivot like any shape. A pack that wants big
text at a point uses `pivot = {0, 0}`, or the alignment's own edge.

`ui.text_width(text, opts)` with `scale` returns the scaled width.
`ui.image_size(asset)` returns the width and height of one of the pack's
images in pixels, or `nil` for a path that is not one. Neither one draws or
counts toward the cap.

**Colour.** A hex colour is drawn as given. The player's palette changes the
names, never hex colours. A pack still uses names where colour means
something in the game, such as the player's team, other teams and warnings, so
the meaning follows the player's palette.

### Grid fonts

A grid font is one of the pack's images laid out as 16 columns and 6 rows of
equal cells, holding the characters 32 to 127 in order: cell `c − 32`, left to
right, then top to bottom. The cell is the image's width divided by 16 and
its height divided by 6, rounded down. It is also the font's line height.

`text` with `font` draws each character's cell. `font_advance` sets how far
each character moves the next; the default is the cell's width.
- A character outside 32 to 126 draws cell `?` (63).
- `color` (default white), `alpha` and `blend` multiply into the cell's pixels,
  so a font drawn in white can be drawn in any colour.

`text_width(text, {font = f})` is the number of characters (UTF-8) times the
advance, times `scale`.

`font` naming a path that is not one of the pack's images is a runtime error,
both on `text` and on `text_width`.

### Motion

A hook runs on ticks and events, not every frame. The client redraws what the
hook drew last. For motion between hook runs, a pack draws where things
should be and gives the shape a `key`. The client then runs the motion every
frame:

- **The element.** A shape with a `key` is an element. The same `key` drawn
  in the next run of the same hook is the same element.
  - Each hook call may use a key once: a second shape with the same key is a
    runtime error.
  - At most 256 shapes may have a key in one hook call; more is a `limit`
    error.
  - An element that a hook run does not draw again is gone.
- **`ease`.** The client draws each element at shown values of `x`, `y`,
  `alpha`, `scale` and `rotate`. When the hook draws new values, the shown
  ones move toward them each frame:
  `shown += (drawn − shown) × (1 − e^(−3·dt / ease))`, where `dt` is the
  frame's time in seconds. With `ease` 0 they jump. Everything else about
  the shape is drawn as the hook last drew it at once. That includes its size
  and its other corner: `x2`, `y2` of a line move by the same offset as
  `x1`, `y1`.
- **`from`.** When an element is new, its shown values start at `from`'s
  members, and at the drawn values for the rest. With `ease` above 0 it then
  moves in; this is how a banner slides or fades in.
- **`spin`.** The client adds `spin × t` to the shown rotation. `t` is the
  seconds since the element was new, or, for a shape without a key, since
  the hook drew it. Draw hooks need not run every tick
  ([When draw hooks run](#when-draw-hooks-run)), so a shape without a key
  keeps turning and pulsing from the run that drew it, not from each tick.
- **`pulse`.** The client draws the shape's alpha (or scale) as
  `v + (p − v) × (1 − cos(2π · rate · t)) / 2`. `v` is the shown value, `p`
  is `pulse`'s, and `t` is as for `spin`.

The client keeps an element's shown values while the pack runs. A pack that
is reloaded or stops loses its elements, and so does an arena change.

To fade an element out, a pack keeps drawing it at `alpha = 0` with `ease`
until it is gone.

### Following a ship

A world or under shape with `follow = pid` is placed relative to that
player's ship, so a pack can decorate a ship or its name without drawing
again as the ship moves:
- Its `x`, `y` (a line's `x1`, `y1`, `x2`, `y2`) are world pixels from the
  ship's place as the client draws it this frame, the place
  `visible_players()` gives as `x`, `y`. The client adds that place every
  frame.
- A shape following a player the client does not draw on screen (not in
  `visible_players()` with `on_screen`, or not there at all) is not drawn.
  An unknown pid is not an error; the shape is drawn once that player is.
- When the player it follows leaves the arena, the client drops the shape
  until a hook run draws it again, so a player who later gets that pid does
  not inherit it.
- [Motion](#motion) works as for any shape, on the relative values: `ease`
  and `from` move the shape about the ship, and `spin` and `pulse` run as
  usual.
- `follow` tells the pack nothing: a pack still learns where a player is
  only from `visible_players()`, and the client draws a followed shape only
  where it would draw that ship.

### When draw hooks run

In an API 2 pack, a draw hook (`on_draw_hud`, `on_draw_world` or
`on_draw_under`) runs again only when what it draws could have changed. The
client keeps what it drew last, moving its elements and followed shapes
every frame, and runs it again:
- after any call to the pack: a hook (`on_tick` included, when the pack has
  one), a timer, `DATA`, or a reply such as `on_configured`;
- after anything the client would call a hook for, whether or not the pack
  defines that hook: entering or leaving an arena, a game event, input, a
  selection change, the end of a key capture, a widget used or moved, a
  chat message, and a change to `oss.commands()`, `oss.settings()` or
  `oss.can_configure()`;
- when the pack starts or is reloaded;
- after the screen's size or the player's UI scale changes;
- on every tick while the hook's last run read something the client may
  change without any of the above: `oss.me()`, `oss.visible_players()`,
  `oss.players()`, `oss.flags()`, `oss.balls()`, `oss.scores()`,
  `oss.game_clock()`, `oss.arena_timers()` (since 0.24.0),
  `oss.selected()`, `oss.arena_name()`, or, in the HUD context,
  `ui.from_world`;
- on every tick while the hook's last run failed;
- since 0.20.0, when an [item row](#item-rows)'s rect, or its being `nil`,
  would differ from what `ui.item_row` returned in the hook's last run.

So a pack that draws at ships with `follow`, and keys what moves, pays for
its drawing only when it has something new to draw. A client MAY run draw
hooks more often than this; a pack MUST NOT count on how often they run. In
an API 1 pack the draw hooks run whenever the client draws, as before.

### Particles

`oss.burst(spec)` asks the client for a burst of particles, which the client
moves and draws on its own every frame until each one's life ends. It may be
called from any hook. It does not draw, so a draw hook that runs again does
not repeat it. It returns `true`, or `false` without error:
- after 8 bursts in a second of host time, counted as for
  [sounds](#sound);
- for an `image` the pack does not have;
- in a [HUD style](#hud-styles), for `layer` `"world"` or `"under"` (since
  0.22.0).

A burst that returns `false` starts nothing and does not count toward the 8.

| Member | Values | Default |
|---|---|---|
| `layer` | `"hud"`, `"world"` or `"under"` ([the under layer](#the-under-layer)) | `"hud"` |
| `x`, `y` | Where, in the layer's units ([HUD units](#units) or world pixels). Required. | |
| `image` | A pack path of an image, or `nil` for a 4 × 4 square. | `nil` |
| `count` | 1 to 64, then rounded down. | 16 |
| `speed` | Units a second, 0 to 2000, picked from `{min, max}` per particle. | `{50, 150}` |
| `angle` | Radians, picked from `{min, max}`: 0 is right, positive clockwise on screen. | `{0, 2π}` |
| `life` | Seconds, 0.05 to 5, picked from `{min, max}`. | `{0.5, 1}` |
| `scale` | 0 to 16, `{start, end}` over the particle's life. | `{1, 1}` |
| `alpha` | 0 to 1, `{start, end}`. | `{1, 0}` |
| `color` | A colour, as for `color` above, multiplied into the image. | `"white"` |
| `blend` | `"normal"` or `"add"`. | `"normal"` |
| `drag` | 0 to 20: speed falls by `e^(−drag·dt)`. | 0 |
| `gravity` | −2000 to 2000 units a second squared, downward. | 0 |

A `{min, max}` or `{start, end}` member is a list of two numbers, or a single number meaning both.
`x` or `y` missing, a wrong type, or a value outside its range is a runtime
error.

Each frame the client moves each particle: speed falls by the drag,
`gravity × dt` is added to its downward speed, and the particle moves by its
speed × `dt`. It is drawn centred on its place, at the image's size (or 4 × 4)
times its scale. A pack has at most 512 particles alive; a burst that would
pass that removes the oldest first. A pack cannot read particles back.

### Draw cost

Larger scales, stacked glows and particles cost the GPU more than the
drawing cap measures. So a client MUST bound each pack's drawing by area as
well:
- Each frame, it adds up the screen area of everything the pack draws,
  particles included.
- Past four times the screen's area, it draws no more of that pack's shapes
  that frame, and SHOULD tell the pack's author once.

This is not a script error: the area depends on the player's window.

## Game state (API 2)

A pack with `api_version = 2` can read more of the game: the arena's player
list, more about the players on screen, flags, balls, scores, and two
announcements. In an API 1 pack none of it exists: the functions are `nil`,
the hooks are never called, and the added fields are absent.

### What a pack can see

Two rules hold for everything on this page, in API 1 and API 2:

- **Nothing hidden.** A pack sees only what the client is showing this
  player now: drawn on screen, on the radar, in the stat box or HUD, or
  written in the chat and message lines. An object the client knows but does
  not show (off the radar, cloaked or stealthed out of view, in another
  arena, or present only in the network stream) is absent, not marked.
  A position is the one the client draws, never one it extrapolates further.
  Other players' velocity, energy, bounty and items are never given.
- **No control.** A pack never moves or turns the ship, fires, picks a
  ship or arena, or presses keys. It gets input only from its bound keys,
  its key capture and its own buttons, as [Input](#input) says.

Each value below says where the client shows it. A client that does not show
a value (has no stat box, never draws balls) gives none of it: the list is
empty, the field `nil`.

| Value | Shown where |
|---|---|
| `oss.players()` | The stat box in its current view, which lists every player in the arena for every player. |
| `visible_players()` `on_screen`, `rotation`, `label` | The ship's sprite, its facing and its name label, drawn on screen. |
| `oss.flags()` | Flags drawn on screen or on the radar, in their owner's colour. |
| `oss.balls()` | Balls drawn on screen or on the radar, and the ship drawn carrying one. |
| `oss.scores()` | The scoreboard and timer the client draws for the arena. |
| `oss.game_clock()`, `oss.arena_timers()` | The game mode's clock and the arena's timers, which the zone's game HUD pack draws from the [game-hud](game-hud.md) messages it is sent (since 0.24.0). |
| `oss.me().flags` | The carried-flags count on the HUD. |
| `on_goal`, `on_flag_victory` | The arena message the client writes for them. |

**`oss.players()`** returns a list of
`{ pid, name, freq, kills, deaths, points }` for every player in the arena,
the player included, spectators too (they are listed in the stat box). It follows the stat box in its
current view: the players in the order its rows are drawn, and `kills`,
`deaths` and `points` each only when that view draws it, else `nil`. While
the stat box is hidden, or shows something other than a row per player
(team totals, for example), the list is empty. It carries no ship and no
position: a player's ship and place are shown only where the client draws
them, which `visible_players()` gives.

**`visible_players()`** keeps its API 1 entries and adds, in API 2:

| Field | Value |
|---|---|
| `on_screen` | `true` if the ship is drawn on screen, `false` if only on the radar. |
| `ship` | Kept from API 1 for a ship drawn on screen; `nil` for a radar dot, since the radar does not show the ship type. |
| `rotation` | 0–39, as for `oss.me()`. Only when `on_screen`: a radar dot has no facing. |
| `label` | `{ x, y, w, h }` in [HUD units](#units): the box of the name label the client draws under the ship. Only when `on_screen` and the client draws a label. |

**`oss.flags()`** returns `{ id, x, y, freq }` for each flag the client draws
on screen or on the radar, `freq` being the owner's frequency or `nil` for a
neutral flag. A flag carried by a ship is not on the map, so it is not
listed; the player's own count is `oss.me().flags`.

**`oss.balls()`** returns `{ id, x, y, carrier }` for each ball the client
draws on screen or on the radar. A carried ball is listed only when its
carrier is drawn on screen: `carrier` is then that ship's `pid` and the ball
is at its drawn position. A ball carried by a ship the pack cannot see on
screen is not listed at all, since its place would give the ship away. A
free ball has `carrier` `nil`.

**`oss.scores()`** returns `{ teams = { [freq] = score }, timer = seconds }`
with the team scores the client's scoreboard shows (an empty `teams` when it
shows none) and the arena timer's remaining seconds when the client shows a
timer, else `nil`.

**`oss.game_clock()`** and **`oss.arena_timers()`** (since 0.24.0) are
described in [The game clock](#the-game-clock).

Every list holds at most 255 entries. All of these return copies.

### The game clock

A game mode the zone runs sends its state as [game-hud](game-hud.md)
messages to one pack, the zone's game HUD pack, which parses them itself.
Since 0.24.0 the client also reads the clock and the arena timers out of
those messages, so any API 2 pack can show them without parsing anything:
a pack's own timer, say, can offer "the game mode's clock".

The client reads them from the `DATA` it receives for a running pack whose
manifest has a valid `game_hud` field ([game-hud
Compatibility](game-hud.md#compatibility)): each `HUD_STATE` and, for a
`game_hud` of 0.4.0 or later with the same major number, each `HUD_TIMER`. A
message that is `malformed` or not decoded changes nothing. The `DATA` still
goes to that pack as before. No new message is sent.

The zone sends them to one such pack. Should more than one receive them, the
clock is the latest `HUD_STATE`'s, whichever pack it came for, and the timers
of all of them are held together by `id`: a `set` replaces the timer with its
`id` whichever pack set it before, and a `clear` takes it away.

**`oss.game_clock()`** returns `{ seconds, up, running }` for the clock of
the latest `HUD_STATE`, or `nil`:

| Field | Value |
|---|---|
| `seconds` | The clock now, in seconds: `timer_ms / 1000` moved on by the host time since the message arrived, while `running`. Down, it stops at 0; up, it keeps counting. Stopped, it is `timer_ms / 1000`. |
| `up` | `true` if it counts up (time played), `false` if down (time left). |
| `running` | Whether the clock is moving. |

It is `nil` when no `HUD_STATE` has arrived, when the latest one shows no
clock (its `timer` flag clear), once 15 seconds of host time have passed
since the latest one arrived (three refreshes missed, as in [game-hud
Client behaviour](game-hud.md#client-behaviour)), after the player leaves
the arena, and when the pack the latest one came for stops: it is disabled
or unloaded (a reload of that pack is not a stop). A new `HUD_STATE` brings
it back, and a later `HUD_STATE` or `HUD_TIMER` for a pack that stopped means
that pack runs again.

**`oss.arena_timers()`** returns a list of
`{ id, label, seconds, total, running, freq }`, one for each arena timer the
client holds, in order of `id` (by bytes, lowest first), as the timer panel
stacks them:

| Field | Value |
|---|---|
| `id`, `label` | As the `HUD_TIMER` gave them. |
| `seconds` | The time left now, in seconds: `ms / 1000` counted down by the host time since the message arrived, while `running`, and stopping at 0. |
| `total` | `total_ms / 1000`. |
| `running` | Whether the timer is counting down. |
| `freq` | The team it is for, or `nil` for everyone. |

A `set` adds a timer or replaces the one with its `id`; a `clear` takes it
away. The client holds at most 16, as game-hud's [security
considerations](game-hud.md#security-considerations) say: a `set` for a new
`id` while 16 are held is dropped, and a `set` for one held still replaces
it. A timer at 0 stays in the list, at 0, until a `clear` for it or the next
`set`. With none, the list is empty. A timer for a team is in the list only
because the zone sent it to this player.

Timers do not expire as the clock does. A server sends `HUD_STATE` again at
least every 5 seconds while the mode is running, so a running clock not heard
of for 15 is stale; it sends
`HUD_TIMER` only when a timer changes, never to refresh one, so a timer
nothing has changed for is as current as when it came.

The client drops all the timers when the player leaves the arena. When a
pack they came for stops (disabled or unloaded, not reloaded), it drops the
timers that pack set last, and keeps those another pack set since.

The client holds all of this, not the pack reading it: a pack that is
[reloaded](lua-sandbox.md#reload), or starts, reads what the client holds
then.

Both are API 2 only: in an API 1 pack they are `nil`. A
[HUD style](#hud-styles) has them. A draw hook that reads either runs again
on every tick ([When draw hooks run](#when-draw-hooks-run)).

### Events (API 2)

- `on_goal(ev)`: a goal the client announces, `{ freq, pid }`: the scoring
  frequency, and the scorer's `pid` when the announcement names one, else
  `nil`.
- `on_flag_victory(ev)`: a flag game won, `{ freq, points }`, as announced.

Like the [game events](#game-events), they carry no positions, and are
delivered between hook calls in the order the client received them.

### The under layer

`on_draw_under(g)` takes a world context like `on_draw_world`, and is drawn
after the map and before ships, shots, items and name labels. `oss.burst`
takes `layer = "under"` for particles drawn there. Whatever a pack draws
on this layer, a ship or a name drawn over it stays visible: it is the layer
for effects round ships and names, such as a glow under a name. The
[area cap](#draw-cost) counts it with the pack's other drawing.

## Widgets (API 2)

A pack with `api_version = 2` can draw widgets: controls that the client
draws and runs, so a pack can build settings panels, scoreboards and lists
without drawing every pixel. They are on the HUD context only (`on_draw_hud`).
On the world context, and in an API 1 pack, they are `nil`.

| Call | Control | Returns |
|---|---|---|
| `ui.window(id, x, y, w, h, opts?)` | A panel with a title bar, which the player may drag, close or collapse. | The content box `x, y, w, h`, or `nil` while collapsed. |
| `ui.toggle(id, x, y, label, on, opts?)` | A switch with a label. | Its width and height. |
| `ui.slider(id, x, y, w, value, opts?)` | A bar with a handle, between `min` and `max`. | Its width and height. |
| `ui.input(id, x, y, w, text, opts?)` | A one-line text field. | Its width and height. |
| `ui.list(id, x, y, w, h, items, opts?)` | A list of rows that scrolls. | Nothing. |

**The pack holds the state.** A widget shows the value the pack draws it with:
`on` for a toggle, `value` for a slider, `text` for a field, `selected` for a
list, `collapsed` for a window. When the player changes it, the pack receives
an event and draws the new value in its next run. A pack that does not change
it keeps it as it was: the client never keeps a widget's value for the pack.
The client keeps only what the player is doing now: a drag, a list's scroll,
the field's caret, and [focus](#focus), each by the widget's `id`.

`id` is a string of 1 to 64 bytes. Each widget in one hook call needs its own
`id`; a second widget with the same `id` is a runtime error. Widgets are drawn
in call order with the pack's other shapes, so a later one is on top, and
the client gives a click to the topmost widget under it. Clicks go to the
packs' widgets and buttons before the game, as for
[buttons](#selecting-a-ship): a click that a widget takes selects no ship.

**The player's way past.** A pack cannot use widgets to keep clicks from
the game:
- A widget drawn with `alpha` below 0.05 takes no clicks: they fall through
  to what is beneath it.
- Each pack's widgets take clicks over at most half the HUD's area. The
  client adds up the area of each widget's box (its window, its returned
  size, or a list's `w × h`) in call order. A widget that would pass half the
  HUD is drawn but takes no clicks, and neither do the pack's widgets after
  it.
- The client MUST give the player a key or an option that hides every pack's
  widgets at once. While they are hidden they are not drawn, take no clicks
  or keys, and a pack's focused field loses focus. A pack is not told; its
  draws go on and simply take no input.

### The controls

| Call | Options |
|---|---|
| `window` | `title` (a string of at most 128 characters), `draggable`, `closable`, `collapsible` and `collapsed` (booleans, default `false`). |
| `toggle` | none beyond the [style options](#widget-style). `label` is a string of at most 128 characters, `on` a boolean. |
| `slider` | `min` (default 0) and `max` (default 1), finite, with `max` above `min`; `step`, 0 or more, default 0 (any value). |
| `input` | `max`, 1 to 256 characters, default 256; `placeholder`, a string of at most 256 characters shown while `text` is empty; `focus`, a boolean ([focus](#focus)). |
| `list` | `selected`: the index of the highlighted row, 1 to the number of rows, or `nil`. |

- **Window.** The title bar and frame are the client's. The content box is
  the part inside them where the pack draws the window's contents. The
  client does not clip what the pack draws, and draws nothing in the box
  itself. While `collapsed` only the title bar is drawn and `ui.window`
  returns `nil`, so the pack draws no contents.
- **Where a window is.** A `draggable` window the player has dragged stays
  where it was dropped, while the pack keeps drawing it at the same `x, y`.
  When the pack draws it at a different `x, y`, it goes there. The client
  remembers the dropped place per pack and window `id`, on the player's
  machine (not in [saved data](#saved-data)). It uses the remembered place
  when the pack first draws that window, after a reload, a restart or
  another session. The content box is from the place the window is drawn.
  - The client MUST treat the window `id` as data, never as part of a file
    path: it keeps a pack's places in one store of its own, or names them by
    a hash.
  - It MUST remember at most 64 places per pack, dropping the one dropped
    longest ago.
  - It MUST keep part of the title bar of a window at a dropped or
    remembered place on screen, holding that place to the current HUD when
    it uses it (the HUD may be smaller than when the place was
    remembered). A pack that draws its own window off screen hides only its
    own window.
- **Slider.** The handle shows `value`, held between `min` and `max` and, with
  a `step`, at the nearest `min + k × step`. The player drags it.
- **Text field.** It shows `text`, cut to `max` characters, or `placeholder`
  when `text` is empty. The player types in it only while it has
  [focus](#focus).
- **List.** `items` is a list of rows, each a string or a table
  `{ text, color, icon }`. `text` is required. `color` is a
  [colour](#more-options), default `"white"`. `icon` is a pack path of an
  image, drawn at the row's start, or `nil`. The client draws only the rows
  that are in view and scrolls the rest. `selected` is highlighted.

A wrong type, a value outside its range, or a list row that is not a string
or a table with `text` is a runtime error. So is an `icon` that is not one of
the pack's images. More than 1000 rows, or a `text` longer than 256
characters, is a `limit` error.

**Sizes.** Each client lays widgets out with its own font, so a pack places
them by what they return, never by constants: `ui.window`'s content box, and
the width and height of a toggle, slider and field. The test host's sizes
are in [Operations](#operations).

### Widget events

`on_ui_event` receives, for the pack's widgets:

| Event | When |
|---|---|
| `{ kind = "change", id, value }` | The player switched a toggle (`value` the new boolean), moved a slider (the new number, held to its range and step) or changed a field's text (the new string). |
| `{ kind = "submit", id, value }` | The player pressed Enter in a focused field. `value` is its text. |
| `{ kind = "pick", id, index }` | The player clicked a list row. `index` is the row's index, which may be the one already `selected`. |
| `{ kind = "move", id, x, y }` | The player dropped a dragged window at `x, y`. |
| `{ kind = "close", id }` | The player clicked a `closable` window's close box. |
| `{ kind = "collapse", id, value }` | The player clicked a `collapsible` window's title bar: `value` is the new `collapsed`. |
| `{ kind = "focus", id, value }` | A field gained focus from a click (`value` `true`), or lost it to Esc or a click elsewhere (`false`). |

A list row's event is `pick`, not `select`, which is the
[ship selection's](#selecting-a-ship). A slider sends `change` as it is
dragged, at most once a frame, and a field once a frame at most while the
player types. These events are the player's own input, so during them
`oss.chat_input` and `oss.capture_keys` are allowed, as during a `click`.

### Focus

Keys go to a pack's text field only while it has focus, and focus never
takes keys from chat or from flying:

- **Taking focus.** A field takes focus when the player clicks it. A pack
  can also give its field focus with `focus = true`, but only in the first
  `on_draw_hud` run after the client delivered a `key` event for one of the
  pack's bound keys, or since 0.19.0 an [`action`](#actions) event, and
  never while the chat line is open. The client MUST
  hold that to a fresh press:
  - only a key down allows it, and the repeats of a held key count as that
    one press: they do not allow it again;
  - the key press that ends a field's focus never allows it, whatever key
    it is;
  - digit keys the client delivers while a pack panel has keyboard focus
    ([Input](#input)) never allow it; nor does a key held by a
    [key capture](#menu-keys-and-key-capture). Anywhere else
  `focus = true` does nothing. No widget event allows it, nor a `click` on a
  button: not `focus`, `submit`, `change`, `pick` or any other. So a field
  the player has just left, by Enter, Esc or a click elsewhere, cannot take
  focus again until the player presses one of the pack's bound keys or the
  key of one of its [actions](#actions), or clicks the field. A pack cannot
  take focus while the player is doing something else, nor keep it from
  them.
- **One focus.** At most one field, among all packs, has focus. When a field
  takes it, the chat line closes (its text is kept), and a key capture any
  pack holds ends, with no `release` event, as `oss.chat_input` ends it.
  While a field has focus, `oss.capture_keys()` returns `false`, and no
  [action](#actions) fires: its key goes to the field, as other keys do.
- **The keys.** A focused field takes the keys the client's chat line takes
  while it is open: the keys that type, and the line's editing keys. Enter
  submits and Esc gives focus back. Every other key works as usual, flying
  and firing among them. The pack never receives `key` events for what is
  typed in its field, only `change` and `submit`.
- **Giving it back.** Focus ends on Enter (after `submit`), on Esc, on a
  click anywhere else, when the pack stops drawing the field, when the pack
  stops, when the player leaves the arena, when `oss.chat_input` opens the
  chat line, and when the client opens one of its own menus. On Esc and a click elsewhere the pack receives
  `{ kind = "focus", id, value = false }`.
- **Seen as the pack's.** The client MUST outline the focused field and show
  the pack's name beside it, so the player can tell a pack's field from the
  chat line. The outline and the name are the client's: the widget's
  `alpha`, `color` and `font` do not apply to them.

A pack never sees what is typed in the chat line, nor any key while it has
no focused field, beyond its bound keys and capture.

### Widget style

Widgets take these [API 2 options](#more-options): `color`, the accent the
client draws the widget's frame, handle and highlight in; `alpha`; and `font`
and `font_advance` for its text. Every other option is ignored on a widget,
motion and `rotate` among them, so a widget is always where the player
clicks it.

### Widget limits

- Each widget is one drawing call toward the cap of 1000.
- At most 64 widgets, of which at most 8 windows, in one hook call. More is
  a `limit` error.
- A list draws only its visible rows, so 1000 rows cost no more to draw than
  a screenful.
- Events come only from the player's own clicks, drags and typing, at most
  one `change` per widget per frame.

## Sound and music (API 2)

A pack with `api_version = 2` can shape its sounds, replace or stop a sound
it started, and play a music track. In an API 1 pack none of it exists:
`oss.stop_sound` and `oss.music` are `nil`, and `oss.sound` takes only its
API 1 arguments, so a table as its second argument is a runtime error.

**The game comes first.** Pack audio never drowns out or masks the game's own
sounds:

- The client MUST give the player a "Pack sounds" level, apart from the
  game's sound-effects volume and a share of it: 100 % by default, never
  above it. Setting it to 0 silences every pack's sounds and leaves the
  game's own as they were. Turning sound effects down or off turns pack
  sounds down or off with them.
- A pack's `volume` only makes a sound quieter: at `volume` 1 and the
  default level, a pack sound is no louder than a game sound of the same
  recording at the same place.
- A placed sound is heard only from where the player can see. The client
  holds `x, y` to the part of the world its screen shows, so a sound placed
  off screen is heard at the nearest edge of the screen. A pack cannot place
  a sound behind the player, out of view.
- Music plays at the client's "Pack music" level, which the player sets apart
  from sound effects. Its default is 30 % of the full level, so a track at
  `volume` 1 sits well under the game's sounds until the player raises it.
- The client MUST give the player an "Allow pack music" option, on by
  default. With it off, no pack's music plays.
- Master volume and mute apply to pack audio exactly as to the game's own.
- Pack sounds never take the place of the game's own sounds. When the client's
  mixer has no free voice for a game sound, it stops a pack's voice for it,
  never the reverse.
- A pack is never told the player's levels, whether music is allowed, or
  whether its track is the one being heard. Every call returns the same
  either way.

### Sound options

In API 2, `oss.sound(asset, opts)` takes a table as its second argument. The
API 1 form `oss.sound(asset, volume, x, y)` still works, with `volume`
clamped as before.

| Option | Values |
|---|---|
| `volume` | 0 to 1, default 1. |
| `x`, `y` | Finite numbers: the sound's place in the world, in pixels. Give both or neither. Without them the sound has no position. |
| `pitch` | 0.5 to 2, default 1: the rate the sound plays at. 2 is an octave higher and twice as fast. |
| `key` | A string of 1 to 64 bytes that names the sound. |

A wrong type, a value outside its range, or only one of `x` and `y` is a
runtime error. A placed sound uses the client's own distance falloff and pan,
so it is heard as the game's own sounds at that place are.

**Keyed sounds.** Starting a sound with a `key` first stops the pack's
still-playing sound with the same `key`, so a pack can update a hum or an
engine without stacking copies. Keys are the pack's own: one pack's key never
stops another pack's sound. `oss.stop_sound(key)` stops the pack's sound with
that key, if it is still playing, and returns nothing. A `key` that is not a
string of 1 to 64 bytes is a runtime error. A call to `oss.sound` that
returns `false` stops nothing. `oss.stop_sound` has no count of its own:
each call stops at most one sound, and the calls a hook can make are bounded
by the sandbox's [instruction budget](lua-sandbox.md#instruction-budget).

**Limits.**
- The 8 sounds a second of [Sound](#sound) count every start, keyed or not.
- At most 16 of a pack's sounds play at once. Starting a 17th stops the
  pack's sound that started longest ago.
- A server's [pack cues](pack-cues.md#playing-a-cue) for the pack count
  toward these limits and the music limit below, together with the pack's
  own calls.

Any of the pack's sounds may be played: `wav`, `wa2` or `ogg`
([pack format](pack-format.md#file-types)). A sound the client cannot decode,
or that is outside the [sound limits](pack-format.md#sound-limits), plays
nothing; one longer than 10 seconds may instead stop at 10 seconds.

### Music

`oss.music(asset, opts?)` sets the pack's music track: one of the pack's
sounds, played from its start. A pack has at most one track, so a new one
replaces the old.

| Option | Values |
|---|---|
| `volume` | 0 to 1, default 1. |
| `loop` | `true` (default) to play the track again from its start when it ends; `false` to stop it at its end. |
| `fade` | 0 to 10 seconds, default 0: the new track rises from silence over this time. |
| `crossfade` | 0 to 10 seconds, default 0: the track being replaced falls to silence over this time while the new one plays. 0 stops it at once. |

`oss.music(nil, opts?)` stops the pack's track, falling to silence over
`fade`; `crossfade` is ignored. A wrong type or a value outside its range is
a runtime error.

`oss.music` returns `true` when it changes the music, and `false`, without
error, for a path the pack does not contain and after 2 changes in a second
of host time, counted in whole seconds (0–999 ms, 1000–1999 ms, …). A call
that returns `false`, or that is a runtime error, changes nothing and does
not count. A pack is not told when a track that does
not loop ends.

**One track is heard.** Of all packs' tracks, the one started most recently
is heard. The others keep playing in silence, and when the track heard stops,
the most recent of those still playing rises again over 1 second. A pack's
sounds and its track stop when the pack stops or reloads.

**Streamed.** A client decodes music as it plays, never a whole track into
memory at once, holding at most 1 second decoded ahead
([sound limits](pack-format.md#sound-limits)). Music has no 10-second limit.
A track the client cannot decode, or whose channels or sample rate are
outside the limits, plays nothing.

## HUD slots (API 2)

Since 0.18.0. The client draws its HUD as named **slots**. A pack can read
where a slot is; move it, resize it or hide it; draw it itself; and add
**panels** of its own, which are slots too. The player can move, resize, hide
and reset every slot, panels included. Each slot has one owner at a time, by
a fixed [order](#who-owns-a-slot) in which the player always comes first.
With nothing pinned or taken, the HUD is classic.

### The slots

| Slot | Bit | What the client draws there | Home | Refs on it | Size |
|---|---|---|---|---|---|
| `energy_bar` | 0 | The energy gauge at the top centre. | `tc` | `energy_below`: bottom centre | `half`: half its width, 80–240 |
| `energy_number` | 1 | The energy number at the top right. | `tr` | | `scale` |
| `effects` | 2 | The timed effects under the energy number. | `tr` | | `scale` |
| `status` | 3 | The status lines at the top right: flags carried, team flags, the crown, recording. | `tr` | | `scale` |
| `items` | 4 | The item column down the left. | `ml` | `specials_top`: top right; `specials_bottom`: bottom right | `row`, `scale` |
| `weapons` | 5 | The weapon column down the right. | `mr` | `weapons_top`: top left; `weapons_bottom`: bottom left | `row`, `scale` |
| `radar` | 6 | The radar. | `br` | `radar`: top left; `radar_text` | `side`: 64 to 1.5 × its classic side, rounded down; 64 when that is less |
| `stat_box` | 7 | The player list. | `tl` | `stat_box`: bottom right | `scale` |
| `chat` | 8 | The chat lines. | `bl` | `chat_top`: top left | `lines`: 1–16, each the client's line height; `width`: 160 to the HUD's width |
| `centre_note` | 9 | The kill notice in the middle of the screen. | `mc` | | `scale` |

- **Rects.** A slot's rect is `{ x, y, w, h }` in [HUD units](#units),
  whole numbers, always all on screen. Its **classic rect** is where the
  client draws that part with nothing moved. Clients differ in it, and it
  changes with the screen's size, the stat box's view and the number of chat
  lines; that is why a pack reads slots rather than assume where parts are.
- **Points of a rect.** A rect's point named like a [look anchor](#where-slots-go)
  is at `x`, `x + w // 2` or `x + w` for a name ending in `l`, `c` or `r`,
  and `y`, `y + h // 2` or `y + h` for one starting with `t`, `m` or `b`,
  where `//` rounds down.
- **Home.** The point of a slot's rect that stays where it is when the slot
  is resized or turned without being given a place: the energy bar stays
  centred, the radar stays in its corner.
- **Scale.** Since 0.21.0, the slots with `scale` in the table are resized
  by whole steps: `scale` is a whole number from 1 to 4 (default 1), and
  the slot's rect is its classic rect, turned if it is a turned column,
  with `w` and `h` each multiplied by it. The client draws the part at that
  scale, every pixel of its art and text an exact square, so art drawn from
  sheets stays sharp. The scale used is the largest whole number up to the
  one asked for at which that rect is no wider and no taller than the HUD,
  and 1 when even 1 is not. A turned column is turned first and then
  scaled.
- **Refs.** The [`ui.ref`](#the-games-hud-places) points on a slot are on
  its rect, at the corner the table gives, so they follow a slot that was
  moved, resized or turned. `radar_text` keeps its classic offset from the
  radar's top right, since it moves with the width of the radar's text.
  `top_left`, `center` and `bottom_right` are the screen's and never move.
  `energy_below`'s `half_width` is `w // 2` of the `energy_bar` slot, and 0
  while the slot is not shown.
- **Bit** is the slot's bit in the zone's [`HUD_POLICY`](extension-packet.md#hud_policy-s2c-0x1e).
  A later version may add slots after `centre_note`, with the next bits.

### Reading and taking a slot

- **`ui.slot(name)`**, on the HUD context, returns `{ x, y, w, h, shown, by }`
  for a slot in the table or one of the pack's own [panels](#pack-panels),
  and `nil` for any other name. `shown` is `false` while the slot is hidden.
  `by` is:

  | `by` | The slot is |
  |---|---|
  | `"classic"` | the client's, as classic. |
  | `"player"` | pinned by the player: placed, resized, turned or hidden. |
  | `"pack"` | another pack's. |
  | `"you"` | this pack's: it took the slot, or it is this pack's panel and the player has not pinned it. |

  A panel's table also has `frame`. As with `ui.ref`, a pack reads slots in
  each `on_draw_hud` run rather than keeping them. On the world context,
  `slot` is `nil`.
- **`oss.hud_take(name, how)`** asks for a slot in the table. `how` is a
  table:

  | Field | Values |
  |---|---|
  | `draw` | `"classic"` (default): the client draws the part, where `place` and `size` say. `"own"`: the pack draws it itself, in its rect, in `on_draw_hud`; the client draws nothing there. `"hidden"`: nobody draws it. |
  | `place` | Optional: a look anchor `{ anchor, dx, dy }`, with `anchor` one of `tl`, `tc`, `tr`, `ml`, `mc`, `mr`, `bl`, `bc`, `br` and `dx` and `dy` whole numbers from −1000 to 1000, each default 0. Absent, the slot stays at its home. |
  | `size` | Optional: a table of the slot's size fields from the table. A field the slot does not have is ignored, and a value outside its range is kept within it. |
  | `row` | Optional, `items` and `weapons` only: `true` draws the column as a row. Its width and height swap. |

  It returns `true` if the pack has the slot now, or `false` and a reason:
  one of the [`why`s](#hud-slot-events) when another owner has it, or
  `"unknown_slot"` for a name that is not in the table, so a pack can ask
  for a slot a later version adds. A panel's name, the pack's own or
  another's, is `"unknown_slot"` too: a panel is always its pack's. A value
  of the wrong type, or outside its listed values, is a runtime error. A
  second call for the same slot replaces the pack's request.

  **A request stays in force** while the pack runs, whether it got the slot
  or not. When an owner ahead of it goes (the player clears a pin, a pack
  releases the slot or stops, a new `HUD_POLICY` allows it), the next
  request in the order gets the slot, and `on_hud_slot` tells it so.
- **`oss.hud_release(name)`** withdraws the pack's request for a slot, or
  removes one of its panels. It returns `true` if there was one. The slot
  goes to the next request in the order, or back to classic.
- A pack that draws a slot `own` draws only inside its rect, and stops when
  it loses the slot.

### HUD slot events

`on_hud_slot(name, ev)` is called after a change in who owns a slot, for each
of the pack's requests whose `got` changed (a request that stays lost for
another reason is not told again): `ev` is `{ kind = "got" }` or
`{ kind = "lost", why }`. It is never called for the call that made the
request, whose return says the same, nor for panels. `why`, and the reason
`oss.hud_take` returns, is:

| `why` | The slot went to |
|---|---|
| `"player"` | the player, who pinned it. |
| `"player_off"` | nobody: the player turned "Let packs change my HUD" off. |
| `"zone_pack"` | a pack the zone requires. |
| `"style"` | the player's [HUD style](#hud-styles). |
| `"earlier"` | a pack that loads earlier. |
| `"zone_rule"` | nobody: the zone's `HUD_POLICY` keeps packs off it. |

### Who owns a slot

Each slot in the table goes to the first of:

1. **The player's pin**, if the player placed, resized, turned or hid it.
2. **A pack the zone requires** for the arena (`required` in the
   [pack list](extension-packet.md#caps_ack-s2c-0x02)).
3. **The player's [HUD style](#hud-styles).**
4. **Any other pack.**
5. **Classic.**

Within a rank, the pack that loads first wins; the client starts packs in a
fixed order and keeps it. Ranks 2 to 4 hold only:

- while the player's "Let packs change my HUD" is on (`player_off`
  otherwise, before any reason but the player's pin: a request for a slot
  the player pinned is told `player`);
- on a slot whose bit is set in the zone's `HUD_POLICY` `pack_slots`, or on
  every slot when the zone sent none (`zone_rule` otherwise).

Neither ever limits the player. The [`hud_slots`](#the-hud_slots-operation)
operation is the definition.

### Pack panels

A pack's own HUD parts (a score, flag indicators, a progress bar) can be
**panels**: slots the pack adds, which the player can move, resize, hide and
reset like the game's own parts, and which by default are kept clear of the
rest of the HUD.

- **`oss.hud_panel(name, spec)`** adds the panel, or changes it if the pack
  has one of that name. Its slot is named `<pack id>:<name>`, and `name` is 1
  to 32 of `a`–`z`, `0`–`9` and `_`, and not a name in the slot table, so
  that `oss.hud_release(name)` names one thing. Should a later version add a
  slot with the name of a pack's panel, the name means the slot in
  `oss.hud_take` and `oss.hud_release`, and the pack can no longer release
  that panel by name; it goes when the pack stops. `spec` is a table:

  | Field | Values |
  |---|---|
  | `w`, `h` | Its size, whole numbers from 8 to 1000. Required. |
  | `min_w`, `min_h`, `max_w`, `max_h` | Optional: the range the player can resize it within. Each defaults to the size, so by default it is not resizable. Each min is at most the size, and each max at least. |
  | `place` | Its default place: a look anchor, as for `oss.hud_take`. Required. |
  | `frame` | `"none"` (default), or `"box"`: the client draws its own box (the background and border of its other boxes) in the rect, beneath what the pack draws. The border is 2 HUD units inside the rect. |

  It returns `true`, or `false` and `"too_many"` for a pack's 17th panel. A
  wrong type or a value outside its listed values is a runtime error.
- **The pack draws its panel** in `on_draw_hud`, inside the rect
  `ui.slot(<pack id>:<name>)` gives, and draws nothing there while `shown`
  is `false`. `by` is `"you"`, or `"player"` once the player has pinned it:
  placed, resized or hidden it.
- **A panel is always the pack's.** No other pack can take it, and neither
  "Let packs change my HUD" nor `HUD_POLICY` applies to it: a zone already
  decides whether the pack runs at all. The player can place it, resize it
  within its range, hide it and reset it.
- `oss.hud_release(<name>)` removes the panel; it also goes when the pack
  stops.

### Where slots go

- **A look anchor** puts a `w` × `h` rect on a HUD `W` × `H` units large:
  `x` is `dx`, `(W − w) // 2 + dx` or `W − w + dx` for an anchor ending in
  `l`, `c` or `r`, and `y` is `dy`, `(H − h) // 2 + dy` or `H − h + dy` for
  one starting with `t`, `m` or `b`, where `//` rounds down.
- **On screen.** A rect wider or taller than the HUD is cut to it. Then `x`
  is kept within 0 and `W − w`, and `y` within 0 and `H − h`. Every slot,
  however it was placed, is all on screen.
- **Without a place**, a slot keeps its classic home: with `(hx, hy)` that
  point of its classic rect, the new rect's `x` is `hx`, `hx − w // 2` or
  `hx − w`, and its `y` is `hy`, `hy − h // 2` or `hy − h`, as the home's
  name ends in `l`, `c` or `r` and starts with `t`, `m` or `b`.
- **A place someone asked for is kept.** The player's pins and the places
  packs ask for with `oss.hud_take` are only kept on screen, never moved.
  If they overlap each other, that is the choice of whoever asked.
- **A panel at its default place is kept clear.** Slots are placed in this
  order:
  1. every slot in the table;
  2. the panels the player pinned (placed, resized or hidden), at the place
     the pin gives or, when it gives none, at the panel's default place,
     only kept on screen and never moved;
  3. the other panels, in the order their packs load and then the order they
     were added. Each starts at its default place, and if that overlaps a
     shown slot already placed, it moves to the nearest free place along its
     anchor's edge or, failing that (since 0.23.0), the nearest free place
     over both axes.

  A hidden slot takes no room. Two rects overlap when they share any area;
  rects that only touch do not. Moving a panel goes like this:
  - **The edge.** A panel at `tc` or `bc` moves along `x`; at `ml`, `mr` or
    `mc`, along `y`; at a corner, along `y` first (down or up the side) and
    along `x` only if no place along `y` is free.
  - **The places tried**, along that axis: the default place, and for each
    slot already placed, the places just past either of its edges with a gap
    of 4 HUD units between, each kept on screen. The nearest free one wins;
    of two as near, the one with the lower coordinate.
  - **The nearest free place over both axes** (since 0.23.0). When no
    place along its edge is free, the panel takes the nearest free one of
    these candidates. The candidate `x`s are the default place's `x` and,
    for each shown slot and panel already placed, the `x`s just past either
    of its edges
    with the gap of 4 between, each kept on screen (a candidate past an
    edge moves onto it, never dropped); the candidate `y`s are
    made the same way from the default place's `y` and the slots' and
    panels' top and bottom edges. Every candidate `x` is paired with every
    candidate `y`. The free pairing nearest the default place by
    `|dx| + |dy|` wins; of two as near, the one with the lower `y`, and of
    those the one with the lower `x`. A panel placed this way can be off its
    anchor's edge: a `tc` panel can end up under the energy bar rather than
    along the top, and a corner panel in from its side. It moves only the
    panel: pins and `oss.hud_take` places, already placed, are never moved
    for it. Every candidate keeps the gap of 4 from what it moved for, so a
    free hole less than 4 larger than the panel can be missed, and the panel
    then stacks though it would fit there.
  - **No free candidate.** Only when none of these candidate pairings is
    free does the panel go to a corner stack: the top corner for
    a `t` or `m` anchor and the bottom one for `b`, on the left for an `l`
    anchor and the right otherwise. Panels in a stack sit against that left
    or right edge, one under the other from a top corner (one above the
    other from a bottom corner): the first at the corner, and each next one
    4 units past the one before. A stacked panel may overlap other slots: it
    is the one case where a default does, and only when none of the
    candidates above is free.

  This runs again whenever what it depends on changes, so a panel can move
  when, for example, the chat gains lines.

### Item rows

Since 0.20.0, in API 2. A pack can add rows to the client's item column:
each row is the client's own item frame with one of the pack's images in it
and, optionally, a count, so a pack's usable items (abilities, charges)
continue the column the player already reads, in the client's art rather
than a look-alike.

- **`ui.item_row(icon, opts?)`**, on the HUD context, asks the client to
  draw one row, and returns the row's rect, `x, y, w, h` in [HUD
  units](#units), or `nil` when no row is drawn. `icon` is the path of one
  of the pack's images. `opts`, all optional:

  | Option | Values |
  |---|---|
  | `count` | A whole number from 0 to 9999, shown in the frame's count tab as the client shows its own items' counts. Absent, the tab shows no count. |
  | `cooldown` | A number of seconds greater than 0, counted down from the hook run that asked, as `spin` counts from the run that drew: while time is left the row is drawn dimmed, as the client draws an item it cannot use yet, and the count tab shows the seconds left rounded up to a whole number, in place of `count`. At 0 the row is drawn undimmed, with its `count`, or with no count if it was given none, without the hook running again. Every run of the hook that passes `cooldown` restarts the countdown from the value passed, so a pack passes the time remaining, not the full duration, on each run. |
  | `id` | A string of 1 to 64 bytes: a click on the row sends `on_ui_event({ kind = "click", id = id })`, as a click on a button does, and selects no ship. Absent, the row takes no clicks. |

  An `icon` that is not a string, or not one of the pack's images, an `opts`
  that is not a table, and an option of the wrong type or outside its
  values, are runtime errors, whether or not a row would be drawn. Each
  call, one that returns `nil` included, counts toward the [1000 drawing
  calls](#colours) of a hook call.
- **Part of the item column.** The rows are part of the `items`
  [slot](#the-slots), not a part of their own, and follow it wherever it is:
  when the player moves or resizes the column in the layout editor, or a
  pack places it, or either turns it into a row, the rows move with it. The
  player places them by placing the column, and only so, so every part the
  client draws stays one the player can move. The first row is just past the
  end of the slot's rect: under it and right-aligned with its right edge for
  a column, or to its right and aligned with its bottom edge when it is
  turned. Each next row is one row further on, touching the one before. A
  row is the size of the client's item frame, as its own rows are: at the
  column's [scale](#the-slots), that many times its size.
- **Kept and placed.** As for all drawing in API 2, the client keeps the
  rows of a pack's last hook run ([When draw hooks
  run](#when-draw-hooks-run)), and places them again in every frame by the
  rules here: against the column's rect as it is in that frame, or `nil`
  while there is no column, kept on screen and clear of the chat lines, in
  the order the packs load and then the order of each pack's calls. When a
  row's rect, or its being `nil`, would differ from what `ui.item_row`
  returned in that run, the client runs the hook again, so the pack's
  returned values stay true. The [`item_rows`](#the-item_rows-operation)
  operation is the definition.
- **When there are none.** `ui.item_row` returns `nil`, and draws nothing,
  while the client draws no item column of its own: the player is dead or
  spectating, the `items` slot is not shown, or its owner draws it `own` or
  `hidden`. It also returns `nil` for a row that would not be wholly on
  screen, or would overlap the chat lines while the `chat` slot is shown,
  and then for every later row in that frame, the pack's own and later
  packs'. Rects that only touch do not overlap.
- **The art.** The client draws the frame and the count tab with the art it
  draws its own counted items with, so a zone's or the player's replacement
  graphics change the pack's rows too. The `icon` is drawn in the frame's
  icon area, scaled to fit it with its aspect ratio kept, and centred.
- **Other slots.** The rows lie outside the `items` slot's rect, so they
  take no room where [slots go](#where-slots-go): a slot or panel placed
  under the column, at `specials_bottom` for example, may overlap them, as
  it is drawn.
- **Styles.** A [HUD style](#hud-styles) can draw rows. It has no
  `on_ui_event`, so its `id` is ignored.
- On the world context, and in an API 1 pack, `item_row` is `nil`.

### HUD styles

A **HUD style** is a pack the player picks for the whole HUD. The pick is
saved for each zone, and the style ranks third in the
[owner order](#who-owns-a-slot). A style runs the HUD part of this page only:

- its only hooks are `on_load`, `on_unload`, `on_arena_enter`,
  `on_arena_leave`, `on_tick`, `on_draw_hud`, `on_hud_slot`, `on_look` and
  `on_settings`. No other hook is ever called in a style, whatever the style
  defines: not `on_draw_world`, `on_draw_under`, `on_ext` or `on_ui_event`,
  nor `on_kill`, `on_chat`, `on_commands`, `on_configured`, `on_goal`,
  `on_flag_victory` or a hook a later version adds;
- it has no `oss.send`, `oss.configure` or `oss.chat_input`, no key binding
  (`oss.bind_key`, and the [actions](#actions) `oss.action`,
  `oss.remove_action` and `oss.action_key`, which bind keys too), no key
  capture (`oss.capture_keys`, `oss.release_keys`), no menu key
  (`oss.bind_menu_key`) and no widgets. These functions are `nil` in a
  style;
- since 0.22.0, its [particles](#particles) stay on the HUD: `oss.burst`
  with `layer` `"world"` or `"under"` returns `false` without error, from any
  hook, as for an image the pack does not have. A `"hud"` burst works as in
  any pack.

So a style can show the player's own HUD as they like it, and can never
reach the zone. A zone's `HUD_POLICY` says whether the player's personal
styles may run there; a style the zone itself offers always may. How a pack
is marked as a style, and how a client offers to run personal ones, are
[pack-format](pack-format.md)'s.

### The player's side

A client that implements this section gives the player:

- **A HUD menu**: who draws each part, "Let packs change my HUD" (on by
  default), the style, an editor, "Reset to classic" (clears every pin), and
  a reset for each part.
- **A layout editor** in which the player drags any slot, panels included,
  resizes it within its range, turns the item and weapon columns, hides it,
  and resets it.
- **The player's places are kept** on their machine and never sent. Pins on
  the slots in the table are the same in every zone. Pins on a panel are
  keyed by the pack's id and the panel's name, so the same pack stays where
  the player put it in every zone.

The HUD menu and the editor are always drawn above every pack's drawing and
widgets, and while either is open no pack receives input.

## Input

`on_ui_event(ev)` receives:

- `{ kind = "key", key = name, down = true|false }` for a key bound to the
  pack, and
- `{ kind = "click", id = button_id }` for a click on one of the pack's
  buttons or, since 0.20.0, [item rows](#item-rows), and
- `{ kind = "select", pid = pid }` when the [selection](#selecting-a-ship)
  changes, and
- `{ kind = "release", reason = why }` when the client ended the pack's
  [key capture](#menu-keys-and-key-capture), and
- since 0.19.0, `{ kind = "action", id = id }` when the player presses the
  key of one of the pack's [actions](#actions), and `{ kind = "rebind", id =
  id, key = name or nil }` when the player binds one to another key or
  none, and
- in API 2, the events of the pack's [widgets](#widgets-api-2).

A pack asks for a key with `oss.bind_key(name)`, usually in `on_load`. Key
names are these, case-sensitive:

| Keys | Names |
|---|---|
| Function keys | `"F1"` to `"F12"` |
| Editing and moving | `"Insert"`, `"Delete"`, `"Home"`, `"End"`, `"PgUp"`, `"PgDn"` |
| Arrows | `"Up"`, `"Down"`, `"Left"`, `"Right"` |
| Letters and digits | `"A"` to `"Z"`, `"0"` to `"9"` |
| Keypad | `"Numpad 0"` to `"Numpad 9"`, `"Numpad +"`, `"Numpad -"`, `"Numpad *"`, `"Numpad /"`, `"Numpad Enter"` |
| Others | `"Space"`, `"Enter"`, `"Tab"`, `"Backspace"`, `"Esc"`, `"Shift"`, `"Ctrl"`, `"Alt"` |

`bind_key` returns `false` for a name not in the table. The client refuses
(returns `false` for) any key bound to firing, steering, thrust, chat or the
client's menus, or, since 0.19.0, held by an [action](#actions), and the
player MAY rebind a pack's keys. Every key that types
in the chat line (letters, digits, `Space`, the keypad's digits and
operators) is chat's, and the client MUST refuse it too. The client MUST
also always refuse `"Esc"`, `"Enter"`, `"Tab"`, `"Shift"`, `"Ctrl"` and
`"Alt"`, whatever the player's own bindings: they close, send, move between
and modify the client's own lines and menus, and they end a
[text field's focus](#focus). So in practice a pack binds the function keys and the
editing keys, and tries a few in turn: `bind_key('F8') or bind_key('F9')`. While a pack panel has
keyboard focus, the client MAY also deliver digit keys. Packs never receive
events for keys they were refused: they cannot take fire, steering or chat.

### Menu keys and key capture

A pack menu driven by letters, such as a voice menu (V, then G for Global,
then H for "Hi!"), needs two things the rules above keep from packs: a
letter to open it, and the letters that follow. The client lends them for
a moment, and the player keeps flying.

**The menu key.** `oss.bind_menu_key(name)` binds a key that opens the
pack's menu. It takes every name `bind_key` takes, and also the letters `"A"`
to `"Z"`, one letter per pack. It returns `false` for a name not in the
[key table](#input), a key the client refuses to `bind_key` other than a
letter (so never digits, `Space` or the keypad), a letter another pack
already holds as its menu key, a key an [action](#actions) holds (since
0.19.0), a second letter while the pack holds one
(the same letter again returns `true`), and any letter when the client
allows the pack none.

- The client allows a letter only to a pack the player chose: an optional
  pack, or one the player loaded. It refuses every letter to a pack the zone
  requires, and to a pack whose letter key the player turned off. Such a
  pack falls back to a key that does not type (the Voice Menu pack tries
  `V`, then `F8`).

- A letter menu key is delivered, as `key` events, only while the chat line
  is empty and no pack holds the capture. Otherwise the letter types, as it
  always does. So a player can still type a message, and only a message
  that starts with that letter needs another way in (the pack may offer one:
  see `oss.chat_input` below).
- Any other menu key behaves as a key from `bind_key`.
- The player MAY rebind a pack's menu key, or turn it off, as for any pack
  key; turning a pack's letter key off is enough to stop a letter menu
  catching messages.

**The capture.** `oss.capture_keys()` gives the pack the keys that type: from
then on the client delivers `key` events (down and up) for the letters `"A"`
to `"Z"`, the digits `"0"` to `"9"`, `"Backspace"` and `"Esc"` to the pack
alone. They do not type in the chat line, run the player's macros or act as
game keys. Every other key, flying and firing among them, works as usual.

These hold for `oss.capture_keys` with or without `opts`, for every capture:

- It may be called only while the client is delivering the pack's own `key`,
  `click` or, since 0.19.0, [`action`](#actions) input to `on_ui_event`, as
  for [`oss.chat_input`](#the-chat-line).
  Called anywhere else it is a `runtime` error.
- It returns `false`, and changes nothing, when another pack holds the
  capture, or while a pack's [text field has focus](#focus). Calling it
  again while holding it returns `true`.

**The editing capture** (since 0.17.0). `oss.capture_keys(opts)` takes an
optional table. With `opts.edit` `true` the pack asks for an editing capture,
for a form the player fills in from the keyboard: on top of the keys above,
the client delivers `key` events for `"Enter"`, `"Delete"`, `"Up"`, `"Down"`,
`"Left"` and `"Right"` to the pack alone, and `"Numpad Enter"` as `"Enter"`.
While it holds, those keys do not act as game keys either: no steering, no
thrust, no paging and no chat line. The player's steering waits until the
capture ends, which it does just as a plain capture's does (below), so a pack
that does not need these keys SHOULD NOT ask for them: a menu the player uses
in flight keeps the plain capture.

- `opts` is `nil` or a table, and `opts.edit` `nil` or a boolean; anything
  else is a `runtime` error. `opts.edit` `false` or absent asks for a plain
  capture, as `oss.capture_keys()` does.
- Calling it while the pack holds the capture changes the kind: an editing
  request widens a plain capture and a plain one narrows an editing capture.
  Either returns `true`; a call that asks for the kind already held changes
  nothing.
- A client implementing an earlier version ignores the argument and gives a
  plain capture, so the editing keys never arrive. A pack SHOULD keep a way
  to do everything with the keys of a plain capture (letters and digits).

The capture ends when:

1. the pack calls `oss.release_keys()`, which returns `true` if the pack held
   it and `false` otherwise (and may be called anywhere);
2. the pack calls `oss.chat_input`: the line takes the keys back;
3. the player presses `Esc`: the pack receives that key down, then the
   capture ends;
4. **four seconds** of host time pass without a key down delivered to the
   pack (only the captured keys count, those of an editing capture among
   them: other keys and clicks do not keep a capture alive);
5. the player presses a key that types and is not captured (`Space`, a
   punctuation mark, a character from an input method): the player is
   writing a message;
6. the player leaves the arena, or the client opens one of its own menus or
   dialogs;
7. the pack stops.

In cases 3 to 6 the pack then receives `{ kind = "release", reason = why }`,
with `why` `"esc"` (case 3), `"idle"` (4), `"typing"` (5) or `"client"` (6),
so it can close its menu. It never holds the capture past one of these, so a
stuck pack cannot keep the player's keyboard.

The `esc` and `typing` events are the player's own keys: during them
`oss.chat_input` is allowed. After a `typing` event the key that ended the
capture goes on to the chat line, after any text the pack put there, so a
pack that hands back what it took (`oss.chat_input("vs")`) leaves the line as
the player typed it ("vs " and on). A pack whose menu key is a letter SHOULD
do so: when the player types a key that leads nowhere in its menu, and on a
`typing` release, it hands everything typed since the menu key back to the
chat line. Then the only message a letter menu can catch is one whose first
letters spell a whole path to a line (with the Voice Menu pack, "vgo" says
"Oops!");
the player can turn the pack's letter key off.

### Actions

Since 0.19.0. A pack may offer **actions**, such as "Use Capacitor Bank":
named things the player can do, which the player binds to keys in the
client's own key map like any game key. A pack that only needs a fixed key
uses `oss.bind_key`; an action is for a key the player chooses.

`oss.action(id, opts)` declares an action, or updates one already declared:

- `id` is 1 to 32 characters, each a lower-case ASCII letter, a digit, `_`,
  `.` or `-`;
- `opts` is a table: `label`, 1 to 40 characters, required, the name the
  key map shows; `group`, 1 to 24 characters, optional, a heading it is
  shown under, such as `"Abilities"`; and `key`, optional, a key name from
  the [key table](#input), the key the pack suggests. A character is a
  Unicode code point of UTF-8 text, and neither `label` nor `group` may
  hold a control character (U+0000 to U+001F, U+007F to U+009F).

A wrong type is a `runtime` error, as in every function: an `id` that is
not a string, `opts` that is not a table, or a `label`, `group` or `key`
that is present but not a string. `oss.action` returns `false`, and declares
nothing, for a value of the right type that is out of range: an `id` not as
above, a missing or empty `label`, a `label` or `group` too long, not UTF-8
or holding a control character, a `key` not in the key table, or a 33rd
action. A pack has at most 32 actions declared at once; a removed one does
not count.

Declaring an id that is declared already updates its label, group and
suggested key, and keeps its binding, bound or not: the new suggestion is
used only the next time the action is declared with no binding of the
player's saved. `oss.remove_action(id)` removes one, returning `true` if it
was declared: it no longer fires, and its key is free for others, until it
is declared again. `oss.action_key(id)` returns the key an action is bound
to now, or `nil` when it is unbound, removed or never declared. For both,
an `id` that is not a string is a `runtime` error. Actions can be declared
and removed at any time, as a hull gains or loses an ability. When a pack
stops, is disabled or is [reloaded](lua-sandbox.md#reload), none of its
actions is declared any more and their keys are free; a reloaded pack
declares its own again.

When an action is declared, its key is, in this order:

1. the player's own binding for it, saved before, when there is one: a key,
   or none if the player unbound it. If another holder (below) has that key
   now, the action is unbound this time, and the binding stays saved: no
   key has two holders. So where two saved bindings meet on one key, the
   action declared first keeps it;
2. otherwise the suggested `key`, when `oss.bind_key` would take it (not a
   key the client refuses, as [Input](#input) says) and no other holder has
   it. The client then saves it as the player's binding;
3. otherwise none: the action is unbound. A suggestion never takes a key
   from anything that holds it.

A key's **holders** are the game's own keys, every pack's keys from
`oss.bind_key` and menu keys, and every pack's declared actions. Since
0.19.0 `oss.bind_key` and `oss.bind_menu_key` return `false` for a key an
action holds, so a pack cannot take a key from an action either.

The player binds and unbinds actions in the client's key map, which SHOULD
list them under the pack's name and, within it, their `group`, beside the
game's own keys:

- The client refuses for an action every key it refuses `oss.bind_key`,
  other than one that only an action holds, whatever the player asks, and a
  key that a holder other than an action has: the player frees that key
  first.
- When the player binds an action to a key another action holds, of this
  pack or another, or binds a game key or a pack's key to it, the player
  wins: the action that held the key becomes unbound, and its saved
  binding becomes unbound too.
- Each action whose key changes receives `{ kind = "rebind", id = id, key =
  name or nil }`, so the pack can show the key, for example on its button:
  first the one that lost the key, then the one that took it.
- The client saves the player's bindings on the player's machine, per zone
  and pack as [saved data](#saved-data) is, and per action id, and never
  sends them. They are kept when an action is removed, so one declared
  again comes back on the player's key. It MUST keep at most 64 per pack in
  a zone. Declaring an action, for the first time or again, counts as using
  its binding, and the binding of an action that is declared now is never
  dropped. When a binding beyond 64 is to be kept, the client drops the one,
  among actions not declared now, whose action was declared longest ago. A
  pack declares at most 32 actions at once, so there is always one to
  drop.

When the player presses an action's key, the pack receives `{ kind =
"action", id = id }`: on the press only, not while the key is held, nor
when it is let go. As for the game's own keys, no `action` event comes
while the chat line is open, a [text field](#focus) has focus, or a menu
or editor of the client's that takes keys is open. The client delivers it
as it delivers a press of a key bound to the pack, so during it the pack
may call [`oss.chat_input`](#the-chat-line) and
[`oss.capture_keys`](#menu-keys-and-key-capture), and the next
`on_draw_hud` may give a field [focus](#focus).

### Selecting a ship

The player can select one ship the client shows. A click on a ship drawn on
screen or on the radar selects it; a click that hits nothing clears the
selection. Clicks go first to the client's own interface and to the packs'
buttons, so a click that one of those takes selects nothing. The client's own
keyboard selection (the list of players beside the radar, for example) selects
in the same way.

Only a player in `oss.visible_players()` can be selected: a ship the client
does not show (cloaked, out of radar range, in another arena) cannot be, so
selection reveals nothing. When the selected player is no longer shown, the
selection clears. The player may select their own ship.

- `oss.selected()` returns the selected player's `pid`, or `nil` when nothing
  is selected.
- When the selection changes, every pack that defines `on_ui_event` receives
  `{ kind = "select", pid = pid }`, with `pid` `nil` when the selection
  cleared. Selecting the player already selected is not a change.

The selection is the client's, one for all packs. A pack cannot set it.

### The chat line

`oss.chat_input(text)` puts `text` in the player's chat line, replacing what
it held, with the cursor at the end, and opens the line if it was closed. It
never sends: the player reads the line and presses Enter, or changes it, or
closes it. It returns `true`.

- It may be called only while the client is delivering the pack's own `key`,
  `click` or, since 0.19.0, [`action`](#actions) input to `on_ui_event` (so
  only in answer to the player). Called
  anywhere else, including from a hook that calls `on_ui_event` itself, it is
  a `runtime` error.
- It ends the pack's [key capture](#menu-keys-and-key-capture), if it held
  one, with no `release` event. A letter menu can hand a letter it does not
  know to the chat line this way, so a player who opened it by mistake while
  typing loses nothing.
- `text` is at most 250 bytes; more is a `limit` error.
- A control character (a byte below `0x20`, or `0x7F`) in `text` is a
  `runtime` error.

A pack uses it to start a message for the player, such as `:name:` for a
private message: the player still decides whether it is sent.

## Saved data

A pack keeps a small key-value store on the player's machine that survives
reloads, leaving the zone and restarting the client. It is per zone and per
pack: the same pack in another zone, and every other pack, see none of it.
The zone is the address and port the client connects to; the pack is its
name, so a new version of the pack keeps the data.

- `oss.save(key, value)` stores `value`, a string or a number, under `key`;
  `nil` deletes. `oss.load(key)` returns what was saved, with its type, or
  `nil`.
- Keys are strings of 1–64 bytes. Any other key, or a value of another type,
  is a runtime error.
- A pack's keys and values together are at most 16 KiB (16384 bytes): each
  key and string counts its bytes, each number counts 8. A `save` that would
  go over returns `false` and changes nothing.
- Saved data MUST survive the pack's unload and a client restart. A client
  crash MAY lose the saves of its last few seconds.
- The player can see each pack's size and clear its data in the client's
  pack list. The zone never sees the store unless the pack sends it.

## Pack settings

A zone keeps settings for each pack in each arena, which its staff change in
game and every player running the pack in that arena receives
([pack settings](pack-settings.md)). A race keeps its gates there, a game its
ring, a shop its stock. Saved data is the player's own; settings are the
zone's, the same for everyone in the arena.

- `oss.settings()` returns a table of key to value, both strings, copied: the
  settings the client holds for this pack in this arena. An empty table means
  the zone keeps settings but has none for this pack here. `nil` means the
  client holds none: outside an arena, before the zone's settings arrive
  after entering, or in a zone (or a client) without settings. A pack that
  gets `nil` runs on its own defaults and waits for `on_settings`.
- `oss.can_configure()` returns `true` while the zone says this player may
  change this pack's settings in this arena, otherwise `false`. Use it to
  offer a setup mode; the zone checks every change itself.
- `oss.configure(changes)` asks the zone to change the settings. `changes` is
  a table of key to a string, which sets the key, or `false` or `""`, which
  deletes it; keys not named stay as they are, and all the changes are made
  together or not at all. It returns `true` when the request was sent, or
  `false` and the first of these reasons that applies, sending nothing:
  - `"unavailable"`: `oss.settings()` is `nil`;
  - `"denied"`: `oss.can_configure()` is `false`;
  - `"busy"`: an earlier `oss.configure` of this pack has no answer yet;
  - `"invalid"`: `changes` is empty, or a key breaks the
    [key rule](pack-settings.md#limits) (1–32 bytes of `a`–`z`, `0`–`9`,
    `.`, `_`, `-`);
  - `"too_large"`: a value is over 8192 bytes, or the settings after the
    change would have more than 64 keys or more than 16384 bytes of keys and
    values.

  A `changes` that is not a table, a key that is not a string, or a value
  that is not a string or `false`, is a runtime error. The change is made
  against the settings the client holds: if another change reached the zone
  first, the zone refuses this one as `"stale"`.
- `on_configured(ok, reason)` is called once for each request sent: with
  `true` when the zone made the change, or `false` and the reason: `"denied"`,
  `"stale"`, `"too_large"`, `"invalid"`, `"unavailable"`, `"busy"`, or
  `"timeout"` when no answer came within 10 seconds of host time. Leaving the
  arena ends the wait with `"unavailable"`. After a change is made, the new
  settings arrive first: `on_settings` is called before `on_configured(true)`.
  A change that changes nothing (every value already set, every deleted key
  already absent) is `true` with no new settings. `"stale"` means another
  change reached the zone first, and the settings it made have already
  arrived: `oss.settings()` holds them, so a pack can look again and retry.
- `on_settings()` is called when settings from the zone have arrived and
  what `oss.settings()` or `oss.can_configure()` returns has changed. It is
  not called on leaving the arena, where the settings are dropped
  (`on_arena_leave` tells the pack).

Values are written by the zone's staff through any version of the pack, so a
pack checks what it reads and skips what it cannot use. Put a format version
in what you write ([versions](pack-settings.md#versions)).

A client that predates this section has no `oss.settings`: a pack meant to
run there checks `if oss.settings then` before using it.

## Look

A pack that declares a [look](pack-format.md#look), `[[setting]]` and
`[[variant]]`, reads it here as values the client has already checked and
resolved, and redraws when one changes. The zone's staff, or an arena's
owner, set the look for an arena through the zone; the zone stores each
value as the setting's `look.<key>` in the pack's [settings](#pack-settings),
in its [text form](pack-format.md#look-values). A player may override a
setting with `player = true` for themself, for readability, in the client's
own page for the pack.

- `oss.look()` returns a new table, key to value, with an entry for every
  look setting the pack loaded, in these shapes:

  | Type | Lua value |
  |---|---|
  | `color` | a string, `"#RRGGBB"` or `"#RRGGBBAA"`, upper case |
  | `text` | a string |
  | `int`, `volume` | an integer |
  | `number`, `scale` | a number |
  | `bool` | a boolean |
  | `choice`, `variant` | the id, a string |
  | `anchor` | a table `{ anchor = "br", dx = -16, dy = 8 }` |

  A `per_team` setting's value is a list of its values, `[1]` for team 0. A
  pack without look settings, or whose `[[setting]]` was refused, gets an
  empty table.
- **Each value is resolved** from the first of these that gives a valid
  value of the setting, as pack-format's `read_look_value` reads one:
  1. the player's override, only for a setting with `player = true`;
  2. `look.<key>` in the pack's settings, when the client holds settings;
  3. the setting's `default`.

  A value that is not valid is skipped, never an error, so a pack never sees
  one, whoever wrote it and whichever version of the pack it was written for.
- `on_look(changed)` is called when what `oss.look()` returns has changed:
  after settings arrive, after the settings are dropped on leaving the arena
  (the values fall back to the overrides and defaults), and after the player
  changes or clears an override. `changed` is a list of the keys whose value
  changed, in the order of the manifest's `[[setting]]`. It is not called at
  load: a pack reads `oss.look()` in `on_load`. When settings arrive and
  `on_settings` is called too, `on_settings` comes first.
- `oss.variant_path(set, file)` returns the path of `file` in the variant
  chosen for `set`, for `oss.read`, `ui.image` or `oss.sound`: the variant's
  `dir`, `/` and `file`, when the pack has that file. Otherwise, the default
  variant's (the set's first), when the pack has that file; otherwise
  `nil`. The variant chosen for a set is the value of the first look setting
  of type `variant` whose `from` is the set, or the set's default when none
  is. `set` must be a set the pack loaded and `file` a non-empty string, or
  it is a runtime error; a `file` that is not a [pack
  path](pack-format.md#paths) gives `nil`.
- **The player's overrides** are the player's own: the client keeps them on
  the player's machine, per zone and pack as [saved data](#saved-data) is
  but apart from its 16 KiB, never sends them, and keeps them across
  versions of the pack, ignoring one that is no longer a valid value. The
  client gives the player a page for each pack with a setting with
  `player = true`, offering only those settings, and a way to clear them all
  ("Reset to the zone's look").

`look.` keys are the zone's, as `feature.` keys are: the zone refuses an
`oss.configure` that names one as `"denied"`
([zone keys](pack-settings.md#zone-keys)).

A client that predates this section has no `oss.look`: a pack meant to run
there checks `if oss.look then`, and otherwise draws its defaults.

## Lifecycle

A pack starts when it is loaded (on connect, or after download) and stops when
the player leaves the zone, the pack is disabled, or the client unloads it.
Disabling follows the [sandbox rules](lua-sandbox.md#overruns-and-disabling):
the pack stops drawing and sending, the player keeps flying, and the client
says which pack stopped and why.

## Example: Voice Menu

The Voice Menu pack's script, in full: F3 opens a menu, a digit or a click
requests a clip, and a `PLAY` message from the server plays it. Its messages
are defined on the [Voice Menu](voice-menu.md) page.

```lua
-- example.voice-menu
local OPEN, N = false, 3
local MSG_REQ, MSG_PLAY = 0x01, 0x02
local CLIPS = { 'sounds/clip1.wav', 'sounds/clip2.wav', 'sounds/clip3.wav' }

function on_load() oss.bind_key('F3') end

local function request(id)
  if id >= 1 and id <= N then oss.send(string.char(MSG_REQ, id)) end
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == 'F3' and ev.down then
    OPEN = not OPEN
  elseif OPEN and ev.kind == 'key' and ev.down and ev.key >= '1' and ev.key <= '3' then
    request(tonumber(ev.key))
  elseif ev.kind == 'click' and ev.id and ev.id:find('^clip:') then
    request(tonumber(ev.id:sub(6)))
  end
end

function on_draw_hud(ui)
  if not OPEN then return end
  ui.panel(20, 80, 240, 120, { title = 'Voice' })
  for i = 1, N do
    ui.button(28, 88 + i * 28, 200, 24, i .. '  clip ' .. i, { id = 'clip:' .. i })
  end
end

function on_ext(payload)
  if #payload >= 2 and payload:byte(1) == MSG_PLAY then
    local clip = CLIPS[payload:byte(2)]
    if clip then oss.sound(clip, 1.0) end
  end
end
```

## Operations

The [`run`](lua-sandbox.md#operations) operation with `profile` `"client"`.
`host` is the test client's state:

| Member | Meaning |
|---|---|
| `pack_idx` | The pack index the host stamps on sends. |
| `me` | The table `oss.me()` returns, or `null`. The host passes only the fields this page lists. |
| `visible_players` | The list `oss.visible_players()` returns, with only the fields this page lists. |
| `arena_name` | What `oss.arena_name()` returns. |
| `sounds` | The pack's sound paths, for `oss.sound` and `oss.music`. |
| `reserved_keys` | Keys `oss.bind_key` refuses, besides `Esc`, `Enter`, `Tab`, `Shift`, `Ctrl` and `Alt`, which it always refuses. |
| `keys_taken` | Optional, since 0.19.0: keys other holders have, the game's other keys and other packs', which an [action](#actions) cannot be bound to. Absent means none. |
| `action_keys` | Optional, since 0.19.0: the player's saved [action](#actions) bindings at start, an object of action id to a key name, or `null` for one the player unbound. Absent means none. |
| `store` | Optional: the pack's saved data at start, an object of strings and numbers. Absent means empty. |
| `commands` | Optional: the list `oss.commands()` returns at start, in its order. Absent means empty. |
| `walls` | Optional: a list of `[tx, ty]` tiles that stop a ship. Absent or `null` means the host has no map. |
| `selected` | Optional: the `pid` selected at start, or `null` (absent means `null`). A `pid` not in `visible_players` means `null`. |
| `files` | Optional: the pack's files `oss.read` can return, an object of path to text. Absent means none. |
| `menu_keys_taken` | Optional: letters other packs hold as menu keys. Absent means none. |
| `letter_menu_key` | Optional, default `true`: whether the client allows the pack a letter as its menu key. |
| `api_version` | Optional, default 1: the manifest's `api_version`, 1 or 2. |
| `images` | Optional: the pack's images, an object of path to `[width, height]` in pixels. Absent means none. |
| `glyph_width` | Optional, default 8: the test host's font is this many units wide for every character, so `text_width` is it times the number of characters. |
| `players` | Optional, API 2: the list `oss.players()` returns. Absent means empty. |
| `flags` | Optional, API 2: the list `oss.flags()` returns. Absent means empty. |
| `balls` | Optional, API 2: the list `oss.balls()` returns. Absent means empty. |
| `scores` | Optional, API 2: what `oss.scores()` returns. Absent means `{ "teams": {} }`. |
| `hidden` | Optional, API 2: things the test client knows but does not show, a list of `{ "kind": "player" \| "flag" \| "ball", ... }` with the fields of that kind's entry. None of them may appear in any result: a hidden player is not in `visible_players()`, and its position and ship are nowhere, though its `players` entry (the stat box) stays. |
| `windows` | Optional, API 2: the window places the client remembers at start, an object of window `id` to `[x, y]`. Absent means none. |
| `chat_open` | Optional, API 2, default `false`: whether the chat line is open at start. A field's click closes it and `oss.chat_input` opens it. |
| `settings` | Optional: the [pack settings](#pack-settings) the client holds at start, `{ "revision", "entries", "can_configure" }` with `entries` an object of key to value. Absent or `null` means none held. |
| `hud_style` | Optional, since 0.22.0, default `false`: the pack runs as a [HUD style](#hud-styles). The functions a style lacks are `nil`. No step calls a hook outside the nine a style has: such a `call` or `game` step's outcome is empty values with no effects, as for a hook that is not defined, though a `commands` game step still changes the list `oss.commands()` returns. `oss.burst` refuses the `"world"` and `"under"` layers. |
| `look` | Optional: the pack's [look](#look), `{ "settings", "variants", "files", "overrides" }`. `settings` and `variants` are as pack-format's `load_look` gives them; `files` is the list of the pack's file paths; `overrides` is the player's overrides at start, an object of key to a value in `load_look`'s form of a default. Absent means the pack has no look and no overrides. |

The load step runs the main chunk, then `on_load`, then `on_arena_enter` with
`arena_name` when that is not `null` ([starting inside an arena](#hooks)); its
outcome carries the main chunk's values and the effects of all three. A
`reload` step does the same after the old `on_unload`. Effects,
besides `print`:

- `{ "send": { "pack_idx", "payload_hex" } }`
- `{ "sound": { "asset", "volume", "x", "y" } }`, with `null` for no position.
  In an API 2 pack it also has `pitch` and `key` (`null` for no key), in both
  of `oss.sound`'s forms, with the defaults filled in.
- `{ "stop_sound": { "key" } }` for each `oss.stop_sound` call (API 2).
- `{ "music": { "asset", "volume", "loop", "fade", "crossfade" } }` for an
  `oss.music` call that returned `true` (API 2), with the defaults filled in
  and `asset` `null` for a stop.

  The test host plays nothing and has no screen, so the effect's `x, y` is
  the place the pack gave, before the client holds it to the screen. Whether
  a sound is still playing, the 16-voice limit, the sound limits and
  decoding give no effects.
- `{ "ui": { "op", ... } }` with `op` `"panel"` (`x, y, w, h, title`), `"text"`
  (`x, y, text, color, align`), `"button"` (`x, y, w, h, label, id`),
  `"image"` (`asset, x, y, w, h`), `"rect"` (`x, y, w, h, color, fill`) or
  `"line"` (`x1, y1, x2, y2, color`), and `null` for absent options.
  `text_width` and `from_world` draw nothing and give no effect.
- In an API 2 pack every `ui` effect also has `style`: an object of the
  [API 2 options](#more-options) given that apply to its function, and no
  others, normalised. A hex colour, in `color` or `tint`, is lower case
  `"#rrggbbaa"` (`"ff"` added to six digits); a name stays a name.
  `pivot` and `src` are lists; `from` and `pulse` are objects of the members
  given. `count` is not rounded here, since it is no drawing option.
  `image_size` draws nothing and gives no effect. An API 1 pack's effects
  have no `style`.
- `{ "burst": { "layer", "x", "y", "image", "count", "speed", "angle",
  "life", "scale", "alpha", "color", "blend", "drag", "gravity" } }` for an
  `oss.burst` that returned `true`, every member filled in with its default,
  pairs as two-number lists, `count` rounded down and colours normalised as
  above.
- Since 0.20.0, `{ "ui": { "op": "item_row", "icon", "x", "y", "w", "h",
  "count", "cooldown", "id", "style" } }` for each [item row](#item-rows)
  drawn, with the row's rect, the options as given and `null` for absent
  ones, and `style` `{}`. A `nil` row gives no effect.
- [Widgets](#widgets-api-2) are `ui` effects too, each with `style` and
  `null` for absent options:
  - `"window"`: `id, x, y, w, h, title, draggable, closable, collapsible,
    collapsed`, with `x, y` where the window is drawn (a remembered or
    dropped place, or the pack's) and the booleans filled in;
  - `"toggle"`: `id, x, y, label, on`;
  - `"slider"`: `id, x, y, w, value, min, max, step`, with `value` held to
    the range and step and the rest filled in;
  - `"input"`: `id, x, y, w, text, max, placeholder, focused`, with `text`
    cut to `max` characters and `focused` whether the field has focus once
    drawn;
  - `"list"`: `id, x, y, w, h, items, selected`, with each row an object
    `{ text, color, icon }`, `color` normalised as above (default
    `"white"`).

  A widget's `style` holds only the [widget style](#widget-style) options.
- `{ "chat_input": { "text" } }`
- `{ "action": { "id", "label", "group", "key" } }` (since 0.19.0) for each
  `oss.action` that returned `true`, with `group` `null` when absent and
  `key` the key the action is bound to after it, or `null`; and
  `{ "remove_action": { "id" } }` for each `oss.remove_action` that
  returned `true`.
- `{ "configure": { "base", "changes" } }` when `oss.configure` sends a
  request: the revision held, and an object of key to the new value, or
  `null` for a delete (`false` and `""` alike).
- `{ "capture_keys": {} }` when `oss.capture_keys` takes a plain capture or
  narrows an editing one, and `{ "capture_keys": { "edit": true } }` when it
  takes an editing capture or widens a plain one (0.17.0); and
  `{ "release_keys": {} }` when the capture ends by `oss.release_keys`,
  `oss.chat_input` or the `release` game step. A call that changes nothing
  (already held, not held) gives no effect.

A `call` step to `on_ui_event` whose argument has `kind` `"key"` or `"click"`
is the host delivering that input, so `oss.chat_input` is allowed during it;
so is a `press` game step that delivers an `action` event (since 0.19.0).
Any other call, and any call the script makes itself, is not. A `call` step
to `on_ui_event` with `kind` `"key"`, for a key the pack has bound (with
`oss.bind_key`, or as its menu key while no capture is held), `down`
`true`, and that key not already down from an earlier step without a step
with `down` `false` between (a repeat), is the one input that allows
`focus = true`: the next `call` step to `on_draw_hud` may give a field
focus. Since 0.19.0 a `press` game step that delivers an `action` event
allows it too. No other step allows it,
`click`, `widget` and `focus` steps among them.

**The test host's widget sizes.** A window's title bar is 16 units tall and
its frame 4 wide, so its content box is `x + 4, y + 20, w − 8, h − 24`, a
size below 0 being 0. A toggle is `24 + text_width(label)` wide and 16 tall,
a slider `w` wide and 16 tall, and a field `w` wide and 20 tall. The host
holds a dropped or remembered window place to the HUD of the last
`on_draw_hud` call: `x` between `32 − w` and `width − 32`, and `y` between 0
and `height − 16`. A widget takes no clicks, so `widget` and `focus` steps
on it deliver nothing, when its `alpha` is below 0.05 or it is past half of
that HUD's area ([the player's way past](#widgets-api-2)).

A drawing context in a step's arguments, `{ "ui": {...} }`, has `width`,
`height` and `scale`, and optionally `refs`: the
[HUD places](#the-games-hud-places) `ui.ref` returns, an object of name to
`[x, y]` in HUD units (`[x, y, half_width]` for `"energy_below"`). A name it
does not give is, for the test host, `[0, 0]`, except `"center"`
`[floor(width / 2), floor(height / 2)]`, `"bottom_right"` `[width, height]`
and `"energy_below"` `[floor(width / 2), 28, 240]`. It also has, for
`from_world`, `camera_x`, `camera_y` and `zoom`:
the world pixel at the centre of the context, and HUD units per world pixel.
`from_world(x, y)` on a HUD context returns
`(x - camera_x) * zoom + width / 2` and `(y - camera_y) * zoom + height / 2`.
The context passed to `on_draw_world` is a world context, whose
`from_world` returns its arguments.

Since 0.20.0, for [item rows](#item-rows), a HUD context may also have:
`items`, the `items` slot's rect as drawn this frame, `{ x, y, w, h, row }`,
wherever the player or a pack put it, or `null` while the client draws no
item column (absent: `{ x = sx - fw, y = sy, w = fw, h = 0, row = false }`,
with `sx, sy` the context's `specials_bottom` and `fw` the frame's width);
`item_frame`, the item frame's `[w, h]` as drawn this frame, at the
`items` slot's scale (default `[24, 25]`); `rows_before`,
the rows earlier packs drew this frame (default 0); and `chat`, the shown
`chat` slot's rect `{ x, y, w, h }` (absent: when `refs` gives `chat_top`,
the rect from it to the context's bottom right corner, and otherwise no chat
lines).

In `visible_players`, an entry may carry the API 2 fields `on_screen`,
`rotation` and `label`. The host gives `rotation` and `label` to an API 2
pack only for an entry with `on_screen` `true`, and gives an API 1 pack none
of the three.

The [`game` step](lua-sandbox.md#operations) gives the client a game event,
as its game code would receive it. The host applies the rules in
[Game events](#game-events) and [Commands](#commands), and calls `on_kill`,
`on_chat` or `on_commands` if the event is delivered. The step's outcome is that call's outcome. If the event is not
delivered, or the hook is not defined, the outcome is empty values with no
effects.

- `{ "game": "kill", "data": { "killer", "killed", "bounty", "flags" } }`.
  The players are full player tables, `x` and `y` included. The host drops
  the position before calling the hook.
- `{ "game": "goal", "data": { "freq", "pid" } }` and
  `{ "game": "flag_victory", "data": { "freq", "points" } }` (API 2): the
  host calls `on_goal` or `on_flag_victory` in an API 2 pack; in an API 1
  pack nothing is delivered.
- `{ "game": "commands", "data": { "commands" } }`: the client's command
  list is now `commands`, in the shape and order `oss.commands()` returns.
  If it differs from the list the host held, the host calls `on_commands`;
  otherwise nothing is delivered.
- `{ "game": "select", "data": { "pid" } }`: the player selected the player
  `pid` (a click or the client's own keyboard selection), or cleared the
  selection (`null`). A `pid` not in `visible_players` clears it. If the
  selection changed, the host calls `on_ui_event` with the `select` event;
  otherwise nothing is delivered.
- `{ "game": "release", "data": { "reason" } }`: the client ended the pack's
  key capture, `reason` being `"esc"`, `"idle"`, `"typing"` or `"client"`
  (absent means `"client"`). If the pack held it, the host ends it and calls
  `on_ui_event` with the `release` event (during which `oss.chat_input` is
  allowed for `"esc"` and `"typing"`); otherwise nothing is delivered.
- `{ "game": "settings", "data": { "settings" } }`: settings from the zone
  arrived, `settings` in the shape of the host's `settings`, or `null` when
  the client drops them (leaving the arena). The host holds them from then
  on. If they are not `null` and differ from what it held (revision,
  entries or `can_configure`), it calls `on_settings`. If they are `null`
  and a request is waiting, it ends the wait and calls
  `on_configured(false, "unavailable")`. Then, if what `oss.look()` returns
  changed, it calls `on_look`. Otherwise nothing is delivered.
- `{ "game": "look_override", "data": { "key", "value" } }`: the player
  set an override of the look setting `key` to `value`, in `load_look`'s
  form of a default, or cleared it (`null`). The host keeps it, valid or
  not, and calls `on_look` if what `oss.look()` returns changed; otherwise
  nothing is delivered.
- `{ "game": "configured", "data": { "status" } }`: the zone answered the
  request waiting, `status` being `"ok"` or a reason, or `"timeout"`. With a
  request waiting, the host calls `on_configured` (`true`, or `false` and
  the reason) and allows a new request; otherwise nothing is delivered.
- `{ "game": "widget", "data": { "id", "action", ... } }` (API 2): the
  player used the widget `id` that the pack's last `on_draw_hud` run drew.
  The host calls `on_ui_event` with the event below. If no widget of that
  `id` was drawn, the action does not fit it, or it changes nothing, nothing
  is delivered.

  | `action` | Widget | Event |
  |---|---|---|
  | `"switch"` | toggle | `change`, the opposite of `on`. |
  | `"slide"`, with `value` | slider | `change`, `value` held to the range and step; nothing if that is the value drawn. |
  | `"type"`, with `text` | field with focus | `change`, `text` with control characters removed and cut to `max`; nothing if that is the text drawn. |
  | `"enter"` | field with focus | `submit` with the text drawn; the field loses focus. |
  | `"pick"`, with `index` | list | `pick`, for an `index` from 1 to the number of rows. |
  | `"drop"`, with `x` and `y` | `draggable` window | `move` with the place held to the HUD; the window is drawn there, and remembered, until the pack draws it at a different `x, y`. |
  | `"close"` | `closable` window | `close`. |
  | `"collapse"` | `collapsible` window | `collapse`, the opposite of `collapsed`. |
- `{ "game": "focus", "data": { "id" } }` (API 2): the player clicked the
  field `id` that the last `on_draw_hud` run drew. It takes focus, closing
  the chat line and ending a key capture (with the `release_keys` effect),
  and the host calls `on_ui_event` with `{ kind = "focus", id, value = true }`.
  With `id` `null` the player pressed Esc or clicked elsewhere: a field with
  focus loses it, and the host calls `on_ui_event` with `value = false`.
  Otherwise nothing is delivered.
- `{ "game": "press", "data": { "key" } }` (since 0.19.0): the player
  pressed `key`. If one of the pack's declared [actions](#actions) is bound
  to it, and the chat line is not open and no field has focus, the host
  calls `on_ui_event` with `{ kind = "action", id }`; otherwise nothing is
  delivered.
- `{ "game": "rebind", "data": { "id", "key" } }` (since 0.19.0): the
  player bound the declared action `id` to `key`, or unbound it (`null`).
  If the action is declared, is not already bound to `key`, and `key` is
  `null` or one the client allows for an action that no holder other than
  an action has, the host binds it and saves it as the player's binding.
  If another of the pack's actions held `key`, that one becomes unbound,
  saved as unbound, and the host first calls `on_ui_event` with `{ kind =
  "rebind", id = its id }`. Then it calls `on_ui_event` with `{ kind =
  "rebind", id, key }`, the step's outcome being both calls'. Otherwise
  nothing is delivered.
- `{ "game": "key_taken", "data": { "key" } }` (since 0.19.0): the player
  bound a game key, or another pack's key, to `key`, which other holders
  have from then on. If one of the pack's actions held it, that action
  becomes unbound, saved as unbound, and the host calls `on_ui_event` with
  `{ kind = "rebind", id }`; otherwise nothing is delivered.
- `{ "game": "hud_state", "data": { "timer_ms", "timer", "running", "up", "pack" } }`
  (since 0.24.0, API 2): a `HUD_STATE` arrived for a game HUD pack, at the
  step's host time, with that clock and those flags. `pack` is that pack's
  id; absent, it is `"game"`. The host holds it for
  [`oss.game_clock()`](#the-game-clock). Nothing is delivered.
- `{ "game": "hud_timer", "data": { "op", "id", "pack", ... } }` (since
  0.24.0, API 2): a `HUD_TIMER` arrived for the pack `pack` (absent,
  `"game"`) at the step's host time: `op` `"set"` with `ms`, `total_ms`,
  `running`, `label` and `freq` (`null` for everyone), or `"clear"`. The host
  holds it for [`oss.arena_timers()`](#the-game-clock). Nothing is
  delivered.
- `{ "game": "hud_drop", "data": { "reason", "pack" } }` (since 0.24.0,
  API 2): `reason` `"arena"`, the player left the arena; or `"stopped"`, the
  game HUD pack `pack` (absent, `"game"`) stopped. `pack` is ignored when
  `reason` is `"arena"`. The host drops what [The game
  clock](#the-game-clock) says each drops. A later `hud_state` or
  `hud_timer` for a pack that stopped means that pack runs again. Nothing is
  delivered.
- `{ "game": "chat", "data": { "kind", "from", "text" } }`. `kind` is any of
  the client's message kinds: `"public"`, `"team"`, `"freq"`, `"arena"`,
  `"private"`, `"remote"`, `"channel"` or `"moderator"`. `from` is a player
  table or `null`. A message the player sent has `from` equal to `me`.

### The `hud_slots` operation

`hud_slots` works out, for one client, where every [HUD slot](#hud-slots-api-2)
is, whether it is shown and who has it, and whether each pack's request got
its slot, through a series of states. Its input:

| Member | Meaning |
|---|---|
| `screen` | `{ w, h }`: the HUD's size in whole HUD units. |
| `classic` | Each slot in the table's classic rect, `{ x, y, w, h }`, as the client draws it. `radar` also has `text`, `[dx, dy]`: where `radar_text` is from the radar's top right. `chat` also has `line`, the height of one chat line. |
| `refs` | Optional: `ui.ref` names to report. |
| `states` | A list of states, in the order they happen. |

Each state:

| Member | Meaning |
|---|---|
| `pack_slots` | The zone's `HUD_POLICY` `pack_slots`, or `null` when the zone sent none. |
| `packs_on` | "Let packs change my HUD". |
| `pins` | The player's pins: slot name (`<pack id>:<name>` for a panel) to `{ place?, size?, row?, hidden? }`. `place` is a look anchor; `size` is the slot's size fields, or `{ w, h }` for a panel. A pin present with none of these still holds the slot for the player. |
| `claims` | The packs' requests, in the order the packs load: `{ pack, rank, name, how }`, `rank` `"required"`, `"style"` or `"pack"`, `how` as `oss.hud_take` takes it. At most one per pack and slot. |
| `panels` | The packs' panels, in the order the packs load and then the order they were added: `{ pack, name, size, min?, max?, place, frame? }`, sizes as `{ w, h }`. |

The result is `{ results }`, one per state:

| Member | Meaning |
|---|---|
| `slots` | Every slot in the table, in its order, then every panel, in input order, to `{ x, y, w, h, shown, by }`. `by` is `"classic"`, `"player"` or `"pack"`. A slot in the table owned by a pack has `pack`, the owner's id, and `draw`, its `how.draw`. A panel always has `pack`, its pack's id, whatever its `by`: a pinned panel is still its pack's. `row` is `true` on a turned column, and `frame` is on a panel with a frame. A panel's `by` is `"pack"` unless the player pinned it. |
| `claims` | Each claim, in input order: `{ pack, name, got }`, with `why` when `got` is `false`. |
| `events` | From the second state on: the `on_hud_slot` calls the change makes, in claim order, `{ pack, name, kind, why? }`, for each claim in both states whose `got` changed. |
| `refs` | With `refs` in the input: each name to `[x, y]`. |

Vectors `hud-slots.json`. The reference resolver, `tools/hud_slots.py`, writes
their results.

### The `item_rows` operation

Since 0.20.0. `item_rows` places, in one frame, the [item rows](#item-rows)
a pack's last `on_draw_hud` run kept, and counts their cooldowns down. Its
input:

| Member | Meaning |
|---|---|
| `ui` | The frame's HUD: `width` and `height`, and `items`, `item_frame`, `rows_before`, `chat` and `refs` as the test host's HUD context gives them for item rows, with the same defaults. |
| `rows` | The rows of the last run, in the order of its calls: `{ icon, count, cooldown, id, returned }`, the options as given or `null`, and `returned` the `[x, y, w, h]` that call returned, or `null` for `nil`. |
| `elapsed` | Seconds since that run, 0 or more. |

The result is `{ rows, rerun }`. `rows` has, for each row in order, `null`
when it is not drawn in this frame, or `{ x, y, w, h, dim, tab }`: its rect,
placed as [Item rows](#item-rows) says; `dim`, whether time is left of its
`cooldown` (`cooldown` less `elapsed` above 0); and `tab`, what its count
tab shows: that time left rounded up to a whole number while `dim`, else
`count`, or `null` for none. `rerun` is whether any row's rect, or `null`,
differs from its `returned`, so that the client runs the hook again. It is
never an error.

## Security considerations

- The pack index is the host's, never the script's.
- Game state is limited to what the client already draws, so a pack is not a
  wallhack: its own ship's full state, other players only where the client
  shows them, and the map the client already has. Game events carry no positions for the same reason.
- Chat events carry only messages that every player they were sent to can
  read: public and arena messages, and team and freq messages, which the
  whole receiving frequency reads. A pack never sees the player's private messages, messages from
  other zones, chat channels, or the commands the player types. A pack can
  send what it reads to its zone, so it must not read what the zone should
  not have.
- Saved data is the pack's own: other packs and other zones cannot read it,
  keys are names rather than paths, and the size cap bounds what a pack can
  write to the player's disk.
- The command list is text from the zone, shown as plain text. A pack can
  read it but never send a command for the player: there is no function that
  sends chat. `oss.chat_input` only fills the chat line, only while the
  player's own key or click is being handled, and the player still presses
  Enter.
- Only a player the client shows can be selected, so the selection reveals
  no one the client hides (cloaked, out of radar range, in another arena).
- Reserved keys keep a pack from firing, steering or chatting for the player.
  An [action](#actions) never gets a key the client refuses packs: its
  suggestion is never bound to one, and the player cannot bind one to it.
  An action never takes a key from the game or from another holder on its
  own: only the player moves a key from one action to another. It fires
  only on the player's own press, never while the player types in the chat
  line or a field.
  A capture takes only letters, digits, Backspace and Esc, ends on Esc, four
  idle seconds or any other key that types, and is started only by the
  player's own key or click, so a pack cannot make the player stop flying.
  An editing capture also takes Enter, Delete and the arrow keys, and so the
  player's steering, but only after the player's own key or click, and it
  ends the same ways: four seconds after the last key the pack took, at the
  latest, the player flies again.
  A letter menu key works only while the chat line is empty, one letter per
  pack, only for a pack the player chose, and the player can turn it off.
  A letter menu does take the letters typed after its key: a pack that hands
  them back (as it SHOULD) loses no message, except one whose first letters
  spell a whole path to a line, which says that line instead. A pack that
  does not hand them back can eat the start of a message that begins with
  its letter; the player sees the menu open and can turn its letter off.
- Pack settings come from the zone and are the same for every player in the
  arena. A pack cannot change them for anyone unless the zone, checking each
  request, lets this player change them.
- `oss.read` reads only the pack's own data files, which the player's client
  already downloaded and checked.
- Send and sound quotas, and the drawing cap, bound what a runaway script can
  do inside its budget.
- API 2's [game state](#game-state-api-2) is held to the same rule: each
  value names where the client already shows it, and things the client knows
  but does not show are absent. A carried ball's position is its carrier's
  drawn one, so it reveals no hidden ship. Name labels are boxes of what is
  drawn, so they reveal nothing either.
- API 2's graphics add no way to see or send anything. Their options only change how the
  pack's own shapes are drawn. Its costs are bounded:
  - the key cap;
  - the particle quota and the cap on live particles;
  - the area cap, the one cap the GPU's work needs, since scale and blending
    can make a few calls costly.
- API 2 runs no code of the pack's on the GPU: no shaders and no blend
  modes beyond normal and add. A pack cannot hang or probe the player's
  graphics driver.
- [Widgets](#widgets-api-2) add no way to see anything: the pack holds
  every value they show. Their input is held to the rules for keys:
  - a field has keys only while it has focus;
  - it takes focus from the player's click on it, or from the pack right
    after a fresh press of one of the pack's bound keys, never while the
    chat line is open. No pack can bind the keys that end focus (Esc and
    Enter) nor Tab, Shift, Ctrl or Alt, a held key's repeats count once, and
    the press that ends focus never counts, so a pack cannot take focus back
    from a player who left its field;
  - it gives focus back on Enter, Esc or a click elsewhere;
  - it takes only the keys the chat line takes, so flying and firing go on;
  - it is outlined and named for its pack, so a pack cannot pass its field
    off as the chat line.

  A pack never receives what the player types in chat. Window places are
  kept on the player's machine apart from the pack's saved data, so they
  reveal nothing to the zone. They are keyed by data, never by path, at
  most 64 a pack, and held to the screen. Widgets cannot keep clicks from
  the game: transparent ones take none, a pack's widgets take clicks over
  at most half the HUD, and the player can hide them all. The widget caps
  bound the work of a runaway hook.
- A pack can imitate the game's audio cues: it can play a recording of
  enemy fire, a warning or a pickup. That could mislead a player about what
  is happening. The limits contain it:
  - a placed sound is held to the screen, so a pack cannot fake a threat
    from behind the player or out of view;
  - pack sounds play under the sound-effects volume, no louder than the
    game's own, and give up their voices to the game's sounds;
  - the player can silence every pack's sounds, apart from the game's, with
    the "Pack sounds" level, and every pack's music with "Allow pack music";
  - starts are capped at 8 a second per pack.

  A pack can still play a convincing cue on screen. Players who do not trust
  a pack's sounds can turn them off.
- Pack audio stays under the player's control. Music plays under its own
  level, which defaults low, mute applies, and a pack cannot learn any of the
  player's levels. Sound starts, voices and music changes are capped, every
  decoded sound is bound by the [sound limits](pack-format.md#sound-limits),
  and music is streamed, so a runaway or hostile pack cannot flood the mixer,
  memory or CPU.
- The hex colours an API 2 pack draws are not the player's palette. A pack
  that shows the game's meanings (teams, warnings) in its own colours can mislead a
  player who changed the palette; packs SHOULD use names for those.
- [HUD slots](#hud-slots-api-2) never take the HUD from the player:
  - The player's pins beat every pack, zone-required ones included.
    "Let packs change my HUD" turns every pack's request off, and "Reset to
    classic" always works. A zone can keep packs off slots, but never keep
    the HUD from going back to classic or keep the player from moving a part.
  - A pack can hide or redraw a part the player needs, such as the energy
    bar. The HUD menu shows who has each part, and the player can take it
    back.
  - Every slot and panel stays on screen, and below the HUD menu and the
    layout editor, which no pack can draw over or take input from. A pack's
    panels are capped at 16 and 1000 units a side, so their placement is
    bounded work.
  - A HUD style has no function that sends anything or reaches the zone, so
    a personal style can change only what the player sees. The player's
    places are kept on their machine and never sent.

## Changes

- **0.24.1**: wording: pack cues share a pack's sound and music limits, and
  an item row's `cooldown` restarts from the value each hook run passes, so
  a pack passes the time remaining. The game clock: a game HUD pack stops
  when it is disabled or unloaded, not when it is reloaded, and a later
  `HUD_STATE` or `HUD_TIMER` (`hud_state` or `hud_timer`) for a stopped pack
  means it runs again; a server refreshes `HUD_STATE` every 5 seconds while
  the mode is running; `hud_drop`'s `pack` is ignored when `reason` is
  `"arena"`.
- **0.24.0**: [The game clock](#the-game-clock): `oss.game_clock()` gives
  the game mode's clock (`seconds`, `up`, `running`) and
  `oss.arena_timers()` the arena's named timers, read by the client from the
  [game-hud](game-hud.md) `HUD_STATE` and `HUD_TIMER` messages its game HUD
  pack is sent, for every API 2 pack. The clock is `nil` with no clock shown,
  after 15 seconds with no `HUD_STATE`, after leaving the arena and when that
  pack stops; the timers do not expire, since `HUD_TIMER` is never sent to
  refresh one. At most 16 timers are held; with two game HUD packs the timers
  are held together by `id`. A draw hook reading either runs on every tick.
  The test host gains the `hud_state`, `hud_timer` and `hud_drop` game
  steps. Vectors `game-clock.json`.
- **0.23.0**: [Where slots go](#where-slots-go): a pack panel at its
  default place with no free place along its anchor's edge takes the
  nearest free place over both axes (every candidate `x` paired with every
  candidate `y`, nearest by `|dx| + |dy|`, then the lower `y`, then the
  lower `x`) before any corner stack, so a panel stacks, and may overlap,
  only when none of those candidate pairings is free; such a panel can be
  off its anchor's edge.
  Pins and `oss.hud_take` places are still never moved. The reference
  resolver does it. New `hud-slots.json` vectors `panel-nearest-top-right`,
  `panel-nearest-top-centre`, `panel-stage-slides-left`,
  `panel-stage-slides-down` (a 764 × 428 HUD with the gauge drawn),
  `panel-nearest-tie` (the lower `y`), `panel-nearest-tie-x` (the lower
  `x`), `panel-nearest-on-screen` (a candidate past an
  edge is kept on screen), `panel-nearest-full-screen` and
  `panel-nearest-keeps-pins`; `panel-corner-stack`, `panel-bottom-stack` and
  `panel-stack-right` now find free places instead of stacking.
  [HUD styles](#hud-styles) now names the functions that are `nil` in a
  style, the actions (`oss.action`, `oss.remove_action`, `oss.action_key`)
  among the key binding, as clients already do; `style-functions-nil` checks
  them. New `hud-styles.json` vector `style-other-hook-call`: a `call` step
  to a hook outside the nine gives empty values with no effects.
- **0.22.0**: [HUD styles](#hud-styles). A style's nine hooks are its
  only ones: no other hook is ever called in a style, those a later version
  adds included. In a style, `oss.burst` with `layer` `"world"` or
  `"under"` returns `false` without error (it returned `true` before), so a
  style's particles stay on the HUD; [Particles](#particles) lists it, and
  says that a burst that returns `false` does not count toward the 8 a
  second. The test host gains `hud_style`, which runs the pack as a style.
  Vectors in `hud-styles.json`: `style-burst-world-under-refused`,
  `style-refused-burst-not-counted`, `style-game-hooks-not-called` and
  `style-functions-nil`.
- **0.21.0**: [Scale](#the-slots): the slots with no size field of their
  own (`energy_number`, `effects`, `status`, `items`, `weapons`,
  `stat_box`, `centre_note`) gain `scale`, a whole number from 1 to 4 that
  multiplies the slot's classic rect, turned if it is, about its home; the
  largest scale up to the one asked for at which the rect fits the HUD is
  used. The client draws the part at that scale, so the player can resize
  every slot, as this section promised, and parts drawn from sheets stay
  sharp. `scale` is a size field like any other: in pins, in
  `oss.hud_take`'s `size` and in the manifest's `[[hud_slot]]`. Item rows
  are drawn at the column's scale. Vectors in `hud-slots.json`.
- **0.20.0**: [Item rows](#item-rows): `ui.item_row(icon, opts)` adds a row
  to the client's item column, drawn in the client's own item frame and
  count tab with one of the pack's images, a count, a cooldown and a click
  `id`. The rows are part of the `items` slot and follow it wherever the
  player moves it, stack in pack order and then call order, and are `nil`
  while the client draws no column, off screen, and over the chat lines. As
  for all API 2 drawing, the client keeps the rows of the last hook run and
  places them every frame, running the hook again when a row's rect or `nil`
  would change, and counts a cooldown down from the run that asked; the
  `item_rows` operation defines both. API 2, HUD context only, allowed in
  HUD styles. The test host's HUD context gains `items`, `item_frame`,
  `rows_before` and `chat`, and the `item_row` effect; vectors for both
  operations in `item-rows.json`.
- **0.19.1**: Wording, and the cap made exact. The client refuses for an
  action every key it refuses `oss.bind_key` other than one only an action
  holds. The cap of 64 saved action bindings: declaring an action counts as
  using its binding, a declared action's binding is never dropped, and the
  one dropped is the undeclared action's declared longest ago; vector
  `action-binding-cap`.
  [Focus](#focus) and the security considerations mention actions.
- **0.19.0**: [Actions](#actions): `oss.action`, `oss.remove_action` and
  `oss.action_key`, so a pack offers named actions the player binds in the
  client's key map; the `action` and `rebind` events; a suggested key bound
  only when it is free and one `oss.bind_key` would take, never taken from
  another holder; the player's saved binding first, per zone and pack, kept
  when an action is removed or declared again and when its key is held for
  now, and at most 64 a pack in a zone; the player wins when they bind
  another key onto an action's; `oss.bind_key` and `oss.bind_menu_key`
  refuse an action's key; no `action` event while chat or a text field has
  focus or a client menu takes keys, and `oss.chat_input`,
  `oss.capture_keys` and `focus = true` allowed after one; wrong types a
  `runtime` error; at most 32 actions declared at once, none after a pack
  stops or reloads. The host's `keys_taken` and `action_keys`, the `action`
  and `remove_action` effects, and the `press`, `rebind` and `key_taken`
  game steps. Vectors `actions.json`.
- **0.18.0**: [HUD slots (API 2)](#hud-slots-api-2): the [slot table](#the-slots) (`energy_bar`, `energy_number`, `effects`, `status`, `items`, `weapons`, `radar`, `stat_box`, `chat`, `centre_note`), with each slot's home, its `ui.ref` points and its sizes; [`ui.slot`, `oss.hud_take` and `oss.hud_release`](#reading-and-taking-a-slot); the [`on_hud_slot`](#hud-slot-events) hook; the [owner order](#who-owns-a-slot), with the player first; [pack panels](#pack-panels) (`oss.hud_panel`), which the player can place and which by default are [kept clear](#where-slots-go) of other slots; [HUD styles](#hud-styles), which run the HUD part of the API only; [the player's side](#the-players-side). The [`hud_slots`](#the-hud_slots-operation) operation, its reference resolver `tools/hud_slots.py`, and vectors `hud-slots.json`.
- **0.17.1**: Wording only. The functions table marks `opts` optional, `oss.capture_keys(opts?)`, as the page marks optional arguments; the rules on when `oss.capture_keys` may be called and when it returns `false` are listed for every capture, not under the editing capture.
- **0.17.0**: [The editing capture](#menu-keys-and-key-capture): `oss.capture_keys(opts)` with `opts.edit = true` also gives the pack `Enter` (and `Numpad Enter` as `Enter`), `Delete` and the four arrow keys, which then act as no game key until the capture ends; asking again widens or narrows a held capture; the `edit` member of the `capture_keys` effect. Vectors `capture-edit.json`.
- **0.16.0**: [The game's HUD places](#the-games-hud-places): `ui.ref(name)` on the HUD context, in API 1 and API 2, with the twelve LVZ reference points and the energy bar's `half_width`; the drawing context's `refs` in tests. Vectors `ui-ref.json`.
- **0.15.0**: [Look](#look): `oss.look()`, the `on_look` hook and `oss.variant_path`, for the look a pack declares ([pack-format 0.5.0](pack-format.md#look)); each value resolved from the player's override (settings with `player = true` only), the arena's `look.<key>`, then the default, skipping one that is not valid; the player's overrides kept on their machine and never sent. The host's `look`, and the `look_override` game step. Vectors `look.json`.
- **0.14.0**: [Following a ship](#following-a-ship): the `follow` option places a world or under shape relative to a player's ship every frame, and is a runtime error on the HUD. When the followed player leaves the arena the shape is dropped. [When draw hooks run](#when-draw-hooks-run) (API 2 only; API 1 packs draw as before): after any call to the pack, after anything the client would call a hook for whether or not the pack defines it (arena changes included), on start and reload, after a screen change, and on every tick only while the hook's last run read state the client may change without a call, or failed. A shape without a key keeps its `spin` and `pulse` clock from the run that drew it. Vectors `follow.json`.
- **0.13.0**: [Sound and music (API 2)](#sound-and-music-api-2): pack audio never drowns out the game's (a "Pack sounds" level under the sound-effects volume, 100 % by default, a "Pack music" level defaulting to 30 %, an "Allow pack music" option, game sounds take voices first); placed sounds, in every pack, are held to the screen; sounds follow pack-format's [sound limits](pack-format.md#sound-limits); `oss.sound(asset, opts)` with `volume`, `x`, `y`, `pitch` and `key` ([sound options](#sound-options)); keyed sounds and `oss.stop_sound`; at most 16 sounds of a pack at once; [music](#music) with `oss.music` (`volume`, `loop`, `fade`, `crossfade`), one track a pack, the most recent heard, 2 changes a second, streamed; `ogg` sounds; the `pitch` and `key` of the `sound` effect and the `stop_sound` and `music` effects.
- **0.12.0**: [Widgets (API 2)](#widgets-api-2): `ui.window`, `ui.toggle`, `ui.slider`, `ui.input` and `ui.list` on the HUD context, their events (`change`, `submit`, `pick`, `move`, `close`, `collapse`, `focus`), [focus](#focus) and its rules (`focus = true` only after a fresh press of a bound key; `Esc`, `Enter`, `Tab`, `Shift`, `Ctrl` and `Alt` can never be bound), window places (data keys, 64 a pack, held to the screen), the player's way past widgets (transparent widgets, and those past half the HUD, take no clicks; a key or option hides them all), the [widget style](#widget-style) and [limits](#widget-limits); `oss.capture_keys` returns `false` while a field has focus; the host's `windows` and `chat_open`, the widget `ui` effects and the `widget` and `focus` game steps.
- **0.11.1**: [What a pack can see](#what-a-pack-can-see): `oss.players()` follows the stat box's current view (its order, only the numbers it draws, empty while hidden or showing no player rows); a radar dot in `visible_players()` has no `ship`; a ball whose carrier is not drawn on screen is not listed. Vectors `radar-dot-no-ship`, `players-view-numbers` and `ball-hidden-carrier`.
- **0.11.0**: [Game state (API 2)](#game-state-api-2): the rules for [what a pack can see](#what-a-pack-can-see), each value with where the client shows it; `oss.players`, `oss.flags`, `oss.balls`, `oss.scores`; `on_screen`, `rotation` and `label` in `visible_players()`; `oss.me().flags`; `on_goal` and `on_flag_victory`; [the under layer](#the-under-layer) (`on_draw_under`, `layer = "under"`); the host's `players`, `flags`, `balls`, `scores` and `hidden`, and the `goal` and `flag_victory` game steps.
- **0.10.0**: [Graphics (API 2)](#graphics-api-2), for packs with `api_version = 2`. It adds:
  - hex colours, `alpha`, `blend`, `rotate`, `scale`, `pivot`, `tint`, image `src` frames and line `width`;
  - [grid fonts](#grid-fonts);
  - [motion](#motion) the client runs (`key`, `ease`, `from`, `spin`, `pulse`);
  - [particles](#particles) (`oss.burst`);
  - `ui.image_size`;
  - the [area cap](#draw-cost);
  - the host's `api_version` and `images`, the `style` member of `ui` effects, and the `burst` effect.
- **0.9.0**: [pack settings](#pack-settings): `oss.settings`, `oss.can_configure`, `oss.configure`, the `on_settings` and `on_configured` hooks, the host's `settings`, the `configure` effect and the `settings` and `configured` game steps.
- **0.8.0**: [reading the pack's files](#reading-the-packs-files): `oss.read(asset)` and the host's `files`; [menu keys and key capture](#menu-keys-and-key-capture): `oss.bind_menu_key` (one letter per pack, only for packs the player chose), `oss.capture_keys`, `oss.release_keys`, the `release` event and its `reason` (a key that types ends a capture), the host's `menu_keys_taken` and `letter_menu_key`, the `capture_keys` and `release_keys` effects and the `release` game step; `oss.chat_input` ends a capture.
- **0.7.0**: [selecting a ship](#selecting-a-ship): `oss.selected()` and the `select` event, the host's `selected` and the `select` game step; [the chat line](#the-chat-line): `oss.chat_input(text)` and its effect.
- **0.6.0**: [commands](#commands): `oss.commands()` and the `on_commands` hook, the host's `commands` and the `commands` game step.
- **0.5.0**: [saved data](#saved-data), `oss.save` and `oss.load`; the host passes only the listed player fields; `is_wall` of NaN or infinity is a wall.
- **0.4.0**: `oss.me()` adds `vx`, `vy`, `rotation`, `energy`, `bounty` and `alive`; `visible_players()` is defined as the players shown on screen or on the radar; `oss.is_wall(x, y)`.
- **0.3.0**:
  - Clarifications: `on_arena_enter` when a pack starts or reloads inside an arena; the key names; `visible_players()` includes the player; unknown options and fields are ignored.
  - Drawing: the options of each function, text colour and alignment, `rect`, `line`, `text_width`, `from_world`, HUD units and colour names.

- **0.2.0**: `on_kill` and `on_chat` game events, and the `game` step for
  testing them.
- **0.1.0**: First version.
