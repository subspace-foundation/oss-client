#!/usr/bin/env python3
"""Makes the Voice Menu pack's clips from its phrase table.

Each `say` phrase of packs/voice-menu/assets/voice/phrases.txt becomes
packs/voice-menu/sounds/voice1/<code>.wav, spoken by Chatterbox
(https://github.com/resemble-ai/chatterbox, MIT licence, code and weights) in
its built-in default voice, with no voice cloning and no recording of anyone.
The clip then goes through ffmpeg: a little lower, compressed and trimmed,
22 050 Hz mono 16-bit PCM, which every client plays.

A text with {square} is spoken as its label, since the square is filled in by
the zone at the time.

Setup (once; about 1 GB of Python packages and a 3 GB model download):

    python3.11 -m venv .venv && .venv/bin/pip install chatterbox-tts==0.1.7
    PYTORCH_ENABLE_MPS_FALLBACK=1 .venv/bin/python scripts/voice-clips.py
    PYTORCH_ENABLE_MPS_FALLBACK=1 .venv/bin/python scripts/voice-clips.py --only gh,db

Needs ffmpeg on the PATH. The same seed and versions give the same clips.
"""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PACK = REPO / "packs" / "voice-menu"
TABLE = PACK / "assets" / "voice" / "phrases.txt"
OUT = PACK / "sounds" / "voice1"

# Lower by about two semitones, take the room out, then even the level.
TREATMENT = ",".join(
    [
        "asetrate=24000*0.89",
        "aresample=22050",
        "highpass=f=90",
        "lowpass=f=7500",
        "acompressor=threshold=-20dB:ratio=4:attack=5:release=80:makeup=4",
        "silenceremove=start_periods=1:start_threshold=-45dB:stop_periods=-1:stop_threshold=-45dB:stop_duration=0.15",
        "alimiter=limit=0.9:level=disabled",
    ]
)


def phrases():
    """(code, spoken text) for every `say` record, in file order."""
    out = []
    for line in TABLE.read_text(encoding="utf-8").splitlines():
        if line.startswith("#") or not line.strip(" "):
            continue
        f = line.split("\t")
        if f[0] == "say" and len(f) == 5:
            code, label, text = f[1], f[3], f[4]
            out.append((code, label if "{square}" in text else text))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--only", help="comma-separated phrase codes")
    ap.add_argument("--seed", type=int, default=7)
    args = ap.parse_args()

    import torch
    import torchaudio
    from chatterbox.tts import ChatterboxTTS

    device = "mps" if torch.backends.mps.is_available() else "cpu"
    model = ChatterboxTTS.from_pretrained(device=device)
    only = set(args.only.split(",")) if args.only else None
    OUT.mkdir(parents=True, exist_ok=True)
    for code, text in phrases():
        if only and code not in only:
            continue
        torch.manual_seed(args.seed)
        urgent = text.endswith("!")
        wav = model.generate(
            text,
            exaggeration=0.85 if urgent else 0.5,
            cfg_weight=0.35 if urgent else 0.5,
        )
        with tempfile.TemporaryDirectory() as tmp:
            raw = os.path.join(tmp, "raw.wav")
            torchaudio.save(raw, wav.cpu(), model.sr)
            dest = OUT / f"{code}.wav"
            subprocess.run(
                ["ffmpeg", "-loglevel", "error", "-y", "-i", raw, "-af", TREATMENT,
                 "-ac", "1", "-ar", "22050", "-c:a", "pcm_s16le", str(dest)],
                check=True,
            )
        print(f"{code}: {text}", flush=True)


if __name__ == "__main__":
    sys.exit(main())
