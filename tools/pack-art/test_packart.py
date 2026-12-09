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
    # A raw answer body to send instead of an image, or a redirect target.
    body = None
    redirect = None
    # Run while the call is in flight (before answering), or how to break
    # the answer: "short" sends less than its Content-Length, "drop" closes
    # the connection without answering.
    during = None
    cut = None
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
        if Fake.during:
            Fake.during()
        if Fake.cut == "drop":
            self.close_connection = True
            return
        if Fake.redirect:
            self.send_response(302)
            self.send_header("Location", Fake.redirect)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if Fake.body is not None:
            data = Fake.body
            self.send_response(200)
        elif Fake.fail:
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
        if Fake.cut == "short":
            self.wfile.write(data[: len(data) // 2])
            self.close_connection = True
            return
        self.wfile.write(data)

    def log_message(self, *a):
        pass


class Elsewhere(BaseHTTPRequestHandler):
    """Another host: whatever reaches it was carried by a redirect."""

    hits = []

    def _any(self):
        Elsewhere.hits.append(self.headers.get("Authorization"))
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    do_GET = do_POST = _any

    def log_message(self, *a):
        pass


class PackArt(unittest.TestCase):
    USAGE = dict(Fake.usage)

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
        Fake.body, Fake.redirect, Elsewhere.hits = None, None, []
        Fake.during, Fake.cut = None, None
        Fake.usage = dict(PackArt.USAGE)
        self.env = {name: os.environ.pop(name, None) for name in ("OPENAI_API_KEY", "CI")}
        os.environ["OPENAI_API_KEY"] = KEY

    def tearDown(self):
        for name, value in self.env.items():
            os.environ.pop(name, None)
            if value is not None:
                os.environ[name] = value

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


    def assert_no_key(self, *texts):
        for text in texts:
            self.assertNotIn(KEY, text)
            self.assertNotIn(KEY[8:], text)

    def test_a_redirect_is_not_followed(self):
        other = ThreadingHTTPServer(("127.0.0.1", 0), Elsewhere)
        threading.Thread(target=other.serve_forever, daemon=True).start()
        try:
            for code_url in (f"http://127.0.0.1:{other.server_port}/steal",):
                Fake.redirect = code_url
                code, out, err = self.paid()
                self.assertEqual(code, 2)
                self.assertIn("302: a redirect, not followed", err)
                self.assertEqual(Elsewhere.hits, [], "the key went to another host")
                self.assert_no_key(out, err)
        finally:
            other.shutdown()
            other.server_close()

    def test_a_budget_that_is_not_a_finite_amount_is_refused(self):
        for budget in ("nan", "inf", "-inf", "-1"):
            code, _, err = self.paid(f"--budget={budget}")
            self.assertEqual(code, 2, budget)
            self.assertIn("--budget must be", err)
        self.assertEqual(Fake.calls, [])

    def test_a_malformed_key_is_refused_without_repeating_it(self):
        bad = [KEY + "\nX-Other: 1", KEY[:10] + " " + KEY[10:], KEY + "\u00e9", KEY[:5] + "\x01" + KEY[5:]]
        for key in bad:
            os.environ["OPENAI_API_KEY"] = key
            code, out, err = self.paid()
            self.assertEqual(code, 2, repr(key))
            self.assertIn("spaces or control characters", err)
            self.assert_no_key(out, err)
        os.environ.pop("OPENAI_API_KEY")
        key_file = self.path("key")
        with open(key_file, "w") as f:
            f.write(KEY[:10] + "\t" + KEY[10:])
        code, out, err = self.paid("--key-file", key_file)
        self.assertEqual(code, 2)
        self.assertIn("--key-file has spaces", err)
        self.assert_no_key(out, err)
        self.assertEqual(Fake.calls, [])

    def test_a_readable_key_file_is_warned_about(self):
        if os.name != "posix":
            self.skipTest("file modes are POSIX")
        os.environ.pop("OPENAI_API_KEY")
        key_file = self.path("key")
        with open(key_file, "w") as f:
            f.write(KEY)
        os.chmod(key_file, 0o644)
        code, _, err = self.paid("--key-file", key_file)
        self.assertEqual(code, 0, err)
        self.assertIn("can be read by other users", err)
        os.chmod(key_file, 0o600)
        code, _, err = self.paid("--key-file", key_file, out="b.png")
        self.assertEqual(code, 0, err)
        self.assertNotIn("other users", err)

    def test_an_unreadable_image_is_kept_and_its_cost_counted(self):
        junk = base64.b64encode(b"not a png at all").decode()
        Fake.body = json.dumps({"data": [{"b64_json": junk}], "usage": Fake.usage}).encode()
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("could not be read; it is kept in", err)
        self.assertEqual(self.read("frame.raw.png", "rb"), b"not a png at all")
        self.assertFalse(os.path.exists(self.path("frame.png")))
        (entry,) = json.loads(self.read("ledger.json"))["calls"]
        self.assertAlmostEqual(entry["cost_usd"], 0.1251, places=4)
        self.assertEqual(entry["raw"], "frame.raw.png")

    def test_an_answer_without_an_image_is_kept(self):
        Fake.body = b'{"oops": true}'
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("had no image; it is kept in", err)
        self.assertEqual(self.read("frame.raw.response.json", "rb"), b'{"oops": true}')
        (entry,) = json.loads(self.read("ledger.json"))["calls"]
        self.assertEqual(entry["cost_from"], "estimate")
        self.assertEqual(entry["cost_usd"], entry["estimate_usd"])

    def test_incomplete_usage_counts_at_the_estimate(self):
        png = pa.png_bytes(panel(64, 64))
        for usage in ({}, {"output_tokens": "lots"}, {"input_tokens": 5}, {"input_tokens": -1, "output_tokens": 3}):
            Fake.body = json.dumps(
                {"data": [{"b64_json": base64.b64encode(png).decode()}], "usage": usage}
            ).encode()
            name = f"u{len(Fake.calls)}.png"
            code, out, err = self.paid(out=name)
            self.assertEqual(code, 0, err)
            self.assertIn("the usage was incomplete", out)
        calls = json.loads(self.read("ledger.json"))["calls"]
        for entry in calls:
            self.assertEqual(entry["cost_usd"], entry["estimate_usd"])
            self.assertGreater(entry["cost_usd"], 0)

    def test_paid_is_refused_in_ci(self):
        os.environ["CI"] = "true"
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("refusing to pay in CI", err)
        self.assertEqual(Fake.calls, [])
        # A dry run still works there.
        code, out, _ = self.run_tool("--prompt", "a frame", "--size", "64x64", "--out", self.path("d.png"))
        self.assertEqual(code, 0)

    def test_a_bad_pad_is_refused_before_paying(self):
        code, _, err = self.paid("--pad", "48")
        self.assertEqual(code, 2)
        self.assertIn("--pad 48 leaves nothing", err)
        self.assertEqual(Fake.calls, [])
        self.assertFalse(os.path.exists(self.path("ledger.json")))

    def test_a_corrupt_ledger_is_a_plain_refusal(self):
        with open(self.path("ledger.json"), "w") as f:
            f.write("{not json")
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("is not valid JSON", err)
        self.assertEqual(Fake.calls, [])

    def test_runs_side_by_side_keep_every_call(self):
        results = []

        def one(i):
            out, err = io.StringIO(), io.StringIO()
            code = pa.main(
                ["--prompt", "a frame", "--size", "64x64", "--out", self.path(f"c{i}.png"),
                 "--ledger", self.path("ledger.json"), "--paid"],
                out=out, err=err,
            )
            results.append((code, err.getvalue()))

        threads = [threading.Thread(target=one, args=(i,)) for i in range(6)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        self.assertTrue(all(code == 0 for code, _ in results), results)
        calls = json.loads(self.read("ledger.json"))["calls"]
        self.assertEqual(len(calls), 6)
        self.assertTrue(all(c["cost_usd"] is not None for c in calls))
        self.assertEqual(sorted(c["out"] for c in calls), sorted(f"c{i}.png" for i in range(6)))
        leftovers = [n for n in os.listdir(self.dir) if n.endswith(".tmp")]
        self.assertEqual(leftovers, [])

    def test_the_budget_is_checked_under_the_lock(self):
        # Room for one call only: of six side by side, one is paid for.
        one = pa.estimate(pa.DEFAULT_MODEL, "high", (1024, 1024), "a frame" + pa.NO_TEXT)
        results = []

        def go(i):
            out, err = io.StringIO(), io.StringIO()
            code = pa.main(
                ["--prompt", "a frame", "--size", "64x64", "--out", self.path(f"r{i}.png"),
                 "--ledger", self.path("ledger.json"), "--budget", f"{one * 1.5:.4f}", "--paid"],
                out=out, err=err,
            )
            results.append(code)

        threads = [threading.Thread(target=go, args=(i,)) for i in range(6)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        self.assertEqual(sorted(results), [0, 2, 2, 2, 2, 2])
        self.assertEqual(len(Fake.calls), 1)

    def test_usage_of_zero_tokens_counts_at_the_estimate(self):
        # An answer with an image can't have cost nothing: a usage of 0 in or
        # 0 out is recorded at the estimate, never as $0.
        for zero in ("input_tokens", "output_tokens"):
            Fake.usage = dict(PackArt.USAGE, **{zero: 0})
            name = f"z{zero[0]}.png"
            code, out, err = self.paid(out=name)
            self.assertEqual(code, 0, err)
            self.assertIn("the usage was incomplete", out)
        calls = json.loads(self.read("ledger.json"))["calls"]
        self.assertEqual(len(calls), 2)
        for entry in calls:
            self.assertEqual(entry["cost_from"], "estimate")
            self.assertEqual(entry["cost_usd"], entry["estimate_usd"])
            self.assertGreater(entry["cost_usd"], 0)

    def test_a_ledger_deleted_mid_call_gets_the_call_again(self):
        ledger = self.path("ledger.json")
        Fake.during = lambda: os.remove(ledger)
        code, _, err = self.paid()
        self.assertEqual(code, 0, err)
        self.assertIn("was missing when the call came back", err)
        (entry,) = json.loads(self.read("ledger.json"))["calls"]
        self.assertEqual(entry["cost_from"], "usage")
        self.assertGreater(entry["cost_usd"], 0)
        self.assertEqual(json.loads(self.read("ledger.json"))["spent_usd"], entry["cost_usd"])

    def test_a_ledger_that_lost_the_call_gets_it_again(self):
        # replaced mid-call by one without this call: it is added, not dropped
        ledger = self.path("ledger.json")

        def swap():
            with open(ledger, "w", encoding="utf-8") as f:
                json.dump({"calls": [{"id": "older", "estimate_usd": 0.5, "cost_usd": 0.25}]}, f)

        Fake.during = swap
        code, _, err = self.paid()
        self.assertEqual(code, 0, err)
        self.assertIn("was without this call", err)
        calls = json.loads(self.read("ledger.json"))["calls"]
        self.assertEqual([c["id"] for c in calls][0], "older")
        self.assertEqual(len(calls), 2)
        self.assertGreater(calls[1]["cost_usd"], 0)

    def test_an_existing_response_file_is_refused_before_paying(self):
        with open(self.path("frame.raw.response.json"), "wb"):
            pass
        code, _, err = self.paid()
        self.assertEqual(code, 2)
        self.assertIn("frame.raw.response.json exists", err)
        self.assertEqual(Fake.calls, [])
        self.assertFalse(os.path.exists(self.path("ledger.json")))

    def test_a_cut_off_answer_is_a_plain_refusal_counted_at_its_estimate(self):
        # http.client's IncompleteRead (an answer cut short) and
        # RemoteDisconnected (no answer at all)
        errs = {}
        for cut in ("short", "drop"):
            Fake.cut = cut
            code, _, err = self.paid(out=f"{cut}.png")
            errs[cut] = err
            self.assertEqual(code, 2, cut)
            self.assertIn("the request failed:", err)
            self.assertIn("counted at its estimate", err)
            self.assertNotIn("Traceback", err)
            self.assertNotIn(KEY, err)
            self.assertFalse(os.path.exists(self.path(f"{cut}.png")))
        self.assertIn("IncompleteRead", errs["short"])
        self.assertIn("RemoteDisconnected", errs["drop"])
        calls = json.loads(self.read("ledger.json"))["calls"]
        self.assertEqual(len(calls), 2)
        for entry in calls:
            self.assertIsNone(entry["cost_usd"])
        self.assertEqual(
            json.loads(self.read("ledger.json"))["spent_usd"],
            round(sum(c["estimate_usd"] for c in calls), 4),
        )


if __name__ == "__main__":
    unittest.main()
