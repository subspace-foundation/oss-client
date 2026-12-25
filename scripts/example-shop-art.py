#!/usr/bin/env python3
"""Generate the original exchange UI textures, equipment plates and audio:
every image and sound of the Orbital Exchange pack (examples/shop/assets/,
its icons/, and examples/shop/sounds/).

Everything is drawn procedurally (gradients, polygons, synthesized tones):
no image-generation model is used and nothing is copied. The script was
written with an AI coding assistant for the project's maintainer and
contributed with the pack, under the repository's licence
(GPL-2.0-or-later).

Usage: python scripts/example-shop-art.py
Needs Pillow; written for and checked with Pillow 13.0.0
(`python -m pip install pillow==13.0.0`). With it, the sounds are
byte-identical to the committed ones and every pixel of every image
matches; the PNG files' compressed bytes differ by zlib build. Then run
`oss-pack pack examples/shop` to refresh [files] and the zip.
"""
from pathlib import Path
from PIL import Image, ImageDraw
import math
import random
import struct
import wave

ROOT = Path(__file__).resolve().parents[1] / "examples" / "shop"
COLORS = [
    (114, 192, 179), (122, 234, 186), (161, 232, 146), (246, 175, 95),
    (109, 194, 253), (118, 191, 228), (125, 228, 221), (249, 174, 109),
    (230, 144, 119), (192, 156, 239), (237, 190, 113), (139, 204, 237),
    (247, 208, 114), (171, 140, 239),
]


def plate(name, w, h, top, bottom, edge, frame=False):
    rng = random.Random(name)
    im = Image.new("RGBA", (w, h))
    for y in range(h):
        for x in range(w):
            t = y / h
            glow = 9 * math.exp(-((x / w - .82) ** 2 + (t - .08) ** 2) * 8)
            noise = rng.choice((-2, -1, 0, 0, 1, 2)) + (2 if y % 4 == 0 else 0)
            im.putpixel((x, y), tuple(int(a * (1 - t) + b * t + glow + noise)
                                      for a, b in zip(top, bottom)) + (255,))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((0, 0, w - 1, h - 1), radius=min(9, h // 4), outline=edge)
    d.line((9, 1, w - 12, 1), fill=(*edge, 125))
    if frame:
        d.line((22, 108, w - 23, 108), fill=(56, 86, 78))
        d.line((22, 409, w - 23, 409), fill=(56, 86, 78))
        for x in range(494, 704, 7):
            d.line((x, 55, x + 39, 16), fill=(30, 56, 53))
        for x in (6, w - 9):
            for y in (8, h - 10):
                d.rectangle((x, y, x + 2, y + 2), fill=(111, 151, 134))
    im.save(ROOT / "assets" / (name + ".png"))


def shade(color, f):
    return tuple(min(255, int(c * f)) for c in color)


def equipment(kind, color):
    k = 3
    im = Image.new("RGBA", (128 * k, 128 * k))
    d = ImageDraw.Draw(im)

    def xy(x, y, z):
        return ((64 + (x - y) * .88) * k, (69 + (x + y) * .39 - z) * k)

    def polygon(points, fill, edge=None):
        d.polygon([xy(*p) for p in points], fill=fill, outline=edge, width=k)

    def box(x, y, z, w, depth, height, c):
        xx, yy, zz = x + w, y + depth, z + height
        a, b, c1, e = (x, y, zz), (xx, y, zz), (xx, yy, zz), (x, yy, zz)
        polygon([b, c1, (xx, yy, z), (xx, y, z)], shade(c, .39), shade(c, .55))
        polygon([c1, e, (x, yy, z), (xx, yy, z)], shade(c, .59), shade(c, .75))
        polygon([a, b, c1, e], c, shade(c, 1.23))

    def tube(x, y, radius, height, c, bore=False):
        n = 16
        def ring(r, z):
            return [(x + r * math.cos(j * math.tau / n),
                     y + r * math.sin(j * math.tau / n), z) for j in range(n)]
        lo, hi = ring(radius, 5), ring(radius, 5 + height)
        for a in range(0, n // 2):
            b = a + 1
            polygon([lo[a], lo[b], hi[b], hi[a]], shade(c, .46 + .32 * math.sin(a * math.pi / 8)))
        polygon(hi, c, shade(c, 1.25))
        if bore:
            polygon(ring(radius * .68, 5 + height + .1), shade(c, .22))
            polygon(ring(radius * .36, 5 + height + .2), shade(c, 1.15))

    for radius, opacity in ((55, 13), (42, 22), (29, 24)):
        d.ellipse(tuple(int(a * k) for a in (64 - radius, 84 - radius * .46, 64 + radius, 84 + radius * .46)),
                  outline=(*color, opacity), width=k)
    box(-26, -26, -7, 52, 52, 9, (61, 81, 87))
    box(-23, -23, 2, 46, 46, 4, (30, 50, 54))
    for ex, ey in ((-22, -22), (17, -22), (17, 17), (-22, 17)):
        box(ex, ey, 6, 4, 4, 2, color)
    if kind in (1, 2, 7, 8, 10):
        positions = [(-12, -10), (12, -10), (-12, 12), (12, 12)] if kind in (1, 8) else [(-10, -8), (11, 9)]
        for x, y in positions:
            tube(x, y, 8 if kind != 10 else 10, 19 + kind % 3 * 6, color, True)
    elif kind in (3, 4, 6, 9, 13):
        tube(0, 0, 20, 10, shade(color, .61), True)
        tube(0, 0, 16 if kind == 6 else 12, 21 + kind % 3 * 7, color, True)
        if kind in (3, 13):
            polygon([(-5, -4, 35), (3, -4, 51), (8, 6, 34), (0, 8, 27)], shade(color, 1.36))
    else:
        for i in range(4):
            z = 5 + i * 5
            width = (38 - 4 * i) if kind == 5 else 32
            box(-width / 2, -17, z, width, 34, 3, shade(color, .45 + i * .17))
        box(-7, -8, 25, 14, 16, 5, shade(color, 1.18))
    return im.resize((128, 128), Image.Resampling.LANCZOS)


def hull(i):
    k = 3
    im = Image.new("RGBA", (112 * k, 112 * k))
    d = ImageDraw.Draw(im)
    color = COLORS[i + 1]
    for r in (105, 86):
        d.ellipse(tuple(int(a * k) for a in ((112-r)/2, (112-r)/2, (112+r)/2, (112+r)/2)),
                  outline=(*color, 47), width=k)
    wing, nose, tail, sweep = [
        (41, 12, 88, 61), (29, 5, 99, 70), (45, 26, 85, 54), (39, 14, 97, 77),
        (42, 18, 87, 44), (30, 14, 95, 57), (47, 22, 92, 68), (48, 17, 84, 78),
    ][i]

    def part(points, fill, edge=None):
        d.polygon([(int(x*k), int(y*k)) for x, y in points], fill=fill, outline=edge, width=k)

    for side in (-1, 1):
        def symmetric(points):
            return [(56 + side*x, y) for x, y in points]
        part(symmetric([(0, nose), (13, 39), (wing, sweep), (wing-7, sweep+13),
                        (17, tail), (7, tail-8), (0, tail)]),
             shade(color, .49 if side == 1 else .7), shade(color, .87))
        part(symmetric([(7, 43), (wing-5, sweep+2), (18, tail-9), (10, 70)]), shade(color, .34))
        part(symmetric([(13, tail-11), (17, tail-10), (14, tail+4), (11, tail+2)]), color)
    part([(56, nose), (62, 41), (61, 62), (56, tail), (49, 61), (50, 41)],
         shade(color, .95), shade(color, 1.15))
    part([(56, 36), (60, 51), (56, 59), (52, 51)], (18, 39, 52), shade(color, 1.18))
    return im.resize((112, 112), Image.Resampling.LANCZOS)


def atlas(name, count, size, draw):
    out = Image.new("RGBA", (count * size, size))
    for i in range(count):
        out.paste(draw(i), (i * size, 0))
    out.save(ROOT / "assets" / (name + ".png"))


def audio(name, notes):
    rate = 22050
    frames = []
    for start, duration, hz in notes:
        end = round((start + duration) * rate)
        frames.extend([0.] * max(0, end - len(frames)))
        for index in range(round(start * rate), end):
            t = index / rate - start
            envelope = min(1, t / .007) * max(0, 1 - t / duration) ** 2
            angle = math.tau * hz * t
            frames[index] += envelope * (math.sin(angle) + .24 * math.sin(angle * 2.01)) * .28
    with wave.open(str(ROOT / "sounds" / (name + ".wav")), "wb") as out:
        out.setparams((1, 2, rate, 0, "NONE", "not compressed"))
        out.writeframes(b"".join(struct.pack("<h", int(max(-1, min(1, x)) * 32767)) for x in frames))


plate("frame", 784, 446, (25, 42, 41), (9, 18, 23), (72, 113, 97), True)
plate("button", 248, 68, (27, 44, 46), (16, 28, 33), (48, 77, 74))
plate("active", 248, 68, (38, 69, 60), (19, 42, 39), (95, 171, 139))
plate("detail", 320, 294, (20, 40, 40), (10, 21, 28), (63, 101, 93))
atlas("equipment", 14, 128, lambda i: equipment(i, COLORS[i]))
# Each item's picture on its own, for an item row (`ui.item_row` draws a whole
# image): the same drawing as its equipment cell, at 48 pixels, named by the
# item key it is for (kit.ART in scripts/kit.lua, in cell order).
KEYS = ["patch-kit", "cell", "charger", "reactor", "nozzle", "frame", "gyro",
        "barrel", "payload", "repel", "rocket", "decoy", "wall-kit", "jump-coil"]
(ROOT / "assets" / "icons").mkdir(exist_ok=True)
for i, key in enumerate(KEYS):
    equipment(i, COLORS[i]).resize((48, 48), Image.Resampling.LANCZOS).save(
        ROOT / "assets" / "icons" / (key + ".png"))
# And a plain badge for an ability with no picture: a mint diamond.
badge = Image.new("RGBA", (48 * 3, 48 * 3))
ImageDraw.Draw(badge).polygon([(72, 12), (132, 72), (72, 132), (12, 72)],
                               fill=(54, 120, 100), outline=(138, 239, 199), width=9)
badge.resize((48, 48), Image.Resampling.LANCZOS).save(ROOT / "assets" / "icons" / "ability.png")
atlas("hulls", 8, 112, hull)
flare = Image.new("RGBA", (160, 70))
for y in range(70):
    for x in range(160):
        r = math.hypot((x-80)/80, (y-35)/35)
        flare.putpixel((x, y), (103, 222, 189, int(210 * max(0, 1-r) ** 2)))
flare.save(ROOT / "assets" / "flare.png")
audio("buy", [(0, .18, 523), (.055, .23, 784), (.11, .29, 1047)])
audio("sell", [(0, .18, 740), (.07, .20, 554), (.12, .24, 440)])
audio("refuse", [(0, .17, 164), (.075, .21, 123)])
audio("ready", [(0, .14, 660), (.075, .24, 990)])
# A reward: two soft, rising notes a sixth apart, played quietly.
audio("reward", [(0, .12, 784), (.06, .26, 1319)])
