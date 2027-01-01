//! Minimal sound mixer on cpal: one-shot effects plus a few looping channels.
//!
//! Sounds are decoded once, mixed down to mono and resampled to the device rate at
//! load time. The audio callback owns all voices and receives commands over a channel,
//! so it never blocks on the game thread.
//!
//! Every sound plays in a [`Category`] with its own volume ([`Mix`], the `[audio]`
//! settings), on top of the master volume. The levels live in shared atomics that the
//! audio callback reads once per buffer, so a change applies at once, without a restart.
//!
//! Packs' sounds and music follow `lua-client-api` "Sound and music (API 2)":
//! pack sounds play under the sound-effects (weapons) level, at most
//! [`MAX_PACK_VOICES`] of a pack's at once, and give up their voices to the
//! game's own; each pack has one music track, of which the most recently
//! started is heard ([`pack`] decodes them within the sound limits).

mod pack;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use oss_assets::{AssetDirs, Sound};
pub use pack::Stream;

/// Most simultaneous one-shot voices; the oldest is dropped beyond this.
const MAX_VOICES: usize = 48;
/// Looping channels (engine thrust, reverse thrust).
pub const LOOP_CHANNELS: usize = 2;
/// The most of one pack's sounds that play at once.
pub const MAX_PACK_VOICES: usize = 16;
/// How long a track that is no longer the one heard takes to fall silent,
/// or to rise again when it is, in seconds.
const DUCK_SECONDS: f32 = 1.0;

/// A sound held for the mixer, mono at the rate it plays at: the game's own
/// as `f32`, a pack's as 16-bit, so what a pack holds is what its budget
/// counts.
#[derive(Clone)]
enum Samples {
    F32(Arc<[f32]>),
    I16(Arc<[i16]>),
}

impl Samples {
    fn len(&self) -> usize {
        match self {
            Self::F32(s) => s.len(),
            Self::I16(s) => s.len(),
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Sample `i`, -1 to 1.
    fn get(&self, i: usize) -> Option<f32> {
        match self {
            Self::F32(s) => s.get(i).copied(),
            Self::I16(s) => s.get(i).map(|&v| f32::from(v) / 32768.0),
        }
    }

    /// The bytes it holds.
    fn bytes(&self) -> usize {
        match self {
            Self::F32(s) => s.len() * 4,
            Self::I16(s) => s.len() * 2,
        }
    }

    fn same(&self, other: &Samples) -> bool {
        match (self, other) {
            (Self::F32(a), Self::F32(b)) => Arc::ptr_eq(a, b),
            (Self::I16(a), Self::I16(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl From<Vec<f32>> for Samples {
    fn from(v: Vec<f32>) -> Self {
        Self::F32(v.into())
    }
}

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
    /// get a slider of their own, apart from the game's interface sounds. It
    /// is a share of the weapons (sound-effects) level, never above it.
    Packs,
    /// Packs' music tracks: their own level, low by default.
    PackMusic,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Self::Weapons,
        Self::Ui,
        Self::Voice,
        Self::Engine,
        Self::Packs,
        Self::PackMusic,
    ];

    /// The `[audio]` key of this category's volume.
    pub fn key(self) -> &'static str {
        match self {
            Self::Weapons => "weapons",
            Self::Ui => "ui",
            Self::Voice => "voice",
            Self::Engine => "engine",
            Self::Packs => "packs",
            Self::PackMusic => "pack_music",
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
        if VOICE_MENU_PACKS.contains(&pack_id) {
            Self::Voice
        } else {
            Self::Packs
        }
    }
}

/// The Voice Menu packs (spec page `voice-menu`) whose clips the Voice slider
/// sets: the one the client ships (`packs/voice-menu`) and the example it grew
/// from (`examples/voice-menu`), which a zone may still offer.
pub const VOICE_MENU_PACKS: [&str; 2] = ["foundation.voice-menu", "example.voice-menu"];

/// Volume per category, each 0-100 (the `[audio]` keys `weapons`, `ui`, `voice`,
/// `engine`, `packs` and `pack_music`), and whether packs may play music.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mix {
    pub weapons: u32,
    pub ui: u32,
    pub voice: u32,
    pub engine: u32,
    pub packs: u32,
    pub pack_music: u32,
    /// "Allow pack music": off, no pack's music plays.
    pub pack_music_allowed: bool,
}

/// The "Pack music" level a new settings file starts with: well under the
/// game's sounds until the player raises it.
pub const DEFAULT_PACK_MUSIC: u32 = 30;

impl Default for Mix {
    fn default() -> Self {
        Self {
            weapons: 100,
            ui: 100,
            voice: 100,
            engine: 100,
            packs: 100,
            pack_music: DEFAULT_PACK_MUSIC,
            pack_music_allowed: true,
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
            Category::PackMusic => self.pack_music,
        }
    }

    pub fn get_mut(&mut self, c: Category) -> &mut u32 {
        match c {
            Category::Weapons => &mut self.weapons,
            Category::Ui => &mut self.ui,
            Category::Voice => &mut self.voice,
            Category::Engine => &mut self.engine,
            Category::Packs => &mut self.packs,
            Category::PackMusic => &mut self.pack_music,
        }
    }
}

/// The levels the mixer reads: master volume, mute and one level per category,
/// each a 0-1 gain stored as `f32` bits.
pub struct Levels {
    master: AtomicU32,
    muted: AtomicBool,
    category: [AtomicU32; Category::ALL.len()],
    /// "Allow pack music" ([`Mix::pack_music_allowed`]).
    pack_music_allowed: AtomicBool,
}

impl Levels {
    fn new(master: u32, mix: Mix) -> Self {
        let l = Self {
            master: AtomicU32::new(0),
            muted: AtomicBool::new(false),
            category: Default::default(),
            pack_music_allowed: AtomicBool::new(true),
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
        self.pack_music_allowed
            .store(mix.pack_music_allowed, Ordering::Relaxed);
        for c in Category::ALL {
            let mut level = percent(mix.get(c));
            if c == Category::PackMusic && !mix.pack_music_allowed {
                level = 0.0;
            }
            self.category[c.index()].store(level.to_bits(), Ordering::Relaxed);
        }
    }

    /// Master gain (0 when muted) and the gain of each category. Pack
    /// sounds play under the weapons level: their own is a share of it.
    fn snapshot(&self) -> (f32, [f32; Category::ALL.len()]) {
        let master = if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.master.load(Ordering::Relaxed))
        };
        let mut cat: [f32; Category::ALL.len()] =
            std::array::from_fn(|i| f32::from_bits(self.category[i].load(Ordering::Relaxed)));
        cat[Category::Packs.index()] *= cat[Category::Weapons.index()];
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

/// Whether the player allows pack music now ("Allow pack music"): off, a
/// zone's music cue is dropped, not started silently (pack-cues).
pub fn pack_music_allowed() -> bool {
    LEVELS.pack_music_allowed.load(Ordering::Relaxed)
}

/// Applies the `[audio]` settings to every sound, now and later: master volume, mute
/// and the category volumes.
pub fn apply_settings(volume: u32, mute: bool, mix: Mix) {
    LEVELS.set_master(volume);
    LEVELS.set_muted(mute);
    LEVELS.set_mix(mix);
}

/// Whose a pack's voice is: the pack and the sound's key.
#[derive(Clone, Debug, PartialEq)]
struct Owner {
    pack: Arc<str>,
    key: Option<Arc<str>>,
}

enum Command {
    Play {
        samples: Samples,
        category: Category,
        gain: f32,
        pan: f32,
        /// Playback rate: 1 as recorded (a pack's `pitch`, times its sound's
        /// rate over the device's).
        rate: f32,
        owner: Option<Owner>,
        /// Play it again from its start each time it ends, until stopped or
        /// replaced (a pack's sound `loop` cue, pack-cues).
        looped: bool,
    },
    /// Stop a pack's sound with this key.
    Stop { pack: Arc<str>, key: Arc<str> },
    /// Stop all of a pack's sounds and its track at once.
    StopPack { pack: Arc<str> },
    /// A pack's track changes: a new one (crossfading the old over
    /// `crossfade` frames), or `None` to stop it over `fade` frames.
    Music {
        pack: Arc<str>,
        stream: Option<Box<Stream>>,
        volume: f32,
        fade: u32,
        crossfade: u32,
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
    /// Position in samples; fractional, so a rate other than 1 can step it.
    pos: f64,
    rate: f32,
    category: Category,
    gain: f32,
    pan: f32,
    owner: Option<Owner>,
    /// Starts again from the beginning when it ends.
    looped: bool,
}

impl Voice {
    /// The sample at the voice's place, between two recorded ones.
    fn sample(&self) -> Option<f32> {
        let i = self.pos as usize;
        let a = self.samples.get(i)?;
        let b = self.samples.get(i + 1).unwrap_or(a);
        let t = (self.pos - i as f64) as f32;
        Some(a * (1.0 - t) + b * t)
    }
}

/// A pack's music track.
struct Track {
    pack: Arc<str>,
    stream: Box<Stream>,
    volume: f32,
    /// Its fade: 0 silent to 1 full, moving by `step` a frame.
    env: f32,
    step: f32,
    /// 1 while it is the track heard, falling to 0 when another is.
    duck: f32,
    /// It is being replaced or stopped: removed once silent.
    stopping: bool,
}

/// What a fade of `frames` frames moves a level by each frame: the whole
/// way at once for 0.
fn fade_step(frames: u32) -> f32 {
    if frames == 0 {
        1.0
    } else {
        1.0 / frames as f32
    }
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
    /// Packs' tracks, oldest first: the last one not stopping is heard.
    tracks: Vec<Track>,
    /// The output's frames a second.
    rate: u32,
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
                    rate,
                    owner,
                    looped,
                } => {
                    if let Some(o) = &owner {
                        // A keyed sound replaces the pack's sound of that key.
                        if o.key.is_some() {
                            self.voices.retain(|v| v.owner.as_ref() != Some(o));
                        }
                        let mine = |v: &Voice| v.owner.as_ref().is_some_and(|w| w.pack == o.pack);
                        if self.voices.iter().filter(|v| mine(v)).count() >= MAX_PACK_VOICES
                            && let Some(i) = self.voices.iter().position(mine)
                        {
                            self.voices.remove(i);
                        }
                    }
                    if self.voices.len() >= MAX_VOICES {
                        // The game's sounds take a pack's voice, never the
                        // reverse.
                        match self.voices.iter().position(|v| v.owner.is_some()) {
                            Some(i) => {
                                self.voices.remove(i);
                            }
                            None if owner.is_some() => continue,
                            None => {
                                self.voices.remove(0);
                            }
                        }
                    }
                    self.voices.push(Voice {
                        samples,
                        pos: 0.0,
                        // A pack's pitch is 0.5 to 2, times its sound's
                        // rate over the device's; this only keeps a voice
                        // from standing still or racing.
                        rate: rate.clamp(1.0 / 64.0, 64.0),
                        category,
                        gain,
                        pan,
                        owner,
                        looped,
                    });
                }
                Command::Stop { pack, key } => self.voices.retain(|v| {
                    v.owner
                        .as_ref()
                        .is_none_or(|o| o.pack != pack || o.key.as_deref() != Some(&*key))
                }),
                Command::StopPack { pack } => {
                    self.voices
                        .retain(|v| v.owner.as_ref().is_none_or(|o| o.pack != pack));
                    self.tracks.retain(|t| t.pack != pack);
                }
                Command::Music {
                    pack,
                    stream,
                    volume,
                    fade,
                    crossfade,
                } => {
                    let out = if stream.is_some() { crossfade } else { fade };
                    for t in self.tracks.iter_mut().filter(|t| t.pack == pack) {
                        t.stopping = true;
                        t.step = -fade_step(out);
                    }
                    if let Some(stream) = stream {
                        let step = fade_step(fade);
                        self.tracks.push(Track {
                            pack,
                            stream,
                            volume,
                            env: if fade == 0 { 1.0 } else { 0.0 },
                            step,
                            duck: 1.0,
                            stopping: false,
                        });
                    }
                    self.tracks.retain(|t| !t.stopping || t.step > -1.0);
                }
                Command::Loop {
                    channel,
                    samples,
                    gain,
                    rate,
                } => {
                    if let Some(l) = self.loops.get_mut(channel) {
                        let same = match (&l.samples, &samples) {
                            (Some(a), Some(b)) => a.same(b),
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
                if let Some(s) = v.sample() {
                    let s = s * v.gain * cat[v.category.index()];
                    l += s * (1.0 - v.pan.max(0.0));
                    r += s * (1.0 + v.pan.min(0.0));
                    v.pos += f64::from(v.rate);
                    // a loop's pass ends: the next starts where it left off
                    let n = v.samples.len() as f64;
                    if v.looped && v.pos >= n {
                        v.pos %= n;
                    }
                }
            }
            let heard = self.tracks.iter().rposition(|t| !t.stopping);
            let duck = 1.0 / (DUCK_SECONDS * self.rate.max(1) as f32);
            for (i, t) in self.tracks.iter_mut().enumerate() {
                t.env = (t.env + t.step).clamp(0.0, 1.0);
                if !t.stopping {
                    let want = if Some(i) == heard { 1.0 } else { 0.0 };
                    t.duck += (want - t.duck).clamp(-duck, duck);
                }
                let [a, b] = t.stream.frame();
                let g = t.volume * t.env * t.duck * cat[Category::PackMusic.index()];
                l += a * g;
                r += b * g;
            }
            for lp in &mut self.loops {
                if let Some(samples) = &lp.samples
                    && !samples.is_empty()
                {
                    let n = samples.len();
                    let s = samples.get(lp.pos as usize % n).unwrap_or(0.0) * lp.gain * engine;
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
        self.voices.retain(|v| (v.pos as usize) < v.samples.len());
        self.tracks
            .retain(|t| !t.stream.ended() && !(t.stopping && t.env <= 0.0));
    }
}

pub struct Audio {
    _stream: cpal::Stream,
    tx: Sender<Command>,
    rate: u32,
    dir: AssetDirs,
    cache: HashMap<String, Option<Samples>>,
    /// Packs' decoded sounds by cache key (`None`: refused), held as
    /// [`hold_pack_sound`] keeps them, with the rate each plays at.
    pack_cache: HashMap<String, Option<(Samples, f32)>>,
    /// The bytes of decoded sounds each pack holds.
    held: HashMap<String, usize>,
}

/// One of a pack's sounds to play ([`Audio::play_pack`]).
pub struct PackSound<'a> {
    pub pack: &'a str,
    /// The audio cache key: `pack:<pack id>:<generation>:<path>`.
    pub cache_key: &'a str,
    pub data: &'a [u8],
    pub gain: f32,
    pub pan: f32,
    /// 0.5 to 2: the rate it plays at.
    pub pitch: f32,
    pub key: Option<&'a str>,
    /// Decode it as Ogg Vorbis: a `.ogg` file in an API 2 pack, or any
    /// `.ogg` a cue names.
    pub ogg: bool,
    /// Play it again and again until stopped or replaced: a sound `loop`
    /// cue (pack-cues). The sound limits hold for each pass.
    pub looped: bool,
}

/// A pack's new track ([`Audio::music`]).
pub struct MusicStart {
    pub data: Arc<[u8]>,
    /// Decode it as Ogg Vorbis: a `.ogg` file in an API 2 pack.
    pub ogg: bool,
    pub volume: f32,
    pub looped: bool,
    /// Seconds it rises from silence over.
    pub fade: f32,
    /// Seconds the track it replaces falls to silence over.
    pub crossfade: f32,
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
            tracks: Vec::new(),
            rate,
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
            pack_cache: HashMap::new(),
            held: HashMap::new(),
        })
    }

    fn samples(&mut self, name: &str) -> Option<Samples> {
        if let Some(s) = self.cache.get(name) {
            return s.clone();
        }
        let loaded = match self.dir.load_sound(name) {
            Ok(snd) => Some(Samples::F32(to_mono_resampled(&snd, self.rate))),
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
                rate: 1.0,
                owner: None,
                looped: false,
            });
        }
    }

    /// Plays one of a pack's sounds: decoded within the sound limits the
    /// first time, and held while the pack's decoded sounds stay under its
    /// budget. One the limits refuse plays nothing.
    pub fn play_pack(&mut self, s: &PackSound) {
        if !self.pack_cache.contains_key(s.cache_key) {
            let held = self.held.get(s.pack).copied().unwrap_or(0);
            // The budget counts what is held.
            let decoded = match pack::decode_sound(s.data, s.ogg)
                .map(|snd| hold_pack_sound(&snd, self.rate))
            {
                Ok((samples, _)) if held + samples.bytes() > pack::MAX_PACK_BYTES => {
                    log::warn!("{}: over the pack's decoded sound budget", s.cache_key);
                    None
                }
                Ok(h) => {
                    *self.held.entry(s.pack.to_string()).or_default() += h.0.bytes();
                    Some(h)
                }
                Err(e) => {
                    log::warn!("{}: {e}", s.cache_key);
                    None
                }
            };
            self.pack_cache.insert(s.cache_key.to_string(), decoded);
        }
        if s.gain <= 0.01 {
            return;
        }
        if let Some(Some((samples, rate))) = self.pack_cache.get(s.cache_key) {
            let _ = self.tx.send(Command::Play {
                samples: samples.clone(),
                category: Category::of_pack(s.pack),
                gain: s.gain,
                pan: s.pan.clamp(-1.0, 1.0),
                rate: s.pitch.clamp(0.5, 2.0) * rate,
                owner: Some(Owner {
                    pack: s.pack.into(),
                    key: s.key.map(Into::into),
                }),
                looped: s.looped,
            });
        }
    }

    /// Stops a pack's sound with this key, if it is still playing.
    pub fn stop_sound(&mut self, pack: &str, key: &str) {
        let _ = self.tx.send(Command::Stop {
            pack: pack.into(),
            key: key.into(),
        });
    }

    /// The pack stopped or reloads: its sounds and track stop at once, and
    /// its decoded sounds are let go.
    pub fn stop_pack(&mut self, pack: &str) {
        let _ = self.tx.send(Command::StopPack { pack: pack.into() });
        let prefix = format!("pack:{pack}:");
        self.pack_cache.retain(|k, _| !k.starts_with(&prefix));
        self.held.remove(pack);
    }

    /// Changes a pack's track: starts `start`, or with `None` stops it over
    /// `fade` seconds. A track outside the sound limits plays nothing (the
    /// old one still stops).
    pub fn music(&mut self, pack: &str, start: Option<MusicStart>, fade: f32) {
        let frames = |secs: f32| (secs.clamp(0.0, 10.0) * self.rate as f32) as u32;
        let (stream, volume, fade, crossfade) = match start {
            Some(m) => {
                let stream = match Stream::open(m.data, m.ogg, m.looped, self.rate) {
                    Ok(s) => Some(Box::new(s)),
                    Err(e) => {
                        log::warn!("{pack}: music {e}");
                        None
                    }
                };
                (stream, m.volume, frames(m.fade), frames(m.crossfade))
            }
            None => (None, 1.0, frames(fade), 0),
        };
        let _ = self.tx.send(Command::Music {
            pack: pack.into(),
            stream,
            volume: volume.clamp(0.0, 1.0),
            fade,
            crossfade,
        });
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
/// A pack's sound as it is held: 16-bit mono at its own sample rate, with
/// the rate it plays at on a `device_rate` output (resampled as it plays).
/// So it holds no more than the 16-bit PCM the budget counts, whatever the
/// device's rate.
fn hold_pack_sound(snd: &Sound, device_rate: u32) -> (Samples, f32) {
    let ch = snd.channels.max(1) as usize;
    let mono: Vec<i16> = snd
        .samples
        .chunks(ch)
        .map(|f| (f.iter().map(|&s| i32::from(s)).sum::<i32>() / f.len() as i32) as i16)
        .collect();
    (
        Samples::I16(mono.into()),
        snd.sample_rate as f32 / device_rate.max(1) as f32,
    )
}

pub fn to_mono_resampled(snd: &Sound, rate: u32) -> Arc<[f32]> {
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

    /// A pack's 8 kHz sound is held at 8 kHz, not at the device's 48 kHz
    /// (six times the memory), and plays at the rate that makes it right.
    #[test]
    fn a_pack_sound_is_held_at_its_own_rate() {
        let snd = oss_assets::decode_wave(&pack::tests::wav(2, 8_000, 8_000)).unwrap();
        let (held, rate) = hold_pack_sound(&snd, 48_000);
        assert_eq!(held.len(), 8_000);
        assert_eq!(held.bytes(), 16_000, "16-bit mono");
        assert!(held.bytes() <= pack::pcm_bytes(&snd));
        let mono = oss_assets::decode_wave(&pack::tests::wav(1, 8_000, 8_000)).unwrap();
        assert_eq!(
            hold_pack_sound(&mono, 48_000).0.bytes(),
            pack::pcm_bytes(&mono)
        );
        assert!((rate - 1.0 / 6.0).abs() < 1e-6);
    }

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
            tracks: Vec::new(),
            rate: 1000,
        };
        (tx, m, levels)
    }

    fn play(tx: &Sender<Command>, name: &str) {
        tx.send(Command::Play {
            samples: vec![0.25; 4].into(),
            category: Category::of_sound(name),
            gain: 1.0,
            pan: 0.0,
            rate: 1.0,
            owner: None,
            looped: false,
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
            rate: 1.0,
            owner: None,
            looped: false,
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
            Category::of_sound("pack:foundation.voice-menu:0:sounds/voice1/gh.wav"),
            Category::Voice
        );
        assert_eq!(
            Category::of_sound("pack:example.other:sounds/gun1"),
            Category::Packs
        );
    }

    /// The shipped Voice Menu's clips follow the Voice slider (oss-client#270:
    /// they followed the pack sounds' slider), and other packs' sounds don't.
    #[test]
    fn the_voice_slider_sets_the_voice_menus_clips() {
        let clip = "pack:foundation.voice-menu:0:sounds/voice1/gh.wav";
        let other = "pack:example.shop:0:sounds/buy.wav";
        let (tx, mut m, levels) = mixer(100, Mix::default());
        let before = level(&mut m, &tx, clip);
        let other_before = level(&mut m, &tx, other);
        assert!(before > 0.2 && other_before > 0.2);
        levels.set_mix(Mix {
            voice: 0,
            ..Mix::default()
        });
        assert_eq!(level(&mut m, &tx, clip), 0.0, "Voice at 0 silences it");
        assert_eq!(level(&mut m, &tx, other), other_before);
        levels.set_mix(Mix {
            voice: 100,
            packs: 0,
            ..Mix::default()
        });
        assert_eq!(
            level(&mut m, &tx, clip),
            before,
            "pack sounds at 0 leave it"
        );
        assert_eq!(level(&mut m, &tx, other), 0.0);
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

    fn pack_play(tx: &Sender<Command>, pack: &str, key: Option<&str>, value: f32) {
        tx.send(Command::Play {
            samples: vec![value; 64].into(),
            category: Category::Packs,
            gain: 1.0,
            pan: 0.0,
            rate: 1.0,
            owner: Some(Owner {
                pack: pack.into(),
                key: key.map(Into::into),
            }),
            looped: false,
        })
        .unwrap();
    }

    fn frames(m: &mut Mixer, n: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; n * 2];
        m.fill(&mut out, 2);
        out.chunks(2).map(|f| f[0]).collect()
    }

    /// A looped pack sound (a sound `loop` cue) plays past its end, starting
    /// again, until stopped by its key; a one-shot one ends.
    #[test]
    fn a_looped_pack_sound_plays_until_stopped() {
        let (tx, mut m, _) = mixer(100, Mix::default());
        for (key, looped) in [("hum", true), ("blip", false)] {
            tx.send(Command::Play {
                samples: vec![0.1; 64].into(),
                category: Category::Packs,
                gain: 1.0,
                pan: 0.0,
                rate: 1.0,
                owner: Some(Owner {
                    pack: "a".into(),
                    key: Some(key.into()),
                }),
                looped,
            })
            .unwrap();
        }
        // five passes of the 64 samples
        let out = frames(&mut m, 320);
        assert_eq!(m.voices.len(), 1, "the one-shot ended");
        let key = m.voices[0].owner.as_ref().and_then(|o| o.key.clone());
        assert_eq!(key.as_deref(), Some("hum"));
        assert!(out[300] > 0.0, "still heard on its fifth pass");
        tx.send(Command::Stop {
            pack: "a".into(),
            key: "hum".into(),
        })
        .unwrap();
        frames(&mut m, 1);
        assert!(m.voices.is_empty(), "stopped by its key");
    }

    /// A keyed sound replaces the pack's sound of that key, and only that
    /// pack's; stop_sound stops it.
    #[test]
    fn keyed_sounds_replace_and_stop() {
        let (tx, mut m, _) = mixer(100, Mix::default());
        pack_play(&tx, "a", Some("hum"), 0.1);
        pack_play(&tx, "a", Some("hum"), 0.1);
        pack_play(&tx, "b", Some("hum"), 0.1);
        frames(&mut m, 1);
        assert_eq!(m.voices.len(), 2, "one hum each for a and b");
        tx.send(Command::Stop {
            pack: "a".into(),
            key: "hum".into(),
        })
        .unwrap();
        frames(&mut m, 1);
        assert_eq!(m.voices.len(), 1);
        assert_eq!(&*m.voices[0].owner.as_ref().unwrap().pack, "b");
    }

    /// At most 16 of a pack's sounds at once, the oldest stopping first; a
    /// full mixer gives a pack's voice to a game sound, and never takes a
    /// game sound's for a pack.
    #[test]
    fn pack_voices_are_capped_and_give_way() {
        let (tx, mut m, _) = mixer(100, Mix::default());
        for _ in 0..20 {
            pack_play(&tx, "a", None, 0.1);
        }
        frames(&mut m, 1);
        assert_eq!(m.voices.len(), MAX_PACK_VOICES);
        for _ in 0..MAX_VOICES {
            play(&tx, "gun1");
        }
        m.drain();
        assert_eq!(m.voices.len(), MAX_VOICES);
        assert!(
            m.voices.iter().all(|v| v.owner.is_none()),
            "game sounds won"
        );
        pack_play(&tx, "a", None, 0.1);
        m.drain();
        assert!(
            m.voices.iter().all(|v| v.owner.is_none()),
            "no room for a pack"
        );
    }

    /// Pack sounds play under the weapons level; the pack level is a share
    /// of it, and at 0 it silences packs and leaves the game's sounds.
    #[test]
    fn pack_sounds_play_under_the_sound_effects_level() {
        let (tx, mut m, levels) = mixer(100, Mix::default());
        pack_play(&tx, "a", None, 0.25);
        let full = frames(&mut m, 1)[0];
        m.voices.clear();
        levels.set_mix(Mix {
            weapons: 50,
            ..Mix::default()
        });
        pack_play(&tx, "a", None, 0.25);
        let half = frames(&mut m, 1)[0];
        m.voices.clear();
        assert!(half > 0.0 && half < full);
        levels.set_mix(Mix {
            packs: 0,
            ..Mix::default()
        });
        pack_play(&tx, "a", None, 0.25);
        assert_eq!(frames(&mut m, 1)[0], 0.0);
        m.voices.clear();
        assert!(
            level(&mut m, &tx, "gun1") > 0.2,
            "the game's sounds play on"
        );
    }

    #[test]
    fn pitch_steps_faster() {
        let (tx, mut m, _) = mixer(100, Mix::default());
        tx.send(Command::Play {
            samples: vec![0.1; 10].into(),
            category: Category::Packs,
            gain: 1.0,
            pan: 0.0,
            rate: 2.0,
            owner: None,
            looped: false,
        })
        .unwrap();
        frames(&mut m, 3);
        assert_eq!(m.voices[0].pos, 6.0);
    }

    fn track(tx: &Sender<Command>, pack: &str, fade: u32, crossfade: u32) {
        let data: Arc<[u8]> = pack::tests::wav(1, 8_000, 8_000).into();
        tx.send(Command::Music {
            pack: pack.into(),
            stream: Some(Box::new(Stream::open(data, false, true, 1000).unwrap())),
            volume: 1.0,
            fade,
            crossfade,
        })
        .unwrap();
    }

    /// One track per pack, the newest heard; a crossfade lets the old one
    /// fall away while the new rises; a stop fades out; another pack's
    /// newer track ducks the first over a second; "Allow pack music" off
    /// silences them all.
    #[test]
    fn music_crossfades_ducks_and_obeys_the_player() {
        let (tx, mut m, levels) = mixer(100, Mix::default());
        track(&tx, "a", 0, 0);
        frames(&mut m, 10);
        assert_eq!(m.tracks.len(), 1);
        assert_eq!(m.tracks[0].env, 1.0);
        track(&tx, "a", 100, 100);
        frames(&mut m, 50);
        assert_eq!(m.tracks.len(), 2, "the old track is still falling");
        assert!(m.tracks[0].stopping && m.tracks[0].env < 1.0);
        assert!(m.tracks[1].env > 0.0 && m.tracks[1].env < 1.0);
        frames(&mut m, 60);
        assert_eq!(m.tracks.len(), 1, "gone once silent");
        track(&tx, "b", 0, 0);
        frames(&mut m, 500);
        assert!(m.tracks[0].duck < 0.6 && m.tracks[1].duck == 1.0);
        frames(&mut m, 600);
        assert_eq!(m.tracks[0].duck, 0.0, "silent after a second");
        tx.send(Command::Music {
            pack: "b".into(),
            stream: None,
            volume: 1.0,
            fade: 0,
            crossfade: 0,
        })
        .unwrap();
        frames(&mut m, 1100);
        assert_eq!(m.tracks.len(), 1);
        assert_eq!(m.tracks[0].duck, 1.0, "a's track is heard again");
        assert!(frames(&mut m, 4).iter().any(|s| *s != 0.0));
        levels.set_mix(Mix {
            pack_music_allowed: false,
            ..Mix::default()
        });
        assert!(frames(&mut m, 4).iter().all(|s| *s == 0.0));
        tx.send(Command::StopPack { pack: "a".into() }).unwrap();
        frames(&mut m, 1);
        assert!(m.tracks.is_empty());
    }
}
