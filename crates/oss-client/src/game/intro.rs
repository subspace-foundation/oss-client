//! The opening title, played once before the start-up screen.
//!
//! Stars stream past at warp, SUBSPACE comes into focus in machined metal,
//! FOUNDATION types in under it as a line of public chat in the game's own font,
//! the ship drops out of warp, and the start-up screen comes up through it. About
//! four seconds; any key or click skips it.
//!
//! Everything is laid out for a 1280×720 frame and scaled to the window, so it
//! fills the screen at any size. The wordmark is drawn once into a texture
//! ([`super::wordmark`]) and redrawn only when the window changes height.

use super::view::{Canvas, color};
use super::wordmark;
use crate::gfx::Region;
use crate::gfx::{Renderer, TextureId};

/// How long the title runs, in seconds, when nothing skips it.
pub const LENGTH: f32 = 4.2;
/// The line FOUNDATION types out.
const SUBTITLE: &str = "FOUNDATION";
/// How many stars stream past.
const STARS: usize = 900;

struct Star {
    x: f32,
    y: f32,
    z: f32,
    bright: f32,
}

/// The wordmark's texture, made for one window height.
struct Mark {
    texture: TextureId,
    width: u32,
    height: u32,
    ink: (u32, u32, u32, u32),
    for_height: u32,
}

pub struct Intro {
    stars: Vec<Star>,
    mark: Option<Mark>,
    skipped: bool,
}

impl Default for Intro {
    fn default() -> Self {
        Self::new()
    }
}

impl Intro {
    pub fn new() -> Self {
        let mut seed = 99u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let stars = (0..STARS)
            .map(|_| Star {
                x: (next() * 2.0 - 1.0) * 1.4,
                y: (next() * 2.0 - 1.0) * 0.9,
                z: next() + 0.02,
                bright: next(),
            })
            .collect();
        Self {
            stars,
            mark: None,
            skipped: false,
        }
    }

    /// Ends the title now: the start-up screen is all that is drawn from here.
    pub fn skip(&mut self) {
        self.skipped = true;
    }

    /// Whether the title has finished (run its length, or been skipped), at `t`
    /// seconds in.
    pub fn finished(&self, t: f32) -> bool {
        self.skipped || t >= LENGTH
    }

    /// Frees the wordmark's texture. The title is done with it.
    pub fn release(&mut self, r: &mut Renderer) {
        if let Some(m) = self.mark.take() {
            r.free_texture(m.texture);
        }
    }

    /// Draws the title at `t` seconds in, over whatever was drawn before it (the
    /// start-up screen, which shows through as the title hands over to it).
    /// `c` supplies the game's font and a white texel.
    pub fn draw(&mut self, r: &mut Renderer, c: &Canvas, t: f32) {
        if self.finished(t) {
            return;
        }
        let (sw, sh) = r.size();
        let (w, h) = (sw as f32, sh as f32);
        let u = (w / 1280.0).min(h / 720.0);
        let cover = cover(t);
        let (cx, cy) = (w / 2.0, h / 2.0);

        // Deep space under everything.
        r.quad(
            c.atlas,
            c.white,
            0.0,
            0.0,
            w,
            h,
            [0.008, 0.012, 0.024, cover],
        );

        // The stars, each a streak from where it was a moment ago to where it is.
        let (travelled, sp) = (travel(t), speed(t));
        let fade = (t / 0.5).min(1.0);
        let reach = w.max(h) * 0.5 / u;
        for s in &self.stars {
            let z = (s.z - travelled * 0.6).rem_euclid(1.0) + 0.02;
            let project = |z: f32| (cx + s.x / z * 190.0 * u, cy + s.y / z * 190.0 * u);
            let (x, y) = project(z);
            let (x2, y2) = project(z + sp * 0.09);
            if (x - cx).abs() > reach * u + 50.0 || (y - cy).abs() > reach * u + 50.0 {
                continue;
            }
            let a = (1.05 - z).clamp(0.0, 1.0) * fade * (0.4 + 0.6 * s.bright) * cover;
            if a <= 0.01 {
                continue;
            }
            let colour = if s.bright > 0.8 {
                // The public-chat blue, faintly.
                [0.71, 0.71, 1.0, a * 0.6]
            } else {
                [0.88, 0.92, 0.98, a]
            };
            let thick = ((1.1 - z) * 2.2).max(0.6) * u;
            streak(r, c, (x2, y2), (x, y), thick, colour);
        }

        // SUBSPACE: comes into focus, settling from a little too large.
        let height = sh;
        if self.mark.as_ref().is_none_or(|m| m.for_height != height) {
            self.release(r);
            let m = wordmark::render(112.0 * u);
            let texture = r.create_texture(m.width, m.height, &m.rgba);
            self.mark = Some(Mark {
                texture,
                width: m.width,
                height: m.height,
                ink: m.ink,
                for_height: height,
            });
        }
        let a1 = subspace_in(t);
        if let Some(m) = &self.mark
            && a1 > 0.0
        {
            let zoom = 1.22 - 0.22 * a1;
            let (iw, ih) = (m.width as f32 * zoom, m.height as f32 * zoom);
            // The letters, not the image, are centred: the image has room for
            // the shadow below them.
            let ink_cx = (m.ink.0 as f32 + m.ink.2 as f32 / 2.0) * zoom;
            let ink_cy = (m.ink.1 as f32 + m.ink.3 as f32 / 2.0) * zoom;
            let region = Region {
                x: 0,
                y: 0,
                w: m.width,
                h: m.height,
            };
            r.quad(
                m.texture,
                region,
                (cx - ink_cx).round(),
                (330.0 * u + (cy - 360.0 * u) - ink_cy).round(),
                iw.round(),
                ih.round(),
                [1.0, 1.0, 1.0, a1 * cover],
            );
        }

        // FOUNDATION, typed out a letter at a time in the game's font, in the
        // colour public chat is drawn in, each of its pixels a square block.
        let shown = typed(t);
        if shown > 0 && c.font.w > 0 {
            let px = (4.0 * u).round().max(1.0);
            let left = (cx - SUBTITLE.len() as f32 * 8.0 * px / 2.0).round();
            let top = (422.0 * u + (cy - 360.0 * u)).round();
            let (row, tint) = match c.tints {
                Some(t) => (0, t[color::BLUE as usize]),
                None => (color::BLUE, [1.0; 4]),
            };
            let tint = [tint[0], tint[1], tint[2], tint[3] * cover];
            for (i, ch) in SUBTITLE.chars().take(shown).enumerate() {
                let glyph = c.font.frame(8, 12, row * 96 + (ch as u32 - 32));
                r.quad(
                    c.atlas,
                    glyph,
                    left + i as f32 * 8.0 * px,
                    top,
                    8.0 * px,
                    12.0 * px,
                    tint,
                );
            }
        }

        if cover >= 1.0 && t > 0.6 {
            c.text_right(
                r,
                c.view_w - 8.0,
                c.view_h - 16.0,
                color::WHITE,
                "Any key skips",
            );
        }
    }
}

/// A line from `from` to `to`, `thick` pixels wide, drawn as a run of small
/// squares: the renderer draws upright quads only.
fn streak(
    r: &mut Renderer,
    c: &Canvas,
    from: (f32, f32),
    to: (f32, f32),
    thick: f32,
    colour: [f32; 4],
) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt();
    // Squares half their width apart, so the run reads as one line.
    let thick = thick.max(1.0);
    let steps = ((len / (thick * 0.5)).ceil() as usize).clamp(1, 64);
    for k in 0..=steps {
        let f = k as f32 / steps as f32;
        let (x, y) = (from.0 + dx * f, from.1 + dy * f);
        r.quad(
            c.atlas,
            c.white,
            x - thick / 2.0,
            y - thick / 2.0,
            thick,
            thick,
            colour,
        );
    }
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - clamp01(t)).powi(3)
}

fn ease_in_out(t: f32) -> f32 {
    let t = clamp01(t);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// How fast the stars stream past at `t`: a cruise, the jump to warp, warp, and
/// dropping out of it.
fn speed(t: f32) -> f32 {
    if t < 0.4 {
        0.05
    } else if t < 2.6 {
        0.05 + 1.15 * ease_in_out((t - 0.4) / 2.2)
    } else if t < 3.4 {
        1.2
    } else {
        1.2 * (1.0 - ease_in_out((t - 3.4) / 0.6)) + 0.02
    }
}

/// How far the stars have come by `t`: the speed, summed in small steps so a
/// frame drawn at any moment (a screenshot) agrees with a played one.
fn travel(t: f32) -> f32 {
    let dt = 1.0 / 120.0;
    let mut z = 0.0;
    let mut s = 0.0;
    while s < t {
        z += speed(s) * dt;
        s += dt;
    }
    z
}

/// How far SUBSPACE has come into focus at `t`, 0 to 1.
fn subspace_in(t: f32) -> f32 {
    ease_out((t - 1.0) / 0.45)
}

/// How many letters of FOUNDATION are showing at `t`.
fn typed(t: f32) -> usize {
    let a = (t - 1.9) / 0.55;
    let f = clamp01((a - 0.25) / 0.75);
    ((f * SUBTITLE.len() as f32) + 1e-4).floor() as usize
}

/// How much of the screen the title covers at `t`: 1 until the hand-over, then
/// falling to 0 as the start-up screen comes up through it.
pub fn cover(t: f32) -> f32 {
    1.0 - ease_in_out((t - 3.5) / 0.7)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_runs_in_order_subspace_then_foundation_then_the_screen() {
        // Nothing of the words while the stars get going.
        assert_eq!(subspace_in(0.5), 0.0);
        assert_eq!(typed(1.5), 0);
        // SUBSPACE is in before FOUNDATION starts.
        assert!(subspace_in(1.5) > 0.99);
        assert_eq!(typed(2.0), 0);
        // FOUNDATION types one letter after another, and finishes.
        let counts: Vec<usize> = (0..60).map(|i| typed(1.9 + i as f32 * 0.01)).collect();
        assert!(counts.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] <= 1));
        assert_eq!(typed(2.5), SUBTITLE.len());
        // The screen comes through only at the end.
        assert_eq!(cover(3.0), 1.0);
        assert!(cover(3.85) > 0.0 && cover(3.85) < 1.0);
        assert!(cover(LENGTH) < 0.001);
    }

    #[test]
    fn the_stars_speed_up_to_warp_and_drop_out_of_it() {
        assert!(speed(0.2) < 0.1);
        assert!((speed(3.0) - 1.2).abs() < 1e-6);
        assert!(speed(LENGTH) < 0.1);
        assert!(travel(2.0) < travel(3.0));
        assert_eq!(travel(0.0), 0.0);
    }

    #[test]
    fn a_skipped_title_is_finished_at_once() {
        let mut i = Intro::new();
        assert!(!i.finished(0.1));
        i.skip();
        assert!(i.finished(0.1));
        assert!(Intro::new().finished(LENGTH));
    }
}
