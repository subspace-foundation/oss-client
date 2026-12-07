"""From a prompt to model files: the part of `shipkit.py --prompt` that talks
to a text-to-3D service. Plain Python (no Blender), so it can be tested alone.

    models = fetch("a purple eggplant fighter", "meshy", count=3,
                   out_stem="/ships/eggplant", paid=True)
    # -> ["/ships/eggplant-1.glb", "/ships/eggplant-2.glb", "/ships/eggplant-3.glb"]

Each model is kept next to the sheet with a small .json beside it (service,
prompt, date), so the kit can be run again on the GLB without paying again,
and so the pack can say where the model came from.
"""
import datetime
import json
import os
import random

import prompts
import providers


def parse_options(pairs):
    """`key=value` strings -> a dict; values are read as JSON when they can be
    (numbers, true/false, lists), else kept as text."""
    out = {}
    for pair in pairs or ():
        if "=" not in pair:
            raise ValueError(f"--provider-option {pair!r}: use key=value")
        k, v = pair.split("=", 1)
        try:
            out[k.strip()] = json.loads(v)
        except ValueError:
            out[k.strip()] = v
    return out


def model_paths(out_stem, count):
    if count == 1:
        return [out_stem + ".glb"]
    return [f"{out_stem}-{i}.glb" for i in range(1, count + 1)]


def fetch(prompt, provider_name, count, out_stem, paid=False, raw=False, image=None,
          options=None, log=print, seed=None):
    """Asks the service for `count` models and returns their paths. Checks
    the paid opt-in and the key before sending anything."""
    p = providers.get(provider_name)
    if p.KIND != "3d":
        raise providers.ProviderError(
            f"{provider_name} draws 2D sprites; use pixelship.py for it")
    if not prompt and not image:
        raise providers.ProviderError("give --prompt (or --image for hunyuan)")
    if image and provider_name != "hunyuan":
        raise providers.ProviderError(f"--image is for --provider hunyuan; {provider_name} takes --prompt")
    providers.require_paid(p, paid, count)
    providers.api_key(p.NAME, p.KEY_ENV)  # fail early, before any call
    rng = random.Random(seed)
    words = " ".join((prompt or "").split())
    paths = []
    for i, path in enumerate(model_paths(out_stem, count)):
        brief = words if i == 0 or raw or not words else words + prompts.variation(rng)
        brief = prompts.brief_3d(brief, raw) if brief else ""
        log(f"asking {p.NAME} for model {i + 1} of {count}")
        kw = {"log": log}
        if image:
            kw["image"] = image
        p.generate(brief, path, options or {}, **kw)
        with open(os.path.splitext(path)[0] + ".json", "w", encoding="utf-8") as f:
            json.dump({"service": p.NAME, "prompt": words, "brief": brief,
                       "image": os.path.basename(image) if image else None,
                       "date": datetime.date.today().isoformat()}, f, indent=2)
        log(f"saved {path}")
        paths.append(path)
    return paths


def provenance(model_path):
    """A one-line pack description for a generated model, or None."""
    meta = os.path.splitext(model_path)[0] + ".json"
    if not os.path.exists(meta):
        return None
    try:
        with open(meta, encoding="utf-8") as f:
            m = json.load(f)
    except (OSError, ValueError):
        return None
    what = m.get("prompt") or m.get("image") or "a picture"
    return f"A ship rendered from a model made with {m.get('service')} on {m.get('date')} from: {what}"
