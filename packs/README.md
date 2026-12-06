# Packs shipped with the client

Ready-made packs a zone can offer. Each folder is the pack's source; the zip beside it is
what `oss-pack pack <folder>` writes, which a zone copies into its `packs/` folder.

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

A zone that wants another voice adds a `voice` record and a `sounds/voice<id>/` folder;
players pick it with a digit at the top of the menu. `scripts/voice-clips.py` treats any
folder of `<code>.mp3` or `<code>.wav` takes the same way.
