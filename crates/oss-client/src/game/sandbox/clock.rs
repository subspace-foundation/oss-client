//! Keeping the world's tick count on the server's clock, online.
//!
//! The world runs in fixed ticks that each frame catches up all at once from
//! the real time it covered (`acc`, the time not yet run). Left alone, that
//! count drifts from the server's. A large difference is jumped at once. A
//! small one is worked off by letting the clock run a little fast or slow,
//! never by adding or dropping a whole tick, which shows as a hop of your
//! ship.

use std::fmt;
use std::time::Duration;

use super::TICK;

/// A difference larger than this many ticks is jumped, not worked off: the
/// clock was resynchronised, or the page or window stalled for seconds.
pub(super) const JUMP_PAST_TICKS: u32 = 200;
/// The share of real time by which the clock runs fast or slow while working
/// off a difference: 5% at up to five ticks off, a point more for each tick
/// past that, and never more than 20%. Five ticks take about 0.6 s; the most
/// that is ever worked off, just short of a jump, about 10 s.
const BASE_SHARE: f64 = 0.05;
const SHARE_PER_EXTRA_TICK: f64 = 0.01;
const TOP_SHARE: f64 = 0.20;
/// A correction starts at three ticks off (one or two is rounding between
/// the two clocks) and goes on until the clocks are within one tick.
const START_AT_TICKS: u32 = 3;
const DONE_WITHIN_TICKS: u32 = 1;
/// Seconds between the clock's log lines at most; the rest are counted.
const LOG_INTERVAL: f32 = 5.0;

/// How fast or slow the clock runs with `off` ticks still to work off.
fn share_of_real_time(off: u32) -> f64 {
    let extra = f64::from(off.saturating_sub(5));
    (BASE_SHARE + SHARE_PER_EXTRA_TICK * extra).min(TOP_SHARE)
}

/// What a frame did to the clock that is worth a log line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ClockFix {
    /// Moved straight to the server's tick, `by` ticks forward (negative: back).
    Jumped { by: i32 },
    /// A difference of `from` ticks has been worked off, over `secs` seconds.
    Settled { from: i32, secs: f32 },
}

impl fmt::Display for ClockFix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Jumped { by } => write!(f, "clock: jumped {by} ticks to the server's"),
            Self::Settled { from, secs } => write!(
                f,
                "clock: caught up {from} ticks with the server's over {secs:.2} s"
            ),
        }
    }
}

/// The correction under way: when it began (session seconds) and how many
/// ticks off the clock was then (positive: behind the server).
#[derive(Debug, Clone, Copy)]
struct Underway {
    began: f32,
    off: i32,
}

/// The state of keeping the world's ticks on the server's.
#[derive(Default)]
pub(super) struct ClockSync {
    underway: Option<Underway>,
}

impl ClockSync {
    /// Runs once a frame, after the frame's real time `dt` has been added to
    /// `acc` and before whole ticks are run from it. `tick` is the world's
    /// tick, `server` the server's tick now, and `now` the session clock in
    /// seconds. Moves `tick` (a jump) or `acc` (working a difference off), and
    /// reports a jump or a finished correction.
    pub(super) fn frame(
        &mut self,
        tick: &mut u32,
        acc: &mut Duration,
        server: u32,
        dt: Duration,
        now: f32,
    ) -> Option<ClockFix> {
        // Ticks already in `acc` will run this frame, so they count as done.
        let queued = (acc.as_nanos() / TICK.as_nanos()) as i32;
        let behind = server.wrapping_sub(*tick) as i32 - queued;
        let off = behind.unsigned_abs();
        if off > JUMP_PAST_TICKS {
            *tick = server;
            *acc = Duration::ZERO;
            self.underway = None;
            return Some(ClockFix::Jumped { by: behind });
        }
        let keep_going = match self.underway {
            None => off >= START_AT_TICKS,
            Some(_) => off > DONE_WITHIN_TICKS,
        };
        if !keep_going {
            return self.underway.take().map(|u| ClockFix::Settled {
                from: u.off,
                secs: now - u.began,
            });
        }
        self.underway.get_or_insert(Underway {
            began: now,
            off: behind,
        });
        let nudge = dt.mul_f64(share_of_real_time(off));
        *acc = if behind > 0 {
            *acc + nudge
        } else {
            acc.saturating_sub(nudge)
        };
        None
    }

    /// Whether a difference is being worked off.
    #[cfg(test)]
    fn correcting(&self) -> bool {
        self.underway.is_some()
    }
}

/// Holds the clock's log lines to one every [`LOG_INTERVAL`] seconds, and
/// says how many it held back when it next lets one through.
#[derive(Default)]
pub(super) struct ClockLog {
    last_line: Option<f32>,
    held_back: u32,
}

impl ClockLog {
    /// Writes `fix` to the log at info, at session time `now`, unless a line
    /// went out too recently. Returns the line it wrote.
    pub(super) fn write(&mut self, now: f32, fix: ClockFix) -> Option<String> {
        if let Some(at) = self.last_line
            && now - at < LOG_INTERVAL
        {
            self.held_back += 1;
            return None;
        }
        let line = match self.held_back {
            0 => fix.to_string(),
            n => format!("{fix} (and {n} more since the last line)"),
        };
        log::info!("{line}");
        self.last_line = Some(now);
        self.held_back = 0;
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{LONGEST_FRAME, MAX_TICKS_PER_FRAME};
    use super::*;

    /// A server clock and the client's frame loop around [`ClockSync`], as
    /// `Sandbox::update` runs it: each frame's time (cut to the longest frame)
    /// goes into `acc`, the clock is synced, then whole ticks run, at most
    /// [`MAX_TICKS_PER_FRAME`] of them before the rest is given up.
    struct Rig {
        sync: ClockSync,
        tick: u32,
        acc: Duration,
        /// Real time since the start.
        elapsed: Duration,
        /// Where the server's tick count started, against ours at 0.
        server_start: u32,
        fixes: Vec<(f32, ClockFix)>,
    }

    impl Rig {
        /// The server `ahead` ticks ahead of us (negative: behind).
        fn new(ahead: i32) -> Self {
            Self {
                sync: ClockSync::default(),
                tick: 1_000,
                acc: Duration::ZERO,
                elapsed: Duration::ZERO,
                server_start: 1_000u32.wrapping_add_signed(ahead),
                fixes: Vec::new(),
            }
        }

        fn server(&self) -> u32 {
            let ran = (self.elapsed.as_nanos() / TICK.as_nanos()) as u32;
            self.server_start.wrapping_add(ran)
        }

        /// How far we are behind the server, counting ticks queued in `acc`.
        fn behind(&self) -> i32 {
            let queued = (self.acc.as_nanos() / TICK.as_nanos()) as i32;
            self.server().wrapping_sub(self.tick) as i32 - queued
        }

        /// One frame that took `real` of real time.
        fn frame(&mut self, real: Duration) {
            self.elapsed += real;
            let dt = real.min(LONGEST_FRAME);
            self.acc += dt;
            let now = self.elapsed.as_secs_f32();
            let server = self.server();
            let before = self.acc;
            if let Some(fix) = self
                .sync
                .frame(&mut self.tick, &mut self.acc, server, dt, now)
            {
                self.fixes.push((now, fix));
            }
            if !matches!(self.fixes.last(), Some((t, ClockFix::Jumped { .. })) if *t == now) {
                // working off never moves the clock by more than the top share
                let moved = self.acc.abs_diff(before);
                assert!(moved <= dt.mul_f64(TOP_SHARE) + Duration::from_nanos(1));
            }
            let mut ran = 0;
            while self.acc >= TICK {
                self.acc -= TICK;
                self.tick = self.tick.wrapping_add(1);
                ran += 1;
                if ran >= MAX_TICKS_PER_FRAME {
                    self.acc = Duration::ZERO;
                    break;
                }
            }
        }

        /// Runs frames at `fps` for up to `secs`; returns the first
        /// `Settled` it reports, with the time it came.
        fn run(&mut self, fps: u32, secs: f64) -> Option<(f32, i32, f32)> {
            let dt = Duration::from_secs_f64(1.0 / f64::from(fps));
            let frames = (secs * f64::from(fps)) as u64;
            for _ in 0..frames {
                self.frame(dt);
                if let Some(&(at, ClockFix::Settled { from, secs })) = self.fixes.last() {
                    return Some((at, from, secs));
                }
            }
            None
        }
    }

    const RATES: [u32; 4] = [30, 60, 270, 40_000];

    /// Five ticks either way take the same time to work off at a 30 or 60 Hz
    /// display, a fast native loop and a covered window spinning far faster.
    #[test]
    fn drift_settles_in_equal_time_whatever_the_frame_rate() {
        for fps in RATES {
            for ahead in [5, -5] {
                let mut rig = Rig::new(ahead);
                let (_, from, secs) = rig
                    .run(fps, 5.0)
                    .unwrap_or_else(|| panic!("{fps} fps, server {ahead} ahead: never settled"));
                assert_eq!(from, ahead, "{fps} fps");
                assert!(
                    (0.5..=1.0).contains(&secs),
                    "{fps} fps, server {ahead} ahead: {secs:.3} s"
                );
                assert!(rig.behind().abs() <= 1, "{fps} fps: {}", rig.behind());
            }
        }
    }

    /// The most a correction ever meets, just short of a jump, is worked off
    /// in seconds, not most of a minute, and is never jumped.
    #[test]
    fn the_most_drift_a_slew_meets_settles_in_seconds() {
        for fps in RATES {
            for ahead in [199, -199] {
                let mut rig = Rig::new(ahead);
                let (_, _, secs) = rig
                    .run(fps, 30.0)
                    .unwrap_or_else(|| panic!("{fps} fps, {ahead}: never settled"));
                assert!(secs <= 12.0, "{fps} fps, {ahead}: {secs:.1} s");
                assert!(
                    !rig.fixes
                        .iter()
                        .any(|(_, f)| matches!(f, ClockFix::Jumped { .. })),
                    "{fps} fps, {ahead}: jumped"
                );
            }
        }
    }

    /// One or two ticks apart is rounding between the clocks: nothing moves.
    /// Once a correction is under way it goes on down to within one tick.
    #[test]
    fn one_or_two_ticks_off_is_left_alone() {
        let dt = Duration::from_millis(20);
        let start = Duration::from_millis(3);
        for server in [1_001, 1_002, 999, 998] {
            let mut sync = ClockSync::default();
            let (mut tick, mut acc) = (1_000, start);
            assert_eq!(sync.frame(&mut tick, &mut acc, server, dt, 0.0), None);
            assert_eq!((tick, acc), (1_000, start), "server at {server}");
            assert!(!sync.correcting());
        }
        // three behind: a correction starts and runs the clock 5% fast
        let mut sync = ClockSync::default();
        let (mut tick, mut acc) = (1_000, start);
        assert_eq!(sync.frame(&mut tick, &mut acc, 1_003, dt, 0.0), None);
        assert!(sync.correcting());
        assert_eq!(acc, start + Duration::from_millis(1));
        // two behind: still going
        assert_eq!(sync.frame(&mut tick, &mut acc, 1_002, dt, 0.1), None);
        assert!(sync.correcting());
        assert_eq!(acc, start + Duration::from_millis(2));
        // within one: done, and reported
        assert_eq!(
            sync.frame(&mut tick, &mut acc, 1_001, dt, 0.5),
            Some(ClockFix::Settled { from: 3, secs: 0.5 })
        );
        assert!(!sync.correcting());
        assert_eq!(acc, start + Duration::from_millis(2));
    }

    /// More than [`JUMP_PAST_TICKS`] off is jumped at once, either way, and
    /// ends any correction under way without reporting it as settled.
    #[test]
    fn a_big_difference_is_jumped_at_once() {
        let dt = Duration::from_millis(16);
        for server in [1_201u32, 799] {
            let mut sync = ClockSync::default();
            let (mut tick, mut acc) = (1_000u32, Duration::from_millis(7));
            sync.frame(&mut tick, &mut acc, 1_010, dt, 0.0);
            assert!(sync.correcting());
            let by = server.wrapping_sub(1_000) as i32;
            assert_eq!(
                sync.frame(&mut tick, &mut acc, server, dt, 0.1),
                Some(ClockFix::Jumped { by })
            );
            assert_eq!((tick, acc), (server, Duration::ZERO));
            assert!(!sync.correcting());
        }
        // exactly at the limit is still worked off
        let mut sync = ClockSync::default();
        let (mut tick, mut acc) = (1_000u32, Duration::ZERO);
        assert_eq!(sync.frame(&mut tick, &mut acc, 1_200, dt, 0.0), None);
        assert_eq!(tick, 1_000);
        assert!(sync.correcting());
    }

    /// A stall longer than one frame may cover leaves the world behind by
    /// what the longest frame and the tick cap could not run. Up to
    /// [`JUMP_PAST_TICKS`] that is worked off, smoothly, and reported once
    /// settled; past it, jumped.
    #[test]
    fn a_stall_past_the_tick_cap_is_worked_off_or_jumped() {
        let mut rig = Rig::new(0);
        rig.run(60, 1.0);
        assert!(rig.fixes.is_empty());
        // a 1 s stall: the frame counts 250 ms and runs 25 ticks of it, so
        // about 75 are left to catch up
        rig.frame(Duration::from_secs(1));
        assert!((74..=76).contains(&rig.behind()), "{}", rig.behind());
        assert!(rig.fixes.is_empty(), "not jumped");
        assert!(rig.sync.correcting());
        let (_, from, secs) = rig.run(60, 15.0).expect("settles");
        assert!((74..=76).contains(&from), "{from}");
        assert!(secs < 8.0, "{secs:.1} s");
        assert!(rig.behind().abs() <= 1);
        assert_eq!(rig.fixes.len(), 1, "one line for the whole correction");

        // a 3 s stall: about 275 behind, past the limit, so the stall's own
        // frame jumps, and nothing is left to work off
        let mut rig = Rig::new(0);
        rig.run(60, 1.0);
        rig.frame(Duration::from_secs(3));
        assert!(
            matches!(rig.fixes[..], [(_, ClockFix::Jumped { by: 274..=276 })]),
            "{:?}",
            rig.fixes
        );
        assert!(!rig.sync.correcting());
        rig.run(60, 1.0);
        assert!(rig.behind().abs() <= 1);
        assert_eq!(rig.fixes.len(), 1);
    }

    /// Log lines come at most every [`LOG_INTERVAL`] seconds; the next one to
    /// go out says how many were held back.
    #[test]
    fn clock_lines_are_held_to_one_every_few_seconds() {
        let fix = ClockFix::Jumped { by: 300 };
        let mut log = ClockLog::default();
        assert_eq!(
            log.write(10.0, fix).as_deref(),
            Some("clock: jumped 300 ticks to the server's")
        );
        assert_eq!(log.write(11.0, fix), None);
        assert_eq!(log.write(14.9, fix), None);
        let settled = ClockFix::Settled {
            from: -4,
            secs: 0.625,
        };
        assert_eq!(
            log.write(15.0, settled).as_deref(),
            Some(
                "clock: caught up -4 ticks with the server's over 0.62 s (and 2 more since the last line)"
            )
        );
        assert_eq!(log.write(15.5, fix), None);
    }
}
