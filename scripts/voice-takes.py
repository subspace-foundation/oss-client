#!/usr/bin/env python3
"""Makes takes of the Voice Menu pack's lines with ElevenLabs, for picking by ear.

Each `say` line of packs/voice-menu/assets/voice/phrases.txt (or only the
codes given) is spoken by a voice in the ElevenLabs account, found by its
name, with the eleven_v3 model at speed 1.15: take 0 plain, take 1 with a
mood tag from the line's delivery (calm lines get none). A line whose text
holds {square} is spoken as its label, since the zone fills the square in.
Takes go to <takes-folder>/<code>_<n>.mp3; ones already there are kept. Pick
one per line with scripts/voice-audition.py, then make the clips with
scripts/voice-clips.py.

    python3 scripts/voice-takes.py <takes-folder>
    python3 scripts/voice-takes.py <takes-folder> --only gy,pi
    python3 scripts/voice-takes.py <takes-folder> --only gy --tag "[calm] " --take 5

The API key comes from ELEVENLABS_API_KEY, or else from the file given with
--key-file. It is sent to ElevenLabs only, and never printed or written.
Keep the takes folder outside the repository.
"""

import argparse
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
TABLE = REPO / "packs" / "voice-menu" / "assets" / "voice" / "phrases.txt"
API = "https://api.elevenlabs.io/v1"
VOICE = "Vet Pilot 1"
MODEL = "eleven_v3"
SPEED = 1.15

# Take 1's mood tag by delivery, and each line's delivery (the Dare zone's
# phrase table, where these takes were first made; its codes are this pack's).
TAG = {"calm": "", "hype": "[excited] ", "smug": "[sarcastic] ", "urgent": "[shouting] "}
DELIVERY = {
    code: delivery
    for delivery, codes in {
        "calm": "gy gn gh gb go gcg gra grt grw grd fs bs bc ca cd cc vy vn vs vt vw",
        "urgent": "gq aa af ac db df dc dm ft fe be br nh ne nr na nt tr wc mf mp ms mg sr pp ps pi vh",
        "hype": "gw gca gcs gcn ag ff",
        "smug": "gta gtb gtw",
    }.items()
    for code in codes.split()
}


def lines():
    """(code, spoken text) for every `say` line, in file order."""
    out = []
    for line in TABLE.read_text(encoding="utf-8").splitlines():
        f = line.split("\t")
        if f[0] == "say" and len(f) == 5:
            out.append((f[1], f[3] if "{square}" in f[4] else f[4]))
    return out


def api_key(key_file):
    key = os.environ.get("ELEVENLABS_API_KEY", "").strip()
    if not key and key_file:
        try:
            key = Path(key_file).expanduser().read_text(encoding="utf-8").strip()
        except OSError as e:
            raise SystemExit(f"could not read the key file given with --key-file: {e.strerror}")
    if not key:
        raise SystemExit(
            "no ElevenLabs API key: set ELEVENLABS_API_KEY, or put the key alone in a file "
            "outside the repository and pass it with --key-file <path>"
        )
    return key


LOOPBACK = {"127.0.0.1", "::1", "localhost"}


def check_api(url):
    """Refuse an --api URL that is neither ElevenLabs nor this machine.

    The key goes in a header to this URL, so it is parsed, not string-matched:
    the host must be exactly a loopback name, with no user part.
    """
    if url.rstrip("/") == API:
        return url
    try:
        u = urllib.parse.urlsplit(url)
        u.port  # raises ValueError on a bad port
    except ValueError:
        u = None
    if not (u and u.scheme in ("http", "https") and u.hostname in LOOPBACK
            and u.username is None and u.password is None):
        raise SystemExit("--api is for local tests only: it takes the ElevenLabs URL or an "
                         "http(s) URL on 127.0.0.1, ::1 or localhost")
    return url


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Never follow a redirect, so the key header can't be carried to another host."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


class Api:
    def __init__(self, base, key):
        self.base, self.key = base.rstrip("/"), key

    def scrub(self, text):
        return text.replace(self.key, "<key>")

    def call(self, method, path, body=None, raw=False):
        req = urllib.request.Request(
            self.base + path,
            method=method,
            data=json.dumps(body).encode() if body is not None else None,
            headers={"xi-api-key": self.key, "Content-Type": "application/json"},
        )
        try:
            with OPENER.open(req, timeout=120) as r:
                return r.read() if raw else json.load(r)
        except urllib.error.HTTPError as e:
            detail = e.read().decode("utf-8", "replace")[:300]
            raise SystemExit(self.scrub(f"{method} {path.split('?')[0]}: HTTP {e.code} {detail}"))
        except urllib.error.URLError as e:
            raise SystemExit(self.scrub(f"{method} {path.split('?')[0]}: {e.reason}"))

    def voice_id(self, name):
        for v in self.call("GET", "/voices")["voices"]:
            if v["name"] == name:
                return v["voice_id"]
        raise SystemExit(f"no voice named {name!r} in the ElevenLabs account")

    def speak(self, voice_id, text):
        return self.call(
            "POST",
            f"/text-to-speech/{urllib.parse.quote(voice_id)}?output_format=mp3_44100_128",
            {"text": text, "model_id": MODEL, "voice_settings": {"speed": SPEED}},
            raw=True,
        )


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("takes", type=Path, help="folder for the takes (outside the repository)")
    ap.add_argument("--only", help="comma-separated phrase codes")
    ap.add_argument("--voice", default=VOICE, help=f"the voice's name in the account (default {VOICE!r})")
    ap.add_argument("--tag", help="make one take with this tag (e.g. '[calm] ') instead of the usual two")
    ap.add_argument("--take", type=int, default=2, help="the take number for --tag (default 2)")
    ap.add_argument("--key-file", help="a file holding the API key alone, when ELEVENLABS_API_KEY is unset")
    ap.add_argument("--api", default=API, help=argparse.SUPPRESS)
    a = ap.parse_args(argv)
    check_api(a.api)

    todo = lines()
    if a.only:
        only = set(a.only.split(","))
        unknown = only - {c for c, _ in todo}
        if unknown:
            raise SystemExit("no such phrase: " + ", ".join(sorted(unknown)))
        todo = [(c, t) for c, t in todo if c in only]
    api = Api(a.api, api_key(a.key_file))
    a.takes.mkdir(parents=True, exist_ok=True)
    vid = api.voice_id(a.voice)
    for code, text in todo:
        takes = {a.take: a.tag} if a.tag is not None else {0: "", 1: TAG[DELIVERY.get(code, "calm")]}
        for n, tag in takes.items():
            out = a.takes / f"{code}_{n}.mp3"
            if not out.exists():
                audio = api.speak(vid, tag + text)
                tmp = out.with_suffix(".part")
                tmp.write_bytes(audio)
                tmp.replace(out)
            print(code, n, flush=True)
    s = api.call("GET", "/user/subscription")
    print(f"credits left: {s['character_limit'] - s['character_count']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
