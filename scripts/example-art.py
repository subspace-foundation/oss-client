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
    flame(os.path.join(img, "flame.png"), 16, 32)
    star(os.path.join(img, "star.png"), 24, 4)
    puff(os.path.join(img, "puff.png"), 32, 1)
    flake(os.path.join(img, "flake.png"), 32)
    arcs(os.path.join(img, "arc.png"), 96, 16, 4, 7)


PACKS = {"neon-hud": neon_hud, "name-fx": name_fx}


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    for name, make in PACKS.items():
        make(os.path.join(here, "..", "examples", name))
        print("wrote", name)


if __name__ == "__main__":
    main()
