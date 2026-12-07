//! Packs' own sounds and music, within `pack-format`'s "Sound limits".
//!
//! A pack's sound (WAV, or Ogg Vorbis for a `.ogg` file in an API 2 pack) is
//! checked against the limits before any of it is decoded: for Ogg Vorbis,
//! that includes the header numbers the decoder would size its tables from,
//! so a hostile header is refused before it costs memory. Then it is decoded
//! whole, at most 10 seconds of it. A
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

/// The bytes a sound takes as 16-bit PCM: what the one-sound limit counts.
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

/// Decodes one of a pack's sounds within the limits: as Ogg Vorbis when
/// `ogg` (a `.ogg` file in an API 2 pack), otherwise as WAV. What the file
/// holds does not choose: Ogg data named `.wav` is refused.
pub fn decode_sound(data: &[u8], ogg: bool) -> Result<Sound, Refused> {
    if ogg {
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
    // The decoder sizes what it holds from numbers in the headers, so they
    // are read and bounded here first.
    check_headers(data.as_ref())?;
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

// The codebook limits leave about twenty times what the encoders write: a
// libvorbis or ffmpeg file, at any rate and quality, has under 12,000
// entries in all and under 64,000 lookup values.

/// The most entries one Vorbis codebook may have.
const MAX_BOOK_ENTRIES: u64 = 1 << 16;
/// The most entries all of a file's codebooks may have together.
const MAX_ENTRIES: u64 = 1 << 18;
/// The most vector values (entries × dimensions, or lookup values) one
/// codebook's lookup table may hold.
const MAX_BOOK_VALUES: u64 = 1 << 18;
/// The most vector values all of a file's lookup tables may hold together:
/// 4 MiB as `f32`.
const MAX_VALUES: u64 = 1 << 20;
/// The most comments a file's comment header may list.
const MAX_COMMENTS: u64 = 1024;

/// Reads an Ogg Vorbis file's three header packets and refuses one whose
/// numbers would have the decoder hold more than a few megabytes: its
/// channels and sample rate, its comment counts and lengths, and its
/// codebooks' sizes. Nothing is allocated from those numbers here.
fn check_headers(data: &[u8]) -> Result<(), Refused> {
    one_stream(data)?;
    let [ident, comment, setup] = header_packets(data)?;
    let bad = |e: &str| Refused::Format(e.to_string());
    let is = |p: &[u8], kind: u8| p.len() >= 7 && p[0] == kind && &p[1..7] == b"vorbis";
    if !is(&ident, 1) || ident.len() < 30 {
        return Err(bad("no Vorbis identification header"));
    }
    let rate = u32::from_le_bytes([ident[12], ident[13], ident[14], ident[15]]);
    check(u16::from(ident[11]), rate)?;
    if !is(&comment, 3) {
        return Err(bad("no Vorbis comment header"));
    }
    check_comments(&comment[7..])?;
    if !is(&setup, 5) {
        return Err(bad("no Vorbis setup header"));
    }
    check_codebooks(&setup[7..])
}

/// Refuses a file that is anything but one logical stream of whole pages:
/// the decoder reads a second stream's headers (a chained file) unchecked,
/// and could find one in bytes between or after pages. Every page has the
/// first page's serial, only the first begins a stream, and nothing follows
/// the page that ends it.
fn one_stream(data: &[u8]) -> Result<(), Refused> {
    let bad = |e: &str| Refused::Format(e.to_string());
    let (mut i, mut serial, mut ended) = (0usize, None, false);
    while i < data.len() {
        if ended {
            return Err(bad("more after the stream's last page"));
        }
        let page = data.get(i..i + 27).ok_or_else(|| bad("a page cut short"))?;
        if &page[0..4] != b"OggS" || page[4] != 0 {
            return Err(bad("not an Ogg page"));
        }
        let this = u32::from_le_bytes([page[14], page[15], page[16], page[17]]);
        let first = serial.is_none();
        if *serial.get_or_insert(this) != this {
            return Err(bad("more than one stream"));
        }
        if (page[5] & 2 != 0) != first {
            return Err(bad("a stream begins after the first page"));
        }
        ended = page[5] & 4 != 0;
        let segs = page[26] as usize;
        let lacing = data
            .get(i + 27..i + 27 + segs)
            .ok_or_else(|| bad("a page cut short"))?;
        i += 27 + segs + lacing.iter().map(|&l| l as usize).sum::<usize>();
    }
    if i > data.len() {
        return Err(bad("a page cut short"));
    }
    Ok(())
}

/// The first three packets of the file: its Vorbis headers. A file whose
/// pages before them belong to more than one stream, or break a packet
/// where the next page does not continue it, is refused.
fn header_packets(data: &[u8]) -> Result<[Vec<u8>; 3], Refused> {
    let bad = |e: &str| Refused::Format(e.to_string());
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut cur: Option<Vec<u8>> = None;
    let mut serial = None;
    let mut i = 0usize;
    while packets.len() < 3 {
        let page = data
            .get(i..i + 27)
            .ok_or_else(|| bad("headers cut short"))?;
        if &page[0..4] != b"OggS" {
            return Err(bad("not an Ogg page"));
        }
        let continued = page[5] & 1 != 0;
        let this = u32::from_le_bytes([page[14], page[15], page[16], page[17]]);
        if *serial.get_or_insert(this) != this {
            return Err(bad("more than one stream before the headers end"));
        }
        if continued != cur.is_some() {
            return Err(bad("a header packet broken across pages"));
        }
        let segs = page[26] as usize;
        let lacing = data
            .get(i + 27..i + 27 + segs)
            .ok_or_else(|| bad("headers cut short"))?;
        let mut at = i + 27 + segs;
        for &len in lacing {
            let body = data
                .get(at..at + len as usize)
                .ok_or_else(|| bad("headers cut short"))?;
            at += len as usize;
            cur.get_or_insert_with(Vec::new).extend_from_slice(body);
            if len < 255 {
                packets.extend(cur.take());
                if packets.len() == 3 {
                    break;
                }
            }
        }
        i = at;
    }
    let mut it = packets.into_iter();
    match (it.next(), it.next(), it.next()) {
        (Some(a), Some(b), Some(c)) => Ok([a, b, c]),
        _ => Err(bad("headers cut short")),
    }
}

/// The comment header after its type and "vorbis": every length must fit in
/// the packet, and it may list at most [`MAX_COMMENTS`].
fn check_comments(p: &[u8]) -> Result<(), Refused> {
    let word = |at: usize| -> Result<usize, Refused> {
        p.get(at..at.saturating_add(4))
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize)
            .ok_or_else(|| Refused::Format("comment header cut short".into()))
    };
    // Past a length word and the bytes it counts, if they are in the packet.
    let past = |at: usize| -> Result<usize, Refused> {
        (at + 4)
            .checked_add(word(at)?)
            .filter(|&end| end <= p.len())
            .ok_or_else(|| Refused::Limits("a comment longer than its header".into()))
    };
    let mut at = past(0)?;
    let count = word(at)?;
    if count as u64 > MAX_COMMENTS {
        return Err(Refused::Limits(format!("{count} comments")));
    }
    at += 4;
    for _ in 0..count {
        at = past(at)?;
    }
    Ok(())
}

/// Vorbis's bit packing: least significant bit first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn left(&self) -> u64 {
        (self.data.len() as u64 * 8).saturating_sub(self.at as u64)
    }

    fn read(&mut self, n: u32) -> Result<u32, Refused> {
        if u64::from(n) > self.left() {
            return Err(Refused::Format("setup header cut short".into()));
        }
        let mut v = 0u32;
        for k in 0..n {
            let bit = (self.data[self.at / 8] >> (self.at % 8)) & 1;
            v |= u32::from(bit) << k;
            self.at += 1;
        }
        Ok(v)
    }

    fn skip(&mut self, n: u64) -> Result<(), Refused> {
        if n > self.left() {
            return Err(Refused::Format("setup header cut short".into()));
        }
        self.at += n as usize;
        Ok(())
    }
}

/// The bits needed to hold `v`.
fn ilog(v: u32) -> u32 {
    32 - v.leading_zeros()
}

/// The largest `r` with `r^dims <= entries` (the spec's `lookup1_values`).
fn lookup1_values(entries: u64, dims: u32) -> u64 {
    let fits = |r: u64| r.checked_pow(dims).is_some_and(|v| v <= entries);
    let mut r = (entries as f64).powf(1.0 / f64::from(dims)).floor() as u64;
    while r > 0 && !fits(r) {
        r -= 1;
    }
    while fits(r + 1) {
        r += 1;
    }
    r
}

/// The setup header's codebooks, after its type and "vorbis": each one's
/// entries, dimensions and lookup table are bounded before the next is read.
fn check_codebooks(p: &[u8]) -> Result<(), Refused> {
    let limits = |e: String| Err(Refused::Limits(e));
    let mut b = Bits { data: p, at: 0 };
    let books = b.read(8)? + 1;
    let (mut entries_all, mut values_all) = (0u64, 0u64);
    for _ in 0..books {
        if b.read(24)? != 0x56_4342 {
            return Err(Refused::Format("bad codebook sync".into()));
        }
        let dims = b.read(16)?;
        let entries = b.read(24)?;
        if dims == 0 {
            return limits("a codebook of no dimensions".into());
        }
        if u64::from(entries) > MAX_BOOK_ENTRIES {
            return limits(format!("a codebook of {entries} entries"));
        }
        entries_all += u64::from(entries);
        if entries_all > MAX_ENTRIES {
            return limits(format!("codebooks of over {MAX_ENTRIES} entries"));
        }
        if b.read(1)? == 0 {
            let sparse = b.read(1)? == 1;
            for _ in 0..entries {
                if !sparse || b.read(1)? == 1 {
                    b.read(5)?;
                }
            }
        } else {
            let (mut entry, mut length) = (0u32, b.read(5)? + 1);
            while entry < entries {
                if length > 32 {
                    return Err(Refused::Format("a codeword over 32 bits".into()));
                }
                entry += b.read(ilog(entries - entry))?;
                length += 1;
                if entry > entries {
                    return Err(Refused::Format("too many codeword lengths".into()));
                }
            }
        }
        let lookup = b.read(4)?;
        if lookup == 0 {
            continue;
        }
        if lookup > 2 {
            return Err(Refused::Format(format!("codebook lookup type {lookup}")));
        }
        let vectors = u64::from(entries) * u64::from(dims);
        let values = if lookup == 1 {
            lookup1_values(u64::from(entries), dims)
        } else {
            vectors
        };
        if vectors.max(values) > MAX_BOOK_VALUES {
            return limits(format!("a codebook of {entries} × {dims} values"));
        }
        values_all += vectors.max(values);
        if values_all > MAX_VALUES {
            return limits(format!("codebooks of over {MAX_VALUES} values"));
        }
        // The minimum and delta, then the value bits and sequence flag.
        b.skip(64)?;
        let bits = b.read(4)? + 1;
        b.read(1)?;
        b.skip(values * u64::from(bits))?;
    }
    Ok(())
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
    /// `ogg` is as for [`decode_sound`].
    pub fn open(
        data: Arc<[u8]>,
        ogg: bool,
        looped: bool,
        device_rate: u32,
    ) -> Result<Stream, Refused> {
        let source = Self::source(&data, ogg)?;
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

    fn source(data: &Arc<[u8]>, ogg: bool) -> Result<Source, Refused> {
        if ogg {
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
                && let Ok(s) = Self::source(&self.data, matches!(self.source, Source::Ogg(_)))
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
        let s = decode_sound(&wav(2, 22_050, 22_050), false).unwrap();
        assert_eq!(
            (s.channels, s.sample_rate, s.samples.len()),
            (2, 22_050, 44_100)
        );
        // exactly 10 seconds of 48 kHz stereo is the most there is
        assert!(decode_sound(&wav(2, 48_000, 480_000), false).is_ok());
    }

    #[test]
    fn sounds_outside_the_limits_are_refused() {
        assert!(matches!(
            decode_sound(&wav(3, 22_050, 10), false),
            Err(Refused::Limits(_))
        ));
        assert!(matches!(
            decode_sound(&wav(1, 96_000, 10), false),
            Err(Refused::Limits(_))
        ));
        assert!(matches!(
            decode_sound(&wav(1, 4_000, 10), false),
            Err(Refused::Limits(_))
        ));
        assert_eq!(
            decode_sound(&wav(1, 8_000, 80_001), false),
            Err(Refused::TooLong)
        );
        assert!(matches!(
            decode_sound(b"OggS not really", true),
            Err(Refused::Format(_))
        ));
        assert!(matches!(
            decode_sound(b"junk", false),
            Err(Refused::Format(_))
        ));
    }

    /// A header that says the data runs far past the file is held to the
    /// file: the length counted is what is there.
    #[test]
    fn a_lying_wav_length_counts_only_what_is_there() {
        let mut f = wav(1, 8_000, 100);
        let at = f.len() - 200 - 4;
        f[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let s = decode_sound(&f, false).unwrap();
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
        let s = decode_sound(TONE, true).unwrap();
        assert_eq!((s.channels, s.sample_rate), (2, 8_000));
        let frames = s.samples.len() / 2;
        assert!(
            (7_500..=8_500).contains(&frames),
            "about a second: {frames}"
        );
        assert_eq!(decode_sound(LONG, true), Err(Refused::TooLong));
        assert!(matches!(decode_sound(FAST, true), Err(Refused::Limits(_))));
        let mut cut = TONE.to_vec();
        cut.truncate(TONE.len() / 3);
        cut[200] ^= 0xFF;
        assert!(decode_sound(&cut, true).is_err());
    }

    /// An Ogg track longer than any sound may be still plays as music,
    /// a packet at a time.
    #[test]
    fn ogg_music_streams() {
        let mut s = Stream::open(LONG.into(), true, false, 8_000).unwrap();
        let mut loud = 0;
        for _ in 0..8_000 * 10 {
            if s.frame()[0].abs() > 0.05 {
                loud += 1;
            }
            assert!(s.ahead() <= 4096, "at most one packet ahead");
        }
        assert!(loud > 1000, "it plays the tone: {loud}");
        assert!(!s.ended(), "ten seconds in, it has a second to go");
        assert!(Stream::open(FAST.into(), true, true, 48_000).is_err());
    }

    /// Music streams: a long track holds only a little decoded ahead, plays
    /// at the device's rate, and ends unless it loops.
    #[test]
    fn music_streams_and_loops() {
        // a minute of 8 kHz mono: longer than any sound may be
        let data: Arc<[u8]> = wav(1, 8_000, 480_000).into();
        let mut s = Stream::open(data.clone(), false, false, 16_000).unwrap();
        for _ in 0..32_000 {
            s.frame();
            assert!(s.ahead() <= 256, "never more than a block ahead");
        }
        assert!(!s.ended());
        let short: Arc<[u8]> = wav(1, 8_000, 100).into();
        let mut once = Stream::open(short.clone(), false, false, 8_000).unwrap();
        for _ in 0..200 {
            once.frame();
        }
        assert!(once.ended());
        let mut looped = Stream::open(short, false, true, 8_000).unwrap();
        for _ in 0..1000 {
            looped.frame();
        }
        assert!(!looped.ended());
        assert!(Stream::open(wav(2, 96_000, 10).into(), false, true, 48_000).is_err());
    }

    /// What decodes a pack's sound is its name and the pack's API, not its
    /// bytes: Ogg data named `.wav` (or in an API 1 pack) is not decoded, and
    /// neither is a WAV file named `.ogg`.
    #[test]
    fn the_name_not_the_bytes_picks_the_decoder() {
        assert!(matches!(decode_sound(TONE, false), Err(Refused::Format(_))));
        assert!(Stream::open(TONE.into(), false, false, 8_000).is_err());
        let w = wav(1, 8_000, 100);
        assert!(matches!(decode_sound(&w, true), Err(Refused::Format(_))));
        assert!(Stream::open(w.into(), true, false, 8_000).is_err());
    }

    /// An Ogg file of the given packets, one page each.
    fn ogg_file(packets: &[Vec<u8>]) -> Vec<u8> {
        ogg_stream(packets, 7)
    }

    /// One logical stream of the given packets, one page each, with this
    /// serial.
    fn ogg_stream(packets: &[Vec<u8>], serial: u32) -> Vec<u8> {
        let crc = |d: &[u8]| {
            let mut c = 0u32;
            for &b in d {
                c ^= u32::from(b) << 24;
                for _ in 0..8 {
                    c = if c & 0x8000_0000 != 0 {
                        (c << 1) ^ 0x04C1_1DB7
                    } else {
                        c << 1
                    };
                }
            }
            c
        };
        let mut f = Vec::new();
        for (n, p) in packets.iter().enumerate() {
            let mut lacing = vec![255u8; p.len() / 255];
            lacing.push((p.len() % 255) as u8);
            let mut page = b"OggS\0".to_vec();
            page.push(if n == 0 {
                2
            } else if n + 1 == packets.len() {
                4
            } else {
                0
            });
            page.extend_from_slice(&0u64.to_le_bytes());
            page.extend_from_slice(&serial.to_le_bytes());
            page.extend_from_slice(&(n as u32).to_le_bytes());
            page.extend_from_slice(&0u32.to_le_bytes());
            page.push(lacing.len() as u8);
            page.extend_from_slice(&lacing);
            page.extend_from_slice(p);
            let c = crc(&page);
            page[22..26].copy_from_slice(&c.to_le_bytes());
            f.extend_from_slice(&page);
        }
        f
    }

    fn header(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut h = vec![kind];
        h.extend_from_slice(b"vorbis");
        h.extend_from_slice(body);
        h
    }

    /// 8 kHz stereo, blocks of 256 and 2048.
    fn ident() -> Vec<u8> {
        let mut b = 0u32.to_le_bytes().to_vec();
        b.push(2);
        b.extend_from_slice(&8_000u32.to_le_bytes());
        b.extend_from_slice(&[0; 12]);
        b.extend_from_slice(&[0xB8, 1]);
        header(1, &b)
    }

    /// A comment header with these numbers, the comments' lengths without
    /// the comments.
    fn comments(vendor: u32, count: u32, lens: &[u32]) -> Vec<u8> {
        let mut b = vendor.to_le_bytes().to_vec();
        b.extend_from_slice(&count.to_le_bytes());
        for l in lens {
            b.extend_from_slice(&l.to_le_bytes());
        }
        b.push(1);
        header(3, &b)
    }

    /// A setup header of `(value, bits)` fields, packed least significant
    /// bit first.
    fn setup(fields: &[(u32, u32)]) -> Vec<u8> {
        let mut bits = Vec::new();
        for &(v, n) in fields {
            bits.extend((0..n).map(|k| (v >> k) & 1 == 1));
        }
        let mut b = vec![0u8; bits.len().div_ceil(8)];
        for (i, &on) in bits.iter().enumerate() {
            b[i / 8] |= u8::from(on) << (i % 8);
        }
        header(5, &b)
    }

    /// One codebook's start: the book count, the sync, its dimensions and
    /// entries, unordered and not sparse.
    fn book(dims: u32, entries: u32) -> Vec<(u32, u32)> {
        vec![
            (0, 8),
            (0x56_4342, 24),
            (dims, 16),
            (entries, 24),
            (0, 1),
            (0, 1),
        ]
    }

    /// A chained file, a second stream after the first, is refused before
    /// decoding, as sound and as music: the decoder would read the second
    /// stream's headers unchecked. So is a second stream interleaved with
    /// the first, a stream begun again, and bytes after the last page.
    #[test]
    fn chained_and_interleaved_streams_are_refused() {
        let hostile = [
            ident(),
            comments(0, 0, &[]),
            setup(&book(64, (1 << 24) - 1)),
        ];
        let mut chained = TONE.to_vec();
        chained.extend(ogg_stream(&hostile, 99));
        let refused = |f: &[u8]| {
            assert!(
                matches!(decode_sound(f, true), Err(Refused::Format(_))),
                "{:?}",
                decode_sound(f, true)
            );
            assert!(Stream::open(f.into(), true, true, 8_000).is_err());
        };
        refused(&chained);
        // The same serial again, or junk after the end.
        let mut again = TONE.to_vec();
        again.extend(ogg_stream(
            &hostile,
            u32::from_le_bytes([TONE[14], TONE[15], TONE[16], TONE[17]]),
        ));
        refused(&again);
        let mut trailing = TONE.to_vec();
        trailing.extend_from_slice(b"junk");
        refused(&trailing);
        // Another stream's page between the first's.
        let a = ogg_stream(&[ident(), comments(0, 0, &[]), setup(&book(1, 1))], 1);
        let b = ogg_stream(&[ident()], 2);
        let mut mixed = a[..58].to_vec();
        mixed.extend(&b);
        mixed.extend(&a[58..]);
        assert_eq!(one_stream(&a), Ok(()));
        assert!(one_stream(&mixed).is_err());
        assert_eq!(one_stream(TONE), Ok(()));
    }

    /// Headers whose numbers would have the decoder hold gigabytes are
    /// refused before it reads them: a huge codebook, a huge lookup table, a
    /// lookup of no dimensions, and huge comment counts or lengths. Real
    /// files pass.
    #[test]
    fn hostile_vorbis_headers_are_refused_before_decoding() {
        let ok = comments(0, 0, &[]);
        let file = |c: &Vec<u8>, s: Vec<u8>| ogg_file(&[ident(), c.clone(), s]);
        let refused = |f: &[u8]| {
            assert!(
                matches!(decode_sound(f, true), Err(Refused::Limits(_))),
                "{:?}",
                decode_sound(f, true)
            );
            assert!(matches!(
                Stream::open(f.into(), true, false, 8_000),
                Err(Refused::Limits(_))
            ));
        };
        // A codebook of 2^24 - 1 entries.
        refused(&file(&ok, setup(&book(1, (1 << 24) - 1))));
        // 16 entries of 65,535 dimensions each, with a lookup table.
        let mut f = book(65_535, 16);
        f.extend((0..16).map(|_| (4, 5)));
        f.push((2, 4));
        refused(&file(&ok, setup(&f)));
        // No dimensions: the spec's lookup1_values would be endless.
        refused(&file(&ok, setup(&book(0, 1))));
        // Comment counts and lengths past the header.
        let s = setup(&book(1, 1));
        refused(&file(&comments(0, u32::MAX, &[]), s.clone()));
        refused(&file(&comments(u32::MAX, 0, &[]), s.clone()));
        refused(&file(&comments(0, 1, &[u32::MAX]), s));
        // The test tones pass; FAST is refused only for its 96 kHz rate.
        assert_eq!(check_headers(TONE), Ok(()));
        assert_eq!(check_headers(LONG), Ok(()));
        assert_eq!(check_headers(FAST), Err(Refused::Limits("96000 Hz".into())));
    }
}
