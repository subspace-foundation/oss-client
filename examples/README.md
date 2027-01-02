# Example packs

Small packs for trying the client's pack support and for starting your own. Each folder is
the pack's source; the zip beside it is the pack as a zone serves it, made with
`oss-pack pack`. [docs/packs.md](../docs/packs.md) says how to make, check and try a pack.

| Pack | pack_id | Version | SHA-256 of the zip (its identity) |
|---|---|---|---|
| [Voice Menu](voice-menu) | `example.voice-menu` | 1.0.1 | `1d61bd3802d54b7a538da4982f5588799eb07efcbd9f55a4d0750fbd4b6805a7` |
| [Arena Clock](arena-clock) | `example.arena-clock` | 1.0.1 | `792c53fff024d8e52e48ce76d91005d5382640f79f3fbc1d9b646331d438eaf9` |
| [Chimes](chimes) | `example.chimes` | 1.0.1 | `e35ba88c7559d881ce4ec0731788931a9a0438447c158011138af8fcc732f57c` |
| [Kill Streak](kill-streak) | `example.kill-streak` | 1.0.0 | `1de9a4d6f7a768d216b737a61fc520c9581c984effe1296f85ff3f9038393a7e` |
| [Big Ship](big-ship) | `example.big-ship` | 1.0.0 | `ca081921b7af909b87b43a91469e163faa42cd0a34620bb50eb1bb5af5d0e52d` |
| [Zone Commands](zone-commands) | `example.zone-commands` | 1.0.1 | `3bca5c3b3bdd13dc3919805fc9cf4fad9aa4dcd8ad57577498758d25330dd588` |
| [Lighting](lighting) | `example.lighting` | 1.0.0 | `f97897a1e3200df6b9d85f0d5cc5f876cf464622ae59fa2ba9beac1be6a6a3c4` |
| [Skins](skins) | `example.skins` | 1.0.0 | `dd4a2567cce42e5d50d97634d41db5e3a1afa5a69b5bb3bfb44826fd0402901c` |
| [Time Trial](time-trial) | `foundation.time-trial` | 1.6.0 | `250d87ef89d0e1910884cf943250062f69b20d9b2d28564e777f1d69f5af539e` |
| [Hill](hill) | `foundation.hill` | 1.1.0 | `5ae2edd570a3da4b474e2c29b75f0409af877b93015f6c53626356c2b2fcf967` |
| [Neon HUD](neon-hud) | `foundation.neon-hud` | 1.0.2 | `87c17dedc4d592a59387c6e3d44792e5b00cf0cda2fef1d7cce91d4eaf4e96be` |
| [Name Effects](name-fx) | `foundation.name-fx` | 1.4.1 | `a548d1c3bf1589472027b56a00fdaff46482665cf70e3546db295203b41e6dc5` |
| [Control Deck](control-deck) | `foundation.control-deck` | 1.0.1 | `0e0b406e3e5d653eb568ce329ba5c0c8af47b23aa16f0d798e9462c5b2371a4d` |
| [Arena Board](arena-board) | `foundation.arena-board` | 1.0.2 | `717d07faa7cb6b73b4d9c6baa6253ba2580365264778aa00048a41b843889f6b` |
| [Fireworks](fireworks) | `foundation.fireworks` | 1.0.1 | `02ccd5c6875ff2594b47b8c07ba9e619eb1f3ddadf36ff2247a0412d26f827c1` |
| [Soundtrack](soundtrack) | `foundation.soundtrack` | 1.0.1 | `4a208dbd23146d5dfa725d42f1ce843540392101eeee6e92ce16c7cad1fae9e6` |
| [Round HUD](round-hud) | `foundation.round-hud` | 1.1.2 | `f0a83a9d2dbe19bcceccb8b8deb9fe7fbae989c436ae1920800033e6f423800d` |
| [Escort HUD](escort-hud) | `foundation.escort-hud` | 1.1.1 | `e24328d719d828efebd82dc34929241e323dcf31fffdb7096480cbaeb130e5d0` |
| [CTF HUD](ctf-hud) | `foundation.ctf-hud` | 1.1.3 | `bb6c57cb3623b0e69667842e7f57671dca339d8eda3fe645ef225dfe8266ead9` |
| [Hold Base HUD](hold-base-hud) | `foundation.hold-base-hud` | 1.1.2 | `9896b36b6c4161f11118cc570e6da060a0c228cae28e554e4c29c34a244d7df6` |
| [Orbital Exchange](shop) | `example.shop` | 0.4.0 | `3d4fb20be4da21c2759eb42914ac18187723b633569014162e3bdc6e4aa767a3` |
| [Matchmaking](matchmaking) | `example.matchmaking` | 0.2.0 | `0544f2ae3f05a151a0e29cb41eeba787b75eb5d2d769fd452e3042d6ea32e50c` |
| [NPC HUD](npc-hud) | `foundation.npc-hud` | 1.0.0 | `fb8658ad1ef5c1a74c06852a9ec959df9d80179600860073bd6df56599ccec27` |
| [HUD Panels](hud-panels) | `example.hud-panels` | 1.0.0 | `08b7f9fbfc500fd1534a81a08f65535909ec12e9da5186f5a012b03b48719b01` |
| [Compact HUD](compact-hud) | `foundation.compact-hud` | 1.0.0 | `bf9eb9316c3a8be7fc5a2a2d95b12c110d189de4561f4e6f30a330db8804f59d` |
| [Player Card](player-card) | `example.player-card` | 1.0.1 | `8b284ae775c2b95196ad98ebfb65ed36570f9334e49706ee4e63722c7c69f5c6` |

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
- **Skins**: no script, three Warbird skins (`[[ship_sheet]]` ids 1 Ember, 2 Glacier and 3 Gold,
  each with `skin_ships = [0]` and a roll image). A skin changes how one player's ship looks
  to everyone, and nothing else: the ship keeps its radius and settings (spec page
  `ship-visual`, "Skins"). oss-server's `skins` module gives them to players: the zone lists
  them in `[Skins]` and says who may wear each, staff grant earned ones with `?grant skin`, and
  players pick one with `?skin`. Clients holding the pack draw the skin; others, and players
  who turn on "Stock ships only", draw the stock Warbird. The sheets were rendered by
  [tools/ship-kit](../tools/ship-kit) from its own test fighter, one team-colour tint each:
  `blender -b --python shipkit.py -- --model examples/test-fighter.glb --out fighter.png
  --frame 36 --no-base --tint ember=#e0602a --tint glacier=#58b8f0 --tint gold=#e8c040
  --roll-sheet --camera perspective --outline '#101018' --pack skins --pack-id example.skins
  --skin-ships warbird`.
- **Lighting**: no script, a `[lighting]` table and one look file. Holding it turns on the
  client's lighting: shots, mines, explosions, thrust, portals and ships light the walls,
  bricks and map objects round them; the sources and the HUD are drawn as always. The look
  file writes out the client's own levels, so a zone can copy it and change what it likes.
  [docs/lighting.md](../docs/lighting.md) says what each line does.

- **Time Trial** (a showcase pack, `api_version = 2` from 1.3.0): a race against the clock through gates drawn in the
  arena. Fly through START, then every gate in order and back: the panel shows the lap time
  and, at each gate, how far ahead (green) or behind (red) of your best lap you are, and your
  best lap flies beside you as a ghost. An arrow by your ship points to the next gate while it is far.
  Best times, splits and the ghost are kept per zone with `oss.save`. Courses come from the
  zone first: staff the zone lets configure the pack press Setup (F8, F9 or F10, the first the
  editor key left), lay a course with the editor's letters, and it is saved in the zone's pack
  settings for everyone in the
  arena (oss-server's `packsettings` module; spec page `pack-settings`). From 1.4.0 an arena's
  owner can also place its course on the arena's map through a feature's pack choices, which the
  zone writes to the same settings: `feature.start` (the start line, two tiles), `feature.gates`
  (the checkpoints, in order) and `feature.finish` (a finish line, if the lap does not end back
  at the start), each tiles `tx,ty` separated by `;`. That "Arena course" is listed with the
  zone's courses, and a value not in that form is skipped. Without a zone course,
  they come by arena name from `scripts/courses.lua` (one is included for the bundled `scf`
  arena, and three for Wormhole's `race` arena). An arena may list several courses: every START is drawn and the
  one you fly through is the one you race, each with its own best. A course may have a finish
  gate of its own instead of ending back at START. The editor key
  opens a course editor that lays one by flying it; your own course comes before the zone's.
  Entering an arena with no course, a banner says so once, with the key that lays one; nothing
  else is drawn there.
  The key is F8, or F9 or F10 when the player has bound the game to it (a key that types is
  never used, so no chat message opens the editor; with none free the pack says so once). While
  the editor is open it takes the keyboard's letters, and flying and firing work as usual: A
  adds a gate where you are, D (or Backspace) removes the last, S then S again saves it for you
  alone and prints a line ready for `courses.lua`, and Esc or the editor key closes it unsaved.
  Saving resets your best lap on that course, and the panel says so before the second S. A
  course needs at least two gates: saving fewer drops your own, and the arena's, the zone's or
  `courses.lua`'s course is raced again. The client hands the letters back after four seconds
  without one; the editor stays open, and its key takes them again. Any other letter or digit,
  or Space, hands what was typed since then to the chat line as a message. It needs nothing from a zone. Its tones are made by `example-tones.py`,
  and its gate ring and arrow by `example-art.py`.
  It is cheap to run: it has no `on_tick`. A step 20 times a second (a timer) reads the ship
  and checks the gates, so its draw hooks run after a step or an event, not on every tick. The
  gates are tinted ring images on the world layer, and the client pulses the next one. A step
  checks the whole way the ship flew since the last one, so no gate is missed. It dates a
  crossing by where the ship passed closest to the gate's centre, as precisely as per-tick
  timing.
- **Hill** (a showcase pack, `api_version = 2`): a ring the teams fight over, run by the zone. A team alone in
  the ring takes it, the team holding it scores a point a second, and the first to the target
  wins the round. The pack draws the ring in the world in team colours (yellow yours, blue
  another team's, a red pulse while contested) with an arc for capture progress, an arrow to it
  when it is off screen, a panel with the capture meter and the scores, and a banner and a tone
  when the ring is taken or lost and a round is won. It needs a zone running oss-server's
  `hill` module (spec page `hill`); players without the pack still play and are told in arena
  messages. It draws only when something changed (API 2): the ring in the world once per
  `STATE`, and the HUD on each message, and on every tick only while the arrow is needed. It
  needs a client that supports API 2.

- **Neon HUD** (a showcase pack for pack graphics, `api_version = 2`): a kill feed at the
  right whose glass rows slide in, glow and fade; a streak banner from your second kill in a
  row, in big display letters that pop in over a pulsing glow with a burst of sparks and a
  tone; sparks in the world where your kill died; an energy ring round your own ship that
  spins, cyan when full and pink and pulsing when low; and stat cards (kills, deaths,
  streak) whose numbers pop when they change. All the motion is run by the client from
  `key`, `ease`, `from`, `spin`, `pulse`, `follow` and `oss.burst`
  ([docs/packs.md](../docs/packs.md), "Graphics (API 2)"). It has no `on_tick`: a timer
  step four times a second does its upkeep, its draw hooks read no live game state, and the
  ring follows your ship on the world layer, so its hooks run after a step or an event
  rather than on every tick and it stays well under the CPU cap, in the browser too. A key
  (the first free of F9, F10 and F11) plays a pretend kill, to see it without a fight. Its font and images are drawn by
  [scripts/example-art.py](../scripts/example-art.py) and its tones by `example-tones.py`;
  nothing is copied. It needs a client that supports API 2; an older client refuses it.
- **Name Effects** (a showcase pack, `api_version = 2`, `cosmetic = true`): animated effects
  on other players' names, chosen in the zone: 1 flames, 2 sparkles, 3 smoke, 4 electric
  arcs, 5 frost, and 6 stars and a comet in orbit. The flames are a band of fire rising from
  the name's baseline, behind the letters, to a little above the capitals, drawn pixel for
  pixel from an 8-frame PixelLab strip (`flames.png`; where it comes from, and its
  GPL-2.0-or-later or CC BY 4.0 licence, is in `name-fx.ART.md`): pieces of the strip fill
  each name's width, never scaled, in narrow bands
  that each flicker on their own frame, some mirrored, so the fire never moves in step. The zone says who wears which in `DATA`
  (spec page `name-effects`); oss-server's `nameeffects` module does that from
  `[NameEffects]` in global.conf, staff grant earned ones with `?grant name-effect`, and
  players pick one with `?nameeffect`. The pack draws only round the name labels the client
  draws, on the under layer, so an effect never covers a ship or a name; and it keeps to a
  budget: the full effect on the 8 labels nearest the middle of the screen, a glow alone on
  the next 16 (the spec's), at most 24 particles per name, and a half-second fade when a
  label goes. Its shapes follow their ships (`follow`) and it draws only in a timer step, so
  it costs nothing on the ticks between steps. It asks the zone for the table when it starts, so it
  works when turned on mid-game. Classic clients and players without it see plain names. Its
  images are drawn by [scripts/example-art.py](../scripts/example-art.py); nothing is copied.

The next five show what a pack can do with API 2 (`api_version = 2`), one area each. Each takes a
key (the first free of F9, F10 and F11): a preview to see it without a game, or, for Control
Deck, its window. Their fonts
and images are drawn by [scripts/example-art.py](../scripts/example-art.py), their sounds by
`example-tones.py` and their music by [scripts/example-music.py](../scripts/example-music.py);
nothing is copied. They need a client that supports API 2.

- **Control Deck** (widgets and saved data): a window, "Control Deck", that sets up a small
  HUD of your own: a reticle round your ship with your callsign over it, a compass strip that
  turns with your ship, and a speed bar. The window has every kind of widget: toggles for
  each part, sliders for the reticle's size and the glow, a text field for the callsign, a
  list of colour themes, and Save and Reset buttons. It can be dragged, folded and closed;
  what Save keeps (`oss.save`) comes back next time. The key opens and closes it.
- **Arena Board** (game state): a scoreboard from what the client knows: team scores
  (`oss.scores()`, or points added up per team), team sizes, the top six pilots with kills
  and deaths, and a bar of the ships in view per team. Flags and balls get a marker on
  screen and an arrow at the screen's edge off it, in team colours, and goals and flag wins
  a banner. The key shows it with pretend players, flags and balls.
- **Fireworks** (graphics): every kill on screen sends up a firework where the ship died: a
  rocket climbs with a glowing tail, bursts into stars that fall and sparks, a shock ring
  grows and fades, and your own kills burst gold with a callout in big letters. A shield
  bubble turns and pulses under your ship and your team's, on the under layer, and light
  trails follow the ships on screen. Its sounds are placed where they happen. The key sends
  up a show of five rockets.
- **Soundtrack** (sound and music): two looping tracks in Ogg Vorbis, "Arena" and "Drift".
  Music fades in when the pack starts; picking the other track crossfades to it, and turning
  it off fades it out. Your kills play a pluck that rises in pitch with each kill in a row,
  from the third a fanfare (under one key, so it never stacks), and dying stops the fanfare.
  Kills you see play a soft blip placed where the ship died, and picking up a flag a chime.
  A window shows what is playing with bars that move on the beat, a music switch, the track
  list and an effects volume. The music plays under "Pack music" and not at all when "Allow
  pack music" is off. The key plays a pretend run of events.
- **Round HUD** (a game-mode HUD): timed rounds run by the pack: a warm-up that counts down 3,
  2, 1 and GO, a two-minute round in which each kill scores for the killer's team, team bars
  with a rising "+1", a clock that turns red with a tick in the last ten seconds, and a
  banner for the winner. When the zone runs a game mode and sends
  [`game-hud`](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/game-hud.md)
  `DATA`, it shows the zone's phase, clock, objective and team scores instead, with the zone's
  banners and "+N" pops, and goes back to its own round after 15 seconds without a
  `HUD_STATE` or on leaving the arena; the markers and track of game-hud 0.2.0 are Escort
  HUD's. When the zone only shows a timer or team scores, it shows those. The key starts a
  short preview round with pretend kills.
- **Escort HUD** (a game-mode HUD): the client side of a zone's Escort game, drawn from the
  [`game-hud`](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/game-hud.md)
  messages it sends. The beacon turns through a 40-frame sheet in your team's colour as it
  follows the route, with a breathing core glow, a turning ring of light and its push radius,
  which turns red while the beacon is held and amber while it goes back. The checkpoints
  ahead are marked, and an arrow at the screen's edge points at the beacon when it is off
  screen. At the top are the round, the clock, the objective and the round wins; under them
  the route's progress with its checkpoints, a pip for each player pushing, and HELD or
  GOING BACK. A hum plays while the beacon moves, a chime at each checkpoint, an alert when
  it is held, and music for the final push. The key plays a preview round without a zone.
  It shows any mode's markers and track. From 1.1.0 it offers three layouts (pack-format 0.4.0
  `[[layout]]`), picked with the feature's pack choice `layout`, which the zone stores in the
  pack's settings as `feature.layout`: `classic` (the default, as above), `minimal` (one line in
  the top right corner: the clock, the round wins, the progress and a small bar) and
  `big-progress` (the route's progress large at the top middle, with a wide bar and the
  percentage); any other value draws `classic`. Needs a zone running oss-server's `escort` module
  with the pack set as its HUD pack. See [Escort HUD's art and sounds](#escort-huds-art-and-sounds).
- **CTF HUD**: the HUD for oss-server's `ctf` (capture the flag) module, drawn from the
  game-hud messages it sends. At the top are the round, the clock, the objective and the
  captures, yours first; under them a row for each flag: HOME, TAKEN BY and the carrier's
  name (the player the client shows nearest the carried flag, or YOU; a name too long for
  the row is cut with `..`, and the flag's own label shortens to YOURS or THEIRS while it
  is carried), DROPPED or CONTESTED. Each flag is drawn in the world in its team's colour, with a turning ring
  while carried and a pulse while dropped, and an arrow at the screen's edge points to a
  flag away from home and off screen. Sounds play when your team takes the other flag,
  when yours is taken, when a flag goes home, at a capture, and for a win or a loss. A
  player on neither team sees both by frequency. The key (the first free of F9, F10 and
  F11) plays a preview round without a zone. It offers three layouts (pack-format 0.4.0
  `[[layout]]`), picked with the feature's pack choice `layout`, which the zone stores in the
  pack's settings as `feature.layout`: `classic` (the default, as above),
  `minimal` (one small line in the top right corner: the clock, the captures and a small
  flag each, with a word only while it is away) and `big-score` (the captures large at the
  top middle, the clock under them, the flags' rows at the bottom); any other value draws
  `classic`. Needs a zone running oss-server's `ctf` module
  with the pack set as its HUD pack. See [CTF HUD's art and sounds](#ctf-huds-art-and-sounds).
- **Hold Base HUD**: the HUD for oss-server's `hold-base` module, drawn from the game-hud
  messages it sends. At the top are the round, the clock and the objective; under them who
  holds the base (HELD BY a team, BASE CONTESTED, BASE EMPTY or BASE NOT HELD) and a bar for
  each team (up to 8) of its seconds held against the seconds to win, which the pack reads
  from the objective, yours in your colour and each other team in its own. The module
  sends no marker for the base, so the holder is the team whose seconds rose in the last
  state; with none it is NOT HELD, contested and empty looking alike. A zone that also
  sends a `zone` marker for the base gets held, contested and empty exactly, the base drawn
  in the world, and an arrow at the screen's edge toward it. Sounds play when your team
  takes the base, when another takes it from yours, each second while a team is within 5
  seconds of winning, and for a win or a loss. The key (the first free of F9, F10 and F11)
  plays a preview round without a zone. From 1.1.0 it offers three layouts (pack-format 0.4.0
  `[[layout]]`), picked with the feature's pack choice `layout`, which the zone stores in the
  pack's settings as `feature.layout`: `classic` (the default, as above), `minimal` (one line in
  the top right corner: the clock, who holds the base in a word, and each team's seconds) and
  `big-score` (each team's seconds large at the top middle, then the clock, who holds the base
  and the objective); any other value draws `classic`. Needs a zone running oss-server's `hold-base` module
  with the pack set as its HUD pack. See [Hold Base HUD's art and sounds](#hold-base-huds-art-and-sounds).
- **Orbital Exchange** (a shop): the client side of the [`shop`](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/shop.md)
  page. Its HUD is quiet: the player's credits are one line of the client's own HUD text
  (`1,000 cr`), just above the radar by default, and a trade's message or a reward shows as
  plain lines beside it that fade (a trade's message after 4 seconds, a refusal's after 6).
  There are no panels or buttons on the HUD. The way in is the letter X, a menu key no other
  pack can hold, so the client's Esc menu lists it. If another pack has X, the shop takes O,
  K or J. Only with none of them free does the HUD show a small Shop button. Function keys
  aren't used, because packs share them. The window holds a market of the zone's catalogue
  by category, with Buy and Sell buttons, and a hangar of what each hull carries. Trading is
  always a click.

  The window comes in two styles, each its own view file over the same shop logic
  (`main.lua`, `wire.lua`). **Classic**, the default, is drawn only with the client's own
  panels, buttons, font and text colours, with no pictures, so it follows replacement
  graphics. **Modern** draws the pack's own plates and pictures. The zone sets the default
  style; a player can pick their own from the window's Style line, kept in the pack's saved
  data, unless the zone sets "Same style for everyone".

  Item pictures (modern) are matched by the item's key, which the zone sends from shop 0.3:
  the pack carries one for each key of the sample `items.conf`, and an item without a key,
  or with one the pack has no picture for, has none. Nothing is guessed from an item's name
  or stats. Every refusal the zone can send shows as a plain sentence, and a reply that
  never comes is reported.

  Its look (`[[setting]]`, spec pack-format "Look") lets a zone's staff choose, per arena:
  - the window's style, and whether players may choose their own;
  - where the credits sit: above the radar, top right under the energy number, under the
    energy bar, or hidden;
  - whether trade messages show on the HUD;
  - how long they stay (2 to 15 seconds).

  The pack reads these with `oss.look()` where the client has it, and otherwise from the
  zone's `look.` pack settings.

  It speaks shop 0.3 (item keys) and 0.2: a zone's `REWARD` (with why: a kill, time online, an objective, or the
  zone's own text) rises from the credits, joined by any more within a second, with one
  quiet sound. The window counts this visit's earnings since entering the arena. Exp is read
  but not shown: nothing uses it yet. From a 0.1 zone, which never says why, a money change
  outside the player's own trade is shown the same way; the inventory after a trade never is.

  An ability (a usable item) is used with the Use button on its panel in the market (either
  style), which counts down its cooldown, or from the HUD. Since 0.4.0 the hull's abilities
  continue the client's item column under its own items, one row each: where the client has
  item rows (lua-client-api 0.20.0's `ui.item_row`), in the client's own item frame and count
  tab, following the column wherever the player puts it, and dimmed with the seconds left
  while an ability cools down. On an older client the rows are a look-alike in the same
  place: the item's picture in an outline, its count, and the seconds left. A click on a row
  uses the ability.

  Needs a zone running
  oss-server's `items` module with a catalogue (its `zone/conf/items.conf` is a sample).
  Its art and sounds are drawn procedurally by
  [scripts/example-shop-art.py](../scripts/example-shop-art.py); no image-generation model
  was used. See [Orbital Exchange's art and sounds](#orbital-exchanges-art-and-sounds).
  Its memory margin is thin for the largest catalogues: every shape the page allows fits the
  client's 8 MB pack cap, but some of 3,400 to 3,900 items stop the pack under a 6 MB cap. A
  catalogue past what it can hold is dropped with "This zone's catalogue is too large".

- **Matchmaking**: the client side of the [`matchmaking`](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/matchmaking.md)
  page at 0.2.0. One window shows:
  - the zone's queues, with how many are searching, the estimated wait, the player's own
    state and wait, and any hold before they may search again, with Join, Leave and Leave all;
  - the player's group, with an invite field, Accept and Decline for an invite waiting, and
    Leave and Disband;
  - the match card: its phase and time left, each team's score, average rating and chance to
    win, and each slot with its ship, lives, rating and the ready, lagged-out and
    needs-a-sub flags, with a Ready button during the ready check;
  - a sub offer, with a button to take it;
  - the end of a match, with each player's rating change.

  Waits and holds count on the client between the zone's messages. A refusal shows as the
  zone's sentence, or a plain one when it sends none. The window opens by itself when a
  match is found, a sub is offered or a match ends; closed, it leaves one line at the top
  of the screen while there is something to follow, and clicking it opens the window.

  - **Keys:** one key opens and closes the window: F9, or F10 or F8, whichever is free. All
    three were checked against the original client's keys, which this client keeps as its
    defaults (`crates/oss-client/src/game/input.rs`, and [docs/playing.md](../docs/playing.md)).
    None of the three is bound on its own: F7 is attach, F11 spectate and F12 the frame rate,
    and the editing keys fire weapons. F8 does have a use with the Esc menu open, where it
    turns the engine sound on or off, and a key a pack binds reaches the pack with the menu
    open too. So the pack takes F8 only when F9 and F10 are both taken, and then the engine
    sound is left to the engine level in Options (Audio) or `engine_sounds` in the settings
    file. Everything else is a click.
  - **Older zones:** a zone at 0.1.0 sends `QUEUES` without the hold, and ignores `READY` and
    `GROUP`. There the pack hides its ready and group controls and says to use `?ready` and
    `?group`.
  - **Sounds:** its three tones, for a match found, starting and over, are made from sine
    waves by [scripts/example-tones.py](../scripts/example-tones.py); nothing is recorded.
    It draws no images.
  - **Needs:** a zone running oss-server's `matchmaking` module that speaks the page.

- **NPC HUD** (`game_hud = "0.3.0"`, API 2): the HUD for computer-controlled ships (NPCs),
  drawn from the game-hud page at 0.3.0 and the earlier messages. A zone that runs NPCs
  sends it what to show; the pack only draws, plays sounds and sends `DIALOG_PICK`.
  - **Prominence** decides how much a unit shows: 1 a name tag (`name - Lv n`, in its
    attitude's colour) and a marker (`!`, `?` or `$`); 2 also a bar over its ship (56 units,
    64 at prominence 4, a gold frame for elites); 3 also a compact bar under the energy bar
    while it fights you; 4 the boss bar under the energy bar, at its width: the name,
    title and level, phase pips, notches where the phases change, a trail of recent damage,
    the shield and the enrage clock. A `boss` banner shows the name large, then shrinks
    into the bar.
  - **Telegraphs**, red for where not to be and green for where to be, fill until the
    attack lands. **Hits** make a spark, and the damage rises and fades as a number.
  - **Dialogue** opens in a window with the unit's line and a list of answers: keys 1-6 or
    a click answer, and T talks to the nearest unit with a marker (a function key, F8, F7
    or F6, when the zone requires the pack and so may not have a letter).
  - The **XP bar** and level sit at the bottom centre, with a "+XP" floater and a LEVEL UP
    toast; a **loot** roll opens a window with each drop and its roll; the **quest
    tracker** on the right shows up to five goals, "???" for a hidden one, and the
    quest's clocks; a player's **title** shows under their name.
  - **Music** plays while a unit at prominence 3 or 4 fights you: the pack's own track for
    that unit when it has one (`sounds/music/<name>.ogg`), otherwise its boss or elite track.
  - **Look settings** (`[[setting]]`): the bar style, the colours, damage numbers, name
    tags, the XP bar, music, and where the boss bar goes. A client without `oss.look`
    reads the zone's `look.` settings itself.
  - **Needs:** a zone that runs NPCs and sends the game-hud messages at 0.3.0.

  Every position is in one module, `scripts/place.lua`. The boss bar uses `ui.ref` where
  the client has it, and otherwise the place this client draws the energy bar. A key (the
  first free of F9, F10 and F11) plays a preview from made-up messages. Its font, spark,
  tones and music are made by [scripts/example-npc-hud.py](../scripts/example-npc-hud.py).
  See [NPC HUD's art and sounds](#npc-huds-art-and-sounds).

- **HUD Panels** (API 2): the HUD slots API in one small pack. Two boxed panels at the top
  right, added with `oss.hud_panel`: your kills and deaths in this arena, and the flags by
  who holds them. The player can move, resize, hide and reset them in the HUD layout
  editor like the game's own parts, so the pack draws each one inside the rect `ui.slot`
  gives. It also asks to draw the energy number itself, and `on_hud_slot` says when that
  slot is its own.

- **Compact HUD** (API 2): a HUD *style*, and a starting point for one. With the HUD slots
  API it puts the radar at the bottom left with the chat above it, the items and the
  weapons as rows along the bottom, and the player list at the top right with the energy
  number beside it and the status lines and timed effects under it. A slot that follows
  another (the weapons on the items, the chat on the radar, the number on the list) follows
  it only while the style holds it, so a part the player moved, or a zone pack holds,
  leaves the rest where they were. It draws the energy
  bar itself: twenty segments in the bar's slot, green over half, yellow over a quarter
  and red under, with the number under them. When it loses the bar it draws nothing
  there; when it loses the radar it says once, in its log, why. Its own frame for the bar
  replaces the stock `hlthbar` sheet, made by
  [scripts/example-compact-hud.py](../scripts/example-compact-hud.py). See
  [How to make a HUD style](#how-to-make-a-hud-style). Screenshots: on its own
  ([compact-hud-alone.png](screenshots/compact-hud-alone.png)), and with another pack
  holding the radar ([compact-hud-radar-held.png](screenshots/compact-hud-radar-held.png)).

- **Player Card** (API 2): the client side of the [`player-card`](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/player-card.md)
  page at 0.1.0. Click a ship, on screen or on the radar, and a small card opens at the
  right of the screen: the pilot's name, the titles the zone shows, and for each game type
  their rating, wins and losses, matches played and rank. Drag the card by its title bar to
  put it anywhere; the client remembers where for each zone, for every ship, after a
  restart, and when the game's window is resized or the UI scale changes.
  The card keeps one width, and its lines wrap to it. The zone
  decides what a card holds; the pack asks once per selection, and again on Refresh.
  - **Answers:** a player who hides their card shows as hidden, one who left as not in this
    arena, and asking too often says to wait and Refresh. Your own card says it is yours,
    and, if you hid it, that `?card on` shows it again.
  - **PM** puts `:name:` in the chat line for you to finish and send; it isn't offered for a
    name the chat line would read otherwise (one with a colon, or starting with `#`, a
    squad). **Add friend** keeps
    the name on this machine with `oss.save` (about 780 names fit); it is never sent. A
    friend's ship is ringed in green while the game draws it, and their card says
    "(friend)". Unfriend takes them off.
  - **Keys:** none. Everything is a click, and the card's close box closes it until you
    select another ship.
  - **Needs:** a zone running a player card module that speaks the page. It draws no
    images and plays no sounds. `oss-pack new player-card <folder>` starts a pack from it.

All twenty-six are GPL-2.0-or-later, like the rest of this repository. All but Voice Menu, Big Ship,
Skins, Hill, Name Effects, CTF HUD, Hold Base HUD, Escort HUD, Orbital Exchange, Matchmaking,
NPC HUD and Player Card need nothing from a zone but to be offered (Zone Commands shows an
empty list without command discovery). `scripts/playtest.sh` offers seven as optional packs to
its local zone: Voice Menu, Arena Clock, Chimes, Kill Streak, Zone Commands, Lighting and Time Trial. The
Packs menu (Esc, then P) can turn each one off. To try another in the same zone, pass it
to the client after `--`, for example `scripts/playtest.sh -- --pack examples/hud-panels`.
Hill needs a zone running oss-server's `hill` module with an arena that sets `[Hill] Radius` (its
`zone/arenas/scf/arena.conf` has one to uncomment). Name Effects needs a zone running
oss-server's `nameeffects` module (after `grants`) with some effects in `[NameEffects]`. oss-server's test zone kit offers Big
Ship with `prepare-zone.sh --ship-visual "Javelin 28 example.big-ship:1"`.

## Orbital Exchange's art and sounds

Every image and sound in `shop/` is drawn procedurally by
[scripts/example-shop-art.py](../scripts/example-shop-art.py) (Python, Pillow), from
gradients, polygons and synthesized tones. The script was written with an AI coding
assistant for the project's maintainer and contributed to the project, with the pack
(oss-client#236), under the repository's licence (GPL-2.0-or-later). No image-generation
model was used, and nothing was taken from Continuum, SubSpace or any other game.

Run with Pillow 13.0.0, the script writes the four sounds byte for byte and every pixel of
the seven images and fifteen icons as committed. Only the PNGs' compressed bytes differ, by zlib build.

| File | What it is | How the script makes it |
|---|---|---|
| `shop/assets/frame.png` | 784 x 446 window frame | `plate`: a vertical gradient with a glow, scanline noise, a rounded edge, rules and hatching |
| `shop/assets/detail.png` | 320 x 294 detail panel and cards | `plate`: gradient, glow, noise and a rounded edge |
| `shop/assets/button.png` | 248 x 68 button | `plate` |
| `shop/assets/active.png` | 248 x 68 selected button | `plate`, brighter |
| `shop/assets/flare.png` | 160 x 70 activation flare | a radial alpha falloff |
| `shop/assets/equipment.png` | 1792 x 128 sheet of 14 module icons, one per item key of the sample catalogue | `equipment`: isometric boxes and tubes, drawn at 3x and downscaled |
| `shop/assets/hulls.png` | 896 x 112 sheet of 8 hull silhouettes | `hull`: mirrored polygons per hull, drawn at 3x and downscaled |
| `shop/assets/icons/<key>.png` | 48 x 48 icon of each of the 14 module pictures, for item rows (added in 0.4.0) | `equipment`, the same drawing as its sheet cell, downscaled |
| `shop/assets/icons/ability.png` | 48 x 48 badge for an ability with no picture (added in 0.4.0) | a diamond outline, drawn at 3x and downscaled |
| `shop/sounds/buy.wav` | 0.40 s buy tone, 22 kHz mono | `audio`: three rising sine notes |
| `shop/sounds/sell.wav` | 0.36 s sell tone, 22 kHz mono | `audio`: three falling notes |
| `shop/sounds/refuse.wav` | 0.28 s refusal tone, 22 kHz mono | `audio`: two low notes |
| `shop/sounds/ready.wav` | 0.32 s ability-ready chime, 22 kHz mono | `audio`: two notes, a fifth apart |
| `shop/sounds/reward.wav` | 0.32 s reward tone, 22 kHz mono, played quietly | `audio`: two soft rising notes a sixth apart (added in 0.2.0) |

New art for the pack is made with [`tools/pack-art`](../tools/pack-art), and its provenance
lines are added here.

## Pack identity

A zone names a pack by the SHA-256 of its zip, so the hashes above are what a zone that
serves these zips pins. A test (`crates/oss-pack`, `the_examples_list_matches_the_zips`)
fails when a zip, its folder and this table disagree. After changing a pack, raise its
version, run `oss-pack pack examples/<name> -o examples/<name>.zip` and update the
table.

## How to make a HUD style

A HUD style is a pack the player picks to lay out their whole HUD. It says where the
game's HUD parts go and draws the ones it draws itself, with the HUD slots API
([the spec's "HUD slots"](../crates/oss-pack/luals/spec/lua-client-api.md#hud-slots-api-2)).
[compact-hud](compact-hud) is a short one to copy: keep the slots you want, move the rest.

**The manifest.** `hud_style = true` says the pack is a style, and `cosmetic = true` that
it only changes how the game looks, so a zone that lists it as required gets it as
optional. A style may replace the HUD's stock sheets (`hlthbar`, `engyfont`, `icons`,
`icondoor`, `led`, `radarh` and `radarv`) and no others: compact-hud's `[stock_sheets]`
gives the energy bar a frame of its own.

**Taking slots.** `oss.hud_take(name, how)` asks for one of the slots: the energy bar
and number, the effects, the status lines, the items, the weapons, the radar, the player
list, the chat and the centre note. `how.place` puts it at a corner or edge of the screen
(`{ anchor = "bl", dx = 4, dy = -4 }`), `how.row` turns the items or the weapons into a
row, `how.size` resizes the bar, the radar or the chat, and `how.draw = "own"` draws it
yourself in `on_draw_hud`, inside the rect `ui.slot(name)` gives. A slot that should sit
against another (compact-hud's chat on its radar) reads the other's rect with `ui.slot`
as the HUD is drawn, and asks again only when its place changes.

A pack can make the same requests in its manifest with `[[hud_slot]]` tables, one per
slot. compact-hud makes them from its script, since some of its places depend on others.

**Falling back.** The player comes first: a slot they pin in the HUD editor is theirs.
After them come a pack the zone requires, then the style, then other packs. A request
stays in force, and `on_hud_slot(name, ev)` says when the style loses a slot
(`ev.kind = "lost"`, with `ev.why`) and when it gets it back. Draw an `own` slot only
while you have it. A style has no `oss.chat_input`, so compact-hud says what it lost with
`print`, in its log (the Packs menu's Console page).

**This client.** It runs the style the player picks in the HUD menu (Esc, then H, then
S) with the HUD part of the API only, ranks its slot requests as above, and reads
`[[hud_slot]]`. Try one with `oss-client --sandbox --pack examples/compact-hud`, then pick
it in the HUD menu.

**Checking one.** `oss-pack validate examples/compact-hud` runs the client's checks, and
`oss-pack pack examples/compact-hud -o examples/compact-hud.zip` fills in `[files]` and
makes the zip. `crates/oss-pack/tests/compact_hud.rs` checks the folder, the zip and the
stock sheet, and `crates/oss-sandbox/tests/compact_hud.rs` runs the script on the client's
HUD slot board: where each slot goes, the bar, and the fall-back.

## Escort HUD's art and sounds

Everything in `escort-hud/` is made by scripts in
[tools/escort-hud](../tools/escort-hud), and nothing was recorded or made by an image or
3D generation model:

- the panels, the track, the checkpoint and arrow icons, the glow, the ring and the radius
  are drawn with Pillow by [art.py](../tools/escort-hud/art.py), which also makes the
  sounds from sine waves and the final-push music from a short score (encoded to Ogg
  Vorbis by ffmpeg);
- the beacon is a 3D model built in Blender by
  [make_beacon.py](../tools/escort-hud/make_beacon.py), with procedural materials, saved as
  one `.blend` per team colour beside it, and rendered into its two 40-frame sheets with
  [ship-kit](../tools/ship-kit);
- the display font is Round HUD's, drawn by [scripts/example-art.py](../scripts/example-art.py).

The scripts were written with an AI coding assistant for the project's maintainer and
contributed with the pack (oss-client#225) under the repository's licence
(GPL-2.0-or-later), as are the images, sounds and models they make.

## CTF HUD's art and sounds

Everything in `ctf-hud/` is made by [tools/ctf-hud/art.py](../tools/ctf-hud/art.py), and
nothing was recorded or made by an image or sound generation model: the panels, the team
rows, the flag, the arrow, the glow and the ring are drawn with Pillow, and the sounds are
made from sine waves. The display font is Round HUD's, copied from `escort-hud/` (drawn by
[scripts/example-art.py](../scripts/example-art.py)). The script was written with an AI
coding assistant for the project's maintainer and contributed with the pack
(oss-client#311) under the repository's licence (GPL-2.0-or-later), as are the images and
sounds it makes.

## Hold Base HUD's art and sounds

Everything in `hold-base-hud/` is made by
[tools/hold-base-hud/art.py](../tools/hold-base-hud/art.py), and nothing was recorded or
made by an image or sound generation model: the panels, the bars, the base mark, the arrow,
the glow and the ring are drawn with Pillow, and the sounds are made from sine waves. The
display font is Round HUD's, copied from `escort-hud/` (drawn by
[scripts/example-art.py](../scripts/example-art.py)). The script was written with an AI
coding assistant for the project's maintainer and contributed with the pack
(oss-client#313) under the repository's licence (GPL-2.0-or-later), as are the images and
sounds it makes.

## NPC HUD's art and sounds

Every image and sound in `npc-hud/` is made by
[scripts/example-npc-hud.py](../scripts/example-npc-hud.py), with the helpers of
[example-art.py](../scripts/example-art.py), [example-tones.py](../scripts/example-tones.py)
and [example-music.py](../scripts/example-music.py). Nothing was recorded, copied, or made
by an image, sound or music generation model:

- the display font (example-art.py's 5 by 7 grid font) and the spark's soft glow are
  drawn pixel by pixel in plain Python, which writes the PNGs itself;
- the sounds (engaging, a boss's name, a weak point, a dialogue, a quest, experience, a
  level-up, loot and an alert) are made from sine waves and noise;
- the boss and elite music are written as short scores, synthesized the same way and
  encoded to Ogg Vorbis by ffmpeg.

The script was written with an AI coding assistant for the project's maintainer and
contributed with the pack (oss-client#412) under the repository's licence
(GPL-2.0-or-later), as are the images and sounds it makes.
