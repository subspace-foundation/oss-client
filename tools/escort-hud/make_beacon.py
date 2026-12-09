"""Builds the Escort beacon in Blender and saves it as a .blend for ship-kit.

Run with: blender -b --python make_beacon.py -- OUT.blend [#rrggbb]

The optional colour is the team's: it goes into the lacquer and into the
thin lit lines, so each team gets its own .blend, rendered without
ship-kit's --tint (which recolours base colours only, not light).

An original design made here from code, with no outside assets. A .blend
(not a GLB) keeps the shader node trees: rounded edges from the Bevel node,
brushed and panelled metal from procedural textures, and a lacquered team
colour. Nose along +Y, up +Z.

Industrial space hardware: worn gunmetal and matte dark panels, with colour
only in accents (thin lit team-colour lines, the core's glow, small
indicator lights) and nothing white on its outer edges.

- a teardrop hull of worn gunmetal with a matte armoured deck;
- a thin lit team-colour line round the waist and along the deck's edge;
- a layered core: a faceted crystal glowing mint, in a cage of dark glass
  ribs, set in a machined collar sunk into the deck;
- a segmented ring of dark metal with a lit team-colour track;
- a team-colour chevron light set in the nose, for the heading;
- two side pods with intakes and indicator lights, two short tail fins with
  lit team-colour edges, and an engine housing with vents.
"""
import math
import os
import sys

import bmesh
import bpy

MINT = (0.3, 0.95, 0.7)
AMBER = (1.0, 0.55, 0.12)


def srgb(hexcolour):
    """A '#rrggbb' colour as linear RGB."""
    h = hexcolour.lstrip("#")
    out = []
    for i in (0, 2, 4):
        c = int(h[i:i + 2], 16) / 255.0
        out.append(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4)
    return tuple(out)


# --- materials -----------------------------------------------------------------


def _nodes(name):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    return m, nt, nt.nodes["Principled BSDF"]


def _bevel_normal(nt, bsdf, radius=0.02, bump=None):
    bev = nt.nodes.new("ShaderNodeBevel")
    bev.inputs["Radius"].default_value = radius
    bev.samples = 8
    if bump is not None:
        nt.links.new(bev.outputs["Normal"], bump.inputs["Normal"])
        nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])
    else:
        nt.links.new(bev.outputs["Normal"], bsdf.inputs["Normal"])


def metal(name, color, rough=(0.18, 0.42), scale=18.0, panels=True):
    """Machined metal: roughness from noise, fine panel bumps, rounded edges."""
    m, nt, b = _nodes(name)
    b.inputs["Base Color"].default_value = (*color, 1.0)
    b.inputs["Metallic"].default_value = 0.85
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = scale
    noise.inputs["Detail"].default_value = 6.0
    ramp = nt.nodes.new("ShaderNodeMapRange")
    ramp.inputs["To Min"].default_value = rough[0]
    ramp.inputs["To Max"].default_value = rough[1]
    nt.links.new(noise.outputs["Fac"], ramp.inputs["Value"])
    nt.links.new(ramp.outputs["Result"], b.inputs["Roughness"])
    # wear: convex edges a little lighter and smoother, as if rubbed
    geo = nt.nodes.new("ShaderNodeNewGeometry")
    wear = nt.nodes.new("ShaderNodeMapRange")
    wear.inputs["From Min"].default_value = 0.52
    wear.inputs["From Max"].default_value = 0.6
    nt.links.new(geo.outputs["Pointiness"], wear.inputs["Value"])
    worn = nt.nodes.new("ShaderNodeMix")
    worn.data_type = "RGBA"
    worn.inputs[6].default_value = (*color, 1.0)
    worn.inputs[7].default_value = (*(min(1.0, c * 2.2 + 0.03) for c in color), 1.0)
    nt.links.new(wear.outputs["Result"], worn.inputs[0])
    nt.links.new(worn.outputs[2], b.inputs["Base Color"])
    bump = nt.nodes.new("ShaderNodeBump")
    bump.inputs["Distance"].default_value = 0.004
    if panels:
        vor = nt.nodes.new("ShaderNodeTexVoronoi")
        vor.feature = "DISTANCE_TO_EDGE"
        vor.inputs["Scale"].default_value = 7.0
        edge = nt.nodes.new("ShaderNodeMath")
        edge.operation = "LESS_THAN"
        edge.inputs[1].default_value = 0.025
        nt.links.new(vor.outputs["Distance"], edge.inputs[0])
        inv = nt.nodes.new("ShaderNodeMath")
        inv.operation = "SUBTRACT"
        inv.inputs[0].default_value = 1.0
        nt.links.new(edge.outputs[0], inv.inputs[1])
        nt.links.new(inv.outputs[0], bump.inputs["Height"])
        bump.inputs["Strength"].default_value = 0.35
    else:
        nt.links.new(noise.outputs["Fac"], bump.inputs["Height"])
        bump.inputs["Strength"].default_value = 0.08
    _bevel_normal(nt, b, 0.015, bump)
    return m


def lacquer(name, color):
    """Glossy paint with a clear coat; a plain base colour, so the team
    colour replaces it."""
    m, nt, b = _nodes(name)
    b.inputs["Base Color"].default_value = (*color, 1.0)
    b.inputs["Metallic"].default_value = 0.25
    b.inputs["Roughness"].default_value = 0.3
    b.inputs["Coat Weight"].default_value = 1.0
    b.inputs["Coat Roughness"].default_value = 0.06
    _bevel_normal(nt, b, 0.012)
    return m


def glow(name, color, strength):
    m, nt, b = _nodes(name)
    b.inputs["Base Color"].default_value = (*color, 1.0)
    b.inputs["Emission Color"].default_value = (*color, 1.0)
    b.inputs["Emission Strength"].default_value = strength
    return m


def crystal(name):
    """Faceted crystal: mint in its faces, near white at its edges."""
    m, nt, b = _nodes(name)
    b.inputs["Base Color"].default_value = (0.2, 0.8, 0.6, 1.0)
    b.inputs["Roughness"].default_value = 0.05
    lw = nt.nodes.new("ShaderNodeLayerWeight")
    lw.inputs["Blend"].default_value = 0.35
    mix = nt.nodes.new("ShaderNodeMix")
    mix.data_type = "RGBA"
    mix.inputs[6].default_value = (*MINT, 1.0)
    mix.inputs[7].default_value = (0.55, 1.0, 0.82, 1.0)
    nt.links.new(lw.outputs["Facing"], mix.inputs[0])
    nt.links.new(mix.outputs[2], b.inputs["Emission Color"])
    b.inputs["Emission Strength"].default_value = 2.4
    return m


def glass(name):
    m, nt, b = _nodes(name)
    b.inputs["Base Color"].default_value = (0.04, 0.09, 0.09, 1.0)
    b.inputs["Metallic"].default_value = 0.6
    b.inputs["Roughness"].default_value = 0.08
    b.inputs["Coat Weight"].default_value = 1.0
    b.inputs["Emission Color"].default_value = (*MINT, 1.0)
    b.inputs["Emission Strength"].default_value = 0.25
    return m


# --- geometry ------------------------------------------------------------------


def empty_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def last(name, material, smooth=True):
    ob = bpy.context.object
    ob.name = name
    ob.data.materials.append(material)
    if smooth:
        bpy.ops.object.shade_smooth()
    return ob


def apply(ob):
    bpy.context.view_layer.objects.active = ob
    for mod in list(ob.modifiers):
        bpy.ops.object.modifier_apply(modifier=mod.name)


def subsurf(ob, levels=2):
    mod = ob.modifiers.new("subsurf", "SUBSURF")
    mod.levels = levels
    mod.render_levels = levels
    return ob


def bevel(ob, width=0.02, segments=3):
    mod = ob.modifiers.new("bevel", "BEVEL")
    mod.width = width
    mod.segments = segments
    mod.limit_method = "ANGLE"
    return ob


def cut(ob, cutter):
    mod = ob.modifiers.new(f"cut_{cutter.name}", "BOOLEAN")
    mod.operation = "DIFFERENCE"
    mod.object = cutter
    mod.solver = "EXACT"
    apply(ob)
    bpy.data.objects.remove(cutter)


def taper(v, nose=0.55, length=1.45):
    t = max(0.0, v.y) / length
    v.x *= 1.0 - nose * t * t


def teardrop(name, material, sx, sy, sz, z=0.0, segs=64, rings=32):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=segs, ring_count=rings, radius=1.0)
    ob = last(name, material)
    ob.scale = (sx, sy, sz)
    bpy.ops.object.transform_apply(scale=True)
    for v in ob.data.vertices:
        taper(v.co, length=sy)
        v.co.z += z
    return ob


def loop(name, material, sx, sy, z, minor, segs=96):
    """A tube along the teardrop outline at height z."""
    bpy.ops.mesh.primitive_torus_add(major_radius=1.0, minor_radius=minor,
                                     major_segments=segs, minor_segments=10)
    ob = last(name, material)
    ob.scale = (sx, sy, 1.0)
    bpy.ops.object.transform_apply(scale=True)
    for v in ob.data.vertices:
        taper(v.co, length=sy)
        v.co.z += z
    return ob


def slab(name, pts, z0, z1, material=None):
    """A prism from an XY outline, between z0 and z1."""
    area = sum(x0 * y1 - x1 * y0 for (x0, y0), (x1, y1) in zip(pts, pts[1:] + pts[:1]))
    if area < 0:
        pts = pts[::-1]
    n = len(pts)
    verts = [(x, y, z0) for x, y in pts] + [(x, y, z1) for x, y in pts]
    faces = [list(range(n))[::-1], list(range(n, 2 * n))]
    faces += [[i, (i + 1) % n, n + (i + 1) % n, n + i] for i in range(n)]
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    ob = bpy.data.objects.new(name, me)
    bpy.context.collection.objects.link(ob)
    if material:
        me.materials.append(material)
    return ob


def segmented_ring(name, material, radius, minor, count, gap_deg, z, y):
    bpy.ops.mesh.primitive_torus_add(major_radius=radius, minor_radius=minor,
                                     major_segments=count * 16, minor_segments=14)
    ob = last(name, material)
    ob.scale = (1.0, 1.0, 0.7)
    bpy.ops.object.transform_apply(scale=True)
    bm = bmesh.new()
    bm.from_mesh(ob.data)
    step = 360.0 / count
    doomed = [f for f in bm.faces
              if math.degrees(math.atan2(f.calc_center_median().y,
                                         f.calc_center_median().x)) % step < gap_deg]
    bmesh.ops.delete(bm, geom=doomed, context="FACES")
    bmesh.ops.holes_fill(bm, edges=bm.edges, sides=0)
    bm.to_mesh(ob.data)
    bm.free()
    ob.location = (0, y, z)
    return ob


def build(path, team):
    empty_scene()
    hull_m = metal("hull", (0.035, 0.045, 0.05), rough=(0.22, 0.45))
    deck_m = metal("deck", (0.02, 0.028, 0.03), rough=(0.5, 0.7), scale=30, panels=True)
    steel_m = metal("steel", (0.09, 0.1, 0.105), rough=(0.2, 0.4), scale=60, panels=False)
    dark_m = metal("dark", (0.006, 0.008, 0.009), rough=(0.45, 0.65), panels=False)
    tint_m = lacquer("team_lacquer", tuple(c * 0.55 for c in team))
    seam_m = glow("team_line", team, 2.2)
    light_m = glow("light", MINT, 2.4)
    amber_m = glow("indicator", AMBER, 2.4)
    core_m = crystal("core")
    glass_m = glass("glass")
    CORE = (0.0, -0.12)

    # the hull, and a raised deck on it
    hull = teardrop("hull", hull_m, 1.05, 1.45, 0.3)
    subsurf(hull, 1)
    deck = teardrop("deck", deck_m, 0.84, 1.18, 0.22, z=0.1)
    subsurf(deck, 1)
    apply(deck)
    # seams cut across the deck, and a well for the core
    for i, a in enumerate((240, 300)):
        r = math.radians(a)
        dx, dy = math.cos(r), math.sin(r)
        w = 0.022
        pts = [(CORE[0] + 0.52 * dx - w * dy, CORE[1] + 0.52 * dy + w * dx),
               (CORE[0] + 0.78 * dx - w * dy, CORE[1] + 0.78 * dy + w * dx),
               (CORE[0] + 0.78 * dx + w * dy, CORE[1] + 0.78 * dy - w * dx),
               (CORE[0] + 0.52 * dx + w * dy, CORE[1] + 0.52 * dy - w * dx)]
        cut(deck, slab(f"seamcut{i}", pts, 0.2, 0.6))
        # a glowing strip at the bottom of each seam
        slab(f"seam{i}", [(x, y) for x, y in pts], 0.1, 0.27, seam_m)
    bpy.ops.mesh.primitive_cylinder_add(vertices=64, radius=0.5, depth=0.4)
    well = bpy.context.object
    well.location = (CORE[0], CORE[1], 0.4)
    cut(deck, well)
    bevel(deck, 0.012, 2)

    # lacquered bands: round the waist, and swept along the deck's sides
    loop("rim", steel_m, 1.06, 1.46, 0.0, 0.03)
    loop("band", seam_m, 1.0, 1.4, 0.1, 0.014)
    loop("deck_edge", steel_m, 0.84, 1.18, 0.1, 0.022)
    loop("deck_line", seam_m, 0.8, 1.13, 0.17, 0.01)
    for side in (1, -1):
        pts = [(0.22 * side, 0.72), (0.62 * side, 0.12), (0.7 * side, 0.2), (0.3 * side, 0.82)]
        bevel(slab(f"stripe{side}", pts, 0.26, 0.3, tint_m), 0.01, 2)

    # the heading: a chevron set into the nose
    for side in (1, -1):
        pts = [(0.0, 1.3), (0.46 * side, 0.74), (0.34 * side, 0.68), (0.0, 1.1)]
        bevel(slab(f"chevron_setting{side}", pts, 0.12, 0.24, dark_m), 0.01, 2)
        pts = [(0.0, 1.25), (0.41 * side, 0.75), (0.36 * side, 0.72), (0.0, 1.15)]
        slab(f"chevron{side}", pts, 0.24, 0.265, seam_m)

    # fittings on the back deck: an engine housing with vents and two lamps
    bpy.ops.mesh.primitive_cube_add(size=1.0)
    housing = last("housing", steel_m, smooth=False)
    housing.scale = (0.46, 0.3, 0.1)
    housing.location = (0, -0.98, 0.2)
    bevel(housing, 0.03, 3)
    for i in range(6):
        bpy.ops.mesh.primitive_cube_add(size=1.0)
        vent = last(f"vent{i}", dark_m, smooth=False)
        vent.scale = (0.36, 0.016, 0.03)
        vent.location = (0, -0.88 - 0.04 * i, 0.255)
    for side in (1, -1):
        bpy.ops.mesh.primitive_uv_sphere_add(segments=16, ring_count=8, radius=0.035)
        last(f"deck_lamp{side}", amber_m).location = (0.28 * side, -0.85, 0.27)

    # the core: crystal, glass cage, and a machined collar in the well
    bpy.ops.mesh.primitive_cylinder_add(vertices=64, radius=0.5, depth=0.08)
    collar = last("collar", steel_m)
    collar.location = (CORE[0], CORE[1], 0.25)
    bevel(collar, 0.02, 3)
    bpy.ops.mesh.primitive_cylinder_add(vertices=64, radius=0.42, depth=0.1)
    socket = last("socket", dark_m)
    socket.location = (CORE[0], CORE[1], 0.27)
    bpy.ops.mesh.primitive_torus_add(major_radius=0.36, minor_radius=0.02,
                                     major_segments=64, minor_segments=8)
    last("socket_glow", light_m).location = (CORE[0], CORE[1], 0.32)
    for i in range(8):
        a = math.radians(45 * i + 22.5)
        bpy.ops.mesh.primitive_cube_add(size=1.0)
        bolt = last(f"bolt{i}", steel_m, smooth=False)
        bolt.scale = (0.05, 0.05, 0.03)
        bolt.rotation_euler = (0, 0, a)
        bolt.location = (CORE[0] + 0.46 * math.cos(a), CORE[1] + 0.46 * math.sin(a), 0.3)
        bevel(bolt, 0.008, 2)
    bpy.ops.mesh.primitive_cone_add(vertices=8, radius1=0.2, radius2=0.0, depth=0.36)
    last("core_top", core_m, smooth=False).location = (CORE[0], CORE[1], 0.66)
    bpy.ops.mesh.primitive_cone_add(vertices=8, radius1=0.2, radius2=0.0, depth=0.22)
    bottom = last("core_bottom", core_m, smooth=False)
    bottom.rotation_euler = (math.pi, 0, 0)
    bottom.location = (CORE[0], CORE[1], 0.37)
    for i in range(4):
        bpy.ops.mesh.primitive_torus_add(major_radius=0.31, minor_radius=0.014,
                                         major_segments=64, minor_segments=8)
        rib = last(f"cage{i}", glass_m)
        rib.rotation_euler = (math.pi / 2, 0, math.radians(45 * i))
        rib.location = (CORE[0], CORE[1], 0.56)
    bpy.ops.mesh.primitive_torus_add(major_radius=0.31, minor_radius=0.016,
                                     major_segments=64, minor_segments=8)
    last("cage_belt", glass_m).location = (CORE[0], CORE[1], 0.56)

    # the ring: lacquered segments, a lit inner track, lights in the gaps
    segmented_ring("ring", steel_m, 0.66, 0.085, 6, 9, 0.36, CORE[1])
    bpy.ops.mesh.primitive_torus_add(major_radius=0.66, minor_radius=0.012,
                                     major_segments=96, minor_segments=8)
    last("ring_line", seam_m).location = (CORE[0], CORE[1], 0.425)
    bpy.ops.mesh.primitive_torus_add(major_radius=0.57, minor_radius=0.014,
                                     major_segments=96, minor_segments=8)
    last("ring_track", seam_m).location = (CORE[0], CORE[1], 0.36)
    for i in range(6):
        a = math.radians(60 * i + 4.5)
        bpy.ops.mesh.primitive_uv_sphere_add(segments=16, ring_count=8, radius=0.04)
        last(f"ring_light{i}", light_m if i % 2 else amber_m).location = (
            CORE[0] + 0.66 * math.cos(a), CORE[1] + 0.66 * math.sin(a), 0.36)

    # side pods with intakes, bands and lights
    for side in (1, -1):
        bpy.ops.mesh.primitive_uv_sphere_add(segments=32, ring_count=16, radius=1.0)
        pod = last(f"pod{side}", hull_m)
        pod.scale = (0.19, 0.48, 0.16)
        pod.location = (1.04 * side, -0.32, 0.03)
        bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=0.12, depth=0.1)
        intake = last(f"intake{side}", dark_m)
        intake.rotation_euler = (math.pi / 2, 0, 0)
        intake.location = (1.04 * side, 0.14, 0.04)
        bpy.ops.mesh.primitive_torus_add(major_radius=0.13, minor_radius=0.02,
                                         major_segments=32, minor_segments=8)
        lip = last(f"intake_lip{side}", steel_m)
        lip.rotation_euler = (math.pi / 2, 0, 0)
        lip.location = (1.04 * side, 0.15, 0.04)
        bpy.ops.mesh.primitive_torus_add(major_radius=1.0, minor_radius=0.1,
                                         major_segments=48, minor_segments=10)
        band = last(f"pod_band{side}", tint_m)
        band.rotation_euler = (math.pi / 2, 0, 0)
        band.scale = (0.192, 0.162, 0.3)
        band.location = (1.04 * side, -0.42, 0.03)
        bpy.ops.mesh.primitive_uv_sphere_add(segments=16, ring_count=8, radius=0.05)
        last(f"pod_light{side}", amber_m).location = (1.04 * side, -0.72, 0.15)
        # the pod's strut to the hull
        bpy.ops.mesh.primitive_cube_add(size=1.0)
        strut = last(f"strut{side}", steel_m, smooth=False)
        strut.scale = (0.2, 0.22, 0.05)
        strut.location = (0.88 * side, -0.32, 0.03)
        bevel(strut, 0.015, 2)

    # tail fins with lit edges
    for side in (1, -1):
        pts = [(0.14 * side, -0.95), (0.6 * side, -1.42), (0.52 * side, -1.6), (0.06 * side, -1.32)]
        bevel(slab(f"fin{side}", pts, -0.05, 0.08, hull_m), 0.025, 3)
        pts = [(0.59 * side, -1.42), (0.63 * side, -1.45), (0.55 * side, -1.63), (0.51 * side, -1.6)]
        slab(f"fin_edge{side}", pts, -0.03, 0.07, seam_m)

    bpy.ops.object.select_all(action="DESELECT")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    bpy.ops.wm.save_as_mainfile(filepath=path)
    print(f"wrote the beacon: {path}")


if __name__ == "__main__":
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    build(argv[0] if argv else "beacon.blend", srgb(argv[1] if len(argv) > 1 else "#5ee8b8"))
