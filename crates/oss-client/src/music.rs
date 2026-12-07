//! The front end's music: "Night Shift", an ambient loop made in code.
//!
//! It is synthesised from nothing at start-up -- a few oscillators, a delay and
//! some hiss -- so the client ships no recording and the piece is the project's
//! own work under the client's licence. [`night_shift`] makes the samples and
//! [`Music`] plays them on a loop on their own output stream, apart from the
//! game's [`crate::audio::Audio`], so the music can run on the start-up screen,
//! where no game (and no `Audio`) exists yet.

use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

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

    fn play(&mut self, saw: bool, n: Note) {
        let frames = self.left.len();
        let rate = RATE as f32;
        let first = (n.start * rate) as usize;
        let count = (n.dur * rate) as usize;
        let mut phase = self.rng.next() * TABLE as f32;
        let (gl, gr) = ((n.pan * PI / 2.0).cos(), (n.pan * PI / 2.0).sin());
        let table = if saw { &self.saw } else { &self.sine };
        for k in 0..count {
            let i = (first + k) % frames;
            let t = k as f32 / rate;
            let env = (t / n.attack).min(1.0) * ((n.dur - t) / n.release).min(1.0);
            let f = n.freq * (1.0 + n.detune + n.vibrato * (2.0 * PI * 0.21 * (n.start + t)).sin());
            phase = (phase + f * TABLE as f32 / rate) % TABLE as f32;
            let s = table[phase as usize % TABLE] * env * n.amp;
            self.left[i] += s * gl;
            self.right[i] += s * gr;
        }
    }
}

/// Makes the loop: interleaved stereo (left, right) at [`RATE`], peaking a
/// little under full scale, and seamless end to start.
pub fn night_shift() -> Vec<f32> {
    let frames = (SECONDS * RATE as f32) as usize;
    let mut s = Synth::new(frames);
    for pass in 0..2 {
        for (c, chord) in CHORDS.iter().enumerate() {
            let start = pass as f32 * PASS + c as f32 * CHORD_LEN;
            // The pad: two detuned soft saws a note, a slow swell, running on
            // into the next chord.
            for &m in &chord[1..] {
                for (detune, pan) in [(-0.004, 0.25), (0.004, 0.75)] {
                    s.play(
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
                    );
                }
            }
            // Sub bass, and the root an octave up.
            for (m, amp, attack) in [(chord[0] - 12, 0.16, 0.4), (chord[0], 0.05, 0.6)] {
                s.play(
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
                );
            }
            // The arpeggio, on the second pass only, so the loop builds:
            // eighth notes up the chord and back down.
            if pass == 1 {
                let mut notes: Vec<i32> = chord[2..].to_vec();
                notes.extend(chord[2..chord.len() - 1].iter().rev());
                let eighths = (CHORD_LEN / (BEAT / 2.0)) as usize;
                for k in 0..eighths {
                    s.play(
                        false,
                        Note {
                            freq: hz(notes[k % notes.len()] + 12),
                            start: start + k as f32 * BEAT / 2.0,
                            dur: 0.9,
                            amp: 0.05,
                            pan: 0.3 + 0.4 * (k % 2) as f32,
                            attack: 0.005,
                            release: 0.85,
                            detune: 0.0,
                            vibrato: 0.0,
                        },
                    );
                }
            }
        }
    }
    // A ping-pong delay over the whole mix, wrapped so its tail lands back at
    // the start.
    let d = (BEAT * 0.75 * RATE as f32) as usize;
    for _ in 0..3 {
        let (l2, r2) = (s.left.clone(), s.right.clone());
        for i in 0..frames {
            let j = (i + frames - d) % frames;
            s.left[i] = l2[i] + 0.28 * r2[j];
            s.right[i] = r2[i] + 0.28 * l2[j];
        }
    }
    // Faint radio hiss, low-passed.
    let mut h = 0.0f32;
    for i in 0..frames {
        h = h * 0.96 + (s.rng.next() * 2.0 - 1.0) * 0.04;
        s.left[i] += h * 0.012;
        s.right[i] += h * 0.012;
    }
    let peak = s
        .left
        .iter()
        .chain(&s.right)
        .fold(0.0f32, |m, v| m.max(v.abs()))
        .max(1e-6);
    let g = 0.7 / peak;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        out.push((s.left[i] * g).tanh());
        out.push((s.right[i] * g).tanh());
    }
    out
}

/// How loud the music is against the game's master volume.
const GAIN: f32 = 0.55;

/// The music, playing on a loop on its own output stream until dropped.
pub struct Music {
    _stream: cpal::Stream,
    /// The level the music is heading for, 0 to 1, as `f32` bits.
    target: Arc<AtomicU32>,
    /// How far the level moves per output frame on its way there.
    step: Arc<AtomicU32>,
    rate: u32,
}

impl Music {
    /// Opens the default output and starts the loop, fading in over a second.
    /// `None`, with a log line, when there is no output to play it on.
    pub fn start(samples: Arc<[f32]>) -> Option<Self> {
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
        let player = Player {
            samples,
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
            _stream: stream,
            target,
            step,
            rate,
        })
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
    samples: Arc<[f32]>,
    /// Position in frames of the loop; fractional, so any device rate steps it.
    pos: f64,
    advance: f64,
    level: f32,
    target: Arc<AtomicU32>,
    step: Arc<AtomicU32>,
}

impl Player {
    fn fill<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], channels: usize) {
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
            if self.level < target {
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
    fn a_player_fades_out_to_silence() {
        let samples: Arc<[f32]> = vec![0.5; 200].into();
        let target = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let step = Arc::new(AtomicU32::new(0.1f32.to_bits()));
        let mut p = Player {
            samples,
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
