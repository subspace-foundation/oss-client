//! What an API 2 pack asks the client to run every frame
//! (`lua-client-api` "Motion", "Particles", "Draw cost"):
//! - keyed elements easing toward where the pack last drew them;
//! - spins and pulses;
//! - particle bursts.
//!
//! The pack's script runs only on ticks and events. Everything here runs per
//! frame at no cost to the script. It is plain arithmetic, tested without a
//! GPU; `packs.rs` turns it into quads.

use std::collections::HashMap;
use std::f64::consts::TAU;

use oss_sandbox::graphics::{Blend, Burst, MAX_PARTICLES, Paint, Style};
use oss_sandbox::{DrawOp, Layer};

/// The values an element is drawn at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub x: f64,
    pub y: f64,
    pub alpha: f64,
    pub scale: f64,
    pub rotate: f64,
}

/// How to draw one shape this frame: moved by (`dx`, `dy`) from where the
/// pack drew it, at this opacity, scale and rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub dx: f64,
    pub dy: f64,
    pub alpha: f64,
    pub scale: f64,
    pub rotate: f64,
    pub blend: Blend,
}

impl Look {
    /// An API 1 shape: as drawn.
    pub const PLAIN: Look = Look {
        dx: 0.0,
        dy: 0.0,
        alpha: 1.0,
        scale: 1.0,
        rotate: 0.0,
        blend: Blend::Normal,
    };
}

/// Where a draw is anchored: what `x` and `y` move.
pub fn anchor(op: &DrawOp) -> (f64, f64) {
    match op {
        DrawOp::Panel { x, y, .. }
        | DrawOp::Text { x, y, .. }
        | DrawOp::Button { x, y, .. }
        | DrawOp::Image { x, y, .. }
        | DrawOp::Rect { x, y, .. } => (*x, *y),
        DrawOp::Line { x1, y1, .. } => (*x1, *y1),
        DrawOp::Widget(w) => w.kind.at(),
    }
}

/// The values a shape was drawn with.
pub fn drawn(op: &DrawOp, style: &Style) -> Shown {
    let (x, y) = anchor(op);
    Shown {
        x,
        y,
        alpha: style.alpha.unwrap_or(1.0),
        scale: style.scale.unwrap_or(1.0),
        rotate: style.rotate.unwrap_or(0.0),
    }
}

/// One frame of `ease`: `shown` moved toward `target`, by the spec's
/// `1 − e^(−3·dt / ease)`.
pub fn ease_step(shown: Shown, target: Shown, ease: f64, dt: f64) -> Shown {
    let k = if ease > 0.0 {
        1.0 - (-3.0 * dt.max(0.0) / ease).exp()
    } else {
        1.0
    };
    let to = |a: f64, b: f64| a + (b - a) * k;
    Shown {
        x: to(shown.x, target.x),
        y: to(shown.y, target.y),
        alpha: to(shown.alpha, target.alpha),
        scale: to(shown.scale, target.scale),
        rotate: to(shown.rotate, target.rotate),
    }
}

/// `pulse`: the value swings from `v` to `p` and back, `rate` times a
/// second, `t` seconds in.
pub fn pulse(v: f64, p: f64, rate: f64, t: f64) -> f64 {
    v + (p - v) * (1.0 - (TAU * rate * t).cos()) / 2.0
}

struct Element {
    shown: Shown,
    /// When it was new, in seconds of the pack clock.
    born: f64,
}

/// A particle of a burst.
#[derive(Clone, Debug, PartialEq)]
pub struct Particle {
    pub layer: Layer,
    pub x: f64,
    pub y: f64,
    vx: f64,
    vy: f64,
    age: f64,
    life: f64,
    scale: (f64, f64),
    alpha: (f64, f64),
    pub color: Paint,
    pub blend: Blend,
    drag: f64,
    gravity: f64,
    pub image: Option<String>,
}

impl Particle {
    /// How far through its life it is, 0 to 1.
    fn progress(&self) -> f64 {
        (self.age / self.life).clamp(0.0, 1.0)
    }

    /// Its scale now.
    pub fn scale(&self) -> f64 {
        let t = self.progress();
        self.scale.0 + (self.scale.1 - self.scale.0) * t
    }

    /// The quad it is drawn as, (x, y, w, h): `size` (the image's, or 4 × 4
    /// for a square) at its scale now, centred on `at`, where it is on screen.
    /// This is the area it charges to the frame's area budget.
    pub fn rect(&self, size: (f32, f32), at: (f32, f32)) -> (f32, f32, f32, f32) {
        let s = self.scale() as f32;
        let (w, h) = (size.0 * s, size.1 * s);
        (at.0 - w / 2.0, at.1 - h / 2.0, w, h)
    }

    /// Its opacity now.
    pub fn alpha(&self) -> f64 {
        let t = self.progress();
        self.alpha.0 + (self.alpha.1 - self.alpha.0) * t
    }

    /// One frame: drag, gravity, then the move.
    fn step(&mut self, dt: f64) {
        let keep = (-self.drag * dt).exp();
        self.vx *= keep;
        self.vy = self.vy * keep + self.gravity * dt;
        self.x += self.vx * dt;
        self.y += self.vy * dt;
        self.age += dt;
    }
}

/// One pack's elements and particles.
pub struct Fx {
    /// Keyed elements, by layer (world, HUD) and key.
    elements: [HashMap<String, Element>; LAYERS],
    /// When each layer's hook last drew, for the spin and pulse of shapes
    /// without a key.
    drawn_at: [f64; LAYERS],
    /// When each layer was last framed, for its `dt`.
    framed_at: [Option<f64>; LAYERS],
    particles: Vec<Particle>,
    rng: u64,
    /// The frame the area budget is for, and what is left of it, in
    /// physical pixels.
    area: (f64, f64),
    /// The area cap was reached at least once (the console was told).
    pub capped: bool,
}

/// How many drawing layers a pack has: world, HUD and (API 2) under.
pub const LAYERS: usize = 3;

/// A layer's index in per-layer arrays.
pub fn slot(layer: Layer) -> usize {
    match layer {
        Layer::World => 0,
        Layer::Hud => 1,
        Layer::Under => 2,
    }
}

impl Default for Fx {
    fn default() -> Self {
        Self::new(0x9e37_79b9_7f4a_7c15)
    }
}

impl Fx {
    /// No elements or particles; `seed` picks the particles' randomness.
    pub fn new(seed: u64) -> Self {
        Fx {
            elements: [HashMap::new(), HashMap::new(), HashMap::new()],
            drawn_at: [0.0; LAYERS],
            framed_at: [None; LAYERS],
            particles: Vec::new(),
            rng: seed.max(1),
            area: (f64::NAN, 0.0),
            capped: false,
        }
    }

    /// Forgets everything: the pack stopped, reloaded or left the arena.
    pub fn clear(&mut self) {
        let seed = self.rng;
        *self = Fx::new(seed);
    }

    /// The layer's hook drew `ops` at `now` (seconds): new keys become
    /// elements, starting at `from`; keys not drawn again are gone.
    pub fn drew(&mut self, layer: Layer, ops: &[DrawOp], styles: &[Option<Box<Style>>], now: f64) {
        let s = slot(layer);
        self.drawn_at[s] = now;
        let mut kept = HashMap::new();
        for (op, style) in ops.iter().zip(styles) {
            let Some(st) = style else { continue };
            let Some(key) = &st.key else { continue };
            let el = self.elements[s].remove(key).unwrap_or_else(|| {
                let mut shown = drawn(op, st);
                if let Some(f) = &st.from {
                    shown.x = f.x.unwrap_or(shown.x);
                    shown.y = f.y.unwrap_or(shown.y);
                    shown.alpha = f.alpha.unwrap_or(shown.alpha);
                    shown.scale = f.scale.unwrap_or(shown.scale);
                    shown.rotate = f.rotate.unwrap_or(shown.rotate);
                }
                Element { shown, born: now }
            });
            kept.insert(key.clone(), el);
        }
        self.elements[s] = kept;
    }

    /// Runs one frame of the layer at `now` (seconds) and returns how to
    /// draw each of `ops` this frame. It also moves the layer's
    /// particles.
    pub fn frame(
        &mut self,
        layer: Layer,
        ops: &[DrawOp],
        styles: &[Option<Box<Style>>],
        now: f64,
    ) -> Vec<Look> {
        let s = slot(layer);
        let dt = self.framed_at[s].map_or(0.0, |t| (now - t).clamp(0.0, 0.25));
        self.framed_at[s] = Some(now);
        for p in self.particles.iter_mut().filter(|p| p.layer == layer) {
            p.step(dt);
        }
        self.particles.retain(|p| p.age < p.life);
        ops.iter()
            .zip(styles)
            .map(|(op, style)| {
                let Some(st) = style else { return Look::PLAIN };
                let target = drawn(op, st);
                let (shown, t) = match st.key.as_ref().and_then(|k| self.elements[s].get_mut(k)) {
                    Some(el) => {
                        // Never for time before the element was new.
                        let dt = dt.min(now - el.born);
                        el.shown = ease_step(el.shown, target, st.ease.unwrap_or(0.0), dt);
                        (el.shown, now - el.born)
                    }
                    None => (target, now - self.drawn_at[s]),
                };
                let mut look = Look {
                    dx: shown.x - target.x,
                    dy: shown.y - target.y,
                    alpha: shown.alpha,
                    scale: shown.scale,
                    rotate: shown.rotate + st.spin.unwrap_or(0.0) * t,
                    blend: st.blend.unwrap_or_default(),
                };
                if let Some(p) = st.pulse {
                    if let Some(a) = p.alpha {
                        look.alpha = pulse(look.alpha, a, p.rate, t);
                    }
                    if let Some(sc) = p.scale {
                        look.scale = pulse(look.scale, sc, p.rate, t);
                    }
                }
                look.alpha = look.alpha.clamp(0.0, 1.0);
                look
            })
            .collect()
    }

    fn random(&mut self) -> f64 {
        // xorshift64*: plenty for sparks.
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn pick(&mut self, (a, b): (f64, f64)) -> f64 {
        a + (b - a) * self.random()
    }

    /// Starts a burst. Past [`MAX_PARTICLES`] the oldest go first.
    pub fn burst(&mut self, b: &Burst) {
        for _ in 0..b.count {
            let angle = self.pick(b.angle);
            let speed = self.pick(b.speed);
            let life = self.pick(b.life);
            self.particles.push(Particle {
                layer: b.layer,
                x: b.x,
                y: b.y,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed,
                age: 0.0,
                life,
                scale: b.scale,
                alpha: b.alpha,
                color: b.color,
                blend: b.blend,
                drag: b.drag,
                gravity: b.gravity,
                image: b.image.clone(),
            });
        }
        let over = self.particles.len().saturating_sub(MAX_PARTICLES);
        self.particles.drain(..over);
    }

    /// How many keyed elements it keeps, on all layers.
    pub fn keyed(&self) -> usize {
        self.elements.iter().map(HashMap::len).sum()
    }

    /// The layer's live particles.
    pub fn particles(&self, layer: Layer) -> impl Iterator<Item = &Particle> {
        self.particles.iter().filter(move |p| p.layer == layer)
    }

    /// The area budget for the frame `frame`, in physical pixels: `full`
    /// at its first use in that frame, what is left after that.
    pub fn area_left(&mut self, frame: f64, full: f64) -> f64 {
        if self.area.0 != frame {
            self.area = (frame, full);
        }
        self.area.1
    }

    /// Records what is left of the frame's area budget.
    pub fn set_area_left(&mut self, left: f64) {
        self.area.1 = left;
    }
}

/// The affine map that draws a shape: about `pivot` (physical pixels),
/// scaled, turned `rotate` radians clockwise, then moved by `d`. Returns
/// `[a, b, c, d, tx, ty]` with `x' = a·x + c·y + tx`, `y' = b·x + d·y + ty`.
pub fn affine(pivot: (f32, f32), scale: f32, rotate: f32, d: (f32, f32)) -> [f32; 6] {
    let (sin, cos) = rotate.sin_cos();
    let (a, b, c, e) = (cos * scale, sin * scale, -sin * scale, cos * scale);
    let (px, py) = pivot;
    [
        a,
        b,
        c,
        e,
        px - (a * px + c * py) + d.0,
        py - (b * px + e * py) + d.1,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_sandbox::graphics::{Motion, Pulse};

    fn rect(x: f64, y: f64) -> DrawOp {
        DrawOp::Rect {
            x,
            y,
            w: 10.0,
            h: 10.0,
            color: None,
            fill: Some(true),
        }
    }

    type Drawn = (Vec<DrawOp>, Vec<Option<Box<Style>>>);

    fn keyed(x: f64, y: f64, style: Style) -> Drawn {
        (vec![rect(x, y)], vec![Some(Box::new(style))])
    }

    #[test]
    fn ease_closes_most_of_the_gap_in_ease_seconds() {
        let a = Shown {
            x: 0.0,
            y: 0.0,
            alpha: 0.0,
            scale: 1.0,
            rotate: 0.0,
        };
        let b = Shown {
            x: 100.0,
            alpha: 1.0,
            ..a
        };
        let mut s = a;
        for _ in 0..30 {
            s = ease_step(s, b, 0.5, 0.5 / 30.0);
        }
        // 1 - e^-3 of the way: 95%.
        assert!((s.x - 95.02).abs() < 0.01, "{}", s.x);
        assert!((s.alpha - 0.9502).abs() < 0.001);
        assert_eq!(ease_step(a, b, 0.0, 0.016), b, "no ease jumps");
    }

    #[test]
    fn a_new_element_slides_in_from_where_from_says() {
        let mut fx = Fx::new(1);
        let style = Style {
            key: Some("row".into()),
            ease: Some(0.25),
            from: Some(Motion {
                x: Some(200.0),
                alpha: Some(0.0),
                ..Motion::default()
            }),
            ..Style::default()
        };
        let ops = keyed(100.0, 20.0, style);
        fx.drew(Layer::Hud, &ops.0, &ops.1, 0.0);
        let first = fx.frame(Layer::Hud, &ops.0, &ops.1, 0.0)[0];
        assert_eq!((first.dx, first.alpha), (100.0, 0.0), "starts at from");
        let mut last = first;
        for i in 1..=60 {
            last = fx.frame(Layer::Hud, &ops.0, &ops.1, i as f64 / 60.0)[0];
        }
        assert!(
            last.dx.abs() < 0.1 && (last.alpha - 1.0).abs() < 0.001,
            "{last:?}"
        );
        // Drawn again elsewhere: it eases there rather than jumping.
        let moved = keyed(100.0, 60.0, ops.1[0].as_deref().unwrap().clone());
        fx.drew(Layer::Hud, &moved.0, &moved.1, 1.0);
        let l = fx.frame(Layer::Hud, &moved.0, &moved.1, 1.0 + 1.0 / 60.0)[0];
        assert!(l.dy < -30.0 && l.dy > -40.0, "{l:?}");
        // Not drawn: gone, and a new one starts from `from` again.
        fx.drew(Layer::Hud, &[], &[], 2.0);
        fx.drew(Layer::Hud, &ops.0, &ops.1, 2.1);
        assert_eq!(fx.frame(Layer::Hud, &ops.0, &ops.1, 2.1)[0].dx, 100.0);
    }

    #[test]
    fn spin_and_pulse_run_on_the_clock() {
        let mut fx = Fx::new(1);
        let style = Style {
            key: Some("ring".into()),
            spin: Some(2.0),
            pulse: Some(Pulse {
                rate: 1.0,
                alpha: Some(0.0),
                scale: None,
            }),
            ..Style::default()
        };
        let ops = keyed(0.0, 0.0, style);
        fx.drew(Layer::Hud, &ops.0, &ops.1, 10.0);
        let at = |fx: &mut Fx, t: f64| fx.frame(Layer::Hud, &ops.0, &ops.1, t)[0];
        assert_eq!(at(&mut fx, 10.0).alpha, 1.0);
        let half = at(&mut fx, 10.5);
        assert!((half.rotate - 1.0).abs() < 1e-9);
        assert!(half.alpha.abs() < 1e-9, "dimmest half way through a cycle");
        assert!((at(&mut fx, 11.0).alpha - 1.0).abs() < 1e-9);
        // Drawn again: the key keeps its clock.
        fx.drew(Layer::Hud, &ops.0, &ops.1, 11.0);
        assert!((at(&mut fx, 11.25).rotate - 2.5).abs() < 1e-9);
    }

    #[test]
    fn api_1_shapes_are_drawn_as_they_are() {
        let mut fx = Fx::new(1);
        let ops: Drawn = (vec![rect(1.0, 2.0)], vec![None]);
        fx.drew(Layer::Hud, &ops.0, &ops.1, 0.0);
        assert_eq!(fx.frame(Layer::Hud, &ops.0, &ops.1, 0.5)[0], Look::PLAIN);
    }

    #[test]
    fn bursts_fly_fade_and_are_capped() {
        let mut fx = Fx::new(7);
        let mut b = Burst::at(Layer::Hud, 100.0, 100.0);
        b.count = 64;
        b.speed = (100.0, 100.0);
        b.life = (1.0, 1.0);
        b.gravity = 0.0;
        fx.burst(&b);
        assert_eq!(fx.particles(Layer::Hud).count(), 64);
        assert_eq!(fx.particles(Layer::World).count(), 0);
        fx.frame(Layer::Hud, &[], &[], 0.0);
        fx.frame(Layer::Hud, &[], &[], 0.1);
        for p in fx.particles(Layer::Hud) {
            let d = ((p.x - 100.0).powi(2) + (p.y - 100.0).powi(2)).sqrt();
            assert!((d - 10.0).abs() < 1e-6, "{d}");
            assert!((p.alpha() - 0.9).abs() < 1e-9);
        }
        for _ in 0..9 {
            fx.burst(&b);
        }
        assert_eq!(fx.particles(Layer::Hud).count(), MAX_PARTICLES);
        fx.frame(Layer::Hud, &[], &[], 0.35);
        fx.frame(Layer::Hud, &[], &[], 0.6);
        fx.frame(Layer::Hud, &[], &[], 0.85);
        fx.frame(Layer::Hud, &[], &[], 1.11);
        assert_eq!(
            fx.particles(Layer::Hud).count(),
            0,
            "all lived their second"
        );
    }

    #[test]
    fn gravity_and_drag() {
        let mut fx = Fx::new(3);
        let mut b = Burst::at(Layer::World, 0.0, 0.0);
        b.count = 1;
        b.speed = (0.0, 0.0);
        b.gravity = 100.0;
        b.life = (5.0, 5.0);
        fx.burst(&b);
        let mut t = 0.0;
        fx.frame(Layer::World, &[], &[], t);
        for _ in 0..100 {
            t += 0.01;
            fx.frame(Layer::World, &[], &[], t);
        }
        let p = fx.particles(Layer::World).next().unwrap();
        // Falls about g·t²/2 = 50 in a second (stepped, so a little more).
        assert!(p.y > 49.0 && p.y < 52.0, "{}", p.y);
    }

    #[test]
    fn the_affine_map_turns_and_scales_about_the_pivot() {
        let m = affine((10.0, 10.0), 2.0, std::f32::consts::FRAC_PI_2, (5.0, 0.0));
        let at = |x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let (x, y) = at(10.0, 10.0);
        assert!(
            (x - 15.0).abs() < 1e-4 && (y - 10.0).abs() < 1e-4,
            "the pivot only moves by d"
        );
        // One unit right of the pivot turns clockwise to two units below it.
        let (x, y) = at(11.0, 10.0);
        assert!(
            (x - 15.0).abs() < 1e-4 && (y - 12.0).abs() < 1e-4,
            "{x} {y}"
        );
    }

    #[test]
    fn particles_charge_the_area_budget_at_their_scale() {
        use crate::gfx::AreaBudget;
        let mut fx = Fx::new(5);
        let mut b = Burst::at(Layer::Hud, 100.0, 100.0);
        b.count = 10;
        b.scale = (3.0, 3.0);
        fx.burst(&b);
        // Each is a 4 × 4 square at scale 3: 144 pixels; nine fit in 1,300.
        let mut budget = AreaBudget::new(Some(1300.0));
        let mut drawn = 0;
        for p in fx.particles(Layer::Hud) {
            let (x, y, w, h) = p.rect((4.0, 4.0), (p.x as f32, p.y as f32));
            assert_eq!((w, h), (12.0, 12.0));
            assert_eq!((x + w / 2.0, y + h / 2.0), (p.x as f32, p.y as f32));
            if budget.charge(x, y, w, h, None).is_some() {
                drawn += 1;
            }
        }
        assert_eq!(drawn, 9);
        assert!(budget.spent);
        assert_eq!(budget.left, Some(1300.0 - 9.0 * 144.0));
    }

    #[test]
    fn the_area_budget_is_per_frame() {
        let mut fx = Fx::new(1);
        assert_eq!(fx.area_left(1.0, 100.0), 100.0);
        fx.set_area_left(40.0);
        assert_eq!(fx.area_left(1.0, 100.0), 40.0);
        assert_eq!(fx.area_left(2.0, 100.0), 100.0);
    }
}
