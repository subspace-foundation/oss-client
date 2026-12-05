//! A minimal relay "zone" for local testing of clients and bots: logs players in
//! (any name/password), puts everyone in one arena, serves one map and settings,
//! relays positions, weapons, ship changes and chat, and sends security seeds.
//!
//! It is **not** a game server (no scoring, no kills, no validation) — `oss-server`
//! is. It exists so the client and `oss-bot` can be exercised over real UDP before
//! the real server's network transport is wired up.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Write};
use std::net::{SocketAddr, SocketAddrV4, UdpSocket};
use web_time::Instant;

use oss_net::{Config, Event, Server, VieAcceptor};
use oss_proto::c2s::GoArena;
use oss_proto::common::PlayerData;
use oss_proto::s2c::{
    ChatBody, EnteringArena, Kill, LoginResponse, MapData, MapFilename, PlayerEntering, PlayerId,
    PlayerLeaving, Redirect, S2CChat, Security, ShipChange,
};
use oss_proto::{
    C2SPacket, C2SPosition, ClientSettings, FixedStr, Packet, PositionTail, S2CPosition, S2CWeapon,
    checksum,
};

use crate::SPECTATOR;

struct ZonePlayer {
    pid: i16,
    name: String,
    ship: u8,
    freq: i16,
    in_arena: bool,
}

pub struct TestZone {
    socket: UdpSocket,
    net: Server<SocketAddr>,
    players: BTreeMap<SocketAddr, ZonePlayer>,
    next_pid: i16,
    settings: Vec<u8>,
    map_name: String,
    map_crc: u32,
    map_packet: Vec<u8>,
    start: Instant,
    seed: u32,
    buf: Vec<u8>,
    /// Ask every player for the registration form (the login reply's
    /// demographics byte), as a zone whose billing server wants one does.
    ask_registration: bool,
    /// The forms received: (name, real name, e-mail).
    registrations: Vec<(String, String, String)>,
    /// Answer every arena request with a redirect here, and the arena to enter
    /// there (`None`: any public arena), instead of letting the player in.
    redirect: Option<(SocketAddrV4, Option<String>)>,
    /// Keep each connection's first handshake until the connection is closed.
    /// See [`TestZone::keep_first_handshake`].
    keep_first_handshake: bool,
    /// Read any connection request by its first eight bytes. See
    /// [`TestZone::lenient_requests`].
    lenient_requests: bool,
}

impl TestZone {
    /// Binds `addr` and serves `map_lvl` (an uncompressed `.lvl`) as `map_name`.
    pub fn bind(
        addr: &str,
        map_name: &str,
        map_lvl: &[u8],
        settings: &ClientSettings,
    ) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        let mut net = Server::new(Config::server());
        net.add_acceptor(Box::new(VieAcceptor::default()));
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(map_lvl)?;
        let mut map_packet = Vec::new();
        MapData {
            name: FixedStr::new(map_name.as_bytes()),
            data: z.finish()?,
        }
        .encode(&mut map_packet);
        Ok(Self {
            socket,
            net,
            players: BTreeMap::new(),
            next_pid: 0,
            settings: settings.to_bytes(),
            map_name: map_name.to_string(),
            map_crc: checksum::crc32(map_lvl),
            map_packet,
            start: Instant::now(),
            seed: 0x5EED_0001,
            buf: vec![0; 2048],
            ask_registration: false,
            registrations: Vec::new(),
            redirect: None,
            keep_first_handshake: false,
            lenient_requests: false,
        })
    }

    /// Asks everyone who logs in from now on for the registration form, as a
    /// zone whose billing server wants one does. `oss-biller` never asks, so this
    /// is the local way to see a client answer it.
    pub fn ask_for_registration(&mut self, ask: bool) {
        self.ask_registration = ask;
    }

    /// Sends everyone who asks for an arena from now on to `to` instead, and to
    /// `arena` there (`None`: any public arena), as a zone that only forwards
    /// players elsewhere does. `None` lets players in again.
    pub fn redirect_to(&mut self, to: Option<(SocketAddrV4, Option<String>)>) {
        self.redirect = to;
    }

    /// Behaves as a zone that keeps a connection's first handshake until it is
    /// closed: a second connection request from an address that already has a
    /// connection is answered as if it were new, but the connection keeps the
    /// keys and the kind of client it was opened with. Only a disconnect from
    /// that address (or the connection timing out) lets a new handshake in.
    ///
    /// Some live zones do this. A client that opens a connection one way, gives
    /// up waiting and asks again another way from the same address is then
    /// talking past the zone: everything it sends after that is read with the
    /// first handshake's keys, and the zone drops it without a word. This zone
    /// shows that locally. Off by default: a second request then opens a new
    /// connection in place of the first, the way `oss-server` does.
    pub fn keep_first_handshake(&mut self, keep: bool) {
        self.keep_first_handshake = keep;
    }

    /// Behaves as a lenient zone that reads any connection request by its first
    /// eight bytes, whatever its length. A strict zone ignores a request of the
    /// wrong length; a lenient one can take another mechanism's opening for its
    /// own request, answer it, and hold a connection for it. With
    /// [`TestZone::keep_first_handshake`], that connection is then in the way of
    /// the client's next attempt, unless the client closes it or moves to a
    /// fresh local port.
    pub fn lenient_requests(&mut self, lenient: bool) {
        self.lenient_requests = lenient;
    }

    /// The registration forms received, in order: (name, real name, e-mail).
    pub fn registrations(&self) -> &[(String, String, String)] {
        &self.registrations
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn ticks(&self) -> u32 {
        oss_net::ticks(self.now())
    }

    /// Handles everything waiting and sends replies. Never blocks.
    pub fn pump(&mut self) {
        loop {
            match self.socket.recv_from(&mut self.buf) {
                Ok((n, from)) => {
                    let now = self.now();
                    let mut data = self.buf[..n].to_vec();
                    if self.lenient_requests && data.len() > 8 && data[..2] == [0, 1] {
                        data.truncate(8);
                    }
                    if self.keep_first_handshake && self.answered_as_new(from, &data) {
                        continue;
                    }
                    self.net.handle_datagram(now, from, &data);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
                    ) =>
                {
                    continue;
                }
                Err(e) => {
                    log::warn!("test zone socket: {e}");
                    break;
                }
            }
        }
        let now = self.now();
        self.net.tick(now);
        while let Some((from, ev)) = self.net.poll_event() {
            match ev {
                Event::Packet(p) => self.handle(from, &p),
                Event::Disconnected(_) => self.leave(from),
                _ => {}
            }
        }
        while let Some((to, d)) = self.net.poll_transmit() {
            let _ = self.socket.send_to(&d, to);
        }
    }

    /// For [`TestZone::keep_first_handshake`]: a connection request from an
    /// address that already has a connection is answered as a new one would be,
    /// and goes no further, so the connection keeps its first handshake.
    /// Returns whether `data` was such a request.
    fn answered_as_new(&mut self, from: SocketAddr, data: &[u8]) -> bool {
        let Some((key, _)) = oss_net::cipher::parse_connect(data) else {
            return false;
        };
        // Closed counts as gone, even before the server sweeps it away: the
        // request then opens a new connection, as it would on a zone that has
        // finished with the old one.
        if self.net.connection_mut(&from).is_none_or(|c| c.is_closed()) {
            return false;
        }
        let mut reply = vec![0, 2];
        reply.extend_from_slice(&oss_net::vie::server_key_for(key).to_le_bytes());
        let _ = self.socket.send_to(&reply, from);
        true
    }

    fn send(&mut self, to: SocketAddr, p: &impl Packet, reliable: bool) {
        self.buf.clear();
        p.encode(&mut self.buf);
        let data = std::mem::take(&mut self.buf);
        self.net.send(&to, &data, reliable);
        self.buf = data;
        self.buf.resize(2048, 0);
    }

    fn send_raw(&mut self, to: SocketAddr, data: &[u8]) {
        self.net.send(&to, data, true);
    }

    fn others(&self, me: SocketAddr) -> Vec<SocketAddr> {
        self.players
            .iter()
            .filter(|(a, p)| **a != me && p.in_arena)
            .map(|(a, _)| *a)
            .collect()
    }

    fn player_data(p: &ZonePlayer) -> PlayerData {
        PlayerData {
            pid: p.pid,
            name: FixedStr::new(p.name.as_bytes()),
            ship: p.ship as i8,
            freq: p.freq,
            attached_to: -1,
            ..Default::default()
        }
    }

    fn handle(&mut self, from: SocketAddr, pkt: &[u8]) {
        let Ok(packet) = C2SPacket::decode(pkt) else {
            return;
        };
        match packet {
            C2SPacket::Login(l) => {
                let pid = self.next_pid;
                self.next_pid += 1;
                let name = l.name.to_str().unwrap_or("player").trim().to_string();
                log::info!("test zone: {name} logged in from {from} as pid {pid}");
                // Two public teams, alternating, so players can fight.
                let freq = pid % 2;
                self.players.insert(
                    from,
                    ZonePlayer {
                        pid,
                        name,
                        ship: SPECTATOR,
                        freq,
                        in_arena: false,
                    },
                );
                self.send(
                    from,
                    &LoginResponse {
                        code: 0,
                        server_version: 134,
                        demo_data: u8::from(self.ask_registration),
                        ..Default::default()
                    },
                    true,
                );
            }
            C2SPacket::Registration(r) => {
                let name = self
                    .players
                    .get(&from)
                    .map_or_else(String::new, |p| p.name.clone());
                let text = |b: &[u8]| {
                    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                    String::from_utf8_lossy(&b[..end]).into_owned()
                };
                let (real, email) = (text(r.real_name.as_bytes()), text(r.email.as_bytes()));
                let (city, state) = (text(r.city.as_bytes()), text(r.state.as_bytes()));
                let machine_empty = r.processor == 0
                    && text(r.win_owner.as_bytes()).is_empty()
                    && text(r.win_org.as_bytes()).is_empty()
                    && r.hardware.iter().all(|h| text(h.as_bytes()).is_empty());
                log::info!(
                    "test zone: registration form from {name}: real name {real:?}, \
                     e-mail {email:?}, city {city:?}, state/country {state:?}, age {}, \
                     home {} work {} school {}, sex {:?}, machine fields empty: {machine_empty}",
                    r.age,
                    r.from_home,
                    r.from_work,
                    r.from_school,
                    char::from(r.sex),
                );
                self.registrations.push((name, real, email));
            }
            C2SPacket::GoArena(go) => self.enter(from, &go),
            C2SPacket::MapRequest(_) => {
                let p = self.map_packet.clone();
                if let Some(c) = self.net.connection_mut(&from) {
                    c.send_sized(p);
                }
            }
            C2SPacket::Position(p) => self.relay_position(from, &p),
            C2SPacket::Chat(c) => {
                let Some(me) = self.players.get(&from) else {
                    return;
                };
                let out = S2CChat(ChatBody {
                    kind: c.0.kind,
                    sound: c.0.sound,
                    pid: me.pid,
                    text: c.0.text,
                });
                for to in self.others(from) {
                    self.send(to, &out, true);
                }
            }
            C2SPacket::Death(d) => {
                let Some(me) = self.players.get(&from) else {
                    return;
                };
                log::info!(
                    "test zone: {} (pid {}) killed by pid {}",
                    me.name,
                    me.pid,
                    d.killer
                );
                let out = Kill {
                    green: 0,
                    killer: d.killer,
                    killed: me.pid,
                    bounty: d.bounty,
                    flags: 0,
                };
                let all: Vec<SocketAddr> = self
                    .players
                    .iter()
                    .filter(|(_, p)| p.in_arena)
                    .map(|(a, _)| *a)
                    .collect();
                for to in all {
                    self.send(to, &out, true);
                }
            }
            C2SPacket::SetShip(s) => {
                let Some(me) = self.players.get_mut(&from) else {
                    return;
                };
                me.ship = s.ship.min(SPECTATOR);
                let out = ShipChange {
                    ship: me.ship as i8,
                    pid: me.pid,
                    freq: me.freq,
                };
                let all: Vec<SocketAddr> = self
                    .players
                    .iter()
                    .filter(|(_, p)| p.in_arena)
                    .map(|(a, _)| *a)
                    .collect();
                for to in all {
                    self.send(to, &out, true);
                }
            }
            _ => {}
        }
    }

    fn enter(&mut self, from: SocketAddr, go: &GoArena) {
        if let Some((to, arena)) = self.redirect.clone() {
            log::info!("test zone: redirecting {from} to {to}");
            // The address goes out with its bytes reversed, as the live servers
            // send it (see `redirect_target` in this crate).
            let mut ip = to.ip().octets();
            ip.reverse();
            let packet = Redirect {
                ip,
                port: to.port(),
                arena_type: if arena.is_some() { -3 } else { -1 },
                arena: FixedStr::new(arena.unwrap_or_default().as_bytes()),
                login_id: 0,
            };
            self.send(from, &packet, true);
            return;
        }
        let Some(me) = self.players.get_mut(&from) else {
            return;
        };
        me.ship = go.ship.min(SPECTATOR);
        me.in_arena = true;
        let pid = me.pid;
        let me_data = Self::player_data(me);
        let everyone: Vec<PlayerData> = self
            .players
            .values()
            .filter(|p| p.in_arena)
            .map(Self::player_data)
            .collect();
        self.send(from, &PlayerId { pid, arena: None }, true);
        let settings = self.settings.clone();
        self.send_raw(from, &settings);
        self.send(from, &PlayerEntering { players: everyone }, true);
        let filename = MapFilename::Single {
            name: FixedStr::new(self.map_name.as_bytes()),
            checksum: self.map_crc,
        };
        self.send(from, &filename, true);
        self.send(from, &EnteringArena {}, true);
        self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let sec = Security {
            green_seed: self.seed,
            door_seed: self.seed >> 3,
            timestamp: self.ticks(),
            key: self.seed | 1,
        };
        self.send(from, &sec, true);
        for to in self.others(from) {
            self.send(
                to,
                &PlayerEntering {
                    players: vec![me_data.clone()],
                },
                true,
            );
        }
    }

    fn relay_position(&mut self, from: SocketAddr, p: &C2SPosition) {
        let Some(me) = self.players.get(&from) else {
            return;
        };
        let pid = me.pid;
        let time = p.time as u16;
        let small = p.weapon.kind() == 0 && (0..256).contains(&pid) && p.bounty < 256;
        let targets = self.others(from);
        if small {
            let out = S2CPosition {
                rotation: p.rotation,
                time,
                x: p.x,
                c2s_latency: 0,
                bounty: p.bounty as u8,
                player_id: pid as u8,
                status: p.status,
                y_speed: p.y_speed,
                y: p.y,
                x_speed: p.x_speed,
                tail: PositionTail::Energy(p.energy.max(0) as u16),
            };
            for to in targets {
                self.send(to, &out, false);
            }
        } else {
            let out = S2CWeapon {
                rotation: p.rotation,
                time,
                x: p.x,
                y_speed: p.y_speed,
                player_id: pid as u16,
                x_speed: p.x_speed,
                checksum: 0,
                status: p.status,
                c2s_latency: 0,
                y: p.y,
                bounty: p.bounty,
                weapon: p.weapon,
                tail: PositionTail::None,
            };
            for to in targets {
                self.send(to, &out, p.weapon.kind() != 0);
            }
        }
    }

    fn leave(&mut self, from: SocketAddr) {
        if let Some(p) = self.players.remove(&from) {
            log::info!("test zone: {} left", p.name);
            if p.in_arena {
                for to in self.others(from) {
                    self.send(to, &PlayerLeaving { pid: p.pid }, true);
                }
            }
        }
    }
}

/// A security mechanism for tests, described the way anyone outside this
/// repository would describe theirs: `id`, shown as `display_name`, declaring
/// `era`, at `strength`, tried automatically.
///
/// **It secures nothing.** Its client sends a six-byte hello beginning `00 01`
/// every 250 ms, for up to 10 s, which neither built-in acceptor takes; its
/// acceptor answers that hello and nothing else; and its cipher, named
/// `dummy`, flips every bit of every byte. Its cipher reports no
/// [`oss_net::CipherKind`] of its own, as a cipher from outside oss-core would
/// not, so only the era it declares says what it is.
pub fn dummy_mechanism(
    id: &str,
    display_name: &str,
    era: oss_net::Era,
    strength: u16,
) -> oss_net::Mechanism {
    oss_net::Mechanism::new(
        id,
        display_name,
        era,
        strength,
        oss_net::Selection::Automatic,
    )
    .expect("a valid test description")
    .client(|_| Box::new(dummy::Client::default()))
    .server(|| Box::new(dummy::Acceptor))
}

mod dummy {
    use oss_net::{Accept, Cipher, Handshake, Step};

    const HELLO: [u8; 6] = [0, 1, b'D', b'U', b'M', b'Y'];
    const REPLY: [u8; 6] = [0, 2, b'Y', b'M', b'U', b'D'];

    struct XorCipher;

    impl Cipher for XorCipher {
        fn encrypt(&mut self, datagram: &mut Vec<u8>) {
            datagram.iter_mut().for_each(|b| *b ^= 0xFF);
        }
        fn decrypt(&mut self, datagram: &mut Vec<u8>) -> bool {
            datagram.iter_mut().for_each(|b| *b ^= 0xFF);
            true
        }
        fn name(&self) -> &'static str {
            "dummy"
        }
    }

    #[derive(Default)]
    pub(super) struct Client {
        started: Option<u64>,
        last_sent: Option<u64>,
    }

    impl Handshake for Client {
        fn on_datagram(&mut self, _now: u64, data: &[u8], _out: &mut Vec<Vec<u8>>) -> Step {
            if data == REPLY {
                Step::Established(Box::new(XorCipher))
            } else {
                Step::Pending
            }
        }
        fn poll(&mut self, now: u64, out: &mut Vec<Vec<u8>>) -> Step {
            let started = *self.started.get_or_insert(now);
            if now.saturating_sub(started) >= 10_000 {
                return Step::Failed("no answer to the test mechanism's hello");
            }
            if self.last_sent.is_none_or(|t| now.saturating_sub(t) >= 250) {
                out.push(HELLO.to_vec());
                self.last_sent = Some(now);
            }
            Step::Pending
        }
    }

    pub(super) struct Acceptor;

    impl oss_net::Acceptor for Acceptor {
        fn accept(&self, _now: u64, first: &[u8], out: &mut Vec<Vec<u8>>) -> Option<Accept> {
            (first == HELLO).then(|| {
                out.push(REPLY.to_vec());
                Accept::Established(Box::new(XorCipher))
            })
        }
    }
}
