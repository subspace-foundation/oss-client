//! The game's [`DatagramLink`] in a browser: WebTransport datagrams to the
//! zone's gateway, through the page's `openGateway()` (`web/transport.mjs`).
//!
//! The gateway opens one UDP socket to the zone per WebTransport session and
//! tells the page that socket's port, which is the endpoint the login reports
//! (see oss-core's `docs/protocol/webtransport-gateway.md`). Opening takes a
//! moment: until the page has the port, the link has no endpoint and the
//! driver waits. A fresh endpoint (the security step-down) is a new session.

use std::io;

use oss_session::transport::{Clock, DatagramLink, Driver};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// The page's side of one WebTransport session to the gateway.
    type Link;

    #[wasm_bindgen(js_namespace = globalThis, js_name = openGateway, catch)]
    fn open_gateway() -> Result<Link, JsValue>;

    /// The zone's IPv4 address, from the gateway (0 until it has said).
    #[wasm_bindgen(method, getter, js_name = serverIp)]
    fn server_ip(this: &Link) -> u32;

    /// The gateway's port towards the zone (0 until it has said).
    #[wasm_bindgen(method, getter, js_name = boundPort)]
    fn bound_port(this: &Link) -> u16;

    /// The largest datagram this session carries each way: 1152, or the
    /// gateway's own limit or the browser's when smaller (0 until the gateway
    /// has said its port).
    #[wasm_bindgen(method, getter, js_name = maxDatagram)]
    fn max_datagram(this: &Link) -> u16;

    /// Why the session failed, once it has.
    #[wasm_bindgen(method, getter)]
    fn error(this: &Link) -> Option<String>;

    /// The next datagram from the zone, if one is waiting.
    #[wasm_bindgen(method)]
    fn receive(this: &Link) -> Option<js_sys::Uint8Array>;

    /// Queues a datagram for the zone; the page drops it when its queue is full.
    #[wasm_bindgen(method)]
    fn send(this: &Link, datagram: &[u8]);

    #[wasm_bindgen(method)]
    fn close(this: &Link);
}

/// [`Link`] as a [`DatagramLink`].
pub(crate) struct WebLink {
    link: Link,
}

impl WebLink {
    fn open() -> io::Result<Self> {
        let link = open_gateway()
            .map_err(|error| io::Error::other(format!("browser transport: {error:?}")))?;
        Ok(Self { link })
    }
}

impl DatagramLink for WebLink {
    fn recv(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        if let Some(error) = self.link.error() {
            return Err(io::Error::other(error));
        }
        let Some(datagram) = self.link.receive() else {
            return Ok(None);
        };
        let n = (datagram.length() as usize).min(buf.len());
        datagram.subarray(0, n as u32).copy_to(&mut buf[..n]);
        Ok(Some(n))
    }

    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        if let Some(error) = self.link.error() {
            return Err(io::Error::other(error));
        }
        self.link.send(datagram);
        Ok(())
    }

    fn failure(&self) -> io::Result<()> {
        match self.link.error() {
            Some(error) => Err(io::Error::other(error)),
            None => Ok(()),
        }
    }

    fn endpoint(&self) -> Option<(u32, u16)> {
        match self.link.bound_port() {
            0 => None,
            port => Some((self.link.server_ip(), port)),
        }
    }

    fn max_datagram(&self) -> Option<u16> {
        match self.link.max_datagram() {
            0 => None,
            n => Some(n),
        }
    }

    fn reopen(&mut self) -> io::Result<()> {
        self.link.close();
        *self = Self::open()?;
        Ok(())
    }
}

impl Drop for WebLink {
    fn drop(&mut self) {
        self.link.close();
    }
}

/// Milliseconds since the link was opened, from the page's monotonic clock.
pub(crate) struct WebClock(web_time::Instant);

impl Clock for WebClock {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

/// The browser's driver: the session over the page's gateway link.
pub(crate) type WebDriver = Driver<WebLink, WebClock>;

/// Opens the link to `server`, which must be the page's zone.
pub(crate) fn open_driver(server: &str) -> io::Result<WebDriver> {
    super::allows(server).map_err(io::Error::other)?;
    Ok(Driver::new(
        WebLink::open()?,
        WebClock(web_time::Instant::now()),
    ))
}
