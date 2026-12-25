#!/usr/bin/env python3
"""Generate Compact HUD's one image: its own energy-bar frame,
examples/compact-hud/assets/img/hlthbar.png, which replaces the stock
`hlthbar` sheet (232 x 28: two frames of 116 x 28) while the pack runs.

The frame is drawn from a few shapes, in code: no image-generation model is
used and nothing is copied. The script was written with an AI coding
assistant for the project's maintainer and contributed with the pack, under
the repository's licence (GPL-2.0-or-later).

Usage: python3 scripts/example-compact-hud.py
Needs only the standard library, and writes the same bytes on every run.
Then run `oss-pack pack examples/compact-hud -o examples/compact-hud.zip` to
refresh [files] and the zip.
"""
from pathlib import Path
import struct
import zlib

OUT = Path(__file__).resolve().parents[1] / "examples" / "compact-hud" / "assets" / "img" / "hlthbar.png"
W, H = 232, 28
FRAME_W = 116

EDGE = (96, 214, 230, 255)    # the outline: a cold cyan
DIM = (40, 92, 104, 255)      # the inner line and the ticks
PLATE = (10, 18, 24, 170)     # the plate behind the caps, half see-through


def png(pixels):
    """Pixels, rows of RGBA tuples, as the bytes of a PNG file."""
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    raw = b"".join(b"\x00" + bytes(c for px in row for c in px) for row in pixels)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def frame(pixels, x0):
    """One 116 x 28 frame at column x0: two end caps joined by a thin
    outline above and below the band the bar is drawn in, which is left
    clear so the bar shows through."""
    def put(x, y, c):
        if 0 <= x - x0 < FRAME_W and 0 <= y < H:
            pixels[y][x] = c

    top, bottom = 9, 21          # the clear band: rows 10 to 20, the track and the bar
    cap = 7                      # each end cap's width
    for x in range(x0, x0 + FRAME_W):
        put(x, top, EDGE)
        put(x, bottom, EDGE)
        put(x, top - 1, DIM)
        put(x, bottom + 1, DIM)
    for side in (x0, x0 + FRAME_W - cap):
        for y in range(top - 3, bottom + 4):
            for x in range(side, side + cap):
                put(x, y, PLATE)
        for y in range(top - 3, bottom + 4):
            put(side, y, EDGE)
            put(side + cap - 1, y, EDGE)
        for x in range(side, side + cap):
            put(x, top - 3, EDGE)
            put(x, bottom + 3, EDGE)
    # Ticks at a quarter, a half and three quarters, over the outline.
    for f in (1, 2, 3):
        x = x0 + f * FRAME_W // 4
        for y in (top - 2, top - 1, bottom + 1, bottom + 2):
            put(x, y, EDGE if f == 2 else DIM)


def main():
    clear = (0, 0, 0, 0)
    pixels = [[clear] * W for _ in range(H)]
    for x0 in (0, FRAME_W):
        frame(pixels, x0)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(png(pixels))
    print(f"wrote {OUT.relative_to(OUT.parents[4])}")


if __name__ == "__main__":
    main()
