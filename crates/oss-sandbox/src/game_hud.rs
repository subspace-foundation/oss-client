//! game-hud `HUD_STATE` and `HUD_TIMER`, and what a client holds from them
//! for every pack (lua-client-api 0.24.0, "The game clock").
//!
//! [`decode`] reads the two messages out of a game HUD pack's `DATA`, with
//! every rule that makes one `truncated` or `malformed`; the other message
//! types are left to the pack. [`GameClock`] is the game clock and the arena
//! timers the client holds from them, which `oss.game_clock()` and
//! `oss.arena_timers()` read.

use std::collections::BTreeMap;

/// `HUD_STATE`'s type byte.
pub const HUD_STATE: u8 = 0x01;
/// `HUD_TIMER`'s type byte (game-hud 0.4.0).
pub const HUD_TIMER: u8 = 0x0E;
/// The arena timers a client holds at most (game-hud, security
/// considerations): a `set` for a new id while this many are held is dropped.
pub const MAX_TIMERS: usize = 16;
/// Host time after the latest `HUD_STATE` at which its clock is gone: three
/// missed refreshes (game-hud, client behaviour).
pub const CLOCK_STALE_MS: u64 = 15_000;
/// The game-hud page's major version: a pack's `game_hud` with another major
/// reads none of this page's messages.
pub const PAGE_MAJOR: u32 = 0;
/// The first minor version with `HUD_TIMER` (game-hud 0.4.0).
pub const TIMER_MINOR: u32 = 4;

/// The message types on the game-hud page that [`decode`] leaves to the pack.
const OTHER_TYPES: [u8; 13] = [
    0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x81,
];
/// `HUD_STATE` phases, by value.
pub const PHASES: [&str; 4] = ["none", "warmup", "playing", "over"];
/// `HUD_TIMER` anchors, by value: look anchors.
pub const ANCHORS: [&str; 9] = ["tl", "tc", "tr", "ml", "mc", "mr", "bl", "bc", "br"];
/// `HUD_TIMER` looks, by value.
pub const LOOKS: [&str; 2] = ["clock", "bar"];

/// Why a payload was not decoded (game-hud, errors).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// It ended before the message's last field.
    Truncated,
    /// Its first byte is not a type on the game-hud page.
    UnknownMsg,
    /// A field outside its range, or a broken rule.
    Malformed,
}

impl Error {
    /// The error's code on the game-hud page.
    pub fn code(self) -> &'static str {
        match self {
            Error::Truncated => "truncated",
            Error::UnknownMsg => "unknown_msg",
            Error::Malformed => "malformed",
        }
    }
}

/// A `HUD_STATE` clock: shown when its `timer` flag is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockMsg {
    /// The clock when the message was sent.
    pub ms: u32,
    /// The clock is moving.
    pub running: bool,
    /// It counts up rather than down.
    pub up: bool,
}

/// A decoded `HUD_STATE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// Index into [`PHASES`].
    pub phase: u8,
    pub round: u16,
    /// `None` while the `timer` flag is clear.
    pub timer: Option<ClockMsg>,
    pub objective: String,
    /// `(freq, score)`, highest score first.
    pub scores: Vec<(u16, i32)>,
}

/// A decoded `HUD_TIMER` `set`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimerSet {
    pub id: String,
    /// Time left when the message was sent, at most `total_ms`.
    pub ms: u32,
    pub total_ms: u32,
    pub running: bool,
    /// Index into [`ANCHORS`].
    pub anchor: u8,
    pub dx: i16,
    pub dy: i16,
    /// Index into [`LOOKS`].
    pub look: u8,
    pub colour: [u8; 3],
    /// `None` for everyone.
    pub freq: Option<u16>,
    pub label: String,
}

/// A game-hud payload, as far as [`decode`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    State(State),
    TimerSet(TimerSet),
    TimerClear {
        id: String,
    },
    /// Another message type on the page, left to the pack.
    Other(u8),
}

struct Reader<'a>(&'a [u8], usize);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let end = self.1.checked_add(n).ok_or(Error::Truncated)?;
        let out = self.0.get(self.1..end).ok_or(Error::Truncated)?;
        self.1 = end;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Error> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Result<i16, Error> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32, Error> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i32(&mut self) -> Result<i32, Error> {
        Ok(self.u32()? as i32)
    }
    /// `len` bytes of UTF-8 text.
    fn text(&mut self, len: usize) -> Result<String, Error> {
        let b = self.take(len)?;
        String::from_utf8(b.to_vec()).map_err(|_| Error::Malformed)
    }
}

/// Reads a game-hud `DATA` payload: `HUD_STATE` and `HUD_TIMER` in full,
/// with every `truncated` and `malformed` rule, and the page's other types
/// as [`Message::Other`]. Bytes after a message's last field are ignored.
pub fn decode(payload: &[u8]) -> Result<Message, Error> {
    let mut r = Reader(payload, 0);
    match r.u8()? {
        HUD_STATE => state(&mut r).map(Message::State),
        HUD_TIMER => timer(&mut r),
        t if OTHER_TYPES.contains(&t) => Ok(Message::Other(t)),
        _ => Err(Error::UnknownMsg),
    }
}

fn state(r: &mut Reader) -> Result<State, Error> {
    let phase = r.u8()?;
    let round = r.u16()?;
    let ms = r.u32()?;
    let flags = r.u8()?;
    let len = r.u8()? as usize;
    let (shown, running, up) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
    if phase as usize >= PHASES.len()
        || flags > 7
        || ((running || up) && !shown)
        || (!shown && ms != 0)
        || len > 64
    {
        return Err(Error::Malformed);
    }
    let objective = r.text(len)?;
    let count = r.u8()?;
    if count > 8 {
        return Err(Error::Malformed);
    }
    let mut scores: Vec<(u16, i32)> = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let (freq, score) = (r.u16()?, r.i32()?);
        scores.push((freq, score));
    }
    for (k, &(freq, score)) in scores.iter().enumerate() {
        if freq > 9999 || scores[..k].iter().any(|&(f, _)| f == freq) {
            return Err(Error::Malformed);
        }
        if let Some(&(pf, ps)) = k.checked_sub(1).map(|p| &scores[p])
            && (ps < score || (ps == score && pf > freq))
        {
            return Err(Error::Malformed);
        }
    }
    let timer = shown.then_some(ClockMsg { ms, running, up });
    Ok(State {
        phase,
        round,
        timer,
        objective,
        scores,
    })
}

fn timer(r: &mut Reader) -> Result<Message, Error> {
    let op = r.u8()?;
    let id_len = r.u8()? as usize;
    if op > 1 || !(1..=32).contains(&id_len) {
        return Err(Error::Malformed);
    }
    let id = r.text(id_len)?;
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(Error::Malformed);
    }
    if op == 0 {
        return Ok(Message::TimerClear { id });
    }
    let ms = r.u32()?;
    let total_ms = r.u32()?;
    let flags = r.u8()?;
    let anchor = r.u8()?;
    let dx = r.i16()?;
    let dy = r.i16()?;
    let look = r.u8()?;
    let c = r.take(3)?;
    let colour = [c[0], c[1], c[2]];
    let freq = r.u16()?;
    let len = r.u8()? as usize;
    let in_range = |d: i16| (-1000..=1000).contains(&d);
    if total_ms == 0
        || total_ms > 86_400_000
        || ms > total_ms
        || flags > 1
        || anchor as usize >= ANCHORS.len()
        || !in_range(dx)
        || !in_range(dy)
        || look as usize >= LOOKS.len()
        || (freq > 9999 && freq != 0xFFFF)
        || !(1..=32).contains(&len)
    {
        return Err(Error::Malformed);
    }
    let label = r.text(len)?;
    Ok(Message::TimerSet(TimerSet {
        id,
        ms,
        total_ms,
        running: flags & 1 != 0,
        anchor,
        dx,
        dy,
        look,
        colour,
        freq: (freq != 0xFFFF).then_some(freq),
        label,
    }))
}

/// `oss.game_clock()`'s value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    pub seconds: f64,
    pub up: bool,
    pub running: bool,
}

/// One of `oss.arena_timers()`'s values.
#[derive(Clone, Debug, PartialEq)]
pub struct ArenaTimer {
    pub id: String,
    pub label: String,
    pub seconds: f64,
    pub total: f64,
    pub running: bool,
    /// `None` for everyone.
    pub freq: Option<u16>,
}

#[derive(Clone, Debug, PartialEq)]
struct HeldTimer {
    label: String,
    ms: u32,
    total_ms: u32,
    running: bool,
    freq: Option<u16>,
    /// Host time it arrived.
    at: u64,
    /// The game HUD pack that set it last.
    pack: String,
}

/// The game clock and the arena timers a client holds from the `HUD_STATE`s
/// and `HUD_TIMER`s it reads for its game HUD packs (lua-client-api 0.24.0).
/// The client holds them, not a pack: a pack that starts or reloads reads
/// what is held then.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameClock {
    /// The latest `HUD_STATE`'s clock and its arrival, if it showed one.
    clock: Option<(ClockMsg, u64)>,
    /// The pack the latest `HUD_STATE` came for.
    state_pack: Option<String>,
    /// By id, so in order of id by bytes.
    timers: BTreeMap<String, HeldTimer>,
}

/// Whether the client reads `HUD_TIMER` for a pack whose manifest's
/// `game_hud` is `game_hud`: 0.4.0 or later with the page's major number
/// (game-hud, "Compatibility").
pub fn reads_timers(game_hud: Option<[u32; 3]>) -> bool {
    game_hud.is_some_and(|[major, minor, _]| major == PAGE_MAJOR && minor >= TIMER_MINOR)
}

impl GameClock {
    /// `DATA` arrived at host time `now` for the running pack `pack`, whose
    /// manifest's `game_hud` is `game_hud` (lua-client-api 0.24.0, "The game
    /// clock"). The client reads a `HUD_STATE` from it when the pack has a
    /// valid `game_hud` field, and a `HUD_TIMER` when that is 0.4.0 or later
    /// with the page's major number ([`reads_timers`]). A payload that is not
    /// decoded, or another message type, changes nothing. Returns whether
    /// what is held changed.
    pub fn data(
        &mut self,
        pack: &str,
        game_hud: Option<[u32; 3]>,
        payload: &[u8],
        now: u64,
    ) -> bool {
        if game_hud.is_none() {
            return false;
        }
        let before = self.clone();
        match decode(payload) {
            Ok(Message::State(s)) => self.state(pack, s.timer, now),
            Ok(Message::TimerSet(t)) if reads_timers(game_hud) => self.timer_set(pack, &t, now),
            Ok(Message::TimerClear { id }) if reads_timers(game_hud) => self.timer_clear(&id),
            _ => {}
        }
        *self != before
    }

    /// A `HUD_STATE` for `pack` arrived at host time `now`: its clock, or
    /// none, replaces the one held, whichever pack it came for.
    pub fn state(&mut self, pack: &str, timer: Option<ClockMsg>, now: u64) {
        self.clock = timer.map(|t| (t, now));
        self.state_pack = Some(pack.to_string());
    }

    /// A `HUD_TIMER` `set` for `pack` arrived at host time `now`: it replaces
    /// the timer with its id, whichever pack set it. A new id while
    /// [`MAX_TIMERS`] are held is dropped.
    pub fn timer_set(&mut self, pack: &str, t: &TimerSet, now: u64) {
        if !self.timers.contains_key(&t.id) && self.timers.len() >= MAX_TIMERS {
            return;
        }
        let held = HeldTimer {
            label: t.label.clone(),
            ms: t.ms,
            total_ms: t.total_ms,
            running: t.running,
            freq: t.freq,
            at: now,
            pack: pack.to_string(),
        };
        self.timers.insert(t.id.clone(), held);
    }

    /// A `HUD_TIMER` `clear`: takes the timer with `id` away.
    pub fn timer_clear(&mut self, id: &str) {
        self.timers.remove(id);
    }

    /// The player left the arena: the clock and every timer go.
    pub fn leave_arena(&mut self) {
        *self = Self::default();
    }

    /// The game HUD pack `pack` stopped: the timers it set last go, and the
    /// clock if the latest `HUD_STATE` came for it.
    pub fn pack_stopped(&mut self, pack: &str) {
        self.timers.retain(|_, t| t.pack != pack);
        if self.state_pack.as_deref() == Some(pack) {
            self.clock = None;
            self.state_pack = None;
        }
    }

    /// The clock at host time `now`, moved on from its arrival: `None` with
    /// none held, or once [`CLOCK_STALE_MS`] have passed since it arrived.
    pub fn clock(&self, now: u64) -> Option<Clock> {
        let (t, at) = self.clock?;
        let since = now.saturating_sub(at);
        if since >= CLOCK_STALE_MS {
            return None;
        }
        let ms = match (t.running, t.up) {
            (false, _) => t.ms as u64,
            (true, true) => t.ms as u64 + since,
            (true, false) => (t.ms as u64).saturating_sub(since),
        };
        Some(Clock {
            seconds: ms as f64 / 1000.0,
            up: t.up,
            running: t.running,
        })
    }

    /// The timers at host time `now`, in order of id: a running one counted
    /// down from its arrival, stopping at 0. Timers never expire.
    pub fn timers(&self, now: u64) -> Vec<ArenaTimer> {
        self.timers
            .iter()
            .map(|(id, t)| {
                let ms = if t.running {
                    (t.ms as u64).saturating_sub(now.saturating_sub(t.at))
                } else {
                    t.ms as u64
                };
                ArenaTimer {
                    id: id.clone(),
                    label: t.label.clone(),
                    seconds: ms as f64 / 1000.0,
                    total: t.total_ms as f64 / 1000.0,
                    running: t.running,
                    freq: t.freq,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(id: &str, ms: u32) -> TimerSet {
        TimerSet {
            id: id.into(),
            ms,
            total_ms: 60_000,
            running: true,
            anchor: 1,
            dx: 0,
            dy: 0,
            look: 0,
            colour: [255, 255, 255],
            freq: None,
            label: id.into(),
        }
    }

    #[test]
    fn a_clock_moves_from_its_arrival_and_goes_stale() {
        let mut g = GameClock::default();
        let down = ClockMsg {
            ms: 5_000,
            running: true,
            up: false,
        };
        g.state("game", Some(down), 1_000);
        assert_eq!(g.clock(3_000).map(|c| c.seconds), Some(3.0));
        assert_eq!(g.clock(9_000).map(|c| c.seconds), Some(0.0));
        assert_eq!(g.clock(15_999).map(|c| c.seconds), Some(0.0));
        assert_eq!(g.clock(16_000), None);
        g.state("game", None, 17_000);
        assert_eq!(g.clock(17_000), None);
    }

    #[test]
    fn at_most_sixteen_timers_and_a_stopping_pack_takes_its_own() {
        let mut g = GameClock::default();
        for i in 0..MAX_TIMERS {
            g.timer_set("a", &set(&format!("t{i:02}"), 1_000), 0);
        }
        g.timer_set("a", &set("zz", 1_000), 0);
        assert_eq!(g.timers(0).len(), MAX_TIMERS);
        g.timer_set("b", &set("t00", 2_000), 0);
        g.pack_stopped("a");
        let left = g.timers(500);
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].id.as_str(), left[0].seconds), ("t00", 1.5));
    }
}
