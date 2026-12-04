# Pack authoring test: new packs from the public docs only

Can a player who has never seen the client's source make packs that work and
do something worth having? To find out (oss-client#105), three small packs
were written from the public material only:

- the pack pages of the extension spec (pack format, Lua sandbox, client
  pack API);
- [docs/packs.md](packs.md), the README and the example packs;
- `oss-pack help`.

Each was then checked with `oss-pack validate` and `oss-pack run`, and run in
the client. This page is what got in the way, ranked by how much it matters.

## Verdict

**Partly.** The parts work as documented:
- the format, `oss-pack` (`new`, `validate`, `run`, `pack`), keys, timers,
  sounds, panels, text, images, DATA to and from the zone, and reloading;
- a HUD panel, a sound on an event the API has, a key-driven mini-game:
  each took minutes.

Three things stop the interesting packs:

1. **Packs that draw were stopped within seconds** in the test's client
   (oss-client#106, now fixed). Even an empty `on_tick`/`on_draw_hud`, and the
   example Arena Clock, were stopped for "too much time" two seconds in.
2. **The events most "cool" packs start from didn't exist**: kills,
   deaths, chat (subspace-extensions#32). Client packs now have `on_kill`
   and `on_chat` (oss-client#114), and the Kill Streak example uses them.
3. **Nothing but DATA can be tested without the client, by eye**
   (oss-client#107, now fixed). Offline there was no player, and draw hooks were never
   called. In a bot in a zone, the pack still saw no player.

## The packs

| Pack | What it does | Uses | Outcome |
|---|---|---|---|
| Kill Streak | A banner and a rising chime for a second, third and later kill without dying | `on_ext`, `on_draw_hud`, `oss.sound`, `oss.me` | **Blocked.** No kill event anywhere, so it defines its own DATA message (`01`, killer, killed) that no zone sends. It needs a practice key to show its banner at all. Offline, `oss.me()` is nil, so even fed kills it does nothing. |
| Wingmen | A ring and the name over each teammate; on the HUD, an arrow at the screen's edge toward each teammate off screen, with the distance | `on_draw_world`, `on_draw_hud`, `visible_players`, `g.image` | **Written, not seen.** It has to assume one world pixel per HUD pixel centred on the player. Whether off-screen teammates are ever listed is not defined. |
| Rings | A time trial: a key lays five rings around you; fly through them in order; HUD clock, next ring's distance, best time | `on_tick`, `on_draw_world`, `ui.panel`, sounds | **Runs (key, start, logic, no errors), not seen.** Rings can land in walls (no map query). The best time is lost when you leave (no storage). |

All three pass `validate`. They load in the client with no script errors, and
their keys arrive (the client's log shows their prints).

None of the three is in `examples/`: none could be seen on screen (below), and
Kill Streak only works with a practice key.

**What the test could not do.** The test machine's screen was locked:
- The client's window never reached the screen, so `--screenshot` wrote
  nothing. The draw hooks still ran (a probe's `on_draw_hud` printed the HUD
  size), but no pack's drawing was seen.
- Every finding below comes from what the scripts printed, the client's log,
  and `oss-pack`.
- This is also how #106 showed up. The client then ran frames as fast as it
  could and called every hook on every frame. It now calls them at the
  game's logic rate (see "Limits" in packs.md).

## Gaps, ranked by impact

| # | Gap | Impact | Where |
|---|---|---|---|
| 1 | **Packs with per-frame hooks are stopped for "too much time" within seconds**, even when the hooks are empty. Likely cause: the sandbox counts wall-clock time around each call against 20 ms a second, and the client calls `on_tick` and `on_draw_hud` every frame with no frame cap. | Every pack that draws or ticks. Includes the shipped Arena Clock. | oss-client#106 (fixed: confirmed cause, hooks now run at the logic rate) |
| 2 | **No kill, death or chat events**, in the client API or the server module API. | Kill streaks, kill feeds, scoreboards, bounty alerts, chat-driven games. | subspace-extensions#32 (spec); client: fixed in oss-client#114; servers: oss-server#61, subspaceserver-extensions#27 |
| 3 | **`oss-pack run` can't test game state or drawing.** Offline: no player, no players, no arena, draw hooks never called. With `--server`: `oss.me()` nil and no players, even with three in the arena. A pack started in an arena never gets `on_arena_enter`. | Authors find drawing and logic bugs only in the client, by eye. | oss-client#107 (fixed: `--me`, `--player`, `--arena`, draw hooks offline and in the bot) |
| 4 | **The drawing API is thin.** No text options listed (unknown ones are silently ignored), no text width, no rectangle or line, no mapping between world and screen, and HUD units undefined (they are UI-scaled: 1280×800 on a 2560×1600 window at scale 2). | HUDs look bolted on. Markers and arrows need guesswork or an image each. | subspace-extensions#33 |
| 5 | **Not enough game state.** `oss.me()` has no velocity, rotation, energy, bounty or alive flag. It is unclear which players `visible_players()` lists, and that it includes you. There is no map or wall query. | Speedometers, energy warnings and death effects; teammate markers; anything placed in the world. | subspace-extensions#34 |
| 6 | **No storage.** A client pack keeps nothing between sessions. | Best times, a pack's own settings, "tip already shown". | subspace-extensions#35 |
| 7 | **Small spec gaps.** `on_arena_enter` when a pack starts inside an arena; the list of key names; that `visible_players()` includes you; what happens to unknown options. | A guess each. | subspace-extensions#36 |
| 8 | **Where a pack's prints and errors go in the client was not documented.** (A console at the top of the screen, and the log.) | The first thing an author looks for. | fixed here, [packs.md](packs.md) |
| 9 | **What an offline `oss-pack run` provides was not documented.** | Authors read silence as their bug. | fixed here, [packs.md](packs.md) |
| 10 | **How to try your own pack in the playtest zone was not documented.** `playtest.sh --pack-dev` loads a copy of the Voice Menu. Your own folder goes after `--`. | A detour on day one. | fixed here, [packs.md](packs.md) |

Two smaller points, noted here rather than filed:
- There is no separate `oss-pack` README. The README's "Make a pack" and
  `docs/packs.md` are the guide, and they are enough.
- A release build run from another folder needs `--assets-dir` to find the
  game graphics. `cargo run` from the repository, as the guide says, finds
  them.

## What worked well

- **`oss-pack new` → `validate` → `run`** was quick and clear. Its errors name
  the file and the rule.
- **The sandbox page is precise.** Limits, timers and `require` behaved
  exactly as written.
- **Keys:** `oss.bind_key` with a fallback list (F8, F9, F10), as the
  templates do, just works.
- **DATA:** `--ext` makes a zone-driven pack easy to test offline, apart from
  game state.
- **Assets:** images (PNG with alpha) and sounds (16-bit mono WAV) made with a
  few lines of Python validated and loaded without trouble.

## How it was run

- **Offline:**
  - `oss-pack validate <dir>`;
  - `oss-pack run <dir>` with `--key` and `--ext`;
  - `oss-client --sandbox --pack <dir> --press <secs>:<key>`, with
    `RUST_LOG=info` to read the scripts' prints.
- **In a zone:** `scripts/playtest.sh --no-client` for a zone with two bots
  flying, then `oss-pack run <dir> --server 127.0.0.1:<port>`.
- **The #106 check:** a probe pack with empty hooks (stopped), and one with
  no hooks (kept running).
