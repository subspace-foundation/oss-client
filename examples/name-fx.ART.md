# Name Effects: where the art comes from

- `assets/img/flames.png`: generated with PixelLab, under PixelLab's terms, section 3.3. A still (256x48, "pixel art fire strip, long low horizontal band
  of ragged burning flames, mostly deep crimson, dark blood red and maroon flames, black-red dark
  outlines on every flame edge, only small bright orange-yellow hot spots deep inside near the
  bottom, sharp jagged irregular flame tips of different heights, strong contrast between dark red
  edges and glowing core, side view, game sprite, transparent background"), then 8 animation
  frames from it ("flames flickering and rolling, flame tongues rise, sway left and right and fall
  back, looping fire"). The sheet is those 8 frames, one under another, each cropped to rows 10 to
  32 (the flames' body and the whole tongues above it, tips and all, 23 rows; the 4 solid rows
  under them are left out, so the fire stands a little lower over the name), never scaled; and
  beside them the same 8 frames mirrored, so the sheet is 512 wide. The steps between shades were softened a little: each
  pixel inside the flames moved 35% of the way towards the mean of its solid neighbours, while
  the pixels at the flames' edges and the darkest reds kept their colour.
- The other images are drawn by `scripts/example-art.py`.

## Licence of `flames.png`

The project offers `assets/img/flames.png` under GPL-2.0-or-later (with the pack, like the rest of
it) or under CC BY 4.0, whichever the user chooses. Under CC BY 4.0, credit it as
"SubSpace Foundation, made with PixelLab". Copyright may not exist in AI output everywhere, so
either licence applies only as far as rights in the image exist.

This covers `flames.png` only. Everything else in the pack, the other images included, is
GPL-2.0-or-later only. The pack's manifest says `GPL-2.0-or-later` because that is its licence as
a whole.
