//! The SUBSPACE wordmark of the opening title, drawn once into an image.
//!
//! The letters are Michroma (`fonts/michroma`, SIL Open Font License), wide and
//! machined: a gunmetal face that darkens through a horizon line halfway down,
//! horizontal brushing, fine machining lines, a bright edge, a bevel catching a
//! light from the top left, and a drop shadow. All of it is worked out here on
//! the CPU, once per size, so the renderer only ever draws one textured quad.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};

/// The typeface, built into the program so the title needs no file at run time.
pub(crate) const MICHROMA: &[u8] = include_bytes!("../../fonts/michroma/Michroma-Regular.ttf");

/// The word itself.
pub const WORD: &str = "SUBSPACE";

/// A drawn wordmark: straight-alpha RGBA, `width * height * 4` bytes.
pub struct Wordmark {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Where the letters themselves are inside the image (x, y, w, h), apart from
    /// the margin left for the edge and the shadow, so the title can line things
    /// up with the ink rather than the image.
    pub ink: (u32, u32, u32, u32),
}

/// Draws the wordmark with its letters `size` pixels tall (the font's em).
pub fn render(size: f32) -> Wordmark {
    let size = size.max(8.0);
    let font = FontRef::try_from_slice(MICHROMA).expect("the built-in typeface parses");
    let scaled = font.as_scaled(PxScale::from(size));
    // A little more air between the letters than the font sets.
    let spacing = size * 0.036;

    let mut outlines = Vec::new();
    let mut caret = 0.0f32;
    let mut last = None;
    for ch in WORD.chars() {
        let id = scaled.glyph_id(ch);
        if let Some(prev) = last {
            caret += scaled.kern(prev, id);
        }
        let glyph = id.with_scale_and_position(PxScale::from(size), point(caret, scaled.ascent()));
        caret += scaled.h_advance(id) + spacing;
        last = Some(id);
        if let Some(o) = font.outline_glyph(glyph) {
            outlines.push(o);
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for o in &outlines {
        let b = o.px_bounds();
        x0 = x0.min(b.min.x);
        y0 = y0.min(b.min.y);
        x1 = x1.max(b.max.x);
        y1 = y1.max(b.max.y);
    }
    let k = size / 112.0;
    let pad = (size * 0.2).ceil() as i32;
    let shadow_dy = (7.0 * k).round() as i32;
    let ink_w = (x1 - x0).ceil() as i32;
    let ink_h = (y1 - y0).ceil() as i32;
    let w = (ink_w + pad * 2) as usize;
    let h = (ink_h + pad * 2 + shadow_dy) as usize;

    // Coverage of the letters.
    let mut cover = vec![0.0f32; w * h];
    for o in &outlines {
        let b = o.px_bounds();
        let (ox, oy) = (
            (b.min.x - x0).round() as i32 + pad,
            (b.min.y - y0).round() as i32 + pad,
        );
        o.draw(|gx, gy, c| {
            let (px, py) = (ox + gx as i32, oy + gy as i32);
            if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                let i = py as usize * w + px as usize;
                cover[i] = (cover[i] + c).min(1.0);
            }
        });
    }

    // The bright edge: the letters grown by a pixel or two, under the face.
    let edge_r = (1.6 * k).max(1.0);
    let outer = dilate(&cover, w, h, edge_r);
    // The bevel's surface, and the shadow's.
    let bump = blur(&cover, w, h, (1.6 * k).max(1.0) as usize, 2);
    let shade = blur(&outer, w, h, (5.0 * k).max(1.0) as usize, 3);

    let top = pad as f32;
    let ink_hf = ink_h.max(1) as f32;
    let line_every = ((3.0 * k).round() as usize).max(2);
    // A light from the top left, as an SVG distant light at azimuth 225 and
    // elevation 38 degrees; the half vector towards a viewer straight in front.
    let (az, el) = (225f32.to_radians(), 38f32.to_radians());
    let light = [az.cos() * el.cos(), az.sin() * el.cos(), el.sin()];
    let half = normalise([light[0], light[1], light[2] + 1.0]);
    let relief = 3.2;

    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let t = ((y as f32 - top) / ink_hf).clamp(0.0, 1.0);
        let face = gunmetal(t);
        let machined = if y % line_every == 0 { 0.78 } else { 1.0 };
        for x in 0..w {
            let i = y * w + x;
            let a = cover[i];
            let o = outer[i];
            let s = if y as i32 >= shadow_dy {
                shade[(y - shadow_dy as usize) * w + x] * 0.8
            } else {
                0.0
            };
            let alpha = o + s * (1.0 - o);
            if alpha <= 0.0 {
                continue;
            }
            // The face: gunmetal, brushed, lined and lit.
            let grain = 0.5 + 0.25 * brush(x, y, size);
            let mut c = face.map(|v| overlay(v, grain) * machined);
            let at = |dx: i32, dy: i32| {
                let (xx, yy) = (
                    (x as i32 + dx).clamp(0, w as i32 - 1) as usize,
                    (y as i32 + dy).clamp(0, h as i32 - 1) as usize,
                );
                bump[yy * w + xx]
            };
            let n = normalise([
                -relief * (at(1, 0) - at(-1, 0)) * 0.5,
                -relief * (at(0, 1) - at(0, -1)) * 0.5,
                1.0,
            ]);
            let spec = (n[0] * half[0] + n[1] * half[1] + n[2] * half[2])
                .max(0.0)
                .powf(26.0)
                * 1.05;
            c = c.map(|v| (v + 0.75 * spec * a).min(1.0));
            // The edge shows only where the face does not cover it.
            const EDGE: [f32; 3] = [0.851, 0.871, 0.902];
            let lit = [0, 1, 2].map(|j| EDGE[j] * (1.0 - a) + c[j] * a);
            // Over the black of the shadow.
            let col = lit.map(|v| v * o / alpha);
            let p = i * 4;
            rgba[p] = to_u8(col[0]);
            rgba[p + 1] = to_u8(col[1]);
            rgba[p + 2] = to_u8(col[2]);
            rgba[p + 3] = to_u8(alpha);
        }
    }
    Wordmark {
        width: w as u32,
        height: h as u32,
        rgba,
        ink: (pad as u32, pad as u32, ink_w as u32, ink_h as u32),
    }
}

/// The gunmetal face, `t` from the top of the letters (0) to the bottom (1):
/// light steel, darkening to a horizon line just past halfway, then lifting.
fn gunmetal(t: f32) -> [f32; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (0.0, [0x8c, 0x95, 0xa3]),
        (0.48, [0x4b, 0x52, 0x5e]),
        (0.5, [0x2a, 0x2f, 0x37]),
        (1.0, [0x5d, 0x65, 0x72]),
    ];
    let mut i = 0;
    while i + 2 < STOPS.len() && t > STOPS[i + 1].0 {
        i += 1;
    }
    let (ta, ca) = STOPS[i];
    let (tb, cb) = STOPS[i + 1];
    let f = ((t - ta) / (tb - ta).max(1e-6)).clamp(0.0, 1.0);
    [0, 1, 2].map(|j| (ca[j] as f32 + (cb[j] as f32 - ca[j] as f32) * f) / 255.0)
}

/// Brushed-metal grain, -1 to 1: a fresh value every row, drifting slowly along
/// it, the way a brushed sheet catches the light in long thin streaks.
fn brush(x: usize, y: usize, size: f32) -> f32 {
    let cell = (size * 3.5).max(16.0);
    let fx = x as f32 / cell;
    let cx = fx.floor();
    let f = fx - cx;
    let f = f * f * (3.0 - 2.0 * f);
    let a = hash(cx as u32, y as u32);
    let b = hash(cx as u32 + 1, y as u32);
    a + (b - a) * f
}

fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x27d4_eb2d) ^ y.wrapping_mul(0x1656_67b1);
    h ^= h >> 15;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    (h & 0xffff) as f32 / 32767.5 - 1.0
}

fn overlay(base: f32, blend: f32) -> f32 {
    if base < 0.5 {
        2.0 * base * blend
    } else {
        1.0 - 2.0 * (1.0 - base) * (1.0 - blend)
    }
}

fn normalise(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    v.map(|c| c / l)
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The largest value within `r` pixels of each pixel (a round brush).
fn dilate(src: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let ri = r.ceil() as i32;
    let mut out = vec![0.0; src.len()];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let mut m = 0.0f32;
            for dy in -ri..=ri {
                for dx in -ri..=ri {
                    let d = ((dx * dx + dy * dy) as f32).sqrt();
                    if d > r + 0.5 {
                        continue;
                    }
                    let (xx, yy) = (x + dx, y + dy);
                    if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 {
                        continue;
                    }
                    // Soft at the rim, so the edge is antialiased.
                    let weight = (r + 0.5 - d).min(1.0);
                    m = m.max(src[yy as usize * w + xx as usize] * weight);
                }
            }
            out[y as usize * w + x as usize] = m;
        }
    }
    out
}

/// A box blur of radius `r`, `passes` times over (three passes is close to a
/// Gaussian).
fn blur(src: &[f32], w: usize, h: usize, r: usize, passes: usize) -> Vec<f32> {
    let mut a = src.to_vec();
    let mut b = vec![0.0; src.len()];
    let n = (2 * r + 1) as f32;
    for _ in 0..passes {
        for y in 0..h {
            let row = &a[y * w..(y + 1) * w];
            let mut sum: f32 = (0..=r).map(|i| row[i.min(w - 1)]).sum::<f32>() + row[0] * r as f32;
            for x in 0..w {
                b[y * w + x] = sum / n;
                let add = row[(x + r + 1).min(w - 1)];
                let sub = row[x.saturating_sub(r)];
                sum += add - sub;
            }
        }
        for x in 0..w {
            let at = |y: usize| b[y.min(h - 1) * w + x];
            let mut sum: f32 = (0..=r).map(at).sum::<f32>() + at(0) * r as f32;
            for y in 0..h {
                a[y * w + x] = sum / n;
                sum += at(y + r + 1) - at(y.saturating_sub(r));
            }
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(m: &Wordmark, x: u32, y: u32) -> u8 {
        m.rgba[((y * m.width + x) * 4 + 3) as usize]
    }

    #[test]
    fn the_wordmark_is_wide_solid_inside_and_clear_at_its_border() {
        let m = render(112.0);
        assert_eq!(m.rgba.len(), (m.width * m.height * 4) as usize);
        // A wide word: several times as wide as it is tall.
        assert!(m.width > m.height * 4, "{}x{}", m.width, m.height);
        // Clear all round the outside, so the quad has no visible edge.
        for x in 0..m.width {
            assert_eq!(alpha(&m, x, 0), 0);
            assert_eq!(alpha(&m, x, m.height - 1), 0);
        }
        for y in 0..m.height {
            assert_eq!(alpha(&m, 0, y), 0);
            assert_eq!(alpha(&m, m.width - 1, y), 0);
        }
        // And solid somewhere inside the letters.
        let solid = (0..m.width * m.height)
            .filter(|i| m.rgba[(*i * 4 + 3) as usize] == 255)
            .count();
        assert!(solid > 500, "{solid} solid pixels");
        // The ink sits inside the image.
        let (x, y, w, h) = m.ink;
        assert!(x + w <= m.width && y + h <= m.height);
    }

    #[test]
    fn the_wordmark_grows_with_its_size_and_is_the_same_each_time() {
        let small = render(40.0);
        let large = render(80.0);
        assert!(large.width > small.width * 3 / 2);
        assert!(large.ink.3 > small.ink.3 * 3 / 2);
        let again = render(40.0);
        assert!(small.rgba == again.rgba);
    }

    #[test]
    fn the_face_darkens_through_a_horizon_and_lifts_again() {
        let top = gunmetal(0.0)[0];
        let horizon = gunmetal(0.5)[0];
        let bottom = gunmetal(1.0)[0];
        assert!(horizon < top && horizon < bottom);
    }

    #[test]
    fn blurring_keeps_a_flat_image_flat() {
        let flat = vec![0.5; 40 * 30];
        let b = blur(&flat, 40, 30, 3, 2);
        assert!(b.iter().all(|v| (v - 0.5).abs() < 1e-4));
    }
}
