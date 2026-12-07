//! The lobby's pictures, painted on the CPU into RGBA images: the scene behind
//! everything, each zone's cover, and the panels and buttons.
//!
//! All of it is drawn in code, from a seed, so it is the project's own work and
//! needs nothing from a zone: a zone's cover is painted from a hash of its name,
//! so every zone has its own picture and the same one every time. Images are
//! made at the size they are shown at, because the renderer samples to the
//! nearest pixel; the slow part (the nebula) is worked out at a fraction of that
//! size and smoothed up.

use std::f32::consts::PI;

/// An image: `width` x `height` RGBA8, straight alpha, rows top to bottom.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// FNV-1a, 32 bits: the hash a zone's cover is chosen by.
pub fn hash(s: &str) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for b in s.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    h
}

/// A small deterministic generator (xorshift32).
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    /// 0 to 1.
    pub fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// Smooth value noise over a 256 x 256 lattice, summed in octaves.
struct Noise {
    table: Vec<f32>,
}

impl Noise {
    fn new(seed: u32) -> Self {
        let mut r = Rng::new(seed.wrapping_mul(2_654_435_761).wrapping_add(1));
        Self {
            table: (0..256 * 256).map(|_| r.next()).collect(),
        }
    }

    fn at(&self, x: i32, y: i32) -> f32 {
        self.table[(((y & 255) << 8) | (x & 255)) as usize]
    }

    fn smooth(&self, x: f32, y: f32) -> f32 {
        let (xi, yi) = (x.floor(), y.floor());
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let (xf, yf) = (s(x - xi), s(y - yi));
        let (xi, yi) = (xi as i32, yi as i32);
        let (a, b) = (self.at(xi, yi), self.at(xi + 1, yi));
        let (c, d) = (self.at(xi, yi + 1), self.at(xi + 1, yi + 1));
        a + (b - a) * xf + (c - a) * yf + (a - b - c + d) * xf * yf
    }

    fn fbm(&self, x: f32, y: f32, octaves: u32) -> f32 {
        let (mut v, mut amp, mut f) = (0.0, 0.5, 1.0);
        for _ in 0..octaves {
            v += amp * self.smooth(x * f, y * f);
            f *= 2.03;
            amp *= 0.5;
        }
        v
    }
}

type Rgb = [f32; 3];

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// The colours a scene is painted in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    deep: Rgb,
    mid: Rgb,
    glow: Rgb,
    warm: Rgb,
    /// The planet: its night side, its middle, its lit edge.
    planet: [Rgb; 3],
}

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    [r as f32, g as f32, b as f32]
}

/// Teal, amber, violet, steel, rose and moss.
pub const PALETTES: [Palette; 6] = [
    Palette {
        deep: rgb(4, 8, 16),
        mid: rgb(10, 52, 70),
        glow: rgb(70, 224, 238),
        warm: rgb(245, 185, 74),
        planet: [rgb(12, 30, 44), rgb(40, 110, 130), rgb(150, 235, 240)],
    },
    Palette {
        deep: rgb(10, 6, 6),
        mid: rgb(70, 32, 18),
        glow: rgb(245, 185, 74),
        warm: rgb(255, 120, 80),
        planet: [rgb(30, 14, 10), rgb(150, 70, 30), rgb(255, 200, 120)],
    },
    Palette {
        deep: rgb(8, 6, 16),
        mid: rgb(44, 26, 74),
        glow: rgb(160, 130, 255),
        warm: rgb(70, 224, 238),
        planet: [rgb(18, 14, 36), rgb(90, 70, 150), rgb(210, 200, 255)],
    },
    Palette {
        deep: rgb(6, 8, 12),
        mid: rgb(30, 40, 58),
        glow: rgb(170, 190, 220),
        warm: rgb(70, 224, 238),
        planet: [rgb(14, 18, 26), rgb(70, 86, 110), rgb(220, 230, 240)],
    },
    Palette {
        deep: rgb(12, 5, 9),
        mid: rgb(74, 22, 40),
        glow: rgb(255, 120, 140),
        warm: rgb(245, 185, 74),
        planet: [rgb(30, 10, 18), rgb(150, 50, 70), rgb(255, 190, 200)],
    },
    Palette {
        deep: rgb(4, 10, 8),
        mid: rgb(18, 56, 40),
        glow: rgb(120, 230, 170),
        warm: rgb(245, 185, 74),
        planet: [rgb(10, 26, 20), rgb(50, 120, 90), rgb(190, 245, 215)],
    },
];

/// The steel palette, the scene behind the lobby.
pub const STEEL: usize = 3;

/// A planet, in the scene's own units (0 to 1 across its width).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Planet {
    pub x: f32,
    pub y: f32,
    pub r: f32,
}

/// A ship (the delta), in the scene's units, pointing `rot` radians from up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ship {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub rot: f32,
}

/// What a scene holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scene {
    pub palette: usize,
    pub seed: u32,
    /// How fine the nebula is.
    pub freq: f32,
    pub planet: Option<Planet>,
    pub ship: Option<Ship>,
}

impl Scene {
    /// The cover for a zone, from its name: the same name always gives the same
    /// picture.
    pub fn for_zone(name: &str) -> Self {
        let h = hash(name);
        let mut r = Rng::new(h);
        let palette = (h % PALETTES.len() as u32) as usize;
        let seed = h % 997 + 1;
        let freq = 2.2 + r.next() * 1.6;
        // Laid out for a 176 x 232 cover, as fractions of its width.
        let planet = Planet {
            x: (20.0 + r.next() * 140.0) / 176.0,
            y: (150.0 + r.next() * 80.0) / 176.0,
            r: (45.0 + r.next() * 45.0) / 176.0,
        };
        let ship = (r.next() > 0.25).then(|| Ship {
            x: (40.0 + r.next() * 100.0) / 176.0,
            y: (95.0 + r.next() * 55.0) / 176.0,
            size: (8.0 + r.next() * 6.0) / 176.0,
            rot: (r.next() - 0.5) * 1.8,
        });
        Self {
            palette,
            seed,
            freq,
            planet: Some(planet),
            ship,
        }
    }
}

/// An RGB canvas being painted, 0 to 255 a channel.
struct Paint {
    w: usize,
    h: usize,
    px: Vec<Rgb>,
}

impl Paint {
    fn blend(&mut self, x: usize, y: usize, c: Rgb, a: f32) {
        if x < self.w && y < self.h && a > 0.0 {
            let p = &mut self.px[y * self.w + x];
            *p = mix(*p, c, a);
        }
    }

    fn add(&mut self, x: usize, y: usize, c: Rgb, a: f32) {
        if x < self.w && y < self.h && a > 0.0 {
            let p = &mut self.px[y * self.w + x];
            for k in 0..3 {
                p[k] = (p[k] + c[k] * a).min(255.0);
            }
        }
    }

    fn rgba(&self, alpha: impl Fn(usize, usize) -> f32) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.w * self.h * 4);
        for y in 0..self.h {
            for x in 0..self.w {
                let p = self.px[y * self.w + x];
                out.extend_from_slice(&[
                    p[0].clamp(0.0, 255.0) as u8,
                    p[1].clamp(0.0, 255.0) as u8,
                    p[2].clamp(0.0, 255.0) as u8,
                    (alpha(x, y).clamp(0.0, 1.0) * 255.0) as u8,
                ]);
            }
        }
        out
    }
}

/// Paints `scene` at `w` x `h` pixels. `coarse` is how many pixels across one
/// step of the nebula covers (it is smoothed up from there).
fn paint_scene(scene: &Scene, w: usize, h: usize, coarse: usize) -> Paint {
    let pal = PALETTES[scene.palette % PALETTES.len()];
    let (n1, n2) = (
        Noise::new(scene.seed),
        Noise::new(scene.seed.wrapping_mul(7).wrapping_add(3)),
    );
    let coarse = coarse.max(1);
    let (cw, ch) = (w.div_ceil(coarse) + 1, h.div_ceil(coarse) + 1);
    let fx = scene.freq;
    let mut low = vec![[0.0f32; 3]; cw * ch];
    for y in 0..ch {
        for x in 0..cw {
            let (u, v) = (
                (x * coarse) as f32 / w as f32,
                (y * coarse) as f32 / h as f32,
            );
            let warp = n2.fbm(u * 2.0, v * 2.0, 3);
            let n = n1.fbm(u * fx + warp * 1.6, v * fx * 0.8 + warp, 6);
            let n_2 = n2.fbm(u * fx * 2.2 + 4.0, v * fx * 2.2, 4);
            let mut c = mix(pal.deep, pal.mid, (n - 0.38) * 2.4);
            c = mix(c, pal.glow, ((n - 0.62) * 3.2).clamp(0.0, 1.0) * 0.55);
            c = mix(
                c,
                pal.warm,
                ((n_2 - 0.68) * 4.0).clamp(0.0, 1.0) * 0.25 * (1.0 - v),
            );
            let vig = (1.0 - ((u - 0.5).hypot(v - 0.45)) * 1.15).clamp(0.0, 1.0);
            let k = 0.35 + 0.65 * vig;
            low[y * cw + x] = [c[0] * k, c[1] * k, c[2] * k];
        }
    }
    // Smoothed up to full size.
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let fy = y as f32 / coarse as f32;
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        for x in 0..w {
            let fx = x as f32 / coarse as f32;
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let at = |xx: usize, yy: usize| low[yy.min(ch - 1) * cw + xx.min(cw - 1)];
            let top = mix(at(x0, y0), at(x0 + 1, y0), tx);
            let bottom = mix(at(x0, y0 + 1), at(x0 + 1, y0 + 1), tx);
            px.push(mix(top, bottom, ty));
        }
    }
    let mut p = Paint { w, h, px };
    let mut r = Rng::new(scene.seed.wrapping_add(11));

    // Stars, and a few that glow.
    for _ in 0..(w * h / 900) {
        let (x, y, s) = (r.next() * w as f32, r.next() * h as f32, r.next());
        let a = 0.25 + s * 0.6;
        let size = if s > 0.96 { 2 } else { 1 };
        for dy in 0..size {
            for dx in 0..size {
                p.blend(x as usize + dx, y as usize + dy, [230.0, 240.0, 255.0], a);
            }
        }
    }
    let unit = w as f32;
    for _ in 0..(w * h / 40_000).max(1) {
        let (x, y) = (r.next() * w as f32, r.next() * h as f32);
        let rad = (unit / 22.0).clamp(4.0, 16.0);
        glow(&mut p, x, y, rad, pal.glow, 0.5);
    }

    if let Some(pl) = scene.planet {
        planet(
            &mut p,
            &pal,
            pl.x * unit,
            pl.y * unit,
            pl.r * unit,
            scene.seed,
        );
    }
    if let Some(s) = scene.ship {
        ship(&mut p, &pal, s.x * unit, s.y * unit, s.size * unit, s.rot);
    }
    p
}

fn glow(p: &mut Paint, cx: f32, cy: f32, rad: f32, colour: Rgb, strength: f32) {
    let (x0, x1) = ((cx - rad).max(0.0) as usize, (cx + rad) as usize);
    let (y0, y1) = ((cy - rad).max(0.0) as usize, (cy + rad) as usize);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = (x as f32 - cx).hypot(y as f32 - cy) / rad;
            if d < 1.0 {
                let a = (1.0 - d).powi(2) * strength;
                p.add(x, y, colour, a * 0.5);
                if d < 0.2 {
                    p.add(x, y, [255.0, 255.0, 255.0], (0.2 - d) * 4.0);
                }
            }
        }
    }
}

fn planet(p: &mut Paint, pal: &Palette, cx: f32, cy: f32, rad: f32, seed: u32) {
    let bands = Noise::new(seed.wrapping_add(99));
    let (x0, x1) = (
        (cx - rad * 1.3).max(0.0) as usize,
        (cx + rad * 1.3) as usize,
    );
    let (y0, y1) = (
        (cy - rad * 1.3).max(0.0) as usize,
        (cy + rad * 1.3) as usize,
    );
    let [night, middle, lit] = pal.planet;
    for y in y0..=y1.min(p.h.saturating_sub(1)) {
        for x in x0..=x1.min(p.w.saturating_sub(1)) {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let d = dx.hypot(dy);
            if d <= rad {
                // Lit from the top left.
                let l = ((dx + rad * 0.45).hypot(dy + rad * 0.5) / (rad * 1.05)).clamp(0.0, 1.0);
                let mut c = if l < 0.35 {
                    mix(lit, middle, l / 0.35)
                } else {
                    mix(middle, night, (l - 0.35) / 0.65)
                };
                // Faint bands of weather.
                let band = bands.fbm(0.0, (dy / rad) * 3.0 + 1.0, 4);
                c = if band > 0.5 {
                    mix(c, [255.0; 3], 0.11)
                } else {
                    mix(c, [0.0; 3], 0.13)
                };
                // Its night side.
                let s = ((dx - rad * 0.3).hypot(dy - rad * 0.3) / (rad * 1.4)).clamp(0.0, 1.0);
                let shadow = (1.0 - s / 0.6).clamp(0.0, 1.0) * 0.5 + (1.0 - s) * 0.35;
                c = mix(c, [0.0; 3], shadow);
                // Soft at the edge.
                let edge = (rad - d).clamp(0.0, 1.0);
                p.blend(x, y, c, edge);
                // The rim, lit on the upper left.
                let angle = dy.atan2(dx);
                if (rad - d) < 2.0 && (angle < -0.25 * PI || angle > 0.95 * PI) {
                    p.blend(x, y, lit, 0.55 * (1.0 - (rad - d) / 2.0));
                }
            } else if d < rad * 1.25 {
                // Atmosphere.
                let a = (1.0 - (d - rad) / (rad * 0.25)) * 0.22;
                p.add(x, y, pal.glow, a * 0.5);
            }
        }
    }
}

/// The delta, with an engine plume behind it.
fn ship(p: &mut Paint, pal: &Palette, cx: f32, cy: f32, s: f32, rot: f32) {
    let (sin, cos) = rot.sin_cos();
    let reach = s * 3.4;
    let (x0, x1) = ((cx - reach).max(0.0) as usize, (cx + reach) as usize);
    let (y0, y1) = ((cy - reach).max(0.0) as usize, (cy + reach) as usize);
    let hull = [
        (0.0, -s),
        (s * 0.62, s * 0.82),
        (0.0, s * 0.5),
        (-s * 0.62, s * 0.82),
    ];
    // The hull is not convex at its notch, so it is tested as two triangles.
    let in_hull = |px: f32, py: f32| {
        let tri = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
            let d1 = (px - b.0) * (a.1 - b.1) - (a.0 - b.0) * (py - b.1);
            let d2 = (px - c.0) * (b.1 - c.1) - (b.0 - c.0) * (py - c.1);
            let d3 = (px - a.0) * (c.1 - a.1) - (c.0 - a.0) * (py - a.1);
            let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
            let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
            !(neg && pos)
        };
        tri(hull[0], hull[1], hull[2]) || tri(hull[0], hull[2], hull[3])
    };
    for y in y0..=y1.min(p.h.saturating_sub(1)) {
        for x in x0..=x1.min(p.w.saturating_sub(1)) {
            // Back into the ship's frame.
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let (lx, ly) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            // The plume: a narrowing streak behind the notch.
            if ly > s * 0.6 && ly < s * 3.2 {
                let t = (ly - s * 0.6) / (s * 2.6);
                let half = s * 0.18 * (1.0 - t);
                if lx.abs() < half {
                    let c = if t < 0.15 {
                        mix([255.0; 3], pal.glow, t / 0.15)
                    } else {
                        pal.glow
                    };
                    p.add(x, y, c, (1.0 - t) * 0.7);
                }
            }
            if in_hull(lx, ly) {
                // Brushed metal, split down the spine.
                let f = (lx / s + 1.0) / 2.0;
                let c = if f < 0.5 {
                    mix(rgb(26, 36, 51), rgb(201, 214, 230), f / 0.5)
                } else {
                    mix(rgb(93, 111, 134), rgb(20, 27, 38), (f - 0.5) / 0.5)
                };
                p.blend(x, y, c, 1.0);
            }
        }
    }
}

/// A zone's cover, `w` x `h`: its scene, with paper grain, a gloss, the spine's
/// shadow and worn edges, and darker towards the foot where the text goes.
pub fn cover(name: &str, w: u32, h: u32) -> Image {
    let (wu, hu) = (w.max(1) as usize, h.max(1) as usize);
    let mut p = paint_scene(&Scene::for_zone(name), wu, hu, 2);
    let grain = Noise::new(hash(name) ^ 0x5eed);
    for y in 0..hu {
        for x in 0..wu {
            let (u, v) = (x as f32 / wu as f32, y as f32 / hu as f32);
            let i = y * wu + x;
            let mut c = p.px[i];
            // Grain and fibre.
            let g = grain.smooth(x as f32 * 0.9, y as f32 * 0.9) - 0.5;
            let fibre = grain.smooth(x as f32 * 0.02 + 17.0, y as f32 * 0.6) - 0.5;
            for k in &mut c {
                *k = (*k + g * 14.0 + fibre * 10.0).max(0.0);
            }
            // A band of gloss across it.
            let gl = u * 0.9 + (1.0 - v) * 0.42 - 0.62;
            if gl.abs() < 0.1 {
                c = mix(c, [255.0; 3], (0.1 - gl.abs()) * 1.0);
            }
            // The spine, down the left edge.
            let spine = 10.0 * w as f32 / 176.0;
            if (x as f32) < spine {
                let t = x as f32 / spine;
                c = mix(c, [0.0; 3], (1.0 - t) * 0.5);
            }
            // Worn, dark edges.
            let edge = (x.min(wu - 1 - x).min(y).min(hu - 1 - y)) as f32;
            let reach = 18.0 * w as f32 / 176.0;
            if edge < reach {
                c = mix(c, [0.0; 3], (1.0 - edge / reach).powi(2) * 0.55);
            }
            if edge < 1.0 {
                c = mix(c, [0.0; 3], 0.6);
            }
            p.px[i] = c;
        }
    }
    Image {
        width: w,
        height: h,
        rgba: p.rgba(|_, _| 1.0),
    }
}

/// The scene behind the lobby, `w` x `h`, darkened at the sides and the foot
/// so the panels and text over it read.
pub fn backdrop(w: u32, h: u32) -> Image {
    let (wu, hu) = (w.max(1) as usize, h.max(1) as usize);
    let scene = Scene {
        palette: STEEL,
        seed: 5,
        freq: 2.6,
        planet: Some(Planet {
            x: 1040.0 / 1280.0,
            y: 840.0 / 1280.0,
            r: 440.0 / 1280.0,
        }),
        ship: Some(Ship {
            x: 1010.0 / 1280.0,
            y: 240.0 / 1280.0,
            size: 34.0 / 1280.0,
            rot: 0.55,
        }),
    };
    let mut p = paint_scene(&scene, wu, hu, 4);
    let ground = rgb(6, 7, 11);
    for y in 0..hu {
        for x in 0..wu {
            let (u, v) = (x as f32 / wu as f32, y as f32 / hu as f32);
            // Dark at the left and right, lighter through the middle.
            let side = if u < 0.24 {
                0.9 - (u / 0.24) * 0.45
            } else if u < 0.55 {
                0.45 - ((u - 0.24) / 0.31) * 0.15
            } else if u < 0.76 {
                0.3 + ((u - 0.55) / 0.21) * 0.5
            } else {
                0.8
            };
            // And dark at the foot.
            let foot = if v > 0.5 {
                ((v - 0.5) / 0.5) * 0.92
            } else {
                0.0
            };
            let i = y * wu + x;
            p.px[i] = mix(p.px[i], ground, 1.0 - (1.0 - side) * (1.0 - foot));
        }
    }
    Image {
        width: w,
        height: h,
        rgba: p.rgba(|_, _| 1.0),
    }
}

/// How a panel is finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Finish {
    /// Heavy card stock: the rail, the pilot panel, the play bar.
    Mat,
    /// A box sunk into the panel: a field, a picker.
    Well,
    /// The Fly button: the accent, in a polished metal rim.
    Accent,
    /// A key cap.
    Key,
    /// The faint lift of a chosen nav line or ship.
    Lit,
}

const ACCENT_HI: Rgb = rgb(220, 220, 255);
const ACCENT_LO: Rgb = rgb(127, 127, 224);

/// A panel `w` x `h` with rounded corners of `radius`, finished as `finish`.
pub fn panel(finish: Finish, w: u32, h: u32, radius: f32) -> Image {
    let (wu, hu) = (w.max(1) as usize, h.max(1) as usize);
    let fibre = Noise::new(4);
    let mut px = Vec::with_capacity(wu * hu);
    for y in 0..hu {
        for x in 0..wu {
            let v = y as f32 / (hu.max(2) - 1) as f32;
            let c = match finish {
                Finish::Mat => {
                    let base = if v < 0.6 {
                        mix(rgb(23, 28, 40), rgb(14, 18, 26), v / 0.6)
                    } else {
                        mix(rgb(14, 18, 26), rgb(11, 14, 20), (v - 0.6) / 0.4)
                    };
                    let f = fibre.smooth(x as f32 * 0.012 * 4.0, y as f32 * 0.55) - 0.5;
                    let m = fibre.fbm(x as f32 * 0.02 + 50.0, y as f32 * 0.02, 4) - 0.5;
                    let mut c = base;
                    for k in &mut c {
                        *k = (*k + f * 10.0 + m * 10.0).max(0.0);
                    }
                    c
                }
                Finish::Well => mix(rgb(9, 11, 16), rgb(14, 17, 24), v),
                Finish::Accent => {
                    if v < 0.46 {
                        mix(ACCENT_HI, rgb(181, 181, 255), v / 0.46)
                    } else if v < 0.54 {
                        mix(rgb(181, 181, 255), ACCENT_LO, (v - 0.46) / 0.08)
                    } else {
                        mix(ACCENT_LO, rgb(181, 181, 255), (v - 0.54) / 0.46)
                    }
                }
                Finish::Key => mix(rgb(244, 246, 249), rgb(181, 188, 198), v),
                Finish::Lit => mix(rgb(181, 181, 255), rgb(181, 181, 255), v),
            };
            px.push(c);
        }
    }
    let mut p = Paint { w: wu, h: hu, px };
    // Edges: a lit top, a dark foot, and for the accent a metal rim.
    for y in 0..hu {
        for x in 0..wu {
            let d = corner_distance(x, y, wu, hu, radius);
            let i = y * wu + x;
            match finish {
                Finish::Mat => {
                    if y == 0 {
                        p.px[i] = mix(p.px[i], rgb(220, 235, 255), 0.09);
                    }
                    if y + 2 >= hu {
                        p.px[i] = mix(p.px[i], [0.0; 3], 0.45);
                    }
                    if d < 1.0 {
                        p.px[i] = mix(p.px[i], [0.0; 3], 0.7);
                    }
                }
                Finish::Well => {
                    // Shadowed along the top inside edge.
                    if y < 3 {
                        p.px[i] = mix(p.px[i], [0.0; 3], 0.5 - y as f32 * 0.15);
                    }
                    if y + 1 == hu {
                        p.px[i] = mix(p.px[i], [255.0; 3], 0.05);
                    }
                }
                Finish::Accent => {
                    if d < 2.0 {
                        let v = y as f32 / hu as f32;
                        let metal = if v < 0.48 {
                            mix(rgb(241, 244, 248), rgb(141, 150, 163), v / 0.48)
                        } else if v < 0.52 {
                            rgb(59, 66, 77)
                        } else {
                            mix(rgb(59, 66, 77), rgb(195, 201, 210), (v - 0.52) / 0.48)
                        };
                        p.px[i] = metal;
                    } else if y < 3 {
                        p.px[i] = mix(p.px[i], [255.0; 3], 0.3);
                    }
                }
                Finish::Key => {
                    if y + 2 >= hu {
                        p.px[i] = mix(p.px[i], [0.0; 3], 0.25);
                    }
                }
                Finish::Lit => {}
            }
        }
    }
    let alpha = |x: usize, y: usize| {
        let edge = corner_distance(x, y, wu, hu, radius).min(1.0);
        let base = match finish {
            Finish::Lit => 0.13 - 0.07 * (y as f32 / hu as f32),
            Finish::Well => 0.85,
            _ => 1.0,
        };
        edge * base
    };
    Image {
        width: w,
        height: h,
        rgba: p.rgba(alpha),
    }
}

/// How far inside a rounded rectangle a pixel is, from its nearest edge: 0 at
/// the edge, negative outside.
fn corner_distance(x: usize, y: usize, w: usize, h: usize, radius: f32) -> f32 {
    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
    let (w, h) = (w as f32, h as f32);
    let r = radius.min(w / 2.0).min(h / 2.0);
    let cx = fx.clamp(r, w - r);
    let cy = fy.clamp(r, h - r);
    let straight = fx.min(w - fx).min(fy).min(h - fy);
    if (fx - cx).abs() > 0.0 && (fy - cy).abs() > 0.0 {
        r - (fx - cx).hypot(fy - cy)
    } else {
        straight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_has_the_same_cover_every_time_and_another_zone_another() {
        let a = cover("Halcyon Drift", 60, 80);
        let b = cover("Halcyon Drift", 60, 80);
        let c = cover("Iron Lattice", 60, 80);
        assert!(a.rgba == b.rgba, "the same name, the same picture");
        assert!(a.rgba != c.rgba, "another name, another picture");
        assert_eq!(a.rgba.len(), 60 * 80 * 4);
        assert!(a.rgba.chunks(4).all(|p| p[3] == 255), "covers are opaque");
    }

    #[test]
    fn covers_spread_over_the_palettes() {
        // Thirty invented names use every palette, so a list of zones is not
        // all one colour.
        let mut seen = [false; PALETTES.len()];
        for i in 0..30 {
            seen[Scene::for_zone(&format!("Zone {i}")).palette] = true;
        }
        assert!(seen.iter().all(|&s| s), "{seen:?}");
    }

    #[test]
    fn a_cover_is_a_picture_not_a_flat_colour() {
        let c = cover("Kestrel Basin", 88, 116);
        let lum: Vec<u32> = c
            .rgba
            .chunks(4)
            .map(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]))
            .collect();
        let (lo, hi) = (lum.iter().min().unwrap(), lum.iter().max().unwrap());
        assert!(hi - lo > 200, "range {lo}..{hi}");
    }

    #[test]
    fn panels_are_rounded_and_the_backdrop_is_dark_at_the_foot() {
        let p = panel(Finish::Mat, 40, 30, 6.0);
        assert_eq!(p.rgba[3], 0, "the corner pixel is outside the curve");
        let mid = (15 * 40 + 20) * 4 + 3;
        assert_eq!(p.rgba[mid], 255, "the middle is solid");
        let b = backdrop(64, 36);
        let px = |x: usize, y: usize| {
            let i = (y * 64 + x) * 4;
            u32::from(b.rgba[i]) + u32::from(b.rgba[i + 1]) + u32::from(b.rgba[i + 2])
        };
        let foot: u32 = (20..44).map(|x| px(x, 35)).sum();
        let middle: u32 = (20..44).map(|x| px(x, 12)).sum();
        assert!(foot < middle, "foot {foot}, middle {middle}");
    }

    #[test]
    fn the_hash_is_fnv_1a() {
        assert_eq!(hash(""), 2_166_136_261);
        assert_eq!(hash("a"), 0xe40c_292c);
    }
}
