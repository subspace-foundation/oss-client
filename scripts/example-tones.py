#!/usr/bin/env python3
"""Writes the tones of the example packs (examples/<pack>/sounds/).

Every sound is made here from sine waves: nothing is recorded or copied,
and running this again writes the same bytes. The format is the one the
Voice Menu example uses: 8-bit unsigned mono PCM at 22050 Hz.

Usage: scripts/example-tones.py
Then run `oss-pack pack examples/<pack>` to refresh [files] and the zip.
"""
import math
import os
import wave

RATE = 22050


def note(freq, secs, volume=0.5, decay=6.0):
    """One sine note with a 5 ms attack and an exponential fade."""
    n = int(RATE * secs)
    attack = int(RATE * 0.005)
    out = []
    for i in range(n):
        t = i / RATE
        env = min(1.0, i / attack) * math.exp(-decay * t)
        # A quieter octave above, for a bell-like edge.
        s = math.sin(2 * math.pi * freq * t) + 0.3 * math.sin(4 * math.pi * freq * t)
        out.append(volume * env * s / 1.3)
    return out


def join(*parts):
    return [s for p in parts for s in p]


def write(path, samples):
    data = bytes(max(0, min(255, round(128 + 127 * s))) for s in samples)
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(1)
        w.setframerate(RATE)
        w.writeframes(data)


CHIMES = {
    # Entering an arena: three rising notes, C E G.
    "arena.wav": join(note(523.25, 0.12), note(659.25, 0.12), note(783.99, 0.30)),
    # Your own ship changes: two notes up a fifth, G then D.
    "ship.wav": join(note(392.00, 0.10, decay=10), note(587.33, 0.22, decay=8)),
    # A player comes into view: one short, quiet high blip.
    "contact.wav": note(1760.0, 0.08, volume=0.3, decay=30),
}

KILL_STREAK = {
    # Two kills in a row: two quick notes, A then D.
    "streak2.wav": join(note(440.00, 0.08, decay=12), note(587.33, 0.20, decay=8)),
    # Three: three notes rising, A D F#.
    "streak3.wav": join(note(440.00, 0.07, decay=12), note(587.33, 0.07, decay=12),
                        note(739.99, 0.24, decay=7)),
    # Four or more: four notes up to the octave, A D F# A.
    "streak4.wav": join(note(440.00, 0.06, decay=14), note(587.33, 0.06, decay=14),
                        note(739.99, 0.06, decay=14), note(880.00, 0.30, decay=6)),
}

TIME_TRIAL = {
    # A gate passed: one short high E.
    "gate.wav": note(1318.5, 0.09, volume=0.35, decay=22),
    # A lap starts: E then B, up a fifth.
    "start.wav": join(note(659.25, 0.09, decay=14), note(987.77, 0.22, decay=8)),
    # A lap ends, not your best: G down to E.
    "lap.wav": join(note(783.99, 0.08, decay=14), note(659.25, 0.20, decay=8)),
    # A new best lap: C E G C, up to the octave.
    "best.wav": join(note(523.25, 0.07, decay=14), note(659.25, 0.07, decay=14),
                     note(783.99, 0.07, decay=14), note(1046.5, 0.34, decay=5)),
}

HILL = {
    # Your team took the ring: D up to A.
    "taken.wav": join(note(587.33, 0.08, decay=14), note(880.00, 0.24, decay=7)),
    # Another team took it: E down to A.
    "lost.wav": join(note(659.25, 0.10, decay=12), note(440.00, 0.28, decay=7)),
    # A round is won: C G C E, rising.
    "won.wav": join(note(523.25, 0.08, decay=14), note(783.99, 0.08, decay=14),
                    note(1046.5, 0.08, decay=14), note(1318.5, 0.40, decay=4)),
    # A new round: one A.
    "round.wav": note(880.00, 0.18, volume=0.35, decay=10),
}

NEON_HUD = {
    # Your kill: one bright, short B.
    "kill.wav": note(1975.5, 0.07, volume=0.3, decay=26),
    # A streak: a fast run up E G# B E, ringing.
    "streak.wav": join(note(659.25, 0.05, decay=16), note(830.61, 0.05, decay=16),
                       note(987.77, 0.05, decay=16), note(1318.5, 0.45, decay=4)),
    # Your streak ended: B down to E, soft.
    "ended.wav": join(note(493.88, 0.08, volume=0.35, decay=12), note(329.63, 0.26, volume=0.35, decay=7)),
}

PACKS = {"chimes": CHIMES, "kill-streak": KILL_STREAK, "time-trial": TIME_TRIAL, "hill": HILL,
         "neon-hud": NEON_HUD}


def main():
    examples = os.path.join(os.path.dirname(__file__), "..", "examples")
    for pack, tones in PACKS.items():
        out = os.path.join(examples, pack, "sounds")
        os.makedirs(out, exist_ok=True)
        for name, samples in tones.items():
            write(os.path.join(out, name), samples)
            print(f"wrote {os.path.join(out, name)} ({len(samples)} samples)")


if __name__ == "__main__":
    main()
