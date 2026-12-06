//! How often the game is updated and drawn, and the longest wait between
//! either, for the F12 detail line and a log line every few seconds.
//!
//! In a browser the two differ: the page draws when the browser asks
//! (the display's refresh rate, or less), while the game and its connection
//! also run between those draws. A player reporting choppy flying can read
//! both off the screen, or copy them from the browser's console.

use std::time::Duration;

use web_time::Instant;

/// Each figure shown covers this much time.
const SHOWN_OVER: Duration = Duration::from_secs(1);
/// The log line covers this much time.
const LOGGED_OVER: Duration = Duration::from_secs(10);

/// Counts one kind of event and the longest wait between two of them.
#[derive(Debug, Default, Clone, Copy)]
struct Beats {
    last: Option<Instant>,
    count: u32,
    longest_wait: Duration,
}

impl Beats {
    fn beat(&mut self, now: Instant) {
        if let Some(last) = self.last {
            self.longest_wait = self.longest_wait.max(now.saturating_duration_since(last));
        }
        self.last = Some(now);
        self.count += 1;
    }

    /// The count and longest wait so far, starting both again (the time of
    /// the last beat is kept, so a wait across the boundary still counts).
    fn take(&mut self) -> (u32, Duration) {
        let taken = (self.count, self.longest_wait);
        self.count = 0;
        self.longest_wait = Duration::ZERO;
        taken
    }
}

/// Updates and draws over a stretch of time.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct PacingFigures {
    pub updates_per_sec: f32,
    pub draws_per_sec: f32,
    /// The longest time between two updates, and between two draws.
    pub longest_update_wait: Duration,
    pub longest_draw_wait: Duration,
}

impl PacingFigures {
    fn over(updates: (u32, Duration), draws: (u32, Duration), secs: f32) -> Self {
        Self {
            updates_per_sec: updates.0 as f32 / secs,
            draws_per_sec: draws.0 as f32 / secs,
            longest_update_wait: updates.1,
            longest_draw_wait: draws.1,
        }
    }

    /// The figures as one line of text.
    pub(crate) fn line(&self) -> String {
        format!(
            "{:.0} updates/s  {:.0} draws/s  longest wait {} ms updating, {} ms drawing",
            self.updates_per_sec,
            self.draws_per_sec,
            self.longest_update_wait.as_millis(),
            self.longest_draw_wait.as_millis(),
        )
    }
}

/// One stretch of counting.
#[derive(Debug, Default)]
struct Stretch {
    began: Option<Instant>,
    updates: Beats,
    draws: Beats,
}

impl Stretch {
    /// The figures once `length` has passed since the stretch began, which
    /// starts the next one.
    fn close_after(&mut self, length: Duration, now: Instant) -> Option<PacingFigures> {
        let began = *self.began.get_or_insert(now);
        let secs = now.saturating_duration_since(began);
        if secs < length {
            return None;
        }
        self.began = Some(now);
        let secs = secs.as_secs_f32();
        Some(PacingFigures::over(
            self.updates.take(),
            self.draws.take(),
            secs,
        ))
    }
}

/// Keeps the figures for the screen (over the last second) and for the log
/// (over the last ten).
#[derive(Debug, Default)]
pub(crate) struct Pacing {
    shown: Stretch,
    logged: Stretch,
    latest: PacingFigures,
}

impl Pacing {
    /// The game was updated at `now`. Returns a line for the log when one is
    /// due.
    pub(crate) fn updated(&mut self, now: Instant) -> Option<String> {
        self.shown.updates.beat(now);
        self.logged.updates.beat(now);
        if let Some(figures) = self.shown.close_after(SHOWN_OVER, now) {
            self.latest = figures;
        }
        self.logged
            .close_after(LOGGED_OVER, now)
            .map(|f| format!("pacing: {}", f.line()))
    }

    /// A frame was drawn at `now`.
    pub(crate) fn drawn(&mut self, now: Instant) {
        self.shown.draws.beat(now);
        self.logged.draws.beat(now);
    }

    /// The figures over the last whole second.
    pub(crate) fn latest(&self) -> PacingFigures {
        self.latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays a second of updates every `update_ms` and draws every
    /// `draw_ms` (both in whole milliseconds) from `start`, returning the
    /// log lines that came.
    fn play(p: &mut Pacing, start: Instant, ms: u64, update_ms: u64, draw_ms: u64) -> Vec<String> {
        let mut lines = Vec::new();
        for t in 1..=ms {
            let now = start + Duration::from_millis(t);
            if t % draw_ms == 0 {
                p.drawn(now);
            }
            if t % update_ms == 0 {
                lines.extend(p.updated(now));
            }
        }
        lines
    }

    /// Updates every 4 ms and draws at 60 Hz show as 250 and 60 a second,
    /// with the longest waits between each.
    #[test]
    fn updates_and_draws_are_counted_apart() {
        let mut p = Pacing::default();
        let start = Instant::now();
        p.updated(start);
        play(&mut p, start, 2_000, 4, 17);
        let f = p.latest();
        assert!((f.updates_per_sec - 250.0).abs() < 2.0, "{f:?}");
        assert!((f.draws_per_sec - 60.0).abs() < 2.0, "{f:?}");
        assert_eq!(f.longest_update_wait, Duration::from_millis(4));
        assert_eq!(f.longest_draw_wait, Duration::from_millis(17));
    }

    /// A stall shows as the longest wait in the second it fell in, and is
    /// gone from the figures a second later.
    #[test]
    fn a_stall_shows_then_clears() {
        let mut p = Pacing::default();
        let start = Instant::now();
        p.updated(start);
        play(&mut p, start, 1_000, 4, 16);
        let after = start + Duration::from_millis(1_300);
        p.drawn(after);
        p.updated(after);
        play(&mut p, after, 1_000, 4, 16);
        assert_eq!(p.latest().longest_update_wait, Duration::from_millis(300));
        assert_eq!(
            p.latest().longest_draw_wait,
            Duration::from_millis(1_300 - 992)
        );
        play(&mut p, after + Duration::from_millis(1_000), 1_100, 4, 16);
        assert_eq!(p.latest().longest_update_wait, Duration::from_millis(4));
    }

    /// The log gets a line every ten seconds, not every update.
    #[test]
    fn the_log_hears_every_ten_seconds() {
        let mut p = Pacing::default();
        let start = Instant::now();
        p.updated(start);
        let lines = play(&mut p, start, 25_000, 5, 33);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with(
                "pacing: 200 updates/s  30 draws/s  longest wait 5 ms updating, 33 ms drawing"
            ),
            "{}",
            lines[0]
        );
    }

    /// A hidden page draws nothing; that reads as no draws, not a guess.
    #[test]
    fn no_draws_read_as_none() {
        let mut p = Pacing::default();
        let start = Instant::now();
        p.updated(start);
        play(&mut p, start, 1_500, 5, u64::MAX);
        let f = p.latest();
        assert_eq!(f.draws_per_sec, 0.0);
        assert_eq!(f.longest_draw_wait, Duration::ZERO);
        assert!(f.updates_per_sec > 150.0);
    }
}
