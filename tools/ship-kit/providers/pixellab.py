"""PixelLab: 2D pixel-art ships (https://api.pixellab.ai/v2/llms.txt).

Two styles:

- "stock" (POST /v2/generate-with-style-v2): one or two of the stock ships
  are sent as the style reference, at the game's own 36 pixels. One call
  answers with a batch of about 36 nose-up ships in that style, from which
  pixelship.py picks the ones that differ most. The references set the
  rendering (pixel scale, palette depth, shading, outline); the brief asks
  for an original shape.
- "detailed" (POST /v2/create-image-pixflux): one 128-pixel sprite per call,
  shrunk to the frame size when the sheet is built.

A 2D sprite is turned to make the 40 frames, so its light turns with it and
it has no roll sheet: that is the look of this style. The 3D services give
fixed lights and roll.
"""
import base64
import random
from urllib.parse import quote

from . import ProviderError, api_key, http_json, poll

NAME = "pixellab"
KIND = "2d"
KEY_ENV = "PIXELLAB_API_KEY"
PAID = True
COST = "PixelLab credits per call; each answer reports what it used (see your plan)"
BASE = "https://api.pixellab.ai"
STYLES = ("stock", "detailed")


def _b64(data):
    return base64.b64encode(data).decode("ascii")


def _decode(item):
    """A Base64Image (possibly a data: URL) -> uint8 RGBA array."""
    import shipsheet as ss
    raw = (item or {}).get("base64") or ""
    if raw.startswith("data:"):
        raw = raw.split(",", 1)[-1]
    try:
        return ss.read_png(base64.b64decode(raw))
    except Exception:
        raise ProviderError("pixellab sent an image that is not a PNG") from None


def style_body(description, style_text, refs_png, seed=None):
    body = {
        "style_images": [{"image": {"type": "base64", "base64": _b64(p)}, "width": w, "height": h}
                         for p, w, h in refs_png],
        "description": description[:2000],
        "style_description": style_text[:500],
        "no_background": True,
    }
    if seed is not None:
        body["seed"] = seed
    return body


def pixflux_body(description, negative=None, size=128, seed=None):
    body = {"description": description, "image_size": {"width": size, "height": size},
            "no_background": True}
    if negative:
        body["negative_description"] = negative
    if seed is not None:
        body["seed"] = seed
    return body


def _usage(answer, log):
    u = (answer or {}).get("usage") or {}
    if u.get("type") == "usd" and u.get("usd") is not None:
        log(f"pixellab: this call used ${u['usd']}")
    elif u.get("type") == "generations" and u.get("generations") is not None:
        log(f"pixellab: this call used {u['generations']} generation(s)")


def draw_stock(description, style_text, refs_png, log=print, seed=None):
    """One style call: a batch of sprites in the references' style."""
    key = api_key(NAME, KEY_ENV)
    seed = seed if seed is not None else random.SystemRandom().randrange(2**31)
    answer = http_json("POST", f"{BASE}/v2/generate-with-style-v2", key,
                       style_body(description, style_text, refs_png, seed), service=NAME)
    job = str((answer or {}).get("background_job_id") or "")
    if not job:
        raise ProviderError("pixellab did not start a job")
    log("pixellab: drawing a batch (1-5 minutes)")

    def check():
        j = http_json("GET", f"{BASE}/v2/background-jobs/{quote(job, safe='')}", key,
                      service=NAME) or {}
        status = j.get("status")
        if status == "completed":
            return j, 100
        if status not in (None, "processing", "pending", "queued", "running"):
            raise ProviderError("pixellab could not draw that; change the brief and try again")
        return None, None

    try:
        done = poll(check, NAME, limit=600, log=log)
    except ProviderError as e:
        raise ProviderError(f"{e} (pixellab job {job})") from None
    _usage(done, log)
    images = [_decode(i) for i in ((done.get("last_response") or {}).get("images") or [])]
    if not images:
        raise ProviderError("pixellab drew nothing usable; try again")
    return images


def draw_detailed(description, negative=None, log=print, seed=None):
    """One pixflux call: one 128-pixel sprite."""
    key = api_key(NAME, KEY_ENV)
    answer = http_json("POST", f"{BASE}/v2/create-image-pixflux", key,
                       pixflux_body(description, negative, seed=seed), timeout=120, service=NAME)
    _usage(answer, log)
    return [_decode((answer or {}).get("image"))]
