# Lighting

Shots, mines, explosions, thrust, portals and ships can light the walls and map objects
round them. The client has the light pass built in, but a zone turns it on: it is drawn
only in a zone that offers a pack with a `[lighting]` table, and only while the player has
that pack enabled. Anywhere else, and in Continuum, the frame is the classic one. The rules
are the extension spec's `lighting` page; this page is how this client follows them.

## What it does, and what it never does

- **Only surfaces are lit**: tiles, walls, bricks, asteroids, stations, doors, goals, flags
  and prizes. A wall next to a bomb takes some of the bomb's colour; empty space stays black.
- **The source never glows.** Shots, ships and explosions are drawn after the light, as in
  the classic frame, so a bomb looks like a bomb and a ship is never washed out.
- **Nothing is darkened** and nothing casts a shadow. The only exception is the starfield,
  which a look's `background` may dim.
- **The HUD is never lit.**
- **Off is classic.** With no lighting pack, or every cap at 0, the client draws the frame
  it always did, with the same draws in the same order.
- **It changes nothing in the game.** No position, hit or setting depends on it, and nothing
  is sent to the zone.

A light's colour is its sprite's own: a red bomb lights red, a blue one blue. Its strength
follows the sprite's brightness, so an explosion's light fades with its last frames.

## A lighting pack

A pack turns lighting on with a `[lighting]` table in its `manifest.toml`. It needs no
script:

```toml
[lighting]
look = "assets/lighting.txt"                       # optional: the look file
emissive = { tiles = "assets/tiles.glow.png" }     # optional: glowing pixels per sheet
```

An empty `[lighting]` table turns lighting on in the client's own look. If a zone offers
several packs with the table, the first in the zone's list is used. A player's own
personal pack with the table, while it runs (offline, or where the zone allows all personal
packs), lights the game for that player ahead of the zone's packs ([packs.md](packs.md#lighting)). The
[Lighting](../examples/lighting) example is a ready one: its look file writes out the
client's own levels, so a zone can copy it and change what it likes. `scripts/playtest.sh`
offers it to its local zone, and the Packs menu (Esc, then P) turns it off and on.

### The look file

UTF-8 text, at most 16 KiB. Lines are `key = value`; `;` and `#` start a comment;
`[section]` lines are ignored. A bad line is skipped and logged, never fatal.

```ini
intensity = 50        ; light on surfaces, percent 0-100 (the client's own: 60)
bloom = 30            ; glow of emissive masks, percent 0-100 (the client's own: 40)
background = 70       ; starfield brightness, percent 0-100 (the client's own: 100)

bombs.radius = 120    ; game pixels, 0-256
bombs.strength = 90   ; percent, 0-100
mines.color = 40c0ff  ; RRGGBB, or "sprite" for the sprite's own colour
ships.strength = 0    ; ships give no light here
```

The kinds are named after the sheets their lights come from, with the client's own levels:

| Kind | Radius | Strength | Kind | Radius | Strength |
|---|---|---|---|---|---|
| `bullets` | 26 | 45 | `warp` | 76 | 80 |
| `shrapnel` | 16 | 30 | `exhaust` (thrust) | 20 | 22 |
| `bombs` | 68 | 85 | `rocket` | 30 | 40 |
| `mines` | 50 | 55 | `ships` | 30 | 12 |
| `explode0` (bullet hit) | 40 | 70 | `warppnt` (portal) | 20 | 35 |
| `explode1` (ship) | 112 | 100 | `repel` | 62 | 60 |
| `explode2` (bomb) | 98 | 100 | `powerb` (ball) | 20 | 35 |
| `empburst` | 98 | 80 | | | |

Ships from a pack's ship sheets light as `ships`.

### Emissive masks

A mask is a PNG under `assets/` the size of the sheet it belongs to, as the client draws
that sheet. Black and transparent pixels do not glow; every other pixel is added on top of
the sheet at the same place, in its own colour, scaled by the `bloom` level. That is how a
zone makes the lamps in a tileset or the lights on a station glow. A mask may belong to
`tiles` (the map's tileset), `wall`, `over1` to `over5`, `goal`, `flag`, `prizes`, `ships`,
or any kind above. A mask of the wrong size, or for any other sheet, is left out. All
masks share one texture of at most 2048×2048; a mask that does not fit is left
out.

## The player's caps

The settings file's `[lighting]` section holds the player's caps. Each is 0 to 100, a share
of what the pack's look asks for, so a cap only ever lowers it:

| Key | What it scales |
|---|---|
| `light` | The light on surfaces. 0 = none |
| `bloom` | The glow of emissive masks. 0 = none |
| `flash` | The light of explosions, warps and repels, on top of `light` |

All three are 100 by default. With all three at 0 lighting is off even where a zone
offers it. Disabling the pack in the Packs menu does the same for that zone.

## Cost

Lights cost nothing until a lighting pack is on: an unlit frame is batched and drawn as
before. With it on, the client draws every light on screen in one instanced pass (at most
256 a frame; past that the weakest are dropped), and the masks in one more. Each pass is
skipped when its level is 0. `OSS_PERF` reports lights per frame beside the other work
counters.

Measured on an Apple M-series laptop at 2560×1600, in the sandbox on autopilot (`OSS_PERF`,
15–20 s runs, release build). The display paces frames at 240 Hz (about 4.1 ms), so the
numbers say whether lighting fits inside a frame, not its exact GPU time:

| Run | Lights a frame | Draws | Median frame | p99 frame |
|---|---|---|---|---|
| No lighting pack | 0 | 3 | 4.08–4.11 ms | 9.37–9.44 ms |
| Lighting pack | 15 | 6 | 4.07 ms | 9.28–9.36 ms |
| Lighting pack, 256 lights of explosion size covering the screen (a test build) | 256 | 6 | 3.95–3.98 ms | 9.36–9.62 ms |

The CPU side (building, writing and encoding the frame) changed by under 0.05 ms. On this
machine lighting costs no frames even at the 256-light cap; on a weaker GPU the light pass
is the part to watch, and the `light` cap at 0 skips it.

The passes use only what WebGL2 offers (instancing, the vertex index, a `dst`-colour blend;
no storage buffers), so a browser build can draw the same thing.

## Where it came from

The light pass and its shader are Dare's client lighting (GPL-2.0, like this repository),
taken as it is. Two things changed: a zone turns it on with a pack instead of a file in its
`.lvz`, and the player's caps live in `[lighting]` instead of `[clarity]`.
