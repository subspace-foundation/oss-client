"""Pixel-art ships: a 2D sprite turned into a ship sheet. No Blender needed.

    # draw candidates with PixelLab (paid: needs PIXELLAB_API_KEY and --paid)
    python3 pixelship.py --prompt "a purple eggplant fighter" --paid --out eggplant.png

    # build the sheet, GIF and pack from the one you like (free)
    python3 pixelship.py --sprite eggplant-cand-3.png --out eggplant.png --pack eggplant-pack

    # or from any nose-up sprite you drew yourself (free)
    python3 pixelship.py --sprite my-sprite.png --out my-ship.png

See README.md ("Ships from a prompt").
"""
import argparse
import datetime
import json
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import prompts  # noqa: E402
import providers  # noqa: E402
import shipsheet as ss  # noqa: E402
import sprites  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
STOCK_SHIPS = os.path.join(HERE, "..", "..", "assets", "classic", "graphics", "ships.bm2")


def log(msg):
    print(f"[pixelship] {msg}", flush=True)


def parse_args(argv):
    p = argparse.ArgumentParser(
        prog="pixelship.py", description="Turn a 2D ship sprite into a ship sheet, or draw "
        "candidate sprites from a prompt with PixelLab.")
    src = p.add_argument_group("where the ship comes from (one of)")
    src.add_argument("--sprite", help="a nose-up ship image (PNG) to build the sheet from")
    src.add_argument("--prompt", help="describe the ship; draws candidates with PixelLab")
    src.add_argument("--random", action="store_true", help="draw candidates from a random brief")
    gen = p.add_argument_group("drawing candidates")
    gen.add_argument("--paid", action="store_true",
                     help="allow paid calls to PixelLab (each call uses credits)")
    gen.add_argument("--style", default="stock", choices=providers.get("pixellab").STYLES,
                     help="stock: in the stock ships' style, 36 px, a batch per call (default); "
                          "detailed: one 128 px sprite per call")
    gen.add_argument("--candidates", type=int, default=8,
                     help="how many candidates to keep (default 8)")
    gen.add_argument("--batches", type=int, default=1,
                     help="stock style: calls to make, each a different take (default 1)")
    gen.add_argument("--raw-prompt", action="store_true", help="send the words unchanged")
    gen.add_argument("--style-ref", help="a ships sheet (BMP or PNG, 36 px frames) to use as the "
                                         "style instead of the stock ships")
    gen.add_argument("--seed", type=int, help="seed for the random choices")
    out = p.add_argument_group("the sheet")
    out.add_argument("--out", help="the sheet PNG (default: <sprite or prompt>.png)")
    out.add_argument("--frame", type=int, default=36, help="frame size in pixels (default 36)")
    out.add_argument("--turn", type=float, default=0.0,
                     help="degrees to turn the sprite clockwise first, if its nose isn't up")
    out.add_argument("--supersample", type=int, default=8, help="smoothing (default 8)")
    out.add_argument("--palette", type=int, default=0, help="reduce to this many colours")
    out.add_argument("--outline", default=None, help="1-pixel outline colour, e.g. '#101018'")
    out.add_argument("--no-gif", action="store_true", help="don't write the preview GIF")
    out.add_argument("--pack", help="also write a ship pack folder here")
    out.add_argument("--pack-id", help="pack id (default ships.<name>)")
    out.add_argument("--pack-name", help="pack display name")
    out.add_argument("--pack-version", default="1.0.0")
    out.add_argument("--sheet-id", type=int, default=1)
    out.add_argument("--author", action="append", default=[])
    out.add_argument("--license", default=None, help="pack licence, an SPDX id")
    a = p.parse_args(argv)
    if sum(bool(x) for x in (a.sprite, a.prompt, a.random)) != 1:
        p.error("give exactly one of --sprite, --prompt, --random")
    if not ss.MIN_FRAME <= a.frame <= ss.MAX_FRAME:
        p.error(f"--frame must be {ss.MIN_FRAME}-{ss.MAX_FRAME}")
    if not 1 <= a.candidates <= 36:
        p.error("--candidates must be 1-36")
    if not 1 <= a.batches <= 5:
        p.error("--batches must be 1-5")
    if a.style == "detailed" and a.candidates > 8:
        p.error("--style detailed makes one call per candidate: at most 8")
    if not 1 <= a.supersample <= 16 or a.frame * a.supersample > 4096:
        p.error("--supersample must be 1-16, and --frame x --supersample at most 4096")
    return a


def slug(text, limit=40):
    s = "".join(c if c.isalnum() else "-" for c in text.lower())
    s = "-".join(part for part in s.split("-") if part)
    return s[:limit].strip("-") or "ship"


def read_image(path):
    with open(path, "rb") as f:
        data = f.read()
    if data[:2] == b"BM":
        return sprites.read_bmp(data)
    return ss.read_png(data)


def stock_noses(path):
    if not os.path.exists(path):
        raise providers.ProviderError(
            f"the stock ships sheet is not at {path}; give --style-ref with a ships sheet")
    return sprites.stock_noses(read_image(path))


# --- drawing candidates -------------------------------------------------------------


MAX_CANDIDATES = 36
MAX_BATCHES = 5
MAX_DETAILED = 8


def candidate_paths(out, count):
    stem = os.path.splitext(out)[0]
    files = [f"{stem}-candidates.png"]
    for i in range(1, count + 1):
        files += [f"{stem}-cand-{i}.png", f"{stem}-cand-{i}.json"]
    return files


def draw_candidates(a, words):
    pl = providers.get("pixellab")
    if not (1 <= a.candidates <= MAX_CANDIDATES and 1 <= a.batches <= MAX_BATCHES
            and (a.style == "stock" or a.candidates <= MAX_DETAILED)):
        raise providers.ProviderError(
            f"at most {MAX_CANDIDATES} candidates, {MAX_BATCHES} batches, or "
            f"{MAX_DETAILED} detailed calls")
    calls = a.batches if a.style == "stock" else a.candidates
    providers.require_paid(pl, a.paid, calls)
    providers.refuse_existing(*candidate_paths(candidates_out(a, words), a.candidates))
    rng = random.Random(a.seed)
    drawn = []
    briefs = []
    if a.style == "stock":
        noses = stock_noses(a.style_ref or STOCK_SHIPS)
        for b in range(a.batches):
            brief = words if b == 0 or a.raw_prompt else words + prompts.variation(rng)
            brief = prompts.brief_stock(brief, a.raw_prompt)
            briefs.append(brief)
            drawn += pl.draw_stock(brief, prompts.STOCK_STYLE, sprites.pick_refs(noses, rng),
                                   log=log, seed=rng.randrange(2**31))
    else:
        for c in range(a.candidates):
            brief = words if c == 0 or a.raw_prompt else words + prompts.variation(rng)
            brief = prompts.brief_2d(brief, a.raw_prompt)
            briefs.append(brief)
            drawn += pl.draw_detailed(brief, None if a.raw_prompt else prompts.NEGATIVE_2D,
                                      log=log, seed=rng.randrange(2**31))
    chosen = sprites.spread(drawn, a.candidates, rng)
    if not chosen:
        raise providers.ProviderError("none of the drawings was one clean ship; try again")
    return chosen, briefs


def candidates_out(a, words):
    return os.path.abspath(a.out or slug(words) + ".png")


def save_candidates(a, words, chosen, briefs):
    out = candidates_out(a, words)
    stem = os.path.splitext(out)[0]
    meta = {"service": "pixellab", "style": a.style, "prompt": words, "briefs": briefs,
            "date": datetime.date.today().isoformat()}
    paths = []
    for i, s in enumerate(chosen, 1):
        path = f"{stem}-cand-{i}.png"
        ss.write_png(path, s)
        with open(f"{stem}-cand-{i}.json", "x", encoding="utf-8") as f:
            json.dump(meta, f, indent=2)
        paths.append(path)
    sheet = f"{stem}-candidates.png"
    ss.write_png(sheet, sprites.contact_sheet(chosen))
    log(f"wrote {len(chosen)} candidates and {sheet} (numbered from 1)")
    log("pick one and build its sheet, for example:")
    log(f"  python3 pixelship.py --sprite {os.path.relpath(paths[0])} "
        f"--out {os.path.relpath(out)} --pack {os.path.relpath(stem)}-pack")
    return paths


# --- building the sheet ------------------------------------------------------------


def build(a):
    sprite = read_image(a.sprite)
    out = os.path.abspath(a.out or os.path.splitext(a.sprite)[0] + "-sheet.png")
    stem = os.path.splitext(out)[0]
    frames = sprites.turn_frames(sprite, a.frame, a.supersample, turn=a.turn)
    frames = [ss.finish_alpha(f, "crisp") for f in frames]
    if a.palette:
        frames = ss.reduce_palette(frames, a.palette)
    if a.outline:
        rgb = ss.parse_colour(a.outline)
        frames = [ss.outline(f, rgb) for f in frames]
    sheet = ss.assemble(frames)
    ss.write_png(out, sheet)
    log(f"wrote {out} ({sheet.shape[1]}x{sheet.shape[0]}, 40 frames of {a.frame})")
    if not a.no_gif:
        ss.write_gif(stem + ".gif", frames, scale=max(1, 108 // a.frame))
        log(f"wrote {stem}.gif")
    if a.pack:
        name = os.path.basename(stem)
        pack_id = a.pack_id or "ships." + slug(name)
        meta_path = os.path.splitext(a.sprite)[0] + ".json"
        description = None
        if os.path.exists(meta_path):
            with open(meta_path, encoding="utf-8") as f:
                meta = json.load(f)
            description = (f"A ship drawn with {meta.get('service')} ({meta.get('style')} style) "
                           f"on {meta.get('date')} from: {meta.get('prompt')}")
        ss.write_pack(a.pack, pack_id, [(a.sheet_id, slug(name), sheet)], name=a.pack_name,
                      version=a.pack_version, description=description,
                      authors=tuple(a.author) or ("Open SubSpace contributors",),
                      license_id=a.license)
        log(f"wrote pack folder {os.path.abspath(a.pack)} ({pack_id}); next: oss-pack pack {a.pack}")
        if description:
            log("check the service's terms for your plan before a zone serves this pack")
    return out


def main(argv=None):
    a = parse_args(sys.argv[1:] if argv is None else argv)
    try:
        if a.sprite:
            return build(a)
        words = a.prompt or prompts.random_brief(random.Random(a.seed))
        if a.random:
            log(f"brief: {words}")
        chosen, briefs = draw_candidates(a, words)
        return save_candidates(a, words, chosen, briefs)
    except (providers.ProviderError, ValueError, OSError) as e:
        print(f"[pixelship] error: {e}", file=sys.stderr, flush=True)
        sys.exit(2)


if __name__ == "__main__":
    main()
