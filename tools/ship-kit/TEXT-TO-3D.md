# Text-to-3D: from a prompt to a ship

Status: built. `shipkit.py --prompt` (3D) and `pixelship.py --prompt` (pixel
art) are described for users in [README.md](README.md#ships-from-a-prompt).
This page covers how they are designed and what is left to do.

## Why 3D leads

Image generators that draw sprites can redraw a ship in a few directions, but
each frame is drawn on its own:

- the light moves around with the ship;
- the details change from frame to frame;
- there is no roll and there are no team colours.

A 3D model rendered by the kit has none of these problems. The same model,
lights and materials appear in all 40 frames and in the roll sheet.

Pixel art is still offered as a style of its own: one good sprite, turned. It
reads like the classic ships at 36 pixels and costs less per try. Its light
turns with the ship, and that is part of the look.

## How it fits together

```
prompt ──> prompts.py (adds the kit's words) ──> providers/<service>.py
              3D: meshy | tripo | hunyuan ──> GLB ──> shipkit.py render ──> sheet, roll, GIF, pack
              2D: pixellab ──> sprites ──> sprites.py (clean, pick, turn) ──> sheet, GIF, pack
```

**Adapters.** `providers/` holds one small module per service, all with the
same shape: `NAME`, `KIND`, `KEY_ENV`, `PAID`, `COST`, and `generate()` (3D)
or `draw_*()` (2D). Each one:

1. submits the task;
2. polls until it finishes, with a time limit;
3. downloads the result, checking that it really is a GLB or a PNG and capping
   its size.

They use plain `urllib`, so they run in Blender's Python as well. A new
service is a new file with the same shape.

**Keys.** Keys come only from environment variables (`MESHY_API_KEY`,
`TRIPO_API_KEY`, `PIXELLAB_API_KEY`):

- never from a command-line option or a file in the repository;
- never printed, logged or put into an error message;
- signed download links are not printed either.

**Addresses.** The kit only talks over https to public hosts. Addresses on
this machine or a private network are refused, and that includes download
links the services return. The one exception is a model server on this
machine (Hunyuan3D), which may use plain http to 127.0.0.1 or localhost.

Host names are looked up, and a name with any non-public answer is refused.
Addresses written in unusual forms are recognised too: `127.1`,
`2130706433`, `localhost.`. Every redirect is checked against the same rule.
When a redirect leaves the original host, the key is dropped from the
request.

The connection itself is not pinned to the address that was checked, so a
name whose DNS answer changes in between (DNS rebinding) is a remaining,
narrow gap.

**Spending.** A paid service is called only with `--paid`. Without it the kit
names the service, says roughly what a call costs and how many calls this
run would make, then stops before sending anything. With
`--candidates` / `--batches` the number of calls is stated up front and
capped: 8 models, or 5 PixelLab batches. CI runs the tests against a fake
local server and never has a key.

**Prompt shaping.** `prompts.py` holds the words added to a prompt:

- 3D: one symmetrical game ship, low-poly, painted colour blocks, no
  ground, background or pilot.
- 2D: a plan view from directly above, nose to 12 o'clock, one ship, no
  scenery.

It also holds lists of hulls, wings, engines and colours, used for random
briefs and to give each extra candidate "another take" on the same brief, so
candidates differ in shape and not only in paint. `--raw-prompt` sends the
words unchanged.

**Stock style (pixel art).** PixelLab's style endpoint is shown one or two
nose-up stock ships (read from the client's own `ships.bm2`), not all eight.
With all eight it copies their shapes. The brief asks for an original
design. One call returns about 36 ships. `sprites.spread` keeps the ones
that differ most, comparing colour and silhouette on a 12 × 12 grid, with
the silhouette counting double, because a repaint reads as the same ship.

**Turning a sprite.** `sprites.turn_frames` gives all 40 frames one scale and
one pivot. It fits the farthest pixel corner inside the frame, so the ship
never changes size or wobbles. It samples each frame 8 times bigger and
averages down in linear light (`shipsheet.downscale`). `sprites.clean` throws
out images that hold several ships of similar size; small detached bits such
as an engine glow are allowed.

**Paid tasks are never lost or paid twice.** The request that creates a
task is sent once and never retried. Status checks and downloads are retried
with doubling waits on network errors, HTTP 429 and 5xx. If they still fail,
the error names the task id, and `--resume <id>` fetches it later at no
charge.

Downloads stream into a new file, with a size cap and a format check. A
partial or wrong file is removed. Nothing existing is overwritten: the run
stops before any request if a target file is already there.

**Pick, then build.** Candidates are written as files: GLBs plus their
renders, or sprite PNGs, with a numbered contact sheet. Building is a
separate, free run on the file you pick. Each generated file has a `.json`
note beside it (service, prompt, date), which becomes the pack's description.

**Team colours on generated models.** A generated model has one baked texture
and no `tint` material, so `--tint` has nothing to colour. That is still to
do; see below.

## Cost (December 2026)

Prices from the services' pricing pages; check them before buying.

- **Meshy:**
  - a mesh costs 20 credits, and texturing it about 10 more: about 30
    credits for a textured model;
  - credits are prepaid with a subscription.
- **Tripo:**
  - 1 credit = $0.01;
  - the developer site quotes $0.10-0.20 for a text-to-3D model;
  - failed tasks are not charged.
- **PixelLab:** each answer reports what it used (in dollars or
  generations). One stock-style call returns a whole batch.
- **Hunyuan3D on your own machine:**
  - nothing per model, but it needs a recent GPU;
  - its server takes a picture rather than text;
  - check the model's licence.

So one 3D ship costs well under a dollar per try. Expect two to four tries
(about $1-2) and one to five minutes per try. Rendering with the kit is free.

## Still to do

- **`--tint-key '#8040c0'`:** texture pixels near that hue take the team
  colour, in the shader. This gives team colours to generated models.
- **Image to 3D on the paid services:** Meshy and Tripo also take a picture.
  This would allow a pixel-art candidate, then a 3D model of it.
- **The deprecations on the services' schedules:**
  - Meshy drops its old `mode` field in March 2027; the adapter already uses
    the one-call API.
  - Tripo model names change; set one with `--provider-option model=...`.
- **A keyring or a settings file in the user's own config folder,** for
  people who don't use a terminal. Never in a repository.
- **A web page for all of this:** see [SHIP-LAB.md](SHIP-LAB.md).
