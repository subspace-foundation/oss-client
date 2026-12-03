//! The net graph: the third press of the frame-rate key (F12).
//!
//! It shows what the connection is doing, once a second: ping and the jitter
//! of other players' positions, how many reliable packets had to be sent again,
//! traffic in and out, and the packets carrying positions split by how the
//! zone encoded them (one position per packet, batched, or `POS_EXT`), so a
//! change of encoding is visible in play. They are packets, not positions: a
//! batched packet or a `POS_EXT` frame carries many, which is the point of it. Under the figures, the last minute as bars.
//!
//! It also shows your own position updates: how many a second you sent, every
//! how many ticks, and whether that is the zone's rate or the faster one a zone
//! grants with `position_rate`. When the zone granted a larger
//! `max_datagram`, the traffic line says how large datagrams may be.
//!
//! The figures come from the transport's counters ([`Stats`]), the
//! session's game-level ones ([`NetCounters`]) and the jitter buffer's
//! ([`PlayoutStats`]); this module only turns two readings of each into rates.

use std::collections::VecDeque;

use oss_net::Stats;
use oss_session::netstats::{Encoding, NetCounters};

use super::playout::PlayoutStats;

/// How often a reading becomes a sample.
pub const SAMPLE_MS: u64 = 1_000;

/// Samples kept for the bars: the last minute.
pub const HISTORY: usize = 60;

/// One second of the connection, as rates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// The round trip from clock sync, once one has been measured.
    pub ping_ms: Option<u64>,
    /// Interarrival jitter of other players' positions.
    pub jitter_ms: f32,
    /// How long the jitter buffer holds their positions back (see
    /// [`super::playout`]), at the end of the second.
    pub buffer_ms: u32,
    /// The share of their positions that came later than the buffer allowed
    /// for, so were shown at once; `None` when none were shown.
    pub late_pct: Option<f32>,
    /// Reliable packets sent again, as a share of the reliable packets sent:
    /// a packet or its acknowledgement was lost. `None` when none were sent.
    /// It is the only loss the client can see by itself; unreliable packets
    /// that never arrive leave no trace.
    pub loss_pct: Option<f32>,
    /// Datagrams and bytes on the wire, per second.
    pub datagrams_in: f32,
    pub bytes_in: f32,
    pub datagrams_out: f32,
    pub bytes_out: f32,
    /// Game packets carrying positions, per second, by [`Encoding::index`].
    pub positions: [f32; 3],
    /// Their bytes per second, before the transport's framing.
    pub position_bytes: [f32; 3],
    /// Every other game packet received, per second.
    pub other_in: f32,
    /// Game packets sent, per second.
    pub game_out: f32,
    /// Your own position packets sent, per second.
    pub positions_out: f32,
    /// Ticks between your regular position updates, at the end of the second.
    pub send_interval: u32,
    /// Whether the zone granted the faster `position_rate`.
    pub fast_rate: bool,
    /// The `max_datagram` the zone granted, if it did.
    pub max_datagram: Option<u16>,
}

/// Readings taken at one moment.
#[derive(Debug, Clone, Copy)]
struct Reading {
    at_ms: u64,
    net: NetCounters,
    stats: Stats,
    playout: PlayoutStats,
}

/// Collects readings and keeps the last minute of samples.
#[derive(Debug, Default)]
pub struct NetGraph {
    last: Option<Reading>,
    history: VecDeque<Sample>,
    /// The jitter buffer's counters, as last given to [`NetGraph::playout`].
    playout: PlayoutStats,
}

impl NetGraph {
    /// Gives the jitter buffer's counters, for the next reading.
    pub fn playout(&mut self, stats: PlayoutStats) {
        self.playout = stats;
    }

    /// Takes a reading. Every [`SAMPLE_MS`] the change since the previous
    /// sample becomes a new one. Call it every frame while online; it does
    /// nothing in between.
    pub fn sample(&mut self, now_ms: u64, ping_ms: Option<u64>, net: NetCounters, stats: Stats) {
        let now = Reading {
            at_ms: now_ms,
            net,
            stats,
            playout: self.playout,
        };
        let Some(was) = self.last else {
            self.last = Some(now);
            return;
        };
        if now_ms < was.at_ms {
            // a new connection or replay restarted the clock
            self.reset();
            self.last = Some(now);
            return;
        }
        let elapsed = now_ms - was.at_ms;
        if elapsed < SAMPLE_MS {
            return;
        }
        let secs = elapsed as f32 / 1000.0;
        let rate = |a: u64, b: u64| b.saturating_sub(a) as f32 / secs;
        let reliable = net.reliable_out.saturating_sub(was.net.reliable_out);
        let resent = stats.retransmits.saturating_sub(was.stats.retransmits);
        let mut positions = [0.0; 3];
        let mut position_bytes = [0.0; 3];
        for e in Encoding::ALL {
            let (a, b) = (was.net.positions_in[e.index()], net.positions_in[e.index()]);
            positions[e.index()] = rate(a.packets, b.packets);
            position_bytes[e.index()] = rate(a.bytes, b.bytes);
        }
        let played = now.playout.played.saturating_sub(was.playout.played);
        let late = now.playout.late.saturating_sub(was.playout.late);
        let s = Sample {
            ping_ms,
            jitter_ms: net.jitter_ms,
            buffer_ms: now.playout.margin_ms,
            late_pct: (played > 0).then(|| (100.0 * late as f32 / played as f32).min(100.0)),
            loss_pct: (reliable > 0).then(|| (100.0 * resent as f32 / reliable as f32).min(100.0)),
            datagrams_in: rate(was.stats.datagrams_received, stats.datagrams_received),
            bytes_in: rate(was.stats.bytes_received, stats.bytes_received),
            datagrams_out: rate(was.stats.datagrams_sent, stats.datagrams_sent),
            bytes_out: rate(was.stats.bytes_sent, stats.bytes_sent),
            positions,
            position_bytes,
            other_in: rate(was.net.other_in.packets, net.other_in.packets),
            game_out: rate(was.net.game_out.packets, net.game_out.packets),
            positions_out: rate(was.net.positions_out.packets, net.positions_out.packets),
            send_interval: net.position_interval,
            fast_rate: net.position_rate,
            max_datagram: net.max_datagram,
        };
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(s);
        self.last = Some(now);
    }

    /// Forgets everything, for a new connection.
    pub fn reset(&mut self) {
        self.last = None;
        self.history.clear();
    }

    /// The newest sample.
    pub fn latest(&self) -> Option<&Sample> {
        self.history.back()
    }

    /// The samples kept, oldest first.
    pub fn history(&self) -> impl ExactSizeIterator<Item = &Sample> {
        self.history.iter()
    }

    /// The text lines of the graph, or one saying it is still measuring.
    pub fn lines(&self) -> Vec<String> {
        let Some(s) = self.latest() else {
            return vec!["net: measuring...".to_string()];
        };
        let ping = s
            .ping_ms
            .map_or_else(|| "-".to_string(), |p| format!("{p} ms"));
        let loss = s
            .loss_pct
            .map_or_else(|| "-".to_string(), |l| format!("{l:.1}%"));
        let buffer = match s.late_pct {
            Some(l) if l > 0.0 => format!("{} ms ({l:.0}% late)", s.buffer_ms),
            _ => format!("{} ms", s.buffer_ms),
        };
        let kb = |b: f32| b / 1024.0;
        let mut enc = String::from("position pkts/s");
        for e in Encoding::ALL {
            enc += &format!(
                "  {} {:.0} ({:.1} kB/s)",
                e.label(),
                s.positions[e.index()],
                kb(s.position_bytes[e.index()])
            );
        }
        vec![
            format!(
                "ping {ping}  jitter {:.0} ms  buffer {buffer}  loss {loss}",
                s.jitter_ms
            ),
            format!(
                "in {:.0} pkt/s {:.1} kB/s  out {:.0} pkt/s {:.1} kB/s{}",
                s.datagrams_in,
                kb(s.bytes_in),
                s.datagrams_out,
                kb(s.bytes_out),
                s.max_datagram
                    .map_or_else(String::new, |n| format!("  up to {n} B")),
            ),
            enc,
            format!(
                "sent positions {:.0}/s  every {} ticks ({})",
                s.positions_out,
                s.send_interval,
                if s.fast_rate {
                    "fast rate"
                } else {
                    "zone rate"
                }
            ),
        ]
    }
}

/// The bars under the figures, as rectangles to fill: `(x, y, w, h, color)`
/// relative to the graph's top-left corner, for a graph `HISTORY` pixels wide
/// (one column a sample, newest on the right) and `2 * height + 2` tall. The
/// top strip is ping, with jitter stacked on it in a second colour; the bottom
/// strip is packets carrying positions per second, stacked by encoding. Each strip is
/// scaled to its own largest value over the minute.
pub fn bars(graph: &NetGraph, height: f32) -> Vec<(f32, f32, f32, f32, [f32; 4])> {
    let mut out = Vec::new();
    let n = graph.history.len();
    let max_ping = graph
        .history()
        .map(|s| s.ping_ms.unwrap_or(0) as f32 + s.jitter_ms)
        .fold(100.0, f32::max);
    let max_pos = graph
        .history()
        .map(|s| s.positions.iter().sum::<f32>())
        .fold(1.0, f32::max);
    let x0 = (HISTORY - n) as f32;
    let bottom_top = height + 2.0;
    for (i, s) in graph.history().enumerate() {
        let x = x0 + i as f32;
        // ping, then jitter on top of it
        let mut y = height;
        for (v, color) in [(s.ping_ms.unwrap_or(0) as f32, PING), (s.jitter_ms, JITTER)] {
            let h = (v / max_ping * height).round();
            if h > 0.0 {
                y -= h;
                out.push((x, y, 1.0, h, color));
            }
        }
        let mut y = bottom_top + height;
        for e in Encoding::ALL {
            let h = (s.positions[e.index()] / max_pos * height).round();
            if h > 0.0 {
                y -= h;
                out.push((x, y, 1.0, h, ENCODING[e.index()]));
            }
        }
    }
    out
}

/// Bar colours.
pub const PING: [f32; 4] = [0.35, 0.6, 1.0, 1.0];
pub const JITTER: [f32; 4] = [1.0, 0.35, 0.35, 1.0];
/// By [`Encoding::index`]: original grey, batched yellow, `POS_EXT` green.
pub const ENCODING: [[f32; 4]; 3] = [
    [0.7, 0.7, 0.7, 1.0],
    [1.0, 0.85, 0.2, 1.0],
    [0.3, 0.9, 0.4, 1.0],
];

#[cfg(test)]
mod tests {
    use super::*;
    use oss_session::netstats::Traffic;

    fn counters(orig: u64, batched: u64, posext: u64, reliable: u64, jitter: f32) -> NetCounters {
        NetCounters {
            positions_in: [
                Traffic {
                    packets: orig,
                    bytes: orig * 22,
                },
                Traffic {
                    packets: batched,
                    bytes: batched * 30,
                },
                Traffic {
                    packets: posext,
                    bytes: posext * 300,
                },
            ],
            reliable_out: reliable,
            jitter_ms: jitter,
            ..NetCounters::default()
        }
    }

    fn stats(dg_in: u64, dg_out: u64, resent: u64) -> Stats {
        Stats {
            datagrams_received: dg_in,
            bytes_received: dg_in * 100,
            datagrams_sent: dg_out,
            bytes_sent: dg_out * 40,
            retransmits: resent,
            ..Stats::default()
        }
    }

    #[test]
    fn a_second_of_readings_becomes_one_sample() {
        let mut g = NetGraph::default();
        g.sample(1_000, Some(40), counters(0, 0, 0, 0, 0.0), stats(0, 0, 0));
        g.sample(1_500, Some(40), counters(5, 0, 0, 0, 0.0), stats(5, 5, 0));
        assert!(g.latest().is_none(), "half a second is not a sample");
        g.sample(
            2_000,
            Some(50),
            counters(100, 20, 10, 200, 7.5),
            stats(130, 40, 3),
        );
        let s = *g.latest().expect("a sample");
        assert_eq!(s.ping_ms, Some(50));
        assert_eq!(s.jitter_ms, 7.5);
        assert_eq!(s.positions, [100.0, 20.0, 10.0]);
        assert_eq!(s.position_bytes, [2200.0, 600.0, 3000.0]);
        assert_eq!((s.datagrams_in, s.bytes_in), (130.0, 13_000.0));
        assert_eq!((s.datagrams_out, s.bytes_out), (40.0, 1_600.0));
        assert_eq!(s.loss_pct, Some(1.5));
        let lines = g.lines();
        assert_eq!(lines[0], "ping 50 ms  jitter 8 ms  buffer 0 ms  loss 1.5%");
        assert_eq!(lines[1], "in 130 pkt/s 12.7 kB/s  out 40 pkt/s 1.6 kB/s");
        assert_eq!(
            lines[2],
            "position pkts/s  original 100 (2.1 kB/s)  batched 20 (0.6 kB/s)  POS_EXT 10 (2.9 kB/s)"
        );
        assert_eq!(lines[3], "sent positions 0/s  every 0 ticks (zone rate)");
    }

    /// A granted `max_datagram` shows on the traffic line.
    #[test]
    fn shows_a_granted_max_datagram() {
        let mut g = NetGraph::default();
        let net = |n| NetCounters {
            max_datagram: n,
            ..NetCounters::default()
        };
        g.sample(0, None, net(None), stats(0, 0, 0));
        g.sample(1_000, None, net(None), stats(0, 0, 0));
        assert!(!g.lines()[1].contains("up to"));
        g.sample(2_000, None, net(Some(1200)), stats(0, 0, 0));
        assert!(g.lines()[1].ends_with("  up to 1200 B"), "{}", g.lines()[1]);
    }

    /// Your own updates: their rate, their interval, and whether the zone
    /// granted the faster `position_rate`.
    #[test]
    fn shows_your_send_rate_and_whether_it_is_the_fast_one() {
        let mut g = NetGraph::default();
        let mine = |sent: u64, interval: u32, fast: bool| NetCounters {
            positions_out: Traffic {
                packets: sent,
                bytes: sent * 22,
            },
            position_interval: interval,
            position_rate: fast,
            ..NetCounters::default()
        };
        g.sample(0, None, mine(0, 10, false), stats(0, 0, 0));
        g.sample(1_000, None, mine(10, 10, false), stats(0, 0, 0));
        assert_eq!(
            g.lines()[3],
            "sent positions 10/s  every 10 ticks (zone rate)"
        );
        g.sample(2_000, None, mine(30, 5, true), stats(0, 0, 0));
        let s = *g.latest().unwrap();
        assert_eq!(
            (s.positions_out, s.send_interval, s.fast_rate),
            (20.0, 5, true)
        );
        assert_eq!(
            g.lines()[3],
            "sent positions 20/s  every 5 ticks (fast rate)"
        );
    }

    #[test]
    fn no_reliable_traffic_means_no_loss_figure() {
        let mut g = NetGraph::default();
        g.sample(0, None, counters(0, 0, 0, 0, 0.0), stats(0, 0, 0));
        g.sample(1_000, None, counters(0, 0, 0, 0, 0.0), stats(0, 0, 0));
        assert_eq!(g.latest().map(|s| s.loss_pct), Some(None));
        assert_eq!(g.lines()[0], "ping -  jitter 0 ms  buffer 0 ms  loss -");
        assert_eq!(NetGraph::default().lines(), ["net: measuring..."]);
    }

    #[test]
    fn keeps_a_minute_and_restarts_with_the_clock() {
        let mut g = NetGraph::default();
        for i in 0..=100u64 {
            g.sample(i * 1_000, None, counters(i, 0, 0, 0, 0.0), stats(0, 0, 0));
        }
        assert_eq!(g.history().len(), HISTORY);
        g.sample(10, None, NetCounters::default(), Stats::default());
        assert_eq!(g.history().len(), 0);
    }

    /// Induced jitter shows in the bars: a second with jitter stacks a jitter
    /// bar on the ping bar, one without has none.
    #[test]
    fn bars_show_ping_jitter_and_encodings() {
        let mut g = NetGraph::default();
        g.sample(0, Some(50), counters(0, 0, 0, 0, 0.0), stats(0, 0, 0));
        g.sample(1_000, Some(50), counters(100, 0, 0, 0, 0.0), stats(0, 0, 0));
        g.sample(
            2_000,
            Some(50),
            counters(100, 0, 100, 0, 50.0),
            stats(0, 0, 0),
        );
        let b = bars(&g, 20.0);
        let at = |x: f32| b.iter().filter(|r| r.0 == x).collect::<Vec<_>>();
        let first = at(HISTORY as f32 - 2.0);
        let second = at(HISTORY as f32 - 1.0);
        assert!(first.iter().all(|r| r.4 != JITTER));
        assert!(second.iter().any(|r| r.4 == JITTER));
        // the 50 ms ping is half of the 100 ms scale floor in the first column
        assert!(first.iter().any(|r| r.4 == PING && r.3 == 10.0));
        // positions: all original first, all POS_EXT next, both full height
        assert!(first.iter().any(|r| r.4 == ENCODING[0] && r.3 == 20.0));
        assert!(second.iter().any(|r| r.4 == ENCODING[2] && r.3 == 20.0));
    }

    /// The jitter buffer shows on the first line: how long it holds positions
    /// back, and the share that came too late for it over the second.
    #[test]
    fn the_buffer_and_late_share_show() {
        let mut g = NetGraph::default();
        g.playout(PlayoutStats {
            margin_ms: 0,
            played: 0,
            late: 0,
        });
        g.sample(0, Some(50), counters(0, 0, 0, 0, 0.0), stats(0, 0, 0));
        g.playout(PlayoutStats {
            margin_ms: 60,
            played: 200,
            late: 10,
        });
        g.sample(1_000, Some(50), counters(0, 0, 0, 0, 30.0), stats(0, 0, 0));
        let s = *g.latest().expect("a sample");
        assert_eq!((s.buffer_ms, s.late_pct), (60, Some(5.0)));
        assert_eq!(
            g.lines()[0],
            "ping 50 ms  jitter 30 ms  buffer 60 ms (5% late)  loss -"
        );
    }
}
