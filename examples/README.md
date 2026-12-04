# Example packs

Small packs for trying the client's pack support and for starting your own. Each folder is
the pack's source; the zip beside it is the pack as a zone serves it, made with
`oss-pack pack`. [docs/packs.md](../docs/packs.md) says how to make, check and try a pack.

| Pack | pack_id | Version | SHA-256 of the zip (its identity) |
|---|---|---|---|
| [Voice Menu](voice-menu) | `example.voice-menu` | 1.0.0 | `3948b4939a6787ccf7b11f19b5022bdc174db387e8c436f910aaa55ae6417e1a` |
| [Arena Clock](arena-clock) | `example.arena-clock` | 1.0.0 | `a4fbd9fdc2dbc44022ebaeadb3025a58b7555eb7b52d79760505b1e41c4a21ba` |
| [Chimes](chimes) | `example.chimes` | 1.0.0 | `e19145ece77f17f40b266deade950190cfecb2e2a51a2e848207900a73650c8c` |
| [Kill Streak](kill-streak) | `example.kill-streak` | 1.0.0 | `1de9a4d6f7a768d216b737a61fc520c9581c984effe1296f85ff3f9038393a7e` |
| [Big Ship](big-ship) | `example.big-ship` | 1.0.0 | `ca081921b7af909b87b43a91469e163faa42cd0a34620bb50eb1bb5af5d0e52d` |
| [Zone Commands](zone-commands) | `example.zone-commands` | 1.0.0 | `751b8331799e15a58bdfe7c5fdad43eb130b77aee668be02d79c1bd2650f1d84` |
| [Lighting](lighting) | `example.lighting` | 1.0.0 | `f97897a1e3200df6b9d85f0d5cc5f876cf464622ae59fa2ba9beac1be6a6a3c4` |

- **Voice Menu**: a key opens a menu; a digit or a click asks the zone to play one of three
  clips to everyone in the arena holding the pack, and the zone's answer plays it. Needs a
  zone running the `voice` module.
- **Arena Clock**: a small HUD panel showing how long you have been in the arena and how
  many other players are in view. F9 (or F10 or F11, whichever is free) hides and shows it.
- **Chimes**: a short tone when you enter an arena, when your ship changes and when a player
  comes into view. Its sounds play under "Pack sounds" in the client's volume settings.
  The tones are made from sine waves by
  [scripts/example-tones.py](../scripts/example-tones.py); nothing is recorded.
- **Kill Streak**: counts kills without dying, from the `on_kill` hook alone. Your second,
  third and later kills in a row show a banner and play a rising tone (also made by
  `example-tones.py`), and ending someone's streak of three or more says so. Anyone typing
  `!streak` in public or team chat shows the arena's current streaks for a few seconds
  (`on_chat`).

- **Zone Commands**: the zone's commands in a panel on a key (the first free of F10, F9
  and F8), from `oss.commands()`. Digits or clicks pick a category, then a command, to read
  its full help; 9 goes back and 0 turns the page. It only shows commands: the player still
  types one in chat, where Tab completes the name. A pack cannot read typed letters, so the
  list is browsed, not searched; searching by name is the chat line's (`?` then Tab).
  It needs a zone that supports command discovery, and shows an empty list otherwise.
- **Big Ship**: no script, one ship sheet (`[[ship_sheet]]` id 1): a larger hull in 56-pixel
  frames, for a zone that gives a ship a 28-pixel radius with `SHIP_VISUAL` (spec page
  `ship-visual`). oss-server's `shipvisual` module does that from an arena's `[ShipVisual]`
  section (`JavelinRadius = 28`, `JavelinSheet = example.big-ship:1`). Clients holding the pack
  draw that ship with this sheet; others draw the stock ship. The sheet is drawn from polygons
  by [scripts/example-ship.py](../scripts/example-ship.py); nothing is copied.
- **Lighting**: no script, a `[lighting]` table and one look file. Holding it turns on the
  client's lighting: shots, mines, explosions, thrust, portals and ships light the walls,
  bricks and map objects round them; the sources and the HUD are drawn as always. The look
  file writes out the client's own levels, so a zone can copy it and change what it likes.
  [docs/lighting.md](../docs/lighting.md) says what each line does.

All seven are GPL-2.0-or-later, like the rest of this repository. All but Big Ship need
nothing from a zone but to be offered (Zone Commands shows an empty list without command
discovery), and `scripts/playtest.sh` offers those six to its local zone as optional
packs, so the Packs menu (Esc, then P) can turn each one off. oss-server's test zone kit
offers Big Ship with `prepare-zone.sh --ship-visual "Javelin 28 example.big-ship:1"`.

A zone names a pack by the SHA-256 of its zip, so the hashes above are what a zone that
serves these zips pins. A test (`crates/oss-pack`, `the_examples_list_matches_the_zips`)
fails when a zip, its folder and this table disagree. After changing a pack, raise its
version, run `oss-pack pack examples/<name> -o examples/<name>.zip` and update the
table.
