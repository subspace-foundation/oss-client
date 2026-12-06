# Packs shipped with the client

Ready-made packs a zone can offer. Each folder is the pack's source; the zip beside it is
what `oss-pack pack <folder>` writes, which a zone copies into its `packs/` folder.

## voice-menu (`foundation.voice-menu`)

Quick voice lines from the keyboard (spec page `voice-menu`, 0.2): V opens the menu when the
chat line is empty, then a letter per category and per line. V G H says "Hi!" to everyone,
V D B "Defend the base!" to the team. Backspace goes up a level, Esc closes, four idle
seconds close it too. A letter that means nothing at the top goes to the chat line, so a
message starting with "v" still types.

| Key | Category | Key | Category |
| --- | --- | --- | --- |
| G | Global | T | Target |
| A | Attack | W | Warn |
| D | Defend | M | Move |
| F | Flag | S | Self |
| B | Base | C | Command |
| N | Need | P | Ball |
| V | Very quick | | |

The lines and who hears them are in `voice-menu/assets/voice/phrases.txt`. The zone reads
the same table from the pack the player holds, sends the line as that player's own public
or team chat (so every client reads it, classic ones included), and tells pack holders to
play the clip. Zones turn it on in `[VoiceMenu]` and offer the pack with `Optional =`.

Offer it in a zone:

```
cp packs/voice-menu.zip <zone>/packs/foundation.voice-menu-1.0.0.zip
```

and in `conf/global.conf`, under `[Packs]`: `Optional = foundation.voice-menu 1.0.0`.

### Licence and where the clips come from

The pack (script, phrase table and clips) is GPL-2.0-or-later, like the client.

The clips in `voice-menu/sounds/voice1/` were made by `scripts/voice-clips.py` with
[Chatterbox](https://github.com/resemble-ai/chatterbox) (MIT licence, code and weights) in
its built-in default voice, then lowered, compressed and trimmed with ffmpeg. Nobody was
recorded and no voice was cloned. Anyone can remake them, or a different voice set, from the
phrase table with that script. A zone that wants another voice adds a `voice` record and a
`sounds/voice<id>/` folder; players pick it with a digit at the top of the menu.
