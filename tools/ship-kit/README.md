# Ship kit: turn a 3D model into a ship

The ship kit renders a 3D model into a ship sheet that the SubSpace Foundation
Client can draw: 40 frames of the ship turning, lit like the classic ships, in
the exact layout the client expects. It can also write one sheet per team
colour, a spinning preview GIF, and a ready-made ship pack for your zone.

You don't need to know Blender. You install it once, then run one command.

![The kit's test fighter, 40 frames](examples/test-fighter.png)

![The same ship with a red team colour](examples/test-fighter-red.png)

![Turning preview](examples/test-fighter.gif)

## 1. Install Blender

Blender is free. Get version 4.2 or later (the kit is tested with 5.3) from <https://www.blender.org/download/>.

- **macOS:** open the download and drag Blender to Applications. Or, with
  Homebrew: `brew install --cask blender`.
- **Windows:** run the installer.
- **Linux:** use the download, or your package manager (`snap install blender --classic`).

Check that it runs from a terminal:

```bash
blender --version
```

If the terminal says `blender: command not found`, use the full path instead
of `blender` in the commands below:

- macOS: `/Applications/Blender.app/Contents/MacOS/Blender`
- Windows: `"C:\Program Files\Blender Foundation\Blender 4.2\blender.exe"`

## 2. Make a ship

Open a terminal in this folder (`tools/ship-kit`) and run:

```bash
blender -b --python shipkit.py -- --model my-ship.glb --out my-ship.png
```

That writes:

- `my-ship.png`: the ship sheet;
- `my-ship.gif`: a preview of it turning.

It takes a minute or two. Look at the GIF: if the nose points the wrong way,
see [Fixing the direction](#fixing-the-direction).

No model to hand? Try the kit's own test fighter, which it builds itself:

```bash
blender -b --python shipkit.py -- --make-test-ship examples/test-fighter.glb --out fighter.png
```

### Which models work

Any `.glb`, `.gltf`, `.obj`, `.fbx`, `.stl`, `.ply` or `.blend` file. GLB is
the best choice: it carries colours and textures in one file, and it is what
text-to-3D tools such as Meshy, Tripo, Rodin or Hunyuan3D give you.

Only use models you are allowed to use: your own, or ones with a licence that
lets you share them (CC0 or CC-BY, for example). A zone sends its packs to
every player who joins.

## 3. Put it in your zone

Add `--pack` to get a pack folder:

```bash
blender -b --python shipkit.py -- --model my-ship.glb --out my-ship.png \
  --pack my-ship-pack --pack-id myzone.ships --license CC0-1.0 --author "Zone Team"
```

Then turn the folder into the zip your zone serves (`oss-pack` comes with the
client):

```bash
oss-pack pack my-ship-pack
```

Copy `myzone.ships-1.0.0.zip` into your zone's `packs/` folder, list it in the
arena's packs, and give a ship the sheet in the arena's `arena.conf`. The kit
prints the lines to use, for example:

```
[ShipVisual]
JavelinSheet = myzone.ships:1
JavelinRadius = 14
```

`Radius` is the ship's size for collisions and pickups, in pixels. The kit
prints the value that matches the hull it drew.

## Team colours

Give the parts of your model that should change colour a material named
`tint` (any name containing `tint` works, such as `tint_stripes`). Then ask
for colours:

```bash
blender -b --python shipkit.py -- --model my-ship.glb --out my-ship.png \
  --tint red=#e04040 --tint blue=#4070ff
```

That writes `my-ship.png` (the original colours) and `my-ship-red.png` and
`my-ship-blue.png`. With `--pack`, every sheet goes in the pack, with ids 1,
2, 3 and so on in that order; the zone gives each team's players the sheet
for their colour. Add `--no-base` to skip the untinted sheet.

A plain `tint` material becomes exactly the team colour. A textured one keeps
its texture's light and dark and takes the team's hue.

If you paint in Blender, you can instead paint a colour attribute named
`tint` on the mesh (white = team colour, black = keep the original) and save
a `.blend` file.

## Fixing the direction

The kit works out which way is up and which end is the nose (it takes the
long axis, and the narrower end as the nose). It prints what it decided. When
it guesses wrong:

| Problem | Fix |
|---|---|
| The ship faces backwards | `--nose -y` (or `+y`, `+x`, `-x`: try each) |
| The ship is a few degrees off | `--turn 10` (clockwise; negative turns back) |
| You see the ship from the side or from below | `--up +y` (or `-y`, `+x`, `-x`, `-z`) |

## Making it look good

| Option | What it does |
|---|---|
| `--frame 36` | Frame size in pixels. 36 is the stock ship size. Bigger ships can use bigger frames (the client takes 8 to 1024), with a matching `Radius`. |
| `--fill 0.9` | How much of the frame the ship fills (0.3 to 1). |
| `--tilt 25` | Tilts the camera back from straight down, so you see a little of each side: the classic 3D look. |
| `--bank 15` | Rolls the ship this many degrees in every frame (right wing down). |
| `--palette 24` | Reduces the sheet to 24 colours, shared by every frame: a crisper pixel-art look. |
| `--outline '#101018'` | A 1-pixel dark outline, so the ship stands out on any background. |
| `--alpha soft` | Smooth, partly see-through edges instead of crisp ones. |
| `--key 3.5 --fill-light 0.9 --rim 2.5 --ambient 0.25` | Light strengths. |
| `--exposure 0.5` | Brighter (positive) or darker (negative), in stops. |
| `--engine eevee` | A faster renderer; `cycles` (the default) looks best. |
| `--samples 32` | More samples: smoother, slower. |
| `--supersample 8` | The kit renders this many times bigger and then shrinks: higher is smoother. |
| `--keep-renders DIR` | Keeps the big renders, to see what the camera saw. |

Run `blender -b --python shipkit.py -- --help` for the full list.

## What the kit makes, exactly

The sheet is the layout the client reads (spec page `ship-visual`, the same
as the stock ships):

- 40 frames in 10 columns and 4 rows: frame `n` is at column `n mod 10`, row
  `n div 10`;
- frame 0 has the nose straight up, and each next frame turns 9 degrees
  clockwise;
- each frame is `--frame` pixels square, so a 36-pixel sheet is 360 x 144;
- a PNG with real transparency. Visible pixels are never pure black, so the
  sheet also works where black means see-through (an LVZ `ship1`..`ship8`
  replacement).

**Lighting.** The key light comes from the top left of the screen, a soft blue
fill from the bottom right, and a rim light skims in from the top right to
pick out edges. The lights stay put while the ship turns, so the lit side is
always the same side of the screen, as on the classic ships.

**Roll.** The sheet has one frame per heading and nothing else, so the client
cannot show a ship banking into a turn: it only knows which way the ship
points. Classic ship sets got their depth from the camera angle and the
lighting instead, with any bank posed once and baked into every frame. The
kit does the same: `--tilt` for the camera angle, `--bank` for a fixed roll.
`--bank-sheets` also writes `-bank-left` and `-bank-right` sheets, rolled
`--bank-angle` degrees (25 by default) each way, ready for a client or zone
that can swap sheets while a ship turns.

**Pixels.** Each frame is rendered `--supersample` times bigger and shrunk by
averaging every block of pixels in linear light, weighted by coverage, so
edges stay clean without dark fringes. Then each pixel is made fully solid or
fully clear (`--alpha crisp`, the default).

## Tests

The image code (`shipsheet.py`) has tests that don't need a model:

```bash
blender -b --python-exit-code 1 --python test_shipsheet.py
```

(or `python3 test_shipsheet.py` if your Python has numpy).

## Files

- `shipkit.py`: the command; runs inside Blender.
- `shipsheet.py`: shrinking, layout, PNG, GIF and pack writing (numpy only).
- `test_shipsheet.py`: tests for `shipsheet.py`.
- `examples/test-fighter.glb`: the kit's own test model, made by
  `--make-test-ship`, free to use (CC0).
- `examples/test-fighter.png`, `test-fighter-red.png`, `test-fighter.gif`:
  what the kit makes from it (`--tint red=#e04040`).
