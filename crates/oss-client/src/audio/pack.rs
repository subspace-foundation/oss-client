//! Packs' own sounds and music, within `pack-format`'s "Sound limits".
//!
//! A pack's sound (WAV or Ogg Vorbis) is checked against the limits before
//! any of it is decoded, then decoded whole, at most 10 seconds of it. A
//! longer one is refused, and the decoder stops as soon as it passes the
//! limit. Music is never decoded whole: a [`Stream`] decodes one Ogg packet
//! (or reads WAV frames) at a time as it plays, so a track of any length
//! holds well under a second decoded ahead.

use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::Arc;

use lewton::inside_ogg::OggStreamReader;
use oss_assets::Sound;

/// The lowest sample rate a pack's sound may have, in Hz.
pub const MIN_RATE: u32 = 8_000;
/// The highest sample rate a pack's sound may have, in Hz.
pub const MAX_RATE: u32 = 48_000;
/// The most channels a pack's sound may have.
pub const MAX_CHANNELS: u16 = 2;
/// The longest a pack's sound plays (music aside), in seconds.
pub const MAX_SECONDS: u32 = 10;
/// The most one decoded sound may be, as 16-bit PCM: 10 seconds of 48 kHz
/// stereo.
pub const MAX_SOUND_BYTES: usize = 1_920_000;
/// The most a pack's decoded sounds may be at once, as 16-bit PCM.
pub const MAX_PACK_BYTES: usize = 16 * 1024 * 1024;

/// Why a pack's sound does not play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not a WAV or Ogg Vorbis file this decoder reads.
    Format(String),
    /// Outside the channels, sample rate or sample format the limits allow.
    Limits(String),
    /// Longer than [`MAX_SECONDS`] (a sound, not music).
    TooLong,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format(e) => write!(f, "not a sound this client plays: {e}"),
            Self::Limits(e) => write!(f, "outside the sound limits: {e}"),
            Self::TooLong => write!(f, "longer than {MAX_SECONDS} seconds"),
        }
    }
}

/// The bytes a sound takes as 16-bit PCM: what the per-pack budget counts.
pub fn pcm_bytes(snd: &Sound) -> usize {
    snd.samples.len() * 2
}

fn check(channels: u16, rate: u32) -> Result<(), Refused> {
    if !(1..=MAX_CHANNELS).contains(&channels) {
        return Err(Refused::Limits(format!("{channels} channels")));
    }
    if !(MIN_RATE..=MAX_RATE).contains(&rate) {
        return Err(Refused::Limits(format!("{rate} Hz")));
    }
    Ok(())
}

fn is_ogg(data: &[u8]) -> bool {
    data.starts_with(b"OggS")
}

/// Decodes one of a pack's sounds, WAV or Ogg Vorbis, within the limits.
pub fn decode_sound(data: &[u8]) -> Result<Sound, Refused> {
    if is_ogg(data) {
        return decode_ogg(data);
    }
    let w = Wave::read(data)?;
    if w.frames() > (w.rate * MAX_SECONDS) as usize {
        return Err(Refused::TooLong);
    }
    let snd = oss_assets::decode_wave(data).map_err(|e| Refused::Format(e.to_string()))?;
    if pcm_bytes(&snd) > MAX_SOUND_BYTES {
        return Err(Refused::TooLong);
    }
    Ok(snd)
}

fn ogg_reader<T: AsRef<[u8]>>(data: T) -> Result<OggStreamReader<Cursor<T>>, Refused> {
    let r = OggStreamReader::new(Cursor::new(data)).map_err(|e| Refused::Format(e.to_string()))?;
    check(
        u16::from(r.ident_hdr.audio_channels),
        r.ident_hdr.audio_sample_rate,
    )?;
    Ok(r)
}

fn decode_ogg(data: &[u8]) -> Result<Sound, Refused> {
    let mut r = ogg_reader(data)?;
    let channels = u16::from(r.ident_hdr.audio_channels);
    let rate = r.ident_hdr.audio_sample_rate;
    let max = (rate * MAX_SECONDS) as usize * channels as usize;
    let mut samples = Vec::new();
    loop {
        match r.read_dec_packet_itl() {
            Ok(Some(p)) => {
                samples.extend_from_slice(&p);
                // Stop as soon as it passes the limit, whatever the file
                // says its length is.
                if samples.len() > max || samples.len() * 2 > MAX_SOUND_BYTES {
                    return Err(Refused::TooLong);
                }
            }
            Ok(None) => break,
            Err(e) => return Err(Refused::Format(e.to_string())),
        }
    }
    Ok(Sound {
        sample_rate: rate,
        channels,
        samples,
    })
}

/// A WAV file's format and where its samples are, read from its header.
#[derive(Debug, Clone, Copy)]
struct Wave {
    channels: u16,
    rate: u32,
    bits: u16,
    /// The data chunk's start and length in the file, cut to the file.
    data: (usize, usize),
}

impl Wave {
    fn read(data: &[u8]) -> Result<Wave, Refused> {
        let bad = |e: &str| Refused::Format(e.to_string());
        if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
            return Err(bad("not a WAV file"));
        }
        let (mut fmt, mut pcm) = (None, None);
        let mut i = 12usize;
        while i + 8 <= data.len() {
            let len =
                u32::from_le_bytes([data[i + 4], data[i + 5], data[i + 6], data[i + 7]]) as usize;
            let start = i + 8;
            let end = start.saturating_add(len).min(data.len());
            let body = &data[start..end];
            match &data[i..i + 4] {
                b"fmt " if body.len() >= 16 => {
                    let mut tag = u16::from_le_bytes([body[0], body[1]]);
                    if tag == 0xFFFE && body.len() >= 26 {
                        tag = u16::from_le_bytes([body[24], body[25]]);
                    }
                    fmt = Some((
                        tag,
                        u16::from_le_bytes([body[2], body[3]]),
                        u32::from_le_bytes([body[4], body[5], body[6], body[7]]),
                        u16::from_le_bytes([body[14], body[15]]),
                    ));
                }
                b"data" => pcm = Some((start, end - start)),
                _ => {}
            }
            if start.saturating_add(len) >= data.len() {
                break;
            }
            i = start + len + (len & 1);
        }
        let (tag, channels, rate, bits) = fmt.ok_or_else(|| bad("no fmt chunk"))?;
        let data = pcm.ok_or_else(|| bad("no data chunk"))?;
        if tag != 1 {
            return Err(Refused::Limits("not PCM".into()));
        }
        if bits != 8 && bits != 16 {
            return Err(Refused::Limits(format!("{bits}-bit samples")));
        }
        check(channels, rate)?;
        Ok(Wave {
            channels,
            rate,
            bits,
            data,
        })
    }

    fn frame_bytes(&self) -> usize {
        self.channels as usize * (self.bits as usize / 8)
    }

    fn frames(&self) -> usize {
        self.data.1 / self.frame_bytes()
    }

    /// Frame `n` as left and right, -1 to 1.
    fn frame(&self, bytes: &[u8], n: usize) -> [f32; 2] {
        let at = self.data.0 + n * self.frame_bytes();
        let sample = |c: usize| -> f32 {
            match self.bits {
                8 => (f32::from(bytes[at + c]) - 128.0) / 128.0,
                _ => {
                    let i = at + c * 2;
                    f32::from(i16::from_le_bytes([bytes[i], bytes[i + 1]])) / 32768.0
                }
            }
        };
        let l = sample(0);
        let r = if self.channels > 1 { sample(1) } else { l };
        [l, r]
    }
}

enum Source {
    Ogg(Box<OggStreamReader<Cursor<Arc<[u8]>>>>),
    Wave { wave: Wave, next: usize },
}

/// A music track that decodes as it plays, resampled to the device's rate.
pub struct Stream {
    data: Arc<[u8]>,
    source: Source,
    rate: u32,
    channels: usize,
    looped: bool,
    /// Decoded frames not yet played: at most one Ogg packet, well under a
    /// second.
    ahead: VecDeque<[f32; 2]>,
    /// The two source frames the output is between, and how far along.
    cur: [f32; 2],
    next: [f32; 2],
    t: f64,
    /// Source frames per output frame.
    step: f64,
    /// Frames this pass through the track has given: a track that loops
    /// with none ends instead of spinning.
    pass: usize,
    ended: bool,
}

impl Stream {
    /// Opens a track for an output at `device_rate`, checking its channels
    /// and sample rate. Nothing of it is decoded yet.
    pub fn open(data: Arc<[u8]>, looped: bool, device_rate: u32) -> Result<Stream, Refused> {
        let source = Self::source(&data)?;
        let (rate, channels) = match &source {
            Source::Ogg(r) => (
                r.ident_hdr.audio_sample_rate,
                r.ident_hdr.audio_channels as usize,
            ),
            Source::Wave { wave, .. } => (wave.rate, wave.channels as usize),
        };
        let mut s = Stream {
            data,
            source,
            rate,
            channels,
            looped,
            ahead: VecDeque::new(),
            cur: [0.0; 2],
            next: [0.0; 2],
            t: 0.0,
            step: f64::from(rate) / f64::from(device_rate.max(1)),
            pass: 0,
            ended: false,
        };
        s.cur = s.pull().unwrap_or([0.0; 2]);
        s.next = s.pull().unwrap_or(s.cur);
        Ok(s)
    }

    fn source(data: &Arc<[u8]>) -> Result<Source, Refused> {
        if is_ogg(data) {
            Ok(Source::Ogg(Box::new(ogg_reader(data.clone())?)))
        } else {
            Ok(Source::Wave {
                wave: Wave::read(data)?,
                next: 0,
            })
        }
    }

    /// Whether the track has played to its end (and does not loop).
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The most frames decoded ahead of what is playing: under a second.
    #[cfg(test)]
    fn ahead(&self) -> usize {
        self.ahead.len()
    }

    /// Decodes more of the track into `ahead`. False at its end.
    fn decode(&mut self) -> bool {
        match &mut self.source {
            Source::Ogg(r) => match r.read_dec_packet_itl() {
                Ok(Some(p)) => {
                    let ch = self.channels.max(1);
                    // A packet holds at most half a long block (4096
                    // frames); more than a second of it is not Vorbis.
                    if p.len() / ch > self.rate as usize {
                        return false;
                    }
                    for f in p.chunks(ch) {
                        let l = f32::from(f[0]) / 32768.0;
                        let r = f.get(1).map_or(l, |&s| f32::from(s) / 32768.0);
                        self.ahead.push_back([l, r]);
                    }
                    true
                }
                _ => false,
            },
            Source::Wave { wave, next } => {
                // A few milliseconds at a time.
                let end = (*next + 256).min(wave.frames());
                for n in *next..end {
                    self.ahead.push_back(wave.frame(&self.data, n));
                }
                let more = end > *next;
                *next = end;
                more
            }
        }
    }

    /// The next source frame, decoding as needed and starting again at the
    /// end of a looping track.
    fn pull(&mut self) -> Option<[f32; 2]> {
        loop {
            if let Some(f) = self.ahead.pop_front() {
                self.pass += 1;
                return Some(f);
            }
            if self.ended {
                return None;
            }
            if self.decode() {
                continue;
            }
            if self.looped
                && self.pass > 0
                && let Ok(s) = Self::source(&self.data)
            {
                self.source = s;
                self.pass = 0;
                continue;
            }
            self.ended = true;
            return None;
        }
    }

    /// The next output frame: left and right, -1 to 1.
    pub fn frame(&mut self) -> [f32; 2] {
        if self.ended && self.ahead.is_empty() && self.t >= 1.0 {
            return [0.0; 2];
        }
        let t = self.t as f32;
        let out = [
            self.cur[0] * (1.0 - t) + self.next[0] * t,
            self.cur[1] * (1.0 - t) + self.next[1] * t,
        ];
        self.t += self.step;
        while self.t >= 1.0 {
            match self.pull() {
                Some(f) => {
                    self.t -= 1.0;
                    self.cur = self.next;
                    self.next = f;
                }
                None => {
                    self.cur = self.next;
                    self.t = 1.0;
                    break;
                }
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 16-bit PCM WAV file of `frames` frames.
    pub(crate) fn wav(channels: u16, rate: u32, frames: usize) -> Vec<u8> {
        let mut pcm = Vec::new();
        for i in 0..frames * channels as usize {
            pcm.extend_from_slice(&(((i % 64) as i16 - 32) * 512).to_le_bytes());
        }
        let mut f = b"RIFF".to_vec();
        f.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
        f.extend_from_slice(b"WAVEfmt ");
        f.extend_from_slice(&16u32.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&channels.to_le_bytes());
        f.extend_from_slice(&rate.to_le_bytes());
        f.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        f.extend_from_slice(&(channels * 2).to_le_bytes());
        f.extend_from_slice(&16u16.to_le_bytes());
        f.extend_from_slice(b"data");
        f.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        f.extend_from_slice(&pcm);
        f
    }

    #[test]
    fn a_sound_within_the_limits_decodes() {
        let s = decode_sound(&wav(2, 22_050, 22_050)).unwrap();
        assert_eq!(
            (s.channels, s.sample_rate, s.samples.len()),
            (2, 22_050, 44_100)
        );
        // exactly 10 seconds of 48 kHz stereo is the most there is
        assert!(decode_sound(&wav(2, 48_000, 480_000)).is_ok());
    }

    #[test]
    fn sounds_outside_the_limits_are_refused() {
        assert!(matches!(
            decode_sound(&wav(3, 22_050, 10)),
            Err(Refused::Limits(_))
        ));
        assert!(matches!(
            decode_sound(&wav(1, 96_000, 10)),
            Err(Refused::Limits(_))
        ));
        assert!(matches!(
            decode_sound(&wav(1, 4_000, 10)),
            Err(Refused::Limits(_))
        ));
        assert_eq!(decode_sound(&wav(1, 8_000, 80_001)), Err(Refused::TooLong));
        assert!(matches!(
            decode_sound(b"OggS not really"),
            Err(Refused::Format(_))
        ));
        assert!(matches!(decode_sound(b"junk"), Err(Refused::Format(_))));
    }

    /// A header that says the data runs far past the file is held to the
    /// file: the length counted is what is there.
    #[test]
    fn a_lying_wav_length_counts_only_what_is_there() {
        let mut f = wav(1, 8_000, 100);
        let at = f.len() - 200 - 4;
        f[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let s = decode_sound(&f).unwrap();
        assert_eq!(s.samples.len(), 100);
    }

    // Invented test tones: a 440 Hz sine, encoded as Ogg Vorbis.
    const TONE: &[u8] = include_bytes!("../../tests/fixtures/sounds/tone.ogg");
    const LONG: &[u8] = include_bytes!("../../tests/fixtures/sounds/long.ogg");
    const FAST: &[u8] = include_bytes!("../../tests/fixtures/sounds/fast.ogg");

    /// Ogg Vorbis sounds decode within the limits; one longer than 10
    /// seconds, or at 96 kHz, is refused, and a damaged one too.
    #[test]
    fn ogg_sounds_decode_within_the_limits() {
        let s = decode_sound(TONE).unwrap();
        assert_eq!((s.channels, s.sample_rate), (2, 8_000));
        let frames = s.samples.len() / 2;
        assert!(
            (7_500..=8_500).contains(&frames),
            "about a second: {frames}"
        );
        assert_eq!(decode_sound(LONG), Err(Refused::TooLong));
        assert!(matches!(decode_sound(FAST), Err(Refused::Limits(_))));
        let mut cut = TONE.to_vec();
        cut.truncate(TONE.len() / 3);
        cut[200] ^= 0xFF;
        assert!(decode_sound(&cut).is_err());
    }

    /// An Ogg track longer than any sound may be still plays as music,
    /// a packet at a time.
    #[test]
    fn ogg_music_streams() {
        let mut s = Stream::open(LONG.into(), false, 8_000).unwrap();
        let mut loud = 0;
        for _ in 0..8_000 * 10 {
            if s.frame()[0].abs() > 0.05 {
                loud += 1;
            }
            assert!(s.ahead() <= 4096, "at most one packet ahead");
        }
        assert!(loud > 1000, "it plays the tone: {loud}");
        assert!(!s.ended(), "ten seconds in, it has a second to go");
        assert!(Stream::open(FAST.into(), true, 48_000).is_err());
    }

    /// Music streams: a long track holds only a little decoded ahead, plays
    /// at the device's rate, and ends unless it loops.
    #[test]
    fn music_streams_and_loops() {
        // a minute of 8 kHz mono: longer than any sound may be
        let data: Arc<[u8]> = wav(1, 8_000, 480_000).into();
        let mut s = Stream::open(data.clone(), false, 16_000).unwrap();
        for _ in 0..32_000 {
            s.frame();
            assert!(s.ahead() <= 256, "never more than a block ahead");
        }
        assert!(!s.ended());
        let short: Arc<[u8]> = wav(1, 8_000, 100).into();
        let mut once = Stream::open(short.clone(), false, 8_000).unwrap();
        for _ in 0..200 {
            once.frame();
        }
        assert!(once.ended());
        let mut looped = Stream::open(short, true, 8_000).unwrap();
        for _ in 0..1000 {
            looped.frame();
        }
        assert!(!looped.ended());
        assert!(Stream::open(wav(2, 96_000, 10).into(), true, 48_000).is_err());
    }
}
