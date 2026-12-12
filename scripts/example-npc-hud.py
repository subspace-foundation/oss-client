#!/usr/bin/env python3
"""Writes the art, sounds and music of the NPC HUD example pack
(examples/npc-hud).

Everything is made here from code, with the helpers of example-art.py,
example-tones.py and example-music.py, so nothing is recorded or copied:
- assets/fonts/display.png, the pack's 5 by 7 grid font;
- assets/img/spark.png, a small soft glow for hit sparks;
- sounds/*.wav, short tones for engaging, a boss's name, a weak point, a
  dialogue, a quest, experience, a level-up, loot and an alert;
- sounds/music/boss.ogg and sounds/music/elite.ogg, the default tracks at
  prominence 4 and 3, encoded to Ogg Vorbis by ffmpeg as example-music.py
  does.

Usage: scripts/example-npc-hud.py
Then run `oss-pack pack examples/npc-hud` to refresh [files] and the zip.
"""
import importlib.util
import math
import os
import shutil
import subprocess
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "examples", "npc-hud")


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"),
                                                  os.path.join(HERE, name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


art = load("example-art")
tones = load("example-tones")
music = load("example-music")

note, join, sweep = tones.note, tones.join, tones.sweep
midi, pluck, pad, kick, hat = music.midi, music.pluck, music.pad, music.kick, music.hat


def low_hit(secs, volume):
    """A low falling tone with a soft noise edge: a heavy thud."""
    rate = tones.RATE
    n = int(rate * secs)
    out = []
    phase = 0.0
    noise = music.Noise(3)
    for i in range(n):
        t = i / rate
        f = 70 + 120 * math.exp(-t * 18)
        phase += 2 * math.pi * f / rate
        out.append(volume * math.exp(-t * 6) * (math.sin(phase) + 0.15 * noise.next()))
    return out


SOUNDS = {
    # A unit at prominence 3 or 4 engages you: a low thud and a minor third up.
    "engage.wav": join(low_hit(0.25, 0.8), note(220.0, 0.10, decay=10), note(261.63, 0.35, decay=5)),
    # A boss's name banner: a heavy thud under three falling notes.
    "boss.wav": join(low_hit(0.35, 0.9), note(392.0, 0.12, decay=8), note(311.13, 0.12, decay=8),
                     note(233.08, 0.6, decay=3)),
    # A weak point hit: one bright, quiet ping.
    "weak.wav": note(1567.98, 0.12, volume=0.35, decay=22),
    # A dialogue opens: two soft notes up.
    "dialog.wav": join(note(659.25, 0.07, volume=0.3, decay=14), note(880.0, 0.16, volume=0.3, decay=9)),
    # A quest starts or ends: four notes rising, D F# A D.
    "quest.wav": join(note(587.33, 0.08, decay=12), note(739.99, 0.08, decay=12),
                      note(880.0, 0.08, decay=12), note(1174.66, 0.4, decay=4)),
    # Experience: a short, soft tick.
    "xp.wav": note(1318.51, 0.06, volume=0.25, decay=30),
    # A level-up: a rising run that rings.
    "levelup.wav": join(note(523.25, 0.07, decay=12), note(659.25, 0.07, decay=12),
                        note(783.99, 0.07, decay=12), note(1046.5, 0.07, decay=12),
                        note(1318.51, 0.7, decay=3)),
    # Loot: two bright notes and a shimmer.
    "loot.wav": join(note(987.77, 0.06, decay=14), note(1318.51, 0.12, decay=10),
                     sweep(1800, 2600, 0.25, volume=0.15)),
    # An alert banner: two quick low notes.
    "alert.wav": join(note(311.13, 0.09, decay=10), note(311.13, 0.2, decay=8)),
}


def boss_loop():
    """16 seconds at 140 beats a minute in D minor: a driving bass, a kick on
    every beat, a low pad and a stabbing figure on top."""
    beat = 60 / 140
    bars = 8
    track = music.Track(bars * 4 * beat)
    noise = music.Noise(17)
    chords = [(50, [50, 53, 57]), (46, [46, 50, 53]), (48, [48, 52, 55]), (45, [45, 49, 52])]
    for b in range(bars):
        root, notes = chords[b % 4]
        t0 = b * 4 * beat
        track.add(t0, pad([midi(n) for n in notes], 4 * beat + 0.3, 0.35))
        for k in range(8):
            t = t0 + k * beat / 2
            track.add(t, [0.5 * s for s in pluck(midi(root - 12), 0.22, 12)])
        for k in range(4):
            t = t0 + k * beat
            track.add(t, kick(0.6))
            track.add(t + beat / 2, hat(noise, 0.12), pan=0.3)
        stab = [notes[2] + 12, notes[1] + 12, notes[0] + 12]
        for k, n in enumerate(stab):
            track.add(t0 + (2 + k * 0.5) * beat, [0.28 * s for s in pluck(midi(n), 0.3, 8)],
                      pan=-0.4 + 0.4 * k)
    return track


def elite_loop():
    """16 seconds at 120 beats a minute in A minor: a pulse, a pad and a
    sparse figure, lighter than the boss's."""
    beat = 0.5
    track = music.Track(32 * beat)
    chords = [(57, [57, 60, 64]), (53, [53, 57, 60]), (55, [55, 59, 62]), (52, [52, 56, 59])]
    for b in range(8):
        root, notes = chords[b % 4]
        t0 = b * 4 * beat
        track.add(t0, pad([midi(n) for n in notes], 4 * beat + 0.4, 0.4))
        for k in range(4):
            track.add(t0 + k * beat, [0.4 * s for s in pluck(midi(root - 12), 0.4, 6)])
        for k, n in enumerate([notes[0] + 12, notes[2] + 12]):
            track.add(t0 + (1 + 2 * k) * beat, [0.22 * s for s in pluck(midi(n), 0.5, 5)],
                      pan=-0.5 + k)
    return track


TRACKS = {"boss.ogg": boss_loop, "elite.ogg": elite_loop}


def main():
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        raise SystemExit("needs ffmpeg on the PATH, for its Vorbis encoder")
    os.makedirs(os.path.join(ROOT, "assets/fonts"), exist_ok=True)
    os.makedirs(os.path.join(ROOT, "assets/img"), exist_ok=True)
    art.grid_font(os.path.join(ROOT, "assets/fonts/display.png"), 2, 12, 16)
    art.glow(os.path.join(ROOT, "assets/img/spark.png"), 12)
    sounds = os.path.join(ROOT, "sounds")
    os.makedirs(os.path.join(sounds, "music"), exist_ok=True)
    for name, samples in SOUNDS.items():
        tones.write(os.path.join(sounds, name), samples)
    for name, make in TRACKS.items():
        with tempfile.TemporaryDirectory() as tmp:
            wav = os.path.join(tmp, "track.wav")
            make().write(wav)
            path = os.path.join(sounds, "music", name)
            subprocess.run(
                [ffmpeg, "-v", "error", "-y", "-i", wav, "-c:a", "vorbis", "-strict", "-2",
                 "-q:a", "4", "-map_metadata", "-1", "-fflags", "+bitexact",
                 "-flags:a", "+bitexact", path],
                check=True,
            )
    print("wrote", os.path.normpath(ROOT))


if __name__ == "__main__":
    main()
