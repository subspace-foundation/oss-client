//! What a [`Session`] needs from the network, as a trait: a link that carries
//! datagrams to one server, and a millisecond clock.
//!
//! [`Driver`] runs a session over any [`DatagramLink`]. The desktop build uses
//! a UDP socket ([`crate::udp::UdpLink`], driven as [`crate::udp::UdpDriver`]);
//! a browser, which cannot send UDP, supplies a link over WebTransport
//! datagrams instead. The reliable layer, acknowledgements, clustering, time
//! sync and ciphers all live in `oss_net`, above this trait, and do not change
//! with the link.

use std::io;

use crate::Session;

/// Largest datagram a [`Driver`] reads.
pub const MAX_DATAGRAM: usize = 2048;

/// Carries datagrams between this client and one server. Nothing in it may
/// block: a driver calls it once per frame.
pub trait DatagramLink {
    /// Copies one waiting datagram into `buf` and returns its length, or
    /// `Ok(None)` when nothing is waiting (or the link is not ready yet).
    /// A datagram longer than `buf` may be cut short.
    fn recv(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>>;

    /// Queues one datagram. A full queue, or a link that is not ready yet, is
    /// not an error: the datagram is dropped and the reliable layer resends.
    fn send(&mut self, datagram: &[u8]) -> io::Result<()>;

    /// The server's IPv4 address (a host-order `u32`, 0 for IPv6) and this
    /// client's port, as the login carries them; `None` until the link knows
    /// them. A driver sends nothing until it does.
    fn endpoint(&self) -> Option<(u32, u16)>;

    /// The largest datagram the link carries each way, when it carries less
    /// than the session would offer the zone (`max_datagram`): known by the
    /// time [`DatagramLink::endpoint`] is, and the session offers no more.
    /// `None` (the default) for a link with no limit of its own, such as UDP.
    fn max_datagram(&self) -> Option<u16> {
        None
    }

    /// Why the link has failed, once it has, whether or not it ever had an
    /// endpoint: a link that fails while opening (a gateway that can't be
    /// reached, or carries too little for the game) has none, and the driver
    /// asks this first so the failure still reaches the caller. `Ok` (the
    /// default) for a link that reports its failures from `recv` and `send`
    /// alone.
    fn failure(&self) -> io::Result<()> {
        Ok(())
    }

    /// Starts again from a fresh local endpoint, which the server will meet as
    /// a client it has never seen (the security step-down; see
    /// [`Session::take_fresh_endpoint`]). It may finish later: until then
    /// [`DatagramLink::endpoint`] is `None`.
    fn reopen(&mut self) -> io::Result<()>;
}

/// The session's clock: milliseconds since some fixed start, never going back.
pub trait Clock {
    fn now_ms(&self) -> u64;
}

/// Runs a [`Session`] over a [`DatagramLink`] with a [`Clock`].
pub struct Driver<L, C> {
    link: L,
    clock: C,
    buf: Vec<u8>,
}

impl<L: DatagramLink, C: Clock> Driver<L, C> {
    pub fn new(link: L, clock: C) -> Self {
        Self {
            link,
            clock,
            buf: vec![0; MAX_DATAGRAM],
        }
    }

    pub fn link(&self) -> &L {
        &self.link
    }

    pub fn link_mut(&mut self) -> &mut L {
        &mut self.link
    }

    /// Milliseconds on the session's clock.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// Tells the session the link's endpoint and datagram limit (every time:
    /// a few stores, and a session swapped in under the same driver still
    /// hears them). False while the link has no endpoint.
    fn report_endpoint(&mut self, session: &mut Session) -> bool {
        let Some((ip, port)) = self.link.endpoint() else {
            return false;
        };
        session.set_local_endpoint(ip, port);
        session.set_link_max_datagram(self.link.max_datagram());
        true
    }

    /// Receives everything waiting, ticks the session and sends what it
    /// queued. Never blocks. Until the link has an endpoint this does nothing,
    /// so the session's login always carries it; the session is not ticked
    /// either, so its timers wait for a slow opening rather than spend their
    /// time on it. Returns an error only for a
    /// link that has failed.
    pub fn pump(&mut self, session: &mut Session) -> io::Result<()> {
        // Before anything the session might do, including sending its login:
        // the link is the only thing that knows the endpoint, and telling it
        // here means no caller has to remember to. A link that failed before
        // it had one says so here, or the caller would wait on it forever.
        self.link.failure()?;
        if !self.report_endpoint(session) {
            return Ok(());
        }
        while let Some(n) = self.link.recv(&mut self.buf)? {
            let now = self.clock.now_ms();
            let n = n.min(self.buf.len());
            session.handle_datagram(now, &self.buf[..n]);
        }
        session.tick(self.clock.now_ms());
        self.send_pending(session)
    }

    /// Sends every datagram the session has queued, then, if the connection
    /// has stepped down to its next encryption mechanism, reopens the link
    /// from a fresh local endpoint for it (see [`Session::take_fresh_endpoint`]).
    ///
    /// The server then meets the next attempt as a client it has never seen:
    /// whatever it kept from the last one, including a goodbye it sends later,
    /// goes to the old endpoint, which is closed. The login reports the new one.
    pub fn send_pending(&mut self, session: &mut Session) -> io::Result<()> {
        self.link.failure()?;
        if !self.report_endpoint(session) {
            return Ok(());
        }
        while let Some(d) = session.poll_transmit() {
            self.link.send(&d)?;
        }
        if session.take_fresh_endpoint() {
            let old = self.link.endpoint().map_or(0, |e| e.1);
            self.link.reopen()?;
            self.report_endpoint(session);
            log::info!(
                "security: stepping down to the next mechanism from a new local endpoint ({old} -> {})",
                self.link.endpoint().map_or(0, |e| e.1)
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionConfig;

    /// A link that sends nowhere, with an endpoint and a datagram limit.
    struct Fixed(Option<(u32, u16)>, Option<u16>);

    impl DatagramLink for Fixed {
        fn recv(&mut self, _: &mut [u8]) -> io::Result<Option<usize>> {
            Ok(None)
        }
        fn send(&mut self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn endpoint(&self) -> Option<(u32, u16)> {
            self.0
        }
        fn max_datagram(&self) -> Option<u16> {
            self.1
        }
        fn reopen(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Zero;

    impl Clock for Zero {
        fn now_ms(&self) -> u64 {
            0
        }
    }

    #[test]
    fn the_link_s_datagram_limit_reaches_the_session_with_its_endpoint() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        // no endpoint yet: nothing is reported
        let mut d = Driver::new(Fixed(None, Some(1100)), Zero);
        d.pump(&mut s).expect("pump");
        assert_eq!(s.link_max_datagram, None);
        d.link_mut().0 = Some((0x7f00_0001, 5000));
        d.pump(&mut s).expect("pump");
        assert_eq!(s.local_endpoint(), (0x7f00_0001, 5000));
        assert_eq!(s.link_max_datagram, Some(1100));
        // a link with no limit of its own (UDP) leaves the offer as it is
        let mut d = Driver::new(Fixed(Some((1, 2)), None), Zero);
        d.pump(&mut s).expect("pump");
        assert_eq!(s.link_max_datagram, None);
    }

    /// A link whose every opening has an endpoint and a limit of its own, and
    /// whose reopening finishes only when the test says so.
    struct Reopening {
        opened: u16,
        open: bool,
    }

    impl DatagramLink for Reopening {
        fn recv(&mut self, _: &mut [u8]) -> io::Result<Option<usize>> {
            Ok(None)
        }
        fn send(&mut self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn endpoint(&self) -> Option<(u32, u16)> {
            self.open.then_some((0xC000_0201, 40_000 + self.opened))
        }
        fn max_datagram(&self) -> Option<u16> {
            // the second opening carries less than the first
            Some(1152 - 52 * (self.opened - 1))
        }
        fn reopen(&mut self) -> io::Result<()> {
            self.opened += 1;
            self.open = false;
            Ok(())
        }
    }

    struct Manual(std::rc::Rc<std::cell::Cell<u64>>);

    impl Clock for Manual {
        fn now_ms(&self) -> u64 {
            self.0.get()
        }
    }

    /// A first rung nobody answers, so the step down comes on the clock.
    struct Unanswered;

    impl oss_net::Handshake for Unanswered {
        fn on_datagram(&mut self, _: u64, _: &[u8], _: &mut Vec<Vec<u8>>) -> oss_net::Step {
            oss_net::Step::Pending
        }
        fn poll(&mut self, _: u64, _: &mut Vec<Vec<u8>>) -> oss_net::Step {
            oss_net::Step::Pending
        }
    }

    /// The step down reopens the link; once the new opening has its endpoint,
    /// the driver reports the new link's limit with it, before the session
    /// does anything (its CAPS goes out under the next mechanism).
    /// A link that failed while opening, so it never had an endpoint.
    struct FailedOpening;

    impl DatagramLink for FailedOpening {
        fn recv(&mut self, _: &mut [u8]) -> io::Result<Option<usize>> {
            Ok(None)
        }
        fn send(&mut self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn endpoint(&self) -> Option<(u32, u16)> {
            None
        }
        fn failure(&self) -> io::Result<()> {
            Err(io::Error::other("carries datagrams of only 400 bytes"))
        }
        fn reopen(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A link that fails before it has an endpoint ends the pump with its
    /// error, so the game can show it, rather than leaving it waiting.
    #[test]
    fn a_link_that_failed_while_opening_ends_the_pump_with_its_error() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        let mut d = Driver::new(FailedOpening, Zero);
        let error = d.pump(&mut s).expect_err("the failure");
        assert!(error.to_string().contains("only 400 bytes"), "{error}");
        let error = d.send_pending(&mut s).expect_err("the failure");
        assert!(error.to_string().contains("only 400 bytes"), "{error}");
    }

    #[test]
    fn a_reopened_link_s_limit_reaches_the_session_with_its_new_endpoint() {
        let now = std::rc::Rc::new(std::cell::Cell::new(0));
        let link = Reopening {
            opened: 1,
            open: true,
        };
        let mut d = Driver::new(link, Manual(now.clone()));
        let hs = oss_net::Fallback::new(
            Box::new(Unanswered),
            Box::new(oss_net::VieClientHandshake::with_key(0x8000_5678, 0x01)),
            300,
        );
        let mut s = Session::with_handshake(SessionConfig::default(), 0, Box::new(hs));
        d.pump(&mut s).expect("pump");
        assert_eq!(s.link_max_datagram, Some(1152));
        while d.link().opened == 1 {
            assert!(now.get() < 5_000, "the step down never came");
            now.set(now.get() + 10);
            d.pump(&mut s).expect("pump");
        }
        // while the new opening is pending, nothing is reported
        d.pump(&mut s).expect("pump");
        assert_eq!(s.local_endpoint(), (0xC000_0201, 40_001));
        assert_eq!(s.link_max_datagram, Some(1152));
        d.link_mut().open = true;
        d.pump(&mut s).expect("pump");
        assert_eq!(s.local_endpoint(), (0xC000_0201, 40_002));
        assert_eq!(s.link_max_datagram, Some(1100));
    }
}
