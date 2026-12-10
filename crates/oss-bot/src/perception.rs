//! What a bot's brain is allowed to know about the other players, and when.
//!
//! A bot the zone launches runs on the zone's own host: its reports arrive
//! almost at once, and a brain fed straight from the session would see and
//! answer everything faster than any player could. [`Perception`] sits
//! between the session and the brain, and is the brain's only view of the
//! other players:
//!
//! - **Perceived delay** (`perceive_ms`): what the bot learns from the network
//!   is held this long before the brain sees it. A report keeps its true age
//!   plus the delay, and the brain sees each ship carried forward along its
//!   reported velocity to now, as a lagged player's client draws it: a ship
//!   flying straight is where it is, and a turn shows late.
//! - **Reaction time** (`react_ms` ± `react_spread_ms`): an *event* (a ship
//!   coming into view, or one changing course) changes what the brain sees
//!   only after this, per event. Until then the brain goes on seeing the ship
//!   as it was, flying its old course. Small corrections are not events.
//! - **Awareness** (`aware_px`): ships further than this are not seen, nor an
//!   enemy that is cloaked, nor a stealthed enemy beyond [`SCREEN_PX`], which
//!   only a radar would show.
//!
//! Everything here is deterministic for a given seed, so a recorded stream of
//! reports gives the same view every time.

use std::collections::{BTreeMap, VecDeque};

use crate::behave::Other;
use oss_proto::position::status;
use oss_session::RemotePosition;
use oss_sim::fixed::Rng;

/// How far a player sees on screen, in pixels: half a wide screen across.
pub const SCREEN_PX: f64 = 640.0;
/// A change of course of at least this many degrees is an event.
const TURN_EVENT_DEG: f64 = 20.0;
/// A change of speed of at least this many pixels per second is an event.
const SPEED_EVENT: f64 = 120.0;
/// Reports held per player at most; more means the clock went wrong.
const MAX_HELD: usize = 256;
/// Reports nearer together than this do not update the turn estimate, in
/// milliseconds: their velocities differ by little but noise.
const MIN_TURN_MS: f64 = 40.0;
/// Below this speed a ship's turn is not estimated, in pixels per second:
/// the direction of a slow velocity is mostly noise.
const MIN_TURN_SPEED: f64 = 40.0;
/// The fastest turn believed, in radians per second. Steering turns a
/// velocity by at most a few radians a second; a bounce off a wall turns it
/// by up to half a turn between two reports, which is far more, and resets
/// the estimate.
const MAX_TURN: f64 = 8.0;

/// The perception settings. A [`Senses`] profile gives them all, and each can
/// be set on its own over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Knobs {
    pub perceive_ms: u32,
    pub react_ms: u32,
    pub react_spread_ms: u32,
    pub aware_px: f64,
}

impl Default for Knobs {
    /// The design's `normal` level.
    fn default() -> Self {
        Self {
            perceive_ms: 100,
            react_ms: 300,
            react_spread_ms: 80,
            aware_px: 900.0,
        }
    }
}

impl Knobs {
    /// The [`Senses::Machine`] profile: no delay, no reaction time, and
    /// awareness as far as the zone sends. It still sees only what a client
    /// shows: no cloaked enemy, nor a stealthed one off screen.
    pub fn machine() -> Self {
        Self {
            perceive_ms: 0,
            react_ms: 0,
            react_spread_ms: 0,
            aware_px: f64::INFINITY,
        }
    }
}

/// How a bot senses the arena: like a player (the default), or as fast as
/// what the client is sent allows, for fighting the bot itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Senses {
    /// Perceived delay, reaction time and a limited view, as a player has.
    #[default]
    Human,
    /// No added delay or reaction time, and everything the zone sends, short
    /// of what a client would not show.
    Machine,
}

impl Senses {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "human" => Some(Self::Human),
            "machine" => Some(Self::Machine),
            _ => None,
        }
    }

    /// The profile's settings.
    pub fn knobs(self) -> Knobs {
        match self {
            Self::Human => Knobs::default(),
            Self::Machine => Knobs::machine(),
        }
    }
}

/// Settings given one by one, over a [`Senses`] profile.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Overrides {
    pub perceive_ms: Option<u32>,
    pub react_ms: Option<u32>,
    pub react_spread_ms: Option<u32>,
    pub aware_px: Option<f64>,
}

impl Overrides {
    /// `base` with each setting given here in its place.
    pub fn over(&self, base: Knobs) -> Knobs {
        Knobs {
            perceive_ms: self.perceive_ms.unwrap_or(base.perceive_ms),
            react_ms: self.react_ms.unwrap_or(base.react_ms),
            react_spread_ms: self.react_spread_ms.unwrap_or(base.react_spread_ms),
            aware_px: self.aware_px.unwrap_or(base.aware_px),
        }
    }
}

/// A reaction time: `react` milliseconds, give or take up to `spread`.
fn reaction(rng: &mut Rng, react: u32, spread: u32) -> f64 {
    let jitter = if spread == 0 {
        0
    } else {
        i64::from(rng.below(2 * spread + 1)) - i64::from(spread)
    };
    (i64::from(react) + jitter).max(0) as f64
}

/// One report as the brain may know it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    freq: i16,
    /// Pixels, as reported.
    x: f64,
    y: f64,
    /// Pixels per second.
    vx: f64,
    vy: f64,
    status: u8,
    /// When it was true, in the session's milliseconds: when it arrived
    /// less its age.
    at_ms: f64,
}

impl Seen {
    /// Carried forward to `now_ms` along its velocity, turning at `turn`
    /// radians per second ([`crate::aim::arc`]): where it is and its
    /// velocity.
    fn at(&self, now_ms: f64, turn: f64) -> (f64, f64, f64, f64) {
        let dt = ((now_ms - self.at_ms) / 1000.0).max(0.0);
        let (dx, dy, vx, vy) = crate::aim::arc(self.vx, self.vy, turn, dt);
        (self.x + dx, self.y + dy, vx, vy)
    }

    /// Whether `next` is a change the brain must react to.
    fn is_event(&self, next: &Seen) -> bool {
        let (a, b) = (self.vx.hypot(self.vy), next.vx.hypot(next.vy));
        if (a - b).abs() >= SPEED_EVENT {
            return true;
        }
        if a < SPEED_EVENT || b < SPEED_EVENT {
            return false;
        }
        let turn =
            (self.vx * next.vy - self.vy * next.vx).atan2(self.vx * next.vx + self.vy * next.vy);
        turn.abs().to_degrees() >= TURN_EVENT_DEG
    }
}

/// What the brain knows of one player.
#[derive(Debug, Default)]
struct Track {
    /// Reports not yet perceived: when each may be, and the report.
    held: VecDeque<(f64, Seen)>,
    /// What the brain sees now.
    shown: Option<Seen>,
    /// A perceived event waiting for its reaction time: when it shows, and
    /// the report it shows. Later reports replace the report but not the time.
    pending: Option<(f64, Seen)>,
    /// Dead since the zone said so, until a report after the death is perceived.
    dead_after_ms: Option<f64>,
    /// In view (within awareness and not hidden) since the brain last
    /// looked: when it may be shown, after the reaction time. `None` while out
    /// of view.
    in_view_at: Option<f64>,
    /// How fast its velocity turns, in radians per second (the sign as
    /// [`crate::behave::Other::turn`]), estimated from the reports shown.
    turn: f64,
}

impl Track {
    /// Shows `seen` to the brain, updating the turn estimate.
    fn show(&mut self, seen: Seen) {
        self.turn = match self.shown {
            Some(was) if seen.at_ms - was.at_ms < MIN_TURN_MS => self.turn,
            Some(was)
                if was.vx.hypot(was.vy) >= MIN_TURN_SPEED
                    && seen.vx.hypot(seen.vy) >= MIN_TURN_SPEED =>
            {
                let dt = (seen.at_ms - was.at_ms) / 1000.0;
                let cross = was.vx * seen.vy - was.vy * seen.vx;
                let dot = was.vx * seen.vx + was.vy * seen.vy;
                let angle = cross.atan2(dot);
                let w = angle / dt;
                // More than a quarter turn between two reports is a bounce,
                // a hit or a reversal, however far apart they are.
                if w.abs() > MAX_TURN || angle.abs() > std::f64::consts::FRAC_PI_2 {
                    0.0
                } else {
                    // Half the old estimate, half the new: one jerky report
                    // does not swing the aim.
                    (self.turn + w) / 2.0
                }
            }
            _ => 0.0,
        };
        self.shown = Some(seen);
    }
}

/// The brain's view of the other players.
#[derive(Debug)]
pub struct Perception {
    knobs: Knobs,
    tracks: BTreeMap<i16, Track>,
    rng: Rng,
}

impl Perception {
    pub fn new(knobs: Knobs, seed: u32) -> Self {
        Self {
            knobs,
            tracks: BTreeMap::new(),
            rng: Rng::new(seed),
        }
    }

    pub fn knobs(&self) -> Knobs {
        self.knobs
    }

    /// A report of player `pid` on `freq` arrived at `now_ms`, `age_ms` old.
    /// A report of (-1, -1) is a dead or unspawned ship.
    pub fn report(&mut self, pid: i16, freq: i16, pos: &RemotePosition, age_ms: u32, now_ms: f64) {
        let t = self.tracks.entry(pid).or_default();
        if t.held.len() >= MAX_HELD {
            t.held.pop_front();
        }
        let seen = Seen {
            freq,
            x: f64::from(pos.x),
            y: f64::from(pos.y),
            // The wire's speeds are pixels per 10 seconds.
            vx: f64::from(pos.x_speed) / 10.0,
            vy: f64::from(pos.y_speed) / 10.0,
            status: pos.status,
            at_ms: now_ms - f64::from(age_ms),
        };
        t.held
            .push_back((now_ms + f64::from(self.knobs.perceive_ms), seen));
    }

    /// The zone said `pid` died, at `now_ms`; the brain learns it after the
    /// perceived delay, and sees no ship until a later report.
    pub fn killed(&mut self, pid: i16, now_ms: f64) {
        let t = self.tracks.entry(pid).or_default();
        t.dead_after_ms = Some(now_ms + f64::from(self.knobs.perceive_ms));
    }

    /// The player left, or is a spectator now: forgotten at once, as a
    /// client stops drawing them.
    pub fn forget(&mut self, pid: i16) {
        self.tracks.remove(&pid);
    }

    /// Moves time on to `now_ms`: perceives the reports that are due, and
    /// shows the events whose reaction time is over.
    pub fn advance(&mut self, now_ms: f64) {
        let (react, spread) = (self.knobs.react_ms, self.knobs.react_spread_ms);
        for t in self.tracks.values_mut() {
            while t.held.front().is_some_and(|(due, _)| *due <= now_ms) {
                let (due, seen) = t.held.pop_front().expect("checked");
                if t.dead_after_ms.is_some_and(|d| d <= due) && seen.x >= 0.0 {
                    // A report perceived after the death was perceived: back.
                    t.dead_after_ms = None;
                    t.shown = None;
                    t.pending = None;
                }
                if seen.x < 0.0 || seen.y < 0.0 {
                    t.shown = None;
                    t.pending = None;
                    continue;
                }
                // A ship seen for the first time is shown at once here: coming
                // into view, which [`Perception::others`] times, is its event.
                let event = t.shown.is_some_and(|s| s.is_event(&seen));
                match (&mut t.pending, event) {
                    (Some((_, p)), _) => *p = seen,
                    (None, true) => {
                        t.pending = Some((due + reaction(&mut self.rng, react, spread), seen))
                    }
                    (None, false) => t.show(seen),
                }
            }
            if let Some((at, seen)) = t.pending
                && at <= now_ms
            {
                t.show(seen);
                t.pending = None;
            }
            if t.dead_after_ms.is_some_and(|d| d <= now_ms) {
                t.shown = None;
                t.pending = None;
            }
            if t.shown.is_none() {
                t.in_view_at = None;
            }
        }
    }

    /// The other players the brain sees at `now_ms`, from where the bot is
    /// and on its `freq`, in pid order. A ship that comes into view (within
    /// awareness and not hidden) since the last call shows only after the
    /// reaction time, so the brain asks every tick, as the bot does.
    pub fn others(&mut self, me_x: f64, me_y: f64, freq: i16, now_ms: f64) -> Vec<Other> {
        let (react, spread) = (self.knobs.react_ms, self.knobs.react_spread_ms);
        let aware = self.knobs.aware_px;
        let rng = &mut self.rng;
        self.tracks
            .iter_mut()
            .filter_map(|(&pid, t)| {
                let s = t.shown?;
                let (x, y, vx, vy) = s.at(now_ms, t.turn);
                let d = (x - me_x).hypot(y - me_y);
                let enemy = s.freq != freq;
                let hidden = enemy
                    && (s.status & status::CLOAK != 0
                        || (s.status & status::STEALTH != 0 && d > SCREEN_PX));
                if d > aware || hidden {
                    t.in_view_at = None;
                    return None;
                }
                // Coming into view is an event: the brain acts on the ship
                // only after its reaction time.
                let at = *t
                    .in_view_at
                    .get_or_insert_with(|| now_ms + reaction(rng, react, spread));
                (at <= now_ms).then_some(Other {
                    pid,
                    freq: s.freq,
                    x,
                    y,
                    vx,
                    vy,
                    turn: t.turn,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(x: i16, y: i16, xs: i16, ys: i16) -> RemotePosition {
        RemotePosition {
            x,
            y,
            x_speed: xs,
            y_speed: ys,
            ..Default::default()
        }
    }

    fn knobs(perceive_ms: u32, react_ms: u32) -> Knobs {
        Knobs {
            perceive_ms,
            react_ms,
            react_spread_ms: 0,
            aware_px: 2000.0,
        }
    }

    fn view(p: &mut Perception, now: f64) -> Vec<Other> {
        p.advance(now);
        p.others(8000.0, 8000.0, 0, now)
    }

    #[test]
    fn machine_senses_show_a_report_at_once() {
        let mut p = Perception::new(Senses::Machine.knobs(), 1);
        p.report(3, 1, &pos(8100, 8000, 0, 0), 0, 0.0);
        let v = view(&mut p, 0.0);
        assert_eq!((v.len(), v[0].x, v[0].pid), (1, 8100.0, 3));
    }

    #[test]
    fn a_new_ship_shows_after_the_delay_and_the_reaction_time() {
        let mut p = Perception::new(knobs(100, 300), 1);
        p.report(3, 1, &pos(8100, 8000, 0, 0), 0, 0.0);
        // The brain looks every 10 ms.
        let first = (0..=50)
            .map(|k| f64::from(k) * 10.0)
            .find(|&t| !view(&mut p, t).is_empty());
        assert_eq!(first, Some(400.0), "perceived at 100, reacted to at 400");
    }

    #[test]
    fn a_turning_ship_is_seen_turning_and_carried_along_its_turn() {
        let mut p = Perception::new(knobs(0, 0), 1);
        // Reports every 100 ms of a ship at 200 px/s turning a radian a second.
        let at = |k: u32| {
            let a = f64::from(k) * 0.1;
            let (vx, vy) = (200.0 * a.cos(), 200.0 * a.sin());
            pos(8000, 8000, (vx * 10.0) as i16, (vy * 10.0) as i16)
        };
        let mut last = Vec::new();
        for k in 0..10 {
            p.report(3, 1, &at(k), 0, f64::from(k) * 100.0);
            p.advance(f64::from(k) * 100.0);
            last = p.others(8000.0, 8000.0, 0, f64::from(k) * 100.0);
        }
        let o = last[0];
        assert!((o.turn - 1.0).abs() < 0.1, "{}", o.turn);
        // A bounce (the velocity reversed) is not a turn.
        p.report(3, 1, &pos(8000, 8000, -1500, -1500), 0, 1000.0);
        p.advance(1000.0);
        assert_eq!(p.others(8000.0, 8000.0, 0, 1000.0)[0].turn, 0.0);
    }

    #[test]
    fn a_ship_coming_back_into_view_waits_for_the_reaction_time_again() {
        let mut p = Perception::new(knobs(0, 300), 1);
        let near = |p: &mut Perception, t: f64| {
            p.advance(t);
            p.others(8000.0, 8000.0, 0, t)
        };
        p.report(3, 1, &pos(8100, 8000, 0, 0), 0, 0.0);
        for t in (0..300).step_by(10) {
            assert!(near(&mut p, f64::from(t)).is_empty());
        }
        assert_eq!(near(&mut p, 300.0).len(), 1);
        // It goes out of view (the bot looks from far away), then back.
        p.advance(400.0);
        assert!(p.others(0.0, 0.0, 0, 400.0).is_empty());
        assert!(
            near(&mut p, 410.0).is_empty(),
            "back in view: an event again"
        );
        assert!(near(&mut p, 700.0).is_empty());
        assert_eq!(near(&mut p, 710.0).len(), 1);
    }

    #[test]
    fn a_ship_is_carried_forward_by_its_full_age() {
        let mut p = Perception::new(knobs(100, 0), 1);
        // 200 px/s to the right, reported 50 ms old.
        p.report(3, 1, &pos(8100, 8000, 2000, 0), 50, 1000.0);
        let v = view(&mut p, 1100.0);
        assert!(
            (v[0].x - 8130.0).abs() < 1e-9,
            "150 ms at 200 px/s: {}",
            v[0].x
        );
        assert_eq!((v[0].vx, v[0].vy), (200.0, 0.0));
    }

    #[test]
    fn small_corrections_show_after_the_delay_only() {
        let mut p = Perception::new(knobs(100, 300), 1);
        p.report(3, 1, &pos(8100, 8000, 2000, 0), 0, 0.0);
        for k in 0..=40 {
            view(&mut p, f64::from(k) * 10.0);
        }
        p.report(3, 1, &pos(8190, 8000, 2100, 0), 0, 450.0);
        let v = view(&mut p, 550.0);
        assert_eq!(v[0].vx, 210.0, "no reaction time for a small change");
    }

    #[test]
    fn a_change_of_course_shows_after_the_reaction_time() {
        let mut p = Perception::new(knobs(100, 300), 1);
        p.report(3, 1, &pos(8100, 8000, 2000, 0), 0, 0.0);
        for k in 0..=40 {
            view(&mut p, f64::from(k) * 10.0);
        }
        // Reverses at 500 ms.
        p.report(3, 1, &pos(8200, 8000, -2000, 0), 0, 500.0);
        let v = view(&mut p, 800.0);
        assert_eq!(v[0].vx, 200.0, "still flying the old course");
        assert!(
            (v[0].x - 8260.0).abs() < 1e-9,
            "carried along the old course: {}",
            v[0].x
        );
        let v = view(&mut p, 900.0);
        assert_eq!(v[0].vx, -200.0);
    }

    #[test]
    fn the_reaction_time_varies_by_its_spread_and_the_seed() {
        let times = |seed| {
            let mut p = Perception::new(
                Knobs {
                    perceive_ms: 0,
                    react_ms: 300,
                    react_spread_ms: 80,
                    aware_px: 2000.0,
                },
                seed,
            );
            p.report(3, 1, &pos(8100, 8000, 0, 0), 0, 0.0);
            (0..=400).find(|&t| !view(&mut p, f64::from(t)).is_empty())
        };
        let a = times(1).expect("shown");
        assert!((220..=380).contains(&a), "{a}");
        assert_eq!(times(1), Some(a), "the same seed, the same time");
        let all: std::collections::BTreeSet<_> = (1..20).filter_map(times).collect();
        assert!(all.len() > 3, "a spread of times: {all:?}");
    }

    #[test]
    fn machine_senses_see_far_but_no_more_than_a_client_shows() {
        let mut p = Perception::new(Senses::Machine.knobs(), 1);
        p.report(1, 1, &pos(8000, 12000, 0, 0), 0, 0.0); // 4000 px away
        let mut cloaked = pos(8100, 8000, 0, 0);
        cloaked.status = status::CLOAK;
        p.report(2, 1, &cloaked, 0, 0.0);
        let mut stealth_far = pos(8800, 8000, 0, 0);
        stealth_far.status = status::STEALTH;
        p.report(3, 1, &stealth_far, 0, 0.0);
        let pids: Vec<i16> = view(&mut p, 0.0).iter().map(|o| o.pid).collect();
        assert_eq!(pids, vec![1]);
    }

    #[test]
    fn each_setting_goes_over_the_profile_on_its_own() {
        let o = Overrides {
            react_ms: Some(0),
            ..Default::default()
        };
        assert_eq!(
            o.over(Senses::Human.knobs()),
            Knobs {
                react_ms: 0,
                ..Knobs::default()
            }
        );
        let o = Overrides {
            aware_px: Some(900.0),
            ..Default::default()
        };
        assert_eq!(o.over(Senses::Machine.knobs()).aware_px, 900.0);
        assert_eq!(o.over(Senses::Machine.knobs()).perceive_ms, 0);
        assert_eq!(Senses::parse("machine"), Some(Senses::Machine));
        assert_eq!(Senses::parse("robot"), None);
    }

    #[test]
    fn far_cloaked_and_stealthed_enemies_are_not_seen() {
        let mut p = Perception::new(
            Knobs {
                aware_px: 1200.0,
                ..knobs(0, 0)
            },
            1,
        );
        p.report(1, 1, &pos(8000, 9500, 0, 0), 0, 0.0); // 1500 px: beyond awareness
        let mut cloaked = pos(8100, 8000, 0, 0);
        cloaked.status = status::CLOAK;
        p.report(2, 1, &cloaked, 0, 0.0);
        let mut stealth_far = pos(8800, 8000, 0, 0);
        stealth_far.status = status::STEALTH;
        p.report(3, 1, &stealth_far, 0, 0.0); // off screen: only a radar would show it
        let mut stealth_near = pos(8300, 8000, 0, 0);
        stealth_near.status = status::STEALTH;
        p.report(4, 1, &stealth_near, 0, 0.0);
        p.report(5, 0, &cloaked, 0, 0.0); // a cloaked teammate
        let pids: Vec<i16> = view(&mut p, 0.0).iter().map(|o| o.pid).collect();
        assert_eq!(pids, vec![4, 5]);
    }

    #[test]
    fn a_death_hides_the_ship_until_it_is_back() {
        let mut p = Perception::new(knobs(100, 0), 1);
        p.report(3, 1, &pos(8100, 8000, 0, 0), 0, 0.0);
        assert_eq!(view(&mut p, 100.0).len(), 1);
        p.killed(3, 200.0);
        assert_eq!(
            view(&mut p, 250.0).len(),
            1,
            "the death is not perceived yet"
        );
        assert!(view(&mut p, 300.0).is_empty());
        p.report(3, 1, &pos(9000, 8000, 0, 0), 0, 1000.0);
        assert_eq!(view(&mut p, 1100.0)[0].x, 9000.0);
        p.forget(3);
        assert!(view(&mut p, 1200.0).is_empty());
    }

    /// The brain needs nothing but its own ship and this view: the same
    /// recorded reports give the same keys every time.
    #[test]
    fn a_brain_runs_from_a_recorded_stream_alone() {
        use crate::behave::{Behaviour, Brain, Me};
        let me = Me {
            x: 8000.0,
            y: 8000.0,
            vx: 0.0,
            vy: 0.0,
            heading: 0.0,
            freq: 0,
            energy: 1000.0,
            max_energy: 1000.0,
        };
        // An enemy to the right, reported at 0 and 500 ms.
        let stream = [(0, pos(8400, 8000, 0, 0)), (500, pos(8400, 8000, 0, 0))];
        let run = || {
            let mut p = Perception::new(Knobs::default(), 9);
            let mut brain = Brain::new(Behaviour::Chase, None).expect("brain");
            let mut keys = Vec::new();
            for t in (0..1000).step_by(10) {
                for (at, r) in &stream {
                    if *at == t {
                        p.report(3, 1, r, 0, f64::from(t));
                    }
                }
                p.advance(f64::from(t));
                keys.push(brain.input(&me, &p.others(me.x, me.y, 0, f64::from(t))));
            }
            keys
        };
        let keys = run();
        assert_eq!(keys, run());
        assert!(
            keys[..32].iter().all(Option::is_none),
            "nothing to chase before the delay and the reaction time: it roams"
        );
        assert!(keys.last().copied().flatten().is_some_and(|k| k.right));
    }
}
