#!/usr/bin/env python3
"""Picks one take per Voice Menu line by ear, then promotes the picks.

Serves a page at http://127.0.0.1:8766/ listing every `say` line of
packs/voice-menu/assets/voice/phrases.txt with its takes from
scripts/voice-takes.py, each heard through the pack's radio treatment (as
scripts/voice-clips.py makes it, cached beside the take as .radio.wav).
Save writes <takes-folder>/picks.json; "redo" marks a line to make again.
--promote copies each picked take to <code>.mp3 in the folder that
voice-clips.py reads (by default packs/voice-menu-takes/).

    python3 scripts/voice-audition.py <takes-folder>
    python3 scripts/voice-audition.py <takes-folder> --promote
    python3 scripts/voice-clips.py packs/voice-menu-takes

Needs ffmpeg on the PATH for the page (not for --promote).
"""

import argparse
import html
import importlib.util
import json
import re
import shutil
import subprocess
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
PICKED = REPO / "packs" / "voice-menu-takes"
TAKE = re.compile(r"^([a-z]+)_(\d+)\.mp3$")


def _clips():
    spec = importlib.util.spec_from_file_location("voice_clips", HERE / "voice-clips.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


clips = _clips()


def lines():
    """(code, text) for every `say` line, in file order."""
    out = []
    for line in clips.TABLE.read_text(encoding="utf-8").splitlines():
        f = line.split("\t")
        if f[0] == "say" and len(f) == 5:
            out.append((f[1], f[4]))
    return out


def takes_of(folder, code):
    """The take numbers there are for a line, in order."""
    nums = []
    for f in folder.glob(f"{code}_*.mp3"):
        m = TAKE.match(f.name)
        if m and m.group(1) == code:
            nums.append(int(m.group(2)))
    return sorted(nums)


def load_picks(folder):
    p = folder / "picks.json"
    return json.loads(p.read_text(encoding="utf-8")) if p.exists() else {}


def save_picks(folder, picks):
    """Keeps only known codes and whole numbers (-1 = redo)."""
    codes = {c for c, _ in lines()}
    clean = {c: int(n) for c, n in sorted(picks.items()) if c in codes and isinstance(n, int)}
    (folder / "picks.json").write_text(json.dumps(clean, indent=1) + "\n", encoding="utf-8")
    return clean


def radio(mp3):
    """The take through the radio treatment, cached beside it."""
    wav = mp3.with_name(mp3.stem + ".radio.wav")
    if not wav.exists():
        subprocess.run(
            ["ffmpeg", "-nostdin", "-loglevel", "error", "-y", "-i", str(mp3),
             "-af", clips.RADIO, "-ac", "1", "-ar", "22050", str(wav)],
            check=True,
        )
    return wav


def page(folder):
    picks = load_picks(folder)
    rows = []
    for code, text in lines():
        cells = "".join(
            f'<label><input type="radio" name="{code}" value="{n}"{" checked" if picks.get(code) == n else ""}>{n}'
            f'<audio controls preload="none" src="/take/{code}_{n}.mp3"></audio></label>'
            for n in takes_of(folder, code)
        )
        redo = " checked" if picks.get(code) == -1 else ""
        rows.append(
            f"<section><h2>{html.escape(text)} <small>{code}</small></h2>"
            f'<label><input type="radio" name="{code}" value="-1"{redo}>redo</label>'
            f'{cells or "<em>no takes: voice-takes.py --only " + code + "</em>"}</section>'
        )
    return f"""<!doctype html><meta charset="utf-8"><title>Voice Menu takes</title>
<style>body{{font:14px system-ui;background:#111;color:#eee;margin:20px 20px 80px}}
h2{{font-size:16px;margin:14px 0 4px;width:100%}}small{{color:#888;font-weight:400}}
section{{display:flex;flex-wrap:wrap;gap:14px;align-items:center}}label{{display:flex;gap:6px;align-items:center}}
audio{{height:28px;width:220px}}#bar{{position:fixed;bottom:0;left:0;right:0;background:#222;padding:10px 20px}}</style>
<h1>Voice Menu: one take per line (radio)</h1>{''.join(rows)}
<div id="bar"><button id="save">Save picks</button> <span id="msg"></span></div>
<script>
document.getElementById('save').onclick = async () => {{
  const picks = {{}};
  document.querySelectorAll('input[type=radio]:checked').forEach(r => picks[r.name] = +r.value);
  const res = await fetch('/picks', {{method: 'POST', body: JSON.stringify(picks)}});
  document.getElementById('msg').textContent = res.ok ? 'Saved ' + Object.keys(picks).length + ' picks.' : 'Save failed';
}};
</script>"""


def handler(folder):
    class Handler(BaseHTTPRequestHandler):
        def send(self, code, body=b"", ctype="text/plain"):
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            if self.path == "/":
                return self.send(200, page(folder).encode(), "text/html; charset=utf-8")
            name = self.path.removeprefix("/take/")
            if name != self.path and TAKE.match(name) and (folder / name).is_file():
                return self.send(200, radio(folder / name).read_bytes(), "audio/wav")
            self.send(404)

        def do_POST(self):
            if self.path != "/picks":
                return self.send(404)
            try:
                picks = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            except (ValueError, TypeError):
                return self.send(400)
            if not isinstance(picks, dict):
                return self.send(400)
            save_picks(folder, picks)
            self.send(204)

        def log_message(self, *args):
            pass

    return Handler


def promote(folder, dest):
    picks = load_picks(folder)
    dest.mkdir(parents=True, exist_ok=True)
    done, left = [], []
    for code, _ in lines():
        n = picks.get(code)
        src = folder / f"{code}_{n}.mp3"
        if n is None or n < 0 or not src.is_file():
            left.append(code)
            continue
        shutil.copyfile(src, dest / f"{code}.mp3")
        done.append(code)
    print(f"promoted {len(done)} takes into {dest}")
    if left:
        print("not picked (or redo): " + ", ".join(left))
    return done


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("takes", type=Path, help="the folder voice-takes.py wrote")
    ap.add_argument("--promote", action="store_true", help="copy the picked takes, then stop")
    ap.add_argument("--to", type=Path, default=PICKED, help="where --promote copies to (default packs/voice-menu-takes)")
    ap.add_argument("--port", type=int, default=8766)
    a = ap.parse_args(argv)
    if a.promote:
        promote(a.takes, a.to)
        return 0
    print(f"http://127.0.0.1:{a.port}/")
    HTTPServer(("127.0.0.1", a.port), handler(a.takes)).serve_forever()
    return 0


if __name__ == "__main__":
    sys.exit(main())
