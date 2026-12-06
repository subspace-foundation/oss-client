#!/usr/bin/env python3
"""Makes the Voice Menu pack's clips from a folder of picked takes.

Each `say` phrase of packs/voice-menu/assets/voice/phrases.txt needs a take
<code>.mp3 (or .wav) in the given folder; it becomes
packs/voice-menu/sounds/voice1/<code>.wav after a radio treatment: band-passed
to a headset's range, softly clipped, compressed, trimmed of silence at both
ends and levelled to -16 LUFS, 11 025 Hz mono 16-bit PCM, which every client
plays.

The takes of voice 1 ("Vet Pilot") are ElevenLabs output: a voice made with
ElevenLabs Voice Design, each line spoken by the eleven_v3 model at speed 1.15,
one take picked per line by ear. A text with {square} was spoken as its label,
since the square is filled in by the zone at the time. ElevenLabs' terms apply
to that audio (see packs/README.md); this script only treats it.

    python3 scripts/voice-clips.py <takes-folder>
    python3 scripts/voice-clips.py <takes-folder> --only gh,db

Needs ffmpeg on the PATH. The same takes and ffmpeg give the same clips.
"""

import argparse
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PACK = REPO / "packs" / "voice-menu"
TABLE = PACK / "assets" / "voice" / "phrases.txt"
OUT = PACK / "sounds" / "voice1"

RADIO = ",".join(
    [
        "highpass=f=350",
        "lowpass=f=3800",
        "asoftclip=type=tanh",
        "aexciter=amount=2:drive=6",
        "acompressor=threshold=-18dB:ratio=4:attack=5:release=60",
        "volume=1.4",
    ]
)
_TRIM_START = "silenceremove=start_periods=1:start_threshold=-45dB:start_silence=0.03"
FINISH = f"{_TRIM_START},areverse,{_TRIM_START},areverse,loudnorm=I=-16:TP=-1.5"


def codes():
    """Every `say` code, in file order."""
    out = []
    for line in TABLE.read_text(encoding="utf-8").splitlines():
        f = line.split("\t")
        if f[0] == "say" and len(f) == 5:
            out.append(f[1])
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("takes", type=Path, help="folder of <code>.mp3 or <code>.wav takes")
    ap.add_argument("--only", help="comma-separated phrase codes")
    args = ap.parse_args()

    only = set(args.only.split(",")) if args.only else None
    OUT.mkdir(parents=True, exist_ok=True)
    missing = []
    for code in codes():
        if only and code not in only:
            continue
        take = next((p for p in (args.takes / f"{code}.mp3", args.takes / f"{code}.wav") if p.is_file()), None)
        if take is None:
            missing.append(code)
            continue
        subprocess.run(
            ["ffmpeg", "-nostdin", "-loglevel", "error", "-y", "-i", str(take),
             "-af", f"{RADIO},{FINISH}", "-ac", "1", "-ar", "11025", "-c:a", "pcm_s16le",
             "-map_metadata", "-1", "-fflags", "+bitexact", "-flags:a", "+bitexact",
             str(OUT / f"{code}.wav")],
            check=True,
        )
        print(code, flush=True)
    if missing:
        print("no take for: " + ", ".join(missing), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
