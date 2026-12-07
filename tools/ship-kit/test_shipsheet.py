"""Tests for shipsheet.py (no Blender needed, only numpy).

    blender -b --python-exit-code 1 --python test_shipsheet.py
    python3 test_shipsheet.py        # where numpy is installed
"""
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np  # noqa: E402

import shipsheet as ss  # noqa: E402


def solid(h, w, rgb, a=255):
    f = np.zeros((h, w, 4), np.uint8)
    f[..., :3] = rgb
    f[..., 3] = a
    return f


class Layout(unittest.TestCase):
    def test_spec_layout(self):
        # Spec page ship-visual: frame n at column n % 10, row n // 10,
        # frame 0 nose up, 9 degrees clockwise per frame.
        self.assertEqual(ss.frame_cell(0), (0, 0))
        self.assertEqual(ss.frame_cell(9), (9, 0))
        self.assertEqual(ss.frame_cell(10), (0, 1))
        self.assertEqual(ss.frame_cell(39), (9, 3))
        self.assertEqual(ss.frame_degrees(10), 90)
        self.assertEqual(ss.frame_degrees(39), 351)

    def test_assemble_places_frames_and_sizes_sheet(self):
        frames = [solid(36, 36, (n + 1, 0, 0)) for n in range(40)]
        sheet = ss.assemble(frames)
        self.assertEqual(sheet.shape, (144, 360, 4))
        self.assertEqual(sheet[0, 0, 0], 1)
        self.assertEqual(sheet[36 * 1 + 5, 36 * 3 + 5, 0], 14)  # frame 13
        self.assertEqual(sheet[143, 359, 0], 40)
        back = ss.split(sheet)
        self.assertTrue(all((b == f).all() for b, f in zip(back, frames)))

    def test_roll_sheet_matches_classic_roll_files(self):
        # The classic roll files are 360 x 1440 for 36-pixel frames: 10 roll
        # angles of 40 headings, left 45 first, right 45 last.
        self.assertEqual(ss.ROLL_ANGLES, (-45, -36, -27, -18, -9, 9, 18, 27, 36, 45))
        blocks = [[solid(36, 36, (b * 10 + 1, n, 0)) for n in range(40)] for b in range(10)]
        sheet = ss.assemble_roll(blocks)
        self.assertEqual(sheet.shape, (1440, 360, 4))
        # block 3 (left 18), heading 12: row 3 * 4 + 1, column 2
        self.assertEqual(sheet[(3 * 4 + 1) * 36, 2 * 36, :2].tolist(), [31, 12])
        back = ss.split_roll(sheet)
        self.assertTrue((back[9][39] == blocks[9][39]).all())
        with self.assertRaises(ValueError):
            ss.assemble_roll(blocks[:9])

    def test_assemble_rejects_bad_input(self):
        with self.assertRaises(ValueError):
            ss.assemble([solid(36, 36, (1, 1, 1))] * 39)
        with self.assertRaises(ValueError):
            ss.assemble([solid(4, 4, (1, 1, 1))] * 40)


class Pixels(unittest.TestCase):
    def test_downscale_weights_by_alpha(self):
        # Half the block is clear black, half solid white: colour stays
        # white (no dark fringe), coverage is one half.
        big = np.zeros((2, 2, 4))
        big[0, :, :] = [1, 1, 1, 1]
        out = ss.downscale(big, 2)
        self.assertAlmostEqual(out[0, 0, 3], 0.5)
        self.assertAlmostEqual(out[0, 0, 0], 1.0)

    def test_downscale_averages_in_linear_light(self):
        big = np.zeros((1, 2, 4))
        big[..., 3] = 1
        big[0, 0, :3] = 1.0
        out = ss.downscale(big.reshape(1, 2, 4).repeat(2, 0), 2)
        # Linear mean 0.5 is sRGB ~0.735, not 0.5.
        self.assertAlmostEqual(out[0, 0, 0], 0.7354, places=3)

    def test_crisp_alpha_and_no_pure_black(self):
        f = np.zeros((1, 3, 4))
        f[0, 0] = [0, 0, 0, 0.9]
        f[0, 1] = [0.5, 0.5, 0.5, 0.3]
        f[0, 2] = [0.2, 0.4, 0.6, 0.6]
        out = ss.finish_alpha(f, "crisp", 0.5)
        self.assertEqual(out[0, 0].tolist(), [1, 1, 1, 255])
        self.assertEqual(out[0, 1].tolist(), [0, 0, 0, 0])
        self.assertEqual(out[0, 2, 3], 255)
        soft = ss.finish_alpha(f, "soft")
        self.assertEqual(soft[0, 1, 3], 76)

    def test_palette_is_shared_and_capped(self):
        rng = np.random.default_rng(1)
        frames = []
        for _ in range(3):
            f = rng.integers(1, 255, (8, 8, 4)).astype(np.uint8)
            f[..., 3] = 255
            f[0, 0, 3] = 0
            f[0, 0, :3] = 0
            frames.append(f)
        out = ss.reduce_palette(frames, 6)
        colours = np.unique(np.concatenate([o[o[..., 3] > 0][:, :3] for o in out]), axis=0)
        self.assertLessEqual(len(colours), 6)
        self.assertEqual(out[0][0, 0].tolist(), [0, 0, 0, 0])

    def test_outline(self):
        f = np.zeros((5, 5, 4), np.uint8)
        f[2, 2] = [200, 10, 10, 255]
        out = ss.outline(f, (16, 16, 24))
        self.assertEqual(out[1, 2].tolist(), [16, 16, 24, 255])
        self.assertEqual(out[1, 1, 3], 0)
        self.assertEqual(out[2, 2].tolist(), [200, 10, 10, 255])


class Colours(unittest.TestCase):
    def test_parse(self):
        self.assertEqual(ss.parse_colour("#ff8000"), (255, 128, 0))
        self.assertEqual(ss.parse_colour("f80"), (255, 136, 0))
        self.assertEqual(ss.parse_colour("10,20,30"), (10, 20, 30))
        self.assertEqual(ss.parse_tint("red=#e04040"), ("red", (224, 64, 64)))
        self.assertEqual(ss.parse_tint("#4070ff"), ("4070ff", (64, 112, 255)))
        for bad in ("#12", "red=#zzzzzz", "Bad Name=#ffffff", "1,2"):
            with self.assertRaises(ValueError):
                ss.parse_tint(bad)


class Files(unittest.TestCase):
    def test_png_round_trip_and_deterministic(self):
        rng = np.random.default_rng(2)
        img = rng.integers(0, 256, (12, 20, 4)).astype(np.uint8)
        data = ss.png_bytes(img)
        self.assertEqual(data, ss.png_bytes(img))
        self.assertTrue((ss.read_png(data) == img).all())

    def test_gif_header_and_frames(self):
        frames = [solid(8, 8, (200, 100, 50)) for _ in range(40)]
        data = ss.gif_bytes(frames, scale=2)
        self.assertEqual(data[:6], b"GIF89a")
        self.assertEqual(int.from_bytes(data[6:8], "little"), 16)
        self.assertEqual(data.count(b"\x21\xf9\x04"), 40)
        self.assertEqual(data[-1:], b"\x3b")

    def test_lzw_decodes(self):
        # Decode our LZW with a straightforward decoder.
        idx = [0, 1, 1, 1, 2, 2, 0, 1] * 300 + list(range(256)) * 20
        blob = ss._lzw(idx, 8)
        data, i = bytearray(), 0
        while blob[i]:
            data += blob[i + 1 : i + 1 + blob[i]]
            i += 1 + blob[i]
        self.assertEqual(_unlzw(bytes(data), 8), idx)

    def test_pack_manifest(self):
        with tempfile.TemporaryDirectory() as d:
            sheet = ss.assemble([solid(36, 36, (9, 9, 9))] * 40)
            files = ss.write_pack(d, "ships.test", [(1, "fighter", sheet), (2, "fighter-red", sheet)],
                                  license_id="CC0-1.0")
            with open(os.path.join(d, "manifest.toml"), encoding="utf-8") as f:
                text = f.read()
            self.assertIn('pack_id = "ships.test"', text)
            self.assertIn("api_version = 1", text)
            self.assertEqual(text.count("[[ship_sheet]]"), 2)
            self.assertIn('asset = "assets/ships/fighter-red.png"', text)
            self.assertIn("frame_width = 36", text)
            self.assertEqual(sorted(files), ["assets/ships/fighter-red.png", "assets/ships/fighter.png"])
            self.assertTrue(os.path.isfile(os.path.join(d, "assets", "ships", "fighter.png")))
            with self.assertRaises(ValueError):
                ss.write_pack(d, "x", [(0, "a", sheet)])
            with self.assertRaises(ValueError):
                ss.write_pack(d, "x", [(1, "Bad Name", sheet)])

    def test_pack_roll_asset(self):
        with tempfile.TemporaryDirectory() as d:
            sheet = ss.assemble([solid(36, 36, (9, 9, 9))] * 40)
            roll = ss.assemble_roll([[solid(36, 36, (8, 8, 8))] * 40] * len(ss.ROLL_ANGLES))
            files = ss.write_pack(d, "ships.test", [(1, "fighter", sheet, roll), (2, "plain", sheet)])
            with open(os.path.join(d, "manifest.toml"), encoding="utf-8") as f:
                text = f.read()
            self.assertEqual(text.count("roll_asset"), 1)
            self.assertIn('roll_asset = "assets/ships/fighter-roll.png"', text)
            self.assertIn("assets/ships/fighter-roll.png", files)
            # The roll sheet must match its sheet's frames, at most 64 pixels.
            with self.assertRaises(ValueError):
                ss.write_pack(d, "x", [(1, "a", sheet, sheet)])
            big = ss.assemble([solid(72, 72, (9, 9, 9))] * 40)
            big_roll = ss.assemble_roll([[solid(72, 72, (8, 8, 8))] * 40] * len(ss.ROLL_ANGLES))
            with self.assertRaises(ValueError):
                ss.write_pack(d, "x", [(1, "a", big, big_roll)])


    def test_pack_skin(self):
        def hull(size, r):
            # An opaque disc of radius r centred in a size x size frame.
            f = np.zeros((size, size, 4), np.uint8)
            yy, xx = np.mgrid[0:size, 0:size] + 0.5
            f[(xx - size / 2) ** 2 + (yy - size / 2) ** 2 <= r * r] = (200, 60, 40, 255)
            return f
        sheet = ss.assemble([hull(36, 10)] * 40)
        roll = ss.assemble_roll([[hull(36, 9)] * 40] * len(ss.ROLL_ANGLES))
        fewest, furthest = ss.frame_stats(sheet, 36, 36)
        self.assertGreaterEqual(fewest, ss.SKIN_MIN_OPAQUE)
        self.assertLess(furthest, 0.01)
        self.assertEqual(ss.skin_problems(sheet, roll), [])
        with tempfile.TemporaryDirectory() as d:
            ss.write_pack(d, "skins.test", [
                (1, "ember", sheet, roll, {"skin_ships": [0, 1], "name": "Ember"}),
                (2, "plain", sheet)])
            with open(os.path.join(d, "manifest.toml"), encoding="utf-8") as f:
                text = f.read()
            self.assertIn("skin_ships = [0, 1]\nname = \"Ember\"\n", text)
            self.assertEqual(text.count("skin_ships"), 1)
            self.assertIn('name = "skins.test"\n', text, "the pack keeps its own name")
            # Too thin, off centre, the wrong frame size, bad ships or name.
            thin = ss.assemble([hull(36, 7)] * 40)
            self.assertIn("opaque pixels", ss.skin_problems(thin)[0])
            off = ss.assemble([np.roll(hull(36, 10), 6, axis=1)] * 40)
            self.assertIn("off centre", ss.skin_problems(off)[0])
            big = ss.assemble([hull(48, 14)] * 40)
            for bad in ([(1, "a", thin, None, {"skin_ships": [0]})],
                        [(1, "a", sheet, ss.assemble_roll([[hull(36, 6)] * 40] * 10),
                          {"skin_ships": [0]})],
                        [(1, "a", big, None, {"skin_ships": [0]})],
                        [(1, "a", sheet, None, {"skin_ships": []})],
                        [(1, "a", sheet, None, {"skin_ships": [8]})],
                        [(1, "a", sheet, None, {"skin_ships": [0, 0]})],
                        [(1, "a", sheet, None, {"name": "x" * 33})]):
                with self.assertRaises(ValueError):
                    ss.write_pack(d, "x", bad)

    def test_parse_ships(self):
        self.assertEqual(ss.parse_ships("warbird Javelin"), [0, 1])
        self.assertEqual(ss.parse_ships("7,0,7"), [7, 0])
        for bad in ("", "8", "frigate"):
            with self.assertRaises(ValueError):
                ss.parse_ships(bad)


def _unlzw(data, min_code):
    clear, end = 1 << min_code, (1 << min_code) + 1
    size, pos, out = min_code + 1, 0, []
    table, prev = None, None
    bits = int.from_bytes(data, "little")
    total = len(data) * 8
    while pos + size <= total:
        code = (bits >> pos) & ((1 << size) - 1)
        pos += size
        if code == clear:
            table = [[i] for i in range(clear)] + [None, None]
            size, prev = min_code + 1, None
            continue
        if code == end:
            break
        if prev is None:
            entry = table[code]
        elif code < len(table):
            entry = table[code]
            table.append(prev + [entry[0]])
        else:
            entry = prev + [prev[0]]
            table.append(entry)
        out += entry
        prev = entry
        if len(table) == (1 << size) and size < 12:
            size += 1
    return out


if __name__ == "__main__":
    result = unittest.main(argv=[sys.argv[0]], exit=False).result
    sys.exit(0 if result.wasSuccessful() else 1)
