# The browser client

This folder is the page that runs oss-client in a browser: a login form, the game's canvas and the
WebTransport link that carries the game's packets. A zone hosts it as static files next to its
**WebTransport gateway**, which forwards the packets to the zone over UDP. The protocol is described in
oss-core's `docs/protocol/webtransport-gateway.md`.

```
browser (this page + oss-client as wasm) ──WebTransport── gateway ──UDP── zone
```

It needs a browser with WebTransport and either WebGPU or WebGL2: desktop Chrome, Edge or Firefox.
The game draws with WebGPU when the browser offers it and with WebGL2 otherwise. On a browser without
WebTransport or either kind of graphics, the page says what is missing and stops. Safari is not
supported. Packs work as on the desktop, scripts included (the same Luau engine, sandbox and
limits). Sound goes through Web Audio: packs' sounds play, but the game's own sounds (weapons,
explosions, engine) are not in the browser build yet, so those are silent. The browser starts sound
only after the player has used the page; the click on Enter counts.

The page is the browser game's front end. Leaving the game (Esc then Q, or `?quit`), a lost
connection, or the browser's Back all end the game and return to the page, which says why: the
client's own front end is not shown in the browser. While the zone sends nothing for 8 seconds, a
line over the game says so at once; the session itself gives up after 30 seconds (`web/leave.mjs`).

## Build

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock>
export WASI_SDK_PATH=<an unpacked WASI SDK 34>      # for pack scripts; see below
web/build.sh <out>                                  # or: web/build.sh --no-scripts <out>
```

`build.sh` builds the game in release mode, runs wasm-bindgen (`--target web`) on it, and fills
`<out>` with:

| File | What |
|---|---|
| `index.html`, `play.css`, `play.mjs`, `setup.mjs`, `transport.mjs` | the page |
| `preview.html`, `preview.mjs` | the offline pack preview's example page (see "Pack preview") |
| `wasi.mjs` | the handful of system calls the Lua engine's C library makes (a clock, the console) |
| `pkg/oss_client.js`, `pkg/oss_client_bg.wasm` | the game; the classic graphics are built into it |
| `config.json` | copied from `config.example.json` only if `<out>` has none, since it is the operator's file |
| `build.json` | the source commit (the page links to it, for the GPL source offer) and the wasm's size |
| `LICENSE.txt`, `ASSETS.md` | the licence, and where the graphics come from |

### Pack scripts (Lua)

Pack scripts run on Luau, which is C++. For the browser it is compiled with the
[WASI SDK](https://github.com/WebAssembly/wasi-sdk) (release 34) against the SDK's C and C++
libraries, with WebAssembly exception handling, which Luau's errors use. Unpack the SDK for your
machine and point `WASI_SDK_PATH` at it; `build.sh` sources `wasi-env.sh`, which sets the compilers
and flags for the wasm target only (a desktop build is unaffected). Rust and the C library then
share one heap, and Luau's C++ start-up code runs once as the page loads the game
(`crates/oss-wasm-libc`). `build.sh` points the game's WASI imports at `wasi.mjs`.

The browser must support WebAssembly exception handling (exnref): current Chrome, Edge and Firefox
do. `--no-scripts` builds without the SDK: packs still load, their scripts do not run, and the packs
panel says so.

## Pack preview

A page can also run the game **offline on a pack it hands over**, with no zone and no network,
to show a pack drawing in the real client: a pack editor's live preview. `preview.html` (built
beside `index.html`) is a working example: pick a pack's zip, then press the event buttons.

```js
import init, * as game from "./pkg/oss_client.js";
await init({ module_or_path: new URL("pkg/oss_client_bg.wasm", import.meta.url) });
globalThis.ossPreviewStats = (json) => console.log(JSON.parse(json)); // optional
globalThis.ossPreviewLook = (json) => console.log(JSON.parse(json));  // optional
game.start_preview(zipBytes, "solo");   // a Uint8Array; the scene "solo" is the built-in map
game.reload_pack(newZipBytes);          // later: swap in a new version
game.reload_pack_quiet(newZipBytes);    // the same, saying nothing on success
game.fire("kill.mine", "");             // a preview event for the pack's hooks
game.set_look('{"banner": "neon"}');    // look values to try
game.try_skin('{"me": {"ship": 0, "sheet": 1}}'); // a skin from the pack to try
```

- **`start_preview(pack, scene)`** starts the sandbox (as `--sandbox` does) and loads the pack the
  way `--pack` does. The pack is checked like a downloaded one, so a pack that fails is refused
  with the same message. `scene` is `"solo"` (the built-in map, the player's ship alone) or
  `"pair"` (the same, with a second ship parked a few ship lengths from the player's, clear of
  walls, on its own freq, turning a step every quarter second so each of its frames shows). The
  second ship is in the arena as any ship in view is, so `oss.visible_players()` lists it (pid
  1002, freq 1); it flies nowhere and takes no damage. Builds before `"pair"` refuse it, as they refuse any unknown scene. Like `start`, it
  adds the game's canvas to the page and returns at once. Call it once.
- **`reload_pack(pack)`** swaps in a new version of the pack, as `--pack-watch` does. If the new
  version fails its checks or its script, the running one stays and the packs' console says why. A
  zip with another pack id runs beside the first.
- **`reload_pack_quiet(pack)`** is `reload_pack`, but a reload that succeeds puts nothing in the
  packs' console, which the game shows over the top of the screen: for a page that reloads on
  every edit and doesn't want the HUD covered. A failed reload still says why. Builds before it
  don't have it, so a page tests for it: `typeof game.reload_pack_quiet === "function"`.
- **`fire(kind, arg)`** sends preview events to the packs' hooks:
  - `kill.mine`: the player kills a rival;
  - `death`: a rival kills the player;
  - `kill`: a rival kills another player;
  - `goal` (`arg` the freq);
  - `flag_victory` (`arg` `"<freq> <points>"`);
  - `arena` (`arg` the text of an arena message).

  The rival and the other player aren't in the arena: they carry only a pid, a name, a ship and a
  freq, and `oss.visible_players()` doesn't list them. An unknown kind throws.
- **`set_look(json)`** tries look values on the previewed packs without rebuilding them. `json` is
  an object of setting keys (a pack's `[[setting]]` keys) to values in the same text form as an
  arena's `look.<key>` settings: `{"team_colors": "#F5D04A;#4AA8F5", "banner": "neon"}`. A number
  is taken as written, `true` and `false` as `1` and `0`, and `null` leaves the key out. Each call
  replaces the values tried before, and `{}` goes back to the defaults. The packs take them as
  they take the zone's `look.` keys: `on_look(changed)` hears the keys that changed,
  `oss.look()` returns the resolved values, a variant setting switches `oss.variant_path`, and a
  reloaded pack keeps them. They arrive as a zone's pack settings do, so each call also runs the
  packs' `on_settings`, and `oss.settings()` holds the `look.<key>` entries tried (after `{}`, it
  is an empty table). A key that is not one of a pack's settings, or a value that is not valid
  for it (a string with a lone surrogate escape included), is dropped as a bad zone value is: the
  setting keeps its default. Text that is not a JSON object throws. Builds before it don't have it: `typeof game.set_look === "function"`.
- **`try_skin(json)`** tries skins from the previewed pack on the ships, with no zone:
  `{"me": {"ship": 0-7, "sheet": <id>}, "other": {"ship": 0-7, "sheet": <id>}}`, where `sheet` is
  the `id` of one of the pack's `[[ship_sheet]]` tables. The pack is the first one `start_preview`
  was handed, in its latest version; packs run beside it bring no sheets. `me` is the player's
  ship, which changes to `ship`; `other` is the `"pair"` scene's second ship, which becomes
  `ship` where it is (with the `"solo"` scene there is none, and `other` draws nothing). Either
  part may be left out or `null`, and `{}` takes every skin off; each call replaces the skins
  tried before. A skin is drawn as a zone's `SHIP_VISUAL` is (spec page `ship-visual`): a sheet
  that is not a skin for that ship (its `skin_ships`), or not a usable sheet, is drawn stock, and
  so is every skin for a player who turned on stock ships. A reloaded pack keeps the skins, drawn
  from its new sheets; one whose sheet is gone is drawn stock. Only the player's own ship is
  drawn rolled, as in a zone, so the second ship shows the 40 directions but no roll frames.
  Nothing is sent anywhere. Text that is not JSON, a part that is not an object, another part
  name, or a part without a `ship` (0-7) and `sheet` (0-65535) given as whole numbers (not
  strings) throws. Builds before it don't have it: `typeof game.try_skin === "function"`.
- **`globalThis.ossPreviewLook(json)`**, if the page defines it, gets the result of each
  `set_look` once the game's next frame has run: a JSON array, one object per previewed pack, of
  `pack_id` and `dropped` (the keys it dropped, `[]` when none).
- **`globalThis.ossPreviewStats(json)`**, if the page defines it, gets a JSON array about once a
  second, one object per pack:
  - `pack_id`;
  - `draws` (shapes its draw hooks keep), `keyed` (keyed shapes) and `particles` (alive);
  - `area` (the most it drew in one frame, in screens; the cap is 4; always 0 for an API 1 pack,
    which has no area budget);
  - `sounds` started, script `errors`, and `overruns` (calls that ran out of time or memory);
  - `disabled` (why it stopped, or `null`);
  - `music` (the times it started or stopped music in that second);
  - `last_sound` (the pack path of the last sound it started, such as `"sounds/chime.wav"`, kept
    across seconds and reloads, or `null`). Builds before them don't send these two.

The preview keeps nothing between visits. Packs' saved data, window places and look overrides are
kept in memory for the visit, as in a private window, because the page has no storage bridge
(`globalThis.ossStorage`, which `play.mjs` defines for the game's own page). A page that wants
them kept defines that bridge before it starts the game.

A pack that fails its checks or its script is reported in the game's packs console, not to the
page: `start_preview` and `reload_pack` return before the game looks at it. The preview needs the
scripts build (the WASI SDK) for anything but a pack without Lua.

## Your packs

The play page keeps the player's own packs (oss-client#628), as the desktop keeps them in its
`personal-packs` folder ([docs/packs.md](../docs/packs.md#personal-packs)). Once the game has
loaded, the sign-in card shows **Your packs**: the packs this browser keeps for the page, in
the order the game reads them (byte order of their file names), each with **Remove**, and
**Add a pack…**, which picks one or more `.zip` files. Each is kept under its own file name,
replacing one of the same name, once the game has checked it as it checks a downloaded pack
(at most 4 MiB, a valid pack); one that fails says why on the card and is not kept.

They are kept in IndexedDB in the `personal-packs` area, beside `packs` and `pack-data`: the
player's, so never dropped to make room, and never in the pack cache. The game reads the area
as its personal-packs folder when it starts, and again each time the Packs menu opens, so the
packs run, are held back for the zone's grant or a zone pack of the same id, and show under
"Your packs" in the menu exactly as on the desktop. The Packs menu's choices (`packs.txt`) are
kept in the `settings` area, so a pack turned off stays off on the next visit. What the browser
keeps is up to it: a private window's storage lasts only as long as the window, and where the
page has no storage at all the card says an added pack is kept for this visit only. The areas the
game never drops (the settings, packs' data and these packs) count as the page's other use of
the browser's room, so they leave less for the pack and map cache.

A pack is written to IndexedDB behind the card's "Added": a write the browser then refuses (its
quota, a full disk) is reported only in the console. Storage that answers too slowly when the
page loads (see above) is skipped for that visit, so the card and the game show none of the packs
kept earlier until the next visit.

The page calls the game's `personal_pack_add(name, bytes)` (returns `""` once handed to the
page's storage, or a note when it is kept for this visit only; throws with why a pack is refused), `personal_pack_remove(name)`
and `personal_pack_names()`; `personal.mjs` is the page's side of it, tested without a browser
in `tests/personal.test.mjs`. Builds before them don't have these: the card then stays hidden.

## Loading screen

A page can keep a loading screen of its own over the game's canvas, from Enter until the arena is
on screen, by defining `globalThis.ossLoadingStage`. The game calls it once each time where it has
got to changes; a page without it is fine (nothing happens), as with `ossGameEnded`.

```js
globalThis.ossLoadingStage = (stage, detail, percent) => {
  // stage: what is happening; detail: the game's status line; percent: 0-100, or -1 for none
};
```

| `stage` | When |
|---|---|
| `connect` | the game is opening the connection to the zone (again, after a zone sends it on to another) |
| `signin` | connected; the login is on its way |
| `enter` | logged in, or the zone's registration form sent: entering the arena |
| `download` | the arena's map and LVZ files are being fetched (`percent` rises) or read from the cache |
| `prompt` | the zone waits on a question shown over the game (creating the name, its registration form): take the loading screen down until another stage comes |
| `replay` | a recording is being played back instead of a zone |
| `playing` | in the arena (`detail` empty, `percent` 100): take the loading screen down |

`detail` is the line the game's own connecting screen shows ("Logging in...", "Downloading
arena.lvl..."). A stage can be told more than once in a row when only `detail` or `percent` changed;
nothing is told twice unchanged.

## Configure

`config.json`, beside `index.html`:

| Key | Meaning |
|---|---|
| `name`, `blurb` | the zone's name and one line under it on the login form |
| `zone` | the zone as `host:port`. The game connects only to this zone, and the gateway must forward to it |
| `gateway` | the gateway's WebTransport URL, e.g. `https://zone.example.org:4543/play/transport` |
| `certHash` | empty for a gateway with a CA-signed certificate. For a self-signed one: its SHA-256 in hex (the browser accepts these only for ECDSA P-256 certificates valid for under 14 days) |
| `security` | a `--security` word (`vie`, `opensec`, ...), or empty for the game's own order |
| `arena` | the arena to enter, or empty for the zone's default. `?arena=` in the page's URL overrides it |
| `links` | optional `register`, `forgot` and `website` links shown under the form |

## Host

- Serve the folder over HTTPS (browsers allow WebTransport only on a secure page) from an origin the
  gateway accepts: the gateway checks `Origin` exactly.
- Serve `.wasm` as `application/wasm`. Browsers refuse to stream-compile it otherwise.
- `config.json` should not be cached for long. The page asks for it with `no-cache`.

## Test locally

oss-server's test-zone kit runs a zone, a gateway (with a self-signed certificate) and a page on one
machine. It stays in the foreground, so in a second terminal build this page into the kit's page folder,
and the kit serves this build:

```bash
deploy/test-zone/local-test.sh --packs <oss-client>/examples <workdir>   # in oss-server
web/build.sh <workdir>/web/play                                           # in oss-client
```

Open the page the kit prints (`http://localhost:8000/play/` by default). `localhost` counts as a
secure page, so no certificate is needed for the page itself. Log in with any name and the zone password
the kit prints. Esc opens the menu, where 1–8 picks a ship. Arrow keys fly the ship and Ctrl fires.
Type and press Enter to chat.

The browser's console shows the game's log, including any panic. A tab the browser hides or throttles
stops drawing frames, and with them the game's network loop, so a zone may move a player in a background
tab to spectator for lag.
