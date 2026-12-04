#!/usr/bin/env python3
"""Writes the ship sheet of the Big Ship example pack
(examples/big-ship/assets/big-ship.png).

The hull is drawn here from a few polygons: nothing is copied from any
other ship set, and running this again writes the same bytes. The sheet is
the layout spec page `ship-visual` asks for: 40 frames in 10 columns and 4
rows, frame 0 pointing up and the frames turning clockwise, 9 degrees
apart. Each frame is 56 by 56 pixels, twice the 28-pixel radius the test
zone gives the ship.

Usage: scripts/example-ship.py
Then run `oss-pack pack examples/big-ship` to refresh [files] and the zip.
"""
import math
import os
import struct
import zlib

FRAME = 56
COLUMNS, ROWS = 10, 4
SAMPLES = 4  # per pixel side, for smooth edges

# The hull in frame units, nose up (negative y), centred on (0, 0): a wide
# arrowhead body, two swept wings, and a cockpit. Each is (points, RGB).
BODY = ([(0, -25), (9, -6), (8, 14), (0, 9), (-8, 14), (-9, -6)], (70, 150, 210))
WINGS = (
    [(8, -2), (24, 16), (22, 21), (7, 13)],
    [(-8, -2), (-24, 16), (-22, 21), (-7, 13)],
)
WING_RGB = (40, 95, 160)
COCKPIT = ([(0, -14), (4, -5), (0, -1), (-4, -5)], (235, 225, 120))
ENGINES = ([(3, 9), (6, 16), (0, 13), (-6, 16), (-3, 9)], (240, 120, 50))


def inside(poly, x, y):
    """Even-odd point-in-polygon test."""
    hit = False
    j = len(poly) - 1
    for i, (xi, yi) in enumerate(poly):
        xj, yj = poly[j]
        if (yi > y) != (yj > y) and x < (xj - xi) * (y - yi) / (yj - yi) + xi:
            hit = not hit
        j = i
    return hit


def shapes():
    out = [(w, WING_RGB) for w in WINGS]
    out += [BODY, ENGINES, COCKPIT]
    return out


def frame_pixels(n):
    """RGBA rows of frame n (rotated n * 9 degrees clockwise)."""
    a = math.radians(n * 9)
    cos, sin = math.cos(a), math.sin(a)
    layers = shapes()
    rows = []
    for py in range(FRAME):
        row = []
        for px in range(FRAME):
            acc = [0.0, 0.0, 0.0]
            cover = 0
            for sy in range(SAMPLES):
                for sx in range(SAMPLES):
                    x = px + (sx + 0.5) / SAMPLES - FRAME / 2
                    y = py + (sy + 0.5) / SAMPLES - FRAME / 2
                    # Rotate the sample back into the hull's own frame.
                    hx = x * cos + y * sin
                    hy = -x * sin + y * cos
                    rgb = None
                    for poly, colour in layers:
                        if inside(poly, hx, hy):
                            rgb = colour
                    if rgb:
                        cover += 1
                        for k in range(3):
                            acc[k] += rgb[k]
            if cover:
                row += [round(acc[k] / cover) for k in range(3)]
                row.append(round(255 * cover / SAMPLES**2))
            else:
                row += [0, 0, 0, 0]
        rows.append(row)
    return rows


def png(width, height, rgba_rows):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    raw = b"".join(b"\x00" + bytes(r) for r in rgba_rows)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def main():
    width, height = FRAME * COLUMNS, FRAME * ROWS
    sheet = [[0] * (width * 4) for _ in range(height)]
    for n in range(COLUMNS * ROWS):
        fx, fy = (n % COLUMNS) * FRAME, (n // COLUMNS) * FRAME
        for y, row in enumerate(frame_pixels(n)):
            sheet[fy + y][fx * 4 : (fx + FRAME) * 4] = row
    root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
    out = os.path.join(root, "examples", "big-ship", "assets", "big-ship.png")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "wb") as f:
        f.write(png(width, height, sheet))
    print(f"wrote {out} ({width}x{height})")


if __name__ == "__main__":
    main()
