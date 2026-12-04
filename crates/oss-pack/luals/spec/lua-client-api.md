---
id: lua-client-api
title: Lua client pack API
version: 0.6.0
status: draft
ops: [run]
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

The API is versioned by the manifest's `api_version` (this page is API 1),
and a client refuses a pack written for a newer API
([pack format](pack-format.md#compatibility-gates)). Within API 1, new
functions and hooks may be added; existing ones do not change meaning.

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
| `on_draw_hud(ui)` | While the HUD is drawn, in [HUD units](#units). | [drawing context](#drawing) |
| `on_ui_event(ev)` | [Input](#input) for this pack. | event table |
| `on_ext(payload)` | `DATA` arrived for this pack. | payload string |
| `on_kill(ev)` | A player in the arena was killed. | [kill event](#game-events) |
| `on_chat(ev)` | A chat message the player can see. | [chat event](#game-events) |
| `on_commands()` | What `oss.commands()` returns changed. | |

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
| `oss.sound(asset, volume?, x?, y?)` | `true` if played, `false` otherwise. |
| `oss.me()` | The player's own state, or `nil`. |
| `oss.visible_players()` | A list of visible players. |
| `oss.arena_name()` | The arena name, or `nil`. |
| `oss.commands()` | The zone's [commands](#commands) the player may use. |
| `oss.is_wall(x, y)` | Whether the map stops a ship at a world pixel, or `nil`. |
| `oss.bind_key(key)` | `true` if the key is now bound to the pack. |
| `oss.save(key, value)` | `true` if saved, `false` if over the size cap. |
| `oss.load(key)` | The saved value, or `nil`. |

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
| `ui.image(asset, x, y, w?, h?)` | One of the pack's images. |
| `ui.rect(x, y, w, h, opts?)` | A rectangle, outlined or filled. |
| `ui.line(x1, y1, x2, y2, opts?)` | A straight line, one unit wide. |
| `ui.text_width(text)` | The width `text` takes when drawn, in the context's units. It counts characters (UTF-8), not bytes. |
| `ui.from_world(x, y)` | Where world pixel (`x`, `y`) is on this context: two numbers. |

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

### Colours

Colour names are the game's text colours:

| Name | Use in the game |
|---|---|
| `"white"` | Ordinary text. |
| `"yellow"` | Your team. |
| `"green"` | Good news, arena messages. |
| `"blue"` | Other teams. |
| `"red"` | Warnings. |

The client draws them in its own palette, which a player may change. A pack
names a colour, never an RGB value.

- A context is valid only during the hook it was passed to. Using a saved
  context later is a runtime error.
- At most 1000 drawing calls per hook call; more is a `limit` error.
  `text_width` and `from_world` draw nothing and do not count.
- Drawing is immediate: what the hook draws this frame is what is shown this
  frame.

## Input

`on_ui_event(ev)` receives:

- `{ kind = "key", key = name, down = true|false }` for a key bound to the
  pack, and
- `{ kind = "click", id = button_id }` for a click on one of the pack's
  buttons.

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
client's menus, and the player MAY rebind a pack's keys. Every key that types
in the chat line (letters, digits, `Space`, the keypad's digits and
operators) is chat's, and the client MUST refuse it too. So in practice a pack binds the function keys and the
editing keys, and tries a few in turn: `bind_key('F8') or bind_key('F9')`. While a pack panel has
keyboard focus, the client MAY also deliver digit keys. Packs never receive
events for keys they were refused: they cannot take fire, steering or chat.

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
| `sounds` | The pack's sound paths. |
| `reserved_keys` | Keys `oss.bind_key` refuses. |
| `store` | Optional: the pack's saved data at start, an object of strings and numbers. Absent means empty. |
| `commands` | Optional: the list `oss.commands()` returns at start, in its order. Absent means empty. |
| `walls` | Optional: a list of `[tx, ty]` tiles that stop a ship. Absent or `null` means the host has no map. |
| `glyph_width` | Optional, default 8: the test host's font is this many units wide for every character, so `text_width` is it times the number of characters. |

The load step runs the main chunk, then `on_load`, then `on_arena_enter` with
`arena_name` when that is not `null` ([starting inside an arena](#hooks)); its
outcome carries the main chunk's values and the effects of all three. A
`reload` step does the same after the old `on_unload`. Effects,
besides `print`:

- `{ "send": { "pack_idx", "payload_hex" } }`
- `{ "sound": { "asset", "volume", "x", "y" } }`, with `null` for no position
- `{ "ui": { "op", ... } }` with `op` `"panel"` (`x, y, w, h, title`), `"text"`
  (`x, y, text, color, align`), `"button"` (`x, y, w, h, label, id`),
  `"image"` (`asset, x, y, w, h`), `"rect"` (`x, y, w, h, color, fill`) or
  `"line"` (`x1, y1, x2, y2, color`), and `null` for absent options.
  `text_width` and `from_world` draw nothing and give no effect.

A drawing context in a step's arguments, `{ "ui": {...} }`, has `width`,
`height` and `scale`, and for `from_world` `camera_x`, `camera_y` and `zoom`:
the world pixel at the centre of the context, and HUD units per world pixel.
`from_world(x, y)` on a HUD context returns
`(x - camera_x) * zoom + width / 2` and `(y - camera_y) * zoom + height / 2`.
The context passed to `on_draw_world` is a world context, whose
`from_world` returns its arguments.

The [`game` step](lua-sandbox.md#operations) gives the client a game event,
as its game code would receive it. The host applies the rules in
[Game events](#game-events) and [Commands](#commands), and calls `on_kill`,
`on_chat` or `on_commands` if the event is delivered. The step's outcome is that call's outcome. If the event is not
delivered, or the hook is not defined, the outcome is empty values with no
effects.

- `{ "game": "kill", "data": { "killer", "killed", "bounty", "flags" } }`.
  The players are full player tables, `x` and `y` included. The host drops
  the position before calling the hook.
- `{ "game": "commands", "data": { "commands" } }`: the client's command
  list is now `commands`, in the shape and order `oss.commands()` returns.
  If it differs from the list the host held, the host calls `on_commands`;
  otherwise nothing is delivered.
- `{ "game": "chat", "data": { "kind", "from", "text" } }`. `kind` is any of
  the client's message kinds: `"public"`, `"team"`, `"freq"`, `"arena"`,
  `"private"`, `"remote"`, `"channel"` or `"moderator"`. `from` is a player
  table or `null`. A message the player sent has `from` equal to `me`.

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
  sends chat.
- Reserved keys keep a pack from firing, steering or chatting for the player.
- Send and sound quotas, and the drawing cap, bound what a runaway script can
  do inside its budget.

## Changes

- **0.6.0**: [commands](#commands): `oss.commands()` and the `on_commands` hook, the host's `commands` and the `commands` game step.
- **0.5.0**: [saved data](#saved-data), `oss.save` and `oss.load`; the host passes only the listed player fields; `is_wall` of NaN or infinity is a wall.
- **0.4.0**: `oss.me()` adds `vx`, `vy`, `rotation`, `energy`, `bounty` and `alive`; `visible_players()` is defined as the players shown on screen or on the radar; `oss.is_wall(x, y)`.
- **0.3.0**:
  - Clarifications: `on_arena_enter` when a pack starts or reloads inside an arena; the key names; `visible_players()` includes the player; unknown options and fields are ignored.
  - Drawing: the options of each function, text colour and alignment, `rect`, `line`, `text_width`, `from_world`, HUD units and colour names.

- **0.2.0**: `on_kill` and `on_chat` game events, and the `game` step for
  testing them.
- **0.1.0**: First version.
