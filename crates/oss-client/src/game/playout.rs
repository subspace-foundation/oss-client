//! The jitter buffer for other players' positions.
//!
//! A remote ship is placed from each position report by carrying the report
//! forward to now along its velocity (`World::set_remote_state`). Applied the
//! moment it arrives, a report that came late is carried further than one that
//! came early, and the difference shows: whenever the ship's velocity is
//! changing, each correction is a different size, so the ship stutters. The
//! buffer holds each report until a steady age instead, so every report of a
//! player is applied the same time after it was sent, and corrections come in
//! evenly.
//!
//! That age is two parts:
//!
//! - **The transit floor**, per player: the least age a report from them has
//!   arrived with lately, which is the path's one-way delay with no queueing.
//!   It creeps up by a tick a second while nothing beats it, so a path that
//!   got slower is followed.
//! - **The margin**, shared: how much later than the floor reports have
//!   arrived lately, which is the jitter the buffer absorbs. It rises at once
//!   to cover a late report and falls back by a tick every half second, and
//!   stays between the settings' floor and cap ([`Mode::Auto`]). A fixed
//!   margin ([`Mode::Fixed`]) or none ([`Mode::Off`]: every report is applied
//!   as it arrives, as before) can be set instead.
//!
//! Only the margin is delay the buffer adds; the floor is there anyway. When
//! the buffer runs dry the ship goes on along the velocity of its newest
//! report, as the simulation does for any ship between reports.
//!
//! The buffer sits after the session has decoded a report, so it treats one
//! that came as a single position, in a batch or in a `POS_EXT` frame alike.
//! Your own ship is never in it.
//!
//! The buffer keeps time in milliseconds of the server's clock, not in its
//! 10 ms ticks: a report is released at the first frame at or after the
//! millisecond it is due, rather than at the first frame after the next
//! tick boundary, which held every report about half a frame longer.

use std::collections::{HashMap, VecDeque};

/// Milliseconds per tick of the server's clock.
const MS_PER_TICK: u32 = 10;
/// How fast the transit floor creeps up while nothing beats it: a tick
/// (10 ms) every this many milliseconds.
const FLOOR_CREEP: u32 = 1000;
/// How fast the margin falls once reports stop arriving late: a tick (10 ms)
/// every this many milliseconds.
const MARGIN_DECAY: u32 = 500;
/// The most reports held per player. More means the clock has gone wrong; the
/// oldest is then applied at once.
const MAX_QUEUED: usize = 64;

/// How the margin is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Apply every report as it arrives (no buffer).
    Off,
    /// A margin of this many milliseconds, whatever the jitter.
    Fixed(u32),
    /// Follow the jitter, between `min_ms` and `max_ms`.
    Auto { min_ms: u32, max_ms: u32 },
}

impl Default for Mode {
    fn default() -> Self {
        Mode::Auto {
            min_ms: 0,
            max_ms: 150,
        }
    }
}

/// The setting the player chooses: `jitter_buffer` in the settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Buffer {
    /// Follow the jitter, between the file's `jitter_buffer_min` and
    /// `jitter_buffer_max`.
    #[default]
    Auto,
    Off,
    /// This many milliseconds.
    Fixed(u32),
}

impl Buffer {
    /// Reads the settings file's word: `auto`, `off`, or milliseconds
    /// (0-500).
    pub fn from_word(v: &str) -> Result<Self, String> {
        match v.to_ascii_lowercase().as_str() {
            "auto" | "on" => Ok(Buffer::Auto),
            "off" => Ok(Buffer::Off),
            n => n
                .parse::<u32>()
                .ok()
                .filter(|&ms| ms <= 500)
                .map(Buffer::Fixed)
                .ok_or_else(|| format!("expected auto, off or 0-500 ms, got `{v}`")),
        }
    }

    /// The word [`Buffer::from_word`] reads back.
    pub fn word(self) -> String {
        match self {
            Buffer::Auto => "auto".into(),
            Buffer::Off => "off".into(),
            Buffer::Fixed(ms) => ms.to_string(),
        }
    }

    /// The [`Mode`] it means, with the automatic range.
    pub fn mode(self, min_ms: u32, max_ms: u32) -> Mode {
        match self {
            Buffer::Auto => Mode::Auto { min_ms, max_ms },
            Buffer::Off => Mode::Off,
            Buffer::Fixed(ms) => Mode::Fixed(ms),
        }
    }
}

/// The mode the settings file chose, for every buffer made after
/// [`configure`] (the settings are read before the game starts).
static CONFIGURED: std::sync::Mutex<Option<Mode>> = std::sync::Mutex::new(None);

/// Records the settings file's choice.
pub fn configure(mode: Mode) {
    if let Ok(mut m) = CONFIGURED.lock() {
        *m = Some(mode);
    }
}

/// The settings file's choice, or the default.
pub fn configured() -> Mode {
    CONFIGURED.lock().ok().and_then(|m| *m).unwrap_or_default()
}

/// A report released by [`Playout::release`]: whose it is, how old it is now
/// in ticks, and the report.
#[derive(Debug, Clone, PartialEq)]
pub struct Due<T> {
    pub pid: i16,
    pub age: u32,
    pub item: T,
}

/// Counters for the net graph.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PlayoutStats {
    /// The margin now, in milliseconds: the delay the buffer adds.
    pub margin_ms: u32,
    /// Reports applied so far.
    pub played: u64,
    /// Reports that arrived after the time they were due, so were applied at
    /// once (later than the rest): the margin was too small for them.
    pub late: u64,
}

#[derive(Debug)]
struct Lane<T> {
    /// Waiting reports, oldest first, by server time.
    queue: VecDeque<(u32, T)>,
    /// The transit floor in milliseconds, and the server time (ms) it was
    /// set at.
    floor: u32,
    floor_at: u32,
    /// The server time of the newest report applied, to drop older ones.
    played: Option<u32>,
}

impl<T> Lane<T> {
    fn floor(&self, now: u32) -> u32 {
        // A clock that stepped back (a resync) counts as no time passed.
        self.floor + diff(now, self.floor_at).max(0) as u32 / FLOOR_CREEP * MS_PER_TICK
    }
}

/// Holds other players' position reports until they are due. `T` is the
/// report (the client uses the session's `RemotePosition`).
#[derive(Debug)]
pub struct Playout<T> {
    mode: Mode,
    lanes: HashMap<i16, Lane<T>>,
    /// The margin in milliseconds, and the server time (ms) it was last
    /// raised.
    margin: u32,
    margin_at: u32,
    stats: PlayoutStats,
    /// The clock at the last [`release_ms`](Self::release_ms): the previous
    /// frame, after which anything pushed now arrived.
    last_release: Option<u32>,
}

impl<T> Default for Playout<T> {
    /// A buffer in the [`configured`] mode.
    fn default() -> Self {
        Self::new(configured())
    }
}

/// `a - b` in server ticks or milliseconds, as a signed difference (the
/// clock wraps).
fn diff(a: u32, b: u32) -> i32 {
    a.wrapping_sub(b) as i32
}

/// A server time in ticks, in milliseconds. It wraps with the tick clock:
/// ten times 2^31 ticks is a whole number of 2^32 ms.
fn ms(ticks: u32) -> u32 {
    ticks.wrapping_mul(MS_PER_TICK)
}

impl<T> Playout<T> {
    pub fn new(mode: Mode) -> Self {
        let mut p = Self {
            mode,
            lanes: HashMap::new(),
            margin: 0,
            margin_at: 0,
            stats: PlayoutStats::default(),
            last_release: None,
        };
        p.set_mode(mode);
        p
    }

    /// Changes the mode. Reports already held stay held; with [`Mode::Off`]
    /// the next [`release`](Self::release) applies them all.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.margin = self.margin.clamp(self.min_margin(), self.max_margin());
        if let Mode::Fixed(ms) = mode {
            self.margin = ms;
        }
        self.stats.margin_ms = self.margin;
    }

    fn min_margin(&self) -> u32 {
        match self.mode {
            Mode::Off => 0,
            Mode::Fixed(ms) => ms,
            Mode::Auto { min_ms, .. } => min_ms,
        }
    }

    fn max_margin(&self) -> u32 {
        match self.mode {
            Mode::Off => 0,
            Mode::Fixed(ms) => ms,
            Mode::Auto { min_ms, max_ms } => max_ms.max(min_ms),
        }
    }

    pub fn stats(&self) -> PlayoutStats {
        self.stats
    }

    /// Takes a report from `pid` stamped `stamp` (server ticks) that arrived
    /// at `now` (server ticks, as the client reckons them). See
    /// [`push_ms`](Self::push_ms) for a clock finer than a tick.
    pub fn push(&mut self, pid: i16, stamp: u32, now: u32, item: T) {
        let now = ms(now);
        self.push_at(pid, stamp, now, now, 0, item);
    }

    /// [`push`](Self::push) with `now` in milliseconds of the server's clock
    /// (its ticks times ten, plus the milliseconds since the last tick).
    ///
    /// The client reads the network once a frame, so a report pushed now
    /// arrived some time since the last [`release_ms`](Self::release_ms),
    /// and its stamp is a whole tick, so the zone had it up to a tick after
    /// it says. Neither is jitter: how late a report is, which sets the
    /// margin, is taken from the earliest it could have arrived and the
    /// latest its stamp can mean. Otherwise the margin would rise to a frame
    /// and a tick on a path with no jitter at all, and hold every report a
    /// frame.
    pub fn push_ms(&mut self, pid: i16, stamp: u32, now: u32, item: T) {
        let since = self
            .last_release
            .filter(|&l| diff(now, l) >= 0)
            .unwrap_or(now);
        self.push_at(pid, stamp, now, since, MS_PER_TICK - 1, item);
    }

    /// Takes a report that was read at `now` and arrived at `since` or
    /// later, stamped `stamp` (a tick that may stand for up to `slack` ms
    /// later).
    fn push_at(&mut self, pid: i16, stamp: u32, now: u32, since: u32, slack: u32, item: T) {
        let age = diff(now, ms(stamp)).max(0) as u32;
        let least_age = diff(since, ms(stamp).wrapping_add(slack)).max(0) as u32;
        let max_margin = self.max_margin();
        let lane = self.lanes.entry(pid).or_insert_with(|| Lane {
            queue: VecDeque::new(),
            floor: age,
            floor_at: now,
            played: None,
        });
        if lane.played.is_some_and(|p| diff(stamp, p) <= 0) {
            // older than one already applied: it would move the ship back
            return;
        }
        if age <= lane.floor(now) {
            lane.floor = age;
            lane.floor_at = now;
        }
        let lateness = least_age - least_age.min(lane.floor(now));
        if lateness > self.margin {
            // later than the buffer allowed for when it came, so shown at
            // once, even if it now raises the margin for those after it
            self.stats.late += 1;
        }
        if let Mode::Auto { .. } = self.mode
            && lateness >= self.margin
        {
            self.margin = lateness.min(max_margin);
            self.margin_at = now;
        }
        // keep the queue in server-time order
        let at = lane
            .queue
            .iter()
            .rposition(|&(s, _)| diff(s, stamp) < 0)
            .map_or(0, |i| i + 1);
        if lane.queue.get(at).is_some_and(|&(s, _)| s == stamp) {
            lane.queue[at].1 = item;
        } else {
            lane.queue.insert(at, (stamp, item));
        }
    }

    /// Every report stamped at `now` (milliseconds of the server's clock) or
    /// earlier, whatever the margin, oldest first per player, aged as in
    /// [`release_ms`](Self::release_ms). For a hidden window catching up
    /// tick by tick: nothing is drawn, so nothing needs smoothing, and each
    /// report, a weapon above all, has to land at the tick it stands for.
    pub fn release_through_ms(&mut self, now: u32) -> Vec<Due<T>> {
        self.last_release = Some(now);
        let mut out = Vec::new();
        for (&pid, lane) in &mut self.lanes {
            while lane
                .queue
                .front()
                .is_some_and(|&(stamp, _)| diff(now, ms(stamp)) >= 0)
            {
                let Some((stamp, item)) = lane.queue.pop_front() else {
                    break;
                };
                lane.played = Some(stamp);
                out.push(Due {
                    pid,
                    age: diff(now, ms(stamp)).max(0) as u32 / MS_PER_TICK,
                    item,
                });
            }
        }
        self.stats.played += out.len() as u64;
        out
    }

    /// The reports due at `now` (server ticks), oldest first per player.
    /// Call it once a frame, after pushing what arrived. See
    /// [`release_ms`](Self::release_ms) for a clock finer than a tick.
    pub fn release(&mut self, now: u32) -> Vec<Due<T>> {
        self.release_ms(ms(now))
    }

    /// [`release`](Self::release) with `now` in milliseconds of the server's
    /// clock, as for [`push_ms`](Self::push_ms). A report's age is still
    /// whole ticks (rounded down), as the simulation carries it forward.
    pub fn release_ms(&mut self, now: u32) -> Vec<Due<T>> {
        self.last_release = Some(now);
        if let Mode::Auto { .. } = self.mode {
            let since = diff(now, self.margin_at).max(0) as u32;
            if self.margin > self.min_margin() && since >= MARGIN_DECAY {
                let steps = since / MARGIN_DECAY;
                self.margin = self
                    .margin
                    .saturating_sub(steps * MS_PER_TICK)
                    .max(self.min_margin());
                self.margin_at = self.margin_at.wrapping_add(steps * MARGIN_DECAY);
            }
            self.margin = self.margin.max(self.min_margin());
        }
        self.stats.margin_ms = self.margin;
        let off = self.mode == Mode::Off;
        let margin = self.margin;
        let mut out = Vec::new();
        for (&pid, lane) in &mut self.lanes {
            let hold = lane.floor(now) + margin;
            while let Some(&(stamp, _)) = lane.queue.front() {
                let due =
                    off || lane.queue.len() > MAX_QUEUED || diff(now, ms(stamp)) >= hold as i32;
                if !due {
                    break;
                }
                let Some((stamp, item)) = lane.queue.pop_front() else {
                    break;
                };
                lane.played = Some(stamp);
                out.push(Due {
                    pid,
                    age: diff(now, ms(stamp)).max(0) as u32 / MS_PER_TICK,
                    item,
                });
            }
        }
        self.stats.played += out.len() as u64;
        out
    }

    /// Drops what is held for `pid` (they left).
    pub fn forget(&mut self, pid: i16) {
        self.lanes.remove(&pid);
    }

    /// Drops what is held for `pid` and refuses any report of theirs stamped
    /// before `now`, keeping their transit floor: they were killed or changed
    /// ship, and a position from before that would put the old ship back.
    /// Everything held goes, a report stamped ahead of `now` too (the
    /// sender's clock ahead, or our estimate behind): it is still from
    /// before the event.
    pub fn hold_back(&mut self, pid: i16, now: u32) {
        if let Some(lane) = self.lanes.get_mut(&pid) {
            lane.queue.clear();
            lane.played = Some(now);
        }
    }

    /// [`hold_back`](Self::hold_back) for a hidden window catching up, which
    /// applies the event at `at` (server ticks), its place among `pid`'s
    /// reports: those before it go, and those that came after it stay.
    pub fn hold_back_before(&mut self, pid: i16, at: u32) {
        if let Some(lane) = self.lanes.get_mut(&pid) {
            lane.queue.retain(|&(stamp, _)| diff(stamp, at) >= 0);
            lane.played = Some(at.wrapping_sub(1));
        }
    }

    /// The stamp (server ticks) of `pid`'s newest report, held or already
    /// played, if any.
    pub fn newest(&self, pid: i16) -> Option<u32> {
        let lane = self.lanes.get(&pid)?;
        lane.queue.back().map(|&(s, _)| s).or(lane.played)
    }

    /// Drops everything (a new arena or connection). The counters stay.
    pub fn clear(&mut self) {
        self.lanes.clear();
        self.margin = self.min_margin();
        self.stats.margin_ms = self.margin;
        self.last_release = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player sending every `every` ticks, each report taking `transit`
    /// ticks plus `extra(n)` to arrive. Returns (applied at, stamp, age) for
    /// every report applied, stepping the clock a tick at a time, and the
    /// counters as the last report was applied (before the margin decays
    /// in the quiet after it).
    fn run(
        mode: Mode,
        reports: u32,
        every: u32,
        transit: u32,
        extra: impl Fn(u32) -> u32,
    ) -> (Vec<(u32, u32, u32)>, PlayoutStats) {
        let mut p = Playout::new(mode);
        let start = 1_000u32;
        let mut arrivals: Vec<(u32, u32)> = (0..reports)
            .map(|n| {
                let stamp = start + n * every;
                (stamp + transit + extra(n), stamp)
            })
            .collect();
        arrivals.sort();
        let end = start + reports * every + transit + 200;
        let mut applied = Vec::new();
        let mut next = 0;
        let mut last = PlayoutStats::default();
        for now in start..end {
            while next < arrivals.len() && arrivals[next].0 == now {
                let stamp = arrivals[next].1;
                p.push(7, stamp, now, stamp);
                next += 1;
            }
            let mut stats = None;
            for d in p.release(now) {
                applied.push((now, d.item, d.age));
                stats = Some(p.stats());
            }
            if applied.len() == reports as usize
                && let Some(s) = stats
            {
                last = s;
            }
        }
        (applied, last)
    }

    /// Reports alternately 60 ms (6 ticks) late are applied at an even
    /// spacing and a steady age once the buffer has seen one late report.
    #[test]
    fn alternately_late_reports_are_applied_evenly() {
        let (applied, stats) = run(
            Mode::default(),
            100,
            10,
            5,
            |n| if n % 2 == 1 { 6 } else { 0 },
        );
        assert_eq!(applied.len(), 100, "every report is applied");
        let settled = &applied[4..];
        for w in settled.windows(2) {
            assert_eq!(w[1].0 - w[0].0, 10, "applied every 10 ticks: {w:?}");
        }
        assert!(
            settled.iter().all(|&(_, _, age)| age == 5 + 6),
            "{settled:?}"
        );
        // The margin is what was needed, no more.
        assert_eq!(stats.margin_ms, 60);
        assert!(
            stats.late <= 2,
            "only the first late report was late: {stats:?}"
        );
    }

    /// Without the buffer the same stream is applied unevenly: 4 and 16 ticks
    /// apart, at ages 5 and 11.
    #[test]
    fn without_the_buffer_the_spacing_follows_the_jitter() {
        let (applied, _) = run(Mode::Off, 100, 10, 5, |n| if n % 2 == 1 { 6 } else { 0 });
        let gaps: std::collections::BTreeSet<u32> =
            applied.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert_eq!(gaps, [4, 16].into());
    }

    /// No jitter, no delay: on a steady path the buffer adds nothing.
    #[test]
    fn a_steady_path_adds_no_delay() {
        let (applied, stats) = run(Mode::default(), 50, 10, 8, |_| 0);
        assert!(applied.iter().all(|&(_, _, age)| age == 8));
        assert_eq!(stats.margin_ms, 0);
        assert_eq!(stats.late, 0);
    }

    /// One spike raises the margin to cover it, then it falls back.
    #[test]
    fn a_spike_raises_the_margin_and_it_decays() {
        let mut p = Playout::new(Mode::default());
        p.push(1, 100, 105, ());
        p.release(105);
        p.push(1, 110, 125, ()); // 10 ticks late: due now, at the new margin
        assert_eq!(p.release(125).len(), 1);
        assert_eq!(p.stats().margin_ms, 100);
        p.push(1, 120, 125, ()); // on time: held to the new margin
        assert_eq!(p.release(126).len(), 0);
        assert_eq!(p.release(135).len(), 1);
        // a second later the margin has come down by two ticks
        p.release(225);
        assert_eq!(p.stats().margin_ms, 80);
        p.release(2000);
        assert_eq!(p.stats().margin_ms, 0);
    }

    /// The cap holds; a report later than it is applied at once and counted.
    #[test]
    fn the_cap_holds_and_later_reports_count_as_late() {
        let mode = Mode::Auto {
            min_ms: 0,
            max_ms: 30,
        };
        let (applied, stats) = run(mode, 40, 10, 5, |n| if n % 2 == 1 { 6 } else { 0 });
        assert_eq!(applied.len(), 40);
        assert_eq!(stats.margin_ms, 30);
        assert!(stats.late >= 19, "{stats:?}");
    }

    /// A fixed margin is held whatever the jitter; the floor is a minimum.
    #[test]
    fn fixed_and_floor_margins() {
        let (applied, stats) = run(Mode::Fixed(40), 30, 10, 5, |_| 0);
        assert!(applied.iter().all(|&(_, _, age)| age == 9));
        assert_eq!(stats.margin_ms, 40);
        let floor = Mode::Auto {
            min_ms: 20,
            max_ms: 150,
        };
        let (applied, _) = run(floor, 30, 10, 5, |_| 0);
        assert!(applied.iter().all(|&(_, _, age)| age == 7));
    }

    /// Reports that arrive out of order are applied in order, and one older
    /// than a report already applied is dropped.
    #[test]
    fn order_is_kept_and_stale_reports_dropped() {
        let mut p = Playout::new(Mode::Fixed(50));
        p.push(3, 20, 25, 20);
        p.push(3, 10, 26, 10);
        let got: Vec<_> = p.release(40).into_iter().map(|d| d.item).collect();
        assert_eq!(got, [10, 20]);
        p.push(3, 15, 41, 15);
        assert!(p.release(100).is_empty());
    }

    /// The transit floor follows a path that got slower.
    #[test]
    fn the_floor_follows_a_slower_path() {
        let (applied, _) = run(
            Mode::default(),
            600,
            10,
            5,
            |n| if n >= 100 { 20 } else { 0 },
        );
        let (_, _, age) = *applied.last().unwrap();
        assert!(
            age <= 25 + 2,
            "the floor caught up with the slower path: {age}"
        );
    }

    /// After a kill, nothing held from before it is applied, early or late;
    /// reports after it are.
    #[test]
    fn hold_back_drops_a_report_stamped_ahead_too() {
        // Live, a report can be stamped ahead of the clock (the sender's is
        // ahead): held when the kill comes, it is still from before it.
        let mut p = Playout::new(Mode::Fixed(50));
        p.push(8, 1002, 1001, 1002);
        p.hold_back(8, 1000);
        assert!(p.release(1100).is_empty(), "no ghost where it died");
        // Catching up, the event's place keeps what came after it.
        let mut p = Playout::new(Mode::Off);
        p.push(8, 990, 1000, 990);
        p.push(8, 1002, 1000, 1002);
        p.hold_back_before(8, 1000);
        assert_eq!(
            p.release(1100).iter().map(|d| d.item).collect::<Vec<_>>(),
            [1002]
        );
    }

    #[test]
    fn hold_back_drops_reports_from_before() {
        let mut p = Playout::new(Mode::Fixed(50));
        p.push(2, 100, 105, 100);
        p.hold_back(2, 106);
        p.push(2, 104, 107, 104); // sent before the kill, arrived after it
        assert!(p.release(200).is_empty());
        p.push(2, 150, 155, 150);
        assert_eq!(p.release(300).len(), 1);
    }

    /// A clock that steps back (a resync) does not make the floor or the
    /// margin jump.
    #[test]
    fn a_clock_stepping_back_changes_nothing() {
        let mut p = Playout::new(Mode::default());
        p.push(1, 1000, 1005, ());
        p.push(1, 1010, 1021, ()); // 6 ticks late: margin 60 ms
        p.release(1021);
        assert_eq!(p.stats().margin_ms, 60);
        p.release(990); // the clock went back 31 ticks
        assert_eq!(p.stats().margin_ms, 60);
        p.push(1, 1020, 1025, ());
        assert!(p.release(1025).is_empty(), "the floor did not jump");
        assert_eq!(p.release(1031).len(), 1);
    }

    /// On a millisecond clock a report leaves at the millisecond it is due,
    /// not at the next tick boundary; its age is still whole ticks.
    #[test]
    fn release_is_to_the_millisecond() {
        let mut p = Playout::new(Mode::Fixed(25));
        // stamped at tick 100 (1000 ms), arrived at 1043 ms: floor 43 ms
        p.push_ms(4, 100, 1_043, 'a');
        assert!(p.release_ms(1_067).is_empty(), "due at 1043 + 25 = 1068");
        let due = p.release_ms(1_068);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].age, 6, "68 ms is 6 whole ticks");
        assert_eq!(p.stats().margin_ms, 25, "not rounded up to a tick");
    }

    /// A steady path seen a frame at a time: reports sent every 7 ticks
    /// take 43 ms, but the client reads them only at its 60 Hz frames, so
    /// each is seen 0-16 ms after it came. That spread, and the tick a stamp
    /// may stand for, is not jitter: the margin stays at nothing and every
    /// report is released at the frame that reads it. Jitter beyond a frame
    /// still raises the margin.
    #[test]
    fn reading_once_a_frame_is_not_jitter() {
        let frames = |late: &dyn Fn(u32) -> u32| {
            let mut p = Playout::new(Mode::default());
            let mut held = 0;
            let mut next = 0u32;
            let mut frame = 0u32;
            let mut margin = 0;
            while next < 60 {
                let now = frame * 50 / 3; // 60 Hz in ms
                let mut pushed = 0;
                while next < 60 && next * 70 + 43 + late(next) <= now {
                    p.push_ms(9, next * 7, now, next);
                    next += 1;
                    pushed += 1;
                }
                held += pushed - p.release_ms(now).len().min(pushed);
                margin = margin.max(p.stats().margin_ms);
                frame += 1;
            }
            (held, margin)
        };
        assert_eq!(frames(&|_| 0), (0, 0), "steady: none held, no margin");
        let (_, margin) = frames(&|n| if n % 2 == 1 { 60 } else { 0 });
        assert!(margin >= 30, "60 ms of jitter still counts: {margin}");
    }

    /// If the clock steps back between frames (a resync), a report pushed
    /// after it is judged as if it came at `now`: no lateness made up from
    /// a previous frame that is now in the future.
    #[test]
    fn a_frame_clock_stepping_back_is_read_as_now() {
        let mut p = Playout::new(Mode::default());
        p.push_ms(2, 100, 1_040, 'a'); // floor 40 ms
        p.release_ms(1_040);
        p.release_ms(2_000); // the previous frame, then the clock went back
        p.push_ms(2, 110, 1_150, 'b'); // 50 ms old: 10 ms over the floor
        assert!(p.stats().margin_ms <= 10, "{:?}", p.stats());
        assert_eq!(p.release_ms(1_160).len(), 1);
    }

    /// Both clocks wrap together: ten times 2^31 ticks is a whole number of
    /// 2^32 ms, so a report stamped just before the tick clock wraps is due
    /// just after.
    #[test]
    fn the_millisecond_clock_wraps_with_the_ticks() {
        let mut p = Playout::new(Mode::Fixed(20));
        let last = 0x7FFF_FFFFu32; // the tick clock's last value
        p.push_ms(1, last, 0, 'a'); // 10 ms old, at the wrap: due at 20 ms
        assert!(p.release_ms(19).is_empty());
        assert_eq!(p.release_ms(20).len(), 1);
    }

    #[test]
    fn the_clock_may_wrap() {
        let mut p = Playout::new(Mode::Fixed(20));
        p.push(1, u32::MAX - 1, 3, 'a');
        assert!(p.release(4).is_empty());
        assert_eq!(p.release(6).len(), 1);
    }

    /// The whole path: a ship flying a circle reports every 100 ms, and the
    /// reports arrive with jitter. They go through the buffer into the
    /// simulation as the client applies them, and the ship drawn each tick is
    /// measured. Each report sets the ship's velocity and starts a correction,
    /// so a report applied early or late changes the drawn speed by a
    /// different amount; applied at a steady age, the speed stays even.
    #[test]
    fn a_jittery_stream_is_drawn_smoothly() {
        // every other report 60 ms late, as in the issue
        let alternating = |n: u32| -> u32 { if n % 2 == 1 { 6 } else { 0 } };
        // and 0-80 ms late, scrambled
        let scrambled = |n: u32| (n.wrapping_mul(2_654_435_761) >> 13) % 9;
        for (name, late) in [
            ("alternating", &alternating as &dyn Fn(u32) -> u32),
            ("scrambled", &scrambled),
        ] {
            let off = drawn(Mode::Off, late);
            let on = drawn(Mode::default(), late);
            eprintln!("{name}: speed sd {:.4} buffered, {:.4} not", on.0, off.0);
            assert!(
                on.0 < off.0 * 0.75,
                "{name}: the drawn speed varies by {:.4} px a tick buffered, {:.4} not",
                on.0,
                off.0
            );
            // Not stalled or snapping: the drawn ship keeps to the circle's
            // speed of about 1.5 px a tick on average.
            assert!((on.1 - 1.5).abs() < 0.2, "{name}: mean speed {:.3}", on.1);
        }
    }

    /// The circle, as the sender flew it: position in pixels and velocity in
    /// pixels per 10 s at tick `t`. 1.5 px a tick, under a warbird's top speed
    /// (the simulation holds remote ships to it as well).
    fn circle(t: u32) -> (i32, i32, i32, i32) {
        let w = std::f64::consts::TAU / 420.0;
        let a = f64::from(t) * w;
        let r = 100.0;
        let (x, y) = (8192.0 + r * a.cos(), 8192.0 + r * a.sin());
        let (vx, vy) = (-r * w * a.sin() * 1000.0, r * w * a.cos() * 1000.0);
        (x as i32, y as i32, vx as i32, vy as i32)
    }

    /// Plays the circle's reports, stamped every 10 ticks and arriving
    /// 5 + `late(n)` ticks later, through a buffer in `mode` into a world, and
    /// returns the spread (standard deviation) and mean of the ship's drawn
    /// speed in pixels a tick, after the first second.
    fn drawn(mode: Mode, late: &dyn Fn(u32) -> u32) -> (f64, f64) {
        use oss_sim::{ArenaSettings, POS_SCALE, RemoteState, TileMap, World};

        let (map, _) = TileMap::from_entries(std::iter::empty());
        let mut world = World::new(map, ArenaSettings::sandbox(), 1);
        let i = world.add_remote_ship(5, 0, 0);
        let mut p = Playout::new(mode);
        let mut arrivals: Vec<(u32, u32)> =
            (0..150).map(|n| (n * 10 + 5 + late(n), n * 10)).collect();
        arrivals.sort();
        let mut next = 0;
        let mut at = Vec::new();
        for now in 0..1500u32 {
            while next < arrivals.len() && arrivals[next].0 == now {
                p.push(5, arrivals[next].1, now, arrivals[next].1);
                next += 1;
            }
            for d in p.release(now) {
                let (x, y, x_speed, y_speed) = circle(d.item);
                let st = RemoteState {
                    x,
                    y,
                    x_speed,
                    y_speed,
                    direction: 0,
                    toggles: 0,
                    bounty: 0,
                    energy: None,
                };
                world.set_remote_state(i, &st, d.age);
            }
            world.step(&[]);
            let pos = world.ships[i].pos;
            at.push((
                pos.x as f64 / POS_SCALE as f64,
                pos.y as f64 / POS_SCALE as f64,
            ));
        }
        let speed: Vec<f64> = at[100..]
            .windows(2)
            .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
            .collect();
        let mean = speed.iter().sum::<f64>() / speed.len() as f64;
        let var = speed.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / speed.len() as f64;
        (var.sqrt(), mean)
    }
}
