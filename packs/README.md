# Packs shipped with the client

Ready-made packs a zone can offer. Each folder is the pack's source; the zip beside it is
what `oss-pack pack <folder>` writes, which a zone copies into its `packs/` folder.

- **Voice Menu**: quick voice lines from the keyboard. V opens the menu when the chat line is
  empty, then a letter picks the category and another the line: V G H says "Hi!" to everyone,
  V D B "Defend the base!" to your team. The zone sends the line as your own chat, so every
  client reads it, and players holding the pack hear the clip. Needs a zone running the
  `voice` module. Voice generated with ElevenLabs.
- **Bots**: a window for the arena's bots. B opens it: everyone sees the bots with each one's
  behaviour, ship, team, priority and skill, and players the zone lets manage bots can add one
  (ship, behaviour, team, priority, skill, name, and a route or region), change a bot's team,
  priority and skill, set team match sizes, or remove them. Needs a zone running the `bots`
  module for bots 0.2.0; skills need bots 0.3.0, senses bots 0.4.0, and the zone's fill bots
  bots 0.5.0.

## voice-menu (`foundation.voice-menu`)

Quick voice lines from the keyboard (spec page `voice-menu`, 0.2): V opens the menu when the
chat line is empty, then a letter per category and per line. V G H says "Hi!" to everyone,
V D B "Defend the base!" to the team. Backspace goes up a level, Esc closes, four idle
seconds close it too. A message that starts with "v" still types: a key that leads nowhere
in the menu (a letter with no line or menu, a space, a punctuation mark) hands everything
typed since V to the chat line. Only a word whose letters spell a whole line's keys says that
line. In the Packs menu (Esc, then P), K turns a pack's letter key off; it then opens with F8.

| Key | Category | Key | Category |
| --- | --- | --- | --- |
| G | Global | T | Target |
| A | Attack | W | Warn |
| D | Defend | M | Move |
| F | Flag | S | Self |
| B | Base | C | Command |
| N | Need | P | Ball |
| V | Very quick | | |

The lines and who hears them are in `voice-menu/assets/voice/phrases.txt`: the Dare zone's
voice menu (its menus, lines and wording), with `%coords` written as `{square}`. The zone
reads the same table from the pack the player holds, sends the line as that player's own public
or team chat (so every client reads it, classic ones included), and tells pack holders to
play the clip. Zones turn it on in `[VoiceMenu]` and offer the pack with `Optional =`.

Offer it in a zone:

```
cp packs/voice-menu.zip <zone>/packs/foundation.voice-menu-1.0.0.zip
```

and in `conf/global.conf`, under `[Packs]`: `Optional = foundation.voice-menu 1.0.0`.

### Licence and where the clips come from

The pack (script, phrase table and clips) is GPL-2.0-or-later, like the client.

The clips in `voice-menu/sounds/voice1/` (voice "Vet Pilot") were generated with ElevenLabs
on a paid plan: a voice made with ElevenLabs Voice Design, every line spoken by the
`eleven_v3` model at speed 1.15, one take picked per line, then given a radio treatment
(band-pass, soft clip, compression, silence trim, -16 LUFS, 11 025 Hz mono) by
`scripts/voice-clips.py <takes-folder>`. Voice generated with ElevenLabs.

The picked takes are in `voice-menu-takes/`, so `python3 scripts/voice-clips.py
packs/voice-menu-takes` rebuilds the clips without credits. Its README says how to make, pick
and promote new takes (`scripts/voice-takes.py`, `scripts/voice-audition.py`).

A zone that wants another voice adds a `voice` record and a `sounds/voice<id>/` folder;
players pick it with a digit at the top of the menu. `scripts/voice-clips.py` treats any
folder of `<code>.mp3` or `<code>.wav` takes the same way.

## bots (`foundation.bots`)

A window for the arena's bots (spec page `bots`, 0.5.0): B opens it when the chat line is empty
(F7 or F6 for a pack the zone requires, which may not have a letter), and B closes it. Esc
closes it too while the window holds the keys; after four idle seconds they go back to the chat
line, Esc is the client's menu again, and the window's close button names B instead.
Everyone sees the list of bots with each one's behaviour, ship, team, priority and skill, and
the arena's match sizes. A bot not playing is marked, and a line under the list says what that means
in words: joining, stepping aside for a pilot, or waiting out of the arena until its team has
room. Players the zone lets
manage bots (the `managebots` capability, in oss-server's `smod` group) also get the keys on the
foot line, each one a button too:

| View | Keys |
| --- | --- |
| The list | Up/Down pick a bot (marked `>`), Enter its Set form, Delete removes it (Y or Enter to confirm), A add a bot, M team sizes, X remove them all (Y to confirm), a bot's Set and Remove buttons |
| A new bot | 1-8 ship, R behaviour (`idle`, `roam`, `chase`, `patrol`, `guard`), T team (then digits, T again), P priority (then one digit, 1-9), S skill, H senses, N name (then letters and digits), W route for a patrol, G region for a guard, D deploy, Esc back |
| Set (a bot) | T team, P priority, S skill, H senses, D apply, Esc back |
| Team sizes | T team, S size (1-16; 0 removes the team's), D apply, Esc back |

A team size (the page's match size) limits how many of a team's bots join its pilots: they fill
the places its pilots leave, highest priority first, and the rest step aside and wait out of the
arena. In an arena that fills teams (bots 0.5.0, the arena's `Bots:FillTeams`) the zone also adds
bots of its own, fill bots, for places still empty, and takes them away as pilots come; otherwise
the size only caps the team. The window cannot count a team's pilots, so it says how the bots
players added compare with its size ("Team 1, size 1: 2 bots, at most 1 plays", "as many as its
size", "fewer than its size", or where the zone fills teams "1 bot, the zone fills the rest"),
when the zone takes a size and in the list for every team size.

The zone's fill bots (2.5.0) are listed last, in blue, with `zone` for their priority, and a line
under the list says what that means. Only the zone changes them: they have no Set or Remove
buttons, the list's arrows pass them by, and X (Remove all), offered only while there are bots
players added, leaves them. The count under the list is of the bots players added, against the
arena's limit, which leaves fill bots out ("3 of 8 bots, 2 of the zone's"); since fill bots give
way, A is never held back for them.

Every form also works from the arrows (2.3.0, with a client that has lua-client-api 0.17.0's
editing capture): Up/Down move the `>` marker between fields, Left/Right step a choice (ship,
behaviour, priority, skill, senses), digits type into the number field the marker is on (team,
size, route, priority), and Enter starts typing the name, route or region. While a field is being typed,
Enter keeps it, Esc puts back what was there, Backspace erases and Delete clears it. Otherwise
Enter deploys or applies, and Esc goes back. A hint line at the window's foot says which keys work
where. The client hands the keys back to the chat line after Esc, so after an Esc that undid an
edit or went back, B takes them again rather than closing the window.

A route is up to 16 waypoints (2.4.0). While it is typed the form shows where you are, such as
`You: K11 (tile 553,561)`, and each waypoint is shown by its map square and tiles:

- **Y** (or the Here button) adds where you are, in a ship or spectating.
- **A map square**, as the radar names it (columns A-T, rows 1-20), adds that square's centre:
  `G7` is tile 332,332.
- **A tile pair** (0-1023 each way): x, then Enter or Right, then y.

Enter adds the waypoint typed, and Enter with nothing typed (or W) ends the route; Backspace takes
the last waypoint back to edit. No comma or space is needed: a client takes those as the start of
a chat message. A number past 1023 is refused with what tile it would be as pixels (`oss-bot
--patrol` takes pixels: 8192 px is tile 512), and a square off the map is refused too. A client
without the editing capture (before lua-client-api 0.17.0) has no Enter: there a square's letter
ends the waypoint before it, so `G7 K11 W` makes a route from letters and digits alone. A region's letters are lower case unless the Caps button is on, since the map's region
names are matched exactly. A team short of room keeps its highest priorities playing.

A bot's skill is how well it plays: `arena` (the arena's own level, which the zone sets), `easy`,
`normal`, `hard` or `expert`, and S steps through them. The zone may hold an arena to a highest
level, and the list shows the skill each bot has. A new skill takes effect when the bot next
starts. With a zone that speaks bots 0.2.0, which has no skills, every bot shows `arena` and the
skill asked for is ignored.

A bot's senses are how fast and how far it takes in the arena, apart from its skill: `arena`
(the arena's own, which the zone sets), `human` (a player's senses: it learns what happens a
little late, takes a moment to react, and sees about a screen around it, so it can be snuck up
on) or `machine` (the bot at its fastest, seeing every ship the zone sends), and H steps through
them. The form names the arena's own when the zone says what it is, and leaves `machine` out in
an arena that does not allow it. The Set form sends the senses only when they change, so the zone
leaves them as they are otherwise. With a zone that speaks bots 0.4.0 the list has a Senses column;
an older zone shows none and ignores the senses asked for.

The zone decides everything: who may, how many bots an arena and the zone take, and the names
(an empty name lets the zone pick one). It starts each bot as a headless `oss-bot` that logs in on
a one-time pass, holds it to the ship and team asked for, and takes it out on Remove, when its
program ends, or when the arena has had no other player for a minute. The window shows the
zone's answers on its status line and prints them to the client's log. While it is open the
window holds the letter keys; after four idle seconds they go back to the chat line, and B or a
click on any key takes them again.

Offer it in a zone that loads the `bots` module:

```
cp packs/bots.zip <zone>/packs/foundation.bots-2.5.0.zip
```

and in `conf/global.conf`, under `[Packs]`: `Optional = foundation.bots 2.5.0`. The `[Bots]`
section there sets the bot program, the caps and the burst limit.
`scripts/bots-e2e.sh` runs it end to end against a local oss-server with real bots.
