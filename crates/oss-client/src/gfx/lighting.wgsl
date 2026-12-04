// 2D lighting: soft round lights drawn as instanced quads.
//
// The pass runs after the world's surfaces (tiles, walls, asteroids) and before
// shots, ships and explosions, with the blend `src * dst + dst`: it brightens what
// is already drawn in proportion to its own colour, so a wall near a bomb lights
// up while empty black space stays black, and the bomb itself is drawn over it
// unchanged. It can never darken anything.

struct Globals {
    screen: vec2<f32>,
    camera: vec2<f32>,
    scale: f32,
    time: f32,
    background: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct LightIn {
    @location(0) center: vec2<f32>,
    // x: the radius in physical pixels; y: padding.
    @location(1) radius: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct LightOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
};

// The six corners of a quad as two triangles, from the vertex index alone, so the
// pass needs no vertex buffer beyond the instances.
fn corner(i: u32) -> vec2<f32> {
    let x = select(-1.0, 1.0, i == 1u || i == 3u || i == 4u);
    let y = select(-1.0, 1.0, i == 2u || i == 4u || i == 5u);
    return vec2<f32>(x, y);
}

@vertex
fn vs_lit(light: LightIn, @builtin(vertex_index) i: u32) -> LightOut {
    var out: LightOut;
    let c = corner(i);
    let px = light.center + c * light.radius.x;
    let ndc = px / globals.screen * 2.0 - vec2<f32>(1.0, 1.0);
    out.clip = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.local = c;
    out.color = light.color;
    return out;
}

@fragment
fn fs_light(in: LightOut) -> @location(0) vec4<f32> {
    let d2 = dot(in.local, in.local);
    if (d2 >= 1.0) {
        discard;
    }
    let f = (1.0 - d2) * (1.0 - d2);
    return vec4<f32>(in.color.rgb * f, 0.0);
}
