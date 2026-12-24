---
id: lua-sandbox
title: Lua sandbox
version: 0.5.0
status: draft
ops: [run]
errors: []
---

# Lua sandbox

Client packs and server modules are written in Lua. This page is the one
sandbox both kinds of script run in: the language they may use, the globals
they get, the limits that stop a runaway or hostile script, and what happens
when a limit is hit. Every host enforces it the same way, whatever its Lua
engine: an mlua host (Luau or Lua 5.4) on the Rust side, MoonSharp on the C#
side. The functions each kind of script gets on top of the sandbox are on
their own pages: the [client pack API](lua-client-api.md) and the
[server module API](lua-server-api.md).

## Compatibility

Scripts only ever run in a host that implements this page; nothing here
changes the game protocol. A script that breaks a rule fails on its own: the
host never crashes, freezes or disconnects because of a script, and a
player whose pack is disabled keeps flying.

## Language

Scripts are text in the subset of Lua that Lua 5.1, 5.2 and 5.4, Luau and
MoonSharp all run the same way. In practice that is Lua 5.1 syntax, without:

- `goto`, integer division `//`, bitwise operators, and attributes;
- any reliance on the difference between integers and floats (`3 / 1` may
  print as `3` or `3.0`);
- `#` on tables with holes.

A host MUST accept every script that stays in this subset. It MAY accept more,
but a pack that uses more is not portable.

## Globals

A script's global table is its own: `_G` is that table, and nothing a script
stores there is visible to another script. It starts with exactly these:

| Global | Contents |
|---|---|
| base | `assert`, `error`, `ipairs`, `next`, `pairs`, `pcall`, `print`, `require`, `select`, `setmetatable`, `tonumber`, `tostring`, `type`, `xpcall`, `_G` |
| `string` | `byte`, `char`, `find`, `format`, `gmatch`, `gsub`, `len`, `lower`, `match`, `rep`, `reverse`, `sub`, `upper` |
| `table` | `concat`, `insert`, `remove`, `sort`, `unpack` |
| `math` | `abs`, `acos`, `asin`, `atan`, `ceil`, `cos`, `exp`, `floor`, `fmod`, `huge`, `log`, `max`, `min`, `pi`, `random`, `sin`, `sqrt`, `tan` |
| `timer` | `after`, `every`, `cancel` ([Timers](#timers)) |

plus the API of the script's kind. Everything else is absent (`nil`),
in particular: `io`, `os`, `debug`, `package`, `coroutine`, `utf8`, `bit32`,
`load`, `loadstring`, `loadfile`, `dofile`, `rawget`, `rawset`, `rawequal`,
`rawlen`, `getmetatable`, `getfenv`, `setfenv`, `collectgarbage`, `newproxy`,
`module`, `gcinfo`, the global `unpack`, `string.dump`, `string.pack`,
`math.randomseed`, `table.pack`, `table.maxn` and `table.move`.

Why: no file, network, process or environment access; no way to compile code
at run time or reach bytecode; no way to step around metatables or the
budget; no coroutines, which would let a script park work outside a call.
`getmetatable` is absent so that the shared string metatable cannot be
reached.

**Isolation.** Each script gets its own copies of `string`, `table`, `math`,
`timer` and its API tables. Replacing a function in them changes only that
script's copy. String methods (`("x"):rep(3)`) resolve through a table the
host owns, holding the guarded functions, which no script can reach or
change.

**Metatables.** `setmetatable` works on tables, but refuses (runtime error) a
metatable that has a `__gc` or `__mode` field, because finalizers and weak
tables run during garbage collection, outside any call and its budget.

- `string.rep(s, n)` takes two arguments; a third is ignored.
- String methods reach the guarded functions, as described under Isolation.
- `print` does not write to standard output: it records a line for the
  script's author, in a console the author opens or a log ([Print](#print)).
- `math.random` is seeded by the host.

## Require

`require(name)` loads `scripts/<name>.lua` from the script's own pack (or a
server module's own folder), with each `.` in the name as a folder
separator. A name is lower-case letters, digits, `_` and `.`, with no empty
part. Any other name, or a file that does not exist, is a runtime error. A
module runs once, in the script's global table, and its result is cached:
`nil` is stored as `true`. A module with a syntax error, or one that requires
itself again (directly or through other modules) before it has finished
loading, is a runtime error in the `require` call. A module's code runs within
the calling call, under the same budget. There is no way to reach a file
outside `scripts/`.

## Outcomes

Each time the host runs script code (the main chunk, a hook, a timer, an
event handler) is one **call**, and ends in one outcome:

| Outcome | Meaning |
|---|---|
| values | The call returned; these are its return values. |
| `syntax` | The source did not compile. |
| `source_too_large` | The source is over the [size limit](#source-limits). |
| `runtime` | An error the script raised or caused and did not catch. |
| `limit` | A [string](#string-guards), [pattern](#pattern-guards), timer or API limit was hit and not caught. |
| `budget` | The [instruction budget](#instruction-budget) ran out. |
| `memory` | The [memory cap](#memory-cap) was hit. |
| `disabled` | The script is not running, so nothing was called. |

`runtime` and `limit` errors are ordinary Lua errors: `pcall` and `xpcall`
catch them, and the script carries on. `budget` and `memory` are not: once
either happens, every `pcall`, `xpcall` and handler in the call returns into
an error again, until the call ends with that outcome. A host gets this by
re-raising at every protected-call boundary and at its instruction hook while
the call is marked.

## Source limits

A chunk (the main script or a required module) is at most 256 KiB
(262 144 bytes), the same as the pack format's script limit. A larger main
chunk is `source_too_large`; a larger module is a `limit` error in `require`.
Only source text is accepted: a chunk starting with byte `0x1B` (precompiled
bytecode) is `syntax`.

## Instruction budget

Each call may run about **100 000 VM instructions**. Engines count work
differently, so the budget is approximate, with fixed margins: a host MUST let
a call run 5 000 iterations of a simple arithmetic loop, and MUST stop a call
before 10 000 000 iterations. Work inside library functions called from the
script (a sort comparator, a metamethod, a `gsub` callback) counts.

### Per-second budget

Across all its calls, a script may run about **1 000 000 VM instructions per
second** of host time; a second over that is an overrun. It is approximate in
the same way, with fixed margins: a host MUST let a script run 50 000
iterations of a simple arithmetic loop in every second, spread over any number
of calls, and MUST count an overrun before 100 000 000 iterations in one
second.

The budget counts work, not time, so a script gets the same budget on a busy
or slow machine as on a quiet one. A host that measures time instead of
counting instructions MUST use the time the script's thread actually ran
(thread CPU time), never wall-clock time, which includes time the thread spent
waiting for the operating system and other programs.

### Wall-clock backstop

Instructions do not fully count work done inside library functions, such as a
long `gsub` or `string.rep`, so a host SHOULD also keep a wall-clock backstop:

- a call still running after about **50 ms** of wall-clock time ends as
  `budget`, except a call of a [load](#a-loads-calls);
- a script whose calls took more than about **200 ms** of wall-clock time in
  one second of host time has an overrun for that second, not counting a
  load's calls.

This is a backstop, not the budget. Its limits are set well above what a
healthy script takes even on a busy host, so that it stops only a script that
holds its thread for a long time. Vectors do not test it, since they cannot
control wall-clock time.

#### A load's calls

Since 0.5.0, the calls of a **load** have a backstop of their own. They are
the main chunk, the load hook, and a call the host makes right after it to
finish the load (a client pack's `on_arena_enter` when it starts inside an
arena), both on first load and on a [reload](#reload). No other call is
one: not an event, a timer, a later hook, or the old version's unload hook
on a reload. A script often does
work once while loading, such as building tables or reading and parsing its
files, that it never does again while it runs. So:

- each of these calls MAY run past 50 ms, up to a longer **per-load
  backstop** the host chooses (about a second is typical), and ends as
  `budget` past it;
- they are left out of the 200 ms per-second figure.

A host that keeps the backstop SHOULD keep one for a load too.

The [instruction budget](#instruction-budget) still applies to each of
them, unchanged: only the wall-clock backstop is longer.

## Memory cap

Each script may hold about **8 MiB** of live Lua data. A host MUST allow
1 MiB and MUST stop a script before it holds 16 MiB. The cap covers the whole
script state, so data kept in globals counts against later calls. Engines that
cannot measure the heap directly count what the script allocates through
strings and tables.

## String guards

These functions refuse to build a string over **1 MiB** (1 048 576 bytes)
and raise a `limit` error before doing the work:

- `string.rep`: `#s × n`;
- `table.concat`: the parts plus separators;
- `string.format`: the result;
- `string.gsub`: the result.

The `..` operator is not guarded separately; the memory cap bounds it.

## Pattern guards

Lua patterns run inside the engine, outside the instruction budget, and
backtracking can take far longer than their input suggests. So `string.find`
(unless its `plain` argument is true), `string.match`, `string.gmatch` and
`string.gsub` check the pattern and subject first, and raise a `limit` error
when:

1. the pattern is longer than **32 bytes**, or
2. the subject is longer than **2 048 bytes**, or
3. the pattern's **cost** for this subject is over **10 000 000**.

The cost bounds the matcher's worst case without running it. Read the pattern
as Lua does, item by item: a leading `^` anchors it (except in
`string.gmatch`, where it never anchors); an item is `%` and the next
character, a `[...]` set, or any other single character; `%bxy`, `%f[...]` and a
final `$` are not quantifiable items. An item followed by `*`, `+` or `-` is an
**unbounded** quantifier; an item followed by `?` is an **optional** item.
With `n` the subject length (at least 1), `u` the number of unbounded
quantifiers, `o` the number of optional items, and `a` = 0 for an anchored
pattern and 1 otherwise:

```
cost = n ^ (u + a) × 2 ^ o
```

So one quantifier anywhere in a 2 KiB subject is allowed, and a typical
anchored trim (`^%s*(.-)%s*$`) works on subjects up to about 215 bytes. Plain
`find` has no limit.

## Timers

`timer.after(ms, fn)` calls `fn` once, `ms` milliseconds of host time from
now; `timer.every(ms, fn)` calls it every `ms`. Both return an id;
`timer.cancel(id)` stops a timer and returns whether it was active.

- A timer is due when host time reaches its due time. A repeating timer's
  next due time is one interval after the previous one.
- At most **8** timers per script are active at once; a ninth is a `limit`
  error. A one-shot timer stops being active when it fires.
- `ms` MUST be at least 10; less is a `limit` error.
- Each firing is its own call, with its own budget.
- Due timers fire in order of due time, then of scheduling.
- A reload cancels all of the old script's timers.

## Print

`print(...)` converts each argument with `tostring`, joins them with tabs,
and hands the line to the host. Printed lines are for the script's author:
hosts SHOULD make them available to the author, for example in a console the
author opens or in a log, and SHOULD NOT show them to players unasked. Hosts
MAY rate-limit them. A script error is not a printed line: a host MAY show it
at once.

## Overruns and disabling

A call that ends in `budget` or `memory`, or a second over the
[per-second budget](#per-second-budget) or the
[wall-clock backstop](#wall-clock-backstop), is an **overrun**. On the third overrun within 60 seconds of host time, the
script is **disabled**: the host calls nothing more in it and drops its
timers and messages. A client pack that is disabled stops drawing and sending;
the player keeps flying, and the host tells them which pack stopped and why.
`runtime` and `limit` errors are not overruns, however many there are.

A script whose **main chunk** fails on first load (any outcome other than
values) never runs. An error in a hook called after the main chunk, such as a
client pack's `on_load`, is an ordinary error in a running script.

## Reload

A host MAY reload a script while it runs, for example when an author saves a
file. A reload compiles the new source and runs its main chunk in a fresh
global table:

- If that fails, the **old version keeps running**, unchanged, and the
  failure is reported.
- If it succeeds, the old version's unload hook runs, its timers are
  cancelled, the new version takes over with a clean overrun count, and its
  load hook runs.

A reload of a disabled script starts it again.

## Operations

Vectors for this page and the two API pages use one operation.

**`run`**: input:

| Member | Meaning |
|---|---|
| `profile` | `"common"` (sandbox only), `"client"` or `"server"`. |
| `source` or `source_file` | The main chunk, as text or as a fixture. |
| `files` | Optional: other files of the pack, path → text, for `require`. |
| `host` | Optional: the test host's state, defined by each API page. |
| `steps` | Optional: what happens after loading, in order. |

The host loads the script (main chunk, then the profile's load hook), then
performs each step. Each step may carry `at_ms`: host time moves forward to it
first. Host time starts at 0. Steps:

- `{ "call": name, "args": [...] }` calls the global function `name`. A
  missing function whose name starts with `on_` is skipped (empty values); any
  other missing function is `runtime`.
- `{ "advance_to_ms": t }` moves host time to `t`, firing due timers. The
  outcome is the first error among them, or empty values.
- `{ "reload": source }` [reloads](#reload); the outcome is the new main
  chunk's, or its failure.
- `{ "event": name, "args": [...] }` fires a server event; its outcome is
  defined on the [server API](lua-server-api.md#operations) page.
- `{ "game": kind, "data": {...} }` hands the host a game event (a kill, a
  chat message), as its game code would see it. The host decides whether
  and how the script hears of it, by the rules of the
  [client API](lua-client-api.md#operations) or the
  [server API](lua-server-api.md#operations), which define the outcome.

The result is `{ "load": outcome, "steps": [outcome, ...] }`, where an outcome
is `{ "values": [...], "effects": [...] }` or `{ "error": class }`, with
`class` from [Outcomes](#outcomes). `effects` lists what the code asked the
host to do during that step, in order; here only `{ "print": line }`.

**Values.** Lua to JSON: `nil` is `null`; booleans and strings as they are;
numbers as JSON numbers, compared by value; a table whose keys are exactly
`1..n` is an array (an empty table is `[]`), any other table an object with
string keys. JSON to Lua for arguments: the reverse, plus `{ "bytes_hex": h }`
for a string of raw bytes and `{ "ui": {...} }` for a drawing context
([client API](lua-client-api.md#drawing)), for the HUD or the world.

Because the budget and memory limits are approximate, their vectors stay
inside the MUST-allow margin or beyond the MUST-stop margin; a host passes
them without matching anyone's exact instruction or byte counts. The string,
pattern, timer and API limits are exact.

## Security considerations

- The sandbox assumes the script is hostile: a downloaded pack is code from a
  server, and a server module may come from a third party.
- Everything that could leave the sandbox is absent rather than guarded,
  except the few functions this page guards explicitly.
- Budget and memory errors cannot be caught, so a script cannot loop on its
  own failure.
- Hosts MUST NOT pass their own objects (sockets, renderer, game state) into a
  script, only plain values and the API functions on the API pages.

## Changes

- **0.5.0**: [A load's calls](#a-loads-calls): the main chunk, the load
  hook and a call the host makes right after it to finish the load, on
  first load and on reload, and no other call, have a longer per-load
  wall-clock backstop that the host chooses, which a host that keeps the
  backstop SHOULD keep, and are left out of the 200 ms per-second figure.
  The instruction budget still applies to each of them. Vectors are
  unchanged, since they do not test wall-clock time.
- **0.4.0**: [Print](#print): printed lines are for the script's author, in
  a console the author opens or a log, and hosts SHOULD NOT show them to
  players unasked. This reverses the earlier recommendation to show them in a
  console or error overlay.
- **0.3.0**: The per-second budget counts instructions (about 1 000 000 a
  second) instead of 20 ms of CPU time, which hosts measured in wall-clock
  time, so busy hosts stopped healthy scripts. Wall-clock time is kept only as
  a backstop: 50 ms per call and 200 ms per second.
- **0.2.0**: The `game` step.
- **0.1.0**: First version.
