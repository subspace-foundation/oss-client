"""Turning a person's words into a brief a generator draws a usable ship from.

Every generator gets the same few things added to what you typed:

- one object, nothing around it (no ground, background, scenery or trails);
- seen the way the game shows ships: from directly above, nose up;
- a shape that still reads at 36 pixels (a broad silhouette, clear colour
  blocks rather than fine detail).

`--raw-prompt` sends your words unchanged. `random_brief` makes up a brief
from a few word lists, for when you just want to see ships.
"""
import random

# --- 3D (text-to-3D services) ---------------------------------------------------

SUFFIX_3D = (
    "Single object: a game spaceship, symmetrical, low-poly with clean painted "
    "textures and clear colour blocks that read from far away. Broad silhouette. "
    "No ground plane, no pedestal, no background, no pilot figure, no text."
)

# --- 2D (pixel-art sprites) -----------------------------------------------------

SUFFIX_2D = (
    "Exactly one spacecraft, alone on a transparent background, one static view. "
    "Clear values, restrained accents, panel seams and colour blocks that read at "
    "36 pixels. A broad silhouette with nose, tail and wings near the edges unless "
    "the brief asks for a slim one. No bloom, grids, scenery, trails or shadows."
)
PLAN_VIEW = (
    " Seen from directly above (a 90-degree overhead plan view): only upward-facing "
    "surfaces, no side walls, no isometric or three-quarter view, no perspective."
)
NOSE_UP = (
    " The nose points straight up to the top edge (12 o'clock) and the tail to the "
    "bottom, centred on the vertical axis."
)
NEGATIVE_2D = (
    "tilted camera, perspective, isometric, three-quarter view, side walls, "
    "banking, several ships, grid of sprites, scenery"
)
# For the "stock" style: the stock ships are the style guide, not the shape.
STOCK_STYLE = (
    "Match only how the reference sprites are rendered: tiny 36-pixel top-down space "
    "shooter art, rich multi-colour shading, bevelled hull panels, a glinting cockpit, "
    "glowing engine exhausts, a crisp dark outline. Do not copy the reference ships' "
    "shapes, wings or layout: invent a new silhouette. Seen from directly above, nose "
    "pointing straight up."
)
ORIGINAL = "An original design, not a copy of the reference ships. "

# --- random briefs --------------------------------------------------------------
# One pick from each list; the lists are wide so batches differ in shape as
# well as paint.

HULLS = (
    "agile interceptor", "heavy gunship", "long-range bomber", "recon scout",
    "armoured assault fighter", "twin-hull fighter", "delta-wing strike craft",
    "forward-swept duelist", "flying-wing raider", "compact turret fighter",
    "racing fighter", "mining tug refitted for combat", "insect-like hunter",
    "manta-shaped glider", "trident-shaped lancer", "ring-hulled oddity",
    "asymmetric hot-rod", "boxy armoured hauler", "needle-nosed sniper craft",
    "crescent-winged corsair", "organic bio-ship", "patched-together junk fighter",
)
WINGS = (
    "swept-back wings", "forward-swept wings", "short stubby wings", "wide delta wings",
    "twin booms", "gull wings", "wingtip cannons", "side engine pods",
    "no wings, just a thick hull", "four small fins in an X", "a ring around the hull",
    "long outrigger pontoons", "one wing longer than the other", "claw-like prongs",
)
ENGINES = (
    "a single large thruster", "twin thrusters", "three thrusters", "four small thrusters",
    "a wide slot exhaust", "engines on long struts",
)
COLOURS = (
    "gunmetal grey with red trim", "olive green with yellow stripes", "deep crimson with silver",
    "royal blue with orange accents", "white and cyan", "desert tan with brown camouflage",
    "purple with gold trim", "black with neon green highlights", "orange and charcoal",
    "teal and copper", "bronze with blue glass", "steel blue with white stripes",
    "rust red with patched panels", "pearl white with pink accents", "jade green with ivory",
    "hazard yellow and black chevrons", "midnight navy with silver",
)
AGAIN = (" Another take on the same brief: keep what it asks for, but build it as a "
         "{hull} with {wings}, a clearly different silhouette.")


def random_brief(rng=None):
    rng = rng or random.Random()
    return (f"A {rng.choice(HULLS)} spaceship with {rng.choice(WINGS)} and "
            f"{rng.choice(ENGINES)}, painted {rng.choice(COLOURS)}.")


def variation(rng=None):
    """Words added to a brief for the 2nd, 3rd... try, so tries differ."""
    rng = rng or random.Random()
    return AGAIN.format(hull=rng.choice(HULLS), wings=rng.choice(WINGS))


def brief_3d(words, raw=False):
    words = " ".join(words.split())
    return words if raw else f"{words.rstrip('.')}. {SUFFIX_3D}"


def brief_2d(words, raw=False):
    words = " ".join(words.split())
    return words if raw else f"Design brief: {words.rstrip('.')}. {SUFFIX_2D}{PLAN_VIEW}{NOSE_UP}"


def brief_stock(words, raw=False):
    words = " ".join(words.split())
    return words if raw else ORIGINAL + words
