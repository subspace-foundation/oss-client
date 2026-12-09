"""Tests for packart.py, offline: the Images API is a fake HTTP server on
this machine. No key is real and nothing is paid for.

    python -I tools/pack-art/test_packart.py
"""
import base64
import io
import json
import os
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np  # noqa: E402

import packart as pa  # noqa: E402

KEY = "sk-test-not-a-real-key-0123456789abcdef"


def panel(w, h):
    """A rounded teal panel on a transparent ground, with a bright border."""
    yy, xx = np.mgrid[0:h, 0:w]
    img = np.zeros((h, w, 4), np.uint8)
    inside = (xx > w * 0.1) & (xx < w * 0.9) & (yy > h * 0.1) & (yy < h * 0.9)
    img[inside] = (20, 70, 72, 255)
    border = inside & ~((xx > w * 0.12) & (xx < w * 0.88) & (yy > h * 0.12) & (yy < h * 0.88))
    img[border] = (120, 230, 190, 255)
    # A soft, nearly transparent haze the alpha cleanup should remove.
    img[(~inside) & (xx < w * 0.05)] = (30, 30, 30, 4)
    return img


def lettering(w, h):
    """A panel with a line of letter-like blocks across it."""
    img = panel(w, h)
    y0, gh, gw = h // 2 - 12, 24, 14
    for i in range(8):
        x0 = w // 4 + i * (gw + 6)
        img[y0 : y0 + gh, x0 : x0 + 3] = (255, 255, 255, 255)
        img[y0 : y0 + 3, x0 : x0 + gw] = (255, 255, 255, 255)
        img[y0 + gh // 2 : y0 + gh // 2 + 3, x0 : x0 + gw] = (255, 255, 255, 255)
    return img


class Fake(BaseHTTPRequestHandler):
    """The Images API: answers with `image` and `usage`, or `fail`."""

    calls = []
    image = staticmethod(panel)
    fail = None
    usage = {
        "input_tokens": 60,
        "input_tokens_details": {"text_tokens": 60, "image_tokens": 0},
        "output_tokens": 4160,
        "output_tokens_details": {"image_tokens": 4160, "text_tokens": 0},
        "total_tokens": 4220,
    }

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        Fake.calls.append({"path": self.path, "auth": self.headers.get("Authorization"), "body": body})
        if Fake.fail:
            code, text = Fake.fail
            data = json.dumps({"error": {"code": "bad", "message": text}}).encode()
            self.send_response(code)
        else:
            w, h = (int(v) for v in body["size"].split("x"))
            png = pa.png_bytes(Fake.image(w // 8, h // 8))
            data = json.dumps(
                {
                    "created": 0,
                    "data": [{"b64_json": base64.b64encode(png).decode()}],
                    "usage": Fake.usage,
                }
            ).encode()
            self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


class PackArt(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Fake)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        pa.API_BASE = f"http://127.0.0.1:{cls.server.server_port}"
        pa.ALLOW_LOCAL_FOR_TESTS = True

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        pa.ALLOW_LOCAL_FOR_TESTS = False
        pa.API_BASE = "https://api.openai.com"

    def setUp(self):
        self.dir = tempfile.mkdtemp()
        Fake.calls, Fake.fail, Fake.image = [], None, staticmethod(panel)
        self.env = os.environ.pop("OPENAI_API_KEY", None)
        os.environ["OPENAI_API_KEY"] = KEY

    def tearDown(self):
        os.environ.pop("OPENAI_API_KEY", None)
        if self.env is not None:
            os.environ["OPENAI_API_KEY"] = self.env

    def path(self, name):
        return os.path.join(self.dir, name)

    def read(self, name, mode="r"):
        with open(self.path(name), mode) as f:
            return f.read()

    def image(self, name="frame.png"):
        return pa.read_png(self.read(name, "rb"))

    def run_tool(self, *args):
        out, err = io.StringIO(), io.StringIO()
        code = pa.main(list(args), out=out, err=err)
        return code, out.getvalue(), err.getvalue()

    def paid(self, *extra, out="frame.png", size="160x96"):
        return self.run_tool(
            "--prompt", "a teal glass panel frame", "--size", size, "--transparent",
            "--out", self.path(out), "--ledger", self.path("ledger.json"),
            "--provenance", self.path("ART.md"), "--paid", *extra,
        )

    def test_without_paid_nothing_is_sent(self):
        code, out, _ = self.run_tool(
            "--prompt", "a frame", "--size", "160x96", "--out", self.path("a.png"),
        )
        self.assertEqual(code, 0)
        self.assertEqual(Fake.calls, [])
        self.assertIn("Dry run: nothing sent", out)
        self.assertIn('"size": "1536x1024"', out)
        self.assertIn("Estimated cost: at most $", out)
        self.assertFalse(os.path.exists(self.path("a.png")))

    def test_paid_writes_the_exact_size_the_ledger_and_provenance(self):
        code, out, err = self.paid()
        self.assertEqual(code, 0, err)
        self.assertEqual(len(Fake.calls), 1)
        call = Fake.calls[0]
        self.assertEqual(call["path"], "/v1/images/generations")
        self.assertEqual(call["auth"], "Bearer " + KEY)
        body = call["body"]
        self.assertEqual(body["model"], pa.DEFAULT_MODEL)
        self.assertEqual(body["background"], "transparent")
        self.assertEqual(body["output_format"], "png")
        self.assertIn("no text, letters", body["prompt"])
        img = self.image()
        self.assertEqual(img.shape, (96, 160, 4))
        ledger = json.loads(self.read("ledger.json"))
        (entry,) = ledger["calls"]
        self.assertEqual(entry["prompt"], "a teal glass panel frame")
        self.assertEqual(entry["size"], "160x96")
        self.assertEqual(entry["api_size"], "1536x1024")
        # 60 text tokens at $5 and 4160 image tokens at $30 a million.
        self.assertAlmostEqual(entry["cost_usd"], 0.1251, places=4)
        self.assertGreater(entry["estimate_usd"], entry["cost_usd"])
        self.assertAlmostEqual(ledger["spent_usd"], 0.1251, places=4)
        prov = self.read("ART.md")
        self.assertIn("`frame.png`", prov)
        self.assertIn(pa.DEFAULT_MODEL, prov)
        self.assertIn('"a teal glass panel frame"', prov)
        self.assertIn("spent $0.1251 of $5.00", out)

    def test_paid_needs_a_ledger(self):
        code, _, err = self.run_tool(
            "--prompt", "a frame", "--size", "64x64", "--out", self.path("a.png"), "--paid",
        )
        self.assertEqual(code, 2)
        self.assertIn("--paid needs --ledger", err)
        self.assertEqual(Fake.calls, [])

    def test_a_call_past_the_budget_is_refused(self):
        with open(self.path("ledger.json"), "w") as f:
            json.dump({"calls": [{"estimate_usd": 4.9, "cost_usd": 4.95}]}, f)
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("refused", err)
        self.assertIn("$0.0500 of its $5.00 budget left", err)
        self.assertEqual(Fake.calls, [])
        # A smaller budget is honoured the same way.
        os.remove(self.path("ledger.json"))
        code, _, err = self.paid("--budget", "0.01")
        self.assertEqual(code, 2)
        self.assertEqual(Fake.calls, [])

    def test_a_call_that_never_reports_counts_at_its_estimate(self):
        Fake.fail = (500, "upstream hiccup")
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("500", err)
        ledger = json.loads(self.read("ledger.json"))
        (entry,) = ledger["calls"]
        self.assertIsNone(entry["cost_usd"])
        self.assertEqual(ledger["spent_usd"], entry["estimate_usd"])
        self.assertFalse(os.path.exists(self.path("frame.png")))

    def test_no_key_names_where_to_put_one_and_sends_nothing(self):
        os.environ.pop("OPENAI_API_KEY")
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("OPENAI_API_KEY", err)
        self.assertIn("--key-file", err)
        self.assertEqual(Fake.calls, [])

    def test_the_key_file_is_read_and_the_key_never_shown(self):
        os.environ.pop("OPENAI_API_KEY")
        key_file = self.path("key")
        with open(key_file, "w") as f:
            f.write(KEY + "\n")
        # The server's error repeats the key; the tool must not.
        Fake.fail = (401, "Incorrect API key provided: " + KEY)
        code, out, err = self.paid("--key-file", key_file)
        self.assertEqual(code, 2)
        self.assertEqual(Fake.calls[0]["auth"], "Bearer " + KEY)
        Fake.fail = None
        code2, out2, err2 = self.paid("--key-file", key_file, out="b.png")
        self.assertEqual(code2, 0, err2)
        written = "".join(self.read(n) for n in ("ledger.json", "ART.md"))
        for text in (out, err, out2, err2, written):
            self.assertNotIn(KEY, text)
            self.assertNotIn(KEY[8:], text)
        self.assertIn("401", err)

    def test_only_the_real_api_host(self):
        pa.ALLOW_LOCAL_FOR_TESTS = False
        try:
            code, _, err = self.paid()
        finally:
            pa.ALLOW_LOCAL_FOR_TESTS = True
        self.assertEqual(code, 2)
        self.assertIn("only https://api.openai.com", err)
        self.assertEqual(Fake.calls, [])

    def test_never_overwrites(self):
        with open(self.path("frame.png"), "wb"):
            pass
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("never overwrites", err)
        self.assertEqual(Fake.calls, [])

    def test_pad_leaves_a_transparent_margin(self):
        code, _, err = self.paid("--pad", "6")
        self.assertEqual(code, 0, err)
        img = self.image()
        self.assertEqual(img.shape, (96, 160, 4))
        a = img[..., 3]
        self.assertEqual(a[:6].max(), 0)
        self.assertEqual(a[-6:].max(), 0)
        self.assertEqual(a[:, :6].max(), 0)
        self.assertEqual(a[:, -6:].max(), 0)
        self.assertEqual(a[48, 80], 255)

    def test_alpha_cleanup_and_palette(self):
        code, _, err = self.paid("--colours", "4")
        self.assertEqual(code, 0, err)
        img = self.image()
        a = img[..., 3]
        self.assertFalse(((a > 0) & (a < 8)).any(), "faint alpha is cleared")
        self.assertTrue((img[a == 0] == 0).all(), "transparent pixels are black")
        visible = img[a > 0][:, :3]
        self.assertLessEqual(len(np.unique(visible, axis=0)), 4)

    def test_hard_alpha(self):
        img = panel(40, 30)
        img[5, 5] = (10, 10, 10, 100)
        img[6, 6] = (10, 10, 10, 200)
        out = pa.clean_alpha(img, "hard")
        self.assertEqual(set(np.unique(out[..., 3])), {0, 255})

    def test_text_is_flagged_and_plain_art_is_not(self):
        self.assertEqual(pa.text_rows(panel(320, 200)), [])
        rows = pa.text_rows(lettering(320, 200))
        self.assertEqual(len(rows), 1, rows)
        self.assertGreaterEqual(rows[0][2], 4)
        Fake.image = staticmethod(lambda w, h: lettering(320, 200))
        code, out, err = self.paid(size="320x200")
        self.assertEqual(code, 0, err)
        self.assertIn("Warning: this may contain text", out)

    def test_allow_text_sends_the_prompt_as_given(self):
        code, out, err = self.paid("--allow-text")
        self.assertEqual(code, 0, err)
        self.assertEqual(Fake.calls[0]["body"]["prompt"], "a teal glass panel frame")

    def test_sizes(self):
        self.assertEqual(pa.api_size(160, 96), (1536, 1024))
        self.assertEqual(pa.api_size(64, 64), (1024, 1024))
        self.assertEqual(pa.api_size(40, 120), (1024, 1536))
        img = panel(300, 200)
        self.assertEqual(pa.cover(img, 64, 64).shape, (64, 64, 4))
        self.assertEqual(pa.resize(img, 900, 600).shape, (600, 900, 4))

    def test_png_round_trip_and_smallest_form(self):
        img = panel(97, 61)
        data = pa.png_bytes(img)
        self.assertTrue((pa.read_png(data) == img).all())
        self.assertEqual(data[25], 3, "few colours: a palette PNG")
        rng = np.random.default_rng(3)
        noisy = rng.integers(0, 256, (33, 47, 4), dtype=np.uint8)
        noisy[..., 3] = 255
        data = pa.png_bytes(noisy)
        self.assertEqual(data[25], 2, "opaque and many colours: RGB")
        self.assertTrue((pa.read_png(data) == noisy).all())

    def test_cost_from_usage(self):
        usage = {
            "input_tokens": 100,
            "input_tokens_details": {"text_tokens": 100, "image_tokens": 0},
            "output_tokens": 1000,
            "output_tokens_details": {"image_tokens": 1000, "text_tokens": 0},
        }
        self.assertAlmostEqual(pa.cost_of("gpt-image-2.5-flare", usage), 0.0305, places=4)
        # A conservative estimate: above what the earlier model's table says.
        self.assertGreater(pa.estimate("gpt-image-2", "medium", (1024, 1024), "x"), 0.053)


if __name__ == "__main__":
    unittest.main()
