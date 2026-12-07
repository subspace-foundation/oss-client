//! The front end's music: "Night Shift", an ambient loop made in code.
//!
//! It is synthesised from nothing at start-up -- a few oscillators, a delay and
//! some hiss -- so the client ships no recording and the piece is the project's
//! own work under the client's licence. [`night_shift`] makes the samples and
//! [`Music`] plays them on a loop on their own output stream, apart from the
//! game's [`crate::audio::Audio`], so the music can run on the start-up screen,
//! where no game (and no `Audio`) exists yet.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

/// The rate the loop is made at, in Hz. Played at the device's rate by stepping
/// through it fractionally.
pub const RATE: u32 = 22_050;

const BPM: f32 = 80.0;
const BEAT: f32 = 60.0 / BPM;
/// Two bars of four beats per chord: six seconds.
const CHORD_LEN: f32 = 2.0 * 4.0 * BEAT;
/// A minor: Am9, Fmaj7, Cmaj7 and G6, as MIDI note numbers, root first.
const CHORDS: [[i32; 6]; 4] = [
    [45, 52, 57, 60, 64, 71],
    [41, 48, 53, 57, 60, 64],
    [48, 55, 59, 60, 64, 67],
    [43, 50, 55, 59, 62, 64],
];
/// One pass through the chords; the loop is two passes, the second with an
/// arpeggio over it.
const PASS: f32 = CHORD_LEN * CHORDS.len() as f32;
/// The whole loop, in seconds.
pub const SECONDS: f32 = PASS * 2.0;
const TABLE: usize = 4096;

/// A small deterministic generator (xorshift32), so the loop is the same every
/// time it is made.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

fn hz(midi: i32) -> f32 {
    440.0 * 2f32.powf((midi - 69) as f32 / 12.0)
}

/// One note, written into the stereo buffer with wrap-around, so a note that
/// runs past the end comes back in at the start and the loop has no seam.
struct Note {
    freq: f32,
    start: f32,
    dur: f32,
    amp: f32,
    pan: f32,
    attack: f32,
    release: f32,
    detune: f32,
    vibrato: f32,
}

struct Synth {
    left: Vec<f32>,
    right: Vec<f32>,
    sine: Vec<f32>,
    saw: Vec<f32>,
    rng: Rng,
}

impl Synth {
    fn new(frames: usize) -> Self {
        let sine = (0..TABLE)
            .map(|i| (2.0 * PI * i as f32 / TABLE as f32).sin())
            .collect();
        // A soft saw: the first seven harmonics at 1/n, gently rolled off.
        let saw = (0..TABLE)
            .map(|i| {
                (1..8)
                    .map(|h| {
                        let h = h as f32;
                        (2.0 * PI * h * i as f32 / TABLE as f32).sin() / h * 0.85f32.powf(h)
                    })
                    .sum::<f32>()
                    * 0.6
            })
            .collect();
        Self {
            left: vec![0.0; frames],
            right: vec![0.0; frames],
            sine,
            saw,
            rng: Rng(0x5EED_0007),
        }
    }

    /// Plays samples `from..to` of a note into the buffer, carrying its
    /// oscillator's phase from one call to the next.
    fn play(&mut self, saw: bool, n: &Note, from: usize, to: usize, phase: &mut f32) {
        let frames = self.left.len();
        let rate = RATE as f32;
        let first = (n.start * rate) as usize;
        let (gl, gr) = ((n.pan * PI / 2.0).cos(), (n.pan * PI / 2.0).sin());
        let table = if saw { &self.saw } else { &self.sine };
        for k in from..to {
            let i = (first + k) % frames;
            let t = k as f32 / rate;
            let env = (t / n.attack).min(1.0) * ((n.dur - t) / n.release).min(1.0);
            let f = n.freq * (1.0 + n.detune + n.vibrato * (2.0 * PI * 0.21 * (n.start + t)).sin());
            *phase = (*phase + f * TABLE as f32 / rate) % TABLE as f32;
            let s = table[*phase as usize % TABLE] * env * n.amp;
            self.left[i] += s * gl;
            self.right[i] += s * gr;
        }
    }
}

/// Every note of the loop, in the order they are played in: `true` for the
/// soft saw, `false` for the sine.
fn score() -> Vec<(bool, Note)> {
    let mut notes = Vec::new();
    for pass in 0..2 {
        for (c, chord) in CHORDS.iter().enumerate() {
            let start = pass as f32 * PASS + c as f32 * CHORD_LEN;
            // The pad: two detuned soft saws a note, a slow swell, running on
            // into the next chord.
            for &m in &chord[1..] {
                for (detune, pan) in [(-0.004, 0.25), (0.004, 0.75)] {
                    notes.push((
                        true,
                        Note {
                            freq: hz(m),
                            start,
                            dur: CHORD_LEN + 1.5,
                            amp: 0.028,
                            pan,
                            attack: 2.2,
                            release: 2.5,
                            detune,
                            vibrato: 0.002,
                        },
                    ));
                }
            }
            // Sub bass, and the root an octave up.
            for (m, amp, attack) in [(chord[0] - 12, 0.16, 0.4), (chord[0], 0.05, 0.6)] {
                notes.push((
                    false,
                    Note {
                        freq: hz(m),
                        start,
                        dur: CHORD_LEN,
                        amp,
                        pan: 0.5,
                        attack,
                        release: 0.8,
                        detune: 0.0,
                        vibrato: 0.0,
                    },
                ));
            }
            // The arpeggio, on the second pass only, so the loop builds:
            // eighth notes up the chord and back down.
            if pass == 1 {
                let mut arp: Vec<i32> = chord[2..].to_vec();
                arp.extend(chord[2..chord.len() - 1].iter().rev());
                let eighths = (CHORD_LEN / (BEAT / 2.0)) as usize;
                for k in 0..eighths {
                    notes.push((
                        false,
                        Note {
                            freq: hz(arp[k % arp.len()] + 12),
                            start: start + k as f32 * BEAT / 2.0,
                            dur: 0.9,
                            amp: 0.05,
                            pan: 0.3 + 0.4 * (k % 2) as f32,
                            attack: 0.005,
                            release: 0.85,
                            detune: 0.0,
                            vibrato: 0.0,
                        },
                    ));
                }
            }
        }
    }
    notes
}

/// Where a [`Composer`] has got to.
enum Stage {
    /// Playing note `index` of the score, `at` samples in.
    Notes {
        index: usize,
        at: usize,
        phase: f32,
    },
    /// Pass `pass` of the ping-pong delay, frame `at`, over a copy of the mix
    /// as it was before the pass.
    Delay {
        pass: u8,
        at: usize,
        before: Box<(Vec<f32>, Vec<f32>)>,
    },
    /// Adding the hiss, frame `at`; `h` is its low-pass filter's state.
    Hiss {
        at: usize,
        h: f32,
    },
    /// Finding the peak, up to frame `at`.
    Peak {
        at: usize,
        peak: f32,
    },
    /// Writing out the finished frames with gain `g`, up to frame `at`.
    Out {
        at: usize,
        g: f32,
    },
    Done,
}

/// Makes the loop a slice at a time, so it can be made without holding up
/// anything else: on its own thread, or a few milliseconds a frame in a
/// browser, which has no threads. [`night_shift`] makes it in one go.
pub struct Composer {
    synth: Synth,
    score: Vec<(bool, Note)>,
    stage: Stage,
    out: Vec<f32>,
}

impl Default for Composer {
    fn default() -> Self {
        Self::new()
    }
}

impl Composer {
    pub fn new() -> Self {
        let frames = (SECONDS * RATE as f32) as usize;
        Self {
            synth: Synth::new(frames),
            score: score(),
            stage: Stage::Notes {
                index: 0,
                at: 0,
                phase: 0.0,
            },
            out: Vec::new(),
        }
    }

    /// Does about `budget` samples' worth of work. `true` once the loop is
    /// finished; [`Self::finish`] then hands it over.
    pub fn work(&mut self, budget: usize) -> bool {
        let budget = budget.max(1);
        let frames = self.synth.left.len();
        let stage = std::mem::replace(&mut self.stage, Stage::Done);
        self.stage = match stage {
            Stage::Notes {
                index,
                mut at,
                mut phase,
            } => match self.score.get(index) {
                None => Stage::Delay {
                    pass: 0,
                    at: 0,
                    before: Box::new((self.synth.left.clone(), self.synth.right.clone())),
                },
                Some((saw, note)) => {
                    let count = (note.dur * RATE as f32) as usize;
                    if at == 0 {
                        phase = self.synth.rng.next() * TABLE as f32;
                    }
                    let to = (at + budget).min(count);
                    self.synth.play(*saw, note, at, to, &mut phase);
                    at = to;
                    if at >= count {
                        Stage::Notes {
                            index: index + 1,
                            at: 0,
                            phase: 0.0,
                        }
                    } else {
                        Stage::Notes { index, at, phase }
                    }
                }
            },
            // A ping-pong delay over the whole mix, wrapped so its tail lands
            // back at the start.
            Stage::Delay { pass, at, before } => {
                let d = (BEAT * 0.75 * RATE as f32) as usize;
                let to = (at + budget).min(frames);
                let (l2, r2) = &*before;
                for i in at..to {
                    let j = (i + frames - d) % frames;
                    self.synth.left[i] = l2[i] + 0.28 * r2[j];
                    self.synth.right[i] = r2[i] + 0.28 * l2[j];
                }
                if to < frames {
                    Stage::Delay {
                        pass,
                        at: to,
                        before,
                    }
                } else if pass < 2 {
                    Stage::Delay {
                        pass: pass + 1,
                        at: 0,
                        before: Box::new((self.synth.left.clone(), self.synth.right.clone())),
                    }
                } else {
                    Stage::Hiss { at: 0, h: 0.0 }
                }
            }
            // Faint radio hiss, low-passed.
            Stage::Hiss { at, mut h } => {
                let to = (at + budget).min(frames);
                for i in at..to {
                    h = h * 0.96 + (self.synth.rng.next() * 2.0 - 1.0) * 0.04;
                    self.synth.left[i] += h * 0.012;
                    self.synth.right[i] += h * 0.012;
                }
                if to < frames {
                    Stage::Hiss { at: to, h }
                } else {
                    Stage::Peak { at: 0, peak: 0.0 }
                }
            }
            Stage::Peak { at, peak } => {
                let to = (at + budget).min(frames);
                let peak = self.synth.left[at..to]
                    .iter()
                    .chain(&self.synth.right[at..to])
                    .fold(peak, |m, v| m.max(v.abs()));
                if to < frames {
                    Stage::Peak { at: to, peak }
                } else {
                    self.out = Vec::with_capacity(frames * 2);
                    Stage::Out {
                        at: 0,
                        g: 0.7 / peak.max(1e-6),
                    }
                }
            }
            Stage::Out { at, g } => {
                let to = (at + budget).min(frames);
                for i in at..to {
                    self.out.push((self.synth.left[i] * g).tanh());
                    self.out.push((self.synth.right[i] * g).tanh());
                }
                if to < frames {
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
// A browser makes it a slice at a time instead (see `Making`).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn night_shift() -> Vec<f32> {
    let mut c = Composer::new();
    while !c.work(1 << 20) {}
    c.finish()
}

/// What the front end plays: the music, or the shipyard ambience
/// ([`crate::ambience`]). The player switches between them on the start-up
/// screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Track {
    #[default]
    NightShift,
    Shipyard,
}

impl Track {
    /// Its title, for the credit.
    pub fn title(self) -> &'static str {
        match self {
            Track::NightShift => "Night Shift",
            Track::Shipyard => "Shipyard",
        }
    }

    /// What it is, after the title in the credit.
    pub fn kind(self) -> &'static str {
        match self {
            Track::NightShift => "original score",
            Track::Shipyard => "ambience",
        }
    }

    /// The other one.
    pub fn other(self) -> Self {
        match self {
            Track::NightShift => Track::Shipyard,
            Track::Shipyard => Track::NightShift,
        }
    }

    /// Its slot among the tracks, 0 or 1.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Makes its loop in one go.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn make(self) -> Vec<f32> {
        match self {
            Track::NightShift => night_shift(),
            Track::Shipyard => crate::ambience::shipyard(),
        }
    }
}

/// A loop, being made away from the frame loop: on a thread of its own, or,
/// in a browser, a few milliseconds at a time each time it is asked.
pub struct Making {
    #[cfg(not(target_arch = "wasm32"))]
    done: std::sync::mpsc::Receiver<Vec<f32>>,
    #[cfg(target_arch = "wasm32")]
    slicer: Option<Slicer>,
}

/// A track's slice-at-a-time maker, for a browser.
#[cfg(target_arch = "wasm32")]
enum Slicer {
    NightShift(Box<Composer>),
    Shipyard(Box<crate::ambience::Shipyard>),
}

#[cfg(target_arch = "wasm32")]
impl Slicer {
    fn work(&mut self, budget: usize) -> bool {
        match self {
            Slicer::NightShift(c) => c.work(budget),
            Slicer::Shipyard(s) => s.work(budget),
        }
    }

    fn finish(self) -> Vec<f32> {
        match self {
            Slicer::NightShift(c) => c.finish(),
            Slicer::Shipyard(s) => s.finish(),
        }
    }
}

impl Making {
    /// Starts making `track`'s loop. `None` if no thread could be started for
    /// it.
    pub fn begin(track: Track) -> Option<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, done) = std::sync::mpsc::channel();
            std::thread::Builder::new()
                .name("music".into())
                .spawn(move || {
                    let _ = tx.send(track.make());
                })
                .map_err(|e| log::warn!("music: {e}"))
                .ok()?;
            Some(Self { done })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let slicer = match track {
                Track::NightShift => Slicer::NightShift(Box::default()),
                Track::Shipyard => Slicer::Shipyard(Box::default()),
            };
            Some(Self {
                slicer: Some(slicer),
            })
        }
    }

    /// The loop, once it is made; until then `None`. In a browser each call
    /// does a few milliseconds of the work.
    pub fn poll(&mut self) -> Option<Arc<[f32]>> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.done.try_recv().ok().map(Into::into)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let began = web_time::Instant::now();
            let c = self.slicer.as_mut()?;
            loop {
                if c.work(8192) {
                    return self.slicer.take().map(|c| c.finish().into());
                }
                if began.elapsed().as_secs_f32() > 0.004 {
                    return None;
                }
            }
        }
    }
}

/// How loud the music is against the game's master volume.
const GAIN: f32 = 0.55;

/// The music, playing on a loop on its own output stream until dropped.
///
/// The stream opens before the loop is made and plays silence until it is
/// handed one ([`Music::give`]), so a browser's first key press or click can
/// unlock it ([`Music::wake`]) while the loop is still being made.
pub struct Music {
    stream: cpal::Stream,
    /// The loop, from [`Music::give`] until the player picks it up.
    next: Arc<Mutex<Option<Arc<[f32]>>>>,
    given: bool,
    /// The level the music is heading for, 0 to 1, as `f32` bits.
    target: Arc<AtomicU32>,
    /// How far the level moves per output frame on its way there.
    step: Arc<AtomicU32>,
    rate: u32,
}

impl Music {
    /// Opens the default output, silent until it is given the loop, which then
    /// fades in over a second. `None`, with a log line, when there is no output
    /// to play it on.
    pub fn start() -> Option<Self> {
        let host = cpal::default_host();
        let device = host.default_output_device()?;
        let supported = device
            .default_output_config()
            .map_err(|e| log::warn!("music: {e}"))
            .ok()?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let rate = config.sample_rate;
        let channels = config.channels as usize;
        let target = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let step = Arc::new(AtomicU32::new(per_frame(1.0, rate).to_bits()));
        let next = Arc::new(Mutex::new(None));
        let player = Player {
            samples: Arc::from(Vec::new()),
            next: next.clone(),
            pos: 0.0,
            advance: f64::from(RATE) / f64::from(rate.max(1)),
            level: 0.0,
            target: target.clone(),
            step: step.clone(),
        };
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, config, player, channels),
            cpal::SampleFormat::I16 => build::<i16>(&device, config, player, channels),
            cpal::SampleFormat::I32 => build::<i32>(&device, config, player, channels),
            cpal::SampleFormat::U16 => build::<u16>(&device, config, player, channels),
            other => {
                log::warn!("music: unsupported sample format {other}");
                None
            }
        }?;
        if let Err(e) = stream.play() {
            log::warn!("music: {e}");
            return None;
        }
        Some(Self {
            stream,
            next,
            given: false,
            target,
            step,
            rate,
        })
    }

    /// Hands the player the loop to play.
    pub fn give(&mut self, samples: Arc<[f32]>) {
        if let Ok(mut next) = self.next.lock() {
            *next = Some(samples);
            self.given = true;
        }
    }

    /// Whether the player has been handed the loop.
    pub fn given(&self) -> bool {
        self.given
    }

    /// Starts the output if a browser held it back: a page may make sound only
    /// once it has been pressed or clicked, so this is called on each key press
    /// and click. Elsewhere the output is already running and this does
    /// nothing.
    pub fn wake(&self) {
        if cfg!(target_arch = "wasm32")
            && let Err(e) = self.stream.play()
        {
            log::debug!("music: {e}");
        }
    }

    /// Fades to silence over `seconds`. The stream keeps running (silently)
    /// until the `Music` is dropped.
    pub fn fade_out(&self, seconds: f32) {
        self.step
            .store(per_frame(seconds, self.rate).to_bits(), Ordering::Relaxed);
        self.target.store(0.0f32.to_bits(), Ordering::Relaxed);
    }
}

fn per_frame(seconds: f32, rate: u32) -> f32 {
    1.0 / (seconds.max(0.01) * rate.max(1) as f32)
}

struct Player {
    /// The loop being played; empty (silence) until one is handed over.
    samples: Arc<[f32]>,
    next: Arc<Mutex<Option<Arc<[f32]>>>>,
    /// Position in frames of the loop; fractional, so any device rate steps it.
    pos: f64,
    advance: f64,
    level: f32,
    target: Arc<AtomicU32>,
    step: Arc<AtomicU32>,
}

impl Player {
    fn fill<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], channels: usize) {
        if self.samples.is_empty()
            && let Ok(mut next) = self.next.try_lock()
            && let Some(samples) = next.take()
        {
            self.samples = samples;
        }
        let frames = self.samples.len() / 2;
        let target = f32::from_bits(self.target.load(Ordering::Relaxed));
        let step = f32::from_bits(self.step.load(Ordering::Relaxed));
        let volume = crate::audio::music_level() * GAIN;
        for frame in out.chunks_mut(channels.max(1)) {
            let (l, r) = if frames == 0 {
                (0.0, 0.0)
            } else {
                let i = self.pos as usize % frames;
                let j = (i + 1) % frames;
                let f = (self.pos - self.pos.floor()) as f32;
                let at = |k: usize, c: usize| self.samples[k * 2 + c];
                (
                    at(i, 0) + (at(j, 0) - at(i, 0)) * f,
                    at(i, 1) + (at(j, 1) - at(i, 1)) * f,
                )
            };
            if frames == 0 {
                // Nothing to play yet: the fade in waits for the loop.
            } else if self.level < target {
                self.level = (self.level + step).min(target);
            } else if self.level > target {
                self.level = (self.level - step).max(target);
            }
            let g = self.level * volume;
            if channels == 1 {
                frame[0] = T::from_sample((l + r) * 0.5 * g);
            } else {
                frame[0] = T::from_sample(l * g);
                frame[1] = T::from_sample(r * g);
                for s in frame.iter_mut().skip(2) {
                    *s = T::from_sample(0.0);
                }
            }
            if frames > 0 {
                self.pos = (self.pos + self.advance) % frames as f64;
            }
        }
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut player: Player,
    channels: usize,
) -> Option<cpal::Stream> {
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| player.fill(data, channels),
            |e| log::warn!("music stream: {e}"),
            None,
        )
        .map_err(|e| log::warn!("music: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_is_the_same_every_time_it_is_made() {
        let a = night_shift();
        let b = night_shift();
        assert_eq!(a.len(), b.len());
        assert!(a == b);
        assert_eq!(a.len(), (SECONDS * RATE as f32) as usize * 2);
    }

    /// The loop is the piece it was when it was first made (#185): its overall
    /// level and energy, and samples spread across it, as they were then. Not
    /// to the bit, since `sin`, `tanh` and `powf` may differ in their last bit
    /// from one platform's maths library to another's, but far closer than any
    /// change to a note, the delay or the mix would leave it.
    #[test]
    fn the_loop_is_the_piece_it_was_first_made_as() {
        let s = night_shift();
        assert_eq!(s.len(), 2_116_800);
        let abs: f64 = s.iter().map(|&v| f64::from(v).abs()).sum();
        let sq: f64 = s.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
        let close = |got: f64, want: f64, what: &str| {
            assert!(
                (got - want).abs() <= want.abs() * 1e-4,
                "{what}: {got}, was {want}"
            );
        };
        close(abs, 285_394.727_321_482, "sum of magnitudes");
        close(sq, 60_170.328_705_867_716, "energy");
        for (i, want) in [
            (0, -0.116_302_78),
            (1, -0.085_954_06),
            (12_345, -0.052_746_806),
            (529_200, -0.073_742_52),
            (1_058_401, -0.137_143_52),
            (1_587_600, -0.107_395_13),
            (2_116_799, -0.071_087_89),
        ] {
            assert!(
                (s[i] - want).abs() < 1e-4,
                "sample {i}: {}, was {want}",
                s[i]
            );
        }
    }

    #[test]
    fn the_loop_made_a_slice_at_a_time_is_the_loop_made_in_one_go() {
        let whole = night_shift();
        let mut c = Composer::new();
        let mut calls = 0;
        while !c.work(5_000) {
            calls += 1;
        }
        assert!(calls > 100, "only {calls} slices");
        assert!(c.finish() == whole);
    }

    #[test]
    fn an_unfinished_loop_hands_over_nothing() {
        let mut c = Composer::new();
        assert!(!c.work(10));
        assert!(c.finish().is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_loop_is_made_on_its_own_thread() {
        let mut m = Making::begin(Track::NightShift).expect("a thread");
        let began = web_time::Instant::now();
        let samples = loop {
            if let Some(s) = m.poll() {
                break s;
            }
            assert!(began.elapsed().as_secs() < 120, "never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(*samples == *night_shift());
    }

    #[test]
    fn the_loop_is_loud_enough_never_clips_and_has_no_click_at_the_seam() {
        let s = night_shift();
        let peak = s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.3 && peak < 1.0, "peak {peak}");
        let n = s.len();
        // The last frame and the first are as close as any two neighbours: the
        // notes and the delay wrap round, so the end runs into the start.
        let seam = (s[0] - s[n - 2]).abs().max((s[1] - s[n - 1]).abs());
        let typical = s
            .chunks(2)
            .zip(s.chunks(2).skip(1))
            .map(|(a, b)| (a[0] - b[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(seam <= typical, "seam {seam}, largest step {typical}");
    }

    #[test]
    fn a_player_is_silent_until_it_is_given_the_loop_then_fades_in() {
        let next = Arc::new(Mutex::new(None));
        let mut p = Player {
            samples: Arc::from(Vec::new()),
            next: next.clone(),
            pos: 0.0,
            advance: 1.0,
            level: 0.0,
            target: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            step: Arc::new(AtomicU32::new(0.25f32.to_bits())),
        };
        let mut out = [1.0f32; 40];
        p.fill(&mut out, 2);
        assert!(out.iter().all(|&v| v == 0.0));
        assert_eq!(p.level, 0.0, "the fade in waited");
        *next.lock().unwrap() = Some(vec![0.5f32; 200].into());
        p.fill(&mut out, 2);
        assert_eq!(p.samples.len(), 200);
        assert_eq!(p.level, 1.0);
        assert!(next.lock().unwrap().is_none());
    }

    #[test]
    fn a_player_fades_out_to_silence() {
        let samples: Arc<[f32]> = vec![0.5; 200].into();
        let target = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let step = Arc::new(AtomicU32::new(0.1f32.to_bits()));
        let mut p = Player {
            samples,
            next: Arc::new(Mutex::new(None)),
            pos: 0.0,
            advance: 1.0,
            level: 1.0,
            target: target.clone(),
            step,
        };
        target.store(0.0f32.to_bits(), Ordering::Relaxed);
        let mut out = [0.0f32; 60];
        p.fill(&mut out, 2);
        assert_eq!(out[58], 0.0);
        assert_eq!(out[59], 0.0);
        assert!(p.level == 0.0);
    }
}
