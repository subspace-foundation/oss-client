#!/usr/bin/env python3
"""Writes the music of the example packs (examples/<pack>/sounds/*.ogg).

Every track is made here from code: sine and noise voices played from a
score written below, so nothing is recorded or copied. The track is written
as a 16-bit stereo WAV at 22050 Hz, which loops without a seam (the notes
that ring past the end are added back at the start), then encoded to Ogg
Vorbis by ffmpeg's own Vorbis encoder:

    ffmpeg -i track.wav -c:a vorbis -strict -2 -q:a 4 track.ogg

Running this again writes the same WAV; the Ogg file is the same as long as
the ffmpeg version is.

Usage: scripts/example-music.py
Then run `oss-pack pack examples/<pack>` to refresh [files] and the zip.
"""
import math
import os
import shutil
import struct
import subprocess
import tempfile
import wave

RATE = 22050


class Noise:
    """A repeatable noise source (a linear congruential generator)."""

    def __init__(self, seed):
        self.state = seed

    def next(self):
        self.state = (self.state * 1103515245 + 12345) % 2**31
        return self.state / 2**30 - 1.0


def midi(n):
    return 440.0 * 2 ** ((n - 69) / 12)


class Track:
    def __init__(self, secs):
        self.n = int(RATE * secs)
        self.l = [0.0] * self.n
        self.r = [0.0] * self.n

    def add(self, start, samples, pan=0.0):
        """Adds mono `samples` at `start` seconds, wrapping past the end."""
        i0 = int(start * RATE)
        gl, gr = math.cos((pan + 1) * math.pi / 4), math.sin((pan + 1) * math.pi / 4)
        for k, s in enumerate(samples):
            i = (i0 + k) % self.n
            self.l[i] += s * gl
            self.r[i] += s * gr

    def write(self, path):
        peak = max(max(abs(v) for v in self.l), max(abs(v) for v in self.r), 1e-9)
        g = 0.89 / peak
        with wave.open(path, "wb") as w:
            w.setnchannels(2)
            w.setsampwidth(2)
            w.setframerate(RATE)
            frames = bytearray()
            for a, b in zip(self.l, self.r):
                frames += struct.pack("<hh", round(a * g * 32767), round(b * g * 32767))
            w.writeframes(bytes(frames))


def pluck(freq, secs, decay, harmonics=((1, 1.0), (2, 0.35), (3, 0.12))):
    n = int(RATE * secs)
    attack = int(RATE * 0.004)
    out = []
    for i in range(n):
        t = i / RATE
        env = min(1.0, i / attack) * math.exp(-decay * t)
        out.append(env * sum(a * math.sin(2 * math.pi * freq * h * t) for h, a in harmonics))
    return out


def pad(freqs, secs, volume):
    """A soft chord: slightly detuned sines that swell in and out."""
    n = int(RATE * secs)
    out = []
    for i in range(n):
        t = i / RATE
        env = math.sin(math.pi * i / n) ** 1.5
        s = 0.0
        for f in freqs:
            s += math.sin(2 * math.pi * f * 0.998 * t) + math.sin(2 * math.pi * f * 1.002 * t)
        out.append(volume * env * s / (2 * len(freqs)))
    return out


def kick(volume):
    n = int(RATE * 0.25)
    out = []
    phase = 0.0
    for i in range(n):
        t = i / RATE
        f = 50 + 90 * math.exp(-t * 30)
        phase += 2 * math.pi * f / RATE
        out.append(volume * math.exp(-t * 14) * math.sin(phase))
    return out


def hat(noise, volume, secs=0.05):
    n = int(RATE * secs)
    out = []
    prev = 0.0
    for i in range(n):
        x = noise.next()
        hp = x - prev   # a rough high pass: the difference of samples
        prev = x
        out.append(volume * math.exp(-i / RATE * 70) * hp * 0.5)
    return out


def arena_loop():
    """16 seconds at 120 beats a minute: A minor, F, C, G, twice, with a
    bass, a sixteenth-note arpeggio, a pad, a kick and hats."""
    beat = 0.5
    track = Track(32 * beat)
    noise = Noise(9)
    chords = [(57, [57, 60, 64]), (53, [53, 57, 60]), (48, [55, 60, 64]), (55, [55, 59, 62])]
    for bar in range(8):
        root, notes = chords[bar % 4]
        t0 = bar * 4 * beat
        track.add(t0, pad([midi(n) for n in notes], 4 * beat + 0.4, 0.4))
        for b in range(4):
            t = t0 + b * beat
            track.add(t, [0.55 * s for s in pluck(midi(root - 12), 0.45, 7)])
            track.add(t, kick(0.5))
            track.add(t + beat / 2, hat(noise, 0.12), pan=0.3)
            track.add(t + beat / 4 * 3, hat(noise, 0.06), pan=-0.3)
        arp = [notes[0], notes[1], notes[2], notes[0] + 12]
        if bar % 4 == 3:
            arp = [notes[2], notes[1], notes[0] + 12, notes[2] + 12]
        for k in range(16):
            n = arp[k % 4] + (12 if bar >= 4 and k % 8 >= 4 else 0)
            track.add(t0 + k * beat / 4, [0.3 * s for s in pluck(midi(n), 0.3, 9)],
                      pan=-0.45 if k % 2 == 0 else 0.45)
    return track


def drift_loop():
    """16 seconds, calm: the same chords as a slow arpeggio over a pad and a
    soft bass, with no drums."""
    beat = 0.5
    track = Track(32 * beat)
    chords = [(57, [57, 60, 64]), (53, [53, 57, 60]), (48, [55, 60, 64]), (55, [55, 59, 62])]
    for bar in range(8):
        root, notes = chords[bar % 4]
        t0 = bar * 4 * beat
        track.add(t0, pad([midi(n) for n in notes + [notes[0] + 12]], 4 * beat + 0.6, 0.5))
        track.add(t0, [0.35 * s for s in pluck(midi(root - 12), 1.8, 1.6)])
        arp = [notes[0] + 12, notes[2], notes[1] + 12, notes[2] + 12]
        for k in range(8):
            track.add(t0 + k * beat / 2, [0.2 * s for s in pluck(midi(arp[k % 4]), 0.9, 3.5)],
                      pan=-0.6 + 1.2 * (k % 4) / 3)
    return track


PACKS = {"soundtrack": {"arena.ogg": arena_loop, "drift.ogg": drift_loop}}


def main():
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        raise SystemExit("needs ffmpeg on the PATH, for its Vorbis encoder")
    examples = os.path.join(os.path.dirname(__file__), "..", "examples")
    for pack, tracks in PACKS.items():
        out = os.path.join(examples, pack, "sounds")
        os.makedirs(out, exist_ok=True)
        for name, make in tracks.items():
            with tempfile.TemporaryDirectory() as tmp:
                wav = os.path.join(tmp, "track.wav")
                make().write(wav)
                path = os.path.join(out, name)
                subprocess.run(
                    [ffmpeg, "-v", "error", "-y", "-i", wav, "-c:a", "vorbis", "-strict", "-2",
                     "-q:a", "4", "-map_metadata", "-1", "-fflags", "+bitexact",
                     "-flags:a", "+bitexact", path],
                    check=True,
                )
            print(f"wrote {path} ({os.path.getsize(path)} bytes)")


if __name__ == "__main__":
    main()
