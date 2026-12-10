#!/usr/bin/env python3
"""Writes the tones of the example packs (examples/<pack>/sounds/).

Every sound is made here from sine waves: nothing is recorded or copied,
and running this again writes the same bytes. The format is the one the
Voice Menu example uses: 8-bit unsigned mono PCM at 22050 Hz.

Usage: scripts/example-tones.py
Then run `oss-pack pack examples/<pack>` to refresh [files] and the zip.
"""
import math
import sys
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

def sweep(f0, f1, secs, volume=0.4):
    """A sine gliding from f0 to f1 Hz, fading in and out: a whistle."""
    n = int(RATE * secs)
    out = []
    phase = 0.0
    for i in range(n):
        f = f0 * (f1 / f0) ** (i / n)
        phase += 2 * math.pi * f / RATE
        env = math.sin(math.pi * i / n) ** 0.7
        out.append(volume * env * math.sin(phase))
    return out


def bang(secs, volume=0.8, seed=5, decay=9.0):
    """A burst of noise that falls away, with a low thump under it."""
    n = int(RATE * secs)
    state = seed
    out = []
    low = 0.0
    for i in range(n):
        state = (state * 1103515245 + 12345) % 2**31
        x = state / 2**30 - 1.0
        low += (x - low) * 0.18           # a soft low pass: a boom, not a hiss
        t = i / RATE
        thump = math.sin(2 * math.pi * (60 + 80 * math.exp(-t * 25)) * t) * math.exp(-t * 12)
        out.append(volume * math.exp(-decay * t) * (0.7 * low * 2.2 + 0.5 * thump))
    return out


def crackle(secs, volume=0.5, seed=11):
    """Sparse clicks that thin out: a firework's tail."""
    n = int(RATE * secs)
    state = seed
    out = [0.0] * n
    i = 0
    while i < n:
        state = (state * 1103515245 + 12345) % 2**31
        i += 200 + state % (300 + i // 20)
        for k in range(40):
            if i + k < n:
                out[i + k] += volume * (1 - i / n) * math.exp(-k / 6) * (1 if k % 2 else -1)
    return out


def mix(*parts):
    n = max(len(p) for p in parts)
    return [sum(p[i] for p in parts if i < len(p)) for i in range(n)]


FIREWORKS = {
    # A rocket going up: a whistle that rises.
    "launch.wav": sweep(700, 2400, 0.45, volume=0.25),
    # It bursts: a boom, then crackle.
    "burst.wav": join(bang(0.12, volume=0.7), mix(bang(0.5, volume=0.5, seed=7, decay=7),
                                                 crackle(0.5, volume=0.35))),
}

SOUNDTRACK = {
    # Your kill: a bright pluck, E. Played higher for each kill in a streak.
    "kill.wav": join(note(659.25, 0.05, volume=0.45, decay=20), note(1318.5, 0.14, volume=0.35, decay=14)),
    # You died: a low falling pair, A to E.
    "death.wav": join(note(220.00, 0.12, volume=0.45, decay=8), note(164.81, 0.40, volume=0.45, decay=5)),
    # A streak: a fast fanfare, A C# E A.
    "streak.wav": join(note(880.00, 0.06, decay=16), note(1108.7, 0.06, decay=16),
                       note(1318.5, 0.06, decay=16), note(1760.0, 0.40, decay=5)),
    # A flag picked up or taken: two notes a fourth apart, ringing.
    "flag.wav": join(note(784.00, 0.08, decay=12), note(1046.5, 0.30, decay=6)),
    # Someone else's kill, placed in the world: a soft, short blip.
    "blip.wav": note(1567.98, 0.06, volume=0.25, decay=30),
}

ROUND_HUD = {
    # The last seconds of a round or of the warm-up: one short tick.
    "tick.wav": note(1760.0, 0.05, volume=0.3, decay=40),
    # A round starts: a rising fifth, D to A, ringing.
    "go.wav": join(note(587.33, 0.10, decay=12), note(880.00, 0.45, decay=4)),
    # A round ends: three notes down, A F# D.
    "end.wav": join(note(880.00, 0.10, decay=12), note(739.99, 0.10, decay=12),
                    note(587.33, 0.45, decay=4)),
    # A point scored: one bright note.
    "point.wav": note(1174.66, 0.18, volume=0.4, decay=10),
}

MATCHMAKING = {
    # A match was found: two bright notes and a ringing third, G B D.
    "found.wav": join(note(783.99, 0.08, decay=14), note(987.77, 0.08, decay=14),
                      note(1174.66, 0.36, decay=5)),
    # The match starts: one low and one high D, an octave apart.
    "go.wav": join(note(587.33, 0.10, decay=12), note(1174.66, 0.40, decay=5)),
    # The match is over: D down to G, soft.
    "end.wav": join(note(587.33, 0.10, volume=0.4, decay=12), note(392.00, 0.40, volume=0.4, decay=5)),
}

PACKS = {"chimes": CHIMES, "kill-streak": KILL_STREAK, "time-trial": TIME_TRIAL, "hill": HILL,
         "neon-hud": NEON_HUD, "fireworks": FIREWORKS, "soundtrack": SOUNDTRACK,
         "round-hud": ROUND_HUD, "matchmaking": MATCHMAKING}


def main():
    examples = os.path.join(os.path.dirname(__file__), "..", "examples")
    only = sys.argv[1:]
    for pack, tones in PACKS.items():
        if only and pack not in only:
            continue
        out = os.path.join(examples, pack, "sounds")
        os.makedirs(out, exist_ok=True)
        for name, samples in tones.items():
            write(os.path.join(out, name), samples)
            print(f"wrote {os.path.join(out, name)} ({len(samples)} samples)")


if __name__ == "__main__":
    main()
