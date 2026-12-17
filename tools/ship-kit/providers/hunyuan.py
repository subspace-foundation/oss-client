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

from . import GLB_MAGIC, ProviderError, _open, _request, check_url, save_response

NAME = "hunyuan"
KIND = "3d"
KEY_ENV = None
PAID = False
COST = "free: it runs on your own GPU"
URL_ENV = "HUNYUAN3D_URL"
DEFAULT_URL = "http://127.0.0.1:8081"


def server_url():
    """The server's address: this machine only (127.0.0.1 or localhost)."""
    url = os.environ.get(URL_ENV, "").strip().rstrip("/") or DEFAULT_URL
    check_url(url, local=True)
    return url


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
    base = server_url()
    req = _request("POST", base + "/generate", local=True,
                   raw=json.dumps(request_body(img, options)).encode("utf-8"),
                   content_type="application/json")
    log(f"hunyuan: generating on {base} (a few minutes)")
    try:
        with _open(req, 1800, local=True) as r:
            return save_response(r, out_glb, NAME, magic=GLB_MAGIC)
    except urllib.error.HTTPError as e:
        with e:
            raise ProviderError(f"hunyuan answered HTTP {e.code} (its log says why)") from None
    except ProviderError:
        raise
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        raise ProviderError(
            f"could not reach the Hunyuan3D server at {base}: {getattr(e, 'reason', e)} "
            f"(start its api_server.py, or set {URL_ENV})") from None
