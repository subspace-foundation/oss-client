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
//!
//! [`Shipyard`] makes it a slice at a time, as [`crate::music::Composer`] does
//! the music, so a browser (which has no threads) can make it a few
//! milliseconds a frame; [`shipyard`] makes it in one go.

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

    /// A generator of its own for one event, so the event can be written
    /// later, in any slice, and still sound the same.
    fn fork(&mut self) -> Rng {
        Rng(((self.next() * 16_777_216.0) as u32 ^ 0x9E37_79B9).max(1))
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

/// One event of the loop, writing itself into the events bus.
type Job = Box<dyn FnOnce(&mut Bus)>;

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
fn beeps(jobs: &mut Vec<Job>, rng: &mut Rng) {
    const CALLS: [&[f32]; 4] = [
        &[1318.5, 987.8],
        &[880.0, 1318.5],
        &[1760.0, 1760.0, 1318.5],
        &[1174.7, 1568.0, 2093.0],
    ];
    for at in times(rng, (4.5, 9.0)) {
        let call = CALLS[(rng.next() * CALLS.len() as f32) as usize % CALLS.len()];
        let pan = rng.signed() * 0.7;
        let amp = rng.range(0.035, 0.06);
        jobs.push(Box::new(move |bus| {
            for (j, &f) in call.iter().enumerate() {
                tone(bus, at + j as f32 * 0.13, 0.085, f, f, amp, pan, 18.0);
            }
        }));
    }
}

/// Data chirps: quick rising sweeps in little runs, and bursts of tiny blips
/// at random pitches, like telemetry going by.
fn chirps(jobs: &mut Vec<Job>, rng: &mut Rng) {
    for at in times(rng, (3.0, 7.0)) {
        let pan = rng.signed() * 0.9;
        let runs = 2 + (rng.next() * 5.0) as usize;
        let base = rng.range(1800.0, 2800.0);
        let sweeps: Vec<(f32, f32)> = (0..runs)
            .map(|j| {
                let f0 = base * rng.range(0.9, 1.1);
                (at + j as f32 * rng.range(0.05, 0.09), f0)
            })
            .collect();
        jobs.push(Box::new(move |bus| {
            for (t, f0) in sweeps {
                tone(bus, t, 0.045, f0, f0 * 1.6, 0.03, pan, 40.0);
            }
        }));
    }
    const NOTES: [f32; 7] = [660.0, 990.0, 1320.0, 1650.0, 1980.0, 2640.0, 3300.0];
    for at in times(rng, (5.0, 11.0)) {
        let pan = rng.signed() * 0.9;
        let count = 8 + (rng.next() * 12.0) as usize;
        let mut blips = Vec::new();
        for j in 0..count {
            if rng.next() < 0.25 {
                continue;
            }
            let f = NOTES[(rng.next() * NOTES.len() as f32) as usize % NOTES.len()];
            blips.push((at + j as f32 * 0.032, f));
        }
        jobs.push(Box::new(move |bus| {
            for (t, f) in blips {
                tone(bus, t, 0.022, f, f, 0.018, pan, 60.0);
            }
        }));
    }
}

/// Distant metal: a struck beam's inharmonic partials ringing down, with a
/// knock of noise at the start.
fn clanks(jobs: &mut Vec<Job>, rng: &mut Rng) {
    for at in times(rng, (3.5, 8.0)) {
        let base = rng.range(110.0, 320.0);
        let pan = rng.signed() * 0.8;
        let amp = rng.range(0.05, 0.11);
        let mut noise = rng.fork();
        jobs.push(Box::new(move |bus| {
            let rate = RATE as f32;
            let start = (at * rate) as usize;
            let modes = [
                (1.0, 1.0, 2.2),
                (2.76, 0.5, 3.0),
                (5.40, 0.25, 4.5),
                (8.93, 0.12, 6.0),
            ];
            let mut lp = 0.0f32;
            for k in 0..(2.2 * rate) as usize {
                let t = k as f32 / rate;
                let ring: f32 = modes
                    .iter()
                    .map(|&(m, a, d)| (TAU * base * m * t).sin() * a * (-t * d).exp())
                    .sum();
                lp += (noise.signed() - lp) * 0.3;
                let knock = lp * (-t * 60.0).exp() * 0.8;
                bus.add(start + k, (ring + knock) * amp * (t / 0.002).min(1.0), pan);
            }
        }));
    }
}

/// Servos and gantries: a motor's whine sliding up or down, then a sigh of
/// hydraulics as it stops.
fn servos(jobs: &mut Vec<Job>, rng: &mut Rng) {
    for at in times(rng, (7.0, 14.0)) {
        let up = rng.next() < 0.5;
        let (lo, hi) = (rng.range(140.0, 200.0), rng.range(320.0, 460.0));
        let (f0, f1) = if up { (lo, hi) } else { (hi, lo) };
        let len = rng.range(1.0, 1.8);
        let pan = rng.signed() * 0.8;
        let mut noise = rng.fork();
        jobs.push(Box::new(move |bus| {
            let rate = RATE as f32;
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
                let w = noise.signed();
                a += (w - a) * 0.7;
                b += (a - b) * 0.15;
                let env = (t / 0.03).min(1.0) * (-t * 4.0).exp();
                bus.add(hiss_at + k, (a - b) * env * 0.035, -pan);
            }
        }));
    }
}

/// A press somewhere below: pairs of low thumps, the pitch dropping.
fn thumps(jobs: &mut Vec<Job>, rng: &mut Rng) {
    for at in times(rng, (11.0, 18.0)) {
        let pan = rng.signed() * 0.4;
        jobs.push(Box::new(move |bus| {
            let rate = RATE as f32;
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
        }));
    }
}

/// Now and then a fault: a burst of electrical crackle.
fn crackle(jobs: &mut Vec<Job>, rng: &mut Rng) {
    for at in times(rng, (14.0, 26.0)) {
        let pan = rng.signed() * 0.9;
        let len = rng.range(0.25, 0.6);
        let mut noise = rng.fork();
        jobs.push(Box::new(move |bus| {
            let rate = RATE as f32;
            let start = (at * rate) as usize;
            for k in 0..(len * rate) as usize {
                if noise.next() < 0.004 {
                    let amp = noise.range(0.02, 0.07) * noise.signed().signum();
                    for d in 0..6 {
                        bus.add(start + k + d, amp * (1.0 - d as f32 / 6.0), pan);
                    }
                }
            }
        }));
    }
}

/// The hum: a 55 Hz tone and its harmonics, with a second voice a hair sharp
/// so the two beat slowly, breathing on a 12-second cycle.
fn hum(t: f32) -> f32 {
    const PARTIALS: [(f32, f32); 7] = [
        (55.0, 0.30),
        (110.0, 0.16),
        (165.0, 0.07),
        (220.0, 0.035),
        (330.0, 0.012),
        (55.0 + 3.0 / SECONDS, 0.18),
        (110.0 + 5.0 / SECONDS, 0.06),
    ];
    let swell = 0.8 + 0.2 * (TAU * t / 12.0).sin();
    PARTIALS
        .iter()
        .map(|&(f, a)| (TAU * whole(f) * t).sin() * a)
        .sum::<f32>()
        * swell
}

/// Rumble and vents are noise, which never repeats by itself: each side's is
/// made [`FADE`] seconds longer than the loop, and the tail is cross-faded into
/// the start.
const FADE: f32 = 2.0;

/// One side's rumble and vents while they are made.
struct Noise {
    rng: Rng,
    brown: f32,
    lp: f32,
    a: f32,
    b: f32,
    rumble: Vec<f32>,
    vents: Vec<f32>,
}

impl Noise {
    fn new(seed: u32) -> Box<Self> {
        let len = frames() + (FADE * RATE as f32) as usize;
        Box::new(Self {
            rng: Rng(seed),
            brown: 0.0,
            lp: 0.0,
            a: 0.0,
            b: 0.0,
            rumble: Vec::with_capacity(len),
            vents: Vec::with_capacity(len),
        })
    }

    /// Makes samples `at..to` (of the loop plus the fade).
    fn make(&mut self, side: usize, at: usize, to: usize) {
        let rate = RATE as f32;
        for i in at..to {
            let t = i as f32 / rate;
            let w = self.rng.signed();
            self.brown = (self.brown + w * 0.02) * 0.995;
            self.lp += (self.brown - self.lp) * 0.02;
            self.rumble.push(self.lp * 2.4);
            // The vents: noise between two low-passes, a band around 600 Hz,
            // rising and falling as air is moved.
            self.a += (w - self.a) * 0.22;
            self.b += (self.a - self.b) * 0.06;
            let swell = 0.55 + 0.45 * (TAU * whole(1.0 / 17.0) * t + side as f32).sin();
            self.vents.push((self.a - self.b) * 0.05 * swell);
        }
    }
}

/// The hangar's space: echoes crossing between the sides, darkened a little,
/// wrapped so the tail lands back at the start. Run twice so the echoes have
/// echoes.
const TAPS: [(f32, f32); 5] = [
    (0.117, 0.32),
    (0.263, 0.26),
    (0.431, 0.2),
    (0.689, 0.14),
    (1.07, 0.09),
];
const ECHO_PASSES: usize = 2;

/// Where the loop is in its making.
enum Stage {
    /// Writing the events, one a slice.
    Events,
    /// The echoes' source: the events so far, through a one-pole low-pass,
    /// run twice round the loop so the filter has settled when it starts
    /// writing and the seam has no click.
    Dark {
        pass: usize,
        round: usize,
        at: usize,
        y: [f32; 2],
        dark: Box<Bus>,
    },
    /// The echoes added from that source, a tap at a time.
    Echo {
        pass: usize,
        tap: usize,
        at: usize,
        dark: Box<Bus>,
    },
    /// The hum, into the mix.
    Hum {
        at: usize,
    },
    /// One side's rumble and vents.
    Noise {
        side: usize,
        at: usize,
        noise: Box<Noise>,
    },
    /// That side's noise into the mix, its tail cross-faded into its start.
    Fold {
        side: usize,
        at: usize,
        noise: Box<Noise>,
    },
    /// The events into the mix, and the mix's peak found.
    Sum {
        at: usize,
        peak: f32,
    },
    /// Levelled and soft-clipped into the interleaved output.
    Out {
        at: usize,
        g: f32,
    },
    Done,
}

/// Makes the loop a slice at a time, so it can be made without holding up
/// anything else: on its own thread, or a few milliseconds a frame in a
/// browser. [`shipyard`] makes it in one go.
pub struct Shipyard {
    /// The events still to write, last first.
    jobs: Vec<Job>,
    events: Bus,
    mix: Bus,
    stage: Stage,
    out: Vec<f32>,
}

impl Default for Shipyard {
    fn default() -> Self {
        Self::new()
    }
}

impl Shipyard {
    pub fn new() -> Self {
        let mut rng = Rng(0x5A1F_0011);
        let mut jobs = Vec::new();
        beeps(&mut jobs, &mut rng);
        chirps(&mut jobs, &mut rng);
        clanks(&mut jobs, &mut rng);
        servos(&mut jobs, &mut rng);
        thumps(&mut jobs, &mut rng);
        crackle(&mut jobs, &mut rng);
        jobs.reverse();
        Self {
            jobs,
            events: Bus::new(),
            mix: Bus::new(),
            stage: Stage::Events,
            out: Vec::new(),
        }
    }

    /// Does about `budget` samples' worth of work (one event, at most a
    /// couple of seconds of sound, counts as one slice). `true` once the loop
    /// is finished; [`Self::finish`] then hands it over.
    pub fn work(&mut self, budget: usize) -> bool {
        let budget = budget.max(1);
        let n = frames();
        let rate = RATE as f32;
        let stage = std::mem::replace(&mut self.stage, Stage::Done);
        self.stage = match stage {
            Stage::Events => match self.jobs.pop() {
                Some(job) => {
                    job(&mut self.events);
                    Stage::Events
                }
                None => Stage::Dark {
                    pass: 0,
                    round: 0,
                    at: 0,
                    y: [0.0; 2],
                    dark: Box::new(Bus::new()),
                },
            },
            Stage::Dark {
                pass,
                round,
                at,
                mut y,
                mut dark,
            } => {
                let to = (at + budget).min(n);
                for i in at..to {
                    y[0] += (self.events.left[i] - y[0]) * 0.35;
                    y[1] += (self.events.right[i] - y[1]) * 0.35;
                    if round == 1 {
                        dark.left[i] = y[0];
                        dark.right[i] = y[1];
                    }
                }
                match (to < n, round) {
                    (true, _) => Stage::Dark {
                        pass,
                        round,
                        at: to,
                        y,
                        dark,
                    },
                    (false, 0) => Stage::Dark {
                        pass,
                        round: 1,
                        at: 0,
                        y,
                        dark,
                    },
                    (false, _) => Stage::Echo {
                        pass,
                        tap: 0,
                        at: 0,
                        dark,
                    },
                }
            }
            Stage::Echo {
                pass,
                tap,
                at,
                dark,
            } => {
                let (delay, gain) = TAPS[tap];
                let d = (delay * rate) as usize;
                let to = (at + budget).min(n);
                for i in at..to {
                    let j = (i + n - d) % n;
                    self.events.left[i] += dark.right[j] * gain;
                    self.events.right[i] += dark.left[j] * gain;
                }
                if to < n {
                    Stage::Echo {
                        pass,
                        tap,
                        at: to,
                        dark,
                    }
                } else if tap + 1 < TAPS.len() {
                    Stage::Echo {
                        pass,
                        tap: tap + 1,
                        at: 0,
                        dark,
                    }
                } else if pass + 1 < ECHO_PASSES {
                    Stage::Dark {
                        pass: pass + 1,
                        round: 0,
                        at: 0,
                        y: [0.0; 2],
                        dark,
                    }
                } else {
                    Stage::Hum { at: 0 }
                }
            }
            Stage::Hum { at } => {
                let to = (at + budget).min(n);
                for i in at..to {
                    let s = hum(i as f32 / rate);
                    self.mix.left[i] += s * 0.55;
                    self.mix.right[i] += s * 0.5;
                }
                if to < n {
                    Stage::Hum { at: to }
                } else {
                    Stage::Noise {
                        side: 0,
                        at: 0,
                        noise: Noise::new(0x0B5E_55ED),
                    }
                }
            }
            Stage::Noise {
                side,
                at,
                mut noise,
            } => {
                let len = n + (FADE * rate) as usize;
                let to = (at + budget).min(len);
                noise.make(side, at, to);
                if to < len {
                    Stage::Noise {
                        side,
                        at: to,
                        noise,
                    }
                } else {
                    Stage::Fold { side, at: 0, noise }
                }
            }
            Stage::Fold { side, at, noise } => {
                let fade = (FADE * rate) as usize;
                let to = (at + budget).min(n);
                let out = if side == 0 {
                    &mut self.mix.left
                } else {
                    &mut self.mix.right
                };
                let (rumble, vents) = (&noise.rumble, &noise.vents);
                for i in at..to {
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
                if to < n {
                    Stage::Fold {
                        side,
                        at: to,
                        noise,
                    }
                } else if side == 0 {
                    Stage::Noise {
                        side: 1,
                        at: 0,
                        noise: Noise::new(0x51DE_0002),
                    }
                } else {
                    Stage::Sum { at: 0, peak: 0.0 }
                }
            }
            Stage::Sum { at, mut peak } => {
                let to = (at + budget).min(n);
                for i in at..to {
                    self.mix.left[i] += self.events.left[i];
                    self.mix.right[i] += self.events.right[i];
                    peak = peak
                        .max(self.mix.left[i].abs())
                        .max(self.mix.right[i].abs());
                }
                if to < n {
                    Stage::Sum { at: to, peak }
                } else {
                    self.out = Vec::with_capacity(n * 2);
                    Stage::Out {
                        at: 0,
                        g: 0.7 / peak.max(1e-6),
                    }
                }
            }
            Stage::Out { at, g } => {
                let to = (at + budget).min(n);
                for i in at..to {
                    self.out.push((self.mix.left[i] * g).tanh());
                    self.out.push((self.mix.right[i] * g).tanh());
                }
                if to < n {
                    Stage::Out { at: to, g }
                } else {
                    Stage::Done
                }
            }
            Stage::Done => Stage::Done,
        };
        matches!(self.stage, Stage::Done)
    }

    /// The finished loop, once [`Self::work`] has said it is done (empty
    /// before then).
    pub fn finish(self) -> Vec<f32> {
        if matches!(self.stage, Stage::Done) {
            self.out
        } else {
            Vec::new()
        }
    }
}

/// Makes the loop in one go: interleaved stereo (left, right) at [`RATE`],
/// peaking a little under full scale, and seamless end to start.
// A browser makes it a slice at a time instead (see `crate::music::Making`).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn shipyard() -> Vec<f32> {
    let mut s = Shipyard::new();
    while !s.work(1 << 20) {}
    s.finish()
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

    /// The browser's way, a slice at a time, makes exactly what the thread's
    /// way, in one go, does.
    #[test]
    fn the_loop_made_a_slice_at_a_time_is_the_loop_made_in_one_go() {
        let whole = shipyard();
        let mut s = Shipyard::new();
        let mut calls = 0;
        while !s.work(5_000) {
            calls += 1;
        }
        assert!(calls > 100, "only {calls} slices");
        assert!(s.finish() == whole);
    }

    #[test]
    fn an_unfinished_loop_hands_over_nothing() {
        let mut s = Shipyard::new();
        assert!(!s.work(10));
        assert!(s.finish().is_empty());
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
