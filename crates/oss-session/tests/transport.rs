//! A session driven over a [`DatagramLink`] that is not a UDP socket of its
//! own, the way a browser's WebTransport link drives it: the link has no
//! endpoint at first, reports one it was told (not a socket's), and its
//! `reopen` finishes only some time later.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use oss_net::VieClientHandshake;
use oss_proto::ClientSettings;
use oss_session::test_zone::TestZone;
use oss_session::transport::{Clock, DatagramLink, Driver};
use oss_session::{Session, SessionConfig, SessionEvent};

/// A tiny map: one wall tile.
fn map() -> Vec<u8> {
    (10u32 | (10 << 12) | (1 << 24)).to_le_bytes().to_vec()
}

struct TestClock(Instant);

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

/// Like a gateway: a socket to the zone behind it, an endpoint that is
/// whatever the far side reported (here an invented one, numbered by how
/// often the link has been opened), and an opening that takes `delay` pumps.
struct GatewayLink {
    zone: std::net::SocketAddr,
    socket: Option<UdpSocket>,
    /// Pumps left before the current opening is ready.
    pending: u32,
    delay: u32,
    opened: u16,
    sent_while_closed: usize,
    sent: usize,
}

impl GatewayLink {
    fn new(zone: std::net::SocketAddr, delay: u32) -> Self {
        Self {
            zone,
            socket: None,
            pending: delay,
            delay,
            opened: 1,
            sent_while_closed: 0,
            sent: 0,
        }
    }

    /// What the page's event loop does between frames: the opening gets one
    /// step further.
    fn ready(&mut self) -> bool {
        if self.socket.is_some() {
            return true;
        }
        if self.pending > 0 {
            self.pending -= 1;
            return false;
        }
        let socket = UdpSocket::bind("127.0.0.1:0").expect("bind");
        socket.connect(self.zone).expect("connect");
        socket.set_nonblocking(true).expect("nonblocking");
        self.socket = Some(socket);
        true
    }
}

/// The documentation range address the invented gateway reports.
const GATEWAY_IP: u32 = 0xC000_0201;

impl DatagramLink for GatewayLink {
    fn recv(&mut self, buf: &mut [u8]) -> std::io::Result<Option<usize>> {
        let Some(socket) = &self.socket else {
            return Ok(None);
        };
        match socket.recv(buf) {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn send(&mut self, datagram: &[u8]) -> std::io::Result<()> {
        match &self.socket {
            Some(s) => {
                self.sent += 1;
                let _ = s.send(datagram);
            }
            None => self.sent_while_closed += 1,
        }
        Ok(())
    }

    fn endpoint(&self) -> Option<(u32, u16)> {
        self.socket
            .as_ref()
            .map(|_| (GATEWAY_IP, 40_000 + self.opened))
    }

    fn reopen(&mut self) -> std::io::Result<()> {
        self.socket = None;
        self.pending = self.delay;
        self.opened += 1;
        Ok(())
    }
}

/// One frame: the link's own progress, then the driver.
fn pump(driver: &mut Driver<GatewayLink, TestClock>, session: &mut Session) {
    driver.link_mut().ready();
    driver.pump(session).expect("pump");
}

/// Nothing goes out before the link has an endpoint, and once it has one the
/// session carries it, so the login reports the gateway's endpoint.
#[test]
fn nothing_is_sent_before_the_link_is_ready_and_the_login_carries_its_endpoint() {
    let mut zone = TestZone::bind(
        "127.0.0.1:0",
        "tiny.lvl",
        &map(),
        &ClientSettings::default(),
    )
    .expect("bind the zone");
    let addr = zone.local_addr().expect("zone address");
    let mut driver = Driver::new(GatewayLink::new(addr, 5), TestClock(Instant::now()));
    let cfg = SessionConfig {
        name: "linked".into(),
        ..Default::default()
    };
    let mut session = Session::new(cfg, driver.now_ms(), 0x1234);
    for _ in 0..5 {
        pump(&mut driver, &mut session);
        assert_eq!(
            session.local_endpoint(),
            (0, 0),
            "not told before it is known"
        );
    }
    let start = Instant::now();
    let mut logged_in = false;
    while start.elapsed() < Duration::from_secs(5) && !logged_in {
        pump(&mut driver, &mut session);
        zone.pump();
        while let Some(ev) = session.poll_event() {
            logged_in |= ev == SessionEvent::LoggedIn;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(logged_in, "the zone read the login");
    assert_eq!(driver.link().sent_while_closed, 0);
    assert_eq!(session.local_endpoint(), (GATEWAY_IP, 40_001));
}

/// A first rung the zone answers with something it cannot use, so the step
/// down comes on the clock (as in `keep_first_handshake.rs`).
struct IgnoresItsAnswer {
    last_sent: Option<u64>,
}

impl oss_net::Handshake for IgnoresItsAnswer {
    fn on_datagram(&mut self, _: u64, _: &[u8], _: &mut Vec<Vec<u8>>) -> oss_net::Step {
        oss_net::Step::Pending
    }

    fn poll(&mut self, now: u64, out: &mut Vec<Vec<u8>>) -> oss_net::Step {
        if self.last_sent.is_none_or(|t| now.saturating_sub(t) >= 1000) {
            let mut req = vec![0, 1];
            req.extend_from_slice(&0x8000_1234u32.to_le_bytes());
            req.extend_from_slice(&[1, 0]);
            out.push(req);
            self.last_sent = Some(now);
        }
        oss_net::Step::Pending
    }
}

/// The step down reopens the link; while the new opening is pending nothing is
/// sent, and the login under the next mechanism carries the new endpoint.
#[test]
fn the_step_down_reopens_the_link_and_the_login_carries_the_new_endpoint() {
    let mut zone = TestZone::bind(
        "127.0.0.1:0",
        "tiny.lvl",
        &map(),
        &ClientSettings::default(),
    )
    .expect("bind the zone");
    zone.keep_first_handshake(true);
    let addr = zone.local_addr().expect("zone address");
    let mut driver = Driver::new(GatewayLink::new(addr, 3), TestClock(Instant::now()));
    let hs = oss_net::Fallback::new(
        Box::new(IgnoresItsAnswer { last_sent: None }),
        Box::new(VieClientHandshake::with_key(0x8000_5678, 0x01)),
        300,
    );
    let cfg = SessionConfig {
        name: "stepper".into(),
        ..Default::default()
    };
    let mut session = Session::with_handshake(cfg, driver.now_ms(), Box::new(hs));
    let start = Instant::now();
    let mut logged_in = false;
    while start.elapsed() < Duration::from_secs(5) && !logged_in {
        pump(&mut driver, &mut session);
        zone.pump();
        while let Some(ev) = session.poll_event() {
            logged_in |= ev == SessionEvent::LoggedIn;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(logged_in, "the zone read the login");
    assert_eq!(driver.link().opened, 2, "reopened once, for the step down");
    assert_eq!(driver.link().sent_while_closed, 0);
    assert_eq!(session.local_endpoint(), (GATEWAY_IP, 40_002));
    assert_eq!(zone.player_count(), 1);
}
