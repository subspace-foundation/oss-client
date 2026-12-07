//! Minimal sound mixer on cpal: one-shot effects plus a few looping channels.
//!
//! Sounds are decoded once, mixed down to mono and resampled to the device rate at
//! load time. The audio callback owns all voices and receives commands over a channel,
//! so it never blocks on the game thread.
//!
//! Every sound plays in a [`Category`] with its own volume ([`Mix`], the `[audio]`
//! settings), on top of the master volume. The levels live in shared atomics that the
//! audio callback reads once per buffer, so a change applies at once, without a restart.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use oss_assets::{AssetDirs, Sound};

/// Most simultaneous one-shot voices; the oldest is dropped beyond this.
const MAX_VOICES: usize = 48;
/// Looping channels (engine thrust, reverse thrust).
pub const LOOP_CHANNELS: usize = 2;

type Samples = Arc<[f32]>;

/// What a sound is, for its volume slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    /// Weapons and the game's other effects: guns, bombs, mines, explosions, items,
    /// bounces and warps.
    Weapons,
    /// Interface sounds: toggles (X-radar, stealth, cloak, antiwarp, multifire),
    /// prizes, flags and goals.
    Ui,
    /// Voice: the Voice Menu pack's clips.
    Voice,
    /// The engine: thrust and reverse thrust (the looping channels).
    Engine,
    /// Packs' own sounds, other than the Voice Menu's clips: a zone's packs
    /// get a slider of their own, apart from the game's interface sounds.
    Packs,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Self::Weapons,
        Self::Ui,
        Self::Voice,
        Self::Engine,
        Self::Packs,
    ];

    /// The `[audio]` key of this category's volume.
    pub fn key(self) -> &'static str {
        match self {
            Self::Weapons => "weapons",
            Self::Ui => "ui",
            Self::Voice => "voice",
            Self::Engine => "engine",
            Self::Packs => "packs",
        }
    }

    /// The category whose `[audio]` key is `key`.
    pub fn from_key(key: &str) -> Option<Category> {
        Self::ALL.into_iter().find(|c| c.key() == key)
    }

    fn index(self) -> usize {
        self as usize
    }

    /// The category of a sound played by name: a stock sound, or a pack's sound
    /// under its cache key `pack:<pack id>:<generation>:<path>` (see
    /// `game::packs::sound_key`).
    pub fn of_sound(name: &str) -> Category {
        if let Some(rest) = name.strip_prefix("pack:") {
            let pack = rest.split(':').next().unwrap_or("");
            return Self::of_pack(pack);
        }
        match name {
            "thrust" | "rev" => Self::Engine,
            "xradar" | "off" | "stealth" | "cloak" | "antiwarp" | "multion" | "multioff"
            | "prize" | "flag" | "goal" => Self::Ui,
            _ => Self::Weapons,
        }
    }

    /// The category of a pack's sounds: the Voice Menu's clips are voice; other
    /// packs' sounds are pack sounds.
    pub fn of_pack(pack_id: &str) -> Category {
        if pack_id == VOICE_MENU_PACK {
            Self::Voice
        } else {
            Self::Packs
        }
    }
}

/// The Voice Menu pack (spec page `voice-menu`).
pub const VOICE_MENU_PACK: &str = "example.voice-menu";

/// Volume per category, each 0-100 (the `[audio]` keys `weapons`, `ui`, `voice`,
/// `engine` and `packs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mix {
    pub weapons: u32,
    pub ui: u32,
    pub voice: u32,
    pub engine: u32,
    pub packs: u32,
}

impl Default for Mix {
    fn default() -> Self {
        Self {
            weapons: 100,
            ui: 100,
            voice: 100,
            engine: 100,
            packs: 100,
        }
    }
}

impl Mix {
    pub fn get(&self, c: Category) -> u32 {
        match c {
            Category::Weapons => self.weapons,
            Category::Ui => self.ui,
            Category::Voice => self.voice,
            Category::Engine => self.engine,
            Category::Packs => self.packs,
        }
    }

    pub fn get_mut(&mut self, c: Category) -> &mut u32 {
        match c {
            Category::Weapons => &mut self.weapons,
            Category::Ui => &mut self.ui,
            Category::Voice => &mut self.voice,
            Category::Engine => &mut self.engine,
            Category::Packs => &mut self.packs,
        }
    }
}

/// The levels the mixer reads: master volume, mute and one level per category,
/// each a 0-1 gain stored as `f32` bits.
pub struct Levels {
    master: AtomicU32,
    muted: AtomicBool,
    category: [AtomicU32; Category::ALL.len()],
}

impl Levels {
    fn new(master: u32, mix: Mix) -> Self {
        let l = Self {
            master: AtomicU32::new(0),
            muted: AtomicBool::new(false),
            category: Default::default(),
        };
        l.set_master(master);
        l.set_mix(mix);
        l
    }

    pub fn set_master(&self, volume: u32) {
        self.master
            .store(percent(volume).to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn set_mix(&self, mix: Mix) {
        for c in Category::ALL {
            self.category[c.index()].store(percent(mix.get(c)).to_bits(), Ordering::Relaxed);
        }
    }

    /// Master gain (0 when muted) and the gain of each category.
    fn snapshot(&self) -> (f32, [f32; Category::ALL.len()]) {
        let master = if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.master.load(Ordering::Relaxed))
        };
        let cat = std::array::from_fn(|i| f32::from_bits(self.category[i].load(Ordering::Relaxed)));
        (master, cat)
    }
}

fn percent(v: u32) -> f32 {
    v.min(100) as f32 / 100.0
}

/// The levels every [`Audio`] plays at. Settings change them with [`apply_settings`]
/// whether or not a game (and its `Audio`) is running.
static LEVELS: LazyLock<Arc<Levels>> = LazyLock::new(|| Arc::new(Levels::new(60, Mix::default())));

/// The gain the front end's music plays at: the master volume, or 0 when the
/// sound is muted. Read by [`crate::music`] on its own output stream.
pub fn music_level() -> f32 {
    LEVELS.snapshot().0
}

/// Applies the `[audio]` settings to every sound, now and later: master volume, mute
/// and the category volumes.
pub fn apply_settings(volume: u32, mute: bool, mix: Mix) {
    LEVELS.set_master(volume);
    LEVELS.set_muted(mute);
    LEVELS.set_mix(mix);
}

enum Command {
    Play {
        samples: Samples,
        category: Category,
        gain: f32,
        pan: f32,
    },
    Loop {
        channel: usize,
        samples: Option<Samples>,
        gain: f32,
        /// Playback rate: 1.0 as recorded, higher is higher in pitch.
        rate: f32,
    },
}

struct Voice {
    samples: Samples,
    pos: usize,
    category: Category,
    gain: f32,
    pan: f32,
}

#[derive(Default)]
struct LoopVoice {
    samples: Option<Samples>,
    /// Position in samples; fractional, so a rate other than 1 can step it.
    pos: f64,
    gain: f32,
    rate: f32,
}

struct Mixer {
    rx: Receiver<Command>,
    voices: Vec<Voice>,
    loops: [LoopVoice; LOOP_CHANNELS],
    levels: Arc<Levels>,
}

impl Mixer {
    fn drain(&mut self) {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                Command::Play {
                    samples,
                    category,
                    gain,
                    pan,
                } => {
                    if self.voices.len() >= MAX_VOICES {
                        self.voices.remove(0);
                    }
                    self.voices.push(Voice {
                        samples,
                        pos: 0,
                        category,
                        gain,
                        pan,
                    });
                }
                Command::Loop {
                    channel,
                    samples,
                    gain,
                    rate,
                } => {
                    if let Some(l) = self.loops.get_mut(channel) {
                        let same = match (&l.samples, &samples) {
                            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                            _ => false,
                        };
                        if !same {
                            l.pos = 0.0;
                        }
                        l.samples = samples;
                        l.gain = gain;
                        l.rate = rate;
                    }
                }
            }
        }
    }

    fn fill<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], channels: usize) {
        self.drain();
        let (master, cat) = self.levels.snapshot();
        let engine = cat[Category::Engine.index()];
        let channels = channels.max(1);
        for frame in out.chunks_mut(channels) {
            let (mut l, mut r) = (0.0f32, 0.0f32);
            for v in &mut self.voices {
                if let Some(&s) = v.samples.get(v.pos) {
                    let s = s * v.gain * cat[v.category.index()];
                    l += s * (1.0 - v.pan.max(0.0));
                    r += s * (1.0 + v.pan.min(0.0));
                    v.pos += 1;
                }
            }
            for lp in &mut self.loops {
                if let Some(samples) = &lp.samples
                    && !samples.is_empty()
                {
                    let n = samples.len();
                    let s = samples[lp.pos as usize % n] * lp.gain * engine;
                    l += s;
                    r += s;
                    lp.pos = (lp.pos + f64::from(lp.rate.clamp(0.25, 4.0))) % n as f64;
                }
            }
            // Soft clip so many overlapping sounds don't wrap or crackle.
            let (l, r) = ((l * master).tanh(), (r * master).tanh());
            if channels == 1 {
                frame[0] = T::from_sample((l + r) * 0.5);
            } else {
                frame[0] = T::from_sample(l);
                frame[1] = T::from_sample(r);
                for s in frame.iter_mut().skip(2) {
                    *s = T::from_sample(0.0);
                }
            }
        }
        self.voices.retain(|v| v.pos < v.samples.len());
    }
}

pub struct Audio {
    _stream: cpal::Stream,
    tx: Sender<Command>,
    rate: u32,
    dir: AssetDirs,
    cache: HashMap<String, Option<Samples>>,
}

impl Audio {
    /// Opens the default output device. Returns `None` (with a log line) when there is
    /// no usable audio device, so the game runs silently. `volume` is the master
    /// volume; the category volumes are the ones last given to [`apply_settings`].
    pub fn new(dir: &AssetDirs, volume: u32) -> Option<Self> {
        let host = cpal::default_host();
        let device = host.default_output_device().or_else(|| {
            log::warn!("no audio output device; sound disabled");
            None
        })?;
        let supported = device
            .default_output_config()
            .map_err(|e| log::warn!("audio: {e}; sound disabled"))
            .ok()?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let rate = config.sample_rate;
        let channels = config.channels as usize;
        let (tx, rx) = channel();
        let mixer = Mixer {
            rx,
            voices: Vec::new(),
            loops: Default::default(),
            levels: LEVELS.clone(),
        };
        LEVELS.set_master(volume);
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, config, mixer, channels),
            cpal::SampleFormat::I16 => build::<i16>(&device, config, mixer, channels),
            cpal::SampleFormat::I32 => build::<i32>(&device, config, mixer, channels),
            cpal::SampleFormat::U16 => build::<u16>(&device, config, mixer, channels),
            other => {
                log::warn!("audio: unsupported sample format {other}; sound disabled");
                return None;
            }
        }?;
        if let Err(e) = stream.play() {
            log::warn!("audio: {e}; sound disabled");
            return None;
        }
        log::info!("audio: {rate} Hz, {channels} channels, {format}");
        Some(Self {
            _stream: stream,
            tx,
            rate,
            dir: dir.clone(),
            cache: HashMap::new(),
        })
    }

    fn samples(&mut self, name: &str) -> Option<Samples> {
        if let Some(s) = self.cache.get(name) {
            return s.clone();
        }
        let loaded = match self.dir.load_sound(name) {
            Ok(snd) => Some(to_mono_resampled(&snd, self.rate)),
            // The browser build has no game sounds of its own (only packs'),
            // so a missing one there is expected, not worth a warning each.
            Err(e) if cfg!(target_arch = "wasm32") => {
                log::debug!("{e}");
                None
            }
            Err(e) => {
                log::warn!("{e}");
                None
            }
        };
        self.cache.insert(name.to_string(), loaded.clone());
        loaded
    }

    /// Loads sounds ahead of time so the first play doesn't hitch.
    pub fn preload(&mut self, names: &[&str]) {
        for n in names {
            let _ = self.samples(n);
        }
    }

    /// Plays a sound once, in its [`Category::of_sound`]. `pan` is -1 (left) to 1 (right).
    pub fn play(&mut self, name: &str, gain: f32, pan: f32) {
        self.play_in(Category::of_sound(name), name, gain, pan);
    }

    /// Plays a sound once in `category`.
    pub fn play_in(&mut self, category: Category, name: &str, gain: f32, pan: f32) {
        if gain <= 0.01 {
            return;
        }
        if let Some(samples) = self.samples(name) {
            let _ = self.tx.send(Command::Play {
                samples,
                category,
                gain,
                pan: pan.clamp(-1.0, 1.0),
            });
        }
    }

    /// Plays a sound that is not in the asset folders (a pack's own), decoded
    /// from `data` the first time `key` is played and cached under it.
    pub fn play_data(&mut self, key: &str, data: &[u8], gain: f32, pan: f32) {
        if !self.cache.contains_key(key) {
            let decoded = match oss_assets::decode_wave(data) {
                Ok(snd) => Some(to_mono_resampled(&snd, self.rate)),
                Err(e) => {
                    log::warn!("{key}: {e}");
                    None
                }
            };
            self.cache.insert(key.to_string(), decoded);
        }
        self.play(key, gain, pan);
    }

    /// Master volume, 0-100.
    pub fn set_volume(&mut self, volume: u32) {
        LEVELS.set_master(volume);
    }

    /// Sets (or clears, with `None`) a looping channel. Loops play in [`Category::Engine`].
    ///
    /// It plays at `rate` times its recorded speed: 1 as recorded, higher is
    /// higher in pitch (clamped to 0.25-4). The position carries on when only
    /// the rate or gain changes, so a rising pitch does not restart the sound.
    pub fn set_loop(&mut self, channel: usize, name: Option<&str>, gain: f32, rate: f32) {
        let samples = name.and_then(|n| self.samples(n));
        let _ = self.tx.send(Command::Loop {
            channel,
            samples,
            gain,
            rate,
        });
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut mixer: Mixer,
    channels: usize,
) -> Option<cpal::Stream> {
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| mixer.fill(data, channels),
            |e| log::warn!("audio stream: {e}"),
            None,
        )
        .map_err(|e| log::warn!("audio: {e}; sound disabled"))
        .ok()
}

/// The lowest rate a sound is played at, in Hz (telephone audio is 8000).
const MIN_SOURCE_RATE: u32 = 1000;
/// The longest a sound plays, in seconds: the most a resampled sound holds.
const MAX_SECONDS: u32 = 60;

/// Mixes to mono f32 and linearly resamples to `rate`.
pub fn to_mono_resampled(snd: &Sound, rate: u32) -> Samples {
    // A file can declare any rate (a pack's sound comes off the network), and
    // the output grows by the ratio: 1 Hz played at 48 kHz is 48 000 times
    // the input. Below MIN_SOURCE_RATE it is played as that rate instead, and
    // nothing comes out longer than MAX_SECONDS.
    let ch = snd.channels.max(1) as usize;
    let mono: Vec<f32> = snd
        .samples
        .chunks(ch)
        .map(|f| f.iter().map(|&s| s as f32 / 32768.0).sum::<f32>() / ch as f32)
        .collect();
    if snd.sample_rate == rate || mono.len() < 2 || rate == 0 {
        return mono.into();
    }
    let step = snd.sample_rate.max(MIN_SOURCE_RATE) as f64 / rate as f64;
    let out_len = (((mono.len() - 1) as f64 / step).floor() as usize + 1)
        .min(rate as usize * MAX_SECONDS as usize);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let p = i as f64 * step;
        let i0 = p.floor() as usize;
        let i1 = (i0 + 1).min(mono.len() - 1);
        let t = (p - i0 as f64) as f32;
        out.push(mono[i0] * (1.0 - t) + mono[i1] * t);
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sound declaring an absurd rate (a pack's file) must not blow up to
    /// gigabytes when resampled: it is played as MIN_SOURCE_RATE, and nothing
    /// comes out longer than MAX_SECONDS.
    #[test]
    fn a_tiny_declared_rate_cannot_blow_up_the_output() {
        let snd = Sound {
            sample_rate: 1,
            channels: 1,
            samples: vec![1000; 100_000],
        };
        let out = to_mono_resampled(&snd, 48_000);
        assert_eq!(out.len(), 48_000 * MAX_SECONDS as usize);
        let short = Sound {
            sample_rate: 1,
            channels: 1,
            samples: vec![1000; 11],
        };
        // 10 gaps at 1000 Hz is 10 ms: 480 samples (plus the first) at 48 kHz.
        assert_eq!(to_mono_resampled(&short, 48_000).len(), 481);
    }

    #[test]
    fn resamples_length_and_endpoints() {
        let snd = Sound {
            sample_rate: 11025,
            channels: 1,
            samples: vec![0, 16384, 32767, 0],
        };
        let out = to_mono_resampled(&snd, 44100);
        assert_eq!(out.len(), 13);
        assert_eq!(out[0], 0.0);
        assert!((out[4] - 0.5).abs() < 1e-3);
        let stereo = Sound {
            sample_rate: 8000,
            channels: 2,
            samples: vec![32767, -32767, 16384, 16384],
        };
        let out = to_mono_resampled(&stereo, 8000);
        assert_eq!(out.len(), 2);
        assert!(out[0].abs() < 1e-3 && (out[1] - 0.5).abs() < 1e-3);
    }

    fn mixer(master: u32, mix: Mix) -> (Sender<Command>, Mixer, Arc<Levels>) {
        let (tx, rx) = channel();
        let levels = Arc::new(Levels::new(master, mix));
        let m = Mixer {
            rx,
            voices: Vec::new(),
            loops: Default::default(),
            levels: levels.clone(),
        };
        (tx, m, levels)
    }

    fn play(tx: &Sender<Command>, name: &str) {
        tx.send(Command::Play {
            samples: vec![0.25; 4].into(),
            category: Category::of_sound(name),
            gain: 1.0,
            pan: 0.0,
        })
        .unwrap();
    }

    /// Left channel of the first frame after playing `name` once.
    fn level(m: &mut Mixer, tx: &Sender<Command>, name: &str) -> f32 {
        play(tx, name);
        let mut out = [0.0f32; 8];
        m.fill(&mut out, 2);
        m.voices.clear();
        out[0]
    }

    #[test]
    fn mixer_plays_and_finishes() {
        let (tx, mut m, _) = mixer(100, Mix::default());
        tx.send(Command::Play {
            samples: vec![0.5; 4].into(),
            category: Category::Weapons,
            gain: 1.0,
            pan: 0.0,
        })
        .unwrap();
        let mut out = [0.0f32; 12];
        m.fill(&mut out, 2);
        assert!(out[0] > 0.4 && out[1] > 0.4);
        assert_eq!(out[8], 0.0);
        assert!(m.voices.is_empty());
    }

    #[test]
    fn sounds_fall_in_their_categories() {
        assert_eq!(Category::of_sound("gun1"), Category::Weapons);
        assert_eq!(Category::of_sound("explode1"), Category::Weapons);
        assert_eq!(Category::of_sound("thrust"), Category::Engine);
        assert_eq!(Category::of_sound("xradar"), Category::Ui);
        assert_eq!(Category::of_sound("prize"), Category::Ui);
        assert_eq!(
            Category::of_sound("pack:example.voice-menu:sounds/clip1.wav"),
            Category::Voice
        );
        assert_eq!(
            Category::of_sound("pack:example.other:sounds/gun1"),
            Category::Packs
        );
    }

    /// The acceptance check: the weapons slider does not change UI beeps.
    #[test]
    fn the_weapons_slider_leaves_ui_sounds_alone() {
        let (tx, mut m, levels) = mixer(100, Mix::default());
        let ui_before = level(&mut m, &tx, "xradar");
        let gun_before = level(&mut m, &tx, "gun1");
        assert!(ui_before > 0.2 && gun_before > 0.2);

        levels.set_mix(Mix {
            weapons: 0,
            ..Mix::default()
        });
        assert_eq!(level(&mut m, &tx, "xradar"), ui_before);
        assert_eq!(level(&mut m, &tx, "gun1"), 0.0);

        levels.set_mix(Mix {
            weapons: 50,
            ..Mix::default()
        });
        assert_eq!(level(&mut m, &tx, "xradar"), ui_before);
        let half = level(&mut m, &tx, "gun1");
        assert!(half > 0.0 && half < gun_before, "{half} vs {gun_before}");
    }

    #[test]
    fn engine_loops_follow_the_engine_slider_and_mute_silences_all() {
        let (tx, mut m, levels) = mixer(100, Mix::default());
        tx.send(Command::Loop {
            channel: 0,
            samples: Some(vec![0.25; 4].into()),
            gain: 1.0,
            rate: 1.0,
        })
        .unwrap();
        let mut out = [0.0f32; 4];
        m.fill(&mut out, 2);
        assert!(out[0] > 0.2);

        levels.set_mix(Mix {
            engine: 0,
            ..Mix::default()
        });
        m.fill(&mut out, 2);
        assert_eq!(out[0], 0.0);
        assert!(
            level(&mut m, &tx, "prize") > 0.2,
            "other categories still play"
        );

        levels.set_mix(Mix::default());
        levels.set_muted(true);
        assert_eq!(level(&mut m, &tx, "prize"), 0.0);
        m.fill(&mut out, 2);
        assert_eq!(out[0], 0.0);
    }

    /// Engine pitch: a loop at rate 2 steps two samples a frame, and changing
    /// only the rate keeps its place rather than starting the sound again.
    #[test]
    fn a_loop_rate_steps_faster_and_keeps_its_place() {
        let ramp: Samples = (0..16).map(|i| i as f32 * 0.02).collect::<Vec<_>>().into();
        let left = |m: &mut Mixer, frames: usize| {
            let mut out = vec![0.0f32; frames * 2];
            m.fill(&mut out, 2);
            out.chunks(2).map(|f| f[0]).collect::<Vec<_>>()
        };
        let send = |tx: &Sender<Command>, rate: f32| {
            tx.send(Command::Loop {
                channel: 0,
                samples: Some(ramp.clone()),
                gain: 1.0,
                rate,
            })
            .unwrap();
        };
        let (tx, mut m, _) = mixer(100, Mix::default());
        send(&tx, 1.0);
        let normal = left(&mut m, 4);
        let (tx2, mut m2, _) = mixer(100, Mix::default());
        send(&tx2, 2.0);
        let fast = left(&mut m2, 4);
        // the same first sample, then twice as far along
        assert_eq!(fast[0], normal[0]);
        assert!(fast[3] > normal[3]);
        let (tx3, mut m3, _) = mixer(100, Mix::default());
        send(&tx3, 2.0);
        let mut want = vec![0.0f32; 2 * 2];
        m3.fill(&mut want, 2);
        assert_eq!(
            fast[3],
            left(&mut m3, 2)[1],
            "rate 2 reaches sample 6 on frame 4"
        );
        // now at rate 1, mid-loop: the next frame carries on from sample 4
        send(&tx, 1.0);
        let next = left(&mut m, 1)[0];
        assert!(
            next > normal[3],
            "kept its place: {next} after {}",
            normal[3]
        );
    }

    #[test]
    fn master_volume_scales_every_category() {
        let (tx, mut m, levels) = mixer(100, Mix::default());
        let full = level(&mut m, &tx, "voice");
        levels.set_master(50);
        let half = level(&mut m, &tx, "voice");
        assert!(half > 0.0 && half < full);
    }
}
