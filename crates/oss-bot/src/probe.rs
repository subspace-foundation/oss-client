//! Measuring mode for the latency audit (`docs/latency-audit.md`): scripted
//! manoeuvres, gunfire on a schedule, and a trace of every position sent and
//! received, stamped with the wall clock so that traces from several
//! processes (other bots, the UDP proxy) line up.
//!
//! The trace is CSV, one event per line, the kind first:
//!
//! ```text
//! me,<pid>                         this bot's player id, on entering
//! self,<us>,<tick>,<x>,<y>,<xs>,<ys>,<rot>,<input>,<phase>
//!                                  the ship after each simulation tick
//! in,<us>,<input>                  the controls changed (before that tick)
//! warp,<us>                        the ship was put back at its start
//! tx,<us>,<x>,<y>,<xs>,<ys>,<rot>,<time>,<weapon>
//!                                  a position packet sent
//! rx,<us>,<pid>,<x>,<y>,<xs>,<ys>,<rot>,<stamp>,<weapon>,<now>,<uplink>
//!                                  a position update decoded (every one,
//!                                  see `Session::trace_positions`)
//! death,<us>,<killer>              this bot reported its own death
//! kill,<us>,<killer>,<killed>      the zone announced a kill
//! ```
//!
//! `us` is microseconds since the Unix epoch; pixels and pixels/10 s as on
//! the wire; `time`, `stamp` and `now` are server ticks (`now`: the
//! session's server clock when the update was handled). `input` is a bit
//! set: 1 forward, 2 backward, 4 left, 8 right, 16 gun. `weapon` is the
//! weapon type, 0 for none. `phase` is the [`Manoeuvre::Cycle`] phase.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use oss_sim::ShipInput;

/// Ticks per phase of [`Manoeuvre::Cycle`].
pub const PHASE_TICKS: u32 = 300;

/// How a measuring bot flies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manoeuvre {
    /// Held still.
    Stationary,
    /// Coasting in a straight line, no controls held.
    Straight,
    /// Thrusting and turning right: a circle.
    Turning,
    /// Thrusting forward, then back, then forward, in a line.
    Thrusting,
    /// Thrusting while turning left and right in turn (SubSpace ships cannot
    /// strafe; this is the side-to-side weave players use instead).
    Weave,
    /// Each of the above in turn, [`PHASE_TICKS`] each.
    Cycle,
}

impl Manoeuvre {
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "stationary" => Self::Stationary,
            "straight" => Self::Straight,
            "turning" => Self::Turning,
            "thrusting" => Self::Thrusting,
            "weave" => Self::Weave,
            "cycle" => Self::Cycle,
            _ => return None,
        })
    }

    /// The manoeuvre flown at `tick` (for [`Manoeuvre::Cycle`], the phase).
    pub fn at(self, tick: u32) -> Self {
        if self != Self::Cycle {
            return self;
        }
        const ORDER: [Manoeuvre; 5] = [
            Manoeuvre::Stationary,
            Manoeuvre::Straight,
            Manoeuvre::Turning,
            Manoeuvre::Thrusting,
            Manoeuvre::Weave,
        ];
        ORDER[(tick / PHASE_TICKS) as usize % ORDER.len()]
    }

    /// The phase number written to the trace: 0 stationary, 1 straight,
    /// 2 turning, 3 thrusting, 4 weave.
    pub fn number(self) -> u8 {
        match self {
            Self::Stationary | Self::Cycle => 0,
            Self::Straight => 1,
            Self::Turning => 2,
            Self::Thrusting => 3,
            Self::Weave => 4,
        }
    }

    /// The controls at `tick`, `t` ticks into the current phase.
    pub fn input(self, tick: u32, fire_every: u32) -> ShipInput {
        let t = tick % PHASE_TICKS;
        let gun = fire_every > 0 && tick.is_multiple_of(fire_every);
        let mut i = ShipInput {
            gun,
            ..Default::default()
        };
        match self.at(tick) {
            Self::Stationary | Self::Straight | Self::Cycle => {}
            Self::Turning => {
                i.forward = true;
                i.right = true;
            }
            Self::Thrusting => match t {
                0..75 => i.forward = true,
                75..225 => i.backward = true,
                _ => i.forward = true,
            },
            Self::Weave => {
                i.forward = true;
                if (t / 40).is_multiple_of(2) {
                    i.left = true;
                } else {
                    i.right = true;
                }
            }
        }
        i
    }
}

/// The trace's bit set for `i`.
pub fn input_bits(i: &ShipInput) -> u8 {
    u8::from(i.forward)
        | u8::from(i.backward) << 1
        | u8::from(i.left) << 2
        | u8::from(i.right) << 3
        | u8::from(i.gun) << 4
}

/// Microseconds since the Unix epoch.
pub fn wall_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64)
}

/// The trace file.
pub struct Trace {
    out: BufWriter<File>,
}

impl Trace {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        Ok(Self {
            out: BufWriter::new(File::create(path)?),
        })
    }

    /// Writes one line. A failed write is reported once by the caller's
    /// final [`Trace::finish`]; measuring goes on.
    pub fn line(&mut self, args: std::fmt::Arguments) {
        let _ = self.out.write_fmt(args);
        let _ = self.out.write_all(b"\n");
    }

    pub fn finish(mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cycle_flies_each_manoeuvre_in_turn() {
        let m = Manoeuvre::Cycle;
        let phases: Vec<u8> = (0..6).map(|k| m.at(k * PHASE_TICKS).number()).collect();
        assert_eq!(phases, [0, 1, 2, 3, 4, 0]);
        assert_eq!(input_bits(&m.input(0, 0)), 0);
        assert_eq!(input_bits(&m.input(2 * PHASE_TICKS, 0)), 1 | 8);
        assert_eq!(input_bits(&m.input(3 * PHASE_TICKS + 100, 0)), 2);
        assert_eq!(input_bits(&m.input(4 * PHASE_TICKS + 40, 0)), 1 | 8);
    }

    #[test]
    fn the_gun_fires_on_its_schedule() {
        let fired: Vec<u32> = (0..100)
            .filter(|&t| Manoeuvre::Stationary.input(t, 25).gun)
            .collect();
        assert_eq!(fired, [0, 25, 50, 75]);
        assert!((0..100).all(|t| !Manoeuvre::Turning.input(t, 0).gun));
        assert_eq!(Manoeuvre::parse("weave"), Some(Manoeuvre::Weave));
        assert_eq!(Manoeuvre::parse("strafe"), None);
    }
}
