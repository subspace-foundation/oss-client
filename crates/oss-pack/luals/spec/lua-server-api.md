---
id: lua-server-api
title: Lua server module API
version: 0.2.0
status: draft
ops: [run]
errors: []
---

# Lua server module API

A server module script adds game logic to a zone without rebuilding the
server: it reacts to events, allows or denies requests, sends extension data
to clients, and keeps saved data. It runs in the [Lua sandbox](lua-sandbox.md)
with the `server` profile. Servers implement it, the Rust server and the C#
plugin alike. It shares the sandbox with client packs but nothing else.

This is the first, minimal version: the events a Voice Menu module needs, and
the request pattern later modules build on. Later versions add events and
actions; existing ones keep their meaning.

## Compatibility

Modules are server-side only. A zone without modules behaves as it does
today, and a module's effects on clients go through the
[extension packet](extension-packet.md), so clients without the matching pack
see nothing.

## Server API

| Global | Contents |
|---|---|
| `on(event, fn)` | Register `fn` as a handler for `event`. |
| `server` | `send`, `message`, `arena_message`, `players` |
| `store` | `get`, `set` |

Server scripts have no `oss` global. A module is tied to one pack id, set by
the zone's configuration; its `DATA` traffic is that pack's.

## Events

| Event | Arguments | Kind |
|---|---|---|
| `player.enter` | player | notice |
| `player.leave` | player | notice |
| `ext.data` | player, payload | notice |
| `player.kill` | killer, killed, bounty, flags | notice |
| `chat.message` | player, kind, text, freq | notice |
| `ship_change.request` | player, ship (0–8) | [request](#requests) |
| `freq_change.request` | player, freq | [request](#requests) |
| `module.unload` | | notice |

A player is the table `{ pid, name, ship, freq }`. Registering an unknown event
name is a runtime error. Handlers of one event run in registration order,
each as its own call with its own budget. A handler error is reported and the
remaining handlers still run.

`ext.data` delivers the payload of a `DATA` frame from a player on the
module's pack. `module.unload` runs before the module is replaced by a reload
or stopped.

`player.kill` runs after the server has recorded a kill in the module's
arena. `killer` and `killed` are player tables (`{ pid, name, ship, freq }`, as
for every event) and may be the same player.
`bounty` is what the kill was worth, and `flags` is how many flags passed to
the killer.

`chat.message` runs for a chat message in the module's arena that every
player it was sent to can read:

| `kind` | Message | `freq` |
|---|---|---|
| `"public"` | Public chat, macros included. | `nil` |
| `"team"` | A message to the sender's own frequency. | the sender's frequency |
| `"freq"` | A message to another frequency. | the frequency it was sent to |

Some messages never fire `chat.message`: private messages, messages to or
from other zones, chat channels, and commands (messages the server handles
as a command, such as those starting with `?` or `*`). A module sees the
zone's open chat, not players' private conversations with each other or
with the zone. Handlers run after the server has accepted the message. A message the
server drops (a muted player, say) is not delivered.

### Requests

A request event asks whether something may happen. Every handler is asked. A
handler that returns `false` denies; anything else (including `nil` and an
error) is no objection. The request is allowed unless some handler denies it.
With no handlers, it is allowed, so a server with no modules behaves as
today.

## Actions

- `server.send(to, payload)` sends `payload` as `DATA` on the module's pack.
  `to` is a player id or `"arena"`, meaning everyone in the module's arena who
  holds the pack. The host stamps each player's own `pack_idx`. The payload is
  at most 472 bytes (more is a `limit` error). At most 100 sends per second of
  host time, counted as for client sends; further sends return `false`.
- `server.message(pid, text)` sends a private chat message, and
  `server.arena_message(text)` an arena message. The text is at most 200 bytes;
  more is a `limit` error.
- `server.players()` returns a copy of the list of players in the arena.

## Saved data

`store` is a small key-value store per module that survives reloads and
restarts. Where it is kept is up to the server.

- `store.get(key)` returns the string stored under `key`, or `nil`.
- `store.set(key, value)` stores a string; `nil` deletes.
- Keys are strings of 1–64 bytes, values are strings; anything else is a
  runtime error.
- Keys and values together are at most 64 KiB per module; a `set` that would
  exceed that is a `limit` error and changes nothing.

## Lifecycle

A module loads when its arena or the zone starts. Its main chunk registers
handlers; it has no load hook. On [reload](lua-sandbox.md#reload), the new
main chunk runs, then the old version's `module.unload` handlers, and the new
handlers replace the old. If the new chunk fails, the old handlers stay.
A disabled module's handlers are not called, and its requests are allowed.
If a module is disabled by an overrun during an event, its remaining handlers
for that event are skipped.

## Operations

The [`run`](lua-sandbox.md#operations) operation with `profile` `"server"`.
`host` is the test server's state: `players` (the list `server.players()`
returns) and `store` (the saved data at start). An `event` step fires an
event. Its outcome is always values: `[allowed]` for a request, or empty for a
notice, so the host's decision is visible even when handlers fail. Each
handler that fails adds an effect `{ "handler_error": class }` at that point,
and the next handler runs. For a module that is not running, a request
outcome is `[true]` with no effects. Effects, besides `print`:

- `{ "send": { "to", "payload_hex" } }`
- `{ "message": { "to", "text" } }`
- `{ "arena_message": text }`

The [`game` step](lua-sandbox.md#operations) gives the server a game event,
as its game code would see it. The host applies the rules in
[Events](#events) and fires `player.kill` or `chat.message` if the event is
delivered. The outcome is that of a notice: empty values, with handler
errors as effects. If the event is not delivered, there are no effects.

- `{ "game": "kill", "data": { "killer", "killed", "bounty", "flags" } }`
- `{ "game": "chat", "data": { "kind", "from", "text", "freq" } }`. `kind`
  is one of `"public"`, `"team"`, `"freq"`, `"private"`, `"remote"`,
  `"channel"` or `"command"`. `from` is the sender's player table, and
  `freq` is the frequency for `"team"` and `"freq"` (else `null`).

## Security considerations

- Modules are code the zone owner installs; the sandbox still applies, so a
  bad module cannot take the server down.
- A module decides requests but cannot reach the server's own state beyond
  the API.
- Game events carry the zone's open chat only. A module never sees private
  messages, messages between zones, chat channels or commands, so a module
  cannot be used to read players' private conversations.
- Requests fail open: a broken or disabled module never stops players from
  playing as they would without it.

## Changes

- **0.2.0**: `player.kill` and `chat.message` events, and the `game` step
  for testing them.
- **0.1.0**: First version.
