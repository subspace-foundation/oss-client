//! Sound and music for API 2 packs (`lua-client-api`, "Sound and music
//! (API 2)"): the options of `oss.sound`, keyed sounds and the pack's music
//! track. The host plays them; this module holds what a call asked for.

/// The longest sound key, in bytes.
pub const MAX_KEY: usize = 64;
/// The lowest and highest `pitch`.
pub const PITCH: (f64, f64) = (0.5, 2.0);
/// Music changes per pack per second of host time.
pub const MUSIC_PER_SECOND: u32 = 2;
/// The longest `fade` or `crossfade`, in seconds.
pub const MAX_FADE: f64 = 10.0;
/// The most of a pack's sounds that play at once; starting one more stops
/// the one that started longest ago.
pub const MAX_PACK_VOICES: usize = 16;

/// What an API 2 pack's sound adds to the API 1 sound: its rate and key.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The rate the sound plays at, from 0.5 to 2: 2 is an octave higher.
    pub pitch: f64,
    /// The sound's name: it replaces the pack's still-playing sound with the
    /// same key.
    pub key: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            pitch: 1.0,
            key: None,
        }
    }
}

/// `oss.music`: the pack's track changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Music {
    /// The pack path of the new track, or `None` to stop the track.
    pub asset: Option<String>,
    /// 0 to 1.
    pub volume: f64,
    /// Play it again from its start when it ends.
    pub looped: bool,
    /// Seconds the new track rises from silence over, or, for a stop, the
    /// seconds the track falls to silence over.
    pub fade: f64,
    /// Seconds the track being replaced falls to silence over while the new
    /// one plays: 0 stops it at once.
    pub crossfade: f64,
}

/// Whether `key` may name a sound: 1 to [`MAX_KEY`] bytes.
pub fn valid_key(key: &[u8]) -> bool {
    (1..=MAX_KEY).contains(&key.len())
}
