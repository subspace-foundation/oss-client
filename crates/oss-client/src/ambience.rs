//! "Shipyard": the front end's other soundtrack, an ambience rather than music.
//!
//! A hangar heard from a control room: a reactor's hum and a ventilation
//! hiss under everything, and over them the shipyard at work. Distant metal
//! rings, servos whine, presses thump and hydraulics sigh. Consoles beep and
//! data chirps. Like [`crate::music`] it is synthesised from nothing, so the
//! client ships no recording and the sound is the project's own work. It is
//! made at [`RATE`] as interleaved stereo and loops without a seam: continuous
//! layers are cross-faded end to start, and events that run past the end wrap
//! back to the start.

use std::f32::consts::{PI, TAU};

use crate::music::RATE;

/// The whole loop, in seconds.
pub const SECONDS: f32 = 48.0;

fn frames() -> usize {
    (SECONDS * RATE as f32) as usize
}

/// A frequency rounded to a whole number of cycles over the loop, so a tone
/// that runs through it ends where it began.
fn whole(f: f32) -> f32 {
    (f * SECONDS).round() / SECONDS
}

/// A small deterministic generator (xorshift32), so the loop is the same every
/// time it is made.
struct Rng(u32);

impl Rng {
    /// 0 to 1.
    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// -1 to 1.
    fn signed(&mut self) -> f32 {
        self.next() * 2.0 - 1.0
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

/// A stereo buffer the length of the loop. [`Bus::add`] wraps, so whatever
/// runs past the end comes back in at the start.
struct Bus {
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Bus {
    fn new() -> Self {
        Self {
            left: vec![0.0; frames()],
            right: vec![0.0; frames()],
        }
    }

    /// Adds `s` at frame `i` (wrapped), panned from -1 (left) to 1 (right).
    fn add(&mut self, i: usize, s: f32, pan: f32) {
        let n = self.left.len();
        let a = (pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
        self.left[i % n] += s * a.cos();
        self.right[i % n] += s * a.sin();
    }
}

/// The continuous layers: the reactor's hum, a sub rumble and the vents.
fn bed(bus: &mut Bus, rng: &mut Rng) {
    let n = frames();
    let rate = RATE as f32;
    // The hum: a 55 Hz tone and its harmonics, with a second voice a hair
    // sharp so the two beat slowly, breathing on a 12-second cycle.
    let partials = [
        (whole(55.0), 0.30),
        (whole(55.0) * 2.0, 0.16),
        (whole(55.0) * 3.0, 0.07),
        (whole(55.0) * 4.0, 0.035),
        (whole(55.0) * 6.0, 0.012),
        (whole(55.0 + 3.0 / SECONDS), 0.18),
        (whole(110.0 + 5.0 / SECONDS), 0.06),
    ];
    let breath = 1.0 / 12.0;
    for i in 0..n {
        let t = i as f32 / rate;
        let swell = 0.8 + 0.2 * (TAU * breath * t).sin();
        let s: f32 = partials
            .iter()
            .map(|&(f, a)| (TAU * f * t).sin() * a)
            .sum::<f32>()
            * swell;
        bus.left[i] += s * 0.55;
        bus.right[i] += s * 0.5;
    }
    // Rumble and vents are noise, which never repeats by itself: each is made
    // a little longer than the loop and its tail cross-faded into its start.
    let fade = (2.0 * rate) as usize;
    for side in 0..2 {
        let mut rumble = vec![0.0f32; n + fade];
        let mut vents = vec![0.0f32; n + fade];
        let (mut brown, mut lp) = (0.0f32, 0.0f32);
        let (mut a, mut b) = (0.0f32, 0.0f32);
        for i in 0..n + fade {
            let t = i as f32 / rate;
            let w = rng.signed();
            brown = (brown + w * 0.02) * 0.995;
            lp += (brown - lp) * 0.02;
            rumble[i] = lp * 2.4;
            // The vents: noise between two low-passes, a band around 600 Hz,
            // rising and falling as air is moved.
            a += (w - a) * 0.22;
            b += (a - b) * 0.06;
            let swell = 0.55 + 0.45 * (TAU * whole(1.0 / 17.0) * t + side as f32).sin();
            vents[i] = (a - b) * 0.05 * swell;
        }
        let out = if side == 0 {
            &mut bus.left
        } else {
            &mut bus.right
        };
        for i in 0..n {
            let (r, v) = if i < fade {
                let k = i as f32 / fade as f32;
                (
                    rumble[i] * k + rumble[n + i] * (1.0 - k),
                    vents[i] * k + vents[n + i] * (1.0 - k),
                )
            } else {
                (rumble[i], vents[i])
            };
            out[i] += r + v;
        }
    }
}

/// Times through the loop, starting somewhere in the first `gap.1` seconds
/// and then `gap.0` to `gap.1` seconds apart.
fn times(rng: &mut Rng, gap: (f32, f32)) -> Vec<f32> {
    let mut at = rng.range(0.0, gap.1);
    let mut out = Vec::new();
    while at < SECONDS {
        out.push(at);
        at += rng.range(gap.0, gap.1);
    }
    out
}

/// A tone with a short attack and an exponential decay, its pitch moving from
/// `f0` to `f1` over its length.
#[allow(clippy::too_many_arguments)]
fn tone(bus: &mut Bus, at: f32, len: f32, f0: f32, f1: f32, amp: f32, pan: f32, decay: f32) {
    let rate = RATE as f32;
    let start = (at * rate) as usize;
    let count = (len * rate) as usize;
    let mut phase = 0.0f32;
    for k in 0..count {
        let t = k as f32 / rate;
        let f = f0 + (f1 - f0) * (t / len);
        phase += TAU * f / rate;
        let env = (t / 0.004).min(1.0) * (-t * decay).exp() * ((len - t) / 0.01).clamp(0.0, 1.0);
        // A little third harmonic gives the beeps an electronic edge.
        let s = (phase.sin() + 0.18 * (3.0 * phase).sin()) * env * amp;
        bus.add(start + k, s, pan);
    }
}

/// Console beeps: two-tone status calls and the odd three-note pattern.
fn beeps(bus: &mut Bus, rng: &mut Rng) {
    let calls: [&[f32]; 4] = [
        &[1318.5, 987.8],
        &[880.0, 1318.5],
        &[1760.0, 1760.0, 1318.5],
        &[1174.7, 1568.0, 2093.0],
    ];
    for at in times(rng, (4.5, 9.0)) {
        let call = calls[(rng.next() * calls.len() as f32) as usize % calls.len()];
        let pan = rng.signed() * 0.7;
        let amp = rng.range(0.035, 0.06);
        for (j, &f) in call.iter().enumerate() {
            tone(bus, at + j as f32 * 0.13, 0.085, f, f, amp, pan, 18.0);
        }
    }
}

/// Data chirps: quick rising sweeps in little runs, and bursts of tiny blips
/// at random pitches, like telemetry going by.
fn chirps(bus: &mut Bus, rng: &mut Rng) {
    for at in times(rng, (3.0, 7.0)) {
        let pan = rng.signed() * 0.9;
        let runs = 2 + (rng.next() * 5.0) as usize;
        let base = rng.range(1800.0, 2800.0);
        for j in 0..runs {
            let f0 = base * rng.range(0.9, 1.1);
            tone(
                bus,
                at + j as f32 * rng.range(0.05, 0.09),
                0.045,
                f0,
                f0 * 1.6,
                0.03,
                pan,
                40.0,
            );
        }
    }
    let notes = [660.0, 990.0, 1320.0, 1650.0, 1980.0, 2640.0, 3300.0];
    for at in times(rng, (5.0, 11.0)) {
        let pan = rng.signed() * 0.9;
        let count = 8 + (rng.next() * 12.0) as usize;
        for j in 0..count {
            if rng.next() < 0.25 {
                continue;
            }
            let f = notes[(rng.next() * notes.len() as f32) as usize % notes.len()];
            tone(bus, at + j as f32 * 0.032, 0.022, f, f, 0.018, pan, 60.0);
        }
    }
}

/// Distant metal: a struck beam's inharmonic partials ringing down, with a
/// knock of noise at the start.
fn clanks(bus: &mut Bus, rng: &mut Rng) {
    let rate = RATE as f32;
    for at in times(rng, (3.5, 8.0)) {
        let base = rng.range(110.0, 320.0);
        let pan = rng.signed() * 0.8;
        let amp = rng.range(0.05, 0.11);
        let len = 2.2;
        let start = (at * rate) as usize;
        let modes = [
            (1.0, 1.0, 2.2),
            (2.76, 0.5, 3.0),
            (5.40, 0.25, 4.5),
            (8.93, 0.12, 6.0),
        ];
        let mut lp = 0.0f32;
        for k in 0..(len * rate) as usize {
            let t = k as f32 / rate;
            let ring: f32 = modes
                .iter()
                .map(|&(m, a, d)| (TAU * base * m * t).sin() * a * (-t * d).exp())
                .sum();
            lp += (rng.signed() - lp) * 0.3;
            let knock = lp * (-t * 60.0).exp() * 0.8;
            bus.add(start + k, (ring + knock) * amp * (t / 0.002).min(1.0), pan);
        }
    }
}

/// Servos and gantries: a motor's whine sliding up or down, then a sigh of
/// hydraulics as it stops.
fn servos(bus: &mut Bus, rng: &mut Rng) {
    let rate = RATE as f32;
    for at in times(rng, (7.0, 14.0)) {
        let up = rng.next() < 0.5;
        let (lo, hi) = (rng.range(140.0, 200.0), rng.range(320.0, 460.0));
        let (f0, f1) = if up { (lo, hi) } else { (hi, lo) };
        let len = rng.range(1.0, 1.8);
        let pan = rng.signed() * 0.8;
        let start = (at * rate) as usize;
        let mut phase = 0.0f32;
        for k in 0..(len * rate) as usize {
            let t = k as f32 / rate;
            let x = t / len;
            // Eased, so the motor spins up and settles.
            let ease = x * x * (3.0 - 2.0 * x);
            let f = f0 + (f1 - f0) * ease;
            phase += TAU * f / rate;
            let env = (PI * x).sin().powf(0.6);
            let wobble = 1.0 + 0.004 * (TAU * 7.0 * t).sin();
            let s = ((phase * wobble).sin() * 0.6
                + (2.0 * phase).sin() * 0.25
                + (3.0 * phase).sin() * 0.12
                + (5.0 * phase).sin() * 0.05)
                * env
                * 0.05;
            bus.add(start + k, s, pan);
        }
        // The hiss: high noise, falling away.
        let hiss_at = start + (len * rate) as usize;
        let (mut a, mut b) = (0.0f32, 0.0f32);
        for k in 0..(0.9 * rate) as usize {
            let t = k as f32 / rate;
            let w = rng.signed();
            a += (w - a) * 0.7;
            b += (a - b) * 0.15;
            let env = (t / 0.03).min(1.0) * (-t * 4.0).exp();
            bus.add(hiss_at + k, (a - b) * env * 0.035, -pan);
        }
    }
}

/// A press somewhere below: pairs of low thumps, the pitch dropping.
fn thumps(bus: &mut Bus, rng: &mut Rng) {
    let rate = RATE as f32;
    for at in times(rng, (11.0, 18.0)) {
        let pan = rng.signed() * 0.4;
        for j in 0..2 {
            let start = ((at + j as f32 * 0.55) * rate) as usize;
            let mut phase = 0.0f32;
            for k in 0..(0.6 * rate) as usize {
                let t = k as f32 / rate;
                let f = 38.0 + 40.0 * (-t * 18.0).exp();
                phase += TAU * f / rate;
                let env = (t / 0.003).min(1.0) * (-t * 6.0).exp();
                bus.add(start + k, phase.sin() * env * 0.22, pan);
            }
        }
    }
}

/// Now and then a fault: a burst of electrical crackle.
fn crackle(bus: &mut Bus, rng: &mut Rng) {
    let rate = RATE as f32;
    for at in times(rng, (14.0, 26.0)) {
        let pan = rng.signed() * 0.9;
        let len = rng.range(0.25, 0.6);
        let start = (at * rate) as usize;
        for k in 0..(len * rate) as usize {
            if rng.next() < 0.004 {
                let amp = rng.range(0.02, 0.07) * rng.signed().signum();
                for d in 0..6 {
                    bus.add(start + k + d, amp * (1.0 - d as f32 / 6.0), pan);
                }
            }
        }
    }
}

/// The hangar's space: a few echoes crossing between the sides, darkened a
/// little each time, wrapped so the tail lands back at the start. Run twice so
/// the echoes have echoes.
fn hangar(bus: &mut Bus) {
    let n = frames();
    let rate = RATE as f32;
    let taps = [
        (0.117, 0.32),
        (0.263, 0.26),
        (0.431, 0.2),
        (0.689, 0.14),
        (1.07, 0.09),
    ];
    for _ in 0..2 {
        let (l, r) = (bus.left.clone(), bus.right.clone());
        // The echoes lose their top end: a one-pole low-pass over the dry
        // signal before it is fed back.
        let dark = |src: &[f32]| {
            let mut y = 0.0f32;
            let mut out = vec![0.0f32; n];
            // Twice round, so the filter has settled by the time it starts
            // writing, and the seam has no click.
            for pass in 0..2 {
                for (i, &x) in src.iter().enumerate() {
                    y += (x - y) * 0.35;
                    if pass == 1 {
                        out[i] = y;
                    }
                }
            }
            out
        };
        let (dl, dr) = (dark(&l), dark(&r));
        for &(delay, gain) in &taps {
            let d = (delay * rate) as usize;
            for i in 0..n {
                let j = (i + n - d) % n;
                bus.left[i] += dr[j] * gain;
                bus.right[i] += dl[j] * gain;
            }
        }
    }
}

/// Makes the loop: interleaved stereo (left, right) at [`RATE`], peaking a
/// little under full scale, and seamless end to start.
pub fn shipyard() -> Vec<f32> {
    let mut rng = Rng(0x5A1F_0011);
    let mut events = Bus::new();
    beeps(&mut events, &mut rng);
    chirps(&mut events, &mut rng);
    clanks(&mut events, &mut rng);
    servos(&mut events, &mut rng);
    thumps(&mut events, &mut rng);
    crackle(&mut events, &mut rng);
    hangar(&mut events);
    let mut mix = Bus::new();
    bed(&mut mix, &mut rng);
    for i in 0..frames() {
        mix.left[i] += events.left[i];
        mix.right[i] += events.right[i];
    }
    let peak = mix
        .left
        .iter()
        .chain(&mix.right)
        .fold(0.0f32, |m, v| m.max(v.abs()));
    let g = 0.7 / peak.max(1e-6);
    let mut out = Vec::with_capacity(frames() * 2);
    for i in 0..frames() {
        out.push((mix.left[i] * g).tanh());
        out.push((mix.right[i] * g).tanh());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_is_the_same_every_time_and_the_right_length() {
        let a = shipyard();
        assert_eq!(a.len(), frames() * 2);
        assert!(a == shipyard());
        let peak = a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((0.5..=0.75).contains(&peak), "peak {peak}");
    }

    /// No click where the loop goes round: the step from the last frame to the
    /// first is no bigger than the steps inside the loop.
    #[test]
    fn the_loop_has_no_seam() {
        let s = shipyard();
        let n = s.len() / 2;
        let step = |a: usize, b: usize, c: usize| (s[a * 2 + c] - s[b * 2 + c]).abs();
        let biggest = (1..n)
            .map(|i| step(i, i - 1, 0).max(step(i, i - 1, 1)))
            .fold(0.0f32, f32::max);
        let seam = step(0, n - 1, 0).max(step(0, n - 1, 1));
        assert!(seam <= biggest * 0.5, "seam {seam}, biggest step {biggest}");
    }

    /// It is a bed with things happening over it, not a steady drone: the
    /// loudness of half-second windows varies.
    #[test]
    fn things_happen_over_the_hum() {
        let s = shipyard();
        let win = RATE as usize / 2 * 2;
        let levels: Vec<f32> = s
            .chunks(win)
            .map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt())
            .collect();
        let (lo, hi) = levels
            .iter()
            .fold((f32::MAX, 0.0f32), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        assert!(lo > 0.01, "a window is silent: {lo}");
        assert!(hi > lo * 1.3, "too even: {lo} to {hi}");
    }

    #[test]
    fn whole_frequencies_fit_the_loop() {
        for f in [55.0, 110.3, 1.0 / 17.0] {
            let cycles = whole(f) * SECONDS;
            assert!((cycles - cycles.round()).abs() < 1e-3, "{f}: {cycles}");
        }
    }
}
