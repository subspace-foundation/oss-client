# Voice Menu: the picked takes

One take per `say` line of `../voice-menu/assets/voice/phrases.txt`, as `<code>.mp3`: the take
picked by ear for each line of the voice "Vet Pilot". `scripts/voice-clips.py` makes the pack's
clips from them, so the clips can be rebuilt without ElevenLabs credits:

```
python3 scripts/voice-clips.py packs/voice-menu-takes
```

With ffmpeg 8.1 this gives today's `../voice-menu/sounds/voice1/` byte for byte.

They live beside the pack rather than in it, since everything in a pack's folder goes into its
zip.

The takes were made with ElevenLabs on a paid plan: a voice made with ElevenLabs Voice Design,
each line spoken by the `eleven_v3` model at speed 1.15. Voice generated with ElevenLabs. They
were first made for the Dare zone's voice menu, whose phrase codes are this pack's; its
`%coords` is this pack's `{square}`, and a line holding it was spoken without the place ("Need
an escort!"). The Dare zone's sound slots (sound id 128 + slot) have no part in the pack.

## New or changed lines

1. `python3 scripts/voice-takes.py <takes-folder> --only <codes>` makes two takes per line in a
   folder outside the repository. It needs an ElevenLabs API key in `ELEVENLABS_API_KEY`, or in
   a file of your own passed with `--key-file`; the key is never printed or written.
2. `python3 scripts/voice-audition.py <takes-folder>` serves a page at http://127.0.0.1:8766/
   to hear each take through the radio treatment and pick one ("redo" marks a line to make
   again).
3. `python3 scripts/voice-audition.py <takes-folder> --promote` copies the picks here.
4. `python3 scripts/voice-clips.py packs/voice-menu-takes --only <codes>`, then rebuild the pack.

Tests (a fake ElevenLabs on localhost; nothing reaches ElevenLabs):
`python3 -I scripts/test_voice_takes.py`.
