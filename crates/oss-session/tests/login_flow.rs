//! End-to-end: a session logs in to a scripted zone through the real transport (VIE
//! encryption, reliable delivery, sized map transfer), enters an arena, downloads the
//! map, answers the security check, sends positions and chats.

use std::io::Write;

use oss_net::{Config, Event, Server, VieAcceptor};
use oss_proto::common::PlayerData;
use oss_proto::s2c::{
    ChatBody, EnteringArena, Green, IncomingFile, LoginResponse, MapData, MapFile, MapFilename,
    PlayerEntering, PlayerId, S2CChat, Security,
};
use oss_proto::{C2SPacket, ClientSettings, FixedStr, Packet, checksum};
use oss_session::replay::{Player as ReplayPlayer, Recorder};
use oss_session::{OwnPosition, Session, SessionConfig, SessionEvent, State, chat_type};

const ADDR: u32 = 1;
const KEY: u32 = 0x1234_5678;

/// A tiny map: a few walls, no tileset.
fn map_bytes() -> Vec<u8> {
    let mut v = Vec::new();
    for (x, y, t) in [(10u32, 10u32, 1u32), (11, 10, 1), (512, 500, 5)] {
        v.extend_from_slice(&(x | (y << 12) | (t << 24)).to_le_bytes());
    }
    v
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn player(pid: i16, name: &str, ship: i8) -> PlayerData {
    PlayerData {
        pid,
        name: FixedStr::new(name.as_bytes()),
        ship,
        freq: 0,
        ..Default::default()
    }
}

/// How the zone treats a name it is given.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Names {
    /// Any name is let in.
    #[default]
    Any,
    /// A name is "unknown" (login code `0x01`) until a login asks for it to be
    /// created -- the `oss-biller` `Ask` policy.
    AskFirst,
    /// "Unknown", whatever the login asks: a broken or hostile zone.
    NeverCreate,
}

#[derive(Default)]
struct Zone {
    settings: Vec<u8>,
    names: Names,
    got_login: Option<String>,
    /// The login packet's "new user" byte, as the zone received it.
    login_flags: Option<u8>,
    /// That byte for every login received, in order.
    logins: Vec<u8>,
    /// Every login's password field, machine id and timezone bias, in order.
    login_fields: Vec<(Vec<u8>, u32, i16)>,
    /// Arena requests received.
    go_arenas: usize,
    /// The login reply's demographics byte: non-zero asks for the form.
    demo_data: u8,
    /// The registration form, when one arrived, and how long it was.
    registration: Option<(oss_proto::c2s::Registration, usize)>,
    /// The client's connection closed.
    disconnected: bool,
    /// The login exactly as it arrived: length, type byte and client version. ASSS
    /// checks the length against the client type the encryption chose, so these are
    /// what decides whether a zone accepts us at all.
    login_wire: Option<(usize, u8, u16)>,
    /// Length of the C2S `0x1A` the client answered with.
    security_len: Option<usize>,
    security: Option<oss_proto::c2s::SecurityResponse>,
    positions: Vec<oss_proto::C2SPosition>,
    chats: Vec<String>,
    greens: Vec<(i16, i16, i16)>,
    /// Files requested, in order (0 = the map).
    requests: Vec<u16>,
    /// Whether the client asked for the news file (C2S `0x0D`).
    asked_for_news: bool,
    /// Answer the arena request with this redirect instead of the arena.
    redirect: Option<oss_proto::s2c::Redirect>,
    /// The login's redirect id, as the zone received it.
    redirect_id: Option<u32>,
    /// The login's `field444`, as the zone received it.
    field444: Option<i32>,
    /// Extension frames received, decoded.
    ext: Vec<oss_proto::ext::Frame>,
    /// Answer a `CAPS` with this `CAPS_ACK` frame.
    caps_ack: Option<Vec<u8>>,
    /// Extension frames sent right after the `CAPS_ACK` (a `PACK_LIST`).
    after_ack: Vec<Vec<u8>>,
    /// Archives this zone serves to a `PACK_WANT`, by the hash asked for.
    pack_archives: Vec<([u8; 32], Vec<u8>)>,
    /// Hashes asked for with `PACK_WANT`, in order.
    pack_wants: Vec<[u8; 32]>,
    /// Answer no `PACK_WANT` at all: a zone that drops the request.
    silent_pack_wants: bool,
    /// An archive written into this cache as the zone reads the `CAPS`: a pack
    /// the client holds but did not list.
    cache_after_caps: Option<(std::path::PathBuf, [u8; 32], Vec<u8>)>,
}

/// Stand-in LVZ contents (the session doesn't parse them).
const LVZ: &[u8] = b"CONT fake lvz bytes";

/// The zone's news file, served like ASSS does: an S2C `0x10` with no name,
/// zlib-compressed, over a sized transfer.
const NEWS: &[u8] = b"Welcome to the test zone.
Second line.";

impl Zone {
    fn handle(&mut self, server: &mut Server<u32>, pkt: &[u8]) {
        if pkt.first() == Some(&oss_proto::ext::TYPE) {
            let frame = oss_proto::ext::Frame::decode(pkt, oss_proto::ext::Via::DATAGRAM)
                .expect("a valid extension frame");
            if let (oss_proto::ext::Message::Caps(_), Some((dir, sha, zip))) =
                (&frame.message, self.cache_after_caps.take())
            {
                oss_session::pack::PackCache::new(dir)
                    .store(&sha, &zip)
                    .unwrap();
            }
            if let (oss_proto::ext::Message::Caps(_), Some(ack)) = (&frame.message, &self.caps_ack)
            {
                server.send(&ADDR, ack, true);
                for f in &self.after_ack {
                    server.send(&ADDR, f, true);
                }
            }
            if let oss_proto::ext::Message::PackWant { sha256 } = frame.message
                && self.silent_pack_wants
            {
                self.pack_wants.push(sha256);
            } else if let oss_proto::ext::Message::PackWant { sha256 } = frame.message {
                use oss_proto::ext::{CONTROL, Frame, Message, Via};
                self.pack_wants.push(sha256);
                match self.pack_archives.iter().find(|(h, _)| *h == sha256) {
                    // As the spec has it: PACK_BLOB in a sized transfer, long flag.
                    Some((_, zip)) => {
                        let blob = Frame {
                            pack_idx: CONTROL,
                            long: true,
                            message: Message::PackBlob {
                                sha256,
                                zip: zip.clone(),
                            },
                        }
                        .encode(Via::Sized)
                        .unwrap();
                        server.connection_mut(&ADDR).unwrap().send_sized(blob);
                    }
                    None => {
                        let gone = Frame::control(Message::PackUnavailable { sha256, reason: 1 })
                            .encode(Via::DATAGRAM)
                            .unwrap();
                        server.send(&ADDR, &gone, true);
                    }
                }
            }
            self.ext.push(frame);
            return;
        }
        let mut out = Vec::new();
        let mut send = |server: &mut Server<u32>, p: &dyn Fn(&mut Vec<u8>)| {
            out.clear();
            p(&mut out);
            server.send(&ADDR, &out, true);
        };
        // ASSS registers `PLogin` for both `C2S_LOGIN` and `C2S_CONTLOGIN` and tells
        // the forms apart by the client type its encryption chose, not by the type
        // byte. This zone does the same, so a Continuum-form login is not silently
        // ignored here the way it was before.
        let decoded = match C2SPacket::decode(pkt).expect("valid C2S") {
            C2SPacket::ContLogin(c) => C2SPacket::Login(c.0),
            other => other,
        };
        match decoded {
            C2SPacket::Login(l) => {
                self.got_login = l.name.to_str().map(str::to_string);
                self.login_flags = Some(l.flags);
                self.logins.push(l.flags);
                self.login_fields
                    .push((l.password.0.to_vec(), l.machine_id, l.timezone_bias));
                self.login_wire = Some((pkt.len(), l.kind, l.client_version));
                self.redirect_id = Some(l.redirect_id);
                self.field444 = Some(l.field444);
                let code = match self.names {
                    Names::Any => 0,
                    Names::AskFirst if l.flags == 1 => 0,
                    Names::AskFirst | Names::NeverCreate => 1,
                };
                send(server, &|o| {
                    LoginResponse {
                        code,
                        server_version: 134,
                        news_checksum: checksum::crc32(NEWS),
                        demo_data: self.demo_data,
                        ..Default::default()
                    }
                    .encode(o)
                });
            }
            C2SPacket::Registration(r) => self.registration = Some((*r, pkt.len())),
            C2SPacket::GoArena(go) => {
                self.go_arenas += 1;
                if let Some(r) = self.redirect.clone() {
                    send(server, &|o| r.encode(o));
                    return;
                }
                assert_eq!(go.optional_graphics, Some(1), "asks for LVZ files");
                let settings = ClientSettings::default();
                self.settings = settings.to_bytes();
                let s = self.settings.clone();
                let map = map_bytes();
                send(server, &|o| {
                    PlayerId {
                        pid: 5,
                        arena: None,
                    }
                    .encode(o)
                });
                send(server, &|o| o.extend_from_slice(&s));
                send(server, &|o| {
                    PlayerEntering {
                        players: vec![player(5, "tester", 8), player(9, "other", 2)],
                    }
                    .encode(o)
                });
                send(server, &|o| {
                    MapFilename::Files(vec![
                        MapFile {
                            name: FixedStr::new(b"tiny.lvl"),
                            checksum: checksum::crc32(&map),
                            size: 0,
                        },
                        MapFile {
                            name: FixedStr::new(b"art.lvz"),
                            checksum: checksum::crc32(LVZ),
                            size: LVZ.len() as u32 + 17,
                        },
                    ])
                    .encode(o)
                });
                send(server, &|o| EnteringArena {}.encode(o));
                send(server, &|o| {
                    Security {
                        green_seed: 7,
                        door_seed: 9,
                        timestamp: 0,
                        key: KEY,
                    }
                    .encode(o)
                });
            }
            C2SPacket::MapRequest(r) => {
                let index = r.index.unwrap_or(0);
                self.requests.push(index);
                let mut p = Vec::new();
                match index {
                    0 => MapData {
                        name: FixedStr::new(b"tiny.lvl"),
                        data: zlib(&map_bytes()),
                    },
                    _ => MapData {
                        name: FixedStr::new(b"art.lvz"),
                        data: LVZ.to_vec(),
                    },
                }
                .encode(&mut p);
                server.connection_mut(&ADDR).unwrap().send_sized(p);
            }
            C2SPacket::NewsRequest(_) => {
                self.asked_for_news = true;
                let mut p = Vec::new();
                IncomingFile {
                    name: FixedStr::default(),
                    data: zlib(NEWS),
                }
                .encode(&mut p);
                server.connection_mut(&ADDR).unwrap().send_sized(p);
            }
            C2SPacket::SecurityResponse(r) => {
                self.security_len = Some(pkt.len());
                self.security = Some(r);
            }
            C2SPacket::Position(p) => self.positions.push(p),
            C2SPacket::TakeGreen(g) => {
                self.greens.push((g.x, g.y, g.prize));
                // Tell the client someone else took one too.
                let other = Green {
                    time: g.time,
                    x: 40,
                    y: 41,
                    prize: 3,
                    pid: 9,
                };
                send(server, &|o| other.encode(o));
            }
            C2SPacket::Chat(c) => {
                let text = String::from_utf8_lossy(&c.0.text).into_owned();
                self.chats.push(text.clone());
                let reply = S2CChat(ChatBody {
                    kind: chat_type::PUBLIC,
                    sound: 0,
                    pid: 9,
                    text: b"hi tester".to_vec(),
                });
                send(server, &|o| reply.encode(o));
            }
            _ => {}
        }
    }
}

/// One 10 ms step of a session talking to a scripted zone, returning what the
/// session reported.
fn step(
    client: &mut Session,
    server: &mut Server<u32>,
    zone: &mut Zone,
    now: &mut u64,
) -> Vec<SessionEvent> {
    *now += 10;
    client.tick(*now);
    while let Some(d) = client.poll_transmit() {
        server.handle_datagram(*now, ADDR, &d);
    }
    server.tick(*now);
    while let Some((_, ev)) = server.poll_event() {
        match ev {
            Event::Packet(p) => zone.handle(server, &p),
            Event::Disconnected(_) => zone.disconnected = true,
            _ => {}
        }
    }
    while let Some((_, d)) = server.poll_transmit() {
        client.handle_datagram(*now, &d);
    }
    std::iter::from_fn(|| client.poll_event()).collect()
}

fn vie_server() -> Server<u32> {
    let mut server = Server::new(Config::server());
    server.add_acceptor(Box::new(VieAcceptor::default()));
    server
}

/// A zone that does not know the name offers to create it, and the session
/// asks rather than answering: the first login goes out with the "new user"
/// byte clear, the offer is reported, and **the connection stays up** for the
/// answer. The yes is the same login again on the same connection with the
/// byte set (byte 1 of the packet, mervbot's `generatePassword` in
/// `clientprot.cpp`), and the zone then lets the player in.
#[test]
fn an_unknown_name_is_offered_and_created_on_the_same_connection() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "newbie".into(),
        password: "pw".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xBEEF);
    let mut zone = Zone {
        names: Names::AskFirst,
        ..Default::default()
    };

    let mut offered = None;
    for _ in 0..300 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            assert!(
                !matches!(ev, SessionEvent::LoginFailed { .. }),
                "an unknown name is an offer, not a refusal: {ev:?}"
            );
            if let SessionEvent::NewUserRequired { name, .. } = ev {
                offered = Some(name);
            }
        }
        if offered.is_some() {
            break;
        }
    }
    assert_eq!(
        offered.as_deref(),
        Some("newbie"),
        "the offer carries the name"
    );
    assert_eq!(zone.logins, [0], "the first login does not ask to create");
    assert!(client.new_user_offered());

    // Nothing more goes out while the player decides, however long that is.
    for _ in 0..100 {
        step(&mut client, &mut server, &mut zone, &mut now);
    }
    assert_eq!(zone.logins, [0]);
    assert_eq!(client.state(), State::LoggingIn, "still connected");

    assert!(client.create_account());
    assert!(!client.create_account(), "one yes per offer");
    let mut logged_in = false;
    for _ in 0..300 {
        logged_in |= step(&mut client, &mut server, &mut zone, &mut now)
            .iter()
            .any(|e| matches!(e, SessionEvent::LoggedIn));
        if logged_in {
            break;
        }
    }
    assert!(logged_in);
    assert_eq!(zone.logins, [0, 1], "the same connection, asking to create");

    // Both logins carry the password as typed, and this computer's machine id
    // and timezone bias. The second is what the zone stores as the new name's
    // password, so it must be exactly what the player will type next time.
    let cfg = client.config();
    let mut typed = [0u8; 32];
    typed[..2].copy_from_slice(b"pw");
    for (i, (password, machine_id, bias)) in zone.login_fields.iter().enumerate() {
        assert_eq!(password[..], typed[..], "login {i}: the password as typed");
        assert_eq!(*machine_id, cfg.machine_id, "login {i}: the machine id");
        assert_eq!(*bias, cfg.timezone_bias, "login {i}: the timezone bias");
    }
    assert_eq!(zone.login_fields.len(), 2);
    assert_eq!(cfg.machine_id, oss_session::machine::machine_id(None));
    assert_eq!(cfg.timezone_bias, oss_session::machine::timezone_bias());
}

/// `SessionConfig::new_user` answers the offer by itself, for scripts and the
/// bot. It still waits to be told the name is new: it can never create an
/// account the zone did not first say was unknown.
#[test]
fn new_user_says_yes_by_itself_but_only_when_asked() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "newbie".into(),
        new_user: true,
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xBEEF);
    let mut zone = Zone {
        names: Names::AskFirst,
        ..Default::default()
    };
    let mut events = Vec::new();
    for _ in 0..400 {
        events.extend(step(&mut client, &mut server, &mut zone, &mut now));
        if events.iter().any(|e| matches!(e, SessionEvent::LoggedIn)) {
            break;
        }
    }
    assert_eq!(zone.got_login.as_deref(), Some("newbie"));
    assert_eq!(zone.logins, [0, 1]);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SessionEvent::NewUserRequired { .. })),
        "nobody is asked"
    );

    // And a known name is never asked to be created.
    let mut client = Session::new(
        SessionConfig {
            name: "known".into(),
            new_user: true,
            want_lvz: true,
            ..Default::default()
        },
        now,
        0xBEEF,
    );
    let mut server = vie_server();
    let mut zone = Zone::default();
    for _ in 0..300 {
        step(&mut client, &mut server, &mut zone, &mut now);
        if zone.go_arenas > 0 {
            break;
        }
    }
    assert_eq!(zone.logins, [0]);
}

/// A zone that answers "unknown name" to the login that asked it to create the
/// name is refusing, not offering again. Without this guard the session would
/// resend for as long as the zone kept answering.
#[test]
fn a_second_unknown_name_answer_is_a_refusal_not_a_loop() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "newbie".into(),
        new_user: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xBEEF);
    let mut zone = Zone {
        names: Names::NeverCreate,
        ..Default::default()
    };
    let mut failed = None;
    for _ in 0..600 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            if let SessionEvent::LoginFailed { code, message, .. } = ev {
                failed = Some((code, message));
            }
        }
    }
    let (code, message) = failed.expect("refused");
    assert_eq!(code, 0x01);
    assert!(!message.contains("--"), "no command line in it: {message}");
    assert_eq!(zone.logins, [0, 1], "asked once, and no more");
}

/// A zone that wants the registration form says so in the login reply. The
/// session reports it and holds the arena request until it is answered; the
/// form that goes out is the full 766 bytes with every answer in its own
/// field, and nothing about the computer.
#[test]
fn a_zone_that_asks_for_the_form_gets_it_before_the_arena() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "newbie".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xBEEF);
    let mut zone = Zone {
        demo_data: 1,
        ..Default::default()
    };
    let mut wanted = false;
    for _ in 0..300 {
        wanted |= step(&mut client, &mut server, &mut zone, &mut now)
            .iter()
            .any(|e| matches!(e, SessionEvent::RegistrationWanted));
        if wanted {
            break;
        }
    }
    assert!(wanted);
    assert!(client.registration_wanted());
    for _ in 0..100 {
        step(&mut client, &mut server, &mut zone, &mut now);
    }
    assert_eq!(zone.go_arenas, 0, "the arena waits for the form");

    let form = oss_session::RegistrationForm {
        real_name: "  Ada Lovelace ".into(),
        email: "ada@example.org".into(),
        city: "London".into(),
        state: "England".into(),
        age: 36,
        from_home: true,
        from_work: false,
        from_school: true,
        sex: Some(oss_session::Sex::Female),
    };
    assert!(client.send_registration(&form));
    assert!(!client.send_registration(&form), "one form only");
    for _ in 0..300 {
        step(&mut client, &mut server, &mut zone, &mut now);
        if zone.go_arenas > 0 {
            break;
        }
    }
    let (form, len) = zone.registration.expect("the form arrived");
    assert_eq!(len, oss_proto::c2s::Registration::LEN);
    assert_eq!(form.real_name.to_str(), Some("Ada Lovelace"));
    assert_eq!(form.email.to_str(), Some("ada@example.org"));
    assert_eq!(form.city.to_str(), Some("London"));
    assert_eq!(form.state.to_str(), Some("England"));
    assert_eq!(form.age, 36);
    assert_eq!(
        (form.from_home, form.from_work, form.from_school),
        (1, 0, 1)
    );
    assert_eq!(form.sex, b'F');
    assert_eq!(form.processor, 0);
    assert!(form.win_owner.to_str().is_none_or(str::is_empty));
    assert!(form.win_org.to_str().is_none_or(str::is_empty));
    assert!(
        form.hardware
            .iter()
            .all(|h| h.to_str().is_none_or(str::is_empty))
    );
    assert_eq!(zone.go_arenas, 1, "then the arena");
}

/// A form with only the e-mail filled in -- all Continuum requires -- goes
/// out with every other answer as not given. Sex unchosen is a 0 byte, not
/// `M` or `F`, so the zone is told nothing the player did not choose.
#[test]
fn a_form_with_only_an_email_sends_the_rest_as_not_given() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xBEEF);
    let mut zone = Zone {
        demo_data: 1,
        ..Default::default()
    };
    for _ in 0..300 {
        if step(&mut client, &mut server, &mut zone, &mut now)
            .iter()
            .any(|e| matches!(e, SessionEvent::RegistrationWanted))
        {
            break;
        }
    }
    assert!(client.send_registration(&oss_session::RegistrationForm {
        real_name: String::new(),
        email: "ada@example.org".into(),
        city: String::new(),
        state: String::new(),
        age: 0,
        from_home: false,
        from_work: false,
        from_school: false,
        sex: None,
    }));
    for _ in 0..300 {
        step(&mut client, &mut server, &mut zone, &mut now);
        if zone.registration.is_some() {
            break;
        }
    }
    let (form, _) = zone.registration.expect("the form arrived");
    assert_eq!(form.email.to_str(), Some("ada@example.org"));
    assert_eq!(form.sex, 0, "no sex chosen, none claimed");
    assert_eq!(form.age, 0);
    assert_eq!(
        (form.from_home, form.from_work, form.from_school),
        (0, 0, 0)
    );
    assert!(form.real_name.to_str().is_none_or(str::is_empty));
}

/// Disconnecting at the form -- the graphical client's other way out of it,
/// as Continuum's -- tells the zone, and sends neither the form nor an arena
/// request.
#[test]
fn disconnecting_at_the_form_sends_nothing_more() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xBEEF);
    let mut zone = Zone {
        demo_data: 1,
        ..Default::default()
    };
    for _ in 0..300 {
        if step(&mut client, &mut server, &mut zone, &mut now)
            .iter()
            .any(|e| matches!(e, SessionEvent::RegistrationWanted))
        {
            break;
        }
    }
    assert!(client.registration_wanted());
    client.disconnect();
    assert!(!client.registration_wanted(), "nothing is waiting any more");
    for _ in 0..300 {
        step(&mut client, &mut server, &mut zone, &mut now);
        if zone.disconnected {
            break;
        }
    }
    assert!(zone.disconnected, "the zone was told");
    assert!(zone.registration.is_none(), "no form sent");
    assert_eq!(zone.go_arenas, 0, "and no arena asked for");
}

/// Skipping sends no form and still enters; a zone that does not ask is never
/// sent one, and the session never stops to ask.
#[test]
fn skipping_the_form_or_not_being_asked_sends_none() {
    for (demo_data, skip) in [(1, true), (0, false)] {
        let mut now = 1_000u64;
        let mut server = vie_server();
        let cfg = SessionConfig {
            want_lvz: true,
            ..Default::default()
        };
        let mut client = Session::new(cfg, now, 0xBEEF);
        let mut zone = Zone {
            demo_data,
            ..Default::default()
        };
        let mut asked = false;
        for _ in 0..400 {
            let now_asked = step(&mut client, &mut server, &mut zone, &mut now)
                .iter()
                .any(|e| matches!(e, SessionEvent::RegistrationWanted));
            asked |= now_asked;
            if now_asked && skip {
                assert!(client.skip_registration());
            }
            if zone.go_arenas > 0 {
                break;
            }
        }
        assert_eq!(asked, demo_data != 0);
        assert!(zone.registration.is_none(), "no form sent");
        assert_eq!(zone.go_arenas, 1);
    }
}

/// A stand-in for the private Continuum side: it answers in the Continuum *shape*
/// without any Continuum arithmetic, so the session's plumbing can be exercised here
/// while the real implementation stays out of this repository.
#[derive(Debug)]
struct StubContinuum;

impl oss_session::ClientProfile for StubContinuum {
    fn login(&self) -> oss_session::LoginForm {
        oss_session::LoginForm::continuum(40, [0xAB; 64])
    }
    fn security(&self, c: oss_session::SecurityChallenge) -> oss_session::SecurityAnswer {
        oss_session::SecurityAnswer {
            exe_checksum: c.key ^ 0x5555_5555,
            continuum: Some((-3, c.map_crc32)),
        }
    }
}

/// The defect this guards: `send_login` and `answer_security` used to hardcode the
/// SubSpace forms, so a session using a Continuum cipher sent a 101-byte login that
/// an ASSS zone drops before authentication (`core.c` `PLogin`: the length is checked
/// against the client type the *encryption* chose, not against the type byte, and
/// `CFG_RELAX_LENGTH_CHECKS` only relaxes it to `< 165`).
///
/// Both packets now come from the profile, which is what a private implementation
/// plugs into. Nothing Continuum-era is needed to test that the plumbing reaches the
/// wire — only that the shapes are right.
#[test]
fn a_continuum_profile_reaches_the_wire_in_the_continuum_forms() {
    let mut now = 1_000u64;
    let mut server = Server::new(Config::server());
    server.add_acceptor(Box::new(VieAcceptor::default()));
    let cfg = SessionConfig {
        name: "contish".into(),
        password: "pw".into(),
        want_lvz: true,
        client: std::sync::Arc::new(StubContinuum),
        ..Default::default()
    };
    // Note the pairing: a Continuum profile over the VIE acceptor, because this
    // repository has no Continuum cipher and never will. The session logs an error
    // about exactly that -- `login_form_mismatch` -- and sends anyway, which is why
    // that check logs rather than asserting. A `debug_assert!` there would fail this
    // test, which is the only test that can exercise the Continuum forms at all.
    let mut client = Session::new(cfg, now, 0xBEEF);
    let mut zone = Zone::default();

    for _ in 0..2000 {
        now += 10;
        client.tick(now);
        while let Some(d) = client.poll_transmit() {
            server.handle_datagram(now, ADDR, &d);
        }
        server.tick(now);
        while let Some((_, ev)) = server.poll_event() {
            if let Event::Packet(p) = ev {
                zone.handle(&mut server, &p);
            }
        }
        while let Some((_, d)) = server.poll_transmit() {
            client.handle_datagram(now, &d);
        }
        while let Some(ev) = client.poll_event() {
            match &ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::FilesListed(files) => {
                    for f in files {
                        client.download_file(&f.name);
                    }
                }
                _ => {}
            }
        }
        if zone.security.is_some() {
            break;
        }
    }

    assert_eq!(zone.got_login.as_deref(), Some("contish"));
    assert_eq!(
        zone.login_wire,
        Some((oss_proto::c2s::Login::CONT_LEN, 0x24, 40)),
        "165 bytes, type 0x24, version 40 -- LEN_LOGINPACKET_CONT"
    );

    let sec = zone.security.expect("security response");
    assert_eq!(sec.exe_checksum, KEY ^ 0x5555_5555, "from the profile");
    let level = oss_formats::Level::parse(&map_bytes()).unwrap();
    let crc = checksum::map_crc32(level.tile_grid().cells());
    assert_eq!(
        sec.continuum,
        Some((-3, Some(crc))),
        "the session hands the profile the map CRC it computed, and sends the trailer"
    );
    assert!(
        oss_proto::c2s::SecurityResponse::is_continuum_len(zone.security_len.unwrap()),
        "a length a Continuum zone accepts, not the 40-byte SubSpace one"
    );
    // The parts that do not depend on the client are still the session's own work.
    assert_eq!(
        sec.settings_checksum,
        checksum::settings_checksum(KEY, &zone.settings)
    );
}

#[test]
fn logs_in_enters_arena_downloads_map_and_plays() {
    let mut now = 1_000u64;
    let mut server = Server::new(Config::server());
    server.add_acceptor(Box::new(VieAcceptor::default()));
    let cfg = SessionConfig {
        name: "tester".into(),
        password: "pw".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xBEEF);
    // Record the whole visit into memory, to play it back afterwards.
    let recording = Shared::default();
    client.record_to(
        Recorder::new(Box::new(recording.clone()), now, &[("player", "tester")]).unwrap(),
        now,
    );
    let mut zone = Zone::default();
    let mut events = Vec::new();
    let mut map_ready = false;
    let mut sent_chat = false;

    for _ in 0..2000 {
        now += 10;
        client.tick(now);
        while let Some(d) = client.poll_transmit() {
            server.handle_datagram(now, ADDR, &d);
        }
        server.tick(now);
        while let Some((_, ev)) = server.poll_event() {
            if let Event::Packet(p) = ev {
                zone.handle(&mut server, &p);
            }
        }
        while let Some((_, d)) = server.poll_transmit() {
            client.handle_datagram(now, &d);
        }
        while let Some(ev) = client.poll_event() {
            match &ev {
                SessionEvent::LoggedIn => {
                    // Continuum asks for the news when its checksum differs from
                    // the copy it kept; a matching copy means no request at all.
                    assert_eq!(client.news_checksum(), checksum::crc32(NEWS));
                    client.request_news_if_new(Some(b"stale news"));
                }
                SessionEvent::MapNeeded { name, .. } => {
                    assert_eq!(name, "tiny.lvl");
                    assert!(
                        !client.use_cached_map(b"stale"),
                        "wrong CRC must be rejected"
                    );
                    client.download_map();
                }
                SessionEvent::FilesListed(files) => {
                    assert_eq!(files.len(), 1);
                    assert_eq!((files[0].index, files[0].name.as_str()), (1, "art.lvz"));
                    assert!(!client.use_cached_file("art.lvz", b"stale"));
                    client.download_file("art.lvz");
                }
                SessionEvent::MapReady {
                    data, downloaded, ..
                } => {
                    assert!(downloaded);
                    assert_eq!(data, &map_bytes());
                    map_ready = true;
                }
                _ => {}
            }
            events.push(ev);
        }
        if client.state() == State::Playing && client.position_due(now) {
            let pos = OwnPosition {
                x: 8200,
                y: 8100,
                x_speed: 50,
                rotation: 10,
                energy: 1000,
                ..Default::default()
            };
            client.send_position(now, &pos);
        }
        if client.state() == State::Playing && !sent_chat {
            client.send_chat(chat_type::PUBLIC, 0, "hello zone");
            client.send_take_green(now, 512, 513, -7);
            sent_chat = true;
        }
        if zone.positions.len() >= 3
            && events
                .iter()
                .any(|e| matches!(e, SessionEvent::Chat { .. }))
            && events
                .iter()
                .any(|e| matches!(e, SessionEvent::GreenTaken { .. }))
        {
            break;
        }
    }

    assert_eq!(zone.got_login.as_deref(), Some("tester"));
    assert_eq!(
        zone.login_flags,
        Some(0),
        "an ordinary login does not ask the zone to create the account"
    );
    // ASSS drops a login whose length does not match the client type its encryption
    // chose: core.c's PLogin, LEN_LOGINPACKET_VIE.
    assert_eq!(
        zone.login_wire,
        Some((oss_proto::c2s::Login::VIE_LEN, 0x09, 134)),
        "the default profile is a SubSpace client"
    );
    assert_eq!(
        zone.security_len,
        Some(oss_proto::c2s::SecurityResponse::VIE_LEN),
        "and answers the security check in the SubSpace form"
    );
    assert!(zone.asked_for_news, "the news request went out");
    let news = events.iter().find_map(|e| match e {
        SessionEvent::News(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(
        news.as_deref(),
        Some(String::from_utf8_lossy(NEWS).as_ref())
    );
    assert!(map_ready);
    assert_eq!(client.state(), State::Playing);
    assert_eq!(client.pid(), Some(5));
    assert_eq!(client.player(9).map(|p| p.name.as_str()), Some("other"));
    assert!(events.iter().any(|e| matches!(
        e,
        SessionEvent::Seeds {
            green_seed: 7,
            door_seed: 9,
            ..
        }
    )));

    let sec = zone.security.expect("security response");
    assert_eq!(
        sec.settings_checksum,
        checksum::settings_checksum(KEY, &zone.settings)
    );
    // A real SubSpace 1.34 client leaves this at zero (measured 2026-11-13 against
    // the 1998 binary); the settings and map checksums either side of it are the
    // keyed ones it really does send.
    assert_eq!(sec.exe_checksum, 0);
    let level = oss_formats::Level::parse(&map_bytes()).unwrap();
    let grid = level.tile_grid();
    assert_eq!(
        sec.map_checksum,
        checksum::map_checksum(KEY, |x, y| grid.get(x as u32, y as u32))
    );

    assert!(zone.positions.len() >= 3);
    let p = &zone.positions[0];
    assert_eq!((p.x, p.y, p.x_speed, p.rotation), (8200, 8100, 50, 10));
    // Timestamps strictly increase.
    assert!(
        zone.positions
            .windows(2)
            .all(|w| (w[1].time.wrapping_sub(w[0].time) as i32) > 0)
    );
    assert_eq!(zone.chats, vec!["hello zone".to_string()]);
    // The map first, then the LVZ, one transfer at a time.
    assert_eq!(zone.requests, vec![0, 1]);
    assert!(!client.downloads_pending());
    assert!(events.iter().any(|e| matches!(
        e,
        SessionEvent::FileReady { name, data, downloaded: true } if name == "art.lvz" && data == LVZ
    )));
    assert_eq!(zone.greens, vec![(512, 513, -7)]);
    assert!(events.contains(&SessionEvent::GreenTaken {
        pid: 9,
        x: 40,
        y: 41,
        prize: 3
    }));
    assert!(events.iter().any(|e| matches!(
        e,
        SessionEvent::Chat { pid: 9, name: Some(n), text, .. } if n == "other" && text == "hi tester"
    )));

    // Play the recording back: same arena, players, files and chat, and the
    // recorder's own movement shows up as position updates.
    client.flush(now);
    drop(client);
    let bytes = recording.0.lock().unwrap().clone();
    let mut player = ReplayPlayer::from_bytes(&bytes).unwrap();
    assert_eq!(player.replay.meta_value("player"), Some("tester"));
    assert_eq!(player.file("TINY.LVL"), Some(&map_bytes()[..]));
    assert_eq!(player.file("art.lvz"), Some(LVZ));
    let mut replayed = Session::playback(SessionConfig::default(), 0);
    let mut seen = Vec::new();
    let mut t = 0u32;
    while !player.finished() {
        t += 10;
        let due: Vec<_> = player.due(t).to_vec();
        for r in &due {
            replayed.feed(t as u64, r);
        }
        while let Some(ev) = replayed.poll_event() {
            if let SessionEvent::MapNeeded { name, .. } = &ev {
                assert!(replayed.use_cached_map(player.file(name).unwrap()));
            }
            if let SessionEvent::FilesListed(files) = &ev {
                for f in files {
                    assert!(replayed.use_cached_file(&f.name, player.file(&f.name).unwrap()));
                }
            }
            seen.push(ev);
        }
    }
    assert_eq!(replayed.state(), State::Playing);
    assert_eq!(replayed.pid(), Some(5));
    assert_eq!(replayed.player(9).map(|p| p.name.as_str()), Some("other"));
    assert!(
        seen.iter()
            .any(|e| matches!(e, SessionEvent::PlayerMoved { pid: 5, .. }))
    );
    assert_eq!(
        replayed.me().and_then(|p| p.position).map(|p| (p.x, p.y)),
        Some((8200, 8100))
    );
    assert!(seen.iter().any(|e| matches!(
        e,
        SessionEvent::Chat { pid: 9, text, .. } if text == "hi tester"
    )));
    // The replay's clock follows the recorded server time.
    assert!(replayed.server_ticks(t as u64) > 0);
}

/// A `Write` the test can read back after the session is gone.
#[derive(Clone, Default)]
struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn rejected_login_is_reported() {
    let mut now = 0u64;
    let mut server = Server::new(Config::server());
    server.add_acceptor(Box::new(VieAcceptor::default()));
    let mut client = Session::new(SessionConfig::default(), now, 1);
    let mut failed = None;
    for _ in 0..500 {
        now += 10;
        client.tick(now);
        while let Some(d) = client.poll_transmit() {
            server.handle_datagram(now, ADDR, &d);
        }
        server.tick(now);
        while let Some((_, ev)) = server.poll_event() {
            if let Event::Packet(p) = ev
                && p[0] == 0x09
            {
                let mut out = Vec::new();
                LoginResponse {
                    code: 2,
                    ..Default::default()
                }
                .encode(&mut out);
                server.send(&ADDR, &out, true);
            }
        }
        while let Some((_, d)) = server.poll_transmit() {
            client.handle_datagram(now, &d);
        }
        while let Some(ev) = client.poll_event() {
            if let SessionEvent::LoginFailed { message, .. } = ev {
                failed = Some(message);
            }
        }
        if failed.is_some() {
            break;
        }
    }
    assert!(
        failed.is_some_and(|m| m.starts_with("Wrong password")),
        "{failed:?}"
    );
}

/// A zone that answers the arena request with a redirect (S2C `0x3B`), as some
/// zones in the live list do: the session reports where to go and hangs up on
/// the first zone, instead of waiting for an arena that never comes. The login
/// to the zone it points at then carries the login id the redirect handed over,
/// and that one enters the arena as usual.
#[test]
fn a_redirect_is_followed_to_the_zone_it_names() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "tester".into(),
        password: "pw".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg.clone(), now, 0xBEEF);
    let mut zone = Zone {
        // 127.0.0.1 port 5001, arena "duel"; the address is written reversed.
        redirect: Some(oss_proto::s2c::Redirect {
            ip: [1, 0, 0, 127],
            port: 5001,
            arena_type: -3,
            arena: FixedStr::new(b"duel"),
            login_id: 0x55,
        }),
        ..Default::default()
    };

    let mut redirected = None;
    let mut playing = false;
    for _ in 0..300 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            match ev {
                SessionEvent::Redirected { .. } => redirected = Some(ev),
                SessionEvent::Playing => playing = true,
                _ => {}
            }
        }
        if client.state() == State::Closed {
            break;
        }
    }
    assert_eq!(
        redirected,
        Some(SessionEvent::Redirected {
            server: "127.0.0.1:5001".into(),
            arena: Some("duel".into()),
            login_id: 0x55,
        })
    );
    assert!(!playing, "the first zone has no arena to play in");
    assert_eq!(zone.go_arenas, 1);
    assert_eq!(client.state(), State::Closed, "hung up on the first zone");

    // The zone it names: an ordinary one, logged in with the id handed over.
    let mut server = vie_server();
    let mut zone = Zone::default();
    let mut client = Session::new(
        SessionConfig {
            redirect_id: 0x55,
            arena: Some("duel".into()),
            ..cfg
        },
        now,
        0xF00D,
    );
    let mut playing = false;
    for _ in 0..300 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            match ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::Playing => playing = true,
                _ => {}
            }
        }
        if playing {
            break;
        }
    }
    assert_eq!(zone.redirect_id, Some(0x55));
    assert!(playing, "the second zone's arena is entered");
}

/// The login advertises the features the session handles in the upper half of
/// `field444`, keeping 444 in the lower half; and the switch off sends the
/// plain 444 the original client sends.
#[test]
fn the_login_advertises_the_features_the_session_handles() {
    use oss_proto::c2s::client_features;

    assert_ne!(oss_session::SUPPORTED_CLIENT_FEATURES, 0);
    for (features, expected) in [
        (
            oss_session::SUPPORTED_CLIENT_FEATURES,
            (u32::from(client_features::BATCH_POSITIONS) << 16 | 444) as i32,
        ),
        (0, 444),
    ] {
        let mut now = 1_000u64;
        let mut server = vie_server();
        let mut zone = Zone::default();
        let cfg = SessionConfig {
            name: "featured".into(),
            client_features: features,
            ..Default::default()
        };
        let mut client = Session::new(cfg, now, 0xFEA7);
        for _ in 0..400 {
            let events = step(&mut client, &mut server, &mut zone, &mut now);
            if events.iter().any(|e| matches!(e, SessionEvent::LoggedIn)) {
                break;
            }
        }
        assert_eq!(zone.field444, Some(expected), "features {features:#x}");
        let login = oss_proto::c2s::Login {
            field444: expected,
            ..oss_proto::c2s::Login::default()
        };
        assert_eq!(login.client_features(), features);
    }
}

/// A `CAPS` goes out once, right after the login is accepted, offering the
/// extension protocol and nothing the session does not implement; a zone that
/// answers gets an `ExtGranted`. With extensions switched off, nothing is
/// sent, and a zone that never answers leaves the session playing as before.
#[test]
fn caps_follows_the_login_and_a_valid_ack_turns_extensions_on() {
    use oss_proto::ext::{Capabilities, Message};

    for (extensions, answer) in [
        (Some(Capabilities::default()), true),
        (Some(Capabilities::default()), false),
        (None, false),
    ] {
        let mut now = 1_000u64;
        let mut server = vie_server();
        // CAPS_ACK granting nothing and listing no packs
        // (spec vector `decode-caps-ack-minimal`).
        let mut zone = Zone {
            caps_ack: answer.then(|| {
                vec![
                    0x40, 0x01, 0x02, 0x00, 0xFF, 0xFF, 0x03, 0x00, 0x01, 0x00, 0x00,
                ]
            }),
            ..Default::default()
        };
        let cfg = SessionConfig {
            name: "extended".into(),
            want_lvz: true,
            extensions: extensions.clone(),
            ..Default::default()
        };
        let mut client = Session::new(cfg, now, 0xE87);
        let mut events = Vec::new();
        let mut playing = false;
        for _ in 0..400 {
            for ev in step(&mut client, &mut server, &mut zone, &mut now) {
                match ev {
                    SessionEvent::MapNeeded { .. } => client.download_map(),
                    SessionEvent::Playing => playing = true,
                    _ => {}
                }
                events.push(ev);
            }
            if playing {
                break;
            }
        }
        assert!(playing, "{extensions:?}/{answer}: plays either way");
        let offers: Vec<_> = zone
            .ext
            .iter()
            .filter_map(|f| match &f.message {
                Message::Caps(c) => Some(c.clone()),
                _ => None,
            })
            .collect();
        match &extensions {
            Some(caps) => {
                assert_eq!(offers.len(), 1, "one CAPS");
                assert_eq!(offers[0].ext_protocol, oss_proto::ext::PROTO);
                assert_eq!(&offers[0].caps, caps);
                assert!(offers[0].packs.is_empty());
            }
            None => assert!(zone.ext.is_empty(), "no CAPS when switched off"),
        }
        let granted = events
            .iter()
            .filter(|e| matches!(e, SessionEvent::ExtGranted { .. }))
            .count();
        assert_eq!(granted, usize::from(answer), "{extensions:?}/{answer}");
    }
}

fn pack_fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/vectors/pack-format/fixtures")
            .join(name),
    )
    .unwrap()
}

/// A CAPS_ACK listing one required pack with this archive hash.
fn ack_listing(sha256: [u8; 32]) -> Vec<u8> {
    use oss_proto::ext::{AckPack, Capabilities, CapsAck, Frame, Message, PackEntry, Via};
    Frame::control(Message::CapsAck(CapsAck {
        ext_protocol: 1,
        caps: Capabilities::default(),
        packs: vec![AckPack {
            pack: PackEntry {
                id: "example.voice-menu".into(),
                version: [1, 0, 0],
                sha256,
            },
            required: true,
            signature: None,
            pack_idx: 0,
        }],
    }))
    .encode(Via::DATAGRAM)
    .unwrap()
}

/// Logs in and plays against `zone` with `cache`, returning the pack events.
fn visit_with_packs(zone: &mut Zone, cache: &std::path::Path) -> Vec<SessionEvent> {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "packed".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0x9AC);
    client.set_pack_cache(Some(oss_session::pack::PackCache::new(cache)));
    let mut packs = Vec::new();
    let mut playing = false;
    for _ in 0..600 {
        for ev in step(&mut client, &mut server, zone, &mut now) {
            match ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::Playing => playing = true,
                SessionEvent::PackReady { .. } | SessionEvent::PackFailed { .. } => packs.push(ev),
                _ => {}
            }
        }
        if playing && !packs.is_empty() {
            break;
        }
    }
    assert!(playing, "the player flies whatever happens to the pack");
    assert_eq!(client.state(), State::Playing);
    packs
}

/// A zone that never answers a `PACK_WANT` but is still sending a sized
/// transfer (here the news file, 50 s after the request) keeps the request
/// waiting: the transfer's slices reach the session through its network
/// events and restart the quiet period. Only 60 s after the last slice does
/// the session give up, with the reason the player is shown.
#[test]
fn a_sized_transfer_from_the_zone_keeps_an_unanswered_pack_want_waiting() {
    use oss_session::PACK_WANT_QUIET_MS;
    let sha = [0x5A; 32];
    let mut zone = Zone {
        caps_ack: Some(ack_listing(sha)),
        silent_pack_wants: true,
        ..Default::default()
    };
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "patient".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0x9AD);
    let mut failed = Vec::new();
    let mut asked_at = None;
    let mut slice_at = None;
    while now < 1_000 + 3 * PACK_WANT_QUIET_MS {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            match ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::PackFailed { reason, .. } => failed.push((now, reason)),
                _ => {}
            }
        }
        if asked_at.is_none() && !zone.pack_wants.is_empty() {
            asked_at = Some(now);
        }
        if let Some(asked) = asked_at
            && slice_at.is_none()
            && now >= asked + PACK_WANT_QUIET_MS - 10_000
        {
            let mut p = Vec::new();
            IncomingFile {
                name: FixedStr::default(),
                data: zlib(NEWS),
            }
            .encode(&mut p);
            server.connection_mut(&ADDR).unwrap().send_sized(p);
            slice_at = Some(now);
        }
        if !failed.is_empty() {
            break;
        }
    }
    let asked = asked_at.expect("the pack was asked for");
    let slice = slice_at.expect("the transfer was sent");
    assert_eq!(zone.pack_wants, [sha], "asked once");
    let [(when, reason)] = &failed[..] else {
        panic!("one give-up: {failed:?}");
    };
    assert!(
        *when >= slice + PACK_WANT_QUIET_MS,
        "given up too early: {} ms after the request but only {} ms after the transfer",
        when - asked,
        when - slice
    );
    assert!(
        *when < slice + PACK_WANT_QUIET_MS + 1_000,
        "given up soon after the quiet period"
    );
    assert!(reason.contains("did not answer"), "{reason}");
    assert_eq!(client.state(), State::Playing, "the player kept flying");
}

/// The first visit downloads the pack over a sized transfer, checks it and
/// caches it; the next visit finds it in the cache and asks for nothing.
#[test]
fn a_pack_is_downloaded_once_then_comes_from_the_cache() {
    let cache = std::env::temp_dir().join(format!("oss-pack-flow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let zip = pack_fixture("voice-menu.zip");
    let sha = oss_session::pack::sha256(&zip);

    let mut zone = Zone {
        caps_ack: Some(ack_listing(sha)),
        pack_archives: vec![(sha, zip.clone())],
        ..Default::default()
    };
    let first = visit_with_packs(&mut zone, &cache);
    assert_eq!(zone.pack_wants, [sha], "a miss asks once");
    match &first[..] {
        [
            SessionEvent::PackReady {
                pack,
                cached: false,
                listing,
            },
        ] => {
            assert_eq!(pack.manifest.pack_id, "example.voice-menu");
            assert_eq!(pack.entry.as_deref(), Some("scripts/main.lua"));
            assert_eq!(listing.pack.sha256, sha);
        }
        other => panic!("{other:?}"),
    }
    assert!(cache.join(oss_session::pack::PackCache::key(&sha)).exists());

    let mut zone = Zone {
        caps_ack: Some(ack_listing(sha)),
        pack_archives: vec![(sha, zip)],
        ..Default::default()
    };
    let second = visit_with_packs(&mut zone, &cache);
    assert_eq!(listed_packs(&zone), [sha], "CAPS lists the cached pack");
    assert!(zone.pack_wants.is_empty(), "a hit asks for nothing");
    assert!(matches!(
        &second[..],
        [SessionEvent::PackReady { cached: true, .. }]
    ));
    let _ = std::fs::remove_dir_all(&cache);
}

/// A CAPS_ACK listing one pack with this archive hash, required or not.
fn ack_listing_as(sha256: [u8; 32], required: bool) -> Vec<u8> {
    use oss_proto::ext::{AckPack, Capabilities, CapsAck, Frame, Message, PackEntry, Via};
    Frame::control(Message::CapsAck(CapsAck {
        ext_protocol: 1,
        caps: Capabilities::default(),
        packs: vec![AckPack {
            pack: PackEntry {
                id: "example.voice-menu".into(),
                version: [1, 0, 0],
                sha256,
            },
            required,
            signature: None,
            pack_idx: 0,
        }],
    }))
    .encode(Via::DATAGRAM)
    .unwrap()
}

/// Plays a session with fetching off against a zone listing one pack the
/// session also holds in its cache. Returns the zone, whether the
/// extensions were granted, and the pack events.
fn visit_fetching_nothing(required: bool) -> (Zone, bool, Vec<SessionEvent>) {
    let cache =
        std::env::temp_dir().join(format!("oss-pack-off-{}-{required}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let zip = pack_fixture("voice-menu.zip");
    let sha = oss_session::pack::sha256(&zip);
    oss_session::pack::PackCache::new(&cache)
        .store(&sha, &zip)
        .unwrap();
    let mut zone = Zone {
        caps_ack: Some(ack_listing_as(sha, required)),
        pack_archives: vec![(sha, zip)],
        ..Default::default()
    };
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "packless".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0x9AD);
    client.set_pack_cache(Some(oss_session::pack::PackCache::new(&cache)));
    client.set_fetch_packs(false);
    let (mut playing, mut granted, mut packs) = (false, false, Vec::new());
    for _ in 0..600 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            match ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::Playing => playing = true,
                SessionEvent::ExtGranted { .. } => granted = true,
                SessionEvent::PackReady { .. } | SessionEvent::PackFailed { .. } => packs.push(ev),
                _ => {}
            }
        }
    }
    assert!(playing);
    let _ = std::fs::remove_dir_all(&cache);
    (zone, granted, packs)
}

/// With fetching off, the CAPS lists no cached pack and asks for no
/// pack_list (so the zone never counts the session as holding a pack, or
/// waits for one to arrive), and the session asks for and loads nothing.
#[test]
fn a_session_that_fetches_no_packs_offers_none_and_asks_for_none() {
    let (zone, granted, packs) = visit_fetching_nothing(false);
    assert!(granted, "the extensions are still granted");
    let offers: Vec<_> = zone
        .ext
        .iter()
        .filter_map(|f| match &f.message {
            oss_proto::ext::Message::Caps(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(offers.len(), 1);
    assert!(offers[0].packs.is_empty(), "no cached pack listed");
    assert!(!offers[0].caps.pack_list, "no pack_list asked for");
    assert!(
        offers[0].caps.position_rate.is_some(),
        "movement still offered"
    );
    assert!(zone.pack_wants.is_empty(), "no PACK_WANT");
    assert!(
        packs.is_empty(),
        "an optional pack is skipped quietly: {packs:?}"
    );
}

/// A required listing the session won't fetch is reported at once, so the
/// program can say why an arena that needs it refuses it.
#[test]
fn a_session_that_fetches_no_packs_reports_a_required_one() {
    let (zone, _, packs) = visit_fetching_nothing(true);
    assert!(zone.pack_wants.is_empty(), "no PACK_WANT");
    match &packs[..] {
        [SessionEvent::PackFailed { listing, reason }] => {
            assert!(listing.required);
            assert!(reason.contains("runs no packs"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
}

/// The pack hashes the client's `CAPS` listed.
fn listed_packs(zone: &Zone) -> Vec<[u8; 32]> {
    let mut caps = zone.ext.iter().filter_map(|f| match &f.message {
        oss_proto::ext::Message::Caps(c) => Some(c),
        _ => None,
    });
    let c = caps.next().expect("a CAPS");
    assert!(caps.next().is_none(), "one CAPS");
    c.packs.iter().map(|p| p.sha256).collect()
}

/// A client that already holds the zone's required pack lists it in `CAPS`
/// (id, version and hash), then enters with it from the cache and downloads
/// nothing, even though the zone has never seen this client before.
#[test]
fn a_cached_required_pack_is_listed_and_entered_with_no_download() {
    let cache = std::env::temp_dir().join(format!("oss-pack-listed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let zip = pack_fixture("voice-menu.zip");
    let sha = oss_session::pack::sha256(&zip);
    let store = oss_session::pack::PackCache::new(&cache);
    store.store(&sha, &zip).unwrap();

    let mut zone = Zone {
        caps_ack: Some(ack_listing(sha)),
        // The zone would serve it, but must not be asked.
        pack_archives: vec![(sha, zip)],
        ..Default::default()
    };
    let events = visit_with_packs(&mut zone, &cache);
    let caps = zone
        .ext
        .iter()
        .find_map(|f| match &f.message {
            oss_proto::ext::Message::Caps(c) => Some(c.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        caps.packs,
        [oss_proto::ext::PackEntry {
            id: "example.voice-menu".into(),
            version: [1, 0, 0],
            sha256: sha,
        }]
    );
    assert!(zone.pack_wants.is_empty(), "no PACK_WANT");
    match &events[..] {
        [
            SessionEvent::PackReady {
                cached: true,
                listing,
                ..
            },
        ] => {
            assert_eq!(listing.pack.sha256, sha)
        }
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&cache);
}

/// A cached copy of the same pack at other bytes (an older release, say) is
/// still listed, but it is not what the zone wants: the client downloads the
/// listed archive and keeps both.
#[test]
fn a_stale_cached_pack_is_listed_and_the_offered_one_downloaded() {
    let cache = std::env::temp_dir().join(format!("oss-pack-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let old = pack_fixture("voice-menu-with-dirs.zip");
    let old_sha = oss_session::pack::sha256(&old);
    let new = pack_fixture("voice-menu.zip");
    let new_sha = oss_session::pack::sha256(&new);
    assert_ne!(old_sha, new_sha);
    let store = oss_session::pack::PackCache::new(&cache);
    store.store(&old_sha, &old).unwrap();

    let mut zone = Zone {
        caps_ack: Some(ack_listing(new_sha)),
        pack_archives: vec![(new_sha, new)],
        ..Default::default()
    };
    let events = visit_with_packs(&mut zone, &cache);
    assert_eq!(listed_packs(&zone), [old_sha], "the stale copy is listed");
    assert_eq!(zone.pack_wants, [new_sha], "the offered one is fetched");
    match &events[..] {
        [
            SessionEvent::PackReady {
                cached: false,
                listing,
                ..
            },
        ] => {
            assert_eq!(listing.pack.sha256, new_sha)
        }
        other => panic!("{other:?}"),
    }
    let kept = |sha: &[u8; 32]| cache.join(oss_session::pack::PackCache::key(sha)).exists();
    assert!(kept(&new_sha) && kept(&old_sha));
    let _ = std::fs::remove_dir_all(&cache);
}

/// The zone only knows what `CAPS` listed. A pack the client holds but did not
/// list (it did not fit in the frame, or arrived after `CAPS` went) is unknown
/// to the zone, so the client asks for it rather than assume.
#[test]
fn a_cached_pack_that_was_not_listed_is_asked_for() {
    let cache = std::env::temp_dir().join(format!("oss-pack-unlisted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let zip = pack_fixture("voice-menu.zip");
    let sha = oss_session::pack::sha256(&zip);

    let mut zone = Zone {
        caps_ack: Some(ack_listing(sha)),
        pack_archives: vec![(sha, zip.clone())],
        cache_after_caps: Some((cache.clone(), sha, zip)),
        ..Default::default()
    };
    let events = visit_with_packs(&mut zone, &cache);
    assert!(listed_packs(&zone).is_empty());
    assert_eq!(zone.pack_wants, [sha]);
    assert!(matches!(
        &events[..],
        [SessionEvent::PackReady { cached: false, .. }]
    ));
    let _ = std::fs::remove_dir_all(&cache);
}

/// An archive that does not match the hash it was listed under, one whose
/// files do not match its own `[files]`, and a pack the zone cannot send all
/// leave the pack inactive, cache nothing, and let the player fly on.
#[test]
fn a_bad_or_missing_pack_is_inactive_and_the_player_flies_on() {
    let cache = std::env::temp_dir().join(format!("oss-pack-bad-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let good = pack_fixture("voice-menu.zip");
    let listed = oss_session::pack::sha256(&good);
    let tampered = pack_fixture("hash-mismatch.zip");
    let tampered_sha = oss_session::pack::sha256(&tampered);

    for (sha, served, why) in [
        (
            listed,
            Some(pack_fixture("asset-only.zip")),
            "The pack's archive does not match the hash the zone listed for it.",
        ),
        (
            tampered_sha,
            Some(tampered.clone()),
            "sounds/clip3.wav does not match its hash in [files].",
        ),
        (
            listed,
            None,
            "The zone could not send this pack (it was not found).",
        ),
    ] {
        let mut zone = Zone {
            caps_ack: Some(ack_listing(sha)),
            pack_archives: served.into_iter().map(|z| (sha, z)).collect(),
            ..Default::default()
        };
        let events = visit_with_packs(&mut zone, &cache);
        match &events[..] {
            [SessionEvent::PackFailed { reason, .. }] => assert_eq!(reason, why),
            other => panic!("{other:?}"),
        }
        assert_eq!(zone.pack_wants, [sha], "asked once, not again");
        assert!(!cache.join(oss_session::pack::PackCache::key(&sha)).exists());
    }
    let _ = std::fs::remove_dir_all(&cache);
}

/// A pack's `DATA` goes out on its own granted `pack_idx`; an index the zone
/// did not list sends nothing.
#[test]
fn pack_data_goes_out_only_on_a_granted_pack_idx() {
    use oss_proto::ext::Message;
    let mut zone = Zone {
        caps_ack: Some(ack_listing([0x11; 32])),
        ..Default::default()
    };
    let mut now = 1_000u64;
    let mut server = vie_server();
    let cfg = SessionConfig {
        name: "sender".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0x5E4D);
    assert!(!client.send_ext_data(0, &[1]), "nothing before the grant");
    let mut granted = false;
    for _ in 0..600 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            match ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::ExtGranted { .. } => granted = true,
                _ => {}
            }
        }
        if granted {
            break;
        }
    }
    assert!(granted);
    assert!(client.send_ext_data(0, &[0x01, 0x02]));
    assert!(
        !client.send_ext_data(7, &[0x03]),
        "pack_idx 7 was not listed"
    );
    for _ in 0..20 {
        step(&mut client, &mut server, &mut zone, &mut now);
    }
    let data: Vec<_> = zone
        .ext
        .iter()
        .filter_map(|f| match &f.message {
            Message::Data(p) => Some((f.pack_idx, p.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(data, [(0, vec![0x01, 0x02])]);
}

/// The death report and a position that carries a weapon are urgent
/// reliables: when nothing comes back, `oss-net` sends them a second time 20 ms
/// after the first, well before any timeout, so a lost one does not hold up
/// what everyone sees. A chat (reliable) and a plain position (unreliable)
/// go out once in the same time.
#[test]
fn a_death_report_or_weapon_is_repeated_when_unacknowledged_and_a_chat_is_not() {
    let mut now = 1_000u64;
    let mut server = vie_server();
    let mut zone = Zone::default();
    let cfg = SessionConfig {
        name: "repeater".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0xDEAD);
    let mut logged_in = false;
    for _ in 0..400 {
        let events = step(&mut client, &mut server, &mut zone, &mut now);
        if events.iter().any(|e| matches!(e, SessionEvent::LoggedIn)) {
            logged_in = true;
            break;
        }
    }
    assert!(logged_in, "never logged in");
    // Before each send, let everything outstanding be acked; then cut the link
    // back to the client and count what it sends in the next 40 ms (inside the
    // first 60 ms timeout). The session sometimes sends something of its own
    // in that window (a time sync), which only ever adds, so each count is the
    // fewest of three tries.
    let mut sent_after = |send: &dyn Fn(&mut Session, u64)| {
        (0..3)
            .map(|_| {
                for _ in 0..30 {
                    step(&mut client, &mut server, &mut zone, &mut now);
                }
                send(&mut client, now);
                let mut n = 0;
                for _ in 0..4 {
                    client.tick(now);
                    while client.poll_transmit().is_some() {
                        n += 1;
                    }
                    now += 10;
                }
                n
            })
            .min()
            .unwrap()
    };
    let chat = sent_after(&|c, _| c.send_chat(chat_type::PUBLIC, 0, "gg"));
    let death = sent_after(&|c, _| c.send_death(3, 0));
    assert_eq!(death, chat + 1, "death {death} datagrams, chat {chat}");
    let plain = sent_after(&|c, now| c.send_position(now, &OwnPosition::default()));
    let weapon = sent_after(&|c, now| {
        let mut pos = OwnPosition::default();
        pos.weapon
            .set_kind(oss_proto::position::weapon_type::BULLET);
        c.send_position(now, &pos)
    });
    assert_eq!(
        weapon,
        plain + 1,
        "weapon {weapon} datagrams, plain {plain}"
    );
}

/// A `CAPS_ACK` granting `pack_list`, and the empty `PACK_LIST` after it.
fn pack_list_grant() -> (Vec<u8>, Vec<u8>) {
    use oss_proto::ext::{Capabilities, CapsAck, Frame, Message, PackList, Via};
    let ack = Frame::control(Message::CapsAck(CapsAck {
        ext_protocol: 1,
        caps: Capabilities {
            pack_list: true,
            ..Capabilities::default()
        },
        packs: vec![],
    }))
    .encode(Via::DATAGRAM)
    .unwrap();
    let list = Frame::control(Message::PackList(PackList {
        total: 0,
        packs: vec![],
    }))
    .encode(Via::DATAGRAM)
    .unwrap();
    (ack, list)
}

/// A `PACK_LIST_ADD` listing one required pack with this archive hash.
fn pack_list_add(sha256: [u8; 32]) -> Vec<u8> {
    use oss_proto::ext::{AckPack, Frame, Message, PackEntry, PackListAdd, Via};
    Frame::control(Message::PackListAdd(PackListAdd {
        packs: vec![AckPack {
            pack: PackEntry {
                id: "example.voice-menu".into(),
                version: [1, 0, 0],
                sha256,
            },
            required: true,
            signature: None,
            pack_idx: 0,
        }],
    }))
    .encode(Via::DATAGRAM)
    .unwrap()
}

/// Logs in and plays until in the arena; returns the session and the time.
fn play(zone: &mut Zone, server: &mut Server<u32>, cache: &std::path::Path) -> (Session, u64) {
    let mut now = 1_000u64;
    let cfg = SessionConfig {
        name: "online".into(),
        want_lvz: true,
        ..Default::default()
    };
    let mut client = Session::new(cfg, now, 0x9AD);
    client.set_pack_cache(Some(oss_session::pack::PackCache::new(cache)));
    for _ in 0..600 {
        let mut playing = false;
        for ev in step(&mut client, server, zone, &mut now) {
            match ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::Playing => playing = true,
                _ => {}
            }
        }
        if playing {
            return (client, now);
        }
    }
    panic!("never played");
}

/// A pack the zone installs while the player is online reaches them in the
/// same session: the catalogue update lists it, the client fetches it, and
/// their next arena change needs no reconnect. Without `pack_list` granted
/// the update is ignored and the session is classic.
#[test]
fn a_pack_added_mid_session_arrives_with_no_reconnect() {
    let cache = std::env::temp_dir().join(format!("oss-pack-add-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let zip = pack_fixture("voice-menu.zip");
    let sha = oss_session::pack::sha256(&zip);
    let (ack, list) = pack_list_grant();
    let mut zone = Zone {
        caps_ack: Some(ack),
        after_ack: vec![list],
        pack_archives: vec![(sha, zip.clone())],
        ..Default::default()
    };
    let mut server = vie_server();
    let (mut client, mut now) = play(&mut zone, &mut server, &cache);
    assert!(zone.pack_wants.is_empty(), "nothing listed at login");
    assert_eq!(zone.logins.len(), 1);
    // the zone installs a feature with this pack
    server.send(&ADDR, &pack_list_add(sha), true);
    let mut added = false;
    let mut ready = false;
    for _ in 0..600 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            match ev {
                SessionEvent::PacksAdded { packs } => {
                    assert_eq!(packs.len(), 1);
                    added = true;
                }
                SessionEvent::PackReady {
                    listing, cached, ..
                } => {
                    assert_eq!(listing.pack.sha256, sha);
                    assert!(!cached);
                    ready = true;
                }
                _ => {}
            }
        }
        if ready {
            break;
        }
    }
    assert!(added && ready, "added {added}, ready {ready}");
    assert_eq!(zone.pack_wants, [sha], "asked for once");
    // the next arena change, in the same connection
    client.change_arena("second");
    let mut again = false;
    for _ in 0..600 {
        for ev in step(&mut client, &mut server, &mut zone, &mut now) {
            match ev {
                SessionEvent::MapNeeded { .. } => client.download_map(),
                SessionEvent::Playing => again = true,
                _ => {}
            }
        }
        if again {
            break;
        }
    }
    assert!(again, "in the next arena");
    assert_eq!(zone.go_arenas, 2);
    assert_eq!(zone.logins.len(), 1, "no reconnect");
    assert!(!zone.disconnected);

    // a classic grant: the same update changes nothing
    let mut zone = Zone {
        caps_ack: Some(ack_listing([0x11; 32])),
        ..Default::default()
    };
    let mut server = vie_server();
    let (mut client, mut now) = play(&mut zone, &mut server, &cache);
    let before = zone.pack_wants.clone();
    server.send(&ADDR, &pack_list_add(sha), true);
    for _ in 0..100 {
        let events = step(&mut client, &mut server, &mut zone, &mut now);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SessionEvent::PacksAdded { .. })),
            "{events:?}"
        );
    }
    assert_eq!(zone.pack_wants, before, "no PACK_WANT for it");
    assert_eq!(client.state(), State::Playing);
    let _ = std::fs::remove_dir_all(&cache);
}
