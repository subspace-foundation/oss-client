"""Hunyuan3D running on your own machine: its api_server.py
(https://github.com/Tencent-Hunyuan/Hunyuan3D-2 and Hunyuan3D-2.1).

Free per model, but it needs a recent GPU. Its server turns an *image* into
a model; it has no text input. So this adapter takes `--image` (a concept
picture of the ship, seen from above or three-quarters, on a plain
background), or a 2D sprite drawn first (see pixelship.py).

    python api_server.py --port 8081            # in the Hunyuan3D folder
    blender -b --python shipkit.py -- --provider hunyuan --image ship.png ...

POST {url}/generate with {"image": <base64>, "texture": true, "type": "glb"}
answers with the GLB itself.
"""
import base64
import json
import os
import urllib.error
import urllib.request

from . import GLB_MAGIC, MAX_DOWNLOAD, USER_AGENT, ProviderError, check_url

NAME = "hunyuan"
KIND = "3d"
KEY_ENV = None
PAID = False
COST = "free: it runs on your own GPU"
URL_ENV = "HUNYUAN3D_URL"
DEFAULT_URL = "http://127.0.0.1:8081"


def server_url():
    return os.environ.get(URL_ENV, "").strip().rstrip("/") or DEFAULT_URL


def request_body(image_bytes, options=None):
    body = {"image": base64.b64encode(image_bytes).decode("ascii"), "texture": True,
            "type": "glb", "face_count": 30000}
    body.update(options or {})
    return body


def generate(prompt, out_glb, options=None, log=print, image=None):
    if not image:
        raise ProviderError(
            "Hunyuan3D's server makes a model from a picture, not from text: give --image "
            "(or draw one first with pixelship.py), or use --provider meshy or tripo")
    with open(image, "rb") as f:
        img = f.read()
    url = check_url(server_url() + "/generate")
    req = urllib.request.Request(
        url, data=json.dumps(request_body(img, options)).encode("utf-8"),
        headers={"Content-Type": "application/json", "User-Agent": USER_AGENT}, method="POST")
    log(f"hunyuan: generating on {server_url()} (a few minutes)")
    try:
        with urllib.request.urlopen(req, timeout=1800) as r:
            data = r.read(MAX_DOWNLOAD + 1)
    except urllib.error.HTTPError as e:
        raise ProviderError(f"hunyuan answered HTTP {e.code} (its log says why)") from None
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        raise ProviderError(
            f"could not reach the Hunyuan3D server at {server_url()}: {getattr(e, 'reason', e)} "
            f"(start its api_server.py, or set {URL_ENV})") from None
    if len(data) > MAX_DOWNLOAD or not data.startswith(GLB_MAGIC):
        raise ProviderError("the Hunyuan3D server did not send a GLB (try \"type\": \"glb\")")
    os.makedirs(os.path.dirname(os.path.abspath(out_glb)), exist_ok=True)
    with open(out_glb, "wb") as f:
        f.write(data)
    return out_glb
