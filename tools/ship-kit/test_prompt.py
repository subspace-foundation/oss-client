"""Tests for the prompt path: providers/, prompts.py, sprites.py, shipprompt.py
and pixelship.py. Offline: the services are a fake HTTP server on this machine,
the keys are made up, and nothing is paid for. No Blender needed, only numpy.

    python3 test_prompt.py
"""
import base64
import contextlib
import io
import json
import os
import struct
import sys
import tempfile
import threading
import unittest
import warnings
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np  # noqa: E402

import pixelship  # noqa: E402
import prompts  # noqa: E402
import providers  # noqa: E402
import shipprompt  # noqa: E402
import shipsheet as ss  # noqa: E402
import sprites  # noqa: E402
from providers import hunyuan, meshy, pixellab, tripo  # noqa: E402

providers.POLL_SECONDS = 0
FAKE_KEY = "test-key-not-real-123"
GLB = b"glTF" + struct.pack("<II", 2, 20) + b"\0" * 8


def arrow(size=24, colour=(200, 60, 60)):
    """A nose-up ship-ish sprite: a triangle with a yellow nose tip."""
    img = np.zeros((size, size, 4), np.uint8)
    for y in range(2, size - 2):
        half = (y - 2) * (size // 2 - 3) // (size - 4)
        img[y, size // 2 - 1 - half: size // 2 + 1 + half] = (*colour, 255)
    img[2:6, size // 2 - 1: size // 2 + 1] = (255, 255, 0, 255)
    return img


def png(img):
    return ss.png_bytes(img)


class Fake(BaseHTTPRequestHandler):
    """Answers like the services do. `routes` maps (method, path) to a list
    of answers, used in turn (the last one repeats)."""
    routes = {}
    seen = []

    def _answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(n)) if n else None
        Fake.seen.append((self.command, self.path, dict(self.headers), body))
        queue = Fake.routes.get((self.command, self.path))
        if not queue:
            self.send_response(404)
            self.end_headers()
            return
        status, payload = queue[0] if len(queue) == 1 else queue.pop(0)
        if callable(payload):
            payload = payload()
        if status in (301, 302, 307, 308):
            self.send_response(status)
            self.send_header("Location", payload)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        data = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = _answer

    def log_message(self, *a):
        pass


class Served(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Fake)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.url = f"http://127.0.0.1:{cls.server.server_address[1]}"
        cls.saved = (meshy.BASE, tripo.BASE, pixellab.BASE)
        meshy.BASE = tripo.BASE = pixellab.BASE = cls.url
        providers.ALLOW_LOCAL_FOR_TESTS = True  # the fake services live on this machine

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        providers.ALLOW_LOCAL_FOR_TESTS = False
        meshy.BASE, tripo.BASE, pixellab.BASE = cls.saved

    def setUp(self):
        Fake.routes, Fake.seen = {}, []
        self.tmp = tempfile.mkdtemp()
        self.env = dict(os.environ)
        for k in ("MESHY_API_KEY", "TRIPO_API_KEY", "PIXELLAB_API_KEY", "HUNYUAN3D_URL"):
            os.environ.pop(k, None)

    def tearDown(self):
        os.environ.clear()
        os.environ.update(self.env)

    def quiet(self):
        return contextlib.redirect_stdout(io.StringIO())


class Spending(Served):
    def test_paid_service_needs_the_flag_and_sends_nothing(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        with self.assertRaises(providers.ProviderError) as e:
            shipprompt.fetch("a ship", "meshy", 3, os.path.join(self.tmp, "s"), paid=False)
        self.assertIn("--paid", str(e.exception))
        self.assertIn("3 call", str(e.exception))
        self.assertEqual(Fake.seen, [])

    def test_pixelship_needs_the_flag_too(self):
        os.environ["PIXELLAB_API_KEY"] = FAKE_KEY
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(SystemExit):
            pixelship.main(["--prompt", "a ship", "--out", os.path.join(self.tmp, "s.png")])
        self.assertIn("--paid", err.getvalue())
        self.assertEqual(Fake.seen, [])

    def test_local_service_is_free(self):
        hunyuan.PAID or providers.require_paid(hunyuan, paid=False)

    def test_missing_key_names_the_variable_and_sends_nothing(self):
        with self.assertRaises(providers.ProviderError) as e:
            shipprompt.fetch("a ship", "tripo", 1, os.path.join(self.tmp, "s"), paid=True)
        self.assertIn("TRIPO_API_KEY", str(e.exception))
        self.assertEqual(Fake.seen, [])

    def test_key_never_appears_in_errors(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/openapi/v2/text-to-3d")] = [(500, {"message": "boom " + "x"})]
        with self.assertRaises(providers.ProviderError) as e:
            meshy.generate("a ship", os.path.join(self.tmp, "s.glb"), log=lambda m: None)
        self.assertIn("HTTP 500", str(e.exception))
        self.assertNotIn(FAKE_KEY, str(e.exception))

    def fake_dns(self, table):
        """Replaces name lookups: host -> list of addresses."""
        import socket
        saved = providers.RESOLVE

        def resolve(host, port, *a):
            if host not in table:
                raise socket.gaierror("no such name")
            return [(socket.AF_INET6 if ":" in ip else socket.AF_INET, socket.SOCK_STREAM, 6, "",
                      (ip, port)) for ip in table[host]]
        providers.RESOLVE = resolve
        self.addCleanup(setattr, providers, "RESOLVE", saved)

    def test_only_https_to_public_hosts(self):
        self.fake_dns({"api.example.org": ["93.184.215.14"]})
        providers.ALLOW_LOCAL_FOR_TESTS = False
        try:
            providers.check_url("https://api.example.org/x")
            for bad in ("http://example.org/x", "file:///etc/passwd", "ftp://x/y",
                        "http://127.0.0.1:9/x", "https://127.0.0.1/x", "https://localhost/x",
                        "https://10.1.2.3/x", "https://192.168.0.1/x", "https://169.254.169.254/x",
                        "https://[::1]/x", "https://[fd00::1]/x"):
                with self.assertRaises(providers.ProviderError, msg=bad):
                    providers.check_url(bad)
            # A local model server: this machine only.
            providers.check_url("http://127.0.0.1:8081/generate", local=True)
            providers.check_url("http://localhost:8081/generate", local=True)
            for bad in ("http://192.168.0.5:8081/x", "http://example.org/x", "https://10.0.0.1/x"):
                with self.assertRaises(providers.ProviderError, msg=bad):
                    providers.check_url(bad, local=True)
            os.environ["HUNYUAN3D_URL"] = "http://gpu-box.example.org:8081"
            with self.assertRaises(providers.ProviderError):
                hunyuan.server_url()
        finally:
            providers.ALLOW_LOCAL_FOR_TESTS = True

    def test_disguised_and_resolved_local_addresses_are_refused(self):
        self.fake_dns({
            "api.example.org": ["93.184.215.14", "2606:2800:21f:cb07:6820:80da:af6b:8b2c"],
            "sneaky.example.org": ["93.184.215.14", "10.0.0.7"],  # any local answer refuses
            "inside.example.org": ["192.168.1.20"],
            "cgnat.example.org": ["100.64.3.4"],
            "v6local.example.org": ["fd12::1"],
            "mapped.example.org": ["::ffff:127.0.0.1"],
            "empty.example.org": [],
        })
        providers.ALLOW_LOCAL_FOR_TESTS = False
        try:
            providers.check_url("https://api.example.org/x")
            providers.check_url("https://api.example.org./x")  # trailing dot, same host
            for bad in (
                # numbers the OS reads as 127.0.0.1
                "https://2130706433/", "https://0x7f.1/", "https://127.1/", "https://017.0.0.1/",
                "https://0x7f000001/",
                # localhost with a trailing dot, and IPv4-mapped IPv6
                "https://localhost./", "https://LOCALHOST/", "https://[::ffff:127.0.0.1]/",
                # shared address space (100.64.0.0/10)
                "https://100.64.0.1/", "https://100.127.255.254/",
                # names that resolve to non-public addresses
                "https://sneaky.example.org/", "https://inside.example.org/",
                "https://cgnat.example.org/", "https://v6local.example.org/",
                "https://mapped.example.org/", "https://empty.example.org/",
            ):
                with self.assertRaises(providers.ProviderError, msg=bad):
                    providers.check_url(bad)
            with self.assertRaises(providers.TransientError):  # unknown name: retried later
                providers.check_url("https://nowhere.example.org/")
            # The local server rule takes literal loopback only.
            providers.check_url("http://localhost.:8081/", local=True)
            providers.check_url("http://[::1]:8081/", local=True)
            for bad in ("http://127.1:8081/", "http://2130706433:8081/",
                        "http://api.example.org:8081/"):
                with self.assertRaises(providers.ProviderError, msg=bad):
                    providers.check_url(bad, local=True)
        finally:
            providers.ALLOW_LOCAL_FOR_TESTS = True

    def test_redirect_to_a_name_that_resolves_locally_is_refused(self):
        self.fake_dns({"inside.example.org": ["10.1.1.1"]})
        Fake.routes[("GET", "/hop")] = [(302, "https://inside.example.org/x")]
        with self.assertRaises(providers.ProviderError) as e:
            providers.http_json("GET", self.url + "/hop", FAKE_KEY)
        self.assertIn("refusing", str(e.exception))
        self.assertEqual(len(Fake.seen), 1)

    def test_redirects_are_checked(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        Fake.routes[("GET", "/openapi/v2/tasks/r")] = [(302, "http://example.org/steal")]
        with self.assertRaises(providers.ProviderError) as e:
            providers.http_json("GET", self.url + "/openapi/v2/tasks/r", FAKE_KEY)
        self.assertIn("refusing", str(e.exception))
        self.assertEqual(len(Fake.seen), 1)

    def test_key_is_not_forwarded_to_another_host(self):
        port = self.server.server_address[1]
        Fake.routes[("GET", "/a")] = [(302, f"http://localhost:{port}/b")]
        Fake.routes[("GET", "/b")] = [(200, {"ok": True})]
        Fake.routes[("GET", "/same")] = [(302, "/b")]
        self.assertEqual(providers.http_json("GET", self.url + "/a", FAKE_KEY), {"ok": True})
        self.assertEqual(Fake.seen[0][2].get("Authorization"), f"Bearer {FAKE_KEY}")
        self.assertNotIn("Authorization", Fake.seen[1][2])
        Fake.seen.clear()
        providers.http_json("GET", self.url + "/same", FAKE_KEY)
        self.assertEqual(Fake.seen[1][2].get("Authorization"), f"Bearer {FAKE_KEY}")


class ThreeD(Served):
    def test_http_errors_are_closed(self):
        Fake.routes[("GET", "/task")] = [(402, {}), (500, {"message": "boom"})]
        os.environ["HUNYUAN3D_URL"] = self.url
        out = os.path.join(self.tmp, "ship.glb")
        with warnings.catch_warnings():
            warnings.simplefilter("error", ResourceWarning)
            for kind, message in [(providers.ProviderError, "402: the account is out of credits"),
                                  (providers.TransientError, "500: boom")]:
                with self.assertRaisesRegex(kind, message) as err:
                    providers.http_json("GET", self.url + "/task")
                self.assertIs(type(err.exception), kind)
                self.assertTrue(err.exception.__context__.closed)
            with self.assertRaisesRegex(providers.ProviderError, "failed: HTTP 404") as err:
                providers.download(self.url + "/missing", out)
            self.assertTrue(err.exception.__context__.closed)
            with self.quiet(), self.assertRaisesRegex(providers.ProviderError, "HTTP 404") as err:
                hunyuan.generate("", out, image=__file__)
            self.assertTrue(err.exception.__context__.closed)

    def test_meshy_creates_polls_and_downloads(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/openapi/v2/text-to-3d")] = [(202, {"id": "t1"})]
        Fake.routes[("GET", "/openapi/v2/tasks/t1")] = [
            (200, {"status": "IN_PROGRESS", "progress": 40}),
            (200, lambda: {"status": "SUCCEEDED", "progress": 100,
                           "output": {"model_urls": {"glb": self.url + "/files/m.glb"}}}),
        ]
        Fake.routes[("GET", "/files/m.glb")] = [(200, GLB)]
        logs = []
        with self.quiet():
            paths = shipprompt.fetch("purple eggplant fighter", "meshy", 1,
                                     os.path.join(self.tmp, "egg"), paid=True, log=logs.append)
        self.assertEqual(paths, [os.path.join(self.tmp, "egg.glb")])
        with open(paths[0], "rb") as f:
            self.assertEqual(f.read(), GLB)
        method, path, headers, body = Fake.seen[0]
        self.assertEqual(headers.get("Authorization"), f"Bearer {FAKE_KEY}")
        self.assertTrue(body["prompt"].startswith("purple eggplant fighter. Single object"))
        self.assertEqual(body["target_formats"], ["glb"])
        self.assertFalse(any(FAKE_KEY in m or "/files/" in m for m in logs))
        with open(os.path.join(self.tmp, "egg.json")) as f:
            meta = json.load(f)
        self.assertEqual((meta["service"], meta["prompt"]), ("meshy", "purple eggplant fighter"))
        self.assertIn("meshy", shipprompt.provenance(paths[0]))

    def test_meshy_polls_are_retried_but_the_paid_create_is_not(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/openapi/v2/text-to-3d")] = [(202, {"id": "t3"})]
        Fake.routes[("GET", "/openapi/v2/tasks/t3")] = [
            (503, {"message": "busy"}), (429, {}),
            (200, lambda: {"status": "SUCCEEDED",
                           "output": {"model_urls": {"glb": self.url + "/files/m3.glb"}}})]
        Fake.routes[("GET", "/files/m3.glb")] = [(502, b""), (200, GLB)]
        logs = []
        meshy.generate("x", os.path.join(self.tmp, "x.glb"), log=logs.append)
        self.assertEqual(sum(1 for m, *_ in Fake.seen if m == "POST"), 1)
        self.assertTrue(any("trying again" in m for m in logs))
        Fake.seen.clear()
        Fake.routes[("POST", "/openapi/v2/text-to-3d")] = [(503, {})]
        with self.assertRaises(providers.ProviderError):
            meshy.generate("x", os.path.join(self.tmp, "y.glb"), log=lambda m: None)
        self.assertEqual(len(Fake.seen), 1)

    def test_a_lost_paid_task_can_be_resumed(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/openapi/v2/text-to-3d")] = [(202, {"id": "t9"})]
        Fake.routes[("GET", "/openapi/v2/tasks/t9")] = [(500, {})]
        out = os.path.join(self.tmp, "lost")
        with self.assertRaises(providers.ProviderError) as e:
            shipprompt.fetch("x", "meshy", 1, out, paid=True, log=lambda m: None)
        self.assertIn("--resume t9", str(e.exception))
        self.assertFalse(os.path.exists(out + ".glb"))
        # Later: the task finished. Resuming needs no --paid and creates nothing.
        Fake.seen.clear()
        Fake.routes[("GET", "/openapi/v2/tasks/t9")] = [
            (200, lambda: {"status": "SUCCEEDED",
                           "output": {"model_urls": {"glb": self.url + "/files/m9.glb"}}})]
        Fake.routes[("GET", "/files/m9.glb")] = [(200, GLB)]
        paths = shipprompt.fetch(None, "meshy", 1, out, resume="t9", log=lambda m: None)
        self.assertEqual(paths, [out + ".glb"])
        self.assertFalse(any(m == "POST" for m, *_ in Fake.seen))
        self.assertIn("task t9", shipprompt.provenance(paths[0]))

    def test_nothing_is_overwritten(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        out = os.path.join(self.tmp, "mine")
        with open(out + "-2.glb", "wb") as f:
            f.write(b"my own model")
        with self.assertRaises(providers.ProviderError) as e:
            shipprompt.fetch("x", "meshy", 2, out, paid=True)
        self.assertIn("already exists", str(e.exception))
        self.assertEqual(Fake.seen, [])
        with open(out + "-2.glb", "rb") as f:
            self.assertEqual(f.read(), b"my own model")
        # And at the moment of writing, too.
        Fake.routes[("GET", "/files/g.glb")] = [(200, GLB)]
        with self.assertRaises(providers.ProviderError):
            providers.download(self.url + "/files/g.glb", out + "-2.glb", magic=providers.GLB_MAGIC)
        with open(out + "-2.glb", "rb") as f:
            self.assertEqual(f.read(), b"my own model")

    def test_a_bad_download_leaves_no_file(self):
        Fake.routes[("GET", "/files/bad.glb")] = [(200, b"<html>" + b"x" * 5000)]
        path = os.path.join(self.tmp, "bad.glb")
        with self.assertRaises(providers.ProviderError):
            providers.download(self.url + "/files/bad.glb", path, magic=providers.GLB_MAGIC)
        self.assertFalse(os.path.exists(path))
        saved = providers.MAX_DOWNLOAD
        providers.MAX_DOWNLOAD = 10
        try:
            Fake.routes[("GET", "/files/big.glb")] = [(200, GLB + b"\0" * 100)]
            with self.assertRaises(providers.ProviderError):
                providers.download(self.url + "/files/big.glb", path, magic=providers.GLB_MAGIC)
            self.assertFalse(os.path.exists(path))
        finally:
            providers.MAX_DOWNLOAD = saved

    def test_candidates_are_capped_in_fetch_itself(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        for n in (0, 9):
            with self.assertRaises(providers.ProviderError):
                shipprompt.fetch("x", "meshy", n, os.path.join(self.tmp, "c"), paid=True)
        self.assertEqual(Fake.seen, [])

    def test_meshy_failure_is_reported(self):
        os.environ["MESHY_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/openapi/v2/text-to-3d")] = [(202, {"id": "t2"})]
        Fake.routes[("GET", "/openapi/v2/tasks/t2")] = [
            (200, {"status": "FAILED", "task_error": {"message": "prompt rejected"}})]
        with self.assertRaises(providers.ProviderError) as e:
            meshy.generate("x", os.path.join(self.tmp, "x.glb"), log=lambda m: None)
        self.assertIn("prompt rejected", str(e.exception))
        self.assertNotIn("--resume", str(e.exception))  # a failed task can't be resumed

    def test_tripo_candidates_vary_and_refuse_non_glb(self):
        os.environ["TRIPO_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/v3/generation/text-to-model")] = [
            (200, {"code": 0, "data": {"task_id": "a"}})]
        Fake.routes[("GET", "/v3/tasks/a")] = [
            (200, lambda: {"code": 0, "data": {"status": "success",
                                               "output": {"model_url": self.url + "/m.glb"}}})]
        Fake.routes[("GET", "/m.glb")] = [(200, GLB)]
        with self.quiet():
            paths = shipprompt.fetch("a whale ship", "tripo", 2, os.path.join(self.tmp, "w"),
                                     paid=True, seed=1)
        self.assertEqual([os.path.basename(p) for p in paths], ["w-1.glb", "w-2.glb"])
        prompts_sent = [b["prompt"] for m, p, h, b in Fake.seen if m == "POST"]
        self.assertEqual(len(prompts_sent), 2)
        self.assertNotEqual(prompts_sent[0], prompts_sent[1])  # the second is another take
        Fake.routes[("GET", "/m.glb")] = [(200, b"<html>nope</html>")]
        with self.assertRaises(providers.ProviderError):
            tripo.generate("x", os.path.join(self.tmp, "x.glb"), log=lambda m: None)

    def test_tripo_error_code(self):
        os.environ["TRIPO_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/v3/generation/text-to-model")] = [
            (200, {"code": 2015, "message": "model retired"})]
        with self.assertRaises(providers.ProviderError) as e:
            tripo.generate("x", os.path.join(self.tmp, "x.glb"), log=lambda m: None)
        self.assertIn("model retired", str(e.exception))

    def test_hunyuan_takes_a_picture_from_this_machine(self):
        os.environ["HUNYUAN3D_URL"] = self.url
        Fake.routes[("POST", "/generate")] = [(200, GLB)]
        pic = os.path.join(self.tmp, "ship.png")
        ss.write_png(pic, arrow())
        with self.quiet(), self.assertRaises(providers.ProviderError):
            shipprompt.fetch("a ship", "hunyuan", 1, os.path.join(self.tmp, "h"))
        with self.quiet():
            paths = shipprompt.fetch(None, "hunyuan", 1, os.path.join(self.tmp, "h"), image=pic)
        body = Fake.seen[-1][3]
        self.assertEqual(base64.b64decode(body["image"]), png(arrow()))
        self.assertNotIn("Authorization", Fake.seen[-1][2])
        self.assertTrue(os.path.exists(paths[0]))

    def test_2d_service_is_not_a_3d_provider(self):
        with self.assertRaises(providers.ProviderError):
            shipprompt.fetch("x", "pixellab", 1, os.path.join(self.tmp, "x"), paid=True)

    def test_provider_options(self):
        self.assertEqual(shipprompt.parse_options(["enable_pbr=true", "texture_prompt=matte red",
                                                   "target_polycount=8000"]),
                         {"enable_pbr": True, "texture_prompt": "matte red",
                          "target_polycount": 8000})
        self.assertNotIn("texture_model", meshy.request_body("x", {"should_texture": False}))


class TwoD(Served):
    def test_stock_style_candidates_then_build_a_pack(self):
        os.environ["PIXELLAB_API_KEY"] = FAKE_KEY
        batch = [arrow(36, c) for c in ((200, 60, 60), (60, 200, 60), (60, 60, 200))]
        two = np.concatenate([arrow(18), arrow(18)], axis=1)  # a grid: thrown out
        images = [{"type": "base64", "base64": "data:image/png;base64,"
                   + base64.b64encode(png(i)).decode()} for i in batch + [two]]
        Fake.routes[("POST", "/v2/generate-with-style-v2")] = [(202, {"background_job_id": "j"})]
        Fake.routes[("GET", "/v2/background-jobs/j")] = [
            (200, {"status": "processing"}),
            (200, {"status": "completed", "last_response": {"images": images},
                   "usage": {"type": "usd", "usd": 0.05}})]
        out = os.path.join(self.tmp, "egg.png")
        with self.quiet():
            paths = pixelship.main(["--prompt", "eggplant fighter", "--paid", "--out", out,
                                    "--candidates", "8", "--seed", "3"])
        self.assertEqual(len(paths), 3)
        self.assertTrue(os.path.exists(os.path.join(self.tmp, "egg-candidates.png")))
        body = Fake.seen[0][3]
        self.assertTrue(body["description"].startswith(prompts.ORIGINAL))
        self.assertIn(len(body["style_images"]), (1, 2))
        self.assertEqual(body["style_images"][0]["width"], 36)

        pack = os.path.join(self.tmp, "pack")
        with self.quiet():
            pixelship.main(["--sprite", paths[1], "--out", out, "--pack", pack,
                            "--license", "CC0-1.0"])
        with open(out, "rb") as f:
            sheet = ss.read_png(f.read())
        self.assertEqual(sheet.shape, (144, 360, 4))
        with open(os.path.join(pack, "manifest.toml"), encoding="utf-8") as f:
            manifest = f.read()
        self.assertIn("[[ship_sheet]]", manifest)
        self.assertIn("pixellab", manifest)
        self.assertTrue(os.path.exists(os.path.join(self.tmp, "egg.gif")))

    def test_candidates_never_replace_files(self):
        os.environ["PIXELLAB_API_KEY"] = FAKE_KEY
        out = os.path.join(self.tmp, "p.png")
        with open(os.path.join(self.tmp, "p-cand-2.png"), "wb") as f:
            f.write(b"mine")
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(SystemExit):
            pixelship.main(["--prompt", "x", "--paid", "--out", out])
        self.assertIn("already exists", err.getvalue())
        self.assertEqual(Fake.seen, [])

    def test_detailed_style_one_call_per_candidate(self):
        os.environ["PIXELLAB_API_KEY"] = FAKE_KEY
        Fake.routes[("POST", "/v2/create-image-pixflux")] = [
            (200, {"image": {"type": "base64", "base64": base64.b64encode(png(arrow(64))).decode()}})]
        with self.quiet():
            pixelship.main(["--prompt", "x", "--paid", "--style", "detailed", "--candidates", "2",
                            "--out", os.path.join(self.tmp, "d.png")])
        posts = [b for m, p, h, b in Fake.seen if m == "POST"]
        self.assertEqual(len(posts), 2)
        self.assertEqual(posts[0]["image_size"], {"width": 128, "height": 128})
        self.assertIn("overhead", posts[0]["description"])


class Sprites(unittest.TestCase):
    def test_frames_turn_clockwise_from_nose_up(self):
        frames = [ss.finish_alpha(f) for f in sprites.turn_frames(arrow(), 36)]
        self.assertEqual(len(frames), 40)

        def nose(f):  # where the yellow tip is, relative to the centre
            m = (f[..., 0] > 180) & (f[..., 1] > 180) & (f[..., 2] < 120) & (f[..., 3] > 0)
            ys, xs = np.nonzero(m)
            return xs.mean() - 18, ys.mean() - 18

        x, y = nose(frames[0])
        self.assertLess(y, -8)
        self.assertLess(abs(x), 2)
        x, y = nose(frames[10])  # 90 degrees clockwise: nose right
        self.assertGreater(x, 8)
        self.assertLess(abs(y), 2)
        x, y = nose(frames[30])  # nose left
        self.assertLess(x, -8)

    def test_the_ship_stays_inside_every_frame(self):
        for f in sprites.turn_frames(arrow(30), 36):
            a = f[..., 3]
            self.assertEqual(a[0].max() + a[-1].max() + a[:, 0].max() + a[:, -1].max(), 0)

    def test_clean_rejects_grids_and_empty_images(self):
        with self.assertRaises(ValueError):
            sprites.clean(np.concatenate([arrow(18), arrow(18)], axis=1))
        with self.assertRaises(ValueError):
            sprites.clean(np.zeros((10, 10, 4), np.uint8))
        glow = arrow(30)
        glow[28, 2] = (255, 255, 255, 255)  # a small detached bit is fine
        self.assertEqual(sprites.clean(glow).shape[2], 4)
        on_black = arrow(20)
        on_black[..., 3] = 255
        self.assertLess(sprites.clean(on_black).shape[0], 20)

    def test_spread_prefers_different_ships(self):
        red, red2, green = arrow(24, (200, 60, 60)), arrow(24, (205, 60, 60)), arrow(24, (40, 220, 40))
        picked = sprites.spread([red, red2, green], 2)
        colours = sorted(tuple(p[14, 12, :3]) for p in picked)
        self.assertIn((40, 220, 40), colours)

    def test_read_bmp_8bit(self):
        w, h = 4, 2
        pal = bytes([0, 0, 0, 0, 0, 0, 255, 0]) + b"\0" * 4 * 254  # 0 black, 1 red (BGR0)
        rows = bytes([1, 0, 0, 0]) + bytes([0, 0, 0, 1])  # bottom row first
        off = 14 + 40 + len(pal)
        bmp = (b"BM" + struct.pack("<IHHI", off + len(rows), 0, 0, off)
               + struct.pack("<IiiHHIIiiII", 40, w, h, 1, 8, 0, len(rows), 0, 0, 256, 0)
               + pal + rows)
        img = sprites.read_bmp(bmp)
        self.assertEqual(img.shape, (2, 4, 4))
        self.assertEqual(tuple(img[1, 0, :3]), (255, 0, 0))  # bottom-left
        self.assertEqual(tuple(img[0, 3, :3]), (255, 0, 0))  # top-right
        self.assertEqual(sprites.key_black(img)[0, 0, 3], 0)

    def test_stock_sheet_gives_eight_style_references(self):
        path = pixelship.STOCK_SHIPS
        if not os.path.exists(path):
            self.skipTest("no stock ships sheet in this checkout")
        noses = pixelship.stock_noses(path)
        self.assertEqual(len(noses), 8)
        import random
        refs = sprites.pick_refs(noses, random.Random(1), 2)
        self.assertEqual([(w, h) for _, w, h in refs], [(36, 36), (36, 36)])

    def test_contact_sheet_numbers_each_candidate(self):
        img = sprites.contact_sheet([arrow(20)] * 5, cell=48, columns=4)
        self.assertEqual(img.shape[1], 4 * 54 + 6)
        self.assertEqual(img.shape[0], 2 * 54 + 6)


class Prompts(unittest.TestCase):
    def test_raw_prompt_is_unchanged(self):
        self.assertEqual(prompts.brief_3d("  a  red ship ", raw=True), "a red ship")
        self.assertEqual(prompts.brief_2d("a red ship", raw=True), "a red ship")

    def test_suffixes(self):
        self.assertIn("No ground plane", prompts.brief_3d("a red ship."))
        b = prompts.brief_2d("a red ship")
        self.assertIn("overhead", b)
        self.assertIn("12 o'clock", b)

    def test_random_brief_is_repeatable_with_a_seed(self):
        import random
        self.assertEqual(prompts.random_brief(random.Random(5)), prompts.random_brief(random.Random(5)))


class Png(unittest.TestCase):
    def test_palette_png(self):
        import zlib

        def chunk(k, d):
            return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
        raw = b"\0\x00\x01"  # one row: index 0, index 1
        data = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 3, 0, 0, 0))
                + chunk(b"PLTE", bytes([0, 0, 0, 10, 20, 30])) + chunk(b"tRNS", b"\x00")
                + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
        img = ss.read_png(data)
        self.assertEqual(img[0, 0, 3], 0)
        self.assertEqual(tuple(img[0, 1]), (10, 20, 30, 255))


if __name__ == "__main__":
    unittest.main()
