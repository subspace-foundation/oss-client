# The game's HUD

How this client draws parts of the in-game HUD that come from Continuum's stock images.
Where each part goes, and how a player or pack moves it, is in lua-client-api "HUD slots".
How the player moves parts is in [settings.md](settings.md).

## The status panel

At the top right, under the energy number, the client draws Continuum's status panel
(`disp.bm2`, 84×68). Its digit cells show four numbers in `led` digits (`led.bm2`, ten
7×10 frames, 0 to 9):

| Row | Cells | Number |
|---|---|---|
| First | four | the player's frequency |
| Second, left | two | flags carried |
| Second, right | two | flags the player's team holds |
| Third | four | the player's bounty |

- Numbers are right-aligned in their cells, and blank cells stay empty. A number with
  more digits than its cells shows the largest that fits: a bounty over 9999 shows 9999.
- The panel sits flush with the right edge, 5 pixels below the top. Its top band is
  drawn behind the energy number only while both parts are where the client puts them
  and Boxed HUD is off. Otherwise the panel is drawn from under its band.
- The status lines the panel has no cell for are drawn as text to its left, on the rows
  of its cells: REC or REPLAY by the frequency, the flag-drop timer by the flags, and the
  crown's time by the bounty.
- It is not drawn while spectating, like the energy number.
- The panel and those lines are the `status` slot: (screen width − 216, 29, 216, 44).
  The player can move or hide it, and reset it to that place, like any other part.
  The slot starts under the panel's band, clear of the energy number's slot.
- A pack or a HUD style can replace `led` (packs.md, "Stock sheets"), and the
  replacement is drawn in the panel. Level files replace only the sheets nullspace lets
  zones replace, which leaves out `led` and `disp`.

**Defaults from sources; to confirm against a Continuum screenshot.** No Continuum
client could be run to measure this panel. Its place and cells come from these sources,
which agree with each other:

- the stock images themselves, whose unlit digit cells are part of `disp.bm2`;
- a 2010 list of every Continuum graphics file, which calls `disp.bm2` the background
  of the display in the upper right and `led.bm2` the font of its digits;
- a 2003 player guide, which lists that corner as energy, frequency, flags and team
  flags, then bounty;
- pspace, an open-source Subspace client (BSD-3-Clause), which draws `led` digits into
  `disp.bm2` at the cells above.

A Continuum screenshot at default options will settle where the panel sits and how its
cells fill. Any correction changes these defaults only (oss-client#626).

## `radarh` and `radarv`

`radarh.bm2` (75×7) and `radarv.bm2` (7×62) are the lines under and to the right of the
old SubSpace radar. Continuum stopped drawing them, and so does this client. Packs and
HUD styles may still replace them, as pack-format requires, but nothing draws them.
