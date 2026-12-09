"""Pack art: one prompt in, one finished PNG out, for a UI pack's chrome.

    python packart.py --prompt "a dark teal glass panel frame" --size 784x446 \\
        --transparent --pad 6 --out assets/frame.png \\
        --ledger art-ledger.json --provenance ART.md            # a dry run
    ... the same with --paid                                     # pays

It asks OpenAI's Images API (POST /v1/images/generations) for one image, then
makes it what a pack needs: the exact pixel size, an optional transparent
margin for 9-slice frames, clean alpha, an optional palette limit, and the
smallest PNG this tool can write. It reports whether the image looks to
contain text.

Rules it keeps:

- Nothing is sent without `--paid`. Without it the tool prints the request it
  would send and the estimated cost, and stops.
- The key comes from the OPENAI_API_KEY environment variable or the file
  named by `--key-file`, read when the request is made. It is never printed,
  logged, written to a file or put in an error message.
- Every paid call goes in the pack's ledger (`--ledger`, required with
  `--paid`) before it is sent, at its estimated cost, and is updated with
  the cost of the tokens the API reports using. A call whose estimate would
  take the ledger past `--budget` (default 5.00 USD) is refused.
- Only https to api.openai.com.

Plain Python and numpy.
"""
import argparse
import base64
import contextlib
import datetime
import http.client
import json
import math
import os
import stat
import struct
import sys
import tempfile
import urllib.error
import urllib.request
import uuid
import zlib

try:
    import fcntl
except ImportError:  # Windows
    fcntl = None
    import msvcrt

import numpy as np

API_BASE = "https://api.openai.com"
# Tests only: lets API_BASE be a fake server on this machine. Never set by
# the tool itself.
ALLOW_LOCAL_FOR_TESTS = False
USER_AGENT = "open-subspace-pack-art/1"
TIMEOUT = 300
# The most bytes an answer may have (one base64 PNG is a few MB).
MAX_RESPONSE = 64 * 1024 * 1024

# USD per million tokens, from https://developers.openai.com/api/docs/pricing
# (Images, standard), read 2026-12-08. Check it before relying on a figure.
PRICES_READ = "2026-12-08"
RATES = {
    "gpt-image-2.6-sunburst": {"text_in": 5.00, "image_in": 8.00, "image_out": 30.00},
    "gpt-image-2.6-flare": {"text_in": 5.00, "image_in": 8.00, "image_out": 30.00},
    "gpt-image-2.5-sunburst": {"text_in": 5.00, "image_in": 8.00, "image_out": 30.00},
    "gpt-image-2.5-flare": {"text_in": 5.00, "image_in": 8.00, "image_out": 30.00},
    "gpt-image-2": {"text_in": 5.00, "image_in": 8.00, "image_out": 30.00},
}
DEFAULT_MODEL = "gpt-image-2.5-sunburst"
# Only the qualities with published per-image figures to bound a call by:
# the API's xhigh and max have none, so the tool does not offer them.
QUALITIES = ("low", "medium", "high")

# Image output tokens for a 1024 x 1024 image, by quality. OpenAI publishes
# per-image costs only for earlier models (gpt-image-2: low $0.006, medium
# $0.053, high $0.211 at 1024 x 1024, which is 200, 1767 and 7033 tokens at
# $30 a million); these round them up. The estimate is then doubled, and
# counts a text token per byte of the prompt: it only has to stop a call
# that could overrun the budget. The ledger keeps the reported cost.
OUT_TOKENS_1024 = {"low": 250, "medium": 2000, "high": 7500}
ESTIMATE_MARGIN = 2.0

# The sizes every GPT image model takes. The tool asks for the one nearest
# the wanted shape and resizes.
API_SIZES = ((1024, 1024), (1536, 1024), (1024, 1536))

LUMA = np.array([0.299, 0.587, 0.114])

NO_TEXT = (
    " The image contains no text, letters, numbers, symbols, logos, signatures "
    "or watermarks."
)


class Refused(Exception):
    """A call the tool will not make, with the reason for the person."""


# ---- PNG --------------------------------------------------------------------


def read_png(data):
    """PNG bytes (8-bit grey, RGB, palette, grey+alpha or RGBA, not
    interlaced) -> uint8 (H, W, 4)."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG")
    pos, idat, ihdr, plte, trns = 8, b"", None, None, None
    while pos < len(data):
        (n,) = struct.unpack(">I", data[pos : pos + 4])
        kind = data[pos + 4 : pos + 8]
        body = data[pos + 8 : pos + 8 + n]
        if kind == b"IHDR":
            ihdr = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat += body
        elif kind == b"PLTE":
            plte = body
        elif kind == b"tRNS":
            trns = body
        pos += 12 + n
    if ihdr is None:
        raise ValueError("PNG without a header")
    w, h, depth, ctype, _, _, interlace = ihdr
    if depth != 8 or ctype not in (0, 2, 3, 4, 6) or interlace:
        raise ValueError("only 8-bit, non-interlaced PNGs")
    ch = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[ctype]
    stride = w * ch
    raw = np.frombuffer(zlib.decompress(idat), dtype=np.uint8).reshape(h, 1 + stride)
    out = np.zeros((h, stride), dtype=np.uint8)
    prev = np.zeros(stride, dtype=np.int32)
    for y in range(h):
        f, line = raw[y, 0], raw[y, 1:].astype(np.int32)
        if f == 0:
            cur = line
        elif f == 2:
            cur = (line + prev) & 255
        else:
            cur = _unfilter_row(f, line, prev, ch)
        out[y] = cur
        prev = cur.astype(np.int32)
    img = out.reshape(h, w, ch)
    if ctype == 3:
        if plte is None:
            raise ValueError("palette PNG without a palette")
        pal = np.zeros((256, 4), np.uint8)
        pal[..., 3] = 255
        colours = np.frombuffer(plte, np.uint8)[:768].reshape(-1, 3)
        pal[: len(colours), :3] = colours
        if trns:
            pal[: len(trns), 3] = np.frombuffer(trns, np.uint8)[:256]
        return pal[img[..., 0]]
    if ctype in (0, 4):
        grey = np.repeat(img[..., :1], 3, axis=-1)
        alpha = img[..., 1:2] if ctype == 4 else np.full((h, w, 1), 255, np.uint8)
        return np.concatenate([grey, alpha], axis=-1)
    if ch == 3:
        return np.concatenate([img, np.full((h, w, 1), 255, np.uint8)], axis=-1)
    return img.copy()


def _unfilter_row(f, line, prev, ch):
    """Sub (1) as a running sum per channel; average (3) and Paeth (4), which
    depend on the byte just decoded, one byte at a time in plain Python."""
    if f == 1:
        w = len(line) // ch
        return (np.cumsum(line.reshape(w, ch), axis=0) & 255).reshape(-1)
    cur = line.tolist()
    up = prev.tolist()
    n = len(cur)
    if f == 3:
        for x in range(n):
            a = cur[x - ch] if x >= ch else 0
            cur[x] = (cur[x] + ((a + up[x]) >> 1)) & 255
    elif f == 4:
        for x in range(n):
            if x >= ch:
                a, c = cur[x - ch], up[x - ch]
            else:
                a = c = 0
            b = up[x]
            pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
            cur[x] = (cur[x] + (a if pa <= pb and pa <= pc else (b if pb <= pc else c))) & 255
    else:
        raise ValueError(f"unknown PNG filter {f}")
    return np.array(cur, dtype=np.int32)


def _filtered(rows, ch):
    """Each row with the PNG filter that leaves the smallest sum of
    absolute values (the usual heuristic), as bytes for IDAT."""
    rows = rows.astype(np.int32)
    prev = np.zeros_like(rows[0])
    out = []
    for row in rows:
        left = np.concatenate([np.zeros(ch, np.int32), row[:-ch]])
        upleft = np.concatenate([np.zeros(ch, np.int32), prev[:-ch]])
        pa, pb, pc = np.abs(prev - upleft), np.abs(left - upleft), np.abs(left + prev - 2 * upleft)
        paeth = np.where((pa <= pb) & (pa <= pc), left, np.where(pb <= pc, prev, upleft))
        options = [
            row,
            row - left,
            row - prev,
            row - (left + prev) // 2,
            row - paeth,
        ]
        options = [o & 255 for o in options]
        cost = [np.minimum(o, 256 - o).sum() for o in options]
        best = int(np.argmin(cost))
        out.append(bytes([best]) + options[best].astype(np.uint8).tobytes())
        prev = row
    return b"".join(out)


def png_bytes(rgba):
    """uint8 (H, W, 4) -> the smallest PNG this tool writes for it: a
    palette when it has at most 256 colours, RGB when it is opaque, RGBA
    otherwise; filters chosen per row, zlib at level 9."""
    rgba = np.ascontiguousarray(rgba, dtype=np.uint8)
    h, w, _ = rgba.shape

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    flat = rgba.reshape(-1, 4)
    colours, index = np.unique(flat.view(np.uint32).reshape(-1), return_inverse=True)
    candidates = []
    if len(colours) <= 256:
        pal = colours.view(np.uint8).reshape(-1, 4)
        idx = index.reshape(h, w).astype(np.uint8)
        extra = chunk(b"PLTE", pal[:, :3].tobytes())
        if (pal[:, 3] < 255).any():
            last = int(np.nonzero(pal[:, 3] < 255)[0].max()) + 1
            extra += chunk(b"tRNS", pal[:last, 3].tobytes())
        candidates.append((3, idx.reshape(h, w), 1, extra))
    if (rgba[..., 3] == 255).all():
        candidates.append((2, rgba[..., :3].reshape(h, w * 3), 3, b""))
    candidates.append((6, rgba.reshape(h, w * 4), 4, b""))
    best = None
    for ctype, rows, ch, extra in candidates:
        if ctype == 3:
            raw = b"".join(b"\x00" + r.tobytes() for r in rows)
            data = min(
                zlib.compress(raw, 9), zlib.compress(_filtered(rows, 1), 9), key=len
            )
        else:
            data = zlib.compress(_filtered(rows, ch), 9)
        png = (
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, ctype, 0, 0, 0))
            + extra
            + chunk(b"IDAT", data)
            + chunk(b"IEND", b"")
        )
        if best is None or len(png) < len(best):
            best = png
    return best


# ---- post-processing --------------------------------------------------------


def _weights(src, dst):
    """(dst, src) matrix that box-filters a row of `src` samples into `dst`."""
    m = np.zeros((dst, src))
    scale = src / dst
    for i in range(dst):
        a, b = i * scale, (i + 1) * scale
        for j in range(int(a), min(src, int(np.ceil(b)))):
            m[i, j] = min(b, j + 1) - max(a, j)
        m[i] /= m[i].sum()
    return m


def _bilinear(src, dst):
    """(dst, src) linear interpolation matrix, for enlarging."""
    m = np.zeros((dst, src))
    for i in range(dst):
        x = (i + 0.5) * src / dst - 0.5
        x = min(max(x, 0.0), src - 1.0)
        j = int(np.floor(x))
        t = x - j
        m[i, j] += 1 - t
        if t > 0:
            m[i, j + 1] += t
    return m


def resize(rgba, w, h):
    """uint8 (H, W, 4) -> (h, w, 4), in premultiplied alpha so edges keep
    their colour: an area average when shrinking, linear when enlarging."""
    src = rgba.astype(np.float64) / 255.0
    src[..., :3] *= src[..., 3:4]
    sh, sw = src.shape[:2]
    my = _weights(sh, h) if h <= sh else _bilinear(sh, h)
    mx = _weights(sw, w) if w <= sw else _bilinear(sw, w)
    out = np.einsum("ij,jkc->ikc", my, src)
    out = np.einsum("ij,kjc->kic", mx, out)
    a = out[..., 3:4]
    out[..., :3] = np.where(a > 1e-6, out[..., :3] / np.maximum(a, 1e-6), 0.0)
    return np.clip(np.round(out * 255.0), 0, 255).astype(np.uint8)


def cover(rgba, w, h):
    """Scale `rgba` to cover w x h, keeping its shape, and crop the middle."""
    sh, sw = rgba.shape[:2]
    scale = max(w / sw, h / sh)
    cw, ch = max(w, round(sw * scale)), max(h, round(sh * scale))
    big = resize(rgba, cw, ch)
    x, y = (cw - w) // 2, (ch - h) // 2
    return big[y : y + h, x : x + w]


def api_size(w, h):
    """The API size nearest the wanted shape."""
    want = np.log(w / h)
    return min(API_SIZES, key=lambda s: abs(np.log(s[0] / s[1]) - want))


def pad(rgba, n):
    """The art shrunk into a transparent margin of n pixels on every side,
    so a 9-slice frame's edges stay inside the image."""
    if n <= 0:
        return rgba
    h, w = rgba.shape[:2]
    if 2 * n >= min(w, h):
        raise Refused(f"--pad {n} leaves nothing of a {w}x{h} image")
    out = np.zeros_like(rgba)
    out[n : h - n, n : w - n] = resize(rgba, w - 2 * n, h - 2 * n)
    return out


def clean_alpha(rgba, mode):
    """`keep`: as it is. `clean`: alpha under 8 is 0 and over 247 is 255,
    and fully transparent pixels are black. `hard`: alpha is 0 or 255."""
    if mode == "keep":
        return rgba
    out = rgba.copy()
    a = out[..., 3]
    if mode == "hard":
        a[:] = np.where(a >= 128, 255, 0)
    else:
        a[a < 8] = 0
        a[a > 247] = 255
    out[a == 0] = 0
    return out


def limit_palette(rgba, colours, iterations=16):
    """At most `colours` colours for the visible pixels (k-means on RGB,
    seeded the same way every time); transparent pixels stay transparent."""
    out = rgba.copy()
    seen = out[..., 3] > 0
    px = out[seen][:, :3].astype(np.float64)
    if len(px) == 0:
        return out
    distinct = np.unique(px, axis=0)
    if len(distinct) <= colours:
        return out
    order = np.argsort((px * LUMA).sum(-1))
    centres = px[order[np.linspace(0, len(px) - 1, colours).astype(int)]]
    for _ in range(iterations):
        d = ((px[:, None, :] - centres[None, :, :]) ** 2).sum(-1)
        label = d.argmin(1)
        for k in range(colours):
            members = px[label == k]
            if len(members):
                centres[k] = members.mean(0)
    d = ((px[:, None, :] - centres[None, :, :]) ** 2).sum(-1)
    rgb = np.clip(np.round(centres[d.argmin(1)]), 0, 255).astype(np.uint8)
    visible = out[seen]
    visible[:, :3] = rgb
    out[seen] = visible
    return out


def text_rows(rgba, max_side=512):
    """Rows of glyph-like marks: at least four small, separate marks of
    about one height, side by side on one line and about evenly spaced,
    the way letters sit. Returns a list of (y, height, count). A heuristic,
    not OCR: it can miss text and can flag a row of rivets, so a person
    still looks at every image."""
    h, w = rgba.shape[:2]
    scale = min(1.0, max_side / max(w, h))
    if scale < 1.0:
        rgba = resize(rgba, max(1, round(w * scale)), max(1, round(h * scale)))
        h, w = rgba.shape[:2]
    a = rgba[..., 3].astype(np.float64) / 255.0
    lum = (rgba[..., :3].astype(np.float64) * LUMA).sum(-1) / 255.0
    lum = lum * a
    # Marks: pixels that stand out from their neighbourhood (a 7x7 mean).
    k = 3
    padded = np.pad(lum, k, mode="edge")
    acc = np.zeros_like(lum)
    for dy in range(-k, k + 1):
        for dx in range(-k, k + 1):
            acc += padded[k + dy : k + dy + h, k + dx : k + dx + w]
    local = acc / (2 * k + 1) ** 2
    mask = np.abs(lum - local) > 0.18
    boxes = _components(mask)
    marks = [
        b
        for b in boxes
        if 4 <= b[3] - b[1] <= 48 and 1 <= b[2] - b[0] <= 1.5 * (b[3] - b[1]) and b[4] >= 3
    ]
    marks.sort(key=lambda b: ((b[1] + b[3]) / 2, b[0]))
    rows, used = [], set()
    for i, m in enumerate(marks):
        if i in used:
            continue
        mh, cy = m[3] - m[1], (m[1] + m[3]) / 2
        line = [
            j
            for j, n in enumerate(marks)
            if j not in used
            and abs((n[1] + n[3]) / 2 - cy) <= 0.25 * mh
            and abs((n[3] - n[1]) - mh) <= 0.35 * mh
        ]
        line.sort(key=lambda j: marks[j][0])
        run = [line[0]] if line else []
        for j in line[1:]:
            gap = marks[j][0] - marks[run[-1]][2]
            if 0 <= gap <= 0.9 * mh:
                run.append(j)
            else:
                if len(run) >= 4:
                    break
                run = [j]
        if len(run) >= 4:
            used.update(run)
            rows.append((int(cy / scale), int(mh / scale), len(run)))
    return rows


def _components(mask):
    """Bounding boxes (x0, y0, x1, y1, pixels) of 4-connected regions."""
    h, w = mask.shape
    seen = np.zeros_like(mask, dtype=bool)
    boxes = []
    ys, xs = np.nonzero(mask)
    for y0, x0 in zip(ys, xs):
        if seen[y0, x0]:
            continue
        stack = [(y0, x0)]
        seen[y0, x0] = True
        bx0 = bx1 = x0
        by0 = by1 = y0
        n = 0
        while stack:
            y, x = stack.pop()
            n += 1
            bx0, bx1, by0, by1 = min(bx0, x), max(bx1, x), min(by0, y), max(by1, y)
            for ny, nx in ((y - 1, x), (y + 1, x), (y, x - 1), (y, x + 1)):
                if 0 <= ny < h and 0 <= nx < w and mask[ny, nx] and not seen[ny, nx]:
                    seen[ny, nx] = True
                    stack.append((ny, nx))
            if n > 4000:
                break
        boxes.append((int(bx0), int(by0), int(bx1) + 1, int(by1) + 1, n))
    return boxes


# ---- cost, ledger and provenance --------------------------------------------


def estimate(model, quality, size, prompt):
    """A cost in USD no actual call should exceed (see OUT_TOKENS_1024)."""
    rates = RATES[model]
    w, h = size
    out_tokens = OUT_TOKENS_1024[quality] * (w * h) / (1024 * 1024)
    text_tokens = len(prompt.encode("utf-8")) + 50
    usd = (out_tokens * rates["image_out"] + text_tokens * rates["text_in"]) / 1e6
    return round(usd * ESTIMATE_MARGIN, 4)


def cost_of(model, usage):
    """USD for the tokens the API reports using, or None when the usage does
    not say how many tokens went in and came out."""
    if not isinstance(usage, dict):
        return None
    counts = (usage.get("input_tokens"), usage.get("output_tokens"))
    if not all(isinstance(n, int) and not isinstance(n, bool) and n >= 0 for n in counts):
        return None
    rates = RATES[model]
    inp = usage.get("input_tokens_details") or {}
    out = usage.get("output_tokens_details") or {}
    text_in = inp.get("text_tokens", usage.get("input_tokens", 0) - inp.get("image_tokens", 0))
    image_in = inp.get("image_tokens", 0)
    image_out = out.get("image_tokens", usage.get("output_tokens", 0) - out.get("text_tokens", 0))
    text_out = out.get("text_tokens", 0)
    usd = (
        text_in * rates["text_in"]
        + image_in * rates["image_in"]
        + (image_out + text_out) * rates["image_out"]
    ) / 1e6
    if usd < 0:
        return None
    return round(usd, 4)


@contextlib.contextmanager
def locked(path):
    """Holds the ledger's lock file (`<ledger>.lock`) while a run reads,
    checks and writes the ledger, so two runs never drop each other's calls."""
    with open(path + ".lock", "a+b") as lock:
        if fcntl:
            fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
        else:
            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_LOCK, 1)
        try:
            yield
        finally:
            if fcntl:
                fcntl.flock(lock.fileno(), fcntl.LOCK_UN)
            else:
                lock.seek(0)
                msvcrt.locking(lock.fileno(), msvcrt.LK_UNLCK, 1)


def load_ledger(path):
    if not os.path.exists(path):
        return {"calls": []}
    try:
        with open(path, encoding="utf-8") as f:
            ledger = json.load(f)
    except (ValueError, UnicodeDecodeError):
        raise Refused(f"{path} is not valid JSON: fix it or move it aside") from None
    if not isinstance(ledger, dict) or not isinstance(ledger.get("calls"), list):
        raise Refused(f"{path} is not a pack-art ledger")
    return ledger


def spent(ledger):
    """What the ledger's calls cost: the reported cost where there is one,
    the estimate for a call that never reported (it may still have cost)."""
    total = 0.0
    for c in ledger["calls"]:
        cost = c.get("cost_usd") if isinstance(c, dict) else None
        if not isinstance(cost, (int, float)) or not math.isfinite(cost):
            cost = c.get("estimate_usd", 0.0) if isinstance(c, dict) else 0.0
        if not isinstance(cost, (int, float)) or not math.isfinite(cost):
            raise Refused("the ledger has a call without a cost: fix it before paying again")
        total += cost
    return round(total, 4)


def save_ledger(path, ledger):
    ledger["spent_usd"] = spent(ledger)
    folder = os.path.dirname(os.path.abspath(path))
    os.makedirs(folder, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=folder, prefix=os.path.basename(path) + ".", suffix=".tmp")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(ledger, f, indent=2, ensure_ascii=False)
            f.write("\n")
        os.replace(tmp, path)
    except BaseException:
        with contextlib.suppress(OSError):
            os.remove(tmp)
        raise


def provenance_line(out, model, quality, api, size, prompt, when):
    return (
        f"- `{os.path.basename(out)}`: {model}, quality {quality}, generated "
        f"{when} at {api[0]}x{api[1]} and finished at {size[0]}x{size[1]} by "
        f"tools/pack-art. Prompt: {json.dumps(prompt, ensure_ascii=False)}\n"
    )


# ---- the API ------------------------------------------------------------------


def read_key(key_file, warn=None):
    """The key, from --key-file or OPENAI_API_KEY. Never shown: a key with
    spaces or control characters in it is refused without repeating it."""
    if key_file:
        try:
            with open(key_file, encoding="utf-8") as f:
                key = f.read().strip()
            mode = os.stat(key_file).st_mode
        except (OSError, UnicodeDecodeError) as e:
            raise Refused(f"could not read --key-file: {getattr(e, 'strerror', None) or 'not text'}") from None
        if not key:
            raise Refused("--key-file is empty")
        if os.name == "posix" and mode & (stat.S_IRWXG | stat.S_IRWXO) and warn:
            warn("Warning: the key file can be read by other users; chmod 600 it.")
        where = "the --key-file"
    else:
        key = os.environ.get("OPENAI_API_KEY", "").strip()
        if not key:
            raise Refused("no key: set OPENAI_API_KEY or pass --key-file")
        where = "OPENAI_API_KEY"
    if any(c.isspace() or not 33 <= ord(c) <= 126 for c in key):
        raise Refused(f"the key in {where} has spaces or control characters in it")
    return key


def _scrub(text, key):
    if not key:
        return text
    for form in (key, repr(key)[1:-1], ascii(key)[1:-1]):
        text = text.replace(form, "[key]")
    return text


def _check_base():
    base = API_BASE.rstrip("/")
    if base == "https://api.openai.com":
        return base
    if ALLOW_LOCAL_FOR_TESTS and base.startswith("http://127.0.0.1:"):
        return base
    raise Refused(f"refusing to send to {base}: only https://api.openai.com")


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Never follows a redirect: the key would go with it."""

    def redirect_request(self, *args, **kwargs):
        return None


_OPENER = urllib.request.build_opener(_NoRedirect)


def generate(body, key):
    """POST the request; returns the answer's bytes (at most MAX_RESPONSE)."""
    base = _check_base()
    req = urllib.request.Request(
        base + "/v1/images/generations",
        data=json.dumps(body).encode(),
        method="POST",
        headers={
            "Authorization": "Bearer " + key,
            "Content-Type": "application/json",
            "User-Agent": USER_AGENT,
        },
    )
    try:
        with _OPENER.open(req, timeout=TIMEOUT) as r:
            data = r.read(MAX_RESPONSE + 1)
            # read(n) hands back what arrived when the server closes early:
            # an answer shorter than its Content-Length was cut off.
            if len(data) <= MAX_RESPONSE and r.length:
                raise http.client.IncompleteRead(data, r.length)
    except urllib.error.HTTPError as e:
        detail = ""
        if 300 <= e.code < 400:
            detail = ": a redirect, not followed"
        else:
            try:
                err = json.loads(e.read(65536)).get("error") or {}
                detail = f": {err.get('code') or err.get('type') or ''} {err.get('message') or ''}"
            except Exception:
                pass
        e.close()
        raise Refused(_scrub(f"the API answered {e.code}{detail}".strip(), key)) from None
    except ValueError:
        # http.client's text for a bad header holds the header itself.
        raise Refused("the request could not be made (a malformed header)") from None
    except (urllib.error.URLError, OSError, http.client.HTTPException) as e:
        # IncompleteRead and other http.client errors are not OSErrors;
        # RemoteDisconnected is both. The call may still have been paid for.
        reason = getattr(e, "reason", None) or type(e).__name__
        raise Refused(
            _scrub(f"the request failed: {reason}; the call is counted at its estimate in the ledger", key)
        ) from None
    if len(data) > MAX_RESPONSE:
        raise Refused("the API's answer was too large")
    return data


def image_and_usage(data):
    """The answer's PNG bytes (or None) and its usage (or {})."""
    try:
        answer = json.loads(data)
    except ValueError:
        return None, {}
    if not isinstance(answer, dict):
        return None, {}
    usage = answer.get("usage") if isinstance(answer.get("usage"), dict) else {}
    try:
        png = base64.b64decode(answer["data"][0]["b64_json"], validate=True)
    except (KeyError, IndexError, TypeError, ValueError):
        png = None
    return png, usage


# ---- the command --------------------------------------------------------------


def parse_size(text):
    try:
        w, h = (int(v) for v in text.lower().split("x"))
    except ValueError:
        raise argparse.ArgumentTypeError("a size is WIDTHxHEIGHT, e.g. 784x446") from None
    if not (1 <= w <= 4096 and 1 <= h <= 4096):
        raise argparse.ArgumentTypeError("each side must be 1 to 4096 pixels")
    return w, h


def parser():
    p = argparse.ArgumentParser(
        prog="packart.py",
        description="Generate one piece of pack UI art with OpenAI's Images API.",
    )
    src = p.add_mutually_exclusive_group(required=True)
    src.add_argument("--prompt", help="what to draw")
    src.add_argument("--prompt-file", help="a file holding the prompt")
    p.add_argument("--out", required=True, help="the PNG to write (never overwritten)")
    p.add_argument("--size", type=parse_size, required=True, help="the finished size, WxH")
    p.add_argument("--transparent", action="store_true", help="a transparent background")
    p.add_argument("--pad", type=int, default=0, help="a transparent margin, in pixels")
    p.add_argument("--alpha", choices=("keep", "clean", "hard"), default="clean")
    p.add_argument("--colours", type=int, default=0, help="at most this many colours")
    p.add_argument("--model", default=DEFAULT_MODEL, choices=sorted(RATES))
    p.add_argument("--quality", default="high", choices=QUALITIES)
    p.add_argument("--allow-text", action="store_true", help="the art may contain text")
    p.add_argument("--ledger", help="the pack's spend ledger (JSON); required with --paid")
    p.add_argument("--budget", type=float, default=5.00, help="USD the ledger may reach")
    p.add_argument("--provenance", help="a Markdown file to add a line to per image")
    p.add_argument("--key-file", help="a file holding the API key (else OPENAI_API_KEY)")
    p.add_argument("--paid", action="store_true", help="send the request: this costs money")
    return p


def main(argv=None, out=sys.stdout, err=sys.stderr):
    args = parser().parse_args(argv)
    try:
        return _run(args, out, err)
    except Refused as e:
        print(f"pack-art: {e}", file=err)
        return 2


def raw_path(out):
    """Where the API's own image is kept, beside the finished one."""
    stem, _ = os.path.splitext(out)
    return stem + ".raw.png"


def response_path(out):
    """Where the API's answer is kept when it holds no image."""
    return os.path.splitext(raw_path(out))[0] + ".response.json"


def reported_cost(model, usage, png):
    """What the usage says the call cost, or None to count it at the
    estimate: when the usage is incomplete, or says 0 tokens went in or came
    out of a call that made an image, which can't be true."""
    reported = cost_of(model, usage)
    if reported is not None and png is not None:
        if usage.get("input_tokens") == 0 or usage.get("output_tokens") == 0:
            return None
    return reported


def _run(args, out, err):
    if args.prompt_file:
        with open(args.prompt_file, encoding="utf-8") as f:
            prompt = f.read().strip()
    else:
        prompt = args.prompt.strip()
    if not prompt:
        raise Refused("the prompt is empty")
    for path in (args.out, raw_path(args.out), response_path(args.out)):
        if os.path.exists(path):
            raise Refused(f"{path} exists: the tool never overwrites")
    if args.colours and not 2 <= args.colours <= 256:
        raise Refused("--colours is 2 to 256")
    if args.pad < 0 or 2 * args.pad >= min(args.size):
        raise Refused(f"--pad {args.pad} leaves nothing of a {args.size[0]}x{args.size[1]} image")
    if not math.isfinite(args.budget) or args.budget < 0:
        raise Refused("--budget must be a number of USD, 0 or more")
    sent_prompt = prompt if args.allow_text else prompt + NO_TEXT
    api = api_size(*args.size)
    body = {
        "model": args.model,
        "prompt": sent_prompt,
        "size": f"{api[0]}x{api[1]}",
        "quality": args.quality,
        "background": "transparent" if args.transparent else "opaque",
        "output_format": "png",
        "n": 1,
    }
    cost = estimate(args.model, args.quality, api, sent_prompt)

    if not args.paid:
        print("Dry run: nothing sent. With --paid this request goes to the Images API:", file=out)
        print(json.dumps(body, indent=2, ensure_ascii=False), file=out)
        print(f"Estimated cost: at most ${cost:.4f} (prices read {PRICES_READ}).", file=out)
        if args.ledger:
            total = spent(load_ledger(args.ledger))
            left = args.budget - total
            print(f"Ledger: ${total:.4f} spent, ${max(left, 0):.4f} of ${args.budget:.2f} left.", file=out)
        return 0

    if os.environ.get("CI"):
        raise Refused("refusing to pay in CI (the CI variable is set)")
    if not args.ledger:
        raise Refused("--paid needs --ledger: every paid call is recorded")
    key = read_key(args.key_file, warn=lambda line: print(line, file=err))
    when = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
    ledger_dir = os.path.dirname(os.path.abspath(args.ledger))
    entry = {
        "id": uuid.uuid4().hex,
        "time": when.isoformat(),
        "model": args.model,
        "size": f"{args.size[0]}x{args.size[1]}",
        "api_size": body["size"],
        "quality": args.quality,
        "background": body["background"],
        "estimate_usd": cost,
        "cost_usd": None,
        "prompt": prompt,
        "out": os.path.relpath(os.path.abspath(args.out), ledger_dir).replace(os.sep, "/"),
    }
    # Check and record under the lock: a run beside this one sees this call.
    with locked(args.ledger):
        ledger = load_ledger(args.ledger)
        left = round(args.budget - spent(ledger), 4)
        if cost > left:
            raise Refused(
                f"refused: this call could cost up to ${cost:.4f} and the pack has "
                f"${max(left, 0):.4f} of its ${args.budget:.2f} budget left"
            )
        ledger["calls"].append(entry)
        save_ledger(args.ledger, ledger)
    print(f"Sending to the Images API (estimated at most ${cost:.4f})...", file=out)
    data = generate(body, key)
    png, usage = image_and_usage(data)

    # The money is spent: keep what came back before anything can fail.
    raw = raw_path(args.out)
    os.makedirs(os.path.dirname(os.path.abspath(raw)), exist_ok=True)
    if png is None:
        raw = response_path(args.out)
        with open(raw, "xb") as f:
            f.write(data)
    else:
        with open(raw, "xb") as f:
            f.write(png)
    reported = reported_cost(args.model, usage, png)
    paid = reported if reported is not None else cost
    with locked(args.ledger):
        missing = not os.path.exists(args.ledger)
        ledger = load_ledger(args.ledger)
        mine = next(
            (e for e in ledger["calls"] if isinstance(e, dict) and e.get("id") == entry["id"]), None
        )
        if mine is None:
            # The ledger went away (or lost this call) while it was in
            # flight: record it again, so its cost is never dropped.
            mine = entry
            ledger["calls"].append(mine)
            print(
                f"Warning: {args.ledger} was {'missing' if missing else 'without this call'} "
                "when the call came back; the call is recorded in it again.",
                file=err,
            )
        mine["cost_usd"] = paid
        mine["cost_from"] = "usage" if reported is not None else "estimate"
        mine["usage"] = usage
        mine["raw"] = os.path.relpath(os.path.abspath(raw), ledger_dir).replace(os.sep, "/")
        save_ledger(args.ledger, ledger)
        total = spent(ledger)
    if png is None:
        raise Refused(f"the API's answer had no image; it is kept in {raw}")
    try:
        img = read_png(png)
    except (ValueError, zlib.error, struct.error, TypeError):
        raise Refused(f"the API's image could not be read; it is kept in {raw}") from None

    img = cover(img, *args.size)
    img = pad(img, args.pad)
    if args.transparent or args.alpha != "keep":
        img = clean_alpha(img, args.alpha)
    if args.colours:
        img = limit_palette(img, args.colours)
    finished = png_bytes(img)
    with open(args.out, "xb") as f:
        f.write(finished)

    if args.provenance:
        with open(args.provenance, "a", encoding="utf-8") as f:
            f.write(provenance_line(args.out, args.model, args.quality, api, args.size, prompt, when.date().isoformat()))
    print(
        f"Wrote {args.out} ({args.size[0]}x{args.size[1]}, {len(finished)} bytes) and the "
        f"API's original as {raw}. Cost ${paid:.4f}"
        f"{'' if reported is not None else ' (the estimate: the usage was incomplete)'}; "
        f"the pack has spent ${total:.4f} of ${args.budget:.2f}.",
        file=out,
    )
    if not args.allow_text:
        rows = text_rows(img)
        if rows:
            where = ", ".join(f"y={y} ({n} marks)" for y, _, n in rows[:5])
            print(f"Warning: this may contain text, in rows at {where}. Look at it before using it.", file=out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
