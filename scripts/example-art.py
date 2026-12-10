#!/usr/bin/env python3
"""Writes the images of the example packs that draw their own art
(examples/<pack>/assets/).

Every image is made here from code: nothing is drawn by hand, recorded or
copied, and running this again writes the same bytes. Images are 8-bit RGBA
PNG, white on transparent, so a pack colours them with `tint`, `color` and
`blend = "add"` (API 2).

Usage: scripts/example-art.py
Then run `oss-pack pack examples/<pack>` to refresh [files] and the zip.
"""
import math
import sys
import os
import struct
import zlib


def png(path, w, h, pixels):
    """Writes `pixels` (rows of (r, g, b, a) tuples) as an RGBA PNG."""
    raw = b"".join(b"\x00" + bytes(c for px in row for c in px) for row in pixels)

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    data = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)


def white(a):
    return (255, 255, 255, max(0, min(255, round(a * 255))))


# A 5 by 7 pixel font: each glyph is 7 rows of 5 bits, the top row first.
# Lower case letters draw as capitals: a display face.
GLYPHS = {
    " ": "00000 00000 00000 00000 00000 00000 00000",
    "!": "00100 00100 00100 00100 00100 00000 00100",
    '"': "01010 01010 00000 00000 00000 00000 00000",
    "#": "01010 11111 01010 01010 01010 11111 01010",
    "%": "11001 11010 00010 00100 01000 01011 10011",
    "'": "00100 00100 00000 00000 00000 00000 00000",
    "(": "00010 00100 01000 01000 01000 00100 00010",
    ")": "01000 00100 00010 00010 00010 00100 01000",
    "*": "00000 10101 01110 11111 01110 10101 00000",
    "+": "00000 00100 00100 11111 00100 00100 00000",
    ",": "00000 00000 00000 00000 00110 00100 01000",
    "-": "00000 00000 00000 11111 00000 00000 00000",
    ".": "00000 00000 00000 00000 00000 00110 00110",
    "/": "00001 00010 00010 00100 01000 01000 10000",
    "0": "01110 10001 10011 10101 11001 10001 01110",
    "1": "00100 01100 00100 00100 00100 00100 01110",
    "2": "01110 10001 00001 00110 01000 10000 11111",
    "3": "11110 00001 00001 01110 00001 00001 11110",
    "4": "00010 00110 01010 10010 11111 00010 00010",
    "5": "11111 10000 11110 00001 00001 10001 01110",
    "6": "00110 01000 10000 11110 10001 10001 01110",
    "7": "11111 00001 00010 00100 01000 01000 01000",
    "8": "01110 10001 10001 01110 10001 10001 01110",
    "9": "01110 10001 10001 01111 00001 00010 01100",
    ":": "00000 00110 00110 00000 00110 00110 00000",
    ";": "00000 00110 00110 00000 00110 00100 01000",
    "<": "00010 00100 01000 10000 01000 00100 00010",
    "=": "00000 00000 11111 00000 11111 00000 00000",
    ">": "01000 00100 00010 00001 00010 00100 01000",
    "?": "01110 10001 00001 00010 00100 00000 00100",
    "@": "01110 10001 10111 10101 10110 10000 01110",
    "A": "01110 10001 10001 11111 10001 10001 10001",
    "B": "11110 10001 10001 11110 10001 10001 11110",
    "C": "01110 10001 10000 10000 10000 10001 01110",
    "D": "11100 10010 10001 10001 10001 10010 11100",
    "E": "11111 10000 10000 11110 10000 10000 11111",
    "F": "11111 10000 10000 11110 10000 10000 10000",
    "G": "01110 10001 10000 10111 10001 10001 01111",
    "H": "10001 10001 10001 11111 10001 10001 10001",
    "I": "01110 00100 00100 00100 00100 00100 01110",
    "J": "00111 00010 00010 00010 00010 10010 01100",
    "K": "10001 10010 10100 11000 10100 10010 10001",
    "L": "10000 10000 10000 10000 10000 10000 11111",
    "M": "10001 11011 10101 10101 10001 10001 10001",
    "N": "10001 11001 10101 10011 10001 10001 10001",
    "O": "01110 10001 10001 10001 10001 10001 01110",
    "P": "11110 10001 10001 11110 10000 10000 10000",
    "Q": "01110 10001 10001 10001 10101 10010 01101",
    "R": "11110 10001 10001 11110 10100 10010 10001",
    "S": "01111 10000 10000 01110 00001 00001 11110",
    "T": "11111 00100 00100 00100 00100 00100 00100",
    "U": "10001 10001 10001 10001 10001 10001 01110",
    "V": "10001 10001 10001 10001 10001 01010 00100",
    "W": "10001 10001 10001 10101 10101 10101 01010",
    "X": "10001 10001 01010 00100 01010 10001 10001",
    "Y": "10001 10001 01010 00100 00100 00100 00100",
    "Z": "11111 00001 00010 00100 01000 10000 11111",
    "[": "01110 01000 01000 01000 01000 01000 01110",
    "]": "01110 00010 00010 00010 00010 00010 01110",
    "_": "00000 00000 00000 00000 00000 00000 11111",
    "|": "00100 00100 00100 00100 00100 00100 00100",
}


def glyph(c):
    if c in GLYPHS:
        return GLYPHS[c]
    if c.upper() in GLYPHS:
        return GLYPHS[c.upper()]
    return GLYPHS["?"]


def grid_font(path, px, cell_w, cell_h):
    """A grid font (16 by 6 cells, characters 32 to 127): each 5 by 7 glyph
    at `px` image pixels a font pixel, in a cell_w by cell_h cell, with a
    faint edge one pixel out so it reads on any background."""
    w, h = 16 * cell_w, 6 * cell_h
    alpha = [[0.0] * w for _ in range(h)]
    for code in range(32, 128):
        bits = glyph(chr(code)).split()
        i = code - 32
        x0 = (i % 16) * cell_w + (cell_w - 5 * px) // 2
        y0 = (i // 16) * cell_h + (cell_h - 7 * px) // 2
        for gy, row in enumerate(bits):
            for gx, b in enumerate(row):
                if b != "1":
                    continue
                for dy in range(px):
                    for dx in range(px):
                        alpha[y0 + gy * px + dy][x0 + gx * px + dx] = 1.0
    # The edge: a quarter alpha around every lit pixel, inside its cell.
    edge = [r[:] for r in alpha]
    for y in range(h):
        for x in range(w):
            if alpha[y][x] > 0:
                continue
            near = any(
                0 <= y + dy < h and 0 <= x + dx < w and alpha[y + dy][x + dx] == 1.0
                and (x + dx) // cell_w == x // cell_w and (y + dy) // cell_h == y // cell_h
                for dy in (-1, 0, 1)
                for dx in (-1, 0, 1)
            )
            if near:
                edge[y][x] = 0.22
    png(path, w, h, [[white(a) for a in row] for row in edge])


def glow(path, size):
    """A soft round glow: bright in the middle, gone at the edge."""
    c = (size - 1) / 2
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            d = math.hypot(x - c, y - c) / (size / 2)
            row.append(white(max(0.0, 1 - d) ** 2.2))
        rows.append(row)
    png(path, size, size, rows)


def bar_glow(path, w, h):
    """A soft horizontal streak: a glow stretched wide, for banners."""
    cx, cy = (w - 1) / 2, (h - 1) / 2
    rows = []
    for y in range(h):
        row = []
        for x in range(w):
            dx, dy = (x - cx) / (w / 2), (y - cy) / (h / 2)
            row.append(white(max(0.0, 1 - math.hypot(dx, dy)) ** 1.6))
        rows.append(row)
    png(path, w, h, rows)


def ring(path, size, segments, thick):
    """A ring of `segments` dashes with soft edges, for an arc that spins."""
    c = (size - 1) / 2
    r = size / 2 - thick - 1
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            d = math.hypot(x - c, y - c)
            a = math.atan2(y - c, x - c) % (2 * math.pi)
            band = max(0.0, 1 - abs(d - r) / (thick / 2))
            seg = (a / (2 * math.pi) * segments) % 1
            dash = 1.0 if seg < 0.72 else 0.0
            row.append(white(min(1.0, band * 1.6) * dash))
        rows.append(row)
    png(path, size, size, rows)


def neon_hud(root):
    grid_font(os.path.join(root, "assets/fonts/display.png"), 2, 12, 16)
    glow(os.path.join(root, "assets/img/glow.png"), 64)
    glow(os.path.join(root, "assets/img/spark.png"), 12)
    bar_glow(os.path.join(root, "assets/img/streak.png"), 256, 64)
    ring(os.path.join(root, "assets/img/ring.png"), 96, 24, 5)


def flame(path, w, h):
    """A flame tongue: drawn to a point at the top, widest low down and
    round at the base, brightest in the middle. Tinted orange to yellow."""
    rows = []
    base = 0.72                               # where it is widest, top to bottom
    for y in range(h):
        row = []
        v = (y + 0.5) / h                     # 0 at the tip, 1 at the base
        if v < base:
            half = (v / base) ** 0.75
        else:
            half = math.sqrt(max(0.0, 1 - ((v - base) / (1 - base)) ** 2))
        half *= w / 2
        for x in range(w):
            d = abs(x + 0.5 - w / 2) / max(half, 0.01)
            a = max(0.0, 1 - d * d) * (0.55 + 0.45 * v)
            row.append(white(a))
        rows.append(row)
    png(path, w, h, rows)


def _lattice(ix, iy, seed):
    """A number in [0, 1) for a lattice point: integer hashing, the same on
    every machine."""
    h = (ix * 374761393 + iy * 668265263 + seed * 2147483647) & 0xFFFFFFFF
    h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFFFFFF
    return ((h ^ (h >> 16)) & 0xFFFF) / 65536


def _noise(x, y, period_y, seed):
    """Smooth value noise, repeating every `period_y` lattice cells in y, so
    a pattern scrolled up by one period comes back to where it began."""
    x0, y0 = math.floor(x), math.floor(y)
    fx, fy = x - x0, y - y0
    sx, sy = fx * fx * (3 - 2 * fx), fy * fy * (3 - 2 * fy)

    def at(i, j):
        return _lattice(x0 + i, (y0 + j) % period_y, seed)

    top = at(0, 0) + (at(1, 0) - at(0, 0)) * sx
    bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * sx
    return top + (bottom - top) * sy


# The fire's colour ramp, by heat: dark smoke, deep red, orange, yellow, a
# white-yellow core. Each entry is (heat, r, g, b).
FIRE = [(0.0, 40, 12, 8), (0.25, 150, 28, 8), (0.5, 240, 92, 16),
        (0.75, 255, 186, 52), (1.0, 255, 246, 210)]


def _fire(heat):
    for (h0, *c0), (h1, *c1) in zip(FIRE, FIRE[1:]):
        if heat <= h1:
            t = (heat - h0) / (h1 - h0)
            return tuple(round(a + (b - a) * t) for a, b in zip(c0, c1))
    return tuple(FIRE[-1][1:])


def flame_sheet(path, w, h, frames):
    """`frames` frames of one flame tongue, side by side, that loop: a
    tongue that sways and licks, its edge torn by turbulence that rises
    through it, hottest low in the middle and cooling to red and dark tips.
    Unlike the other images this one is coloured, by the ramp in FIRE; its
    base fades out, so it can stand behind a name's letters. Drawn with
    `blend = "add"`."""
    rows = [[(0, 0, 0, 0)] * (w * frames) for _ in range(h)]
    cells = 8                                 # turbulence cells up the frame
    for f in range(frames):
        th = 2 * math.pi * f / frames
        rise = cells * f / frames             # the turbulence rises one period a loop
        for y in range(h):
            v = 1 - (y + 0.5) / h             # 0 at the base, 1 at the top
            # The tongue's middle sways, more towards the tip.
            cx = w / 2 + (w * 0.16) * v ** 1.4 * math.sin(th + v * 4.2) \
                + (w * 0.06) * v * math.sin(2 * th + v * 9.0 + 1.3)
            # Its half width: round at the base, widest a fifth of the way up,
            # drawn to a point at the top.
            half = (w * 0.47) * min(1.0, (v / 0.2) ** 0.5) * (1 - v) ** 0.75
            ny = (y / h) * cells + rise
            for x in range(w):
                turb = sum(_noise(x / w * 3 * o + o * 7.1, ny * o, cells * o, 11 + o) / o
                           for o in (1, 2, 4)) / 1.75
                d = abs(x + 0.5 - cx) / max(half, 0.3)
                heat = 0.95 * (1 - d) + 0.8 * (turb - 0.5) - 0.5 * v
                heat *= min(1.0, v / 0.12) * (1 - v ** 3)   # fades in at the base, cools at the tip
                if heat <= 0:
                    continue
                heat = min(1.0, heat)
                r, g, b = _fire(heat)
                a = min(1.0, heat * 2.2) ** 0.8
                rows[y][f * w + x] = (r, g, b, round(a * 255))
    png(path, w * frames, h, rows)


def star(path, size, points):
    """A twinkle: `points` thin soft rays from a bright core."""
    c = (size - 1) / 2
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            dx, dy = x - c, y - c
            r = math.hypot(dx, dy) / (size / 2)
            a = math.atan2(dy, dx)
            ray = abs(math.cos(a * points / 2)) ** 24
            core = max(0.0, 1 - r * 4) ** 1.5
            row.append(white(min(1.0, core + ray * max(0.0, 1 - r) ** 1.4)))
        rows.append(row)
    png(path, size, size, rows)


def puff(path, size, seed):
    """A soft, uneven puff of smoke or mist: a glow whose edge wobbles."""
    c = (size - 1) / 2
    phases = [(seed * 1.7 + k * 2.3) % (2 * math.pi) for k in range(3)]
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            a = math.atan2(y - c, x - c)
            edge = 1 + 0.12 * sum(math.sin(a * (k + 2) + phases[k]) for k in range(3))
            d = math.hypot(x - c, y - c) / (size / 2 * edge)
            row.append(white(0.85 * max(0.0, 1 - d) ** 1.5))
        rows.append(row)
    png(path, size, size, rows)


def flake(path, size):
    """A six-armed frost crystal: arms with two pairs of side branches."""
    c = (size - 1) / 2
    r = size / 2 - 1
    segs = []
    for k in range(6):
        a = k * math.pi / 3
        ax, ay = math.cos(a), math.sin(a)
        segs.append((0, 0, ax * r, ay * r))
        for f, l in ((0.45, 0.32), (0.72, 0.22)):
            bx, by = ax * r * f, ay * r * f
            for s in (-1, 1):
                b = a + s * math.pi / 4
                segs.append((bx, by, bx + math.cos(b) * r * l, by + math.sin(b) * r * l))

    def dist(px, py, x1, y1, x2, y2):
        vx, vy = x2 - x1, y2 - y1
        t = max(0.0, min(1.0, ((px - x1) * vx + (py - y1) * vy) / (vx * vx + vy * vy)))
        return math.hypot(px - x1 - t * vx, py - y1 - t * vy)

    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            d = min(dist(x - c, y - c, *s) for s in segs)
            row.append(white(max(0.0, 1 - d / 1.3)))
        rows.append(row)
    png(path, size, size, rows)


def arcs(path, w, h, frames, seed):
    """`frames` jagged bolts, one above another, each running from the left
    edge to the right with a soft glow round a bright core: frames of an
    electric arc to flick between."""
    rows = [[0.0] * w for _ in range(h * frames)]
    rnd = seed
    for f in range(frames):
        # A bolt is a run of points, x left to right, y jittered about the middle.
        pts = []
        n = 9
        for i in range(n + 1):
            rnd = (rnd * 1103515245 + 12345) % 2**31
            j = (rnd / 2**31 - 0.5) * (h * 0.5) if 0 < i < n else 0.0
            pts.append((i * (w - 1) / n, (h - 1) / 2 + j))
        for y in range(h):
            for x in range(w):
                d = min(
                    _seg(x, y, *pts[i], *pts[i + 1]) for i in range(n)
                )
                a = max(0.0, 1 - d / 1.1) + 0.45 * max(0.0, 1 - d / 3.5) ** 2
                rows[f * h + y][x] = min(1.0, a)
    png(path, w, h * frames, [[white(a) for a in row] for row in rows])


def _seg(px, py, x1, y1, x2, y2):
    vx, vy = x2 - x1, y2 - y1
    t = max(0.0, min(1.0, ((px - x1) * vx + (py - y1) * vy) / (vx * vx + vy * vy)))
    return math.hypot(px - x1 - t * vx, py - y1 - t * vy)


def name_fx(root):
    img = os.path.join(root, "assets/img")
    glow(os.path.join(img, "glow.png"), 64)
    glow(os.path.join(img, "spark.png"), 8)
    bar_glow(os.path.join(img, "halo.png"), 128, 32)
    flame_sheet(os.path.join(img, "flames.png"), 24, 48, 8)
    star(os.path.join(img, "star.png"), 24, 4)
    puff(os.path.join(img, "puff.png"), 32, 1)
    flake(os.path.join(img, "flake.png"), 32)
    arcs(os.path.join(img, "arc.png"), 96, 16, 4, 7)


def reticle(path, size):
    """A gunsight: a thin ring with four ticks pointing in, and a dot."""
    c = (size - 1) / 2
    r = size / 2 - 3
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            dx, dy = x - c, y - c
            d = math.hypot(dx, dy)
            a = max(0.0, 1 - abs(d - r) / 1.4)
            # Ticks: on the axes, from the ring a quarter of the way in.
            if (abs(dx) < 1.2 or abs(dy) < 1.2) and r * 0.62 < d < r:
                a = max(a, 1 - min(abs(dx), abs(dy)) / 1.2)
            a = max(a, max(0.0, 1 - d / 2.2))
            row.append(white(a))
        rows.append(row)
    png(path, size, size, rows)


def chevron(path, size):
    """An arrowhead pointing up, for markers at the screen's edge."""
    c = (size - 1) / 2
    segs = [(c, 2, 2, size - 4), (c, 2, size - 3, size - 4),
            (2, size - 4, c, size * 0.62), (size - 3, size - 4, c, size * 0.62)]
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            d = min(_seg(x, y, *s) for s in segs)
            inside = _in_tri(x, y, (c, 2), (2, size - 4), (c, size * 0.62)) or _in_tri(
                x, y, (c, 2), (size - 3, size - 4), (c, size * 0.62))
            row.append(white(max(0.55 if inside else 0.0, 1 - d / 1.3)))
        rows.append(row)
    png(path, size, size, rows)


def _in_tri(px, py, a, b, c):
    def side(p, q, r):
        return (p[0] - r[0]) * (q[1] - r[1]) - (q[0] - r[0]) * (p[1] - r[1])
    d1, d2, d3 = side((px, py), a, b), side((px, py), b, c), side((px, py), c, a)
    neg = d1 < 0 or d2 < 0 or d3 < 0
    pos = d1 > 0 or d2 > 0 or d3 > 0
    return not (neg and pos)


def pennant(path, w, h):
    """A flag on a pole: a pole at the left and a cloth with a wave in it."""
    rows = []
    for y in range(h):
        row = []
        for x in range(w):
            a = 0.0
            if 1 <= x <= 2:
                a = 1.0
            elif x > 2:
                wave = math.sin(x / w * math.pi * 1.5) * h * 0.06
                top, bottom = 1 + wave, h * 0.58 + wave - (x / w) * h * 0.12
                if top <= y <= bottom:
                    a = 0.9 - 0.25 * (x / w)
            row.append(white(a))
        rows.append(row)
    png(path, w, h, rows)


def orb(path, size):
    """A ball: a bright rim, a softer body and a highlight up and left."""
    c = (size - 1) / 2
    r = size / 2 - 1
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            d = math.hypot(x - c, y - c)
            body = 0.55 if d <= r else 0.0
            rim = max(0.0, 1 - abs(d - r + 0.8) / 1.2)
            hi = max(0.0, 1 - math.hypot(x - c + r * 0.35, y - c + r * 0.35) / (r * 0.35))
            row.append(white(min(1.0, max(body, rim) + hi * 0.45)))
        rows.append(row)
    png(path, size, size, rows)


def thin_ring(path, size, thick):
    """An even ring with soft edges: a shock wave to grow and fade."""
    c = (size - 1) / 2
    r = size / 2 - thick - 1
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            d = math.hypot(x - c, y - c)
            row.append(white(max(0.0, 1 - abs(d - r) / thick) ** 1.5))
        rows.append(row)
    png(path, size, size, rows)


def bubble(path, size):
    """A shield bubble: a bright rim, a faint hexagon mesh that is strongest
    near the rim, and a clear middle."""
    c = (size - 1) / 2
    r = size / 2 - 2
    cell = size / 9
    rows = []
    for y in range(size):
        row = []
        for x in range(size):
            dx, dy = x - c, y - c
            d = math.hypot(dx, dy)
            if d > r + 1.5:
                row.append(white(0))
                continue
            rim = max(0.0, 1 - abs(d - r) / 2.0)
            # Distance to the nearest edge of a hexagon grid.
            q = (dx * math.sqrt(3) / 3 - dy / 3) / cell
            s_ = dy * 2 / 3 / cell
            cx_, cz = q, s_
            cy_ = -cx_ - cz
            rx, ry, rz = round(cx_), round(cy_), round(cz)
            ddx, ddy, ddz = abs(rx - cx_), abs(ry - cy_), abs(rz - cz)
            if ddx > ddy and ddx > ddz:
                rx = -ry - rz
            elif ddy > ddz:
                ry = -rx - rz
            else:
                rz = -rx - ry
            edge = max(abs(rx - cx_), abs(ry - cy_), abs(rz - cz))
            mesh = max(0.0, (edge - 0.42) / 0.08) if edge > 0.42 else 0.0
            depth = (d / r) ** 3
            fill = 0.10 * (d / r) ** 2
            row.append(white(min(1.0, rim + mesh * 0.5 * depth + fill)))
        rows.append(row)
    png(path, size, size, rows)


def bar(path, w, h):
    """A rounded bar, brighter along its top: a meter's fill, tinted."""
    rows = []
    for y in range(h):
        row = []
        for x in range(w):
            edge = min(x + 0.5, w - x - 0.5, y + 0.5, h - y - 0.5)
            a = min(1.0, edge / 1.5) * (1.0 - 0.45 * y / h)
            row.append(white(a))
        rows.append(row)
    png(path, w, h, rows)


def control_deck(root):
    grid_font(os.path.join(root, "assets/fonts/display.png"), 2, 12, 16)
    img = os.path.join(root, "assets/img")
    reticle(os.path.join(img, "reticle.png"), 96)
    chevron(os.path.join(img, "arrow.png"), 24)
    glow(os.path.join(img, "glow.png"), 64)
    bar(os.path.join(img, "bar.png"), 64, 12)


def arena_board(root):
    grid_font(os.path.join(root, "assets/fonts/display.png"), 2, 12, 16)
    img = os.path.join(root, "assets/img")
    glow(os.path.join(img, "glow.png"), 64)
    bar(os.path.join(img, "bar.png"), 64, 12)
    chevron(os.path.join(img, "arrow.png"), 24)
    pennant(os.path.join(img, "flag.png"), 20, 24)
    orb(os.path.join(img, "ball.png"), 20)
    bar_glow(os.path.join(img, "streak.png"), 256, 64)


def fireworks(root):
    grid_font(os.path.join(root, "assets/fonts/display.png"), 2, 12, 16)
    img = os.path.join(root, "assets/img")
    glow(os.path.join(img, "glow.png"), 64)
    glow(os.path.join(img, "spark.png"), 12)
    star(os.path.join(img, "star.png"), 24, 4)
    thin_ring(os.path.join(img, "shock.png"), 128, 3)
    bubble(os.path.join(img, "bubble.png"), 128)
    puff(os.path.join(img, "puff.png"), 24, 3)


def soundtrack(root):
    grid_font(os.path.join(root, "assets/fonts/display.png"), 2, 12, 16)
    img = os.path.join(root, "assets/img")
    bar(os.path.join(img, "bar.png"), 12, 64)


def round_hud(root):
    grid_font(os.path.join(root, "assets/fonts/display.png"), 2, 12, 16)
    img = os.path.join(root, "assets/img")
    bar(os.path.join(img, "bar.png"), 64, 12)
    bar_glow(os.path.join(img, "streak.png"), 256, 64)


def time_trial(root):
    img = os.path.join(root, "assets/img")
    thin_ring(os.path.join(img, "gate.png"), 128, 3)
    chevron(os.path.join(img, "ghost.png"), 32)


PACKS = {"neon-hud": neon_hud, "name-fx": name_fx, "control-deck": control_deck,
         "arena-board": arena_board, "fireworks": fireworks, "soundtrack": soundtrack,
         "round-hud": round_hud, "time-trial": time_trial}


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    only = sys.argv[1:]
    for name, make in PACKS.items():
        if only and name not in only:
            continue
        make(os.path.join(here, "..", "examples", name))
        print("wrote", name)


if __name__ == "__main__":
    main()
