# Text-to-3D: from a prompt to a ship

Status: a design, not built yet. Today the kit takes a model file. This page
is how a `--prompt` option would get that model from a text-to-3D service,
and what it would cost.

## Why 3D and not a 2D generator

Image generators that draw sprites can redraw a ship in a few directions, but
each frame is drawn on its own. So the light moves around with the ship, the
details change from frame to frame, there is no roll, and there are no team
colours. A 3D model rendered by the kit has none of those problems: the same
model, the same lights and the same materials appear in all 40 frames.

Text-to-3D services (Meshy, Tripo, Rodin and others) and local models (such
as Hunyuan3D or TRELLIS) all produce GLB files, and the kit already takes
GLB. The only missing piece is fetching one.

## The `--prompt` step

```bash
blender -b --python shipkit.py -- --prompt "a purple eggplant spaceship" \
  --provider meshy --out eggplant.png --tint red=#e04040 --tint blue=#4070ff
```

1. **One small adapter per service**, in `providers/<name>.py`, with one
   function: `generate(prompt, out_glb, options) -> path`. It submits a
   text-to-3D task, polls until it finishes (with backoff and a time limit of
   about 10 minutes), downloads the GLB and returns its path. The first
   adapter would be for one documented REST API; others follow the same
   shape. A model running on your own machine is an adapter with a
   `http://localhost` address and no key.
2. **The API key comes from an environment variable only** (for example
   `MESHY_API_KEY` or `TRIPO_API_KEY`). It is never a command-line option and
   never stored in a file in this repository. If the variable is missing, the
   error says which one to set. The adapter never prints the key or the
   signed download links.
3. **Prompt shaping.** The adapter adds a fixed suffix that suits the kit:
   "single object, game spaceship seen from above, symmetrical, no ground
   plane, no background", and asks for a low-poly model with textures where
   the service allows. `--raw-prompt` sends your words unchanged.
4. **Then the normal kit runs.** The downloaded GLB goes through the same
   steps as any model:
   - automatic up and nose (generated models often stand upright, which
     the kit already lays down);
   - lighting, sheet, GIF and pack.

   The GLB is kept next to the sheet (`eggplant.glb`), so you can run the
   kit again with `--nose`, `--turn` or `--tilt` without paying again.
5. **Team colours.** A generated model has one baked texture and no `tint`
   material. The first version would add `--tint-key '#8040c0'`: pixels of
   the texture close to that hue take the team colour, in the shader. Later,
   services that can split a model into parts could give a real `tint` part.
6. **Licences.** Who may use a generated model depends on the service and
   your plan with it (paid plans usually allow commercial use; free tiers may
   require credit or public sharing). The adapter writes the service, model
   and date into the pack's description. Check your plan's terms before a
   zone serves the pack: every player who joins downloads it.

## Cost

Prices in December 2026, from the services' pricing pages and resellers;
check them before buying:

- **Meshy API:** a mesh costs 20 credits on the current models (5 on the
  "lite" ones), and texturing it 10 more: about 30 credits for one textured
  model. Credits are prepaid with a subscription.
- **Tripo API:** about 30 to 50 credits for a textured model, depending on
  settings. Resellers quote about $0.15 to $0.60 per model.
- **A model on your own machine** (Hunyuan3D, TRELLIS): nothing per model,
  but it needs a recent GPU with plenty of memory, and the results are
  usually rougher than the paid services. Check each model's licence: they
  differ.

So one generated ship costs well under a dollar. Expect two to four tries to
get a good one (about $1-2) and one to three minutes per try. Rendering with
the kit is free and runs on your machine.

## Not covered yet

- Picking between several candidates (`--candidates 4` writing a contact
  sheet of previews would help).
- Keeping the key for people who don't use a terminal much (a settings file
  in the user's own config folder, never in a repository).
