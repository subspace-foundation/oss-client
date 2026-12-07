"""2D sprites: turning one nose-up sprite into the 40 frames, telling sprites
apart, and contact sheets to pick from. numpy only.

A 2D sprite is turned rather than rendered, so its lighting turns with it.
That is the look of the pixel-art style; the 3D kit keeps lights fixed.
"""
import math
import random
import struct

import numpy as np

import shipsheet as ss

# --- stock ships as style references ----------------------------------------------


def read_bmp(data):
    """A Windows BMP (8-bit palette or 24/32-bit, uncompressed) -> uint8 RGBA.
    Enough for the stock ships.bm2 and similar sheets."""
    if data[:2] != b"BM":
        raise ValueError("not a BMP")
    offset = struct.unpack_from("<I", data, 10)[0]
    hsize, w, h, _, bpp, comp = struct.unpack_from("<IiiHHI", data, 14)
    if comp not in (0, 3) or bpp not in (8, 24, 32):
        raise ValueError(f"unsupported BMP ({bpp}-bit, compression {comp})")
    top_down = h < 0
    h = abs(h)
    stride = (w * bpp // 8 + 3) & ~3
    rows = np.frombuffer(data, np.uint8, stride * h, offset).reshape(h, stride)
    if bpp == 8:
        ncol = struct.unpack_from("<I", data, 46)[0] or 256
        pal = np.frombuffer(data, np.uint8, ncol * 4, 14 + hsize).reshape(ncol, 4)[:, 2::-1]
        rgb = pal[rows[:, :w]]
    else:
        n = bpp // 8
        rgb = rows[:, : w * n].reshape(h, w, n)[..., 2::-1]
    if not top_down:
        rgb = rgb[::-1]
    out = np.zeros((h, w, 4), np.uint8)
    out[..., :3] = rgb
    out[..., 3] = 255
    return out


def key_black(rgba):
    """Pure black becomes see-through (the classic sheets' convention)."""
    out = rgba.copy()
    out[..., 3] = np.where(out[..., :3].max(axis=-1) == 0, 0, out[..., 3])
    return out


def stock_noses(sheet_rgba, frame=36):
    """The nose-up frame of every ship in a stock ships sheet (each ship is
    40 frames, 10 per row)."""
    rows_per_ship = ss.ROWS
    count = sheet_rgba.shape[0] // (frame * rows_per_ship)
    return [key_black(sheet_rgba[k * frame * rows_per_ship:][:frame, :frame]) for k in range(count)]


def pick_refs(noses, rng, count=None):
    """One or two stock ships at random, as PNG bytes for the style call.
    Showing all of them makes the service copy their shapes."""
    count = count or rng.choice((1, 1, 2))
    chosen = rng.sample(range(len(noses)), min(count, len(noses)))
    return [(ss.png_bytes(noses[k]), noses[k].shape[1], noses[k].shape[0]) for k in chosen]


# --- cleaning a sprite ------------------------------------------------------------


def solid_mask(rgba):
    """Which pixels are part of the ship. An image with no transparency at
    all is taken to be on black."""
    a = rgba[..., 3]
    if a.min() == 255:
        return rgba[..., :3].max(axis=-1) > 0
    return a >= 128


def shapes(mask):
    """Sizes of the 8-connected solid areas, largest first."""
    h, w = mask.shape
    left = mask.copy()
    sizes = []
    for y0, x0 in zip(*np.nonzero(mask)):
        if not left[y0, x0]:
            continue
        left[y0, x0] = False
        stack, n = [(y0, x0)], 0
        while stack:
            y, x = stack.pop()
            n += 1
            for yy in (y - 1, y, y + 1):
                for xx in (x - 1, x, x + 1):
                    if 0 <= yy < h and 0 <= xx < w and left[yy, xx]:
                        left[yy, xx] = False
                        stack.append((yy, xx))
        sizes.append(n)
    return sorted(sizes, reverse=True)


def clean(rgba):
    """The sprite cropped to its ship, with crisp alpha. Raises ValueError
    when there is no ship, or several ships of similar size (a grid of
    sprites); small detached bits such as engine glows are fine."""
    rgba = np.asarray(rgba, np.uint8)
    mask = solid_mask(rgba)
    if not mask.any():
        raise ValueError("the image is empty")
    if mask.all():
        raise ValueError("the ship needs a transparent (or black) background")
    sizes = shapes(mask)
    if len(sizes) > 1 and sizes[1] >= 24 and sizes[1] * 4 >= sizes[0]:
        raise ValueError("the image holds several ships; use one ship per image")
    ys, xs = np.nonzero(mask)
    out = rgba[ys.min(): ys.max() + 1, xs.min(): xs.max() + 1].copy()
    m = mask[ys.min(): ys.max() + 1, xs.min(): xs.max() + 1]
    out[..., 3] = np.where(m, 255, 0)
    out[~m, :3] = 0
    return out


# --- turning ----------------------------------------------------------------------


def turn_frames(sprite, frame=36, supersample=8, margin=1.0, turn=0.0):
    """40 frames of `frame` pixels: the sprite (nose up) turned 9 degrees
    clockwise per frame, plus `turn` degrees. One scale and one pivot for every
    frame, chosen so the whole ship stays inside the frame at every angle, so
    it never changes size or wobbles as it turns. Each frame is sampled
    `supersample` times bigger and averaged down (shipsheet.downscale)."""
    sprite = clean(sprite)
    h, w = sprite.shape[:2]
    cy, cx = h / 2, w / 2
    ys, xs = np.nonzero(sprite[..., 3])
    # Farthest pixel corner from the centre: the radius the ship sweeps.
    radius = float(np.sqrt((np.abs(xs + 0.5 - cx) + 0.5) ** 2
                           + (np.abs(ys + 0.5 - cy) + 0.5) ** 2).max())
    big = frame * supersample
    scale = (big / 2 - margin * supersample) / max(radius, 1e-6)  # big pixels per sprite pixel
    grid = (np.arange(big) + 0.5 - big / 2) / scale
    dy, dx = np.meshgrid(grid, grid, indexing="ij")
    src = sprite.astype(np.float64) / 255
    frames = []
    for n in range(ss.FRAMES):
        t = math.radians(ss.frame_degrees(n) + turn)
        c, s = math.cos(t), math.sin(t)
        # Output offset (dx, dy) came from sprite offset R(-t)(dx, dy); y points down.
        sx = dx * c + dy * s + cx
        sy = -dx * s + dy * c + cy
        ix, iy = np.floor(sx).astype(int), np.floor(sy).astype(int)
        inside = (ix >= 0) & (ix < w) & (iy >= 0) & (iy < h)
        img = np.zeros((big, big, 4))
        img[inside] = src[iy[inside], ix[inside]]
        frames.append(ss.downscale(img, supersample))
    return frames


# --- telling sprites apart --------------------------------------------------------

GRID = 12


def features(sprite):
    """A small signature: colour and silhouette on a 12x12 grid, the
    silhouette counting double (a repaint of one shape reads as the same ship)."""
    s = clean(sprite).astype(np.float64) / 255
    h, w = s.shape[:2]
    side = max(h, w)
    sq = np.zeros((side, side, 4))
    sq[(side - h) // 2:][:h, (side - w) // 2:][:, :w] = s
    reps = math.ceil(side / GRID)
    big = np.repeat(np.repeat(sq, reps, 0), reps, 1)[: reps * GRID, : reps * GRID]
    small = big.reshape(GRID, reps, GRID, reps, 4).mean(axis=(1, 3))
    a = small[..., 3:4]
    return np.concatenate([small[..., :3] * a, 2 * a], axis=-1).ravel()


def distance(a, b):
    """How different two signatures are (0 = the same)."""
    return float(np.abs(a - b).mean())


def spread(sprites, count, rng=None):
    """Up to `count` sprites, each as unlike the ones already chosen as
    possible. Sprites that are not one clean ship are skipped."""
    rng = rng or random.Random()
    pool = []
    for s in sprites:
        try:
            pool.append((s, features(s)))
        except ValueError:
            continue
    chosen = []
    while pool and len(chosen) < count:
        if not chosen:
            i = rng.randrange(len(pool))
        else:
            i = max(range(len(pool)),
                    key=lambda k: min(distance(pool[k][1], f) for _, f in chosen))
        chosen.append(pool.pop(i))
    return [s for s, _ in chosen]


# --- contact sheet ----------------------------------------------------------------

# 3x5 digits for the candidate numbers.
DIGITS = {
    "0": "111101101101111", "1": "010110010010111", "2": "111001111100111",
    "3": "111001111001111", "4": "101101111001001", "5": "111100111001111",
    "6": "111100111101111", "7": "111001001001001", "8": "111101111101111",
    "9": "111101111001111",
}


def _number(img, x, y, text, dot):
    for k, ch in enumerate(text):
        bits = DIGITS[ch]
        for i, b in enumerate(bits):
            if b == "1":
                yy, xx = y + (i // 3) * dot, x + k * 4 * dot + (i % 3) * dot
                img[yy: yy + dot, xx: xx + dot] = (255, 255, 255, 255)


def contact_sheet(sprites, cell=96, columns=4, background=(12, 14, 24)):
    """The sprites side by side on a dark background, each scaled up with
    whole pixels to fit a `cell`-pixel square and numbered from 1."""
    n = len(sprites)
    columns = max(1, min(columns, n))
    rows = math.ceil(n / columns)
    pad = 6
    img = np.zeros((rows * (cell + pad) + pad, columns * (cell + pad) + pad, 4), np.uint8)
    img[..., :3] = background
    img[..., 3] = 255
    for i, s in enumerate(sprites):
        s = np.asarray(s, np.uint8)
        k = max(1, (cell - 4) // max(s.shape[:2]))
        big = np.repeat(np.repeat(s, k, 0), k, 1)
        h, w = big.shape[:2]
        x0 = pad + (i % columns) * (cell + pad) + (cell - w) // 2
        y0 = pad + (i // columns) * (cell + pad) + (cell - h) // 2
        region = img[y0: y0 + h, x0: x0 + w]
        a = big[..., 3:4].astype(np.float64) / 255
        region[..., :3] = np.round(big[..., :3] * a + region[..., :3] * (1 - a)).astype(np.uint8)
        _number(img, pad + (i % columns) * (cell + pad) + 3,
                pad + (i // columns) * (cell + pad) + 3, str(i + 1), 2)
    return img
