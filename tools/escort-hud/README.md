# Escort HUD art

The scripts and models that make everything in
[examples/escort-hud](../../examples/escort-hud). Nothing here ships in the pack: the
pack holds only what these make. Run them again to change the look.

## The drawn art and the sounds

```bash
pip install pillow
python tools/escort-hud/art.py
```

[art.py](art.py) draws the panels, the track, the checkpoint and arrow icons, the glow, the
ring and the push radius with Pillow. It also makes the sounds from sine waves and the
final-push music from a short score, which ffmpeg (on the `PATH`) encodes to Ogg Vorbis.
The images come out pixel-identical every run (the PNG bytes may differ between Pillow
versions) and the WAVs byte-identical. The Ogg is the same for the same ffmpeg.

## The beacon

The beacon is a 3D model, built in Blender by [make_beacon.py](make_beacon.py) from
primitives and procedural materials: worn gunmetal, matte panels, a mint core and thin lit
lines in the team's colour. The team colour is in its emission as well as its paint, and
ship-kit's `--tint` recolours paint only, so there is one `.blend` per team, saved here as
`beacon-yellow.blend` (your team) and `beacon-blue.blend` (the others).

To build the `.blend` files again (they were made with Blender 5.3):

```bash
blender -b --python tools/escort-hud/make_beacon.py -- tools/escort-hud/beacon-yellow.blend '#ffd84d'
blender -b --python tools/escort-hud/make_beacon.py -- tools/escort-hud/beacon-blue.blend '#5ea8ff'
```

To render each into its 40-frame sheet (10 × 4 frames of 144 pixels, nose up in frame 0
and turning 9° clockwise a frame) with [ship-kit](../ship-kit):

```bash
cd tools/ship-kit
for n in yellow blue; do
  blender -b --python shipkit.py -- --model ../escort-hud/beacon-$n.blend \
    --out ../../examples/escort-hud/assets/img/beacon-$n.png \
    --frame 144 --fill 0.92 --tilt 30 --camera perspective --nose +y --up +z \
    --samples 96 --supersample 4 --rim 2.5
done
```

Then run `oss-pack pack examples/escort-hud` to refresh the pack's `[files]` and its zip,
and update its row in [examples/README.md](../../examples/README.md).

## Licence

Everything here was written with an AI coding assistant for the project's maintainer and
is contributed under the repository's licence (GPL-2.0-or-later), with the images,
sounds and models it makes. No image or 3D generation model was used.
