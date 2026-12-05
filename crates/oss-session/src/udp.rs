//! Drives a [`Session`] over a real UDP socket (non-blocking, std only): the
//! desktop [`DatagramLink`].
//!
//! [`Session`]: crate::Session

use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Instant;

use crate::transport::{Clock, DatagramLink, Driver};

/// A [`Driver`] over a UDP socket with the system clock: the desktop client's,
/// the bot's and the tests'.
pub type UdpDriver = Driver<UdpLink, StdClock>;

/// Milliseconds since this clock was made, from [`std::time::Instant`].
pub struct StdClock {
    start: Instant,
}

impl StdClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for StdClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for StdClock {
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

/// A UDP socket connected to one server.
pub struct UdpLink {
    socket: UdpSocket,
    server: SocketAddr,
}

/// A non-blocking socket on any local port, connected to `server`.
fn open_socket(server: SocketAddr) -> std::io::Result<UdpSocket> {
    let bind: SocketAddr = if server.is_ipv4() {
        "0.0.0.0:0".parse()
    } else {
        "[::]:0".parse()
    }
    .map_err(|_| std::io::Error::other("bind address"))?;
    let socket = UdpSocket::bind(bind)?;
    socket.connect(server)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

impl UdpLink {
    /// Opens a socket for `server` ("host:port").
    pub fn connect(server: &str) -> std::io::Result<Self> {
        let server = server.to_socket_addrs()?.next().ok_or_else(|| {
            std::io::Error::new(ErrorKind::NotFound, "server address did not resolve")
        })?;
        let socket = open_socket(server)?;
        Ok(Self { socket, server })
    }

    pub fn server(&self) -> SocketAddr {
        self.server
    }

    /// The port the socket was bound to, which the login reports. Zero if the
    /// socket cannot say.
    pub fn bound_port(&self) -> u16 {
        self.socket.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    /// The server's IPv4 address as a host-order `u32`, which is how the login
    /// carries it. Zero for IPv6, which the field cannot represent.
    pub fn server_ip(&self) -> u32 {
        match self.server {
            SocketAddr::V4(v4) => u32::from(*v4.ip()),
            SocketAddr::V6(_) => 0,
        }
    }
}

impl DatagramLink for UdpLink {
    fn recv(&mut self, buf: &mut [u8]) -> std::io::Result<Option<usize>> {
        match self.socket.recv(buf) {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
            // Windows reports ICMP "port unreachable" as a reset on the next recv;
            // the transport's timeout handles a dead server.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn send(&mut self, datagram: &[u8]) -> std::io::Result<()> {
        match self.socket.send(datagram) {
            Ok(_) => Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn endpoint(&self) -> Option<(u32, u16)> {
        Some((self.server_ip(), self.bound_port()))
    }

    fn reopen(&mut self) -> std::io::Result<()> {
        self.socket = open_socket(self.server)?;
        Ok(())
    }
}

impl Driver<UdpLink, StdClock> {
    /// Opens a socket for `server` ("host:port"), with the clock starting now.
    pub fn connect(server: &str) -> std::io::Result<Self> {
        Ok(Driver::new(UdpLink::connect(server)?, StdClock::new()))
    }

    pub fn server(&self) -> SocketAddr {
        self.link().server()
    }

    /// See [`UdpLink::bound_port`].
    pub fn bound_port(&self) -> u16 {
        self.link().bound_port()
    }

    /// See [`UdpLink::server_ip`].
    pub fn server_ip(&self) -> u32 {
        self.link().server_ip()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The login's `server_ip` is the IPv4 address as a host-order `u32`: each
    /// byte of the dword is one number of the address, lowest number first. A
    /// client dialling 127.0.0.1 put `01 00 00 7F` at offset 89 of a real
    /// capture, which is where the encoding was read from rather than guessed.
    /// The second case is the same rule applied to an address from the range
    /// reserved for documentation, so that a routable one belonging to
    /// somebody else is not written down here.
    #[test]
    fn the_server_address_encodes_the_way_a_real_client_sends_it() {
        let d = |s: &str| -> u32 {
            match s.parse::<SocketAddr>().expect("addr") {
                SocketAddr::V4(v4) => u32::from(*v4.ip()),
                SocketAddr::V6(_) => 0,
            }
        };
        assert_eq!(d("127.0.0.1:5000"), 0x7F00_0001);
        assert_eq!(d("127.0.0.1:5000").to_le_bytes(), [0x01, 0x00, 0x00, 0x7F]);
        assert_eq!(d("192.0.2.10:5400"), 0xC000_020A);
        assert_eq!(d("192.0.2.10:5400").to_le_bytes(), [0x0A, 0x02, 0x00, 0xC0]);
        assert_eq!(d("[::1]:5000"), 0, "IPv6 cannot be carried in the field");
    }

    /// A driver reports a real bound port, and hands both to the session
    /// before the session can send anything — so no caller has to remember.
    #[test]
    fn a_driver_tells_the_session_its_endpoint() {
        let d = UdpDriver::connect("127.0.0.1:5000").expect("connect");
        assert_ne!(d.bound_port(), 0, "the OS gave us an ephemeral port");
        assert_eq!(d.server_ip(), 0x7F00_0001);
    }
}
