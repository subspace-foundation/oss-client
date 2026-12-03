//! Counters behind the client's net graph: game traffic split by how positions
//! were encoded, and the jitter of remote positions.
//!
//! The transport's own counters (datagrams, bytes on the wire, resends) are in
//! [`oss_net::Stats`]; these are the game-level ones it cannot see.

use std::collections::BTreeMap;

/// How a position reached this client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// One position per packet: S2C `0x28` and the weapon packet `0x05`.
    Original,
    /// Batched positions, S2C `0x39`/`0x3A`.
    Batched,
    /// Extended positions: an extension frame (`0x40`) carrying `POS_EXT`.
    PosExt,
}

impl Encoding {
    /// Every encoding, in the order [`NetCounters::positions_in`] keeps them.
    pub const ALL: [Encoding; 3] = [Encoding::Original, Encoding::Batched, Encoding::PosExt];

    /// The encoding of a game packet that carries positions, or `None` for any
    /// other packet. Looks only at the type byte, and for an extension frame at
    /// its message byte, so it costs nothing and needs no decoding.
    pub fn of(packet: &[u8]) -> Option<Encoding> {
        use oss_proto::s2c::kind;
        match *packet.first()? {
            kind::POSITION | kind::WEAPON => Some(Encoding::Original),
            kind::BATCHED_SMALL_POSITION | kind::BATCHED_LARGE_POSITION => Some(Encoding::Batched),
            // The extension frame's message byte is at offset 2; `POS_EXT` is
            // message 0x13 in the extension packet spec.
            oss_proto::ext::TYPE if packet.get(2) == Some(&POS_EXT) => Some(Encoding::PosExt),
            _ => None,
        }
    }

    /// Where this encoding sits in [`NetCounters::positions_in`].
    pub fn index(self) -> usize {
        self as usize
    }

    /// A short name for the graph.
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Original => "original",
            Encoding::Batched => "batched",
            Encoding::PosExt => "POS_EXT",
        }
    }
}

/// The `POS_EXT` message id within an extension frame.
const POS_EXT: u8 = 0x13;

/// A packet count and its bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Traffic {
    pub packets: u64,
    pub bytes: u64,
}

impl Traffic {
    pub(crate) fn add(&mut self, len: usize) {
        self.packets += 1;
        self.bytes += len as u64;
    }
}

/// Running totals since the session started. Take two and subtract for a rate.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NetCounters {
    /// Game packets received that carry positions, by [`Encoding::index`].
    /// Bytes are the game packets' own, before the transport's framing.
    pub positions_in: [Traffic; 3],
    /// Every other game packet received.
    pub other_in: Traffic,
    /// Game packets sent.
    pub game_out: Traffic,
    /// Of those, the ones sent reliably.
    pub reliable_out: u64,
    /// Interarrival jitter of remote positions, in ms (see [`JitterMeter`]).
    pub jitter_ms: f32,
    /// Your own position packets sent (also counted in `game_out`).
    pub positions_out: Traffic,
    /// Ticks between your regular position updates, at the time of reading
    /// ([`crate::Session::position_interval`]).
    pub position_interval: u32,
    /// Whether the zone granted `position_rate`, at the time of reading.
    pub position_rate: bool,
    /// The `max_datagram` the zone granted, at the time of reading
    /// ([`crate::Session::max_datagram`]).
    pub max_datagram: Option<u16>,
}

impl NetCounters {
    /// Counts one received game packet.
    pub(crate) fn packet_in(&mut self, packet: &[u8]) {
        match Encoding::of(packet) {
            Some(e) => self.positions_in[e.index()].add(packet.len()),
            None => self.other_in.add(packet.len()),
        }
    }

    /// Counts one sent game packet.
    pub(crate) fn packet_out(&mut self, len: usize, reliable: bool) {
        self.game_out.add(len);
        if reliable {
            self.reliable_out += 1;
        }
    }
}

/// Interarrival jitter of remote positions, as RFC 3550 defines it for RTP:
/// for two updates from the same player, how much later (or earlier) the
/// second arrived than its timestamp says it should, smoothed over 16 updates.
///
/// Measured per player, because each player's updates carry that player's own
/// send times: two different players' updates differ by their pings, which is
/// not jitter. Positions are stamped in server ticks (10 ms), so a single
/// difference is coarse; the smoothing is what makes the figure useful.
#[derive(Debug, Clone, Default)]
pub struct JitterMeter {
    /// Per player: local arrival (ms) and server time (ticks) of the last update.
    last: BTreeMap<i16, (u64, u32)>,
    jitter: f64,
}

/// Two updates further apart than this are not compared: the player was away,
/// dead or out of range, and the gap says nothing about the network.
const MAX_GAP_MS: u64 = 2_000;

impl JitterMeter {
    /// Records that a position from `pid` stamped `server_ticks` arrived at
    /// local time `now_ms`.
    pub fn arrival(&mut self, pid: i16, now_ms: u64, server_ticks: u32) {
        if let Some(&(was_ms, was_ticks)) = self.last.get(&pid) {
            let sent = server_ticks.wrapping_sub(was_ticks) as i32;
            if sent < 0 {
                // older than the last one: out of order, and dropped by the caller
                return;
            }
            let arrived = now_ms.saturating_sub(was_ms);
            if arrived == 0 {
                // a second record for the player in the same delivery (one
                // batch or frame, or a position and a weapon clustered): it
                // says nothing about the network, and comparing it would
                // count its send-time difference as jitter
                return;
            }
            if arrived <= MAX_GAP_MS {
                let d = (arrived as f64 - f64::from(sent) * 10.0).abs();
                self.jitter += (d - self.jitter) / 16.0;
            }
        }
        self.last.insert(pid, (now_ms, server_ticks));
    }

    /// Forgets a player who left.
    pub fn forget(&mut self, pid: i16) {
        self.last.remove(&pid);
    }

    /// Forgets every player, for a new arena.
    pub fn clear(&mut self) {
        self.last.clear();
    }

    /// The smoothed jitter, in ms.
    pub fn jitter_ms(&self) -> f32 {
        self.jitter as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_told_apart_by_encoding() {
        assert_eq!(Encoding::of(&[0x28, 0, 0]), Some(Encoding::Original));
        assert_eq!(Encoding::of(&[0x05]), Some(Encoding::Original));
        assert_eq!(Encoding::of(&[0x39]), Some(Encoding::Batched));
        assert_eq!(Encoding::of(&[0x3A]), Some(Encoding::Batched));
        assert_eq!(Encoding::of(&[0x40, 1, 0x13, 0]), Some(Encoding::PosExt));
        // another extension message, chat, nothing
        assert_eq!(Encoding::of(&[0x40, 1, 0x10, 0]), None);
        assert_eq!(Encoding::of(&[0x40]), None);
        assert_eq!(Encoding::of(&[0x07]), None);
        assert_eq!(Encoding::of(&[]), None);
        for (i, e) in Encoding::ALL.into_iter().enumerate() {
            assert_eq!(e.index(), i);
        }
    }

    #[test]
    fn counters_split_traffic() {
        let mut c = NetCounters::default();
        c.packet_in(&[0x28; 22]);
        c.packet_in(&[0x39; 31]);
        c.packet_in(&[0x40, 1, 0x13, 0, 0]);
        c.packet_in(&[0x07; 10]);
        c.packet_out(22, false);
        c.packet_out(8, true);
        assert_eq!(
            c.positions_in[0],
            Traffic {
                packets: 1,
                bytes: 22
            }
        );
        assert_eq!(
            c.positions_in[1],
            Traffic {
                packets: 1,
                bytes: 31
            }
        );
        assert_eq!(
            c.positions_in[2],
            Traffic {
                packets: 1,
                bytes: 5
            }
        );
        assert_eq!(
            c.other_in,
            Traffic {
                packets: 1,
                bytes: 10
            }
        );
        assert_eq!(
            c.game_out,
            Traffic {
                packets: 2,
                bytes: 30
            }
        );
        assert_eq!(c.reliable_out, 1);
    }

    #[test]
    fn steady_arrivals_have_no_jitter() {
        let mut j = JitterMeter::default();
        for i in 0..50u32 {
            j.arrival(1, 1_000 + u64::from(i) * 100, 500 + i * 10);
        }
        assert_eq!(j.jitter_ms(), 0.0);
    }

    /// Updates sent every 100 ms but arriving alternately 40 ms early and late
    /// differ by 80 ms each time; the estimate converges on that.
    #[test]
    fn induced_jitter_shows() {
        let mut j = JitterMeter::default();
        for i in 0..200u32 {
            let wobble = if i % 2 == 0 { 0 } else { 80 };
            j.arrival(1, 1_000 + u64::from(i) * 100 + wobble, 500 + i * 10);
        }
        assert!((j.jitter_ms() - 80.0).abs() < 1.0, "{}", j.jitter_ms());
    }

    /// Two players with steady but different pings: no jitter, because each is
    /// compared only with itself.
    #[test]
    fn different_pings_are_not_jitter() {
        let mut j = JitterMeter::default();
        for i in 0..50u32 {
            j.arrival(1, 1_020 + u64::from(i) * 100, 500 + i * 10);
            j.arrival(2, 1_180 + u64::from(i) * 100, 500 + i * 10);
        }
        assert_eq!(j.jitter_ms(), 0.0);
    }

    #[test]
    fn long_gaps_and_old_updates_are_skipped() {
        let mut j = JitterMeter::default();
        j.arrival(1, 1_000, 500);
        j.arrival(1, 9_000, 600); // 8 s later: not compared
        j.arrival(1, 9_050, 590); // older than the last: ignored
        assert_eq!(j.jitter_ms(), 0.0);
        // two records for the player in one delivery are not compared
        j.arrival(1, 9_400, 640);
        j.arrival(1, 9_400, 641);
        assert_eq!(j.jitter_ms(), 0.0);
        j.forget(1);
        j.arrival(1, 9_500, 900);
        assert_eq!(j.jitter_ms(), 0.0);
        j.clear();
        j.arrival(1, 20_000, 2_000);
        assert_eq!(j.jitter_ms(), 0.0);
    }
}
