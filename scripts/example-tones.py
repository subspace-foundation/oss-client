#!/usr/bin/env python3
"""Writes the tones of the example.chimes pack (examples/chimes/sounds/).

Every sound is made here from sine waves: nothing is recorded or copied,
and running this again writes the same bytes. The format is the one the
Voice Menu example uses: 8-bit unsigned mono PCM at 22050 Hz.

Usage: scripts/example-tones.py [out_dir]   (default examples/chimes/sounds)
Then run `oss-pack pack examples/chimes` to refresh [files] and the zip.
"""
import math
import os
import sys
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


TONES = {
    # Entering an arena: three rising notes, C E G.
    "arena.wav": join(note(523.25, 0.12), note(659.25, 0.12), note(783.99, 0.30)),
    # Your own ship changes: two notes up a fifth, G then D.
    "ship.wav": join(note(392.00, 0.10, decay=10), note(587.33, 0.22, decay=8)),
    # A player comes into view: one short, quiet high blip.
    "contact.wav": note(1760.0, 0.08, volume=0.3, decay=30),
}


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
        os.path.dirname(__file__), "..", "examples", "chimes", "sounds")
    os.makedirs(out, exist_ok=True)
    for name, samples in TONES.items():
        write(os.path.join(out, name), samples)
        print(f"wrote {os.path.join(out, name)} ({len(samples)} samples)")


if __name__ == "__main__":
    main()
