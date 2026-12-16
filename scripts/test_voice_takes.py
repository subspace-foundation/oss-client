#!/usr/bin/env python3
"""Tests of the Voice Menu take tools against a fake ElevenLabs on localhost.

    python3 -I scripts/test_voice_takes.py

Nothing here reaches ElevenLabs, and no real key is used.
"""

import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
TAKES = HERE / "voice-takes.py"
PICKED = REPO / "packs" / "voice-menu-takes"
FAKE_KEY = "test-key-7f3a9c"
VOICE_ID = "fakevoice123"


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


takes_mod = load("voice_takes", "voice-takes.py")
audition = load("voice_audition", "voice-audition.py")


class Fake:
    """A fake ElevenLabs: records each request; answers like the real API."""

    def __init__(self, fail=None):
        self.requests = []
        self.fail = fail
        self.redirect = None
        fake = self

        class H(BaseHTTPRequestHandler):
            def answer(self, code, body, ctype="application/json"):
                self.send_response(code)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def handle_one(self, method):
                n = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(n) if n else b""
                fake.requests.append((method, self.path, {k.lower(): v for k, v in self.headers.items()}, body))
                if fake.fail:
                    return self.answer(fake.fail[0], fake.fail[1].encode())
                if fake.redirect:
                    self.send_response(302)
                    self.send_header("Location", fake.redirect + self.path.removeprefix("/v1"))
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                if method == "GET" and self.path == "/v1/voices":
                    voices = [{"name": "Someone Else", "voice_id": "other"}, {"name": "Vet Pilot 1", "voice_id": VOICE_ID}]
                    return self.answer(200, json.dumps({"voices": voices}).encode())
                if method == "POST" and self.path.startswith(f"/v1/text-to-speech/{VOICE_ID}?"):
                    text = json.loads(body)["text"]
                    return self.answer(200, b"ID3fake:" + text.encode(), "audio/mpeg")
                if method == "GET" and self.path == "/v1/user/subscription":
                    return self.answer(200, b'{"character_limit": 1000, "character_count": 250}')
                self.answer(404, b"{}")

            def do_GET(self):
                self.handle_one("GET")

            def do_POST(self):
                self.handle_one("POST")

            def log_message(self, *a):
                pass

        self.server = HTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}/v1"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


def run(args, key=None, cwd=None):
    env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin")}
    if key is not None:
        env["ELEVENLABS_API_KEY"] = key
    return subprocess.run([sys.executable, "-I", str(TAKES), *args], env=env, cwd=cwd,
                          capture_output=True, text=True, timeout=60)


def files_hold(folder, needle):
    return [p for p in Path(folder).rglob("*") if p.is_file() and needle.encode() in p.read_bytes()]


class TakesTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.out = Path(self.tmp.name) / "takes"
        self.fake = Fake()

    def tearDown(self):
        self.fake.close()
        self.tmp.cleanup()

    def test_no_key_refuses_and_calls_nothing(self):
        r = run([str(self.out), "--api", self.fake.url])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("no ElevenLabs API key", r.stderr)
        self.assertIn("ELEVENLABS_API_KEY", r.stderr)
        self.assertIn("--key-file", r.stderr)
        self.assertEqual(self.fake.requests, [])
        self.assertFalse(self.out.exists())

    def test_makes_takes_with_the_key_and_never_shows_it(self):
        r = run([str(self.out), "--only", "gw,ne", "--api", self.fake.url], key=FAKE_KEY)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.splitlines(), ["gw 0", "gw 1", "ne 0", "ne 1", "credits left: 750"])
        for method, path, headers, body in self.fake.requests:
            self.assertEqual(headers.get("xi-api-key"), FAKE_KEY, path)
        speaks = [(p, json.loads(b)) for m, p, h, b in self.fake.requests if m == "POST"]
        self.assertEqual(len(speaks), 4)
        for path, body in speaks:
            self.assertEqual(path, f"/v1/text-to-speech/{VOICE_ID}?output_format=mp3_44100_128")
            self.assertEqual(body["model_id"], "eleven_v3")
            self.assertEqual(body["voice_settings"], {"speed": 1.15})
        self.assertEqual([b["text"] for _, b in speaks],
                         ["Woohoo!", "[excited] Woohoo!", "Need an escort!", "[shouting] Need an escort!"])
        self.assertEqual(sorted(p.name for p in self.out.iterdir()), ["gw_0.mp3", "gw_1.mp3", "ne_0.mp3", "ne_1.mp3"])
        self.assertEqual((self.out / "gw_1.mp3").read_bytes(), b"ID3fake:[excited] Woohoo!")
        self.assertNotIn(FAKE_KEY, r.stdout + r.stderr)
        self.assertEqual(files_hold(self.out, FAKE_KEY), [])

    def test_keeps_takes_already_made(self):
        self.out.mkdir()
        (self.out / "gy_0.mp3").write_bytes(b"kept")
        r = run([str(self.out), "--only", "gy", "--api", self.fake.url], key=FAKE_KEY)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((self.out / "gy_0.mp3").read_bytes(), b"kept")
        texts = [json.loads(b)["text"] for m, p, h, b in self.fake.requests if m == "POST"]
        self.assertEqual(texts, ["Yes!"])

    def test_tag_makes_one_numbered_take(self):
        r = run([str(self.out), "--only", "gy", "--tag", "[calm] ", "--take", "5", "--api", self.fake.url], key=FAKE_KEY)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual([p.name for p in self.out.iterdir()], ["gy_5.mp3"])
        self.assertEqual((self.out / "gy_5.mp3").read_bytes(), b"ID3fake:[calm] Yes!")

    def test_key_file(self):
        kf = Path(self.tmp.name) / "key"
        kf.write_text(FAKE_KEY + "\n")
        r = run([str(self.out), "--only", "gy", "--key-file", str(kf), "--api", self.fake.url])
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.fake.requests[0][2].get("xi-api-key"), FAKE_KEY)
        self.assertNotIn(FAKE_KEY, r.stdout + r.stderr)
        self.assertEqual(files_hold(self.out, FAKE_KEY), [])

    def test_missing_key_file_does_not_show_its_text(self):
        r = run([str(self.out), "--key-file", str(Path(self.tmp.name) / "nope"), "--api", self.fake.url])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("could not read the key file", r.stderr)
        self.assertEqual(self.fake.requests, [])

    def test_an_error_that_echoes_the_key_is_scrubbed(self):
        self.fake.fail = (401, f'{{"detail": "invalid api key {FAKE_KEY}"}}')
        r = run([str(self.out), "--only", "gy", "--api", self.fake.url], key=FAKE_KEY)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("HTTP 401", r.stderr)
        self.assertIn("<key>", r.stderr)
        self.assertNotIn(FAKE_KEY, r.stdout + r.stderr)

    def test_unknown_voice_or_code(self):
        r = run([str(self.out), "--voice", "Nobody", "--api", self.fake.url], key=FAKE_KEY)
        self.assertIn("no voice named 'Nobody'", r.stderr)
        r = run([str(self.out), "--only", "zz", "--api", self.fake.url], key=FAKE_KEY)
        self.assertIn("no such phrase: zz", r.stderr)


class ApiFlagTest(unittest.TestCase):
    """--api takes only ElevenLabs or this machine, so the key can't go elsewhere."""

    REFUSED = [
        "http://example.com/v1",
        "https://api.elevenlabs.io.example.com/v1",
        "http://127.0.0.1.example.com/v1",
        "http://localhost.example.com/v1",
        "http://127.0.0.1@example.com/v1",
        "http://localhost:80@example.com/v1",
        "http://user:pw@127.0.0.1/v1",
        "http://127.0.0.2/v1",
        "http://0.0.0.0/v1",
        "http://[::2]/v1",
        "ftp://127.0.0.1/v1",
        "file:///etc/hosts",
        "http://127.0.0.1:notaport/v1",
        "127.0.0.1/v1",
        "http://127.1/v1",
        "http://localhost./v1",
        "http://127.0.0.1./v1",
        "http://[::ffff:127.0.0.1]/v1",
    ]
    ACCEPTED = [
        "https://api.elevenlabs.io/v1",
        "https://api.elevenlabs.io/v1/",
        "http://127.0.0.1:8123/v1",
        "https://127.0.0.1/v1",
        "http://localhost:8123/v1",
        "http://[::1]:8123/v1",
        "http://LOCALHOST:8123/v1",
    ]

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.out = Path(self.tmp.name) / "takes"
        self.fake = Fake()

    def tearDown(self):
        self.fake.close()
        self.tmp.cleanup()

    def test_other_hosts_are_refused_by_parsing(self):
        for url in self.REFUSED:
            with self.subTest(url=url), self.assertRaises(SystemExit) as e:
                takes_mod.check_api(url)
            self.assertIn("--api is for local tests only", str(e.exception))
        for url in self.ACCEPTED:
            with self.subTest(url=url):
                self.assertEqual(takes_mod.check_api(url), url)

    def test_a_refused_url_stops_before_the_key_is_read_or_sent(self):
        port = self.fake.server.server_address[1]
        # The trailing-dot and IPv4-mapped forms name this machine, and the dotted
        # ones would reach the fake server, so a loose check would send the key.
        for url in [f"http://127.0.0.1@localhost.example.com:{port}/v1", "http://127.0.0.1.example.com/v1",
                    f"http://127.0.0.1.:{port}/v1", f"http://localhost.:{port}/v1",
                    f"http://[::ffff:127.0.0.1]:{port}/v1", f"http://127.1:{port}/v1"]:
            with self.subTest(url=url):
                r = run([str(self.out), "--only", "gy", "--api", url], key=FAKE_KEY)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn("--api is for local tests only", r.stderr)
                self.assertNotIn(FAKE_KEY, r.stdout + r.stderr)
                self.assertFalse(self.out.exists())
        # With no key at all, the --api refusal still comes first.
        r = run([str(self.out), "--api", "http://example.com/v1"])
        self.assertIn("--api is for local tests only", r.stderr)
        self.assertNotIn("no ElevenLabs API key", r.stderr)
        self.assertEqual(self.fake.requests, [])

    def test_a_redirect_is_not_followed_with_the_key(self):
        other = Fake()
        try:
            self.fake.redirect = other.url
            r = run([str(self.out), "--only", "gy", "--api", self.fake.url], key=FAKE_KEY)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("HTTP 302", r.stderr)
            self.assertEqual(len(self.fake.requests), 1)
            self.assertEqual(other.requests, [])
            self.assertNotIn(FAKE_KEY, r.stdout + r.stderr)
        finally:
            other.close()


class TableTest(unittest.TestCase):
    def test_every_line_has_a_delivery(self):
        codes = [c for c, _ in takes_mod.lines()]
        self.assertEqual(sorted(codes), sorted(takes_mod.DELIVERY))

    def test_the_picked_takes_are_one_per_line(self):
        codes = sorted(c for c, _ in takes_mod.lines())
        self.assertEqual(sorted(p.stem for p in PICKED.glob("*.mp3")), codes)
        self.assertEqual(sorted(p.name for p in PICKED.iterdir() if p.suffix != ".mp3"), ["README.md"])


class AuditionTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_picks_keep_known_codes_and_promote_copies_them(self):
        for name in ["gy_0.mp3", "gy_1.mp3", "gn_0.mp3"]:
            (self.dir / name).write_bytes(name.encode())
        saved = audition.save_picks(self.dir, {"gy": 1, "gn": -1, "zz": 0, "gh": "x"})
        self.assertEqual(saved, {"gn": -1, "gy": 1})
        dest = self.dir / "picked"
        done = audition.promote(self.dir, dest)
        self.assertEqual(done, ["gy"])
        self.assertEqual((dest / "gy.mp3").read_bytes(), b"gy_1.mp3")
        self.assertEqual(sorted(p.name for p in dest.iterdir()), ["gy.mp3"])

    def test_page_lists_takes_and_picks(self):
        (self.dir / "gy_0.mp3").write_bytes(b"")
        (self.dir / "gy_2.mp3").write_bytes(b"")
        audition.save_picks(self.dir, {"gy": 2})
        html = audition.page(self.dir)
        self.assertIn('src="/take/gy_0.mp3"', html)
        self.assertIn('name="gy" value="2" checked', html)
        self.assertIn("no takes: voice-takes.py --only gn", html)
        self.assertEqual(audition.takes_of(self.dir, "gy"), [0, 2])


class NoSecretsTest(unittest.TestCase):
    """No key, key path or voice id in the tools or beside the takes."""

    def test_nothing_secret_is_committed(self):
        files = [TAKES, HERE / "voice-audition.py", HERE / "voice-clips.py", PICKED / "README.md"]
        for f in files:
            text = f.read_text(encoding="utf-8")
            self.assertIsNone(re.search(r"sk_[0-9a-f]{16,}", text), f)
            self.assertNotIn(".config/elevenlabs", text, f)
            self.assertNotIn("voice_id\": \"", text, f)
            self.assertIsNone(re.search(r"\b[0-9A-Za-z]{20}\b", text.replace("ELEVENLABS_API_KEY", "")), f)


if __name__ == "__main__":
    unittest.main(verbosity=1)
