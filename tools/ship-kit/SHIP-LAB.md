# Ship Lab: what a web page for the ship kit would need

Status: a note, not built. The idea is a page on a zone's or a hub's website
where someone types a prompt, sees candidates, picks one, adjusts it and gets
a pack, without installing anything. Everything here is what the kit already
does in a terminal; the open questions are about running it for other
people.

## The flow

1. **Describe.** A text box, a style choice (3D or pixel art), and "Surprise
   me" for a random brief (`prompts.random_brief`).
2. **Candidates.**
   - Pixel art: one call returns a batch, so the first ships show in one to
     five minutes.
   - 3D: each model takes a few minutes. Show progress from the service's
     task status.
3. **Pick and adjust.**
   - Click a candidate to see it turning (the GIF).
   - "Try again" shows a ship unlike the ones already seen
     (`sprites.spread`), and draws the next batch in the background, so the
     wait is short.
   - Adjustments: nose direction (pick which frame is the front, or
     `--nose` / `--turn`), tilt, palette, outline, team colours.
   - Each adjustment is a re-render of the same model or sprite, so it is
     free.
4. **Use it.**
   - Download the sheet, or the pack zip (`oss-pack pack`).
   - For a zone owner: add the pack to an arena and set a ship's
     `[ShipVisual]` line.

## What the server side needs

- **A worker** that runs the kit:
  - Blender headless for 3D: about a minute per sheet with Cycles on a CPU,
    faster with Eevee or a GPU;
  - plain Python for pixel art, which takes under a second per sheet.
- **A job queue** with one render at a time per worker. Results are kept for
  a limited time, then deleted.
- **The keys** held by the server in its environment, never sent to the
  browser. The browser talks only to the site; the site talks to the
  services.
- **Spending limits.** Every generation is a paid call on the site's account,
  so the site needs:
  - accounts (signed-in users only);
  - a per-user daily allowance and a site-wide budget, which stops the
    paid path when it is spent;
  - a minimum gap between calls;
  - a cap on tries per prompt (the kit caps candidates at 8 models or 5
    batches).
  - Re-renders and adjustments are free, so they need no allowance.
- **Moderation.**
  - Prompts and results are shown to other players once a pack is served.
  - Use the services' own moderation where offered (Meshy has a
    `moderation` flag).
  - Keep a log of who generated what, for takedowns.
- **Licences and credit.**
  - Store the service, model, date and prompt with every result (the kit's
    `.json` notes).
  - Put them in the pack description.
  - Show the service's terms for the plan the site uses, before a user
    publishes a pack.
- **Storage.**
  - Generated GLBs, so adjustments don't pay again.
  - Sprites, sheets and packs.
  - A short retention period for things nobody kept.

## What it would reuse

- `providers/`, `prompts.py`, `sprites.py`, `shipsheet.py`: unchanged.
- `shipkit.py` as the render worker, called with `--model` on a stored GLB.
- `oss-pack` to make and validate the zip.

## Open questions

- Which account pays: the site's, or each zone owner's own key, entered once
  and stored by the site encrypted? A shared site key is simpler for players.
  Owner keys spread the cost.
- Is the 3D worker a GPU machine, or CPU with Eevee at lower quality?
- Should picked ships be shared in a public gallery, with likes, for others
  to reuse? That makes licences and moderation matter more.
