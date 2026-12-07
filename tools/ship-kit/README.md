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
No model at all? Describe one: see [Ships from a prompt](#ships-from-a-prompt).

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
| `--roll-sheet` | Also writes the roll sheet, `<out>-roll.png`: the ship banking left and right (see [Roll](#roll)). |
| `--camera perspective` | Parts nearer the camera look bigger, as in the classic renders. A raised wing then reads bigger than a lowered one, which makes rolls easier to see. `--fov 30` sets how strong it is. |
| `--bank 15` | Rolls the ship this many degrees in every frame of the main sheet (positive: right wing down). |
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

**Pixels.** Each frame is rendered `--supersample` times bigger and shrunk by
averaging every block of pixels in linear light, weighted by coverage, so
edges stay clean without dark fringes. Then each pixel is made fully solid or
fully clear (`--alpha crisp`, the default).

## Roll

Classic ships bank: when a ship thrusts in a different direction from the
one it is moving in, it rolls. Next to the flat ships, every classic ship has a
roll file (`wbroll.bm2` for the Warbird, `jvroll.bm2` for the Javelin, and so
on), rendered from the same model at 10 roll angles. `--roll-sheet` writes
that file for your ship, `<out>-roll.png`, in the same layout:

- 10 blocks of the 40 headings, stacked top to bottom: the ship rolled left
  45, 36, 27, 18 and 9 degrees, then right 9, 18, 27, 36 and 45. Left means
  the left wing goes down;
- each block is laid out like the main sheet (10 columns, 4 rows, frame 0
  nose up, turning clockwise), so the roll sheet is 10 frames wide and 40
  high: 360 x 1440 for 36-pixel frames, the size of the stock roll files;
- the flat ship is not repeated: it is the main sheet.

With `--palette`, the main sheet and the roll sheet share one palette.

The classic sets were rendered with a perspective camera, so a wing coming up
towards the camera looks bigger and the roll is easy to read even at 36
pixels; `--camera perspective` does the same. Keep some ambient light
(`--ambient`): a rolled ship should never go dark on one side. Rolling also
widens the ship, so the kit fits the whole roll in the frame.

A pack ship sheet takes the roll sheet as its `roll_asset` (spec page
`ship-visual`; see [docs/packs.md](../../docs/packs.md#roll-frames)), and the
client draws it while the ship thrusts across its travel. Roll images are
limited to frames of 64 pixels or less.

## Skins

A skin is a look a zone gives one player's ship, which stays the same ship: same size,
same speed, same everything (spec page `ship-visual`, "Skins"). Team colours make good skins:

```bash
blender -b --python shipkit.py -- --model my-ship.glb --out my-ship.png --frame 36 \
  --no-base --tint ember=#e0602a --tint gold=#e8c040 --roll-sheet \
  --pack my-skins --pack-id myzone.skins --skin-ships warbird
```

Every sheet in the pack becomes a skin for the ships named (names or numbers 0-7), named
after its tint (`--skin-name` names the untinted one). A skin has the stock 36-pixel frames,
and every frame needs at least 200 solid pixels centred within 5 pixels of the middle, so a
skin can't make a ship hard to see or seem to be somewhere else. The kit refuses a pack that
breaks this and says which rule; a larger `--fill` helps a thin ship. It prints the lines
for the zone's `[Skins]` settings (oss-server's `skins` module).

## Ships from a prompt

Type what you want and a generation service makes it. There are two styles:

| Style | Command | You get |
|---|---|---|
| **3D** (the main one) | `shipkit.py --prompt` | A 3D model from a text-to-3D service, rendered by the kit: fixed lights, team colours, roll sheet. |
| **Pixel art** | `pixelship.py --prompt` | 2D sprites from PixelLab, in the stock ships' style. Each sprite is turned to make the 40 frames, so its light turns with it, and there is no roll sheet. |

Both work the same way: **generate, look, pick, build a pack.**

### Paying for it

The services charge for each call. The kit never makes a paid call unless you
add `--paid`. Without it, it tells you the service and roughly what a call
costs, and sends nothing. In December 2026 the costs were:

- **Meshy:** about 30 credits for a textured model.
- **Tripo:** about $0.10-0.20.
- **PixelLab:** a few credits per call, and every answer says what it used.
- **Hunyuan3D on your own machine:** nothing per model, but it needs a recent
  graphics card.

Expect a few tries before you like one.

Each service's API key goes in an environment variable, and only there:

| Service | Variable |
|---|---|
| Meshy | `MESHY_API_KEY` |
| Tripo | `TRIPO_API_KEY` |
| PixelLab | `PIXELLAB_API_KEY` |

```bash
export MESHY_API_KEY=...     # from your account page on the service
```

Never put a key in a file in this folder or on a command line you share. The
kit never prints the key.

### 3D: a model from text

```bash
blender -b --python shipkit.py -- --prompt "a purple eggplant fighter with twin engines" \
  --provider meshy --paid --out eggplant.png
```

The kit adds a few words to your prompt, so the service makes one game ship
with no ground or background. `--raw-prompt` sends your words unchanged.

The kit saves the model next to the sheet (`eggplant.glb`) with a note of
where it came from (`eggplant.json`). It then renders the model like any
other: sheet, GIF and, with `--pack`, a pack. To change the direction, tilt
or colours, run the kit again on the GLB with `--model eggplant.glb`. That
costs nothing.

**Picking from several.** `--candidates 3` asks for three models, each a
different take on your words. The kit renders each one
(`eggplant-1.png` and `eggplant-1.gif`, and so on) and writes
`eggplant-candidates.png` with their nose-up frames side by side, numbered.
Then build the one you like:

```bash
blender -b --python shipkit.py -- --model eggplant-2.glb --out eggplant.png \
  --pack eggplant-pack --pack-id myzone.eggplant --license CC0-1.0
```

**The services:**

- `--provider meshy` (the default) or `--provider tripo` are paid.
- `--provider hunyuan` uses Hunyuan3D's `api_server.py` running on your own
  machine (free; set `HUNYUAN3D_URL` if it isn't at `http://127.0.0.1:8081`).
  Its server makes a model from a picture, not from text, so give
  `--image ship.png` instead of `--prompt`. A pixel-art candidate makes a
  fine picture. The server must run on this machine: the kit only talks to
  `127.0.0.1` or `localhost` over plain http. Everything else must be https
  to a public address.
- `--provider-option key=value` adds a field to the service's request, for
  example `--provider-option texture_prompt="matte red paint"` (Meshy).

**If something goes wrong after you paid.** The kit retries status checks
and downloads when the network or the service hiccups. If it still fails,
the error gives the task's id. Fetch that task later, at no new charge:

```bash
blender -b --python shipkit.py -- --provider meshy --resume <task id> --out eggplant.png
```

The kit never overwrites your files. If `eggplant.glb` (or a candidate's
file) already exists, it stops before asking the service for anything:
choose another `--out` or move the old file away.

### Pixel art: sprites from text

`pixelship.py` doesn't need Blender, only Python with numpy:

```bash
python3 pixelship.py --prompt "a purple eggplant fighter" --paid --out eggplant.png
```

One call asks PixelLab for a batch of about 36 ships at 36 pixels. It shows
one or two of the stock ships as the style to match: the pixel scale,
shading and outline, not the shape. The kit keeps the 8 that differ most
(`--candidates`) and writes:

- `eggplant-cand-1.png`, `eggplant-cand-2.png`, and so on;
- `eggplant-candidates.png`, the contact sheet to pick from.

`--batches 2` makes a second call with a different take, for more variety.
`--style detailed` instead draws one 128-pixel sprite per call. `--random`
makes up a brief for you.

Build the one you like (free):

```bash
python3 pixelship.py --sprite eggplant-cand-3.png --out eggplant.png --pack eggplant-pack
```

`--sprite` works with any nose-up ship image you made yourself too: a PNG
with a transparent (or black) background. `--turn 90` turns it first if its
nose points another way.

### Licences

Whether you may share a generated ship depends on the service and your plan
with it. Paid plans usually allow commercial use; free tiers may ask for
credit or public sharing. The pack's description says which service made the
ship and when. Check your plan's terms before a zone serves the pack: every
player who joins downloads it.

## Tests

The image code (`shipsheet.py`) has tests that don't need a model or
Blender, only Python with numpy (Blender comes with it):

```bash
blender -b --python-exit-code 1 --python test_shipsheet.py
```

or, with your own Python:

```bash
pip install numpy
python3 test_shipsheet.py
python3 test_prompt.py
```

`test_prompt.py` covers the prompt path. It answers in place of the services
from a fake server on your own machine, so it needs no keys and spends
nothing. CI runs both files the second way.

## Files

- `shipkit.py`: the command; runs inside Blender.
- `shipsheet.py`: shrinking, layout, PNG, GIF and pack writing (numpy only).
- `test_shipsheet.py`: tests for `shipsheet.py`.
- `pixelship.py`: pixel-art ships: PixelLab candidates, and a sheet from any
  2D sprite (no Blender).
- `shipprompt.py`: gets models from a text-to-3D service for `--prompt`.
- `prompts.py`: the words added to a prompt, and random briefs.
- `sprites.py`: turning a sprite into 40 frames, picking candidates that
  differ, contact sheets.
- `providers/`: one small adapter per service (Meshy, Tripo, Hunyuan3D,
  PixelLab).
- `test_prompt.py`: tests for all of the above, offline.
- `examples/test-fighter.glb`: the kit's own test model, made by
  `--make-test-ship`, free to use (CC0).
- `examples/test-fighter.png`, `test-fighter-red.png`, `test-fighter.gif`:
  what the kit makes from it (`--tint red=#e04040`).
- `examples/test-fighter-roll.png`: its roll sheet (`--roll-sheet --camera
  perspective`).
- `TEXT-TO-3D.md`: how the prompt path is designed, and what is still to do.
- `SHIP-LAB.md`: what a "Ship Lab" page on a website would need (not built).
