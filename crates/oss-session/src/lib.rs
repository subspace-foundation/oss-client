//! A client-side SubSpace game session: the protocol layer between the transport
//! (`oss-net`) and a game (the graphical client or a headless bot).
//!
//! It is sans-IO like `oss-net`: feed it datagrams and the time, poll it for datagrams
//! to send and for [`SessionEvent`]s. [`udp::UdpDriver`] connects it to a real socket.
//!
//! The session logs in, enters an arena, keeps the arena settings and player list,
//! fetches the map (or accepts one from a cache), answers security checks and sends
//! your position. Packet handling follows ASSS (server truth) and the nullspace and
//! mervbot clients.

pub mod banner_pack;
pub mod client;
pub mod commands;
pub mod directory;
pub mod level_files;
pub mod lighting;
pub mod look;
pub mod machine;
pub mod map;
pub mod netstats;
pub mod pack;
pub mod pack_settings;
pub mod pack_signature;
pub mod personal;
pub mod quickfix;
pub mod replay;
pub mod security;
pub mod sim;
pub mod stock_sheets;
pub mod store;
pub mod test_zone;
pub mod transport;
pub mod udp;
pub mod visual;

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use oss_net::{
    CipherKind, Config, Connection, DisconnectReason, Era, Event as NetEvent, Handshake, Limits,
    VieClientHandshake,
};
use oss_proto::c2s::{
    self, GoArena, Login, MapRequest, Registration, SecurityResponse, SetFreq, SetShip,
};
use oss_proto::ext;
use oss_proto::s2c::ChatBody;
use oss_proto::s2c::{self, MapFilename, login_code};
use oss_proto::wire::Redacted;
use oss_proto::{C2SPosition, ClientSettings, FixedStr, Packet, S2CPacket, WeaponInfo, checksum};

pub use client::{ClientProfile, LoginForm, Profile, SecurityAnswer, SecurityChallenge, VieClient};
pub use oss_net::DisconnectReason as Reason;
pub use oss_proto::common::chat_type;

/// A banner's width, height and size in bytes: one palette index a pixel.
pub const BANNER_WIDTH: usize = 12;
/// See [`BANNER_WIDTH`].
pub const BANNER_HEIGHT: usize = 8;
/// See [`BANNER_WIDTH`].
pub const BANNER_BYTES: usize = BANNER_WIDTH * BANNER_HEIGHT;
pub use oss_proto::common::{Brick, ObjectChange, object_change};
pub use oss_proto::s2c::BallPosition;

/// Spectator "ship".
pub const SPECTATOR: u8 = 8;

/// The longest player name, in characters.
///
/// SubSpace 1.34's name box stops at 23, and the biller's login reply has
/// room for 23 and a terminator. Anything that takes a name refuses a longer
/// one rather than cutting it: a cut name is a different account.
pub const MAX_NAME: usize = 23;

/// Why SubSpace 1.34's own name box refuses `name`, in its words, or `None`
/// if it does not.
///
/// It refuses a name that starts with a symbol, and a name with a colon
/// anywhere in it: `:name:` is how a remote private message is addressed,
/// so a name with a colon could not be sent one. The length is
/// [`MAX_NAME`]'s to check.
pub fn name_refusal(name: &str) -> Option<&'static str> {
    if name
        .chars()
        .next()
        .is_some_and(|c| !c.is_ascii_alphanumeric())
    {
        return Some("Player name cannot start with a symbol.");
    }
    if name.contains(':') {
        return Some("Player name cannot contain a colon.");
    }
    None
}

/// Which of the form's two round buttons for sex the player chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Male,
    Female,
}

impl Sex {
    /// The byte C2S `0x17` carries: `M` or `F`.
    pub fn byte(self) -> u8 {
        match self {
            Sex::Male => b'M',
            Sex::Female => b'F',
        }
    }
}

/// What the player put into a zone's registration form, for
/// [`Session::send_registration`]: the questions SubSpace and Continuum ask.
///
/// Only the e-mail is required, as Continuum requires only that; everything
/// else may be left as not given. Text is trimmed as it is sent, and cut to
/// the packet's field lengths. An age of 0 is "not given", and so is a sex of
/// `None`, which is sent as a 0 byte rather than as either letter, so the zone
/// is not told an answer the player never gave. There is deliberately no field for the machine
/// description the original clients added: nothing about the computer is sent.
///
/// `Debug` is written out rather than derived so a log line cannot print what
/// the player typed.
#[derive(Clone, PartialEq, Eq)]
pub struct RegistrationForm {
    pub real_name: String,
    pub email: String,
    pub city: String,
    /// "State/Country" on the form.
    pub state: String,
    pub age: u8,
    pub from_home: bool,
    pub from_work: bool,
    pub from_school: bool,
    /// `None` when neither round button was chosen.
    pub sex: Option<Sex>,
}

impl fmt::Debug for RegistrationForm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegistrationForm").finish_non_exhaustive()
    }
}

/// Who to log in as and where to go.
///
/// `Debug` is written out rather than derived so the password cannot be printed.
/// See the impl below.
#[derive(Clone)]
pub struct SessionConfig {
    pub name: String,
    pub password: String,
    /// Arena to enter; `None` for any public arena.
    pub arena: Option<String>,
    /// Ship to enter in: 0..=7, or [`SPECTATOR`].
    pub ship: u8,
    /// Screen size reported to the server (affects what it sends you).
    pub resolution: (u16, u16),
    /// The machine id the login carries. The default is this computer's, the
    /// way the original SubSpace client chooses it ([`machine::machine_id`]);
    /// zones ban and link aliases by it, so it must not be one value shared by
    /// every copy. A program running many sessions at once, such as a bot
    /// swarm, gives each its own.
    pub machine_id: u32,
    /// UTC minus local time, in minutes, as Windows keeps it: 0 in London, 300
    /// in New York. The default is this computer's standard bias
    /// ([`machine::timezone_bias`]).
    pub timezone_bias: i16,
    /// Set the arena-entry packet's optional-graphics byte: *"send me every LVZ
    /// file, including the ones this arena marks optional"*. Bots usually don't
    /// need any of them.
    ///
    /// **It does two different jobs depending on what kind of client the server
    /// thinks you are, and the difference is worth knowing before changing it.**
    /// ASSS decides what to list in `core/mapnewsdl.c`:
    ///
    /// ```text
    /// if (p->type == T_CONT || p->flags.want_all_lvz)    /* line 137 */
    ///     for each file: if (!data->optional || p->flags.want_all_lvz)  /* 145 */
    /// else
    ///     /* the map, and nothing else */
    /// ```
    ///
    /// `want_all_lvz` is this byte (`core/arenaman.c:599`), and `T_CONT` means the
    /// session negotiated Continuum's own cipher — which this repository does not
    /// implement, so a client built from here is `T_VIE`. So:
    ///
    /// - **A Continuum-capable build with this set** is listed the arena's files
    ///   *including the optional ones*, which Continuum itself is never offered.
    ///   That is strictly more downloading than the real client does, and
    ///   clearing the byte is what makes it match.
    /// - **A build from this repository with this set** is listed the same
    ///   everything. Clearing the byte leaves it the map and no graphics at all,
    ///   because the byte is the only way a non-Continuum client is offered any.
    ///
    /// A zone marks a file optional by prefixing it with `+` in its arena
    /// settings (`General:LevelFiles`, read in `core/mapdata.c:521`);
    /// `SubspaceServer.NET` does the same thing in
    /// `Modules/MapNewsDownload.cs:155,161`. Both read on 2026-11-17.
    pub want_lvz: bool,
    /// Say yes, without asking, when the zone offers to create the name.
    ///
    /// A zone that does not know a name answers the login with
    /// [`login_code::NEW_USER`]. The real clients then ask the player and, on a
    /// yes, send the same login again on the same connection with the packet's
    /// "new user" byte set (mervbot `generatePassword`, `clientprot.cpp`). This
    /// session does the same: the first login always goes out with the byte
    /// clear, the offer arrives as [`SessionEvent::NewUserRequired`], and
    /// [`Session::create_account`] is the yes. With this set, the session gives
    /// that yes itself, which is what a script or a bot wants.
    ///
    /// So this can never create an account the zone did not first say was new.
    /// Subgame's accounts do not survive a zone restart, so against a freshly
    /// started subgame **every** name is new and every login takes the extra
    /// round trip. ASSS reads the byte only on the billing path (`billing_ssc.c`
    /// forwards it as `MakeNew`); a billerless ASSS zone takes any name either way.
    pub new_user: bool,
    /// Which client to present as on the wire: the login form and the answer to a
    /// security challenge. Defaults to [`VieClient`].
    ///
    /// A Continuum cipher needs the Continuum forms with it — an ASSS zone picks
    /// which it expects from the encryption, not from the packet's type byte, and
    /// drops a mismatched login without saying so. See [`mod@client`].
    pub client: Profile,
    /// The login id a redirect handed over ([`SessionEvent::Redirected`]),
    /// carried in the login packet to the zone it pointed at. Zero for an
    /// ordinary login, and zero in every redirect seen so far: both servers
    /// whose source we have always send it as zero.
    pub redirect_id: u32,
    /// The feature flags the login advertises in the upper half of its
    /// `field444` ([`oss_proto::c2s::client_features`]). A server that reads
    /// them only sends what a client has said it understands. Defaults to
    /// [`SUPPORTED_CLIENT_FEATURES`], the features this session actually
    /// handles; set it to 0 to send the plain 444 the original SubSpace client
    /// sends.
    ///
    /// Of the servers whose source we have, only Subspace Server .NET reads
    /// these bits (`Core.cs` copies them into the player for a SubSpace-form
    /// login; a Continuum-form login gets Continuum's full set whatever it
    /// sends). ASSS's login handler does not read `field444` at all: the one
    /// field of that tail it uses is `permission_id`. Whether every live ASSS
    /// or subgame build ignores a non-zero upper half has not been checked
    /// against a live zone, so this is the switch to turn it off.
    pub client_features: u16,
    /// The extension capabilities to offer in a `CAPS` right after login
    /// ([`oss_proto::ext`]), or `None` to send no `CAPS` at all and stay a
    /// classic client.
    ///
    /// The default offers the extension protocol, `positions_ext`,
    /// `position_rate`, `max_datagram` and `compress` (zstd), the optional
    /// capabilities the session implements itself: a granted `POS_EXT` moves
    /// players exactly as the original position packets do, a granted
    /// `position_rate` makes [`Session::position_interval`] shorter, a granted
    /// `max_datagram` lets the transport send larger datagrams with more
    /// reliable packets in flight ([`MAX_DATAGRAM_OFFER`]), and a granted
    /// `compress` has large reliable packets travel as `COMPRESSED` frames both
    /// ways ([`Session::compression`]). For the
    /// others the session only reports what a server sends
    /// ([`SessionEvent::ExtGranted`] and the events after it); a front end
    /// that draws tile layers or ship visuals offers those flags. A server
    /// that never answers leaves the session classic, exactly as before.
    pub extensions: Option<ext::Capabilities>,
}

/// The [`oss_proto::c2s::client_features`] this session handles, and so
/// advertises by default ([`SessionConfig::client_features`]).
///
/// Only batched positions (S2C `0x39`/`0x3A`) so far. Each further bit is added
/// here when the session handles the packets it turns on, never before: a
/// server takes the bit as a promise and stops sending the older form.
pub const SUPPORTED_CLIENT_FEATURES: u16 = oss_proto::c2s::client_features::BATCH_POSITIONS;

/// The login's `field444`: the constant 444 in the lower half, which every
/// client sends, and the feature flags in the upper half.
pub fn field444(features: u16) -> i32 {
    ((u32::from(features) << 16) | 444) as i32
}

/// Everything but the password, which prints as `<redacted>`.
///
/// This is the config handed to a [`Session`], so it is the likeliest of all of
/// them to be logged while someone is working out why a connection failed. Redacted
/// at the field rather than on the type: every other field is worth reading, and a
/// type that prints nothing is a type nobody can debug.
impl fmt::Debug for SessionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionConfig")
            .field("name", &self.name)
            .field("password", &Redacted)
            .field("arena", &self.arena)
            .field("ship", &self.ship)
            .field("resolution", &self.resolution)
            .field("machine_id", &self.machine_id)
            .field("timezone_bias", &self.timezone_bias)
            .field("want_lvz", &self.want_lvz)
            .field("new_user", &self.new_user)
            .field("client", &self.client)
            .field("redirect_id", &self.redirect_id)
            .field("client_features", &self.client_features)
            .field("extensions", &self.extensions)
            .finish()
    }
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            name: "oss-player".into(),
            password: String::new(),
            arena: None,
            ship: SPECTATOR,
            resolution: (1920, 1080),
            machine_id: machine::machine_id(None),
            timezone_bias: machine::timezone_bias(),
            want_lvz: false,
            new_user: false,
            client: client::vie(),
            redirect_id: 0,
            client_features: SUPPORTED_CLIENT_FEATURES,
            extensions: Some(ext::Capabilities {
                positions_ext: true,
                position_rate: Some(POSITION_RATE_OFFER),
                max_datagram: Some(MAX_DATAGRAM_OFFER),
                ship_visual: true,
                commands: true,
                pack_list: true,
                pack_settings: true,
                animated_banners: true,
                pack_signatures: true,
                level_file_swap: true,
                staff_levels: true,
                hud_layout: true,
                pack_cues: true,
                compress: vec![ext::compression::ZSTD],
                ..ext::Capabilities::default()
            }),
        }
    }
}

/// The shortest gap between position packets the session offers with
/// `position_rate`, in ticks: 50 a second. A front end sends at most one
/// regular update per frame, and a frame at 60 Hz is about 1.7 ticks, so a
/// shorter delay would not be kept.
pub const POSITION_RATE_OFFER: u8 = 2;

/// The shortest gap, in ticks, between position packets sent because the
/// steering controls changed ([`Session::set_steering`]). A change waits at
/// most this long instead of up to a whole send interval.
///
/// It is the gap the session offers the zone ([`POSITION_RATE_OFFER`]), so even
/// a player who changes course every frame sends no more than the 50 a second
/// the offer allows. In the latency harness (all 12 cells), steering change →
/// packet sent went from p95 21–28 / p99 24–29 ms at 3 ticks to p95 13–18 /
/// p99 16–20 ms at 2 ticks, with the upstream rate unchanged (about 7.5
/// packets and 320 bytes a second per weaving ship with the classic encoding).
/// 1 tick gave about 5/7 ms in a quick cell, but a player who changes course
/// every frame could then send 100 a second, twice the offer.
pub const STEER_SEND_TICKS: u32 = POSITION_RATE_OFFER as u32;

/// The `max_datagram` the session offers by default, in bytes: the size that
/// avoids IP fragmentation on almost every network. It fits in one packet on a
/// path with IPv6's minimum MTU (1280 bytes), in IPv4 and IPv6 alike. 1400, the
/// most the spec allows, was measured: about 13% faster where the path carries
/// it, but on a 1280-byte path that does not fragment it cuts the player off
/// (`docs/pack-downloads.md`). A front end on a path that
/// carries less offers less in [`SessionConfig::extensions`], or reports it
/// as its link's limit ([`transport::DatagramLink::max_datagram`]): the
/// browser's WebTransport link reports at most 1152, its gateway's limit.
///
/// From the `CAPS` on, the session accepts datagrams of this size and the
/// 64-packet reliable window, and keeps doing so for the rest of the session
/// whatever the zone answers; it sends with the larger limits only once a
/// `CAPS_ACK` grants them, and then with the granted size
/// ([`Session::max_datagram`]).
pub const MAX_DATAGRAM_OFFER: u16 = 1200;

/// A `max_datagram` offer over a link that carries at most `link` bytes: no
/// larger, and none when that is below the spec's least (512). Without a link
/// limit, the offer as it was.
fn link_offer(offer: Option<u16>, link: Option<u16>) -> Option<u16> {
    let (Some(offer), Some(link)) = (offer, link) else {
        return offer;
    };
    let n = offer.min(link);
    (n >= *ext::MAX_DATAGRAM_RANGE.start()).then_some(n)
}

/// Where the session is in the login sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Connecting,
    LoggingIn,
    EnteringArena,
    /// Waiting for the map (from the cache or the server).
    WaitingForMap,
    Playing,
    Closed,
}

/// A player in the arena (including you).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub pid: i16,
    pub name: String,
    pub squad: String,
    /// 0..=7, or [`SPECTATOR`].
    pub ship: u8,
    pub freq: i16,
    pub kill_points: i32,
    pub flag_points: i32,
    pub wins: i16,
    pub losses: i16,
    /// Flags carried.
    pub flags: i16,
    /// Last position received (pixels, pixels/10 s), if any.
    pub position: Option<RemotePosition>,
}

/// A position update for another player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RemotePosition {
    pub x: i16,
    pub y: i16,
    pub x_speed: i16,
    pub y_speed: i16,
    /// 0..40.
    pub rotation: u8,
    /// [`oss_proto::position::status`] bits.
    pub status: u8,
    pub bounty: u16,
    /// Energy, when the server sends it.
    pub energy: Option<u16>,
    /// Server time of the update (low 16 bits for small packets, extended):
    /// when the zone received it.
    pub server_ticks: u32,
    /// A weapon fired with this update.
    pub weapon: Option<WeaponInfo>,
    /// How long the update took from the sender to the zone (ticks), as the
    /// zone relays it (`c2s_latency` in S2C `0x28`/`0x05`, the latency in a
    /// POS_EXT record), at most [`MAX_UPLINK_TICKS`]; 0 where none is sent.
    /// The update is that much older than [`RemotePosition::server_ticks`]
    /// says, so a ship is carried forward by its age plus this. The stamp
    /// itself stays the zone's, which is
    /// what orders a player's updates and paces the jitter buffer: the
    /// sender's uplink swinging is not this client's path jittering.
    pub uplink: u8,
}

/// One position update as the session decoded it ([`Session::trace_positions`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TracedPosition {
    pub pid: i16,
    pub pos: RemotePosition,
    /// The session's clock when the datagram carrying it was handled.
    pub now_ms: u64,
}

/// Your own ship, as reported to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OwnPosition {
    /// Pixels.
    pub x: i16,
    pub y: i16,
    /// Pixels per 10 seconds.
    pub x_speed: i16,
    pub y_speed: i16,
    /// 0..40.
    pub rotation: u8,
    pub status: u8,
    pub bounty: u16,
    pub energy: i16,
    pub weapon: WeaponInfo,
    /// Dead/respawning: the server is told you are nowhere.
    pub dead: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// The transport handshake finished; logging in.
    Connected,
    /// The zone does not know this name and offers to create it
    /// ([`login_code::NEW_USER`]). The connection is still open: answer with
    /// [`Session::create_account`], or [`Session::disconnect`] to decline.
    ///
    /// `name` is the name the zone does not know. Continuum asks only "Unknown
    /// name. Would you like to create a new user...?", and the graphical
    /// client asks the same; the name is here for a caller that wants to say
    /// more, as `oss-bot` does in its log.
    NewUserRequired {
        name: String,
        /// The zone's own words, when it sent some (S2C `0x33`).
        zone_text: Option<String>,
    },
    /// The zone let the player in and asks for its registration form (the login
    /// reply's demographics byte). The session waits, short of the arena, until
    /// [`Session::send_registration`], [`Session::skip_registration`] or
    /// [`Session::disconnect`]. The graphical client offers a player only the
    /// first and the last, as Continuum does; skipping is for a bot, which has
    /// nobody to ask.
    RegistrationWanted,
    /// The zone refused the login.
    LoginFailed {
        code: u8,
        /// What the code means, in a sentence for the player, with what to do
        /// about it.
        message: &'static str,
        /// The zone's own words, when it sent some (S2C `0x33`, just before the
        /// refusal). They are what the player should read: a zone that locks a
        /// name out after too many wrong passwords says so, and for how long,
        /// while the code it refuses with only says "busy".
        zone_text: Option<String>,
    },
    LoggedIn,
    /// Your player id in the arena.
    ///
    /// **A deliberate divergence in pace.** Measured against Trench Wars on
    /// 2026-11-12, a real Continuum client took about eight seconds between the
    /// login reply and entering the arena, where this one takes about 27
    /// milliseconds. The eight seconds were the news file and the settings
    /// arriving over a connection nobody has any more; nothing in the protocol
    /// asks for the wait, no zone met so far has objected to arriving quickly,
    /// and the news is still fetched -- [`Session::request_news_if_new`], on
    /// login, skipping it when the cached copy matches the zone's checksum,
    /// which is what Continuum does. So the gap is recorded rather than
    /// reproduced: if a zone is ever found that needs the pause, it belongs
    /// here, with that zone named.
    EnteredArena {
        pid: i16,
    },
    /// Arena settings (sent on entry and whenever they change).
    Settings(Box<ClientSettings>),
    /// The arena's map. Answer with [`Session::use_cached_map`] or
    /// [`Session::download_map`].
    MapNeeded {
        name: String,
        checksum: u32,
    },
    /// A sized transfer is partway through. Fires for the map, for every LVZ file
    /// and for anything else fetched this way -- it was called `MapProgress` and
    /// carried no name, so a client could only show a bare percentage that
    /// restarted at every file and looked like it was stuck in a loop.
    TransferProgress {
        /// What is being fetched, for a caller that wants to say so.
        name: String,
        received: usize,
        total: usize,
    },
    /// The arena's extra files (LVZ), listed after its map. Answer each with
    /// [`Session::use_cached_file`] or [`Session::download_file`].
    FilesListed(Vec<ArenaFile>),
    /// An extra file is ready (raw bytes) and its CRC is the one the zone
    /// listed. Cache it if it was downloaded.
    FileReady {
        name: String,
        data: Vec<u8>,
        downloaded: bool,
    },
    /// An extra file came down damaged twice (its CRC was not the one the zone
    /// listed), so it is left out: no [`SessionEvent::FileReady`] follows for it.
    /// The visit goes on, since the files are not part of any answer to the
    /// zone. `reason` says what was wrong with the last copy.
    FileRejected {
        name: String,
        reason: String,
    },
    /// The zone's news file, as text ([`Session::request_news`] asked for it).
    News(String),
    /// The zone sent `server.set`, the arena settings staff may change
    /// ([`quickfix`]). `asked` is true when the player sent `?quickfix` or
    /// `?getsettings` within [`quickfix::ASK_WINDOW_MS`]; a file that arrives
    /// unasked is still passed on, for the client to decide what to do.
    ArenaSettings {
        lines: Vec<quickfix::SettingLine>,
        asked: bool,
    },
    /// The zone refused setting changes sent by
    /// [`Session::send_setting_changes`] within
    /// [`quickfix::REFUSAL_WINDOW_MS`]: it said [`quickfix::REFUSAL`]. The
    /// line also comes as a [`SessionEvent::Chat`]. Nothing was changed.
    SettingsRefused,
    /// A flag is on the map at tile (x, y), owned by `freq` (`0xFFFF` neutral)
    /// (S2C `0x12`).
    FlagLocation {
        id: u16,
        x: u16,
        y: u16,
        freq: u16,
    },
    /// A player picked up (or, for turf flags, claimed) a flag (S2C `0x13`).
    FlagPickup {
        id: u16,
        pid: i16,
    },
    /// A player dropped every flag they carried (S2C `0x16`).
    FlagsDropped {
        pid: i16,
    },
    /// A team won the flag game (S2C `0x14`).
    FlagVictory {
        freq: i16,
        points: i32,
    },
    /// Owner of every static (turf) flag, by flag id; -1 = none (S2C `0x22`).
    TurfFlags(Vec<i16>),
    /// Periodic flag reward: (freq, points per player) (S2C `0x23`).
    FlagReward(Vec<(i16, i16)>),
    /// A ball's position, carrier or shooter (S2C `0x2E`).
    Ball(BallPosition),
    /// A team scored a goal (S2C `0x0B`).
    Goal {
        freq: i16,
        points: i32,
    },
    /// `pid` attached to `host` as a turret, or detached (`host` -1) (S2C `0x0E`).
    Attached {
        pid: i16,
        host: i16,
    },
    /// Everyone attached to `pid` was detached (S2C `0x15`).
    TurretsDetached {
        pid: i16,
    },
    /// Bricks placed (S2C `0x21`); an empty list clears them all.
    Bricks(Vec<Brick>),
    /// King of the hill: a crown given (`on`) or taken, for `pid` (-1 = everyone)
    /// (S2C `0x2C`).
    Crown {
        on: bool,
        ticks: u32,
        pid: i16,
    },
    /// Your crown timer set (`add` false) or extended (S2C `0x2B`/`0x2D`).
    CrownTimer {
        ticks: u32,
        add: bool,
    },
    /// LVZ objects shown (`true`) or hidden (S2C `0x35`).
    ObjectsToggled(Vec<(u16, bool)>),
    /// LVZ object properties changed (S2C `0x36`).
    ObjectsChanged(Vec<ObjectChange>),
    /// The map is ready (decompressed `.lvl` bytes) and its CRC is the one the
    /// zone announced. Cache it if it was downloaded.
    MapReady {
        name: String,
        data: Vec<u8>,
        downloaded: bool,
    },
    /// The map cannot be used: it came down damaged twice (its CRC was not the
    /// one the zone announced, or it would not decompress), or it has the zone's
    /// CRC but does not read as a map. The session has hung up rather than
    /// answer the zone's security checks with a map known to be wrong; a
    /// [`SessionEvent::Closed`] follows. `reason` finishes a sentence that
    /// starts with the map's name -- "arrived damaged twice (...)", "has the
    /// zone's checksum but does not read as a map (...)" -- for the log and
    /// for the player.
    MapRejected {
        name: String,
        reason: String,
    },
    /// The arena entry sequence finished; positions can flow.
    Playing,
    PlayerEntered(i16),
    PlayerLeft(i16),
    /// A position update for a player, as decoded: one event per update, in
    /// the order they arrived. Read the position from here rather than from
    /// [`Player::position`], which is already the newest one when two
    /// updates from one player arrive in one pump, so an earlier one (and a
    /// weapon fired in it) would never be seen.
    PlayerMoved {
        pid: i16,
        pos: RemotePosition,
    },
    /// A weapon fired in a position update that arrived after a newer one
    /// from the same player. The update's position is stale and was not
    /// applied (no [`SessionEvent::PlayerMoved`] for it), but the weapon was
    /// still fired, so it is raised here, once: fire it, aged from
    /// `pos.server_ticks`, without moving the ship back.
    LateWeapon {
        pid: i16,
        pos: RemotePosition,
    },
    ShipChanged {
        pid: i16,
        ship: u8,
        freq: i16,
    },
    FreqChanged {
        pid: i16,
        freq: i16,
    },
    Kill {
        killer: i16,
        killed: i16,
        bounty: i16,
        green: u8,
        /// Flags that passed to the killer.
        flags: i16,
    },
    Chat {
        kind: u8,
        pid: i16,
        name: Option<String>,
        text: String,
        sound: u8,
    },
    /// Seeds for greens and doors (S2C `0x18`).
    Seeds {
        green_seed: u32,
        door_seed: u32,
        timestamp: u32,
    },
    /// The server asked for a warp to (x, y) tiles.
    WarpTo {
        x: i16,
        y: i16,
    },
    /// The server reset your ship (respawn with initial loadout).
    ShipReset,
    /// Another player picked up the green on tile (x, y) (S2C `0x08`).
    GreenTaken {
        pid: i16,
        x: i16,
        y: i16,
        prize: i16,
    },
    /// A player's banner arrived or changed (S2C `0x1F`); see
    /// [`Session::banner`].
    BannerChanged(i16),
    /// A player's banner sequence (`BANNER_SEQ`, spec page `banners`) is
    /// complete, or changed to a pack banner or back to the still one; see
    /// [`Session::banner_seq`]. Only reported when `animated_banners` was
    /// granted.
    BannerSeqChanged(i16),
    /// The arena's banner options (`BANNER_SEQ` form 3); see
    /// [`Session::banner_options`].
    BannerOptions(ext::banners::Options),
    /// A prize from the server: `count` copies of `prize` (negative = bad).
    PrizeReceived {
        count: i16,
        prize: i16,
    },
    Closed(DisconnectReason),
    /// The zone sent something a security answer is built from in a form the
    /// session cannot read -- its arena settings or its map announcement -- and
    /// neither can be asked for again, so the session has hung up rather than
    /// answer with checksums known to be wrong. A [`SessionEvent::Closed`]
    /// follows. `reason` is a sentence for the player.
    Refused {
        reason: String,
    },
    /// The zone sent the player on to another zone (S2C `0x3B`), and this
    /// session has hung up on the first. Connect to `server` with the same name
    /// and password, put `login_id` in [`SessionConfig::redirect_id`], and enter
    /// `arena` (`None`: any public arena).
    ///
    /// Some zones in the live list are only this: the zone takes the login and
    /// answers the arena request with a redirect to where the game really is.
    /// A client that ignores it waits for an arena that never comes.
    Redirected {
        /// `a.b.c.d:port`.
        server: String,
        arena: Option<String>,
        login_id: u32,
    },
    /// The zone's arenas, in the order it sent them, as (name, players, whether
    /// it is the arena you are in) (S2C `0x2F`). Zones send it in answer to
    /// `?arena`; the wire marks your own arena by sending its count negated.
    ArenaList(Vec<ArenaListed>),
    /// The server answered the session's `CAPS` with a valid `CAPS_ACK`
    /// ([`oss_proto::ext::check_ack`]): the extension protocol is on for this
    /// connection. `packs` is the server's pack list, each with the index its
    /// `DATA` frames will carry; the session asks for the ones not held
    /// (`PACK_WANT`). With `pack_list` granted the list comes in `PACK_LIST`
    /// frames after the `CAPS_ACK`, and this event waits until it is complete,
    /// or [`PACK_LIST_WAIT_MS`] after the `CAPS_ACK` with the packs listed by
    /// then (later frames still add packs: each arrives as
    /// [`SessionEvent::PackReady`] or [`SessionEvent::PackFailed`]). A `CAPS_ACK` that grants something not offered is
    /// ignored and the session stays classic, with no event.
    ExtGranted {
        /// The protocol and capabilities granted.
        grant: ext::Grant,
        /// The packs, required and optional, with their session indexes.
        packs: Vec<ext::AckPack>,
    },
    /// The zone added packs to its list during the session (`PACK_LIST_ADD`,
    /// after a `pack_list` grant). They are fetched like the packs in
    /// [`SessionEvent::ExtGranted`], each arriving as
    /// [`SessionEvent::PackReady`] or [`SessionEvent::PackFailed`].
    PacksAdded {
        /// The new packs, each with its session index.
        packs: Vec<ext::AckPack>,
    },
    /// A pack the zone listed is ready: from the cache (`cached`), or
    /// downloaded, its hash checked and every archive check passed
    /// ([`pack::validate_archive`]), then stored in the cache.
    PackReady {
        /// The zone's listing: id, version, hash, required, index.
        listing: ext::AckPack,
        pack: Box<pack::Pack>,
        cached: bool,
    },
    /// A pack the zone listed is **inactive**: its archive did not match its
    /// hash, failed a check, or the zone could not send it. `reason` is the
    /// sentence to show the player (the spec's message where it has one). The
    /// session plays on, and the same hash is not asked for again on this
    /// connection; a required pack keeps the player out of arenas that need
    /// it, which is the zone's decision.
    PackFailed {
        listing: ext::AckPack,
        reason: String,
    },
    /// The zone's command list arrived or went stale: read it with
    /// [`Session::commands`] and [`Session::commands_current`].
    Commands,
    /// The zone's settings for the pack at `pack_idx` in this arena arrived
    /// (`SETTINGS`): read them with [`Session::pack_settings`]. Only with
    /// `pack_settings` granted. They are dropped, without an event, on
    /// entering another arena ([`SessionEvent::EnteredArena`]) and when the
    /// connection closes.
    PackSettings {
        pack_idx: u16,
    },
    /// A change sent with [`Session::configure_pack`] ended: `status` is
    /// `"ok"`, the zone's reason (`"denied"`, `"stale"`, `"too_large"`,
    /// `"invalid"`, `"unavailable"`, `"busy"`), `"timeout"` when no answer
    /// came within [`pack_settings::ANSWER_TIMEOUT_MS`], or `"unavailable"`
    /// when the player left the arena first. After `"ok"` the new settings
    /// have already arrived.
    PackConfigured {
        pack_idx: u16,
        status: &'static str,
    },
    /// Opaque data for the granted pack at `pack_idx` (`DATA`).
    ExtData {
        pack_idx: u16,
        payload: Vec<u8>,
    },
    /// A `CUE` for the granted pack at `pack_idx` (pack-cues): play, loop or
    /// stop one of its own sounds or its music track. Only reported when
    /// `pack_cues` was granted, and never for `pack_idx` the zone did not
    /// assign.
    Cue {
        pack_idx: u16,
        cue: ext::cues::Cue,
    },
    /// A tile overlay (`TILE_LAYER`), opaque in this version of the spec.
    /// Only reported when `tile_layer` was granted.
    TileLayer(Vec<u8>),
    /// A ship drawing and collision override (`SHIP_VISUAL`). Only reported
    /// when `ship_visual` was granted.
    ShipVisual(ext::ShipVisual),
    /// A live swap or removal (`LEVEL_FILE`) changed the arena's level files:
    /// wear [`Session::level_files`] again, in place of every level file worn
    /// so far. Only reported when `level_file_swap` was granted.
    LevelFilesChanged,
    /// Any packet the session doesn't interpret itself.
    Other(Box<S2CPacket>),
}

/// One arena on the list a zone sends in answer to `?arena`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaListed {
    pub name: String,
    /// How many players are in it.
    pub players: u16,
    /// The arena you are in. Continuum shows it first, marked `>`.
    pub yours: bool,
}

/// The map the arena uses.
/// A file the arena lists after its map (an LVZ).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaFile {
    /// Index for the file request (1 = first file after the map).
    pub index: u16,
    pub name: String,
    /// CRC-32 of the file.
    pub checksum: u32,
    pub size: u32,
}

#[derive(Debug, Clone)]
struct MapInfo {
    name: String,
    checksum: u32,
    /// Row-major 1024×1024 tiles, for the security map checksum, with large
    /// objects expanded over their area. Set only from a map whose CRC matched
    /// `checksum` and which read as a map.
    tiles: Option<Vec<u8>>,
    /// Downloads of this map that arrived damaged (a checksum that is not the
    /// zone's, or data that would not decompress).
    bad_downloads: u8,
}

/// How many damaged copies of the map a session takes before it gives up: the
/// first is asked for again, the second ends the visit
/// ([`SessionEvent::MapRejected`]).
const MAX_BAD_MAP_DOWNLOADS: u8 = 2;

/// The same for each extra file: the first damaged copy is asked for again, the
/// second leaves the file out ([`SessionEvent::FileRejected`]).
const MAX_BAD_FILE_DOWNLOADS: u8 = 2;

pub struct Session {
    conn: Connection,
    /// Game-level traffic and position jitter for the net graph.
    net: netstats::NetCounters,
    jitter: netstats::JitterMeter,
    cfg: SessionConfig,
    /// The zone's address and our own bound port, for the login's tail.
    /// `(0, 0)` until a driver supplies them; see
    /// [`Session::set_local_endpoint`].
    endpoint: (u32, u16),
    /// The largest datagram the link carries, when it limits the offer; see
    /// [`Session::set_link_max_datagram`].
    link_max_datagram: Option<u16>,
    state: State,
    pid: Option<i16>,
    players: BTreeMap<i16, Player>,
    settings: Option<Box<ClientSettings>>,
    settings_raw: Vec<u8>,
    map: Option<MapInfo>,
    /// Extra files listed with the map.
    files: Vec<ArenaFile>,
    /// Indices of listed files already accepted (downloaded with the right CRC,
    /// or taken from a cache that matched). A repeat of one changes nothing.
    files_accepted: std::collections::BTreeSet<u16>,
    /// Damaged copies received so far, by file index.
    files_bad: BTreeMap<u16, u8>,
    /// Flag ids the server reported as turf (static) flags.
    turf_flags: std::collections::BTreeSet<u16>,
    /// File requests waiting for the current transfer to finish (0 = the map).
    downloads: VecDeque<u16>,
    /// A map or file transfer is in flight.
    downloading: Option<u16>,
    /// CRC-32 of the zone's news file from the login reply (0 = the zone has none).
    news_checksum: u32,
    /// The zone's own words about the login (S2C `0x33`), held until its answer
    /// arrives so they go out with it.
    login_text: Option<String>,
    /// A news request is in flight (the reply is an S2C `0x10` with no name).
    news_pending: bool,
    /// When the player last sent `?quickfix` or `?getsettings`.
    settings_asked_ms: Option<u64>,
    /// When setting changes last went out ([`Session::send_setting_changes`]).
    settings_sent_ms: Option<u64>,
    entering_done: bool,
    events: VecDeque<SessionEvent>,
    weapons_received: u32,
    last_position_ticks: Option<u32>,
    /// The steering controls of the latest tick ([`Session::set_steering`]),
    /// and those the last position packet went out with.
    steering: u8,
    steering_sent: u8,
    /// A security check waiting for the map to load (its checksum is part of the
    /// answer).
    pending_security: Option<u32>,
    last_now_ms: u64,
    /// Every position update as it was decoded, when tracing is on
    /// ([`Session::trace_positions`]).
    position_trace: Option<Vec<TracedPosition>>,
    /// The last few weapons raised per player, by stamp, so a duplicated
    /// update fires its weapon at most once (see [`Session::weapon_is_new`]).
    weapons_seen: BTreeMap<i16, VecDeque<(u32, WeaponInfo)>>,
    /// Each player's banner (S2C `0x1F`), until they leave the arena.
    banners: BTreeMap<i16, [u8; BANNER_BYTES]>,
    /// Each player's banner sequence and the arena's banner options
    /// (`BANNER_SEQ`), until they leave or the arena changes.
    banner_seqs: ext::banners::Assembler,
    /// The version of the last `BANNER_SEQ_SET` sent.
    banner_seq_version: u8,
    /// Each player's `SHIP_VISUAL`, kept beside `players`.
    visuals: visual::ShipVisuals,
    /// The arena's level files and their live swaps (`LEVEL_FILE`).
    level_files: level_files::LevelFiles,
    /// The zone's staff in this arena, for the player list's tags
    /// (`STAFF_LEVELS`); filled only when `staff_levels` was granted.
    staff: ext::StaffList,
    /// The arena's `HUD_POLICY`, the last one since entering it; kept only
    /// when `hud_layout` was granted.
    hud_policy: Option<ext::HudPolicy>,
    buf: Vec<u8>,
    /// Records the session to a replay file.
    recorder: Option<replay::Recorder>,
    /// Playing a replay back: no network, the clock comes from the recording.
    playback: bool,
    /// Playback clock: (session time, server ticks then).
    replay_clock: Option<(u64, u32)>,
    /// When the server last sent anything (session ms).
    last_data_ms: u64,
    /// The login on the wire carries the "new user" byte. Set once, by
    /// [`Session::create_account`]; a second [`login_code::NEW_USER`] after it is
    /// a refusal, so a zone that keeps answering it cannot loop us.
    new_user_sent: bool,
    /// [`SessionEvent::NewUserRequired`] is waiting for an answer.
    awaiting_new_user: bool,
    /// [`SessionEvent::RegistrationWanted`] is waiting for an answer.
    awaiting_registration: bool,
    /// Which security mechanism the connection uses, when the session was
    /// opened with [`Session::with_negotiation`].
    mechanism: Option<security::MechanismInUse>,
    /// The `CAPS` this session offered, once it has.
    ext_offer: Option<ext::Caps>,
    /// What the server granted, once a valid `CAPS_ACK` arrived.
    ext_grant: Option<ExtGrant>,
    /// `COMPRESSED` frames received and sent ([`Session::compression`]).
    compression: CompressionStats,
    /// What the session sent, for tests.
    #[cfg(test)]
    sent_log: Vec<Vec<u8>>,
    /// The zone's command list ([`commands`]).
    commands: commands::Held,
    /// The zone's settings for each pack in this arena ([`pack_settings`]).
    pack_settings: pack_settings::State,
    /// Where downloaded packs are kept ([`Session::set_pack_cache`]).
    pack_cache: Option<pack::PackCache>,
    /// Whether the packs the zone lists are fetched ([`Session::set_fetch_packs`]).
    fetch_packs: bool,
    /// Hashes asked for with `PACK_WANT` and not yet answered, with when
    /// they were asked for (ms, the session's clock), for the download time
    /// the session logs.
    packs_wanted: std::collections::BTreeMap<[u8; 32], u64>,
    /// Hashes that failed on this connection: not asked for again.
    packs_failed: std::collections::BTreeSet<[u8; 32]>,
    /// When the last slice of any sized transfer arrived (ms), the progress
    /// that keeps a `PACK_WANT` from being given up on ([`PACK_WANT_QUIET_MS`]).
    last_transfer_ms: u64,
}

/// `COMPRESSED` frames this session received and sent ([`Session::compression`]).
/// `wire` counts a frame's bytes with its extension header, `raw` the packet
/// inside it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompressionStats {
    /// Frames received, decompressed and handled.
    pub frames_in: u64,
    /// Their bytes on the wire.
    pub wire_in: u64,
    /// The bytes of the packets they held.
    pub raw_in: u64,
    /// Frames sent in place of a larger packet.
    pub frames_out: u64,
    /// Their bytes on the wire.
    pub wire_out: u64,
    /// The bytes of the packets they held.
    pub raw_out: u64,
    /// Frames received with the grant that failed a check and were dropped.
    pub dropped: u64,
}

impl CompressionStats {
    fn received(&mut self, wire: usize, raw: usize) {
        self.frames_in += 1;
        self.wire_in += wire as u64;
        self.raw_in += raw as u64;
    }

    fn sent(&mut self, wire: usize, raw: usize) {
        self.frames_out += 1;
        self.wire_out += wire as u64;
        self.raw_out += raw as u64;
    }
}

/// A valid handshake: the terms and the packs the server listed.
#[derive(Debug, Clone)]
struct ExtGrant {
    grant: ext::Grant,
    packs: Vec<ext::AckPack>,
    /// With `pack_list` granted: the list being put together from
    /// `PACK_LIST` frames, until it is complete.
    list: Option<PendingList>,
}

/// A pack list arriving in `PACK_LIST` frames.
#[derive(Debug, Clone)]
struct PendingList {
    frames: ext::PackListBuilder,
    /// When to stop waiting and announce the packs listed so far.
    deadline_ms: u64,
    /// [`SessionEvent::ExtGranted`] has been sent.
    announced: bool,
}

/// How long a session waits after a `CAPS_ACK` granting `pack_list` for the
/// whole list before it goes on with the packs listed so far (spec page
/// `extension-packet`, "Assembling the list").
pub const PACK_LIST_WAIT_MS: u64 = 5_000;

/// How long a `PACK_WANT` may go without an answer and without any progress
/// of a sized transfer from the zone before the session gives up on it
/// (spec page `extension-packet`, "A `PACK_WANT` with no answer", which asks
/// for at least 30 s). The quiet counts from the request and again from each
/// slice of any sized transfer, so a pack still arriving, or queued behind
/// another transfer, is never given up on.
pub const PACK_WANT_QUIET_MS: u64 = 60_000;

/// How long a `PACK_WANT` may stay unanswered at all, progress or not, before
/// the session gives up on it: the spec's optional overall limit, so a zone
/// that keeps sending other transfers cannot hold one open for ever. The
/// largest pack is 4 MiB ([`pack::MAX_ARCHIVE`]): about 7 s on the desktop or
/// 48 s on a classic connection at a 100 ms round trip (docs/pack-downloads.md).
/// Even queued behind a 16 MiB sized transfer on a classic link at 200 ms it
/// takes under 8 minutes, so ten leaves room.
pub const PACK_WANT_LIMIT_MS: u64 = 600_000;

impl Session {
    /// A session using VIE encryption (what SubSpace servers expect).
    pub fn new(cfg: SessionConfig, now_ms: u64, seed: u32) -> Self {
        Self::with_handshake(cfg, now_ms, Box::new(VieClientHandshake::new(seed)))
    }

    /// Tell the session what address it is dialling and which local port it is
    /// dialling from, so the login can carry them.
    ///
    /// The login's tail reports both, and some servers read them: a zero
    /// server address together with a zero port is taken to mean a SOCKS5
    /// proxy, and the port is compared with the datagram's source port to
    /// detect NAT. **That is the Subspace Server .NET model, and it is the only
    /// one documented here, not the only one there is**: measured over six
    /// logins on 2026-11-12, a live zone enforced the address and the port
    /// *each independently* and rejected a zero address sent with a real port,
    /// which the conjunctive rule would have let through. Fill in both.
    /// Neither is knowable here — `oss_net` owns no socket — so
    /// whatever drives the socket supplies them. [`crate::udp::UdpDriver`] does it
    /// for you; a caller driving its own socket should call this before the
    /// session connects, and one that does not simply reports zeros, as it did
    /// before this existed.
    ///
    /// `server_ip` is the IPv4 address as a host-order `u32` (what
    /// `u32::from(Ipv4Addr)` gives); 0 for IPv6, which the field cannot carry.
    pub fn set_local_endpoint(&mut self, server_ip: u32, bound_port: u16) {
        self.endpoint = (server_ip, bound_port);
    }

    /// The largest datagram the link carries each way, if it carries less than
    /// the offer: the `max_datagram` the session offers is capped at it, and
    /// dropped when that is below the spec's least. A driver supplies it with
    /// the endpoint, before the `CAPS` ([`transport::DatagramLink::max_datagram`]);
    /// one set after the offer is sent changes nothing.
    pub fn set_link_max_datagram(&mut self, limit: Option<u16>) {
        self.link_max_datagram = limit;
    }

    /// The server address and local port the login will carry, as last set
    /// with [`Session::set_local_endpoint`] (zeros before that).
    pub fn local_endpoint(&self) -> (u32, u16) {
        self.endpoint
    }

    /// A session opened with a handshake built from the mechanism registry
    /// ([`security::client_handshake`]), which also says which mechanism the
    /// connection uses. The login form is then checked against the era that
    /// mechanism declares, so a mechanism from outside this repository is
    /// checked like the built-in ones.
    pub fn with_negotiation(
        cfg: SessionConfig,
        now_ms: u64,
        negotiation: security::Negotiation,
    ) -> Self {
        let mut session = Self::with_handshake(cfg, now_ms, negotiation.handshake);
        session.mechanism = Some(negotiation.mechanism);
        session
    }

    /// A session with any client handshake (e.g. unencrypted). Nothing says
    /// which mechanism it is, so the login form is checked against the kind of
    /// cipher it ends with; [`Session::with_negotiation`] is the way to open one
    /// from the mechanism registry.
    pub fn with_handshake(cfg: SessionConfig, now_ms: u64, handshake: Box<dyn Handshake>) -> Self {
        Self {
            conn: Connection::client(Config::client(), handshake, now_ms),
            net: netstats::NetCounters::default(),
            jitter: netstats::JitterMeter::default(),
            cfg,
            endpoint: (0, 0),
            link_max_datagram: None,
            state: State::Connecting,
            pid: None,
            players: BTreeMap::new(),
            settings: None,
            settings_raw: Vec::new(),
            map: None,
            files: Vec::new(),
            files_accepted: Default::default(),
            files_bad: BTreeMap::new(),
            downloads: VecDeque::new(),
            turf_flags: Default::default(),
            downloading: None,
            news_checksum: 0,
            login_text: None,
            news_pending: false,
            settings_asked_ms: None,
            settings_sent_ms: None,
            entering_done: false,
            events: VecDeque::new(),
            weapons_received: 0,
            last_position_ticks: None,
            steering: 0,
            steering_sent: 0,
            pending_security: None,
            last_now_ms: now_ms,
            position_trace: None,
            weapons_seen: BTreeMap::new(),
            banners: BTreeMap::new(),
            banner_seqs: ext::banners::Assembler::default(),
            banner_seq_version: 0,
            visuals: visual::ShipVisuals::default(),
            level_files: level_files::LevelFiles::new(),
            staff: ext::StaffList::new(),
            hud_policy: None,
            buf: Vec::with_capacity(512),
            recorder: None,
            playback: false,
            replay_clock: None,
            last_data_ms: now_ms,
            new_user_sent: false,
            awaiting_new_user: false,
            awaiting_registration: false,
            mechanism: None,
            ext_offer: None,
            ext_grant: None,
            compression: CompressionStats::default(),
            #[cfg(test)]
            sent_log: Vec::new(),
            commands: Default::default(),
            pack_settings: Default::default(),
            pack_cache: None,
            fetch_packs: true,
            packs_wanted: Default::default(),
            last_transfer_ms: 0,
            packs_failed: Default::default(),
        }
    }

    /// A session that plays a replay back: it sends nothing, and the records given to
    /// [`Session::feed`] drive it as packets from a server would.
    pub fn playback(cfg: SessionConfig, now_ms: u64) -> Self {
        let mut s = Self::new(cfg, now_ms, 0);
        s.playback = true;
        s.state = State::LoggingIn;
        s
    }

    pub fn is_playback(&self) -> bool {
        self.playback
    }

    /// Records everything from now on into `rec` (start before connecting to record
    /// a whole visit; a recording started later lacks what came before).
    pub fn record_to(&mut self, mut rec: replay::Recorder, now_ms: u64) {
        rec.meta(
            now_ms,
            "server_ticks",
            &self.server_ticks(now_ms).to_string(),
        );
        self.recorder = Some(rec);
    }

    /// Stops recording (the file is flushed and closed).
    pub fn stop_recording(&mut self) {
        self.recorder = None;
    }

    pub fn recording(&self) -> bool {
        self.recorder.as_ref().is_some_and(|r| !r.failed())
    }

    /// Adds a bookmark to the recording.
    pub fn mark(&mut self, now_ms: u64, text: &str) {
        if let Some(r) = self.recorder.as_mut() {
            r.marker(now_ms, text);
        }
    }

    /// Playback: applies one replay record at session time `now_ms`.
    pub fn feed(&mut self, now_ms: u64, rec: &oss_formats::replay::Record) {
        use oss_formats::replay::RecordKind;
        self.last_now_ms = now_ms;
        self.last_data_ms = now_ms;
        match rec.kind {
            RecordKind::ServerPacket => self.handle_packet(now_ms, &rec.data),
            RecordKind::Meta => {
                if let Some(("server_ticks", v)) = rec.as_meta()
                    && let Ok(ticks) = v.parse::<u32>()
                {
                    self.replay_clock = Some((now_ms, ticks));
                }
            }
            // The recorder's own movement and shots, shown like anyone else's.
            RecordKind::ClientPacket => {
                if let Ok(oss_proto::C2SPacket::Position(p)) =
                    oss_proto::C2SPacket::decode(&rec.data)
                    && let Some(pid) = self.pid
                {
                    self.update_position(
                        pid,
                        RemotePosition {
                            x: p.x,
                            y: p.y,
                            x_speed: p.x_speed,
                            y_speed: p.y_speed,
                            rotation: (p.rotation as u8) % 40,
                            status: p.status,
                            bounty: p.bounty,
                            energy: Some(p.energy.max(0) as u16),
                            server_ticks: p.time,
                            weapon: (p.weapon.kind() != 0).then_some(p.weapon),
                            uplink: 0,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn config(&self) -> &SessionConfig {
        &self.cfg
    }

    /// Your player id, once in an arena.
    pub fn pid(&self) -> Option<i16> {
        self.pid
    }

    pub fn me(&self) -> Option<&Player> {
        self.pid.and_then(|p| self.players.get(&p))
    }

    pub fn players(&self) -> impl Iterator<Item = &Player> {
        self.players.values()
    }

    pub fn player(&self, pid: i16) -> Option<&Player> {
        self.players.get(&pid)
    }

    /// A player's banner, as the zone last sent it: [`BANNER_WIDTH`] by
    /// [`BANNER_HEIGHT`] palette indices, row by row. `None` until one
    /// arrives, and again once they leave.
    pub fn banner(&self, pid: i16) -> Option<&[u8; BANNER_BYTES]> {
        self.banners.get(&pid)
    }

    /// What `pid` shows as their banner sequence (`BANNER_SEQ`), once the zone
    /// has sent one for them in this arena. A [`ext::banners::Shown::Pack`]
    /// names a banner of the pack at that `pack_idx`.
    pub fn banner_seq(&self, pid: i16) -> Option<&ext::banners::Shown> {
        self.banner_seqs.shown(pid as u16)
    }

    /// The arena's banner options (`BANNER_SEQ` form 3), once they came.
    pub fn banner_options(&self) -> Option<ext::banners::Options> {
        self.banner_seqs.options()
    }

    /// The arena's level files, in the order to load them, with any live
    /// swaps (`LEVEL_FILE`) applied.
    pub fn level_files(&self) -> &level_files::LevelFiles {
        &self.level_files
    }

    /// The player list's staff tag for `pid`: `M` mod, `S` smod or `Z`
    /// sysop, as the zone's `STAFF_LEVELS` says, or `None`. Nobody is tagged
    /// unless the zone granted `staff_levels` and listed them in this arena.
    pub fn staff_tag(&self, pid: i16) -> Option<char> {
        u16::try_from(pid).ok().and_then(|p| self.staff.tag(p))
    }

    /// Every player the zone lists as staff in this arena, with their tag.
    pub fn staff_tags(&self) -> impl Iterator<Item = (u16, char)> + '_ {
        self.staff
            .iter()
            .filter_map(|(pid, level)| ext::staff_tag(level).map(|t| (pid, t)))
    }

    /// The arena's `HUD_POLICY` (spec page `extension-packet`): the last
    /// one the zone sent since the player entered this arena, or `None` when
    /// it sent none, or `hud_layout` wasn't granted. A new arena forgets it.
    pub fn hud_policy(&self) -> Option<ext::HudPolicy> {
        self.hud_policy
    }

    /// Whether the zone granted `level_file_swap` on this connection.
    pub fn level_file_swap(&self) -> bool {
        self.ext_grant
            .as_ref()
            .is_some_and(|g| g.grant.caps.level_file_swap)
    }

    /// Whether the zone granted `animated_banners` on this connection.
    pub fn animated_banners(&self) -> bool {
        self.ext_grant
            .as_ref()
            .is_some_and(|g| g.grant.caps.animated_banners)
    }

    /// Sends your own banner sequence (`BANNER_SEQ_SET`, in parts of at most
    /// four frames), or clears it with no frames. Nothing is sent, and
    /// `false` is returned, without a grant of `animated_banners`, or when
    /// `hold` or the frame count (at most 16) is out of range.
    pub fn set_banner_seq(&mut self, hold: u8, frames: &[[u8; BANNER_BYTES]]) -> bool {
        if !self.animated_banners() || self.playback {
            return false;
        }
        let version = self.banner_seq_version.wrapping_add(1);
        let bodies = if frames.is_empty() {
            ext::banners::BannerSeqSet::None { version }
                .encode()
                .map(|b| vec![b])
        } else {
            ext::banners::split(0, version, hold, frames).and_then(|parts| {
                parts
                    .into_iter()
                    .map(|p| ext::banners::BannerSeqSet::Part(p).encode())
                    .collect()
            })
        };
        let bodies = match bodies {
            Ok(b) => b,
            Err(e) => {
                log::debug!("BANNER_SEQ_SET not sent: {e}");
                return false;
            }
        };
        self.banner_seq_version = version;
        for body in bodies {
            let frame = ext::Frame::control(ext::Message::BannerSeqSet(body));
            match frame.encode(ext::Via::DATAGRAM) {
                Ok(bytes) => self.send_bytes(&bytes, true),
                Err(e) => {
                    log::debug!("BANNER_SEQ_SET not sent: {e}");
                    return false;
                }
            }
        }
        true
    }

    /// The `SHIP_VISUAL` that applies to `pid` now (spec page `ship-visual`):
    /// the last one received for it, while it flies the ship that one names.
    /// `None` gives the stock ship. Only zones that granted `ship_visual`
    /// send them.
    pub fn ship_visual(&self, pid: i16) -> Option<ext::ShipVisual> {
        self.visuals.visual(pid as u16)
    }

    pub fn settings(&self) -> Option<&ClientSettings> {
        self.settings.as_deref()
    }

    /// The zone's cap on the world a player sees, in game pixels (width,
    /// height): `Misc:MaxViewWidth`/`Misc:MaxViewHeight`, which a zone sends in
    /// the last two zone-wide shorts of the settings packet (ASSS's
    /// `Unused:Unused2` and `Unused:Unused1`). 0 on an axis, or no settings yet,
    /// is no cap.
    pub fn view_cap(&self) -> (u16, u16) {
        self.settings().map_or((0, 0), |s| {
            let n = s.shorts.len();
            (s.shorts[n - 2].max(0) as u16, s.shorts[n - 1].max(0) as u16)
        })
    }

    /// The world size, in game pixels, reported as the resolution in the next
    /// `GoArena` (an arena change). The window less any view cap.
    pub fn set_resolution(&mut self, resolution: (u16, u16)) {
        self.cfg.resolution = resolution;
    }

    /// [`Session::server_ticks`] in milliseconds: the ticks times ten plus
    /// the milliseconds since the last tick. Wraps with the ticks (ten times
    /// 2^31 is a whole number of 2^32).
    pub fn server_clock_ms(&self, now_ms: u64) -> u32 {
        let since_tick = match self.replay_clock {
            Some((base_ms, _)) => now_ms.saturating_sub(base_ms) % 10,
            None => now_ms % 10,
        };
        self.server_ticks(now_ms)
            .wrapping_mul(10)
            .wrapping_add(since_tick as u32)
    }

    /// Server time in ticks (1/100 s), from the transport's clock sync (or, playing
    /// a replay, from the recording's clock).
    pub fn server_ticks(&self, now_ms: u64) -> u32 {
        match self.replay_clock {
            Some((base_ms, ticks)) => {
                ticks.wrapping_add((now_ms.saturating_sub(base_ms) / 10) as u32)
            }
            None => self.conn.server_ticks(now_ms),
        }
    }

    /// Milliseconds since the server last sent anything.
    pub fn ms_since_data(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.last_data_ms)
    }

    /// The connection's encryption ("opensec", "vie", ...) once connected.
    pub fn cipher_name(&self) -> Option<&'static str> {
        self.conn.cipher_name()
    }

    /// Which security mechanism the connection uses, when the session was
    /// opened with [`Session::with_negotiation`].
    pub fn mechanism(&self) -> Option<&security::MechanismInUse> {
        self.mechanism.as_ref()
    }

    /// What is wrong with sending `form` on this connection, if anything: the
    /// login form checked against the era of the connection's mechanism, or of
    /// its cipher's kind when the session does not know its mechanism.
    fn login_complaint(&self, form: &LoginForm) -> Option<&'static str> {
        login_form_mismatch(
            login_era(self.mechanism.as_ref(), self.conn.cipher_kind()),
            form.kind == c2s::kind::CONT_LOGIN,
        )
    }

    /// The server's OpenSec key, when it sent one.
    pub fn server_key(&self) -> Option<[u8; 32]> {
        self.conn.peer_key()
    }

    pub fn rtt_ms(&self) -> u64 {
        self.conn.rtt_ms()
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Game-level counters for the net graph: packets in by position encoding,
    /// packets out, and the jitter of remote positions. The transport's own
    /// counters are [`Connection::stats`].
    pub fn net_counters(&self) -> netstats::NetCounters {
        netstats::NetCounters {
            jitter_ms: self.jitter.jitter_ms(),
            position_interval: self.position_interval(),
            position_rate: self.position_rate().is_some(),
            max_datagram: self.max_datagram(),
            ..self.net
        }
    }

    /// `COMPRESSED` frames received and sent so far: zero unless the zone
    /// granted `compress`.
    pub fn compression(&self) -> CompressionStats {
        self.compression
    }

    /// Feeds one received datagram.
    pub fn handle_datagram(&mut self, now_ms: u64, data: &[u8]) {
        self.last_now_ms = now_ms;
        self.last_data_ms = now_ms;
        self.conn.handle_datagram(now_ms, data);
        self.drain_net(now_ms);
    }

    /// Drives timers (retransmits, keepalive, clock sync). Call every ~10 ms.
    pub fn tick(&mut self, now_ms: u64) {
        self.last_now_ms = now_ms;
        self.conn.tick(now_ms);
        self.drain_net(now_ms);
        self.pack_list_timeout(now_ms);
        self.pack_want_timeout(now_ms);
        self.pack_settings_timeout(now_ms);
    }

    /// Gives up on each `PACK_WANT` that has had neither an answer nor any
    /// sized-transfer progress for [`PACK_WANT_QUIET_MS`], or no answer at all
    /// for [`PACK_WANT_LIMIT_MS`]: the pack stays inactive and the player is
    /// told, as for `PACK_UNAVAILABLE`. It is not asked for again in this
    /// session; an answer that comes later is dropped as one nobody asked for.
    fn pack_want_timeout(&mut self, now_ms: u64) {
        let given_up: Vec<([u8; 32], String)> = self
            .packs_wanted
            .iter()
            .filter_map(|(sha, &asked)| {
                let why = if now_ms.saturating_sub(asked) >= PACK_WANT_LIMIT_MS {
                    format!(
                        "The zone did not send this pack within {} minutes of the request.",
                        PACK_WANT_LIMIT_MS / 60_000
                    )
                } else if now_ms.saturating_sub(asked.max(self.last_transfer_ms))
                    >= PACK_WANT_QUIET_MS
                {
                    format!(
                        "The zone did not answer the request for this pack within {} s.",
                        PACK_WANT_QUIET_MS / 1000
                    )
                } else {
                    return None;
                };
                Some((*sha, why))
            })
            .collect();
        for (sha, why) in given_up {
            // Off the wanted list and onto the failed one even when the
            // listing is gone, so the hash is never asked for again.
            self.packs_wanted.remove(&sha);
            let listing = self
                .ext_grant
                .as_ref()
                .and_then(|g| g.packs.iter().find(|p| p.pack.sha256 == sha).cloned());
            match listing {
                Some(listing) => self.pack_failed(listing, why),
                None => {
                    log::warn!("gave up on pack {}: {why}", pack::hex(&sha));
                    self.packs_failed.insert(sha);
                }
            }
        }
    }

    /// Ends the pack settings changes whose answer is overdue.
    fn pack_settings_timeout(&mut self, now_ms: u64) {
        for pack_idx in self.pack_settings.overdue(now_ms) {
            self.events.push_back(SessionEvent::PackConfigured {
                pack_idx,
                status: "timeout",
            });
        }
    }

    /// Packs anything queued into datagrams now (call after sending game packets).
    pub fn flush(&mut self, now_ms: u64) {
        self.conn.flush(now_ms);
        if let Some(r) = self.recorder.as_mut() {
            r.flush();
        }
    }

    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.conn.poll_transmit()
    }

    /// Whether the connection has stepped down to its next encryption
    /// mechanism and wants that one to start from a fresh local endpoint (true
    /// once per step down). A driver sends what [`Session::poll_transmit`]
    /// holds first, then rebinds to a new local port and reports it with
    /// [`Session::set_local_endpoint`], before the next tick. [`UdpDriver`]
    /// does this itself.
    ///
    /// [`UdpDriver`]: crate::udp::UdpDriver
    pub fn take_fresh_endpoint(&mut self) -> bool {
        self.conn.take_fresh_endpoint()
    }

    pub fn poll_event(&mut self) -> Option<SessionEvent> {
        self.events.pop_front()
    }

    pub fn disconnect(&mut self) {
        self.awaiting_new_user = false;
        self.awaiting_registration = false;
        self.conn.disconnect();
    }

    /// The yes to [`SessionEvent::NewUserRequired`]: sends the same login again,
    /// on the same connection, asking the zone to create the name with the
    /// password already given.
    ///
    /// The same connection, because ASSS (`core.c`: a failed login returns the
    /// player to `S_CONNECTED`, the one state a login is accepted in) and
    /// `oss-server` both keep it open for exactly this. Returns `false`, and sends
    /// nothing, when no offer is waiting.
    pub fn create_account(&mut self) -> bool {
        if !std::mem::take(&mut self.awaiting_new_user) {
            return false;
        }
        log::info!("asking the zone to create {:?}", self.cfg.name);
        self.new_user_sent = true;
        self.send_login();
        true
    }

    /// Whether [`SessionEvent::NewUserRequired`] is waiting for an answer.
    pub fn new_user_offered(&self) -> bool {
        self.awaiting_new_user
    }

    /// Whether [`SessionEvent::RegistrationWanted`] is waiting for an answer.
    pub fn registration_wanted(&self) -> bool {
        self.awaiting_registration
    }

    /// Answers [`SessionEvent::RegistrationWanted`] with the form (C2S `0x17`),
    /// then goes on into the arena. Returns `false`, and sends nothing, when the
    /// zone has not asked or the form has already gone.
    ///
    /// Every answer the player gave goes in its own field. The rest of the
    /// packet is what the original clients filled in about the machine -- the
    /// processor, the Windows registered owner and organisation, and thirteen
    /// hardware strings -- and goes as zeros and empty strings: nothing about
    /// the computer leaves it.
    pub fn send_registration(&mut self, form: &RegistrationForm) -> bool {
        if !std::mem::take(&mut self.awaiting_registration) {
            return false;
        }
        let packet = Registration {
            real_name: FixedStr::new(form.real_name.trim().as_bytes()),
            email: FixedStr::new(form.email.trim().as_bytes()),
            city: FixedStr::new(form.city.trim().as_bytes()),
            state: FixedStr::new(form.state.trim().as_bytes()),
            sex: form.sex.map_or(0, Sex::byte),
            age: form.age,
            from_home: u8::from(form.from_home),
            from_work: u8::from(form.from_work),
            from_school: u8::from(form.from_school),
            ..Default::default()
        };
        self.send(&packet, true);
        self.go_arena();
        true
    }

    /// Declines [`SessionEvent::RegistrationWanted`]: sends nothing and goes on
    /// into the arena. Legal: the form is data the zone forwards if it comes,
    /// and ASSS and Subspace Server .NET both treat its absence as nothing
    /// happening. Returns `false` when the zone has not asked.
    pub fn skip_registration(&mut self) -> bool {
        if !std::mem::take(&mut self.awaiting_registration) {
            return false;
        }
        self.go_arena();
        true
    }

    fn send(&mut self, packet: &impl Packet, reliable: bool) {
        if self.playback {
            return;
        }
        self.buf.clear();
        packet.encode(&mut self.buf);
        let data = std::mem::take(&mut self.buf);
        if let Some(r) = self.recorder.as_mut() {
            r.client_packet(self.last_now_ms, &data);
        }
        let wire = self.compressed(&data, reliable);
        let out = wire.as_deref().unwrap_or(&data);
        self.net.packet_out(out.len(), reliable);
        self.conn.send(out, reliable);
        self.buf = data;
    }

    /// The `COMPRESSED` frame to send in place of `data`, a packet about to go
    /// to the zone, when `compress` was granted and the spec allows it
    /// (reliable, at least [`ext::compress::MIN_LEN`] bytes, not a packet that
    /// is never compressed), the frame is shorter than the packet, and it fits
    /// the session's datagram frame limit. Otherwise `None`: the packet goes
    /// as it is, exactly as without the grant.
    fn compressed(&mut self, data: &[u8], reliable: bool) -> Option<Vec<u8>> {
        let g = self.ext_grant.as_ref()?;
        let granted = g.grant.caps.compress.contains(&ext::compression::ZSTD);
        if !ext::compress::may_compress(ext::compress::Dir::C2S, granted, reliable, data) {
            return None;
        }
        let frame = ext::compress::compress(ext::compress::Dir::C2S, data)?;
        let wire = frame.encode(g.grant.via()).ok()?;
        self.compression.sent(wire.len(), data.len());
        Some(wire)
    }

    /// A reliable packet that is drawn on arrival (the death report, a weapon):
    /// `oss-net` repeats it once shortly after the first send unless it is
    /// acked, so one lost datagram does not cost a whole retransmission timeout.
    fn send_urgent_bytes(&mut self, data: &[u8]) {
        if self.playback {
            return;
        }
        if let Some(r) = self.recorder.as_mut() {
            r.client_packet(self.last_now_ms, data);
        }
        self.net.packet_out(data.len(), true);
        self.conn.send_with(
            data,
            oss_net::SendFlags {
                reliable: true,
                priority: oss_net::Priority::Urgent,
                droppable: false,
            },
        );
    }

    /// [`Session::send`] for bytes already encoded.
    fn send_bytes(&mut self, data: &[u8], reliable: bool) {
        if self.playback {
            return;
        }
        if let Some(r) = self.recorder.as_mut() {
            r.client_packet(self.last_now_ms, data);
        }
        let wire = self.compressed(data, reliable);
        let out = wire.as_deref().unwrap_or(data);
        self.net.packet_out(out.len(), reliable);
        #[cfg(test)]
        self.sent_log.push(out.to_vec());
        self.conn.send(out, reliable);
    }

    /// A slice of a sized transfer from the zone arrived: the zone is still
    /// sending, which keeps every `PACK_WANT` from being given up on.
    fn on_transfer_progress(&mut self, now_ms: u64, received: usize, total: usize) {
        self.last_transfer_ms = now_ms;
        let name = self.transfer_name();
        self.events.push_back(SessionEvent::TransferProgress {
            name,
            received,
            total,
        });
    }

    fn drain_net(&mut self, now_ms: u64) {
        while let Some(ev) = self.conn.poll_event() {
            match ev {
                NetEvent::Connected => {
                    self.state = State::LoggingIn;
                    self.events.push_back(SessionEvent::Connected);
                    self.send_login();
                }
                NetEvent::Packet(p) => self.handle_packet(now_ms, &p),
                NetEvent::SizedProgress { received, total } => {
                    self.on_transfer_progress(now_ms, received, total);
                }
                NetEvent::Disconnected(reason) => {
                    self.state = State::Closed;
                    self.drop_pack_settings();
                    self.events.push_back(SessionEvent::Closed(reason));
                }
                NetEvent::SizedIncomingCancelled => self.on_transfer_cancelled(),
                // Transfers this session sends; it sends none.
                NetEvent::SizedSent(_) | NetEvent::SizedCancelled(_) => {}
            }
        }
    }

    fn send_login(&mut self) {
        // Which form, and the fields that go with it, come from the profile: a
        // Continuum zone drops a 101-byte login from a connection that negotiated
        // Continuum encryption. See [`mod@client`].
        let form = self.cfg.client.login();
        // The profile and the cipher are chosen separately and have to agree: a zone
        // picks the login form it expects from the *encryption*, not from the packet's
        // type byte, and drops a mismatch with nothing on the wire to say why. This is
        // the one place both are in hand. `Connection::establish` sets the cipher,
        // and a ladder records which rung won, before `Connected` is pushed, and this
        // runs from that arm, so both are already known here.
        //
        // Logged, not asserted: with the automatic order the mechanism we end up with
        // is partly the *server's* choice (the strongest it answers), so a remote peer
        // can decide whether this fires — and in this repo network data never panics
        // the client. The send goes ahead; the zone's refusal is the real outcome and
        // this is the line that explains it.
        if let Some(complaint) = self.login_complaint(&form) {
            log::error!(
                "{complaint} (cipher {}); the zone will drop this login",
                self.conn.cipher_name().unwrap_or("?")
            );
        }
        let login = Login {
            kind: form.kind,
            flags: u8::from(self.new_user_sent),
            name: FixedStr::new(self.cfg.name.as_bytes()),
            password: FixedStr::new(self.cfg.password.as_bytes()),
            machine_id: self.cfg.machine_id,
            connect_type: 4,
            timezone_bias: self.cfg.timezone_bias,
            unknown1: 0,
            client_version: form.version,
            field444: field444(self.cfg.client_features),
            // Zero, as a real client sends for an `INADDR_ANY` bind -- not the
            // 555 this used to carry, which is not an address.
            bound_ip: 0,
            // A real client sends zero here. This used to repeat `machine_id`,
            // and it is the one field in this range ASSS reads (`core.c`,
            // `p->permid = pkt->D2`), where it feeds the alias database.
            permission_id: 0,
            server_ip: self.endpoint.0,
            bound_port: self.endpoint.1,
            redirect_id: self.cfg.redirect_id,
            using_proxy: 0,
            unused: 0,
            cont_id: form.continuum_id,
        };
        self.send(&login, true);
    }

    fn go_arena(&mut self) {
        let (arena_type, arena) = match &self.cfg.arena {
            Some(a) if !a.is_empty() => (c2s::arena_type::NAMED, FixedStr::new(a.as_bytes())),
            _ => (c2s::arena_type::ANY_PUBLIC, FixedStr::default()),
        };
        let go = GoArena {
            ship: self.cfg.ship.min(SPECTATOR),
            allow_audio: 0,
            obscenity_filter: 0,
            x_res: self.cfg.resolution.0 as i16,
            y_res: self.cfg.resolution.1 as i16,
            arena_type,
            arena,
            optional_graphics: self.optional_graphics(),
        };
        self.send(&go, true);
        self.state = State::EnteringArena;
    }

    fn handle_packet(&mut self, now_ms: u64, data: &[u8]) {
        // A `COMPRESSED` frame is recorded as the packet inside it, once it
        // has been decompressed ([`Session::on_compressed`]): playback then
        // needs no grant to read it, and players that predate compression
        // read the recording too.
        let compressed =
            data.first() == Some(&ext::TYPE) && data.get(2) == Some(&ext::msg::COMPRESSED);
        if let Some(r) = self.recorder.as_mut().filter(|_| !compressed) {
            r.server_packet(now_ms, data);
        }
        self.net.packet_in(data);
        if data.first() == Some(&ext::TYPE) {
            self.on_ext(now_ms, data, false);
            return;
        }
        self.on_game_packet(now_ms, data);
    }

    /// A game packet other than an extension frame, as it arrived or as a
    /// `COMPRESSED` frame held it.
    fn on_game_packet(&mut self, now_ms: u64, data: &[u8]) {
        let packet = match S2CPacket::decode(data) {
            Ok(p) => p,
            Err(e) => {
                self.on_unreadable(data.first().copied().unwrap_or(0), &e.to_string());
                return;
            }
        };
        match packet {
            S2CPacket::LoginText(t) => {
                let text = String::from_utf8_lossy(&t.text).trim().to_string();
                log::info!("the zone's login text: {text}");
                self.login_text = (!text.is_empty()).then_some(text);
            }
            S2CPacket::LoginResponse(r) => {
                self.news_checksum = r.news_checksum;
                let zone_text = self.login_text.take();
                // [`login_code::NO_SCORES`] is a *success*: the zone let you in, but its
                // billing server is down so nothing you score will be kept. Continuum
                // enters and says so, and a zone whose biller is off is otherwise
                // unreachable -- a billerless subgame answers every login with it.
                // Entering silently would hide that from the player, so say it the way
                // the zone would: a green arena message.
                //
                // [`login_code::SPEC_ONLY`] is a success too: ASSS counts it with
                // the other two (`AUTH_IS_OK` in its `core.h`), and the player
                // enters to watch. This client refused it, so such a zone could
                // not be entered at all.
                // A zone that does not know the name offers to create it, and the
                // connection stays up for the answer: see `create_account`. Not
                // while playing a recording back, which holds the zone's side
                // only -- its next answer is already in it.
                if r.code == login_code::NEW_USER && !self.new_user_sent {
                    if self.playback {
                        return;
                    }
                    self.awaiting_new_user = true;
                    if self.cfg.new_user {
                        self.create_account();
                    } else {
                        self.events.push_back(SessionEvent::NewUserRequired {
                            name: self.cfg.name.clone(),
                            zone_text,
                        });
                    }
                    return;
                }
                if let Some(form) = login_admits(r.code, r.demo_data, self.cfg.name.is_empty()) {
                    self.events.push_back(SessionEvent::LoggedIn);
                    self.offer_extensions();
                    let notice = match r.code {
                        login_code::NO_SCORES => Some("Scores are not available in this zone."),
                        login_code::SPEC_ONLY => {
                            Some("This zone lets you watch only: you cannot fly here.")
                        }
                        _ => None,
                    };
                    for text in notice.map(str::to_string).into_iter().chain(zone_text) {
                        self.events.push_back(SessionEvent::Chat {
                            kind: chat_type::ARENA,
                            pid: -1,
                            name: None,
                            text,
                            sound: 0,
                        });
                    }
                    // The form is answered on the connecting screen, so the
                    // arena waits for it; a recording has nobody to ask.
                    if form && !self.playback {
                        self.awaiting_registration = true;
                        self.events.push_back(SessionEvent::RegistrationWanted);
                    } else {
                        self.go_arena();
                    }
                } else {
                    self.events.push_back(SessionEvent::LoginFailed {
                        code: r.code,
                        message: login_message(r.code),
                        zone_text,
                    });
                    self.conn.disconnect();
                }
            }
            S2CPacket::PlayerId(p) => {
                // A new arena: forget the old one.
                self.pid = Some(p.pid);
                self.players.clear();
                self.jitter.clear();
                self.weapons_seen.clear();
                self.banners.clear();
                self.banner_seqs.clear();
                self.visuals.clear();
                self.level_files.leave();
                self.staff.enter();
                self.hud_policy = None;
                self.entering_done = false;
                self.last_position_ticks = None;
                self.drop_pack_settings();
                self.events
                    .push_back(SessionEvent::EnteredArena { pid: p.pid });
            }
            S2CPacket::Settings(cs) => {
                self.settings_raw = data.to_vec();
                self.settings = Some(cs.clone());
                self.events.push_back(SessionEvent::Settings(cs));
                self.answer_held_check();
            }
            S2CPacket::PlayerEntering(pe) => {
                for d in pe.players {
                    let p = Player {
                        pid: d.pid,
                        name: fixed_to_string(d.name.as_bytes()),
                        squad: fixed_to_string(d.squad.as_bytes()),
                        ship: (d.ship as u8).min(SPECTATOR),
                        freq: d.freq,
                        kill_points: d.kill_points,
                        flag_points: d.flag_points,
                        wins: d.wins,
                        losses: d.losses,
                        flags: d.flags_carried,
                        position: None,
                    };
                    let pid = p.pid;
                    self.visuals.enter(pid as u16, p.ship);
                    self.players.insert(pid, p);
                    self.events.push_back(SessionEvent::PlayerEntered(pid));
                }
            }
            S2CPacket::PlayerLeaving(p) => {
                self.players.remove(&p.pid);
                self.visuals.leave(p.pid as u16);
                self.staff.leave(p.pid as u16);
                self.jitter.forget(p.pid);
                self.weapons_seen.remove(&p.pid);
                self.banners.remove(&p.pid);
                self.banner_seqs.remove(p.pid as u16);
                self.events.push_back(SessionEvent::PlayerLeft(p.pid));
            }
            S2CPacket::MapFilename(m) => {
                let (name, checksum) = match &m {
                    MapFilename::Single { name, checksum } => {
                        (fixed_to_string(name.as_bytes()), *checksum)
                    }
                    MapFilename::Files(files) => match files.first() {
                        Some(f) => (fixed_to_string(f.name.as_bytes()), f.checksum),
                        None => return,
                    },
                };
                self.files = match &m {
                    // An entry with no name, checksum or size is a slot the zone
                    // keeps but does not offer. A subgame zone was seen listing
                    // one to a client that had not asked for optional files,
                    // which keeps the indices after it the same; asked for anyway,
                    // it sent the file behind the slot, under a name the list
                    // never gave. Real Continuum is not known to ask for one. It
                    // is skipped; the indices of the others are kept as they are.
                    MapFilename::Files(files) => files
                        .iter()
                        .enumerate()
                        .skip(1)
                        .filter(|(_, f)| !fixed_to_string(f.name.as_bytes()).is_empty())
                        .map(|(i, f)| ArenaFile {
                            index: i.min(u16::MAX as usize) as u16,
                            name: fixed_to_string(f.name.as_bytes()),
                            checksum: f.checksum,
                            size: f.size,
                        })
                        .collect(),
                    MapFilename::Single { .. } => Vec::new(),
                };
                self.files_accepted.clear();
                self.files_bad.clear();
                self.downloads.clear();
                self.map = Some(MapInfo {
                    name: name.clone(),
                    checksum,
                    tiles: None,
                    bad_downloads: 0,
                });
                if self.state == State::EnteringArena || self.state == State::Playing {
                    self.state = State::WaitingForMap;
                }
                self.events
                    .push_back(SessionEvent::MapNeeded { name, checksum });
                self.level_files
                    .listed(self.files.iter().map(|f| f.name.clone()));
                if !self.files.is_empty() {
                    self.events
                        .push_back(SessionEvent::FilesListed(self.files.clone()));
                }
            }
            S2CPacket::IncomingFile(f) => self.on_news(&f.name, &f.data),
            S2CPacket::MapData(m) => {
                let name = fixed_to_string(m.name.as_bytes());
                let is_map = self
                    .map
                    .as_ref()
                    .is_some_and(|i| i.name.eq_ignore_ascii_case(&name));
                // Routed by name only. A file the arena did not list is not the map,
                // whatever is being fetched: taking one for the map used to replace
                // a good map with an LVZ's bytes, and the next security answer then
                // carried a map checksum the zone could not accept.
                if is_map {
                    self.on_map_data(&m.data);
                } else if let Some(f) = self.file_named(&name).cloned() {
                    self.on_file_data(&f, m.data);
                } else {
                    log::info!("the zone sent {name:?}, a file this arena does not list; ignored");
                    return;
                }
                self.downloading = None;
                self.next_download();
            }
            S2CPacket::FlagLocation(f) => self.events.push_back(SessionEvent::FlagLocation {
                id: f.flag_id,
                x: f.x,
                y: f.y,
                freq: f.freq,
            }),
            S2CPacket::FlagPickup(f) => {
                let id = f.flag_id as u16;
                // Carried (not turf) flags count toward the carrier's total.
                let carry = self.settings.as_ref().is_some_and(|s| s.carry_flags() > 0);
                if carry
                    && !self.turf_flags.contains(&id)
                    && let Some(p) = self.players.get_mut(&f.pid)
                {
                    p.flags = p.flags.saturating_add(1);
                }
                self.events
                    .push_back(SessionEvent::FlagPickup { id, pid: f.pid });
            }
            S2CPacket::FlagDrop(f) => {
                if let Some(p) = self.players.get_mut(&f.pid) {
                    p.flags = 0;
                }
                self.events
                    .push_back(SessionEvent::FlagsDropped { pid: f.pid });
            }
            S2CPacket::FlagVictory(v) => {
                for p in self.players.values_mut() {
                    p.flags = 0;
                }
                self.events.push_back(SessionEvent::FlagVictory {
                    freq: v.freq,
                    points: v.points,
                });
            }
            S2CPacket::TurfFlags(t) => {
                self.turf_flags = (0..t.owners.len().min(u16::MAX as usize) as u16).collect();
                self.events.push_back(SessionEvent::TurfFlags(t.owners));
            }
            S2CPacket::PeriodicReward(r) => self.events.push_back(SessionEvent::FlagReward(
                r.rewards.iter().map(|r| (r.freq, r.points)).collect(),
            )),
            S2CPacket::Ball(b) => self.events.push_back(SessionEvent::Ball(b)),
            S2CPacket::SoccerGoal(g) => self.events.push_back(SessionEvent::Goal {
                freq: g.freq,
                points: g.points,
            }),
            S2CPacket::Turret(t) => self.events.push_back(SessionEvent::Attached {
                pid: t.pid,
                host: t.host,
            }),
            S2CPacket::TurretKickoff(t) => self
                .events
                .push_back(SessionEvent::TurretsDetached { pid: t.pid }),
            S2CPacket::Bricks(b) => self.events.push_back(SessionEvent::Bricks(b.bricks)),
            S2CPacket::Koth(k) => self.events.push_back(SessionEvent::Crown {
                on: k.action != 0,
                ticks: k.time,
                pid: k.pid,
            }),
            S2CPacket::SetKothTimer(t) => self.events.push_back(SessionEvent::CrownTimer {
                ticks: t.time,
                add: false,
            }),
            S2CPacket::AddKothTime(t) => self.events.push_back(SessionEvent::CrownTimer {
                ticks: t.time,
                add: true,
            }),
            S2CPacket::ToggleObjects(t) => self.events.push_back(SessionEvent::ObjectsToggled(
                t.toggles.iter().map(|t| (t.id(), t.on())).collect(),
            )),
            S2CPacket::MoveObjects(m) => self
                .events
                .push_back(SessionEvent::ObjectsChanged(m.changes)),
            S2CPacket::EnteringArena(_) => {
                self.level_files.entered();
                self.entering_done = true;
                self.answer_held_check();
                self.maybe_playing();
            }
            S2CPacket::Security(s) => self.on_security(now_ms, &s),
            S2CPacket::Position(p) => {
                let now_ticks = self.server_ticks(now_ms);
                let pid = p.player_id as i16;
                let energy = match p.tail {
                    oss_proto::PositionTail::Energy(e) => Some(e),
                    oss_proto::PositionTail::Extra(x) => Some(x.energy),
                    oss_proto::PositionTail::None => None,
                };
                self.update_position(
                    pid,
                    RemotePosition {
                        x: p.x,
                        y: p.y,
                        x_speed: p.x_speed,
                        y_speed: p.y_speed,
                        rotation: (p.rotation as u8) % 40,
                        status: p.status,
                        bounty: p.bounty as u16,
                        energy,
                        server_ticks: extend_ticks(now_ticks, p.time),
                        weapon: None,
                        uplink: uplink_ticks(p.c2s_latency),
                    },
                );
            }
            // Batched positions, sent only to a client that advertised
            // `BATCH_POSITIONS`. They carry no bounty, energy or weapon: the
            // server picks this form only for an update that has none of those
            // to report, so the bounty is the one last seen.
            S2CPacket::BatchedSmallPositions(b) => {
                for e in b.entries {
                    self.update_batched_position(now_ms, i16::from(e.pid), 0, e.motion);
                }
            }
            S2CPacket::BatchedLargePositions(b) => {
                for e in b.entries {
                    self.update_batched_position(now_ms, e.pid as i16, e.status, e.motion);
                }
            }
            S2CPacket::Weapon(w) => {
                self.weapons_received = self.weapons_received.wrapping_add(1);
                let now_ticks = self.server_ticks(now_ms);
                self.update_position(
                    w.player_id as i16,
                    RemotePosition {
                        x: w.x,
                        y: w.y,
                        x_speed: w.x_speed,
                        y_speed: w.y_speed,
                        rotation: (w.rotation as u8) % 40,
                        status: w.status,
                        bounty: w.bounty,
                        energy: None,
                        server_ticks: extend_ticks(now_ticks, w.time),
                        weapon: (w.weapon.kind() != 0).then_some(w.weapon),
                        uplink: uplink_ticks(w.c2s_latency),
                    },
                );
            }
            S2CPacket::ShipChange(c) => {
                let ship = (c.ship as u8).min(SPECTATOR);
                if let Some(p) = self.players.get_mut(&c.pid) {
                    p.ship = ship;
                    p.freq = c.freq;
                    p.position = None;
                }
                self.visuals.ship_change(c.pid as u16, ship);
                self.events.push_back(SessionEvent::ShipChanged {
                    pid: c.pid,
                    ship,
                    freq: c.freq,
                });
            }
            S2CPacket::FreqChange(c) => {
                if let Some(p) = self.players.get_mut(&c.pid) {
                    p.freq = c.freq;
                }
                self.events.push_back(SessionEvent::FreqChanged {
                    pid: c.pid,
                    freq: c.freq,
                });
            }
            S2CPacket::Kill(k) => {
                // Score the kill the way Continuum clients do: the killer gets the
                // bounty as points and a win, the killed a loss and drops its flags.
                if let Some(p) = self.players.get_mut(&k.killed) {
                    p.losses = p.losses.saturating_add(1);
                    p.flags = 0;
                }
                if let Some(p) = self.players.get_mut(&k.killer) {
                    p.wins = p.wins.saturating_add(1);
                    p.kill_points = p.kill_points.saturating_add(k.bounty.max(0) as i32);
                    if k.killer != k.killed {
                        p.flags = p.flags.saturating_add(k.flags.max(0));
                    }
                }
                self.events.push_back(SessionEvent::Kill {
                    killer: k.killer,
                    killed: k.killed,
                    bounty: k.bounty,
                    green: k.green,
                    flags: k.flags,
                })
            }
            S2CPacket::ScoreUpdate(u) => {
                if let Some(p) = self.players.get_mut(&u.pid) {
                    p.kill_points = u.kill_points;
                    p.flag_points = u.flag_points;
                    p.wins = u.kills;
                    p.losses = u.deaths;
                }
            }
            S2CPacket::ScoreReset(r) => {
                for p in self.players.values_mut() {
                    if r.pid == -1 || r.pid == p.pid {
                        (p.kill_points, p.flag_points, p.wins, p.losses) = (0, 0, 0, 0);
                    }
                }
            }
            S2CPacket::Chat(c) => {
                let ChatBody {
                    kind,
                    sound,
                    pid,
                    text,
                } = c.0;
                let name = self.players.get(&pid).map(|p| p.name.clone());
                let text = String::from_utf8_lossy(&text).into_owned();
                let refused = kind == chat_type::ARENA && text == quickfix::REFUSAL;
                if refused {
                    // ?quickfix itself refused: no file is coming.
                    self.settings_asked_ms = None;
                }
                let changes_refused = refused
                    && self.settings_sent_ms.is_some_and(|t| {
                        self.last_now_ms.saturating_sub(t) <= quickfix::REFUSAL_WINDOW_MS
                    });
                self.events.push_back(SessionEvent::Chat {
                    kind,
                    pid,
                    name,
                    text,
                    sound,
                });
                if changes_refused {
                    self.settings_sent_ms = None;
                    self.events.push_back(SessionEvent::SettingsRefused);
                }
            }
            S2CPacket::WarpTo(w) => self
                .events
                .push_back(SessionEvent::WarpTo { x: w.x, y: w.y }),
            S2CPacket::ShipReset(_) => self.events.push_back(SessionEvent::ShipReset),
            S2CPacket::Banner(b) => {
                self.banners.insert(b.pid, b.banner.0);
                self.events.push_back(SessionEvent::BannerChanged(b.pid));
            }
            S2CPacket::PrizeReceive(p) => self.events.push_back(SessionEvent::PrizeReceived {
                count: p.count,
                prize: p.prize,
            }),
            S2CPacket::Green(g) => self.events.push_back(SessionEvent::GreenTaken {
                pid: g.pid,
                x: g.x,
                y: g.y,
                prize: g.prize,
            }),
            S2CPacket::KeepAlive(_) => {}
            S2CPacket::ArenaList(list) => {
                let arenas = list
                    .arenas
                    .iter()
                    .map(|a| ArenaListed {
                        name: fixed_to_string(&a.name),
                        players: a.population.unsigned_abs(),
                        yours: a.population < 0,
                    })
                    .collect();
                self.events.push_back(SessionEvent::ArenaList(arenas));
            }
            S2CPacket::Redirect(r) => self.on_redirect(&r),
            other => self.events.push_back(SessionEvent::Other(Box::new(other))),
        }
    }

    /// Sends the `CAPS` once, right after the zone accepts the login, unless
    /// [`SessionConfig::extensions`] is `None`. A recording played back sends
    /// nothing but remembers the offer, so the `CAPS_ACK` in the recording is
    /// checked against it the same way.
    ///
    /// The offer lists the packs in the pack cache, most recently used first,
    /// as many as fit in the frame (the spec's pack list is a hint). The zone
    /// counts a listed pack as held, so an arena that requires it lets the
    /// player in without a download. With fetching off
    /// ([`Session::set_fetch_packs`]) it lists none and asks for no
    /// `pack_list`.
    fn offer_extensions(&mut self) {
        let Some(caps) = self.cfg.extensions.clone() else {
            return;
        };
        if self.ext_offer.is_some() {
            return;
        }
        let mut offer = ext::Caps {
            ext_protocol: ext::PROTO,
            // The newest pack script API the client runs: a zone serves no
            // pack with a higher `api_version`.
            api_version: pack::API_VERSION,
            caps: ext::Capabilities {
                // A session that fetches nothing has no use for the list,
                // nor for packs the zone adds later.
                pack_list: caps.pack_list && self.fetch_packs,
                max_datagram: link_offer(caps.max_datagram, self.link_max_datagram),
                ..caps
            },
            packs: Vec::new(),
        };
        if let Some(cache) = self.pack_cache.as_ref().filter(|_| self.fetch_packs) {
            for installed in cache.installed(pack::API_VERSION, ext::PROTO) {
                offer.packs.push(ext::PackEntry {
                    id: installed.pack_id,
                    version: installed.version,
                    sha256: installed.sha256,
                });
                let fits = ext::Frame::control(ext::Message::Caps(offer.clone()))
                    .encode(ext::Via::DATAGRAM)
                    .is_ok();
                if !fits {
                    offer.packs.pop();
                    break;
                }
            }
        }
        match ext::Frame::control(ext::Message::Caps(offer.clone())).encode(ext::Via::DATAGRAM) {
            Ok(bytes) => {
                // Accept the larger limits from the CAPS on: the zone may send
                // with them as soon as it grants them. A valid frame holds an
                // N in range.
                if let Some(n) = offer.caps.max_datagram {
                    self.conn.accept_limits(Limits::granted(n));
                }
                self.ext_offer = Some(offer);
                self.send_bytes(&bytes, true);
            }
            // Only a hand-built offer too large for one datagram gets here.
            Err(e) => log::warn!("not offering extensions: {e}"),
        }
    }

    /// A `COMPRESSED` frame's body (`wire` bytes with its header), in a session
    /// that granted `algorithm` (`None`: `compress` not granted). The packet
    /// inside is handled as if it had arrived reliably at this point, an
    /// extension frame as if by sized transfer. Nothing here disconnects:
    /// without the grant the frame is ignored, and one that fails any check
    /// (a bomb, a cut or corrupt zstd frame, a packet that is never
    /// compressed) is dropped whole. The output is bounded by the frame's
    /// `raw_len`, itself at most [`ext::compress::MAX_RAW`], before anything
    /// is allocated for it.
    fn on_compressed(&mut self, now_ms: u64, algorithm: Option<u8>, body: &[u8], wire: usize) {
        let inner = match ext::compress::decompress(ext::compress::Dir::S2C, algorithm, body) {
            Ok(Some(inner)) => inner,
            Ok(None) => {
                log::debug!("ignored COMPRESSED: compress not granted");
                return;
            }
            Err(e) => {
                self.compression.dropped += 1;
                log::debug!("dropped COMPRESSED: {e}");
                return;
            }
        };
        self.compression.received(wire, inner.len());
        if let Some(r) = self.recorder.as_mut() {
            r.server_packet(now_ms, &inner);
        }
        log::debug!(
            "COMPRESSED: packet type {:#04x}, {} B in {wire} B",
            inner.first().copied().unwrap_or_default(),
            inner.len()
        );
        if inner.first() == Some(&ext::TYPE) {
            self.on_ext(now_ms, &inner, true);
        } else {
            self.on_game_packet(now_ms, &inner);
        }
    }

    /// An extension frame (type [`ext::TYPE`]). Nothing here disconnects: a
    /// frame that does not decode, or that the handshake did not allow, is
    /// dropped, and an unknown `proto` or `msg` is ignored without complaint.
    /// `sized`: the frame came out of a `COMPRESSED` frame, and is decoded as
    /// if it had arrived in a sized transfer (spec page `compression`).
    fn on_ext(&mut self, now_ms: u64, data: &[u8], sized: bool) {
        let max_frame = self
            .ext_grant
            .as_ref()
            .map_or(ext::DEFAULT_FRAME_LIMIT, |g| g.grant.max_frame);
        // The transport hands over finished sized transfers as packets too, with
        // nothing to tell them from datagrams. A frame with the long flag, or one
        // larger than any datagram may be, can only have come as a sized transfer.
        let long = data.get(3).is_some_and(|f| f & 0x01 != 0);
        let via = if sized || long || data.len() > max_frame {
            ext::Via::Sized
        } else {
            ext::Via::Datagram { max_frame }
        };
        let frame = match ext::Frame::decode(data, via) {
            Ok(f) => f,
            Err(e) if e.is_ignorable() => {
                log::trace!("ignored: {e}");
                return;
            }
            Err(e) => {
                log::debug!("dropped: {e}");
                return;
            }
        };
        if let ext::Message::CapsAck(ack) = frame.message {
            self.on_caps_ack(ack);
            return;
        }
        if let ext::Message::PackList(list) = frame.message {
            self.on_pack_list(&list);
            return;
        }
        if let ext::Message::PackListAdd(add) = frame.message {
            self.on_pack_list_add(&add);
            return;
        }
        let Some(granted) = self.ext_grant.as_ref() else {
            log::debug!(
                "dropped extension msg {:#04x}: no handshake on this connection",
                frame.message.msg()
            );
            return;
        };
        if let ext::Message::Compressed(body) = &frame.message {
            let algorithm = granted.grant.caps.compress.first().copied();
            self.on_compressed(now_ms, algorithm, body, data.len());
            return;
        }
        let positions_ext = granted.grant.caps.positions_ext;
        let event = match frame.message {
            ext::Message::PosExt(p) if positions_ext => {
                self.on_pos_ext(&p);
                return;
            }
            ext::Message::PackBlob { sha256, zip } => {
                self.on_pack_blob(sha256, &zip);
                return;
            }
            ext::Message::PackUnavailable { sha256, reason } => {
                self.on_pack_unavailable(sha256, reason);
                return;
            }
            ext::Message::Data(payload)
                if granted.packs.iter().any(|p| p.pack_idx == frame.pack_idx) =>
            {
                SessionEvent::ExtData {
                    pack_idx: frame.pack_idx,
                    payload,
                }
            }
            ext::Message::Cue(cue)
                if granted.grant.caps.pack_cues
                    && granted.packs.iter().any(|p| p.pack_idx == frame.pack_idx) =>
            {
                SessionEvent::Cue {
                    pack_idx: frame.pack_idx,
                    cue,
                }
            }
            ext::Message::CmdList(body) if granted.grant.caps.commands => {
                self.on_cmd_list(&body);
                return;
            }
            ext::Message::CmdListChanged(body) if granted.grant.caps.commands => {
                self.on_cmd_list_changed(&body);
                return;
            }
            ext::Message::Settings(body) if granted.grant.caps.pack_settings => {
                let packs = &granted.packs;
                let arrived = self
                    .pack_settings
                    .on_settings(&body, |idx| packs.iter().any(|p| p.pack_idx == idx));
                match arrived {
                    pack_settings::Arrived::Settings(pack_idx) => {
                        SessionEvent::PackSettings { pack_idx }
                    }
                    _ => return,
                }
            }
            ext::Message::SettingsResult(body) if granted.grant.caps.pack_settings => {
                match self.pack_settings.on_result(&body) {
                    pack_settings::Arrived::Answer(pack_idx, status) => {
                        SessionEvent::PackConfigured { pack_idx, status }
                    }
                    _ => return,
                }
            }
            ext::Message::BannerSeq(body) if granted.grant.caps.animated_banners => {
                match self.on_banner_seq(&body) {
                    Some(event) => event,
                    None => return,
                }
            }
            ext::Message::TileLayer(bytes) if granted.grant.caps.tile_layer => {
                SessionEvent::TileLayer(bytes)
            }
            ext::Message::StaffLevels(m) if granted.grant.caps.staff_levels => {
                // the player list reads Session::staff_tag every frame: no event
                self.staff.apply(&m);
                return;
            }
            ext::Message::HudPolicy(p) if granted.grant.caps.hud_layout => {
                // the HUD reads Session::hud_policy as it lays out: no event
                self.hud_policy = Some(p);
                return;
            }
            ext::Message::LevelFile(m) if granted.grant.caps.level_file_swap => {
                match self.level_files.apply(&m) {
                    level_files::Applied::Changed => SessionEvent::LevelFilesChanged,
                    level_files::Applied::Refused { name, reason } => {
                        log::warn!("live swap of {name} refused: {reason}; keeping what was worn");
                        return;
                    }
                    level_files::Applied::Unchanged => return,
                }
            }
            ext::Message::ShipVisual(v) if granted.grant.caps.ship_visual => {
                if !self.visuals.apply(v) {
                    log::debug!("SHIP_VISUAL for player {} not in the arena ignored", v.pid);
                    return;
                }
                SessionEvent::ShipVisual(v)
            }
            other => {
                log::debug!(
                    "dropped extension msg {:#04x} on pack_idx {}: not granted or not for a client",
                    other.msg(),
                    frame.pack_idx
                );
                return;
            }
        };
        self.events.push_back(event);
    }

    /// `BANNER_SEQ`, after a grant of `animated_banners`: assembles it (spec
    /// page `banners`, "Assembling a sequence"). The event, when there is one:
    /// new options, or a player whose shown banner changed. A part of an
    /// unfinished sequence changes nothing shown, so it has none; nor does a
    /// message for a player not in the arena, which is dropped.
    fn on_banner_seq(&mut self, body: &[u8]) -> Option<SessionEvent> {
        let m = match ext::banners::BannerSeq::decode(body) {
            Ok(m) => m,
            Err(e) => {
                log::debug!("dropped: {e}");
                return None;
            }
        };
        let pid = match &m {
            ext::banners::BannerSeq::Options(o) => {
                self.banner_seqs.push(&m).ok()?;
                return Some(SessionEvent::BannerOptions(*o));
            }
            ext::banners::BannerSeq::None { pid, .. }
            | ext::banners::BannerSeq::Pack { pid, .. } => *pid,
            ext::banners::BannerSeq::Part(p) => p.pid,
        };
        // Only players in the arena are kept, so the assembler holds at most
        // one entry per player and forgets them when they leave.
        if !self.players.contains_key(&(pid as i16)) {
            log::debug!("BANNER_SEQ for player {pid} not in the arena ignored");
            return None;
        }
        let none = ext::banners::Shown::None;
        let before = self.banner_seqs.shown(pid).unwrap_or(&none).clone();
        if let Err(e) = self.banner_seqs.push(&m) {
            log::debug!("dropped BANNER_SEQ: {e}");
            return None;
        }
        (self.banner_seqs.shown(pid).unwrap_or(&none) != &before)
            .then_some(SessionEvent::BannerSeqChanged(pid as i16))
    }

    /// `POS_EXT`, after a grant of `positions_ext`: each record moves its
    /// player as an S2C `0x28` (or, with a weapon word, `0x05`) would, at the
    /// record's full 32-bit time (`base_time + dt`). [`Session::update_position`]
    /// keeps the newest per player, comparing modulo 2^32, so an older record,
    /// in this frame or a later one, changes nothing. The frame decoded whole
    /// or not at all ([`ext::pos::PosExt::decode`]), so a bad one moves nobody.
    ///
    /// The original position packets are still accepted, before the grant and
    /// after it: a granting server stops sending them, and one that slips
    /// through orders against `POS_EXT` by time like any other update.
    ///
    /// Positions are pixels × 256 on the wire; players are kept in whole
    /// pixels (rounded down), as the original packets give them.
    fn on_pos_ext(&mut self, p: &ext::pos::PosExt) {
        for r in &p.records {
            let energy = r
                .energy
                .or_else(|| r.extra.map(|x| u16::from_le_bytes([x[0], x[1]])));
            let weapon = r.weapon.map(WeaponInfo);
            if weapon.is_some() {
                self.weapons_received = self.weapons_received.wrapping_add(1);
            }
            self.update_position(
                r.pid as i16,
                RemotePosition {
                    x: (r.x >> 8) as i16,
                    y: (r.y >> 8) as i16,
                    x_speed: r.vx,
                    y_speed: r.vy,
                    rotation: r.rotation,
                    status: r.status,
                    bounty: r.bounty,
                    energy,
                    server_ticks: r.time(p.base_time),
                    weapon: weapon.filter(|w| w.kind() != 0),
                    uplink: r.latency.map_or(0, uplink_ticks),
                },
            );
        }
    }

    /// `CAPS_ACK`: checked against what was offered. One that grants more than
    /// that, arrives unasked or repeats an earlier one is ignored, and the
    /// session carries on as it was.
    fn on_caps_ack(&mut self, ack: ext::CapsAck) {
        let Some(offer) = self.ext_offer.as_ref() else {
            log::debug!("ignored a CAPS_ACK: no CAPS was sent");
            return;
        };
        if self.ext_grant.is_some() {
            log::debug!("ignored a second CAPS_ACK");
            return;
        }
        match ext::check_ack(offer, &ack) {
            Ok(grant) => {
                log::info!(
                    "extensions on: protocol {}, {} pack(s)",
                    grant.ext_protocol,
                    ack.packs.len()
                );
                if let Some(n) = grant.caps.max_datagram {
                    self.conn.use_limits(Limits::granted(n));
                }
                // With pack_list the packs follow in PACK_LIST frames; the
                // grant is announced once they are all in.
                let list = grant.caps.pack_list.then(|| PendingList {
                    frames: ext::PackListBuilder::new(),
                    deadline_ms: self.last_now_ms.saturating_add(PACK_LIST_WAIT_MS),
                    announced: false,
                });
                let wait = list.is_some();
                self.ext_grant = Some(ExtGrant {
                    grant: grant.clone(),
                    packs: ack.packs.clone(),
                    list,
                });
                if !wait {
                    self.events.push_back(SessionEvent::ExtGranted {
                        grant,
                        packs: ack.packs,
                    });
                    self.fetch_packs();
                }
            }
            Err(e) => log::warn!("ignored a CAPS_ACK ({e}); staying classic"),
        }
    }

    /// `PACK_LIST`, after a `CAPS_ACK` that granted `pack_list`: adds the
    /// frame's packs to the list. A frame the list refuses (a changed total, a
    /// `pack_idx` already listed, too many packs) is dropped whole. Once the
    /// list is complete the grant is announced and the packs fetched; a frame
    /// after the wait ran out fetches just its own packs.
    fn on_pack_list(&mut self, frame: &ext::PackList) {
        let Some(list) = self.ext_grant.as_mut().and_then(|g| g.list.as_mut()) else {
            log::debug!("dropped PACK_LIST: pack_list not granted");
            return;
        };
        if list.frames.is_complete() {
            log::debug!("dropped PACK_LIST: the list is already complete");
            return;
        }
        if let Err(e) = list.frames.add(frame) {
            log::debug!("dropped PACK_LIST: {e}");
            return;
        }
        let (complete, announced) = (list.frames.is_complete(), list.announced);
        let packs = list.frames.packs().to_vec();
        let granted = self.ext_grant.as_mut().expect("checked above");
        let before = granted.packs.len();
        granted.packs = packs;
        if announced {
            let late = granted.packs[before..].to_vec();
            log::info!("{} more pack(s) listed after the wait", late.len());
            self.fetch_listed(late);
        } else if complete {
            self.announce_grant();
        }
    }

    /// `PACK_LIST_ADD`, a catalogue update: packs the zone added to its list
    /// during the session. Dropped whole unless `pack_list` was granted and
    /// the list is complete, or when it reuses a `pack_idx`; otherwise the
    /// packs join the list, [`SessionEvent::PacksAdded`] reports them, and
    /// they are fetched like the rest, so a required one is here before the
    /// player enters an arena that needs it.
    fn on_pack_list_add(&mut self, frame: &ext::PackListAdd) {
        let Some(list) = self.ext_grant.as_mut().and_then(|g| g.list.as_mut()) else {
            log::debug!("dropped PACK_LIST_ADD: pack_list not granted");
            return;
        };
        if let Err(e) = list.frames.add_more(frame) {
            log::debug!("dropped PACK_LIST_ADD: {e}");
            return;
        }
        // a complete list has been announced, so this follows the grant
        let packs = list.frames.packs().to_vec();
        let granted = self.ext_grant.as_mut().expect("checked above");
        granted.packs = packs;
        log::info!("the zone added {} pack(s)", frame.packs.len());
        self.events.push_back(SessionEvent::PacksAdded {
            packs: frame.packs.clone(),
        });
        self.fetch_listed(frame.packs.clone());
    }

    /// Announces a `pack_list` grant with the packs listed so far once
    /// [`PACK_LIST_WAIT_MS`] have passed without the whole list.
    fn pack_list_timeout(&mut self, now_ms: u64) {
        let due = self
            .ext_grant
            .as_ref()
            .and_then(|g| g.list.as_ref())
            .is_some_and(|l| !l.announced && now_ms >= l.deadline_ms);
        if due {
            log::warn!(
                "the zone's pack list is not complete; going on with the packs listed so far"
            );
            self.announce_grant();
        }
    }

    /// [`SessionEvent::ExtGranted`] for a `pack_list` grant, then the fetch.
    fn announce_grant(&mut self) {
        let Some(g) = self.ext_grant.as_mut() else {
            return;
        };
        if let Some(l) = g.list.as_mut() {
            l.announced = true;
        }
        log::info!("{} pack(s) listed", g.packs.len());
        self.events.push_back(SessionEvent::ExtGranted {
            grant: g.grant.clone(),
            packs: g.packs.clone(),
        });
        self.fetch_packs();
    }

    /// Where this zone's command list is kept between visits. A list saved
    /// there is shown ([`Session::commands`]) until the zone's own arrives,
    /// and each list the zone sends replaces it.
    pub fn set_command_cache(&mut self, cache: Option<commands::CommandCache>) {
        if self.commands.revision == 0
            && let Some(list) = cache.as_ref().and_then(commands::CommandCache::load)
        {
            self.commands.list = sorted(list);
        }
        self.commands.cache = cache;
    }

    /// The zone's commands this player may use, sorted by name: the list
    /// this session holds, else the one saved from an earlier visit, else
    /// none. Text in it is the zone's: show it as plain text.
    pub fn commands(&self) -> &[commands::CommandEntry] {
        &self.commands.list
    }

    /// Whether [`Session::commands`] is the zone's list as it is now, rather
    /// than a saved one or one the zone has since changed.
    pub fn commands_current(&self) -> bool {
        self.commands.current()
    }

    /// Asks the zone for its command list when the one held is not current,
    /// the zone granted `commands`, and no request is unanswered. Call it when
    /// the list is needed (the player starts a command, a pack asks), not every
    /// frame regardless. True if a request was sent.
    pub fn want_commands(&mut self) -> bool {
        let granted = self
            .ext_grant
            .as_ref()
            .is_some_and(|g| g.grant.caps.commands);
        let c = &self.commands;
        if !granted || self.playback || c.asked || c.refused || c.current() {
            return false;
        }
        let held = c.revision;
        match ext::Frame::control(ext::Message::CmdListReq(ext::commands::encode_req(held)))
            .encode(ext::Via::DATAGRAM)
        {
            Ok(bytes) => {
                self.commands.asked = true;
                self.send_bytes(&bytes, true);
                true
            }
            Err(e) => {
                log::warn!("could not ask for the command list: {e}");
                false
            }
        }
    }

    /// `CMD_LIST`: the zone's answer. One that does not decode is dropped
    /// whole, and the session does not ask again until the list changes.
    fn on_cmd_list(&mut self, body: &[u8]) {
        let c = &mut self.commands;
        c.asked = false;
        let list = match ext::commands::CmdList::decode(body) {
            Ok(l) => l,
            Err(e) => {
                log::debug!("dropped a CMD_LIST: {e}");
                c.refused = true;
                return;
            }
        };
        // Messages from the zone arrive in order, so a change it announced
        // before this answer has already been seen: the answer is current.
        if list.unchanged {
            if list.revision != c.revision || c.revision == 0 {
                log::debug!(
                    "dropped an unchanged CMD_LIST for revision {}: held {}",
                    list.revision,
                    c.revision
                );
                c.refused = true;
                return;
            }
            c.latest = c.revision;
        } else {
            c.list = sorted(list.commands);
            c.revision = list.revision;
            c.latest = list.revision;
            if let Some(cache) = c.cache.as_ref()
                && let Err(e) = cache.save(&c.list)
            {
                log::debug!("could not save {}: {e}", cache.path().display());
            }
        }
        c.refused = false;
        log::debug!("{} command(s) at revision {}", c.list.len(), c.revision);
        self.events.push_back(SessionEvent::Commands);
    }

    /// `CMD_LIST_CHANGED`: the list held is no longer current.
    fn on_cmd_list_changed(&mut self, body: &[u8]) {
        let revision = match ext::commands::decode_changed(body) {
            Ok(r) => r,
            Err(e) => {
                log::debug!("dropped a CMD_LIST_CHANGED: {e}");
                return;
            }
        };
        let c = &mut self.commands;
        c.latest = revision;
        if revision != c.revision {
            c.refused = false;
            self.events.push_back(SessionEvent::Commands);
        }
    }

    /// Where downloaded packs are kept. Without one, packs are still fetched
    /// and checked, but downloaded again on every connection.
    pub fn set_pack_cache(&mut self, cache: Option<pack::PackCache>) {
        self.pack_cache = cache;
    }

    /// Whether to fetch the packs the zone lists (the default). Off, for a
    /// program that wants the extensions' movement (`position_rate`,
    /// `POS_EXT`, `max_datagram`) without running the zone's packs, such as a
    /// bot:
    ///
    /// - the `CAPS` offers no `pack_list` and lists no cached pack, so the
    ///   zone never counts this session as holding a pack or about to;
    /// - no pack is asked for or loaded, so no [`SessionEvent::PackReady`];
    /// - each *required* listing raises [`SessionEvent::PackFailed`] at once,
    ///   saying why; optional listings are skipped without an event. An
    ///   arena that requires the pack won't let the session in: oss-server
    ///   holds a client it listed the pack to for `Extensions:PackWaitSeconds`
    ///   (for ever at 0) and then sends it elsewhere, so a program should
    ///   leave or choose another arena rather than wait.
    ///
    /// Set it before connecting.
    pub fn set_fetch_packs(&mut self, on: bool) {
        self.fetch_packs = on;
    }

    /// After a grant: every listed pack, required ones first, comes from the
    /// cache when a checked copy is there and this session's `CAPS` listed
    /// it, and is asked for with one `PACK_WANT` otherwise. A cached pack that
    /// didn't fit in the `CAPS` is fetched all the same: the zone only knows
    /// a client has a pack it listed or was sent, and an arena that requires
    /// it would never let the player in.
    fn fetch_packs(&mut self) {
        let Some(granted) = self.ext_grant.as_ref() else {
            return;
        };
        let listed = granted.packs.clone();
        self.fetch_listed(listed);
    }

    /// [`Session::fetch_packs`] for some of the listed packs.
    fn fetch_listed(&mut self, mut listed: Vec<ext::AckPack>) {
        if !self.fetch_packs {
            for listing in listed {
                if listing.required && !self.packs_failed.contains(&listing.pack.sha256) {
                    self.pack_failed(
                        listing,
                        "This session runs no packs, so an arena that requires this one \
                         will hold it out."
                            .into(),
                    );
                }
            }
            return;
        }
        let offered: std::collections::BTreeSet<[u8; 32]> = self
            .ext_offer
            .as_ref()
            .map(|o| o.packs.iter().map(|p| p.sha256).collect())
            .unwrap_or_default();
        listed.sort_by_key(|p| !p.required);
        for listing in listed {
            let sha = listing.pack.sha256;
            if self.packs_failed.contains(&sha) || self.packs_wanted.contains_key(&sha) {
                continue;
            }
            let cached = self
                .pack_cache
                .as_ref()
                .filter(|_| offered.contains(&sha))
                .and_then(|c| c.load(&sha, pack::API_VERSION, ext::PROTO));
            if let Some(found) = cached {
                self.events.push_back(SessionEvent::PackReady {
                    listing,
                    pack: Box::new(found),
                    cached: true,
                });
                continue;
            }
            let want = ext::Frame::control(ext::Message::PackWant { sha256: sha });
            match want.encode(ext::Via::DATAGRAM) {
                Ok(bytes) => {
                    self.packs_wanted.insert(sha, self.last_now_ms);
                    self.send_bytes(&bytes, true);
                }
                Err(e) => log::warn!("could not ask for pack {}: {e}", listing.pack.id),
            }
        }
    }

    /// The listing of a pack this session asked for, and when it asked
    /// (ms), taking it off the wanted list; `None` for an archive nobody
    /// asked for.
    fn answered(&mut self, sha256: &[u8; 32]) -> Option<(ext::AckPack, u64)> {
        let Some(wanted_ms) = self.packs_wanted.remove(sha256) else {
            log::debug!(
                "dropped an answer for pack {}: not asked for",
                pack::hex(sha256)
            );
            return None;
        };
        self.ext_grant
            .as_ref()?
            .packs
            .iter()
            .find(|p| p.pack.sha256 == *sha256)
            .cloned()
            .map(|listing| (listing, wanted_ms))
    }

    /// `PACK_BLOB`: hash first, then the archive checks, then the cache.
    fn on_pack_blob(&mut self, sha256: [u8; 32], zip: &[u8]) {
        let Some((listing, wanted_ms)) = self.answered(&sha256) else {
            return;
        };
        if pack::sha256(zip) != sha256 {
            self.pack_failed(
                listing,
                "The pack's archive does not match the hash the zone listed for it.".into(),
            );
            return;
        }
        match pack::validate_archive(zip, pack::API_VERSION, ext::PROTO) {
            Ok(found) => {
                // How long the download took, for docs/pack-downloads.md and
                // scripts/pack-download-e2e.sh: from PACK_WANT to the checked
                // archive, with the limits the zone sends with: a granted
                // max_datagram's, or a core peer's (512 B, 24 in flight).
                let (max_datagram, window) = match self.max_datagram() {
                    Some(n) => {
                        let l = Limits::granted(n);
                        (l.max_datagram, l.window as usize)
                    }
                    None => {
                        let c = Config::server();
                        (c.max_send, c.send_window)
                    }
                };
                log::info!(
                    "pack {} {}.{}.{} downloaded: {} bytes in {} ms from PACK_WANT to the checked archive (datagrams up to {} B, window {})",
                    listing.pack.id,
                    listing.pack.version[0],
                    listing.pack.version[1],
                    listing.pack.version[2],
                    zip.len(),
                    self.last_now_ms.saturating_sub(wanted_ms),
                    max_datagram,
                    window,
                );
                if let Some(cache) = self.pack_cache.as_ref()
                    && let Err(e) = cache.store(&sha256, zip)
                {
                    log::warn!("could not cache pack {}: {e}", listing.pack.id);
                }
                self.events.push_back(SessionEvent::PackReady {
                    listing,
                    pack: Box::new(found),
                    cached: false,
                });
            }
            Err(e) => self.pack_failed(listing, e.message),
        }
    }

    /// `PACK_UNAVAILABLE`: the pack stays inactive.
    fn on_pack_unavailable(&mut self, sha256: [u8; 32], reason: u8) {
        let Some((listing, _)) = self.answered(&sha256) else {
            return;
        };
        let why = match reason {
            1 => "it was not found".to_string(),
            2 => "it refused".to_string(),
            3 => "it is busy".to_string(),
            n => format!("reason {n}"),
        };
        self.pack_failed(
            listing,
            format!("The zone could not send this pack ({why})."),
        );
    }

    fn pack_failed(&mut self, listing: ext::AckPack, reason: String) {
        log::warn!(
            "pack {} {}.{}.{} is inactive: {reason}",
            listing.pack.id,
            listing.pack.version[0],
            listing.pack.version[1],
            listing.pack.version[2]
        );
        self.packs_failed.insert(listing.pack.sha256);
        self.events
            .push_back(SessionEvent::PackFailed { listing, reason });
    }

    /// One entry of a batched position packet (S2C `0x39`/`0x3A`).
    fn update_batched_position(
        &mut self,
        now_ms: u64,
        pid: i16,
        status: u8,
        m: oss_proto::common::PackedMotion,
    ) {
        let now_ticks = self.server_ticks(now_ms);
        let bounty = self
            .players
            .get(&pid)
            .and_then(|p| p.position)
            .map_or(0, |p| p.bounty);
        self.update_position(
            pid,
            RemotePosition {
                x: m.x as i16,
                y: m.y as i16,
                x_speed: m.x_speed,
                y_speed: m.y_speed,
                rotation: m.rotation % 40,
                status,
                bounty,
                energy: None,
                server_ticks: extend_ticks_bits(now_ticks, m.time, 10),
                weapon: None,
                // batched entries carry no latency
                uplink: 0,
            },
        );
    }

    fn update_position(&mut self, pid: i16, pos: RemotePosition) {
        self.jitter.arrival(pid, self.last_now_ms, pos.server_ticks);
        if let Some(t) = self.position_trace.as_mut() {
            t.push(TracedPosition {
                pid,
                pos,
                now_ms: self.last_now_ms,
            });
        }
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        // An update older than the newest one has a stale position, which
        // would move the ship back: it is not applied. A weapon in it was
        // still fired, so that alone is passed on.
        let stale = p
            .position
            .is_some_and(|old| (pos.server_ticks.wrapping_sub(old.server_ticks) as i32) < 0);
        if !stale {
            p.position = Some(pos);
        }
        let new_weapon = pos
            .weapon
            .is_some_and(|w| self.weapon_is_new(pid, pos.server_ticks, w));
        if !stale {
            self.events
                .push_back(SessionEvent::PlayerMoved { pid, pos });
        } else if new_weapon {
            self.events.push_back(SessionEvent::LateWeapon { pid, pos });
        }
    }

    /// Whether `pid`'s weapon `w` stamped `stamp` has not been raised yet,
    /// noting it if so. A datagram can arrive twice; the second copy, older
    /// than what followed the first, would otherwise fire it again.
    fn weapon_is_new(&mut self, pid: i16, stamp: u32, w: WeaponInfo) -> bool {
        const KEEP: usize = 16;
        let seen = self.weapons_seen.entry(pid).or_default();
        if seen.contains(&(stamp, w)) {
            return false;
        }
        if seen.len() == KEEP {
            seen.pop_front();
        }
        seen.push_back((stamp, w));
        true
    }

    fn maybe_playing(&mut self) {
        let map_ready = self.map.as_ref().is_none_or(|m| m.tiles.is_some());
        if self.entering_done
            && map_ready
            && self.state != State::Playing
            && self.state != State::Closed
        {
            self.state = State::Playing;
            self.events.push_back(SessionEvent::Playing);
        }
    }

    /// S2C `0x3B`: the zone sends the player on to another zone. Hang up on this
    /// one and say where to go; the caller connects (see
    /// [`SessionEvent::Redirected`]). A recording played back reports it and
    /// carries on, since what came after is already in the recording.
    fn on_redirect(&mut self, r: &s2c::Redirect) {
        let Some((addr, arena)) = redirect_target(r) else {
            log::warn!(
                "the zone sent a redirect with no usable address ({}.{}.{}.{} port {}); ignored",
                r.ip[0],
                r.ip[1],
                r.ip[2],
                r.ip[3],
                r.port
            );
            return;
        };
        log::info!(
            "the zone redirects to {addr}, {}",
            arena.as_deref().map_or_else(
                || "any public arena".to_string(),
                |a| format!("arena {a:?}")
            )
        );
        if !self.playback {
            self.disconnect();
        }
        self.events.push_back(SessionEvent::Redirected {
            server: addr.to_string(),
            arena,
            login_id: r.login_id,
        });
    }

    /// Offers a cached copy of the map named in [`SessionEvent::MapNeeded`]. Returns
    /// false (and changes nothing) if it doesn't match the server's checksum.
    /// A copy that matches but does not read as a map ends the visit
    /// ([`SessionEvent::MapRejected`]), since downloading it would only bring
    /// the same bytes.
    pub fn use_cached_map(&mut self, data: &[u8]) -> bool {
        let Some(info) = self.map.as_ref() else {
            return false;
        };
        if checksum::crc32(data) != info.checksum {
            return false;
        }
        let name = info.name.clone();
        self.set_map(name, data.to_vec(), false);
        true
    }

    /// Asks the server for the map named in [`SessionEvent::MapNeeded`].
    pub fn download_map(&mut self) {
        self.request_download(0);
    }

    /// A map or file transfer is running or queued. Servers put a player who
    /// requests a file into spectator mode, so take a ship only after this is false.
    pub fn downloads_pending(&self) -> bool {
        self.downloading.is_some() || !self.downloads.is_empty()
    }

    /// The extra files (LVZ) the arena listed.
    pub fn files(&self) -> &[ArenaFile] {
        &self.files
    }

    fn file_named(&self, name: &str) -> Option<&ArenaFile> {
        self.files
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
    }

    /// Offers a cached copy of extra file `name`; accepted (and reported as
    /// [`SessionEvent::FileReady`]) when its CRC matches the server's.
    pub fn use_cached_file(&mut self, name: &str, data: &[u8]) -> bool {
        let Some(f) = self.file_named(name) else {
            return false;
        };
        if checksum::crc32(data) != f.checksum {
            return false;
        }
        let name = f.name.clone();
        self.files_accepted.insert(f.index);
        if let Some(r) = self.recorder.as_mut() {
            r.file(self.last_now_ms, &name, data);
        }
        self.note_entry_file(&name, data);
        self.events.push_back(SessionEvent::FileReady {
            name,
            data: data.to_vec(),
            downloaded: false,
        });
        true
    }

    /// CRC-32 of the zone's news file, from the login reply; 0 means the zone has
    /// no news. Continuum compares this with its cached `news.txt` and only then
    /// asks (mervbot `clientprot.cpp`, which does the same).
    pub fn news_checksum(&self) -> u32 {
        self.news_checksum
    }

    /// Asks for the zone's news file (C2S `0x0D`). It arrives as an S2C `0x10`
    /// with an all-zero name, zlib-compressed, and is reported as
    /// [`SessionEvent::News`]. Does nothing when the zone has no news.
    pub fn request_news(&mut self) {
        if self.news_checksum == 0 || self.news_pending {
            return;
        }
        self.news_pending = true;
        self.send(&c2s::NewsRequest {}, true);
    }

    /// Asks for the news file only when the zone has one and `cached` (this
    /// zone's last `news.txt`, if kept) does not already match its checksum. This
    /// is what Continuum does, and mervbot with it.
    pub fn request_news_if_new(&mut self, cached: Option<&[u8]>) {
        if self.news_checksum == 0 {
            return;
        }
        if cached.is_some_and(|d| checksum::crc32(d) == self.news_checksum) {
            return;
        }
        self.request_news();
    }

    /// The zone's settings for the pack at `pack_idx` in this arena, once
    /// they arrived ([`SessionEvent::PackSettings`]).
    pub fn pack_settings(&self, pack_idx: u16) -> Option<&pack_settings::Held> {
        self.pack_settings.get(pack_idx)
    }

    /// Whether a change of the pack at `pack_idx` waits for the zone's
    /// answer.
    pub fn pack_configure_waiting(&self, pack_idx: u16) -> bool {
        self.pack_settings.is_waiting(pack_idx)
    }

    /// Asks the zone to change the settings of the pack at `pack_idx`, made
    /// against the settings held: `changes` maps a key to its new value, or
    /// to an empty value to delete it. The change goes in `SETTINGS_SET`
    /// chunks, reliably, and ends with [`SessionEvent::PackConfigured`]. The
    /// zone checks every change itself; this checks only what the session
    /// knows, and sends nothing when it fails.
    pub fn configure_pack(
        &mut self,
        pack_idx: u16,
        changes: &pack_settings::Entries,
    ) -> Result<(), pack_settings::ConfigureError> {
        use pack_settings::ConfigureError;
        let Some(max_frame) = self
            .ext_grant
            .as_ref()
            .filter(|g| g.grant.caps.pack_settings)
            .map(|g| g.grant.max_frame)
        else {
            return Err(ConfigureError::Unavailable);
        };
        if self.playback {
            return Err(ConfigureError::Unavailable);
        }
        let held = self.pack_settings.check(pack_idx, changes)?;
        let (epoch, base) = (held.epoch, held.revision);
        let request = self.pack_settings.start(pack_idx, self.last_now_ms);
        let frames: Result<Vec<Vec<u8>>, ext::ExtError> = ext::settings::split_set(
            pack_idx, request, epoch, base, changes, max_frame,
        )
        .and_then(|bodies| {
            bodies
                .into_iter()
                .map(|b| {
                    ext::Frame::control(ext::Message::SettingsSet(b))
                        .encode(ext::Via::Datagram { max_frame })
                })
                .collect()
        });
        match frames {
            Ok(frames) => {
                for f in frames {
                    self.send_bytes(&f, true);
                }
                Ok(())
            }
            Err(e) => {
                log::debug!("pack settings change for pack_idx {pack_idx} not sent: {e}");
                self.pack_settings.cancel(pack_idx);
                Err(ConfigureError::Invalid)
            }
        }
    }

    /// Drops the pack settings held; a change still waiting ends as
    /// `"unavailable"`.
    fn drop_pack_settings(&mut self) {
        for pack_idx in self.pack_settings.clear() {
            self.events.push_back(SessionEvent::PackConfigured {
                pack_idx,
                status: "unavailable",
            });
        }
    }

    /// Sends a pack's `DATA` payload on `pack_idx`, reliably. Nothing is sent,
    /// and `false` is returned, unless the zone granted extensions on this
    /// connection and listed a pack on that `pack_idx`, and the frame fits in
    /// one datagram.
    pub fn send_ext_data(&mut self, pack_idx: u16, payload: &[u8]) -> bool {
        let listed = self
            .ext_grant
            .as_ref()
            .is_some_and(|g| g.packs.iter().any(|p| p.pack_idx == pack_idx));
        if !listed || self.playback {
            return false;
        }
        match ext::Frame::data(pack_idx, payload.to_vec()).encode(ext::Via::DATAGRAM) {
            Ok(bytes) => {
                self.send_bytes(&bytes, true);
                true
            }
            Err(e) => {
                log::debug!("pack DATA on {pack_idx} not sent: {e}");
                false
            }
        }
    }

    /// Changes arena, as Continuum's `?go` does: no argument (or an empty one) for
    /// any public arena, a number for that public arena, any other text for a named
    /// arena. nullspace `ChatController::HandleInputCommands`.
    pub fn change_arena(&mut self, arena: &str) {
        let arena = arena.trim();
        let (arena_type, name) = arena_target(arena);
        self.cfg.arena = (!arena.is_empty()).then(|| arena.to_string());
        let ship = self.me().map_or(self.cfg.ship, |p| p.ship).min(SPECTATOR);
        let go = GoArena {
            ship,
            allow_audio: 0,
            obscenity_filter: 0,
            x_res: self.cfg.resolution.0 as i16,
            y_res: self.cfg.resolution.1 as i16,
            arena_type,
            arena: name,
            optional_graphics: self.optional_graphics(),
        };
        self.send(&go, true);
        self.state = State::EnteringArena;
    }

    /// The arena-entry packet's optional-graphics byte, chosen by the kind of
    /// connection (see [`SessionConfig::want_lvz`] for what the byte does).
    ///
    /// - **Continuum-encrypted**: `0`. The zone already lists a Continuum client
    ///   every file it needs; the byte would add the ones the arena marks
    ///   optional, which real Continuum is never sent. A player there downloaded
    ///   3.3 MB entering one arena, more than Continuum would have.
    /// - **Any other kind**: `1`, because for a client the zone does not take for
    ///   Continuum the byte is the only way to be offered any graphics at all.
    /// - **Not wanted at all** (a bot): no byte, the shorter form of the packet.
    fn optional_graphics(&self) -> Option<u8> {
        if !self.cfg.want_lvz {
            return None;
        }
        let continuum = matches!(self.conn.cipher_kind(), Some(CipherKind::Continuum));
        Some(u8::from(!continuum))
    }

    /// Downloads extra file `name`. Transfers run one at a time, after the map.
    pub fn download_file(&mut self, name: &str) {
        if let Some(index) = self.file_named(name).map(|f| f.index) {
            self.request_download(index);
        }
    }

    fn request_download(&mut self, index: u16) {
        if self.downloads.contains(&index) {
            return;
        }
        self.downloads.push_back(index);
        self.next_download();
    }

    /// What the transfer in flight is fetching: index 0 is the arena's map, anything
    /// else one of the files it listed.
    fn transfer_name(&self) -> String {
        match self.downloading {
            Some(0) => self
                .map
                .as_ref()
                .map(|m| m.name.clone())
                .unwrap_or_default(),
            Some(i) => self
                .files
                .iter()
                .find(|f| f.index == i)
                .map(|f| f.name.clone())
                .unwrap_or_default(),
            None => String::new(),
        }
    }

    fn next_download(&mut self) {
        if self.downloading.is_some() {
            return;
        }
        if let Some(index) = self.downloads.pop_front() {
            self.downloading = Some(index);
            let index = (index != 0).then_some(index);
            self.send(&MapRequest { index }, true);
        }
    }

    /// S2C `0x10`. An all-zero name is the news file and `server.set` is the
    /// arena settings `?quickfix` asked for; any other file is a transfer this
    /// client never starts, so it is only logged.
    fn on_news(&mut self, name: &FixedStr<16>, data: &[u8]) {
        let name = fixed_to_string(name.as_bytes());
        if name.eq_ignore_ascii_case(quickfix::FILE_NAME) {
            let now = self.last_now_ms;
            let asked = self
                .settings_asked_ms
                .is_some_and(|t| now.saturating_sub(t) <= quickfix::ASK_WINDOW_MS);
            if asked {
                self.settings_asked_ms = None;
            }
            let lines = quickfix::parse_server_set(data);
            self.events
                .push_back(SessionEvent::ArenaSettings { lines, asked });
            return;
        }
        if !name.is_empty() {
            log::debug!("ignoring an incoming file we did not ask for: {name}");
            return;
        }
        self.news_pending = false;
        let text = match map::inflate(data) {
            Ok(d) => d,
            Err(e) => {
                log::warn!("the zone's news file is corrupt: {e}");
                return;
            }
        };
        // News is plain text; zones write it in the Windows code page, so anything
        // that is not UTF-8 is read as Latin-1 rather than dropped.
        let text = match String::from_utf8(text) {
            Ok(t) => t,
            Err(e) => e.into_bytes().iter().map(|&b| b as char).collect(),
        };
        self.events.push_back(SessionEvent::News(text));
    }

    /// A listed level file was accepted. A swap or removal in this arena that
    /// already decided it wins: the copy is kept out of
    /// [`Session::level_files`], and the front end skips it
    /// ([`level_files::LevelFiles::decided`]).
    fn note_entry_file(&mut self, name: &str, data: &[u8]) {
        if !self.level_files.entry_file(name, data) {
            log::info!("{name}: a live swap in this arena already decided it; keeping the swap");
        }
    }

    /// A listed file arrived. It is used only if its CRC is the one the zone
    /// listed, as the map is: a damaged copy is asked for once more, and a second
    /// one leaves the file out ([`SessionEvent::FileRejected`]). The visit goes
    /// on without it, since no answer to the zone depends on the files.
    fn on_file_data(&mut self, file: &ArenaFile, data: Vec<u8>) {
        if self.files_accepted.contains(&file.index) {
            log::debug!(
                "{} arrived again; keeping the copy already checked",
                file.name
            );
            return;
        }
        let got = checksum::crc32(&data);
        if got == file.checksum {
            self.files_accepted.insert(file.index);
            if let Some(r) = self.recorder.as_mut() {
                r.file(self.last_now_ms, &file.name, &data);
            }
            self.note_entry_file(&file.name, &data);
            self.events.push_back(SessionEvent::FileReady {
                name: file.name.clone(),
                data,
                downloaded: true,
            });
            return;
        }
        let problem = format!(
            "its checksum is {got:08x}, not the {:08x} the zone listed",
            file.checksum
        );
        self.file_copy_failed(file, problem);
    }

    /// A copy of a listed file could not be used (`problem` says why): asked for
    /// once more, ahead of the queue, and left out after the second.
    fn file_copy_failed(&mut self, file: &ArenaFile, problem: String) {
        let bad = self.files_bad.entry(file.index).or_insert(0);
        *bad = bad.saturating_add(1);
        let bad = *bad;
        if self.playback {
            log::warn!(
                "{} in the recording is damaged ({problem}); not used",
                file.name
            );
        } else if bad < MAX_BAD_FILE_DOWNLOADS {
            log::warn!(
                "{} arrived damaged ({problem}); asking for it again",
                file.name
            );
            self.downloads.retain(|&i| i != file.index);
            self.downloads.push_front(file.index);
        } else {
            log::warn!(
                "{} arrived damaged again ({problem}); left out of this arena",
                file.name
            );
            self.events.push_back(SessionEvent::FileRejected {
                name: file.name.clone(),
                reason: problem,
            });
        }
    }

    /// The map arrived. It is used only if its CRC is the one the zone announced:
    /// the map is part of every security answer, so a map known to be wrong would
    /// be an answer known to be wrong. A damaged copy is asked for once more; a
    /// second one ends the visit with [`SessionEvent::MapRejected`], and any
    /// security check waiting for the map is never answered.
    fn on_map_data(&mut self, compressed: &[u8]) {
        let Some(info) = self.map.as_ref() else {
            return;
        };
        if info.tiles.is_some() {
            // A repeat of a map already accepted changes nothing.
            log::debug!(
                "map {} arrived again; keeping the copy already checked",
                info.name
            );
            return;
        }
        let name = info.name.clone();
        let expected = info.checksum;
        let problem = match map::inflate(compressed) {
            Ok(data) => {
                let got = checksum::crc32(&data);
                if got == expected {
                    self.set_map(name, data, true);
                    return;
                }
                format!("its checksum is {got:08x}, not the {expected:08x} the zone announced")
            }
            Err(e) => format!("it does not decompress ({e})"),
        };
        self.map_copy_failed(name, problem);
    }

    /// A copy of the map could not be used (`problem` says why): asked for once
    /// more, ahead of the queue, and after the second the visit ends.
    fn map_copy_failed(&mut self, name: String, problem: String) {
        let bad = match self.map.as_mut() {
            Some(info) => {
                info.bad_downloads = info.bad_downloads.saturating_add(1);
                info.bad_downloads
            }
            None => return,
        };
        if self.playback {
            // A recording is played as it was; there is no zone to ask again.
            log::warn!("map {name} in the recording is damaged ({problem}); not used");
        } else if bad < MAX_BAD_MAP_DOWNLOADS {
            log::warn!("map {name} arrived damaged ({problem}); asking for it again");
            // Ahead of any files still queued: a security check may be waiting
            // for the map, and the files are not.
            self.downloads.retain(|&i| i != 0);
            self.downloads.push_front(0);
        } else {
            self.reject_map(name, format!("arrived damaged twice ({problem})"));
        }
    }

    /// The transfer in flight was cancelled: by the zone, or by the transport
    /// because it was not a transfer it could take (too large, or inconsistent
    /// from one piece to the next). Nothing more will arrive for that request,
    /// so it counts as a damaged copy: asked for again once, then the map is
    /// refused or the file left out. Before this, the session kept waiting for
    /// it, a security check held for the map was never answered, and the
    /// client never left its download screen.
    ///
    /// The retry is not swallowed by the transport's "ignore the rest of the
    /// cancelled transfer" state: the zone acknowledges the cancel (`00 0C`,
    /// ASSS `net.c` and oss-net alike), which clears it, before it can answer
    /// the new request.
    fn on_transfer_cancelled(&mut self) {
        self.on_transfer_failed("its transfer was cancelled");
    }

    /// The request in flight will bring nothing usable (`problem` says why).
    fn on_transfer_failed(&mut self, problem: &str) {
        let Some(index) = self.downloading.take() else {
            log::debug!("a transfer nobody asked for failed ({problem})");
            return;
        };
        let problem = problem.to_string();
        if index == 0 {
            match self.map.as_ref() {
                Some(m) if m.tiles.is_none() => {
                    let name = m.name.clone();
                    self.map_copy_failed(name, problem);
                }
                _ => {}
            }
        } else if let Some(f) = self.files.iter().find(|f| f.index == index).cloned()
            && !self.files_accepted.contains(&index)
        {
            self.file_copy_failed(&f, problem);
        }
        if self.state != State::Closed {
            self.next_download();
        }
    }

    /// Ends the visit because the map cannot be used ([`SessionEvent::MapRejected`]):
    /// every security answer carries the map, so playing on would only answer
    /// with a checksum known to be wrong. A check waiting for the map stays
    /// unanswered. Playback, which has no zone to answer, only logs it.
    fn reject_map(&mut self, name: String, reason: String) {
        if self.playback {
            log::warn!("map {name} in the recording {reason}; not used");
            return;
        }
        log::error!("map {name} {reason}; leaving the zone");
        self.downloads.clear();
        self.events
            .push_back(SessionEvent::MapRejected { name, reason });
        self.disconnect();
    }

    fn set_map(&mut self, name: String, data: Vec<u8>, downloaded: bool) {
        // Its CRC is the zone's, so another copy would be the same bytes: there
        // is nothing to ask for again. An empty map in its place would answer
        // every check with a checksum known to be wrong.
        let tiles = match oss_formats::Level::parse(&data) {
            // The grid as servers hold it, with large asteroids, stations and
            // wormholes covering their whole area. ASSS (`mapdata.c`,
            // `read_plain_tile_data`), Subspace Server .NET (`BasicLvl.cs`,
            // `ReadPlainTileData`) and oss-server all compute the checksum
            // they expect from that grid; the plain one differs wherever an
            // object covers a wall listed before it.
            Ok(level) => level.server_tile_grid().0.cells().to_vec(),
            Err(e) => {
                self.reject_map(
                    name,
                    format!("has the zone's checksum but does not read as a map ({e})"),
                );
                return;
            }
        };
        if let Some(info) = self.map.as_mut() {
            info.tiles = Some(tiles);
        }
        if let Some(r) = self.recorder.as_mut() {
            r.file(self.last_now_ms, &name, &data);
        }
        self.events.push_back(SessionEvent::MapReady {
            name,
            data,
            downloaded,
        });
        self.answer_held_check();
        self.maybe_playing();
    }

    fn on_security(&mut self, now_ms: u64, s: &s2c::Security) {
        self.events.push_back(SessionEvent::Seeds {
            green_seed: s.green_seed,
            door_seed: s.door_seed,
            timestamp: s.timestamp,
        });
        if s.key == 0 {
            log::debug!("seeds only: no security challenge");
            return;
        }
        if self.check_must_wait() {
            log::info!(
                "{}",
                challenge_line(s.key, Challenge::Waiting(self.waiting_for()))
            );
            self.pending_security = Some(s.key);
        } else {
            self.answer_security(now_ms, s.key);
        }
    }

    /// What a held security check is waiting for, in the order
    /// [`Session::check_must_wait`] tests it.
    fn waiting_for(&self) -> &'static str {
        if self.settings_raw.is_empty() {
            "the arena's settings"
        } else if self.map.is_some() {
            "the map"
        } else {
            "the end of the arena entry"
        }
    }

    /// Whether a security check has to wait: for the arena's settings, which
    /// every answer checksums; for a map the zone announced and that is still on
    /// its way; or, with no map announced, for the end of the arena entry
    /// (S2C `0x02`), since servers announce the map before it (ASSS
    /// `arenaman.c` sends `0x29`, then `0x02`) and only then is "no map" known.
    /// Answering earlier would send a checksum known to be wrong, where it
    /// used to send 0 for missing settings.
    fn check_must_wait(&self) -> bool {
        self.settings_raw.is_empty()
            || match &self.map {
                Some(m) => m.tiles.is_none(),
                None => !self.entering_done,
            }
    }

    /// Answers a held security check once nothing it needs is missing.
    fn answer_held_check(&mut self) {
        if self.pending_security.is_some() && !self.check_must_wait() {
            let key = self.pending_security.take().expect("checked above");
            self.answer_security(self.last_now_ms, key);
        }
    }

    /// A packet of a known type that did not decode. Most are dropped, as
    /// before: nothing is built from them. Two are refused instead, because a
    /// security answer is built from each and neither can be asked for again:
    /// unreadable settings would leave the previous ones (or none) in every
    /// answer, and an unreadable map announcement would leave no map, or the
    /// previous arena's. A map-data packet that does not decode is a failed
    /// copy of whatever is being fetched.
    fn on_unreadable(&mut self, kind: u8, error: &str) {
        match kind {
            s2c::kind::SETTINGS | s2c::kind::MAP_FILENAME => {
                let what = if kind == s2c::kind::SETTINGS {
                    "arena settings"
                } else {
                    "map announcement"
                };
                self.refuse(format!(
                    "The zone sent its {what} in a form this client cannot read ({error})"
                ));
            }
            s2c::kind::MAP_DATA if !self.playback => {
                log::warn!("a file transfer arrived malformed ({error})");
                self.on_transfer_failed("it arrived malformed");
            }
            _ => log::debug!("bad S2C packet {kind:#04x}: {error}"),
        }
    }

    /// Ends the visit because the zone sent something the session needs and
    /// cannot use ([`SessionEvent::Refused`]). Playback only logs it.
    fn refuse(&mut self, reason: String) {
        if self.playback {
            log::warn!("{reason}; in a recording, played on");
            return;
        }
        log::error!("{reason}; leaving the zone");
        self.pending_security = None;
        self.downloads.clear();
        self.events.push_back(SessionEvent::Refused { reason });
        self.disconnect();
    }

    fn answer_security(&mut self, now_ms: u64, key: u32) {
        let settings_checksum = if self.settings_raw.is_empty() {
            0
        } else {
            checksum::settings_checksum(key, &self.settings_raw)
        };
        let tiles = self.map.as_ref().and_then(|m| m.tiles.as_ref());
        let map_checksum = tiles
            .map(|t| {
                checksum::map_checksum(key, |x, y| {
                    if (0..1024).contains(&x) && (0..1024).contains(&y) {
                        t[y as usize * 1024 + x as usize]
                    } else {
                        0
                    }
                })
            })
            // No map announced by the end of the arena entry: the zone has
            // none (see `check_must_wait`). ASSS's `GetChecksum`
            // (`mapdata.c`) then returns the key itself, which is the sum over
            // an empty map; Subspace Server .NET does not check the field.
            .unwrap_or_else(|| checksum::map_checksum(key, |_, _| 0));
        log::debug!(
            "security check {key:08x}: settings checksum {settings_checksum:08x}, \
             map checksum {map_checksum:08x}"
        );
        // The profile supplies only what depends on the client binary; everything
        // above and below it is the same for either client.
        let answer = self.cfg.client.security(SecurityChallenge {
            key,
            map_crc32: tiles.map(|t| checksum::map_crc32(t)),
        });
        // One line for every challenge, whichever profile answers it, so that a
        // live run says what the zone asked. A profile that answers in the
        // Continuum form names itself in a line of its own, so the session's
        // goes to the debug log there rather than saying it twice.
        let line = challenge_line(
            key,
            Challenge::Answered {
                continuum_form: answer.continuum.is_some(),
            },
        );
        if answer.continuum.is_some() {
            log::debug!("{line}");
        } else {
            log::info!("{line}");
        }
        let ping = (self.conn.rtt_ms() / 10).min(u16::MAX as u64) as u16;
        let stats = self.conn.stats();
        let resp = SecurityResponse {
            weapon_count: self.weapons_received,
            settings_checksum,
            exe_checksum: answer.exe_checksum,
            map_checksum,
            s2c_slow_total: 0,
            s2c_fast_total: stats.datagrams_received.min(u32::MAX as u64) as u32,
            s2c_slow_current: 0,
            s2c_fast_current: 0,
            s2c_reliable_out: 0,
            ping_last: ping,
            ping_average: ping,
            ping_low: ping,
            ping_high: ping,
            slow_frame: 0,
            continuum: answer.continuum,
        };
        self.send(&resp, true);
        self.flush(now_ms);
    }

    /// Ticks between position packets for your current ship (Continuum sends every
    /// `SendPositionDelay` ticks while playing, once a second as a spectator).
    /// When the zone granted `position_rate`, the granted delay is used while
    /// in a ship if it is the shorter one ([`Session::position_rate`]).
    pub fn position_interval(&self) -> u32 {
        let ship = self.me().map(|p| p.ship).unwrap_or(SPECTATOR);
        if ship == SPECTATOR {
            return 100;
        }
        let zone = self
            .settings
            .as_ref()
            .map(|s| s.send_position_delay().max(5) as u32)
            .unwrap_or(20);
        self.position_rate()
            .map_or(zone, |d| zone.min(u32::from(d)))
    }

    /// The `max_datagram` the zone granted, in bytes, if it did: the session
    /// sends datagrams of up to this size, with up to 64 reliable packets in
    /// flight. `None` means the original limits (512 bytes).
    pub fn max_datagram(&self) -> Option<u16> {
        self.ext_grant
            .as_ref()
            .and_then(|g| g.grant.caps.max_datagram)
    }

    /// The delay between position packets the zone granted with
    /// `position_rate`, in ticks, if it did.
    pub fn position_rate(&self) -> Option<u8> {
        self.ext_grant
            .as_ref()
            .and_then(|g| g.grant.caps.position_rate)
    }

    /// Starts (or stops) keeping every position update the session decodes,
    /// for [`Session::take_traced_positions`]. Off by default. A measuring
    /// tool needs this: [`SessionEvent::PlayerMoved`] only says that a
    /// player moved, and by the time it is read the player's position may
    /// already be a later update from the same datagram or pump.
    pub fn trace_positions(&mut self, on: bool) {
        self.position_trace = on.then(Vec::new);
    }

    /// The position updates decoded since the last call, oldest first,
    /// including those dropped as out of order. Empty unless
    /// [`Session::trace_positions`] is on.
    pub fn take_traced_positions(&mut self) -> Vec<TracedPosition> {
        self.position_trace
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Records the steering controls of the tick just simulated: thrust
    /// (forward, backward) and turn (left, right). Call it every tick while in a
    /// ship. When they differ from those the last position packet went out
    /// with, [`Session::position_due`] says so at once rather than at the next
    /// send interval, at most one packet every [`STEER_SEND_TICKS`] ticks, so
    /// other players see a change of course as early as the network allows.
    pub fn set_steering(&mut self, input: &oss_sim::ShipInput) {
        self.steering = u8::from(input.forward)
            | u8::from(input.backward) << 1
            | u8::from(input.left) << 2
            | u8::from(input.right) << 3;
    }

    /// Whether a position update is due: the send interval has passed
    /// ([`Session::position_interval`]), or the steering controls changed since
    /// the last one ([`Session::set_steering`]) and at least
    /// [`STEER_SEND_TICKS`] ticks have passed.
    pub fn position_due(&self, now_ms: u64) -> bool {
        if self.state != State::Playing {
            return false;
        }
        let now = self.server_ticks(now_ms);
        let interval = if self.steering != self.steering_sent
            && self.me().is_some_and(|p| p.ship != SPECTATOR)
        {
            self.position_interval().min(STEER_SEND_TICKS)
        } else {
            self.position_interval()
        };
        // Signed, because the last stamp can be *ahead* of the clock: when two
        // packets fall in one tick `send_position` stamps the second one a tick
        // later, which a weapon fired just after a routine update does all the
        // time. Read unsigned, that one-tick lead is a difference of four
        // thousand million, so every later call says "due" and the client sends a
        // position packet per frame for the rest of the session.
        self.last_position_ticks
            .is_none_or(|t| (now.wrapping_sub(t) as i32) >= interval as i32)
    }

    /// Sends your position (also used to fire weapons: set `pos.weapon`).
    pub fn send_position(&mut self, now_ms: u64, pos: &OwnPosition) {
        let mut time = self.server_ticks(now_ms);
        // The server drops updates that aren't newer than the last one.
        if let Some(last) = self.last_position_ticks
            && (time.wrapping_sub(last) as i32) <= 0
        {
            time = last.wrapping_add(1);
        }
        self.last_position_ticks = Some(time);
        self.steering_sent = self.steering;
        let (x, y) = if pos.dead { (-1, -1) } else { (pos.x, pos.y) };
        let packet = C2SPosition {
            rotation: (pos.rotation % 40) as i8,
            time,
            x_speed: pos.x_speed,
            y,
            checksum: 0,
            status: pos.status,
            x,
            y_speed: pos.y_speed,
            bounty: pos.bounty,
            energy: pos.energy,
            weapon: pos.weapon,
            extra: None,
        };
        // Weapon packets matter more than plain movement: send those reliably,
        // and urgent, since a weapon is drawn the moment it arrives. A lost
        // datagram is then repeated after 20 ms instead of waiting a whole
        // retransmission timeout (oss-client#119).
        if pos.weapon.kind() != 0 {
            self.buf.clear();
            packet.encode(&mut self.buf);
            let data = std::mem::take(&mut self.buf);
            self.send_urgent_bytes(&data);
            self.buf = data;
        } else {
            self.send(&packet, false);
        }
        self.net.positions_out.add(C2SPosition::LEN);
        self.flush(now_ms);
    }

    /// Sends a chat message. `target` is the player id for private messages.
    pub fn send_chat(&mut self, kind: u8, target: i16, text: &str) {
        let body = ChatBody {
            kind,
            sound: 0,
            pid: target,
            text: text.as_bytes().to_vec(),
        };
        if quickfix::is_settings_command(text) {
            self.settings_asked_ms = Some(self.last_now_ms);
        }
        self.send(&c2s::C2SChat(body), true);
    }

    /// Sends setting changes for the arena (C2S `0x1D`), split over as many
    /// packets as they need, and returns how many packets went. With
    /// `permanent` false the zone keeps them only until it restarts. The zone
    /// sends no answer except [`SessionEvent::SettingsRefused`]; nothing is sent
    /// when any change can't be.
    pub fn send_setting_changes(
        &mut self,
        changes: &[quickfix::Change],
        permanent: bool,
    ) -> Result<usize, quickfix::ChangeError> {
        let packets = quickfix::encode_changes(changes, permanent)?;
        for p in &packets {
            let mut data = Vec::new();
            p.encode(&mut data);
            self.send_bytes(&data, true);
        }
        if !packets.is_empty() {
            self.settings_sent_ms = Some(self.last_now_ms);
        }
        Ok(packets.len())
    }

    /// Sends your banner (C2S `0x19`): [`BANNER_WIDTH`] by [`BANNER_HEIGHT`]
    /// palette indices, row by row. A zone takes it only while you are a
    /// spectator, and may refuse it (for points, say) without a word.
    pub fn set_banner(&mut self, pixels: &[u8; BANNER_BYTES]) {
        let mut data = Vec::new();
        c2s::SetBanner {
            banner: oss_proto::wire::Raw(*pixels),
        }
        .encode(&mut data);
        self.send_bytes(&data, true);
    }

    /// Asks the server to place a brick at tile (x, y) (C2S `0x1C`).
    pub fn send_brick(&mut self, x: i16, y: i16) {
        self.send(&c2s::DropBrick { x, y }, true);
    }

    /// Reports that you picked up the green on tile (x, y) (C2S `0x07`). Reliable
    /// when the arena's `TakePrizeReliable` says so.
    pub fn send_take_green(&mut self, now_ms: u64, x: u16, y: u16, prize: i32) {
        let reliable = self
            .settings()
            .is_some_and(|cs| cs.take_prize_reliable() != 0);
        let time = self.server_ticks(now_ms);
        self.send(
            &c2s::TakeGreen {
                time,
                x: x.min(i16::MAX as u16) as i16,
                y: y.min(i16::MAX as u16) as i16,
                prize: prize.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            },
            reliable,
        );
    }

    /// Asks to pick up (or claim) flag `id` (C2S `0x13`).
    pub fn pickup_flag(&mut self, id: u16) {
        self.send(&c2s::PickupFlag { flag_id: id as i16 }, true);
    }

    /// Drops every flag you carry (C2S `0x15`).
    pub fn drop_flags(&mut self) {
        self.send(&c2s::DropFlags {}, true);
    }

    /// Attaches to `pid` as a turret, or detaches with -1 (C2S `0x10`).
    pub fn attach(&mut self, pid: i16) {
        self.send(&c2s::AttachTo { pid }, true);
    }

    /// Detaches everyone attached to you (C2S `0x14`).
    pub fn detach_turrets(&mut self) {
        self.send(&c2s::TurretKickoff {}, true);
    }

    /// Asks to pick up ball `id` (C2S `0x20`); `time` is the ball's last update time.
    pub fn pickup_ball(&mut self, id: u8, time: u32) {
        self.send(&c2s::PickupBall { ball_id: id, time }, true);
    }

    /// Shoots the ball you carry (C2S `0x1F`): pixels and pixels per 10 s.
    pub fn shoot_ball(&mut self, now_ms: u64, id: u8, pos: (i16, i16), vel: (i16, i16)) {
        let pid = self.pid().unwrap_or(-1);
        let time = self.server_ticks(now_ms);
        self.send(
            &c2s::ShootBall {
                ball_id: id,
                x: pos.0,
                y: pos.1,
                x_speed: vel.0,
                y_speed: vel.1,
                pid,
                time,
            },
            true,
        );
    }

    /// Reports ball `id` entering a goal at tile (x, y) (C2S `0x21`).
    pub fn goal(&mut self, id: u8, x: i16, y: i16) {
        self.send(&c2s::Goal { ball_id: id, x, y }, true);
    }

    /// Reports that your crown timer ran out (C2S `0x1E`).
    pub fn crown_expired(&mut self) {
        self.send(&c2s::KothExpired {}, true);
    }

    /// Asks for player `pid`'s extra data while spectating them (C2S `0x08`); -1
    /// stops.
    pub fn spectate(&mut self, pid: i16) {
        self.send(&c2s::SpecRequest { pid }, true);
    }

    /// Reports your death (C2S `0x05`).
    pub fn send_death(&mut self, killer: i16, bounty: u16) {
        self.buf.clear();
        c2s::Death {
            killer,
            bounty: bounty.min(i16::MAX as u16) as i16,
        }
        .encode(&mut self.buf);
        let data = std::mem::take(&mut self.buf);
        self.send_urgent_bytes(&data);
        self.buf = data;
    }

    pub fn set_ship(&mut self, ship: u8) {
        self.send(
            &SetShip {
                ship: ship.min(SPECTATOR),
            },
            true,
        );
    }

    pub fn set_freq(&mut self, freq: i16) {
        self.send(&SetFreq { freq }, true);
    }
}

/// The most a remote update's relayed uplink latency counts for (ticks): half
/// a second one way. The figure is the zone's receive time less the sender's
/// own stamp, so a sender whose clock is badly out would otherwise have its
/// ship thrown far ahead.
pub const MAX_UPLINK_TICKS: u8 = 50;

/// A relayed uplink latency (ticks), capped at [`MAX_UPLINK_TICKS`].
fn uplink_ticks(latency: u8) -> u8 {
    latency.min(MAX_UPLINK_TICKS)
}

/// Extends a 16-bit server timestamp to the full tick count nearest `now`.
fn extend_ticks(now: u32, low: u16) -> u32 {
    extend_ticks_bits(now, low, 16)
}

/// [`extend_ticks`] for a timestamp that carries only its low `bits` bits, the
/// 10 of a batched position entry being the short one.
fn extend_ticks_bits(now: u32, low: u16, bits: u32) -> u32 {
    let span = 1u32 << bits;
    let half = (span / 2) as i32;
    let candidate = (now & !(span - 1)) | (u32::from(low) & (span - 1));
    let diff = candidate.wrapping_sub(now) as i32;
    if diff > half {
        candidate.wrapping_sub(span)
    } else if diff < -half {
        candidate.wrapping_add(span)
    } else {
        candidate
    }
}

/// Where an S2C `0x3B` points: the zone's address and the arena to enter there
/// (`None` for any public arena). `None` when there is no address to go to.
///
/// **The address is the four bytes reversed**, `d c b a` on the wire for
/// `a.b.c.d`: the dotted address read as a big-endian number and written
/// little-endian. That is what Subspace Server .NET sends
/// (`Packets/Game/S2C_Redirect.cs` with `Modules/Redirect.cs` `TryGetIPv4`),
/// and what a live zone was seen to send, checked against the address the
/// directory servers list for the zone it pointed at. It is also the order the
/// login packet's own server address goes out in (see `udp.rs`). ASSS 1.4.4's
/// `core/redirect.c` writes `s_addr` instead, which is network order, the other
/// way round; the live zone settles it.
///
/// The arena follows the arena-entry packet's types: a name when one is sent, a
/// public arena's number when the type is one (0 and up), otherwise any public
/// arena.
fn redirect_target(r: &s2c::Redirect) -> Option<(std::net::SocketAddrV4, Option<String>)> {
    let [d, c, b, a] = r.ip;
    let ip = std::net::Ipv4Addr::new(a, b, c, d);
    if ip.is_unspecified() || r.port == 0 {
        return None;
    }
    let name = fixed_to_string(r.arena.as_bytes());
    let arena = if !name.is_empty() {
        Some(name)
    } else if r.arena_type >= 0 {
        Some(r.arena_type.to_string())
    } else {
        None
    };
    Some((std::net::SocketAddrV4::new(ip, r.port), arena))
}

fn fixed_to_string(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim_end().to_string()
}

/// How Continuum encodes a `?go` argument: nothing is any public arena, digits are
/// that public arena's number in the type field, anything else is a named arena
/// (nullspace `ChatController::HandleInputCommands`).
fn arena_target(arena: &str) -> (i16, FixedStr<16>) {
    if arena.is_empty() {
        (c2s::arena_type::ANY_PUBLIC, FixedStr::default())
    } else if let Ok(n) = arena.parse::<u16>() {
        (n.min(i16::MAX as u16) as i16, FixedStr::default())
    } else {
        (c2s::arena_type::NAMED, FixedStr::new(arena.as_bytes()))
    }
}

/// The era a login is sent under: the one the connection's mechanism declares,
/// when the session knows its mechanism, and otherwise the one its cipher's kind
/// implies.
///
/// The mechanism comes first because it is the one that knows: a cipher from
/// outside oss-core reports [`CipherKind::Other`], which says nothing, while its
/// mechanism declares an era like any other.
pub(crate) fn login_era(
    mechanism: Option<&security::MechanismInUse>,
    cipher: Option<CipherKind>,
) -> Option<Era> {
    mechanism
        .and_then(security::MechanismInUse::era)
        .or_else(|| era_of_cipher(cipher))
}

/// The era a built-in cipher's kind implies, for a session that does not know
/// its mechanism. `None` means "cannot tell": [`CipherKind`] is
/// `#[non_exhaustive]` and [`CipherKind::Other`] is the `Cipher` trait's default.
pub(crate) fn era_of_cipher(cipher: Option<CipherKind>) -> Option<Era> {
    match cipher? {
        // A VIE handshake that ended unencrypted is still the VIE module as far as
        // the zone is concerned.
        CipherKind::Vie | CipherKind::None => Some(Era::SubSpace),
        CipherKind::OpenSec => Some(Era::Modern),
        CipherKind::Continuum => Some(Era::Continuum),
        _ => None,
    }
}

/// Whether a login form and the era of the connection it will be sent under
/// disagree, and what to say about it.
///
/// A zone picks the login form it expects from the **encryption**, not from the
/// packet's type byte — ASSS `core.c`'s `PLogin` is registered for both `0x09` and
/// `0x24` and checks the length against `p->type`, which `net.c` takes from the
/// encryption module. oss-server does the same: its transport classifies a connection
/// from the conn-init byte and `modules/core.rs` then holds a VIE client to
/// [`Login::VIE_LEN`] and a Continuum one to `Login::CONT_LEN`.
///
/// `None` for the era means "cannot tell", which is not the same as agreement: the
/// check is then off rather than failing. A mechanism that declares its era
/// ([`Session::with_negotiation`]) is never in that position.
pub(crate) fn login_form_mismatch(era: Option<Era>, continuum_form: bool) -> Option<&'static str> {
    match (era?, continuum_form) {
        // An OpenSec client hello is a `00 01` packet, which oss-server classifies as
        // a VIE client, so the modern era wants the SubSpace form too.
        (Era::SubSpace | Era::Modern, true) => {
            Some("Continuum login form on a connection that is not Continuum-encrypted")
        }
        (Era::Continuum, false) => Some("SubSpace login form on a Continuum-encrypted connection"),
        _ => None,
    }
}

/// Whether a login answer lets the player in. The three codes ASSS moves forward
/// on (`AUTH_IS_OK` in its `core.h`): a plain yes, a yes with no scores kept,
/// and a yes to watching only.
fn login_succeeded(code: u8) -> bool {
    matches!(
        code,
        login_code::OK | login_code::NO_SCORES | login_code::SPEC_ONLY
    )
}

/// Whether a login answer lets the player in and, if so, whether the zone
/// wants its registration form: `Some(form)` for in, `None` for refused.
///
/// The form is asked for by the reply's demographics byte. One code means two
/// things depending on the server, and this is where the two are told apart:
///
/// - **ASSS** sends `0x10` ([`login_code::NO_NAME`], `AUTH_NONAME` in `core.h`)
///   as a refusal, and from one place only: a login whose name is blank
///   (`core.c`, `PLogin`).
/// - **Subspace Server .NET** sends `0x10` (`AuthCode.AskDemographics`,
///   `IAuth.cs`) as a *success*, with the demographics byte set, when its
///   billing server wants the form (`BillingUdp.cs`). Its own login counts it
///   as OK.
///
/// So a `0x10` answering a login that carried a name cannot be ASSS's refusal,
/// and is read as .NET's yes-with-a-form. Read the other way, as it was, such
/// a .NET zone refused this client while letting every other one in. The byte
/// is not trusted to decide it: ASSS's refusal leaves it uninitialised
/// (`fail_login_with` fills only the code).
fn login_admits(code: u8, demo_data: u8, name_blank: bool) -> Option<bool> {
    if login_succeeded(code) {
        Some(demo_data != 0)
    } else if code == login_code::NO_NAME && !name_blank {
        Some(true)
    } else {
        None
    }
}

/// What a refusal code means, for the player, and whether trying again could
/// help.
///
/// Each one was checked against what ASSS means by it (its `core.h` names and
/// its `get_auth_code_msg`), and against what zones are seen to do with it. The
/// old labels were the codes' names in lower case -- "server busy" -- and that
/// one is what a billed zone answers when it has **locked a name out** after
/// repeated wrong passwords. A player told only "busy" tries again, which is
/// how a lockout of minutes became one of hours on 2026-11-17. So the wording
/// says what to do, and where trying again cannot help or can make it worse, it
/// says that first.
fn login_message(code: u8) -> &'static str {
    match code {
        // Reached only when the zone answers "unknown name" a second time, to a
        // login that already asked it to create the name: the first one is an
        // offer, `SessionEvent::NewUserRequired`.
        login_code::NEW_USER => {
            "The zone would not create an account with this name. Try another name, \
             or ask the zone's staff how to register one."
        }
        login_code::BAD_PASSWORD => {
            "Wrong password for this name. Check it before trying again: many zones \
             lock a name out after a few wrong tries."
        }
        login_code::FULL => "The zone is full. Try again later.",
        login_code::LOCKED => {
            "This name or this computer is banned from the zone. Trying again will not help."
        }
        login_code::NO_PERMISSION | login_code::NO_PERMISSION2 => {
            "The zone does not let this name in. Trying again will not help."
        }
        login_code::TOO_MANY_POINTS => {
            "This name has too many points for this zone. Trying again will not help."
        }
        login_code::TOO_SLOW => "The zone found the connection too slow. Try again later.",
        login_code::NO_NEW_CONNECTIONS => {
            "The zone is not accepting new players right now. Try again later."
        }
        login_code::BAD_NAME => {
            "The zone does not accept this name. Choose another; the same one will be \
             refused again."
        }
        login_code::OFFENSIVE_NAME => "The zone refused this name as offensive. Choose another.",
        login_code::SERVER_BUSY => {
            "The zone refused the login as busy. Billed zones also answer this way when \
             they have locked a name out after wrong passwords, so wait a while before \
             trying again: retrying can extend a lockout."
        }
        login_code::TOO_LOW_USAGE => "This name has not played long enough to enter this zone.",
        // Only for a blank name: with a name, `0x10` is a yes (`login_admits`).
        login_code::NO_NAME => "The zone received no name. Enter a name and try again.",
        login_code::TOO_MANY_DEMO | login_code::NO_DEMO => {
            "The zone does not admit this kind of client. Trying again will not help."
        }
        login_code::CUSTOM_TEXT => {
            "The zone refused the login and sent no reason. Wait before trying again."
        }
        _ => "The zone refused the login, with a code this client does not know.",
    }
}

/// A command list by name, as [`Session::commands`] keeps it.
fn sorted(mut list: Vec<commands::CommandEntry>) -> Vec<commands::CommandEntry> {
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

#[cfg(test)]
mod redaction_tests {
    use super::SessionConfig;

    /// This is the config handed to a [`Session`], so of all of them it is the one
    /// most likely to be logged while someone works out why a connection failed.
    #[test]
    fn the_session_config_cannot_print_its_password() {
        let cfg = SessionConfig {
            name: "Ace".into(),
            password: "hunter2-in-the-clear".into(),
            ..Default::default()
        };
        let shown = format!("{cfg:?}");
        assert!(!shown.contains("hunter2"), "printed it: {shown}");
        assert!(shown.contains("<redacted>"), "and says so: {shown}");
        assert!(shown.contains("Ace"), "the rest is still readable: {shown}");
    }
}

/// Where a security challenge has got to, for its log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Challenge {
    /// Held until the session has what every answer checksums.
    Waiting(&'static str),
    /// Answered, in the SubSpace form or the longer Continuum one.
    Answered { continuum_form: bool },
}

/// The log line for a security challenge: its key, and what was done about it.
///
/// It names the checksums an answer carries and never their values. The key
/// is the zone's, sent in the challenge, and is what ties this line to the
/// zone's own record of the check.
fn challenge_line(key: u32, state: Challenge) -> String {
    match state {
        Challenge::Waiting(what) => {
            format!("security challenge {key:08x}: waiting for {what} before answering")
        }
        Challenge::Answered {
            continuum_form: false,
        } => format!(
            "security challenge {key:08x}: answered as subspace (settings, map and executable checksums)"
        ),
        Challenge::Answered {
            continuum_form: true,
        } => format!(
            "security challenge {key:08x}: answered in the continuum form (settings, map and executable checksums, and the continuum fields)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This thread's log lines while `f` runs, for the tests that check what is
    /// logged. Other threads' lines are dropped, so tests running alongside do
    /// not show up in each other's captures.
    fn logged<T>(f: impl FnOnce() -> T) -> (T, Vec<(log::Level, String)>) {
        use std::cell::RefCell;
        thread_local! {
            static LINES: RefCell<Option<Vec<(log::Level, String)>>> = const { RefCell::new(None) };
        }
        struct Capture;
        impl log::Log for Capture {
            fn enabled(&self, _: &log::Metadata) -> bool {
                true
            }
            fn log(&self, r: &log::Record) {
                LINES.with(|l| {
                    if let Some(v) = l.borrow_mut().as_mut() {
                        v.push((r.level(), r.args().to_string()));
                    }
                });
            }
            fn flush(&self) {}
        }
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            if log::set_logger(&Capture).is_ok() {
                log::set_max_level(log::LevelFilter::Trace);
            }
        });
        LINES.with(|l| *l.borrow_mut() = Some(Vec::new()));
        let out = f();
        (
            out,
            LINES.with(|l| l.borrow_mut().take().unwrap_or_default()),
        )
    }

    fn info(lines: &[(log::Level, String)]) -> Vec<&str> {
        lines
            .iter()
            .filter(|(level, _)| *level == log::Level::Info)
            .map(|(_, line)| line.as_str())
            .collect()
    }

    fn challenge(key: u32) -> s2c::Security {
        s2c::Security {
            green_seed: 1,
            door_seed: 2,
            timestamp: 3,
            key,
        }
    }

    /// A challenge answered on a SubSpace connection left no line in the log,
    /// so "no challenge" could not be told from "answered quietly". Every one
    /// now says its key and what became of it -- held, then answered -- and
    /// never what the answer was.
    #[test]
    fn every_security_challenge_is_logged_without_its_answer() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        let (_, lines) = logged(|| s.on_security(0, &challenge(0)));
        assert_eq!(info(&lines), Vec::<&str>::new(), "seeds only: no challenge");

        let (_, lines) = logged(|| s.on_security(0, &challenge(0x1234_5678)));
        assert_eq!(
            info(&lines),
            ["security challenge 12345678: waiting for the arena's settings before answering"]
        );

        // The settings arrive and the arena entry ends with no map: answered.
        s.settings_raw = vec![7; 1428];
        s.entering_done = true;
        let (_, lines) = logged(|| s.answer_held_check());
        assert_eq!(
            info(&lines),
            [
                "security challenge 12345678: answered as subspace (settings, map and executable checksums)"
            ]
        );

        let key = 0x0bad_cafe;
        let (_, lines) = logged(|| s.on_security(10, &challenge(key)));
        assert_eq!(
            info(&lines),
            [
                "security challenge 0badcafe: answered as subspace (settings, map and executable checksums)"
            ]
        );
        // The settings checksum is the answer value to look for. The map one is
        // not, here: with no map it is the key itself, which the line does name.
        let settings = format!("{:08x}", checksum::settings_checksum(key, &s.settings_raw));
        assert_ne!(settings, format!("{key:08x}"));
        for line in info(&lines) {
            assert!(!line.contains(&settings), "no answer value at INFO: {line}");
        }
    }

    /// A profile that answers in the Continuum form names itself in a line of
    /// its own, so the session does not say it a second time at INFO.
    #[test]
    fn a_continuum_form_answer_is_not_logged_twice() {
        #[derive(Debug)]
        struct LongForm;
        impl ClientProfile for LongForm {
            fn login(&self) -> LoginForm {
                LoginForm::vie()
            }
            fn security(&self, _: SecurityChallenge) -> SecurityAnswer {
                SecurityAnswer {
                    exe_checksum: 0,
                    continuum: Some((0, None)),
                }
            }
        }
        let mut s = Session::new(
            SessionConfig {
                client: std::sync::Arc::new(LongForm),
                ..SessionConfig::default()
            },
            0,
            1,
        );
        s.settings_raw = vec![7; 1428];
        s.entering_done = true;
        let (_, lines) = logged(|| s.on_security(0, &challenge(0x0000_0042)));
        assert_eq!(info(&lines), Vec::<&str>::new());
        assert!(
            lines.iter().any(|(_, l)| l
                .starts_with("security challenge 00000042: answered in the continuum form")),
            "at debug: {lines:?}"
        );
    }

    #[test]
    fn tracks_server_silence() {
        let mut s = Session::new(SessionConfig::default(), 1_000, 1);
        assert_eq!(s.ms_since_data(1_500), 500);
        s.handle_datagram(1_600, &[0, 0]);
        assert_eq!(s.ms_since_data(1_650), 50);
    }

    #[test]
    fn extends_small_timestamps() {
        assert_eq!(extend_ticks(0x0001_0005, 0x0003), 0x0001_0003);
        assert_eq!(extend_ticks(0x0001_0005, 0xFFF0), 0x0000_FFF0);
        assert_eq!(extend_ticks(0x0001_FFF0, 0x0005), 0x0002_0005);
    }

    #[test]
    fn names_trim_padding() {
        assert_eq!(fixed_to_string(b"Bob\0\0\0"), "Bob");
        assert_eq!(fixed_to_string(b"Alice   "), "Alice");
    }

    /// A weapon packet stamps the next tick when it shares a tick with the update
    /// before it, which leaves the last stamp ahead of the clock. The next regular
    /// update must still wait its turn instead of every call reporting "due".
    #[test]
    fn a_weapon_packet_does_not_start_a_position_flood() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.state = State::Playing;
        s.players.insert(
            7,
            Player {
                pid: 7,
                name: "me".into(),
                squad: String::new(),
                ship: 0,
                freq: 0,
                kill_points: 0,
                flag_points: 0,
                wins: 0,
                losses: 0,
                flags: 0,
                position: None,
            },
        );
        s.pid = Some(7);
        let interval = s.position_interval();
        assert!(interval >= 5);
        let now = 10_000;
        let tick = s.server_ticks(now);
        // A routine update, then a weapon in the same tick: the weapon is stamped
        // one tick past the clock.
        s.send_position(now, &OwnPosition::default());
        s.send_position(now, &OwnPosition::default());
        assert_eq!(s.last_position_ticks, Some(tick.wrapping_add(1)));
        assert!(!s.position_due(now), "due again in the same tick");
        // Still not due a few ticks later, and due once the interval has passed.
        let ms = |ticks: u32| now + u64::from(ticks) * 10;
        assert!(!s.position_due(ms(interval - 1)));
        assert!(s.position_due(ms(interval + 2)));
    }

    /// A change of the steering controls makes a position due within
    /// [`STEER_SEND_TICKS`] ticks of the last packet instead of a whole send
    /// interval; anything else (fire, afterburner) or no change waits for the
    /// interval, and a spectator's controls change nothing.
    #[test]
    fn a_steering_change_sends_early_but_rate_limited() {
        use oss_sim::ShipInput;
        let me = |s: &mut Session, ship: u8| {
            s.state = State::Playing;
            s.players.insert(
                7,
                Player {
                    pid: 7,
                    name: "me".into(),
                    squad: String::new(),
                    ship,
                    freq: 0,
                    kill_points: 0,
                    flag_points: 0,
                    wins: 0,
                    losses: 0,
                    flags: 0,
                    position: None,
                },
            );
            s.pid = Some(7);
        };
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        me(&mut s, 0);
        let interval = s.position_interval();
        assert!(interval > STEER_SEND_TICKS + 2);
        let t0 = 10_000;
        let ms = |ticks: u32| t0 + u64::from(ticks) * 10;
        let base = s.server_ticks(t0);
        // `ticks` after the last packet's stamp
        let after = |last: u32, ticks: u32| ms(last.wrapping_sub(base) + ticks);
        s.send_position(t0, &OwnPosition::default());

        // other controls change nothing
        s.set_steering(&ShipInput {
            gun: true,
            afterburner: true,
            ..ShipInput::default()
        });
        assert!(!s.position_due(ms(STEER_SEND_TICKS + 1)));

        // each steering control does: due once the rate limit allows, not before
        for input in [
            ShipInput {
                forward: true,
                ..ShipInput::default()
            },
            ShipInput {
                backward: true,
                ..ShipInput::default()
            },
            ShipInput {
                left: true,
                ..ShipInput::default()
            },
            ShipInput {
                right: true,
                ..ShipInput::default()
            },
            ShipInput::default(),
        ] {
            let last = s.last_position_ticks.unwrap();
            s.set_steering(&input);
            assert!(
                !s.position_due(after(last, STEER_SEND_TICKS - 1)),
                "{input:?}: rate-limited"
            );
            assert!(
                s.position_due(after(last, STEER_SEND_TICKS)),
                "{input:?}: due"
            );
            s.send_position(after(last, STEER_SEND_TICKS), &OwnPosition::default());
            // sent: the same controls wait for the interval again
            assert!(
                !s.position_due(after(last, STEER_SEND_TICKS * 2 + 1)),
                "{input:?}: sent"
            );
        }

        // a change and back before the packet: nothing to send early
        let last = s.last_position_ticks.unwrap();
        s.set_steering(&ShipInput {
            left: true,
            ..ShipInput::default()
        });
        s.set_steering(&ShipInput::default());
        assert!(!s.position_due(after(last, STEER_SEND_TICKS + 1)));
        assert!(s.position_due(after(last, interval)));

        // a spectator's once a second is not hurried
        me(&mut s, SPECTATOR);
        let last = s.last_position_ticks.unwrap();
        s.set_steering(&ShipInput {
            forward: true,
            ..ShipInput::default()
        });
        assert!(!s.position_due(after(last, STEER_SEND_TICKS + 1)));
        assert!(s.position_due(after(last, 100)));
    }

    /// The anti-cheat side: ships keyed as fast as a player could, sending at
    /// every steering change the session allows, never make a pair of
    /// consecutive positions that oss-sim's motion check (what oss-server's
    /// anti-cheat runs between position packets) finds implausible, and never
    /// come near the default flood limit of 100 position packets a second.
    #[test]
    fn steering_sends_pass_the_motion_check() {
        use oss_sim::{
            ArenaSettings, Context, Limits, MotionMap, Sample, ShipInput, TileMap, Tolerance,
            World, check_motion,
        };
        let strict = Tolerance {
            percent: 0,
            ..Tolerance::default()
        };
        let map = TileMap::empty();
        let motion = MotionMap::new(&map);
        for (kind, mean) in [(0u8, 3u32), (0, 8), (2, 3), (4, 5), (7, 3)] {
            let settings = ArenaSettings::default();
            let limits = Limits::new(&settings.ships[kind as usize], &settings);
            let mut world = World::new(TileMap::empty(), settings, 1);
            let me = world.add_ship(1, kind, 0);
            let mut s = Session::new(SessionConfig::default(), 0, 1);
            s.state = State::Playing;
            s.players.insert(
                7,
                Player {
                    pid: 7,
                    name: "me".into(),
                    squad: String::new(),
                    ship: kind,
                    freq: 0,
                    kill_points: 0,
                    flag_points: 0,
                    wins: 0,
                    losses: 0,
                    flags: 0,
                    position: None,
                },
            );
            s.pid = Some(7);
            let mut seed = 0x2545_f491u32 ^ u32::from(kind) ^ (mean << 8);
            let mut rnd = move || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed
            };
            let mut bits = 1u32;
            let mut sent: Vec<(Sample, u32)> = vec![];
            for t in 0..6000u32 {
                if rnd().is_multiple_of(mean) {
                    // any other mix of thrust, reverse and turn
                    let mut b = bits;
                    while b == bits {
                        b = [0, 1, 2, 4, 8, 5, 9, 6, 10][(rnd() % 9) as usize];
                    }
                    bits = b;
                }
                let input = ShipInput {
                    forward: bits & 1 != 0,
                    backward: bits & 2 != 0,
                    left: bits & 4 != 0,
                    right: bits & 8 != 0,
                    ..ShipInput::default()
                };
                world.step(&[input]);
                s.set_steering(&input);
                let now = 10_000 + u64::from(t) * 10;
                // a 60 Hz frame is about 1.7 ticks
                if (t * 3) % 5 < 3 && s.position_due(now) {
                    s.send_position(now, &OwnPosition::default());
                    let ship = &world.ships[me];
                    let (p, v) = (ship.pos.pixels(), ship.vel.to_wire());
                    let sample = Sample {
                        time: s.last_position_ticks.unwrap(),
                        x: p.x,
                        y: p.y,
                        x_speed: v.x,
                        y_speed: v.y,
                        rotation: ship.direction(),
                        energy: limits.max_energy,
                        ..Sample::default()
                    };
                    sent.push((sample, t));
                }
            }
            // well over the 300 the 20-tick interval alone would send in 60 s
            assert!(sent.len() > 400, "ship {kind}: only {} packets", sent.len());
            for pair in sent.windows(2) {
                let v = check_motion(
                    &limits,
                    &motion,
                    &pair[0].0,
                    &pair[1].0,
                    &Context::new(u32::MAX),
                    &strict,
                );
                assert_eq!(
                    v.findings().count(),
                    0,
                    "ship {kind}, a change every {mean} ticks: {:?} -> {:?}: {v:?}",
                    pair[0],
                    pair[1]
                );
            }
            let most = sent
                .iter()
                .map(|&(_, t)| {
                    sent.iter()
                        .filter(|&&(_, u)| (t..t + 100).contains(&u))
                        .count()
                })
                .max()
                .unwrap();
            assert!(
                most <= (100 / STEER_SEND_TICKS + 1) as usize,
                "ship {kind}: {most} packets in a second"
            );
        }
    }

    /// A granted `position_rate` shortens the interval in a ship when it is
    /// shorter than the arena's, never for a spectator, and every update
    /// counts towards the net graph.
    #[test]
    fn a_granted_position_rate_shortens_the_interval() {
        let me = |s: &mut Session, ship: u8| {
            s.state = State::Playing;
            s.players.insert(
                7,
                Player {
                    pid: 7,
                    name: "me".into(),
                    squad: String::new(),
                    ship,
                    freq: 0,
                    kill_points: 0,
                    flag_points: 0,
                    wins: 0,
                    losses: 0,
                    flags: 0,
                    position: None,
                },
            );
            s.pid = Some(7);
        };
        // no grant: the arena's rate (20 ticks without settings)
        let mut classic = Session::new(SessionConfig::default(), 0, 1);
        me(&mut classic, 0);
        assert_eq!(classic.position_rate(), None);
        assert_eq!(classic.position_interval(), 20);
        assert!(!classic.net_counters().position_rate);

        let mut fast = granted(ext::Capabilities {
            position_rate: Some(5),
            ..ext::Capabilities::default()
        });
        me(&mut fast, 0);
        assert_eq!(fast.position_rate(), Some(5));
        assert_eq!(fast.position_interval(), 5);
        let c = fast.net_counters();
        assert_eq!((c.position_interval, c.position_rate), (5, true));
        fast.send_position(10_000, &OwnPosition::default());
        fast.send_position(10_100, &OwnPosition::default());
        assert_eq!(fast.net_counters().positions_out.packets, 2);
        // a spectator still sends once a second
        me(&mut fast, SPECTATOR);
        assert_eq!(fast.position_interval(), 100);

        // a grant longer than the arena's delay changes nothing
        let mut slow = granted(ext::Capabilities {
            position_rate: Some(50),
            ..ext::Capabilities::default()
        });
        me(&mut slow, 0);
        assert_eq!(slow.position_interval(), 20);
    }

    /// The default offer carries `max_datagram`. The session accepts the larger
    /// limits from the `CAPS` on, and sends with them, at the granted size,
    /// only once a `CAPS_ACK` grants them.
    #[test]
    fn max_datagram_switches_in_the_spec_order() {
        assert_eq!(
            SessionConfig::default().extensions.unwrap().max_datagram,
            Some(MAX_DATAGRAM_OFFER)
        );
        let classic = Session::new(SessionConfig::default(), 0, 1);
        let (accept, send) = classic.connection().limits();
        assert_eq!((accept.window, send.max_datagram), (32, 512));

        let offered = |offer: Option<u16>, grant: Option<u16>| {
            let mut s = Session::new(
                SessionConfig {
                    extensions: Some(ext::Capabilities {
                        max_datagram: offer,
                        ..ext::Capabilities::default()
                    }),
                    ..SessionConfig::default()
                },
                0,
                1,
            );
            s.offer_extensions();
            let after_caps = s.connection().limits();
            let ack = ext::CapsAck {
                ext_protocol: 1,
                caps: ext::Capabilities {
                    max_datagram: grant,
                    ..ext::Capabilities::default()
                },
                packs: Vec::new(),
            };
            let frame = ext::Frame::control(ext::Message::CapsAck(ack))
                .encode(ext::Via::DATAGRAM)
                .unwrap();
            s.handle_packet(0, &frame);
            (after_caps, s)
        };

        // Offered 1200: accepted at once, sent with only after the grant.
        let ((accept, send), s) = offered(Some(1200), Some(1200));
        assert_eq!((accept.max_datagram, accept.window), (1200, 64));
        assert_eq!(send.max_datagram, 512);
        assert_eq!(s.max_datagram(), Some(1200));
        let (_, send) = s.connection().limits();
        assert_eq!(
            (send.max_datagram, send.chunk, send.window),
            (1200, 1168, 64)
        );
        assert_eq!(s.net_counters().max_datagram, Some(1200));

        // Granted less: sends with the grant, still accepts the offer.
        let (_, s) = offered(Some(1200), Some(1000));
        let (accept, send) = s.connection().limits();
        assert_eq!((accept.max_datagram, send.max_datagram), (1200, 1000));

        // Not granted: sends classic, keeps accepting what it offered.
        let (_, s) = offered(Some(1200), None);
        assert_eq!(s.max_datagram(), None);
        let (accept, send) = s.connection().limits();
        assert_eq!((accept.max_datagram, accept.window), (1200, 64));
        assert_eq!((send.max_datagram, send.window), (512, 24));

        // Not offered: nothing changes, and a grant of it is refused.
        let (after_caps, s) = offered(None, Some(1200));
        assert_eq!(after_caps, classic.connection().limits());
        assert_eq!(s.connection().limits(), classic.connection().limits());
        assert_eq!(s.max_datagram(), None);
    }

    /// The default `max_datagram` offer bounds the datagrams both ways: the
    /// zone grants at most the offer, and a grant above it is ignored. So it
    /// stays within what a path with IPv6's minimum MTU, 1280 bytes, carries
    /// in one packet: 1232 bytes once the IPv6 (40) and UDP (8) headers are
    /// in. Offering 1400 stalls a pack download on such a path whenever the
    /// larger datagrams are not fragmented (`docs/pack-downloads.md`).
    #[test]
    fn the_default_offer_fits_a_1280_byte_path() {
        const PATH_MTU: usize = 1280;
        const IPV6_AND_UDP_HEADERS: usize = 40 + 8;
        let offer = SessionConfig::default()
            .extensions
            .unwrap()
            .max_datagram
            .unwrap();
        assert!(usize::from(offer) + IPV6_AND_UDP_HEADERS <= PATH_MTU);

        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.offer_extensions();
        let (accept, _) = s.connection().limits();
        assert_eq!(accept.max_datagram, usize::from(offer));

        // A zone that grants 1400 anyway is ignored: the session stays classic.
        let ack = ext::CapsAck {
            ext_protocol: 1,
            caps: ext::Capabilities {
                max_datagram: Some(1400),
                ..ext::Capabilities::default()
            },
            packs: Vec::new(),
        };
        let frame = ext::Frame::control(ext::Message::CapsAck(ack))
            .encode(ext::Via::DATAGRAM)
            .unwrap();
        s.handle_packet(0, &frame);
        assert_eq!(s.max_datagram(), None);
        let (_, send) = s.connection().limits();
        assert_eq!(send.max_datagram, 512);
    }

    /// Over a link that carries less (a browser's gateway), the offer is the
    /// link's limit, and the session accepts no more than it offered.
    #[test]
    fn a_link_with_a_smaller_limit_caps_the_offer() {
        let offered = |link: Option<u16>| {
            let mut s = Session::new(SessionConfig::default(), 0, 1);
            s.set_link_max_datagram(link);
            s.offer_extensions();
            let offer = s.ext_offer.as_ref().map(|o| o.caps.max_datagram);
            (offer, s.connection().limits().0.max_datagram)
        };
        let default = MAX_DATAGRAM_OFFER;
        assert_eq!(offered(None), (Some(Some(default)), usize::from(default)));
        // a browser behind the gateway: min(1152, maxDatagramSize)
        assert_eq!(offered(Some(1152)), (Some(Some(1152)), 1152));
        assert_eq!(offered(Some(1100)), (Some(Some(1100)), 1100));
        // a link that carries more changes nothing
        assert_eq!(
            offered(Some(1400)),
            (Some(Some(default)), usize::from(default))
        );
        // below the spec's least, no max_datagram at all: the classic limits
        let classic = Session::new(SessionConfig::default(), 0, 1)
            .connection()
            .limits()
            .0
            .max_datagram;
        assert_eq!(offered(Some(400)), (Some(None), classic));
    }

    /// The default offer carries `position_rate` with the shortest delay the
    /// session keeps.
    #[test]
    fn the_default_offer_includes_position_rate() {
        let caps = SessionConfig::default().extensions.unwrap();
        assert_eq!(caps.position_rate, Some(POSITION_RATE_OFFER));
        assert!(caps.positions_ext);
    }

    /// A zone whose billing server is down answers every login with
    /// [`login_code::NO_SCORES`], which is a success code -- Continuum enters and
    /// reports it. Treating it as a failure made every billerless zone impossible
    /// to join, a subgame started without `Subbill` among them. Entering silently
    /// would be the other half of the bug: the player has to be told.
    #[test]
    fn no_scores_enters_the_arena_and_says_so() {
        let response = |code: u8| {
            let mut p = [0u8; 36];
            p[0] = s2c::kind::LOGIN_RESPONSE;
            p[1] = code;
            p
        };
        let run = |code: u8| {
            let mut s = Session::new(SessionConfig::default(), 0, 1);
            s.handle_packet(0, &response(code));
            s.events.into_iter().collect::<Vec<_>>()
        };

        // Both success codes log in; only NO_SCORES explains itself.
        let ok = run(login_code::OK);
        assert!(matches!(ok.first(), Some(SessionEvent::LoggedIn)));
        assert!(
            !ok.iter().any(|e| matches!(e, SessionEvent::Chat { .. })),
            "a plain OK login should not announce anything"
        );

        let no_scores = run(login_code::NO_SCORES);
        assert!(
            matches!(no_scores.first(), Some(SessionEvent::LoggedIn)),
            "NO_SCORES is a success code, not a login failure"
        );
        let notice = no_scores.iter().find_map(|e| match e {
            SessionEvent::Chat { kind, text, .. } if *kind == chat_type::ARENA => Some(text),
            _ => None,
        });
        assert_eq!(
            notice.map(String::as_str),
            Some("Scores are not available in this zone.")
        );

        // Spectator-only lets you in to watch, and says so.
        let spec = run(login_code::SPEC_ONLY);
        assert!(matches!(spec.first(), Some(SessionEvent::LoggedIn)));
        assert!(spec.iter().any(|e| matches!(
            e,
            SessionEvent::Chat { text, .. } if text.contains("watch only")
        )));

        // A code that really is a refusal still refuses.
        let bad = run(login_code::BAD_PASSWORD);
        assert!(matches!(
            bad.first(),
            Some(SessionEvent::LoginFailed {
                code: login_code::BAD_PASSWORD,
                ..
            })
        ));
    }

    /// `0x10` is ASSS's "no name" refusal and Subspace Server .NET's "yes, and
    /// fill in the registration form". A login that carried a name cannot have
    /// been refused for having none, so with a name it is the .NET yes: the
    /// player is let in and the form is asked for. With a blank name it is
    /// still ASSS's refusal, whatever byte 19 holds -- ASSS leaves it
    /// uninitialised on that path. And the byte alone asks for the form on any
    /// success code.
    #[test]
    fn code_0x10_is_a_yes_with_a_form_unless_the_name_was_blank() {
        let response = |code: u8, demo: u8| {
            let mut p = [0u8; 36];
            p[0] = s2c::kind::LOGIN_RESPONSE;
            p[1] = code;
            p[19] = demo;
            p
        };
        let run = |name: &str, code: u8, demo: u8| {
            let cfg = SessionConfig {
                name: name.into(),
                ..Default::default()
            };
            let mut s = Session::new(cfg, 0, 1);
            s.handle_packet(0, &response(code, demo));
            let wanted = s.registration_wanted();
            (s.events.into_iter().collect::<Vec<_>>(), wanted)
        };

        let (events, wanted) = run("Ace", login_code::NO_NAME, 1);
        assert!(
            matches!(events.first(), Some(SessionEvent::LoggedIn)),
            "{events:?}"
        );
        assert!(events.contains(&SessionEvent::RegistrationWanted));
        assert!(wanted);

        let (events, _) = run("", login_code::NO_NAME, 0xCC);
        assert!(matches!(
            events.first(),
            Some(SessionEvent::LoginFailed {
                code: login_code::NO_NAME,
                ..
            })
        ));

        let (events, wanted) = run("Ace", login_code::OK, 1);
        assert!(events.contains(&SessionEvent::RegistrationWanted) && wanted);
        let (events, wanted) = run("Ace", login_code::OK, 0);
        assert!(!events.contains(&SessionEvent::RegistrationWanted) && !wanted);
    }

    /// The arena list used to reach the game as "some other packet", which the
    /// game ignores, so `?arena` answered and nothing appeared. It is its own
    /// event now, with your own arena -- sent with its count negated -- said
    /// in words rather than in a sign.
    #[test]
    fn the_arena_list_arrives_as_its_own_event() {
        let list = s2c::ArenaList {
            arenas: vec![
                s2c::ArenaEntry {
                    name: b"duel".to_vec(),
                    population: 2,
                },
                s2c::ArenaEntry {
                    name: b"0".to_vec(),
                    population: -9,
                },
                s2c::ArenaEntry {
                    name: b"empty".to_vec(),
                    population: 0,
                },
            ],
        };
        let mut data = Vec::new();
        list.encode(&mut data);
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.handle_packet(0, &data);
        let got: Vec<_> = s.events.into_iter().collect();
        let listed = |name: &str, players, yours| ArenaListed {
            name: name.into(),
            players,
            yours,
        };
        assert_eq!(
            got,
            vec![SessionEvent::ArenaList(vec![
                listed("duel", 2, false),
                listed("0", 9, true),
                listed("empty", 0, false),
            ])]
        );
    }

    /// A redirect used to reach the game as "some other packet", which it
    /// ignored, so a zone that answers the arena request with one left the
    /// player waiting for an arena that never came. It is its own event now,
    /// with the address read the way the live servers send it (the bytes
    /// reversed) and the arena by its entry type.
    #[test]
    fn a_redirect_says_where_to_go() {
        let redirect = |ip: [u8; 4], port: u16, arena_type: i16, arena: &str| {
            let mut data = Vec::new();
            s2c::Redirect {
                ip,
                port,
                arena_type,
                arena: FixedStr::new(arena.as_bytes()),
                login_id: 7,
            }
            .encode(&mut data);
            assert_eq!(data.len(), 29, "the packet as the servers send it");
            data
        };
        let run = |data: &[u8]| {
            let mut s = Session::new(SessionConfig::default(), 0, 1);
            s.handle_packet(0, data);
            s.events.into_iter().collect::<Vec<_>>()
        };
        let went = |server: &str, arena: Option<&str>| {
            vec![SessionEvent::Redirected {
                server: server.into(),
                arena: arena.map(str::to_string),
                login_id: 7,
            }]
        };

        // 192.0.2.10 (a documentation address), written d c b a.
        let ip = [10, 2, 0, 192];
        assert_eq!(
            run(&redirect(ip, 5000, -1, "")),
            went("192.0.2.10:5000", None)
        );
        assert_eq!(
            run(&redirect(ip, 5000, -3, "duel")),
            went("192.0.2.10:5000", Some("duel"))
        );
        assert_eq!(
            run(&redirect(ip, 5001, 2, "")),
            went("192.0.2.10:5001", Some("2"))
        );

        // Nowhere to go: no event, and the session is not hung up.
        assert!(run(&redirect([0; 4], 5000, -1, "")).is_empty());
        assert!(run(&redirect(ip, 0, -1, "")).is_empty());
    }

    /// The login id a redirect hands over goes out in the next login.
    #[test]
    fn the_redirect_id_goes_out_in_the_login() {
        let cfg = SessionConfig {
            redirect_id: 0x0102_0304,
            ..Default::default()
        };
        let mut s = Session::new(cfg, 0, 1);
        s.send_login();
        let sent = s.buf.clone();
        let login = c2s::Login::decode(&sent).expect("a login went out");
        assert_eq!(login.redirect_id, 0x0102_0304);
    }

    /// Hyperspace, 2026-11-17: the zone said exactly what was wrong in a login
    /// text, then refused with the "busy" code, and the client showed only
    /// "server busy". The player retried, and the lockout grew. The zone's own
    /// words now come with the refusal.
    #[test]
    fn a_refusal_carries_the_zones_own_words() {
        let text = s2c::LoginText {
            text: b"You have tried too many wrong passwords. Try again in a few hours".to_vec(),
        };
        let mut data = Vec::new();
        text.encode(&mut data);
        let mut response = [0u8; 36];
        response[0] = s2c::kind::LOGIN_RESPONSE;
        response[1] = login_code::SERVER_BUSY;

        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.handle_packet(0, &data);
        s.handle_packet(0, &response);
        let failed = s.events.iter().find_map(|e| match e {
            SessionEvent::LoginFailed {
                code,
                zone_text,
                message,
            } => Some((*code, zone_text.clone(), *message)),
            _ => None,
        });
        let (code, zone_text, message) = failed.expect("refused");
        assert_eq!(code, login_code::SERVER_BUSY);
        assert_eq!(
            zone_text.as_deref(),
            Some("You have tried too many wrong passwords. Try again in a few hours")
        );
        assert!(message.contains("wait"), "busy says to wait: {message}");

        // Without a text first, there is none, and the code speaks alone.
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.handle_packet(0, &response);
        assert!(s.events.iter().any(|e| matches!(
            e,
            SessionEvent::LoginFailed {
                zone_text: None,
                ..
            }
        )));
    }

    /// Every refusal code has words of its own, and the ones where trying again
    /// cannot help, or can make it worse, say so.
    #[test]
    fn every_refusal_says_what_to_do() {
        let refusals = (0u8..=0x13).filter(|c| !login_succeeded(*c));
        for code in refusals {
            let m = login_message(code);
            assert!(
                !m.contains("code this client does not know"),
                "{code:#04x}: {m}"
            );
        }
        for code in [
            login_code::LOCKED,
            login_code::NO_PERMISSION,
            login_code::NO_PERMISSION2,
            login_code::TOO_MANY_POINTS,
            login_code::TOO_MANY_DEMO,
            login_code::NO_DEMO,
        ] {
            assert!(
                login_message(code).contains("will not help"),
                "{code:#04x}: {}",
                login_message(code)
            );
        }
        for code in [login_code::BAD_PASSWORD, login_code::SERVER_BUSY] {
            assert!(login_message(code).contains("lock"), "{code:#04x}");
        }
        assert!(login_succeeded(login_code::OK));
        assert!(login_succeeded(login_code::NO_SCORES));
        assert!(login_succeeded(login_code::SPEC_ONLY));
    }

    /// The optional-graphics byte, by connection. Off a Continuum-encrypted
    /// connection the byte is 1, the only way to be offered graphics at all; a
    /// bot that wants none sends the short packet with no byte. (The Continuum
    /// case, where the byte is 0, needs Continuum's encryption, which this
    /// repository does not build; it is one `matches!` in `optional_graphics`.)
    #[test]
    fn optional_graphics_are_asked_for_by_connection() {
        let wanting = Session::new(
            SessionConfig {
                want_lvz: true,
                ..Default::default()
            },
            0,
            1,
        );
        assert_eq!(wanting.optional_graphics(), Some(1));
        let bot = Session::new(SessionConfig::default(), 0, 1);
        assert_eq!(bot.optional_graphics(), None);
    }

    #[test]
    fn go_arena_targets_follow_continuum() {
        let (t, n) = arena_target("");
        assert_eq!((t, n.to_str()), (c2s::arena_type::ANY_PUBLIC, Some("")));
        // Digits name a public arena by number, in the type field itself.
        let (t, n) = arena_target("4");
        assert_eq!((t, n.to_str()), (4, Some("")));
        let (t, n) = arena_target("duel");
        assert_eq!((t, n.to_str()), (c2s::arena_type::NAMED, Some("duel")));
        // A number too large for the field is clamped, not wrapped negative.
        assert_eq!(arena_target("65535").0, i16::MAX);
    }

    /// The check as the session that sends the login makes it: opened by name
    /// with a mechanism of each era, it knows which form the zone will expect
    /// before it has connected, though the mechanism's cipher reports no kind.
    #[test]
    fn a_session_checks_its_login_against_its_mechanisms_era() {
        use crate::security::{MechanismRegistry, SecurityMode, client_handshake, context};
        use crate::test_zone::dummy_mechanism;

        let subspace_form = LoginForm::vie();
        let continuum_form = LoginForm::continuum(0, [0; 64]);
        for era in [Era::Continuum, Era::SubSpace, Era::Modern] {
            let mut registry = MechanismRegistry::builtin();
            registry
                .register(dummy_mechanism("dummy@example.org", "Dummy", era, 2000))
                .unwrap();
            let named = SecurityMode::parse("dummy@example.org", &registry).unwrap();
            let negotiation = client_handshake(&registry, &named, &context(1, None, None)).unwrap();
            let session = Session::with_negotiation(SessionConfig::default(), 0, negotiation);
            let continuum = era == Era::Continuum;
            assert_eq!(
                session.login_complaint(&continuum_form).is_none(),
                continuum,
                "{era:?}, Continuum form"
            );
            assert_eq!(
                session.login_complaint(&subspace_form).is_none(),
                !continuum,
                "{era:?}, SubSpace form"
            );
        }
        // Without a mechanism, and before any cipher, there is nothing to go on.
        let plain = Session::new(SessionConfig::default(), 0, 1);
        assert_eq!(plain.login_complaint(&continuum_form), Option::None);
        assert_eq!(plain.login_complaint(&subspace_form), Option::None);
    }

    /// The pairing the session cannot otherwise catch: the profile picks the login
    /// form, the handshake picks the cipher, and a zone that disagrees drops the
    /// login silently. Every arm is pinned, including the two that must stay quiet.
    #[test]
    fn a_login_form_must_match_the_cipher_it_is_sent_under() {
        use CipherKind::*;

        // A session that does not know its mechanism goes by its cipher's kind.
        let check = |k: Option<CipherKind>, continuum_form| {
            login_form_mismatch(login_era(Option::None, k), continuum_form)
        };

        // The three that mean "the zone expects the SubSpace form".
        for k in [Vie, None, OpenSec] {
            assert!(
                check(Some(k), true).is_some(),
                "{k:?} + Continuum form is a mismatch"
            );
            assert_eq!(
                check(Some(k), false),
                Option::None,
                "{k:?} + SubSpace form is right"
            );
        }

        assert!(check(Some(Continuum), false).is_some());
        assert_eq!(check(Some(Continuum), true), Option::None);

        // `Other` is the `Cipher` trait's default, so an external cipher that does not
        // override `kind()` lands here. It must read as "cannot tell" in **both**
        // directions -- never as a mismatch, which would cry wolf at every private
        // implementation, and never as agreement either.
        assert_eq!(check(Some(Other), true), Option::None);
        assert_eq!(check(Some(Other), false), Option::None);

        // Before the cipher is known there is nothing to compare. In practice this
        // cannot happen -- `Connection::establish` sets the cipher before it pushes
        // `Connected`, and `send_login` runs from that arm -- but the signature allows
        // it and silence is the only safe answer.
        assert_eq!(check(Option::None, true), Option::None);
        assert_eq!(check(Option::None, false), Option::None);
    }

    fn arena_player(pid: i16) -> Player {
        Player {
            pid,
            name: format!("p{pid}"),
            squad: String::new(),
            ship: 0,
            freq: 0,
            kill_points: 0,
            flag_points: 0,
            wins: 0,
            losses: 0,
            flags: 0,
            position: None,
        }
    }

    /// The net graph's harness: positions from one player, sent every 100 ms
    /// but delivered alternately on time and 60 ms late, show as about 60 ms of
    /// jitter, and each is counted under its encoding.
    #[test]
    fn induced_jitter_reaches_the_net_counters() {
        use oss_proto::Packet;
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.state = State::Playing;
        s.players.insert(5, arena_player(5));
        let start = 50_000u64;
        let base = s.server_ticks(start);
        let mut buf = Vec::new();
        for i in 0..200u32 {
            let late = if i % 2 == 1 { 60 } else { 0 };
            let now = start + u64::from(i) * 100 + late;
            buf.clear();
            oss_proto::position::S2CPosition {
                rotation: 0,
                time: base.wrapping_add(i * 10) as u16,
                x: 100,
                c2s_latency: 0,
                bounty: 0,
                player_id: 5,
                status: 0,
                y_speed: 0,
                y: 100,
                x_speed: 0,
                tail: oss_proto::PositionTail::None,
            }
            .encode(&mut buf);
            s.last_now_ms = now;
            s.handle_packet(now, &buf);
        }
        let c = s.net_counters();
        assert!((c.jitter_ms - 60.0).abs() < 1.0, "jitter {}", c.jitter_ms);
        assert_eq!(
            c.positions_in[netstats::Encoding::Original.index()].packets,
            200
        );
        assert_eq!(
            c.positions_in[netstats::Encoding::Batched.index()].packets,
            0
        );

        // the same player, delivered steadily: the estimate decays towards 0
        for i in 200..400u32 {
            let now = start + u64::from(i) * 100;
            buf.clear();
            oss_proto::position::S2CPosition {
                rotation: 0,
                time: base.wrapping_add(i * 10) as u16,
                x: 100,
                c2s_latency: 0,
                bounty: 0,
                player_id: 5,
                status: 0,
                y_speed: 0,
                y: 100,
                x_speed: 0,
                tail: oss_proto::PositionTail::None,
            }
            .encode(&mut buf);
            s.last_now_ms = now;
            s.handle_packet(now, &buf);
        }
        assert!(s.net_counters().jitter_ms < 1.0);
    }

    /// One batched motion, written out by hand from the layout rather than by
    /// the encoder under test: rotation 20, time 0x123, x 8000, y 9000, x speed
    /// 300, y speed -200.
    const MOTION: [u8; 9] = [0x23, 0x51, 0x40, 0x1F, 0xCA, 0xC8, 0x38, 0xBF, 0x04];

    /// S2C `0x39` and `0x3A` move the players they name, the way a `0x28`
    /// would, so a batching server keeps two clients in step. The short form
    /// carries no status, the long one six bits of it; neither carries a
    /// bounty, so the last one seen is kept.
    #[test]
    fn batched_positions_move_the_players_they_name() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.state = State::Playing;
        let now = 50_000;
        let ticks = s.server_ticks(now);
        let expected_ticks = extend_ticks_bits(ticks, 0x123, 10);
        for pid in [5, 300] {
            let mut p = arena_player(pid);
            p.position = Some(RemotePosition {
                bounty: 7,
                server_ticks: expected_ticks.wrapping_sub(100),
                ..Default::default()
            });
            s.players.insert(pid, p);
        }

        let mut small = vec![0x39, 5];
        small.extend_from_slice(&MOTION);
        // pid 300 (0x12C) with status 5 in the top six bits: 0x152C.
        let mut large = vec![0x3A, 0x2C, 0x15];
        large.extend_from_slice(&MOTION);
        s.handle_packet(now, &small);
        s.handle_packet(now, &large);

        let moved = |status| RemotePosition {
            x: 8000,
            y: 9000,
            x_speed: 300,
            y_speed: -200,
            rotation: 20,
            status,
            bounty: 7,
            energy: None,
            server_ticks: expected_ticks,
            weapon: None,
            uplink: 0,
        };
        assert_eq!(s.players[&5].position, Some(moved(0)));
        assert_eq!(s.players[&300].position, Some(moved(5)));
        let events: Vec<_> = s.events.drain(..).collect();
        assert!(events.contains(&SessionEvent::PlayerMoved {
            pid: 5,
            pos: moved(0)
        }));
        assert!(events.contains(&SessionEvent::PlayerMoved {
            pid: 300,
            pos: moved(5)
        }));
    }

    /// Several entries in one packet each land, and one whose length is not a
    /// whole number of entries is refused without moving anybody.
    #[test]
    fn a_batch_moves_every_entry_and_a_torn_one_moves_none() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.state = State::Playing;
        s.players.insert(1, arena_player(1));
        s.players.insert(2, arena_player(2));

        let mut torn = vec![0x39, 1];
        torn.extend_from_slice(&MOTION[..8]);
        s.handle_packet(10_000, &torn);
        assert_eq!(s.players[&1].position, None);

        let mut both = vec![0x39];
        for pid in [1, 2] {
            both.push(pid);
            both.extend_from_slice(&MOTION);
        }
        s.handle_packet(10_000, &both);
        assert_eq!(
            s.players[&1].position.map(|p| (p.x, p.y)),
            Some((8000, 9000))
        );
        assert_eq!(
            s.players[&2].position.map(|p| (p.x, p.y)),
            Some((8000, 9000))
        );
    }

    /// A 10-bit batched timestamp is placed within half its span of the clock,
    /// on either side of a wrap.
    #[test]
    fn a_ten_bit_timestamp_lands_nearest_the_clock() {
        assert_eq!(
            extend_ticks_bits(10_000, (10_000 & 0x3FF) as u16, 10),
            10_000
        );
        // 100 ticks behind, across a 1024 boundary.
        assert_eq!(
            extend_ticks_bits(1030, ((1030 - 100) & 0x3FF) as u16, 10),
            930
        );
        // 100 ticks ahead, across a boundary.
        assert_eq!(
            extend_ticks_bits(1000, ((1000 + 100) & 0x3FF) as u16, 10),
            1100
        );
        // The 16-bit form is unchanged.
        assert_eq!(extend_ticks(0x1_FFF0, 0x0010), 0x2_0010);
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Every packet the session has sent since the last call.
    fn sent(s: &mut Session) -> Vec<Vec<u8>> {
        std::mem::take(&mut s.sent_log)
    }

    /// Whether `frame`'s bytes are in one of `datagrams`.
    fn carries(datagrams: &[Vec<u8>], frame: &[u8]) -> bool {
        datagrams
            .iter()
            .any(|d| d.windows(frame.len()).any(|w| w == frame))
    }

    fn commands_session() -> Session {
        granted(ext::Capabilities {
            commands: true,
            ..Default::default()
        })
    }

    fn cmd_list(body: &str) -> Vec<u8> {
        let body = unhex(body);
        let mut f = vec![0x40, 0x01, 0x15, 0x00, 0xff, 0xff];
        f.extend((body.len() as u16).to_le_bytes());
        f.extend(body);
        f
    }

    /// oss-client#110: asked for once, when wanted; kept sorted and current;
    /// stale after `CMD_LIST_CHANGED`, and asked for again with the held
    /// revision.
    #[test]
    fn the_command_list_is_asked_for_kept_and_refreshed() {
        let mut plain = granted(ext::Capabilities::default());
        assert!(!plain.want_commands(), "not granted: never asked");

        let mut s = commands_session();
        sent(&mut s);
        assert!(s.commands().is_empty() && !s.commands_current());
        assert!(s.want_commands());
        assert!(carries(&sent(&mut s), &unhex("40011400ffff040000000000")));
        assert!(!s.want_commands(), "one request at a time");

        let example = &example_list();
        s.handle_packet(0, &cmd_list(example));
        assert_eq!(drained(&mut s), [SessionEvent::Commands]);
        let names: Vec<_> = s.commands().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["find", "next"], "sorted by name");
        assert!(s.commands_current());
        assert!(!s.want_commands(), "current: nothing to ask");

        s.handle_packet(0, &unhex("40011600ffff040008000000"));
        assert_eq!(drained(&mut s), [SessionEvent::Commands]);
        assert!(!s.commands_current());
        assert_eq!(s.commands().len(), 2, "kept, but stale");
        assert!(s.want_commands());
        assert!(carries(&sent(&mut s), &unhex("40011400ffff040007000000")));
        // An unchanged answer for a revision not held is dropped, and not
        // asked again until the list changes.
        s.handle_packet(0, &cmd_list("05000000010000"));
        assert!(drained(&mut s).is_empty());
        assert!(!s.commands_current());
        assert!(!s.want_commands());
        // The new list.
        s.handle_packet(0, &cmd_list("08000000000000"));
        assert_eq!(drained(&mut s), [SessionEvent::Commands]);
        assert!(s.commands_current() && s.commands().is_empty());
        // Unchanged for the revision held keeps it.
        assert!(!s.want_commands());
        s.handle_packet(0, &cmd_list("08000000010000"));
        assert!(s.commands_current());
    }

    /// A list that does not decode is dropped whole, and not asked for again
    /// until the zone says the list changed.
    #[test]
    fn a_bad_command_list_is_dropped_and_not_asked_for_again() {
        let mut s = commands_session();
        s.handle_packet(0, &cmd_list(&example_list()));
        drained(&mut s);
        s.handle_packet(0, &unhex("40011600ffff040008000000"));
        drained(&mut s);
        assert!(s.want_commands());
        sent(&mut s);
        // decode-duplicate-name
        s.handle_packet(
            0,
            &cmd_list("03000000000200046e657874010000000000046e657874010000000000"),
        );
        assert!(drained(&mut s).is_empty());
        assert_eq!(s.commands().len(), 2, "the old list is kept");
        assert!(
            !s.want_commands(),
            "the zone sent a bad list: wait for a change"
        );
        s.handle_packet(0, &unhex("40011600ffff040009000000"));
        assert!(s.want_commands());
    }

    /// Without the grant, the messages are dropped.
    #[test]
    fn command_messages_need_the_grant() {
        let mut s = granted(ext::Capabilities::default());
        s.handle_packet(0, &cmd_list(&example_list()));
        s.handle_packet(0, &unhex("40011600ffff040008000000"));
        assert!(drained(&mut s).is_empty());
        assert!(s.commands().is_empty());
    }

    /// The saved list shows until the zone's arrives, and the zone's is
    /// saved; a session never holds a revision from it.
    #[test]
    fn the_command_list_is_cached_per_zone() {
        let dir = std::env::temp_dir().join(format!("oss-cmdlist-{}", std::process::id()));
        let cache = commands::CommandCache::new(dir.join("zone.cmdlist"));
        let mut s = commands_session();
        s.set_command_cache(Some(cache.clone()));
        assert!(s.commands().is_empty());
        s.handle_packet(0, &cmd_list(&example_list()));
        assert_eq!(cache.load().map(|l| l.len()), Some(2), "saved");

        let mut later = commands_session();
        later.set_command_cache(Some(cache));
        assert_eq!(later.commands().len(), 2, "shown from the cache");
        assert!(!later.commands_current());
        assert!(later.want_commands());
        assert!(
            carries(&sent(&mut later), &unhex("40011400ffff040000000000")),
            "asks holding no revision"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every `cmd_list` and `cmd_list_changed` decode case in the page's
    /// vectors, fed to a granted session: a valid list is held as the case
    /// says, and an invalid one changes nothing.
    #[test]
    fn the_command_vectors_pass_through_the_session() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/vectors/commands/messages.json");
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut ran = 0;
        for case in doc["cases"].as_array().unwrap() {
            let input = &case["input"];
            let msg = input["msg"].as_str().unwrap();
            let body = input["body_hex"].as_str().unwrap();
            let id = case["id"].as_str().unwrap();
            let mut s = commands_session();
            let frame = match msg {
                "cmd_list" => {
                    let body = unhex(body);
                    // An unchanged answer means something only for the
                    // revision held: hold it first.
                    if body.len() >= 4 && body.get(4) == Some(&1) {
                        let mut held = body[..4].to_vec();
                        held.extend([0, 0, 0]);
                        s.handle_packet(0, &cmd_list(&hex(&held)));
                        drained(&mut s);
                    }
                    // An oversize body cannot be framed at all (the frame
                    // codec refuses it first), so it goes to the handler.
                    if body.len() > 0xffff {
                        s.on_cmd_list(&body);
                        assert!(drained(&mut s).is_empty(), "{id}");
                        assert!(s.commands().is_empty(), "{id}");
                        ran += 1;
                        continue;
                    }
                    cmd_list(&hex(&body))
                }
                "cmd_list_changed" => {
                    // Held revision 1 first, so a valid change is news.
                    s.handle_packet(0, &cmd_list("01000000000000"));
                    drained(&mut s);
                    let mut f = unhex("40011600ffff0400");
                    f.extend(unhex(body));
                    let n = (f.len() - 8) as u16;
                    f[6..8].copy_from_slice(&n.to_le_bytes());
                    f
                }
                _ => continue,
            };
            s.handle_packet(0, &frame);
            let events = drained(&mut s);
            match (msg, case["expect"].get("ok")) {
                ("cmd_list", Some(ok)) => {
                    assert_eq!(events, [SessionEvent::Commands], "{id}");
                    if ok["unchanged"].as_bool().unwrap() {
                        continue;
                    }
                    let mut want: Vec<&str> = ok["commands"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|c| c["name"].as_str().unwrap())
                        .collect();
                    want.sort();
                    let got: Vec<&str> = s.commands().iter().map(|c| c.name.as_str()).collect();
                    assert_eq!(got, want, "{id}");
                    assert!(s.commands_current(), "{id}");
                }
                ("cmd_list_changed", Some(_)) => {
                    assert_eq!(events, [SessionEvent::Commands], "{id}");
                    assert!(!s.commands_current(), "{id}");
                }
                (_, None) => {
                    assert!(events.is_empty(), "{id}: dropped");
                    if msg == "cmd_list" {
                        assert!(s.commands().is_empty(), "{id}");
                    } else {
                        assert!(s.commands_current(), "{id}");
                    }
                }
                _ => unreachable!(),
            }
            ran += 1;
        }
        assert!(ran >= 30, "ran {ran} cases");
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// The worked example's body from the vectors.
    fn example_list() -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/vectors/commands/messages.json");
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        doc["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "decode-list-worked-example")
            .unwrap()["input"]["body_hex"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// A session that has offered `caps` and been granted them, with one
    /// pack on `pack_idx` 0.
    fn granted(caps: ext::Capabilities) -> Session {
        let mut s = Session::new(
            SessionConfig {
                extensions: Some(caps.clone()),
                ..SessionConfig::default()
            },
            0,
            1,
        );
        s.offer_extensions();
        let ack = ext::CapsAck {
            ext_protocol: 1,
            caps,
            packs: vec![ext::AckPack {
                pack: ext::PackEntry {
                    id: "example.voice-menu".into(),
                    version: [1, 0, 0],
                    sha256: [0x11; 32],
                },
                required: true,
                signature: None,
                pack_idx: 0,
            }],
        };
        let frame = ext::Frame::control(ext::Message::CapsAck(ack))
            .encode(ext::Via::DATAGRAM)
            .unwrap();
        s.handle_packet(0, &frame);
        assert!(
            matches!(s.events.pop_front(), Some(SessionEvent::ExtGranted { ref packs, .. }) if packs.len() == 1)
        );
        s
    }

    fn drained(s: &mut Session) -> Vec<SessionEvent> {
        s.events.drain(..).collect()
    }

    /// A required pack whose download fails, by a bad archive or the zone
    /// unable to send it, does not hold the arena request: the session
    /// sends it on the login response whatever its packs' state. Keeping a
    /// player out of an arena is the zone's decision (extension-packet,
    /// `PACK_WANT`), so a cosmetic pack the zone lists as required, which
    /// the spec makes optional, can never keep one out on this side.
    #[test]
    fn a_failed_required_pack_does_not_hold_the_arena_request() {
        let login_ok = {
            let mut p = [0u8; 36];
            p[0] = s2c::kind::LOGIN_RESPONSE;
            p[1] = login_code::OK;
            p
        };
        let fail_by: [&dyn Fn(&mut Session); 2] = [
            &|s| {
                let blob = ext::Frame::control(ext::Message::PackBlob {
                    sha256: [0x11; 32],
                    zip: b"not the archive".to_vec(),
                });
                s.handle_packet(0, &blob.encode(ext::Via::DATAGRAM).unwrap());
            },
            &|s| {
                let none = ext::Frame::control(ext::Message::PackUnavailable {
                    sha256: [0x11; 32],
                    reason: 1,
                });
                s.handle_packet(0, &none.encode(ext::Via::DATAGRAM).unwrap());
            },
        ];
        for (n, fail) in fail_by.iter().enumerate() {
            let mut s = granted(ext::Capabilities::default());
            assert_eq!(
                wanted(&sent(&mut s)),
                [[0x11; 32]],
                "the required pack is asked for"
            );
            fail(&mut s);
            let events = drained(&mut s);
            assert!(
                matches!(&events[..], [SessionEvent::PackFailed { listing, .. }] if listing.required),
                "case {n}: {events:?}"
            );
            s.handle_packet(0, &login_ok);
            assert_eq!(
                s.state,
                State::EnteringArena,
                "case {n}: the arena is asked for"
            );
        }
    }

    /// A `PACK_WANT` the zone never answers ends, after
    /// [`PACK_WANT_QUIET_MS`] of quiet, as `PackFailed` with a reason that
    /// says the zone did not answer, and is not asked for again; an answer
    /// that comes after is dropped.
    #[test]
    fn a_pack_want_the_zone_never_answers_fails_after_the_quiet_period() {
        let mut s = granted(ext::Capabilities::default());
        assert_eq!(wanted(&sent(&mut s)), [[0x11; 32]]);
        s.tick(PACK_WANT_QUIET_MS - 1);
        assert!(
            !drained(&mut s)
                .iter()
                .any(|e| matches!(e, SessionEvent::PackFailed { .. })),
            "not before the quiet period"
        );
        s.tick(PACK_WANT_QUIET_MS);
        let events = drained(&mut s);
        let failed: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::PackFailed { listing, reason } => Some((listing, reason)),
                _ => None,
            })
            .collect();
        assert_eq!(failed.len(), 1, "{events:?}");
        assert_eq!(failed[0].0.pack.sha256, [0x11; 32]);
        assert!(failed[0].1.contains("did not answer"), "{}", failed[0].1);
        // never asked for again in this session, whatever is listed later
        s.fetch_packs();
        assert!(wanted(&sent(&mut s)).is_empty());
        s.tick(3 * PACK_WANT_QUIET_MS);
        // a late answer is dropped: no second event for the pack
        let late = ext::Frame::control(ext::Message::PackUnavailable {
            sha256: [0x11; 32],
            reason: 3,
        });
        s.handle_packet(
            3 * PACK_WANT_QUIET_MS,
            &late.encode(ext::Via::DATAGRAM).unwrap(),
        );
        assert!(
            !drained(&mut s)
                .iter()
                .any(|e| matches!(e, SessionEvent::PackFailed { .. })),
            "the late answer changes nothing"
        );
        // nor does a late archive: the pack stays inactive this session
        let blob = ext::Frame::control(ext::Message::PackBlob {
            sha256: [0x11; 32],
            zip: b"a late archive".to_vec(),
        });
        s.handle_packet(
            3 * PACK_WANT_QUIET_MS,
            &blob.encode(ext::Via::DATAGRAM).unwrap(),
        );
        let late = drained(&mut s);
        assert!(
            !late.iter().any(|e| matches!(
                e,
                SessionEvent::PackFailed { .. } | SessionEvent::PackReady { .. }
            )),
            "{late:?}"
        );
    }

    /// Progress of any sized transfer from the zone restarts the quiet
    /// period, so a pack still arriving, or queued behind another
    /// transfer, is not given up on.
    #[test]
    fn sized_transfer_progress_keeps_a_pack_want_waiting() {
        let mut s = granted(ext::Capabilities::default());
        assert_eq!(wanted(&sent(&mut s)), [[0x11; 32]]);
        let step = PACK_WANT_QUIET_MS / 2;
        for k in 1..=4 {
            s.on_transfer_progress(k * step, (k as usize) * 480, 16_000);
            s.tick(k * step + step / 2);
            assert!(
                !drained(&mut s)
                    .iter()
                    .any(|e| matches!(e, SessionEvent::PackFailed { .. })),
                "still arriving at {} ms",
                k * step
            );
        }
        // then the transfer stops: the quiet counts from its last slice
        s.tick(4 * step + PACK_WANT_QUIET_MS);
        assert!(
            drained(&mut s)
                .iter()
                .any(|e| matches!(e, SessionEvent::PackFailed { .. }))
        );
    }

    /// Transfers of other things that never stop cannot hold a `PACK_WANT`
    /// open past [`PACK_WANT_LIMIT_MS`] from the request.
    #[test]
    fn a_pack_want_is_given_up_after_the_overall_limit_whatever_arrives() {
        let mut s = granted(ext::Capabilities::default());
        assert_eq!(wanted(&sent(&mut s)), [[0x11; 32]]);
        let step = PACK_WANT_QUIET_MS / 2;
        let mut now = 0;
        while now + step < PACK_WANT_LIMIT_MS {
            now += step;
            s.on_transfer_progress(now, 480, 16_000);
            s.tick(now);
            assert!(
                !drained(&mut s)
                    .iter()
                    .any(|e| matches!(e, SessionEvent::PackFailed { .. })),
                "still within the limit at {now} ms"
            );
        }
        s.on_transfer_progress(PACK_WANT_LIMIT_MS, 480, 16_000);
        s.tick(PACK_WANT_LIMIT_MS);
        let events = drained(&mut s);
        assert!(
            events.iter().any(|e| matches!(e,
                SessionEvent::PackFailed { reason, .. } if reason.contains("10 minutes"))),
            "{events:?}"
        );
    }

    /// `n` invented packs, the first two required, `pack_idx` = position.
    fn listed_packs(n: usize) -> Vec<ext::AckPack> {
        (0..n)
            .map(|i| ext::AckPack {
                pack: ext::PackEntry {
                    id: format!("example.listed-pack-{i:02}"),
                    version: [1, 0, 0],
                    sha256: [i as u8 + 1; 32],
                },
                required: i < 2,
                signature: None,
                pack_idx: i as u16,
            })
            .collect()
    }

    /// A session that offered the default capabilities (with `pack_list`)
    /// and got a `CAPS_ACK` granting `pack_list` and `max_datagram` 1200.
    fn granted_pack_list() -> Session {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.offer_extensions();
        assert!(s.ext_offer.as_ref().unwrap().caps.pack_list);
        let ack = ext::CapsAck {
            ext_protocol: 1,
            caps: ext::Capabilities {
                max_datagram: Some(1200),
                pack_list: true,
                ..ext::Capabilities::default()
            },
            packs: vec![],
        };
        let frame = ext::Frame::control(ext::Message::CapsAck(ack))
            .encode(ext::Via::DATAGRAM)
            .unwrap();
        s.handle_packet(0, &frame);
        sent(&mut s);
        s
    }

    /// The `PACK_WANT` hashes among `packets`.
    fn wanted(packets: &[Vec<u8>]) -> Vec<[u8; 32]> {
        packets
            .iter()
            .filter_map(|d| ext::Frame::decode(d, ext::Via::DATAGRAM).ok())
            .filter_map(|f| match f.message {
                ext::Message::PackWant { sha256 } => Some(sha256),
                _ => None,
            })
            .collect()
    }

    fn pack_list_frames(packs: &[ext::AckPack], max_frame: usize) -> Vec<Vec<u8>> {
        ext::split_pack_list(packs, max_frame)
            .unwrap()
            .iter()
            .map(|f| f.encode(ext::Via::Datagram { max_frame }).unwrap())
            .collect()
    }

    #[test]
    fn a_pack_list_grant_is_announced_once_the_list_is_complete() {
        let mut s = granted_pack_list();
        assert!(drained(&mut s).is_empty(), "nothing before the list");
        let packs = listed_packs(24);
        let frames = pack_list_frames(&packs, 1168);
        assert!(frames.len() > 1);
        let (last, rest) = frames.split_last().unwrap();
        for f in rest {
            s.handle_packet(0, f);
        }
        assert!(
            drained(&mut s).is_empty(),
            "nothing until the list is complete"
        );
        assert!(wanted(&sent(&mut s)).is_empty());
        s.handle_packet(0, last);
        let events = drained(&mut s);
        let [SessionEvent::ExtGranted { grant, packs: got }] = &events[..] else {
            panic!("expected ExtGranted, got {events:?}");
        };
        assert!(grant.caps.pack_list);
        assert_eq!(got, &packs);
        // every pack asked for, required first, once each
        let want = wanted(&sent(&mut s));
        assert_eq!(want.len(), 24);
        assert_eq!(&want[..2], &[packs[0].pack.sha256, packs[1].pack.sha256]);
        // DATA on the last pack's index is the pack's
        let data = ext::Frame::data(23, vec![5])
            .encode(ext::Via::DATAGRAM)
            .unwrap();
        s.handle_packet(0, &data);
        assert!(matches!(
            drained(&mut s)[..],
            [SessionEvent::ExtData { pack_idx: 23, .. }]
        ));
        // a repeated frame after the list is complete changes nothing
        s.handle_packet(0, last);
        assert!(drained(&mut s).is_empty());
        assert!(wanted(&sent(&mut s)).is_empty());
    }

    #[test]
    fn a_bad_pack_list_frame_is_dropped_and_the_list_still_completes() {
        let mut s = granted_pack_list();
        let packs = listed_packs(3);
        let one = |total, r: std::ops::Range<usize>| {
            ext::Frame::control(ext::Message::PackList(ext::PackList {
                total,
                packs: packs[r].to_vec(),
            }))
            .encode(ext::Via::DATAGRAM)
            .unwrap()
        };
        s.handle_packet(0, &one(3, 0..1));
        s.handle_packet(0, &one(4, 1..2)); // total changed: dropped
        s.handle_packet(0, &one(3, 0..2)); // pack_idx 0 again: dropped
        assert!(drained(&mut s).is_empty());
        s.handle_packet(0, &one(3, 1..3));
        assert!(matches!(
            &drained(&mut s)[..],
            [SessionEvent::ExtGranted { packs: got, .. }] if got == &packs
        ));
    }

    #[test]
    fn an_incomplete_pack_list_is_announced_after_the_wait() {
        let mut s = granted_pack_list();
        let packs = listed_packs(24);
        let frames = pack_list_frames(&packs, 480);
        s.handle_packet(0, &frames[0]);
        s.tick(PACK_LIST_WAIT_MS - 1);
        assert!(drained(&mut s).is_empty(), "still waiting");
        s.tick(PACK_LIST_WAIT_MS);
        let events = drained(&mut s);
        let [SessionEvent::ExtGranted { packs: got, .. }] = &events[..] else {
            panic!("expected ExtGranted, got {events:?}");
        };
        assert!(!got.is_empty() && got.len() < 24);
        let early = got.len();
        assert_eq!(wanted(&sent(&mut s)).len(), early);
        // the rest still arrive and are asked for, once each, with no second grant
        for f in &frames[1..] {
            s.handle_packet(0, f);
        }
        assert!(
            drained(&mut s)
                .iter()
                .all(|e| !matches!(e, SessionEvent::ExtGranted { .. }))
        );
        let late = wanted(&sent(&mut s));
        assert_eq!(late.len(), 24 - early);
        assert!(
            late.iter()
                .all(|sha| packs[early..].iter().any(|p| &p.pack.sha256 == sha))
        );
    }

    #[test]
    fn pack_list_without_the_grant_is_ignored() {
        let mut s = granted(ext::Capabilities {
            positions_ext: true,
            ..ext::Capabilities::default()
        });
        sent(&mut s); // the PACK_WANT for the CAPS_ACK's own pack
        let frame = &pack_list_frames(&listed_packs(2), 480)[0];
        s.handle_packet(0, frame);
        assert!(drained(&mut s).is_empty());
        assert!(wanted(&sent(&mut s)).is_empty());
    }

    /// A `CUE` as the server sends it: a datagram on the pack's `pack_idx`.
    fn cue_frame(pack_idx: u16, name: &str) -> Vec<u8> {
        ext::Frame {
            pack_idx,
            long: false,
            message: ext::Message::Cue(ext::cues::Cue {
                version: 0,
                op: ext::cues::CueOp::Loop,
                kind: ext::cues::CueKind::Music,
                name: name.into(),
            }),
        }
        .encode(ext::Via::DATAGRAM)
        .unwrap()
    }

    /// A granted `CUE` on an assigned pack's index is reported; without the
    /// grant, or on an index the zone did not assign, it is dropped.
    #[test]
    fn a_cue_is_reported_only_when_granted_and_on_an_assigned_pack() {
        let mut s = granted(ext::Capabilities {
            pack_cues: true,
            ..ext::Capabilities::default()
        });
        drained(&mut s);
        s.handle_packet(0, &cue_frame(0, "vesper-1"));
        let events = drained(&mut s);
        let [SessionEvent::Cue { pack_idx: 0, cue }] = &events[..] else {
            panic!("expected a cue, got {events:?}");
        };
        assert_eq!(cue.name, "vesper-1");
        assert_eq!(cue.op, ext::cues::CueOp::Loop);
        // pack_idx 3 was never assigned in this session
        s.handle_packet(0, &cue_frame(3, "vesper-1"));
        assert!(drained(&mut s).is_empty());

        let mut s = granted(ext::Capabilities {
            positions_ext: true,
            ..ext::Capabilities::default()
        });
        drained(&mut s);
        s.handle_packet(0, &cue_frame(0, "vesper-1"));
        assert!(drained(&mut s).is_empty(), "pack_cues not granted");
    }

    fn pack_list_add_frames(packs: &[ext::AckPack]) -> Vec<Vec<u8>> {
        ext::split_pack_list_add(packs, 480)
            .unwrap()
            .iter()
            .map(|f| f.encode(ext::Via::DATAGRAM).unwrap())
            .collect()
    }

    #[test]
    fn packs_added_after_the_list_are_reported_and_fetched() {
        let mut s = granted_pack_list();
        let packs = listed_packs(5);
        for f in pack_list_frames(&packs[..2], 480) {
            s.handle_packet(0, &f);
        }
        assert!(matches!(
            &drained(&mut s)[..],
            [SessionEvent::ExtGranted { packs: got, .. }] if got == &packs[..2]
        ));
        assert_eq!(wanted(&sent(&mut s)).len(), 2);
        for f in pack_list_add_frames(&packs[2..]) {
            s.handle_packet(0, &f);
        }
        let events = drained(&mut s);
        let [SessionEvent::PacksAdded { packs: added }] = &events[..] else {
            panic!("expected PacksAdded, got {events:?}");
        };
        assert_eq!(added, &packs[2..]);
        // only the new packs are asked for
        let want = wanted(&sent(&mut s));
        assert_eq!(
            want,
            packs[2..].iter().map(|p| p.pack.sha256).collect::<Vec<_>>()
        );
        // DATA on a new pack's index is the pack's
        let data = ext::Frame::data(4, vec![5])
            .encode(ext::Via::DATAGRAM)
            .unwrap();
        s.handle_packet(0, &data);
        assert!(matches!(
            drained(&mut s)[..],
            [SessionEvent::ExtData { pack_idx: 4, .. }]
        ));
    }

    #[test]
    fn a_bad_pack_list_add_is_dropped_whole() {
        let mut s = granted_pack_list();
        let packs = listed_packs(4);
        let add = |r: std::ops::Range<usize>| {
            ext::Frame::control(ext::Message::PackListAdd(ext::PackListAdd {
                packs: packs[r].to_vec(),
            }))
            .encode(ext::Via::DATAGRAM)
            .unwrap()
        };
        let list = |r: std::ops::Range<usize>| {
            ext::Frame::control(ext::Message::PackList(ext::PackList {
                total: 2,
                packs: packs[r].to_vec(),
            }))
            .encode(ext::Via::DATAGRAM)
            .unwrap()
        };
        // before the list is complete
        s.handle_packet(0, &list(0..1));
        s.handle_packet(0, &add(2..3));
        assert!(drained(&mut s).is_empty());
        assert!(wanted(&sent(&mut s)).is_empty());
        s.handle_packet(0, &list(1..2));
        assert!(matches!(
            &drained(&mut s)[..],
            [SessionEvent::ExtGranted { packs: got, .. }] if got == &packs[..2]
        ));
        sent(&mut s);
        // a pack_idx already in the list, next to a fresh one
        s.handle_packet(0, &add(1..3));
        assert!(drained(&mut s).is_empty());
        assert!(wanted(&sent(&mut s)).is_empty());
        // the list still takes a good one
        s.handle_packet(0, &add(2..4));
        assert!(matches!(
            &drained(&mut s)[..],
            [SessionEvent::PacksAdded { packs: got }] if got == &packs[2..]
        ));
        assert_eq!(wanted(&sent(&mut s)).len(), 2);
    }

    #[test]
    fn pack_list_add_without_the_grant_is_ignored() {
        let mut s = granted(ext::Capabilities {
            positions_ext: true,
            ..ext::Capabilities::default()
        });
        sent(&mut s); // the PACK_WANT for the CAPS_ACK's own pack
        drained(&mut s);
        for f in pack_list_add_frames(&listed_packs(2)) {
            s.handle_packet(0, &f);
        }
        assert!(drained(&mut s).is_empty());
        assert!(wanted(&sent(&mut s)).is_empty());
    }

    fn enter_player(s: &mut Session, pid: i16, ship: i8) {
        let mut buf = Vec::new();
        oss_proto::s2c::PlayerEntering {
            players: vec![oss_proto::common::PlayerData {
                pid,
                name: oss_proto::wire::FixedStr::new(b"Invented"),
                ship,
                attached_to: -1,
                ..Default::default()
            }],
        }
        .encode(&mut buf);
        s.handle_packet(0, &buf);
    }

    /// A banner from the zone is kept for that player and forgotten when
    /// they leave; yours goes out as C2S `0x19`.
    #[test]
    fn banners_are_kept_until_the_player_leaves() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        enter_player(&mut s, 4, 0);
        let mut pixels = [0u8; BANNER_BYTES];
        pixels[0] = 7;
        pixels[BANNER_BYTES - 1] = 200;
        let mut buf = Vec::new();
        oss_proto::s2c::Banner {
            pid: 4,
            banner: oss_proto::wire::Raw(pixels),
        }
        .encode(&mut buf);
        drained(&mut s);
        s.handle_packet(0, &buf);
        assert!(
            drained(&mut s)
                .iter()
                .any(|e| matches!(e, SessionEvent::BannerChanged(4)))
        );
        assert_eq!(s.banner(4), Some(&pixels));
        let mut leave = Vec::new();
        oss_proto::s2c::PlayerLeaving { pid: 4 }.encode(&mut leave);
        s.handle_packet(0, &leave);
        assert_eq!(s.banner(4), None);

        sent(&mut s);
        s.set_banner(&pixels);
        let mut frame = Vec::new();
        c2s::SetBanner {
            banner: oss_proto::wire::Raw(pixels),
        }
        .encode(&mut frame);
        assert!(carries(&sent(&mut s), &frame));
    }

    fn change_ship(s: &mut Session, pid: i16, ship: i8) {
        let mut buf = Vec::new();
        oss_proto::s2c::ShipChange { ship, pid, freq: 0 }.encode(&mut buf);
        s.handle_packet(0, &buf);
    }

    /// The session keeps each player's SHIP_VISUAL while it flies that ship
    /// (spec page `ship-visual`, client rules), and offers `ship_visual`.
    #[test]
    fn ship_visuals_are_kept_until_a_ship_change() {
        assert!(
            SessionConfig::default()
                .extensions
                .is_some_and(|c| c.ship_visual),
            "ship_visual is offered"
        );
        let mut s = granted(ext::Capabilities {
            ship_visual: true,
            ..Default::default()
        });
        enter_player(&mut s, 7, 1);
        // pid 7, 40 px, ship 1, sheet 1 of pack_idx 0
        let sprite = "40011200ffff0a0007002800010101000000";
        s.handle_packet(0, &unhex(sprite));
        let v = s.ship_visual(7).expect("kept");
        assert_eq!((v.radius_px, v.ship_kind), (40, 1));
        assert_eq!(
            v.sprite.map(|sp| (sp.sprite_id, sp.sheet_pack_idx)),
            Some((1, 0))
        );

        // Any ship change clears it, the same ship too.
        change_ship(&mut s, 7, 1);
        assert_eq!(s.ship_visual(7), None);
        s.handle_packet(0, &unhex(sprite));
        assert!(s.ship_visual(7).is_some());

        // For a player not in the arena: ignored, and no event.
        drained(&mut s);
        s.handle_packet(0, &unhex("40011200ffff0600090028000100"));
        assert_eq!(s.ship_visual(9), None);
        assert!(drained(&mut s).is_empty());
    }

    fn banner_seq_frame(m: ext::banners::BannerSeq) -> Vec<u8> {
        ext::Frame::control(ext::Message::BannerSeq(m.encode().unwrap()))
            .encode(ext::Via::DATAGRAM)
            .unwrap()
    }

    /// After a grant of `animated_banners`: the options and each player's
    /// assembled sequence arrive as events, a part of an unfinished one
    /// does not, a player not in the arena is ignored, a player who leaves
    /// is forgotten, and a new arena forgets everything. Your own sequence
    /// goes out as `BANNER_SEQ_SET` parts.
    #[test]
    fn banner_sequences_assemble_and_are_forgotten() {
        use ext::banners::{BannerSeq, BannerSeqSet, Options, Shown};
        let mut s = granted(ext::Capabilities {
            animated_banners: true,
            ..Default::default()
        });
        assert!(s.animated_banners());
        enter_player(&mut s, 5, 0);
        enter_player(&mut s, 9, 0);
        drained(&mut s);
        let options = Options {
            max_frames: 8,
            animated: true,
            chat: true,
            over_ship: false,
        };
        let frames: Vec<[u8; BANNER_BYTES]> = (1..=6).map(|i| [i; BANNER_BYTES]).collect();
        let parts = ext::banners::split(5, 1, 12, &frames).unwrap();
        s.handle_packet(0, &banner_seq_frame(BannerSeq::Options(options)));
        s.handle_packet(0, &banner_seq_frame(BannerSeq::Part(parts[1].clone())));
        assert_eq!(drained(&mut s), [SessionEvent::BannerOptions(options)]);
        assert_eq!(s.banner_seq(5), Some(&Shown::None));
        s.handle_packet(0, &banner_seq_frame(BannerSeq::Part(parts[0].clone())));
        s.handle_packet(
            0,
            &banner_seq_frame(BannerSeq::Pack {
                pid: 9,
                version: 1,
                pack_idx: 2,
                banner_id: 40,
            }),
        );
        // Not in the arena.
        s.handle_packet(
            0,
            &banner_seq_frame(BannerSeq::None {
                pid: 77,
                version: 1,
            }),
        );
        assert_eq!(
            drained(&mut s),
            [
                SessionEvent::BannerSeqChanged(5),
                SessionEvent::BannerSeqChanged(9)
            ]
        );
        assert_eq!(
            s.banner_seq(5),
            Some(&Shown::Frames {
                hold: 12,
                frames: frames.clone()
            })
        );
        assert_eq!(s.banner_seq(77), None);
        assert_eq!(s.banner_options(), Some(options));

        let mut leave = Vec::new();
        oss_proto::s2c::PlayerLeaving { pid: 9 }.encode(&mut leave);
        s.handle_packet(0, &leave);
        assert_eq!(s.banner_seq(9), None);
        let mut arena = Vec::new();
        oss_proto::s2c::PlayerId {
            pid: 3,
            arena: None,
        }
        .encode(&mut arena);
        s.handle_packet(0, &arena);
        assert_eq!(s.banner_seq(5), None);
        assert_eq!(s.banner_options(), None);

        sent(&mut s);
        assert!(s.set_banner_seq(20, &frames));
        let sets: Vec<BannerSeqSet> = sent(&mut s)
            .iter()
            .filter_map(|d| ext::Frame::decode(d, ext::Via::DATAGRAM).ok())
            .filter_map(|f| match f.message {
                ext::Message::BannerSeqSet(b) => BannerSeqSet::decode(&b).ok(),
                _ => None,
            })
            .collect();
        let want: Vec<BannerSeqSet> = ext::banners::split(0, 1, 20, &frames)
            .unwrap()
            .into_iter()
            .map(BannerSeqSet::Part)
            .collect();
        assert_eq!(sets, want);
        assert!(!s.set_banner_seq(9, &frames), "hold out of range");
        assert!(s.set_banner_seq(0, &[]));
    }

    /// Without the grant, no sequence is kept and none is sent.
    #[test]
    fn banner_sequences_need_the_grant() {
        let mut s = granted(ext::Capabilities::default());
        enter_player(&mut s, 5, 0);
        drained(&mut s);
        s.handle_packet(
            0,
            &banner_seq_frame(ext::banners::BannerSeq::None { pid: 5, version: 1 }),
        );
        assert!(drained(&mut s).is_empty());
        assert_eq!(s.banner_seq(5), None);
        assert!(!s.set_banner_seq(20, &[[1; BANNER_BYTES]]));
    }

    /// The vendored `staff_levels` conformance vectors
    /// (`tests/vectors/extension-packet/staff-levels.json`) through a real
    /// session: an `enter` step is a new arena's player id, a `leave` step
    /// that player's 0x04, and a `frame` a datagram as it came. The result is
    /// every player the session tags, or none when `show` is off (the
    /// client's setting, applied by the player list).
    #[test]
    fn staff_levels_vectors() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/vectors/extension-packet/staff-levels.json");
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v["spec_version"], "0.18.0");
        let cases = v["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 16);
        for c in cases {
            let id = c["id"].as_str().unwrap();
            let input = &c["input"];
            let mut s = granted(ext::Capabilities {
                staff_levels: input["granted"].as_bool().unwrap(),
                ..Default::default()
            });
            for step in input["steps"].as_array().unwrap() {
                let mut buf = Vec::new();
                if step.get("enter").is_some() {
                    oss_proto::s2c::PlayerId {
                        pid: 1000,
                        arena: None,
                    }
                    .encode(&mut buf);
                } else if let Some(pid) = step.get("leave") {
                    oss_proto::s2c::PlayerLeaving {
                        pid: pid.as_i64().unwrap() as i16,
                    }
                    .encode(&mut buf);
                } else {
                    buf = unhex(step["frame"].as_str().unwrap());
                }
                s.handle_packet(0, &buf);
            }
            let show = input.get("show").is_none_or(|b| b.as_bool().unwrap());
            let tags: serde_json::Map<String, serde_json::Value> = s
                .staff_tags()
                .filter(|_| show)
                .map(|(pid, t)| (pid.to_string(), t.to_string().into()))
                .collect();
            assert_eq!(serde_json::json!({ "ok": tags }), c["expect"], "{id}");
            for (pid, t) in s.staff_tags() {
                assert_eq!(s.staff_tag(pid as i16), Some(t), "{id}");
            }
        }
    }

    /// A STAFF_LEVELS is dropped without the grant, and a granted one is
    /// read only for the arena it came in: a new arena starts with nobody
    /// tagged, and a player who leaves loses their tag.
    #[test]
    fn staff_tags_follow_the_arena() {
        let full = "40011f00ffff0d00000103000500032a0001090002"; // 5 Z, 42 M, 9 S
        let mut off = granted(ext::Capabilities::default());
        off.handle_packet(0, &unhex(full));
        assert_eq!(off.staff_tag(5), None, "not granted");

        let mut s = granted(ext::Capabilities {
            staff_levels: true,
            ..Default::default()
        });
        s.handle_packet(0, &unhex(full));
        assert_eq!(
            [
                s.staff_tag(5),
                s.staff_tag(42),
                s.staff_tag(9),
                s.staff_tag(7)
            ],
            [Some('Z'), Some('M'), Some('S'), None]
        );
        assert_eq!(s.staff_tag(-1), None);
        assert!(
            drained(&mut s)
                .iter()
                .all(|e| !matches!(e, SessionEvent::Other(_))),
            "no stray event"
        );
        let mut leave = Vec::new();
        oss_proto::s2c::PlayerLeaving { pid: 42 }.encode(&mut leave);
        s.handle_packet(0, &leave);
        assert_eq!(s.staff_tag(42), None);
        let mut arena = Vec::new();
        oss_proto::s2c::PlayerId {
            pid: 3,
            arena: None,
        }
        .encode(&mut arena);
        s.handle_packet(0, &arena);
        assert_eq!(s.staff_tags().count(), 0, "a new arena starts empty");
    }

    /// A HUD_POLICY is dropped without the `hud_layout` grant. A granted one
    /// is kept, with no event, until a later one replaces it or the player
    /// enters another arena; one that doesn't decode changes nothing.
    #[test]
    fn the_hud_policy_is_kept_for_the_arena() {
        // The spec's example: packs off the radar, personal styles allowed.
        let example = "40011e00ffff040000bf0301";
        let mut off = granted(ext::Capabilities::default());
        off.handle_packet(0, &unhex(example));
        assert_eq!(off.hud_policy(), None, "not granted");

        let mut s = granted(ext::Capabilities {
            hud_layout: true,
            ..Default::default()
        });
        assert_eq!(s.hud_policy(), None, "none sent yet");
        s.handle_packet(0, &unhex(example));
        assert_eq!(
            s.hud_policy(),
            Some(ext::HudPolicy {
                version: 0,
                pack_slots: 0x03bf,
                personal_styles: true,
            })
        );
        assert!(
            drained(&mut s)
                .iter()
                .all(|e| !matches!(e, SessionEvent::Other(_))),
            "no stray event"
        );
        // Every slot, no personal styles: replaces the one before.
        s.handle_packet(0, &unhex("40011e00ffff040000ff0300"));
        assert_eq!(
            s.hud_policy(),
            Some(ext::HudPolicy {
                version: 0,
                pack_slots: 0x03ff,
                personal_styles: false,
            })
        );
        // Version 1 is malformed: the policy in force stays.
        s.handle_packet(0, &unhex("40011e00ffff040001000001"));
        assert_eq!(s.hud_policy().map(|p| p.pack_slots), Some(0x03ff));
        let mut arena = Vec::new();
        oss_proto::s2c::PlayerId {
            pid: 3,
            arena: None,
        }
        .encode(&mut arena);
        s.handle_packet(0, &arena);
        assert_eq!(s.hud_policy(), None, "a new arena has no zone rule");
    }

    /// Spec vectors fed through the session after a grant of tile layers and
    /// ship visuals: each known message becomes its event.
    #[test]
    fn extension_vectors_become_events_once_granted() {
        let mut s = granted(ext::Capabilities {
            tile_layer: true,
            ship_visual: true,
            ..Default::default()
        });
        // A SHIP_VISUAL is kept only for a player in the arena.
        enter_player(&mut s, 42, 4);
        drained(&mut s);
        // decode-data-voice-play-req
        s.handle_packet(0, &unhex("40011000000002000102"));
        // decode-tile-layer-opaque
        s.handle_packet(0, &unhex("40011100ffff05000102030405"));
        // decode-ship-visual-no-sprite
        s.handle_packet(0, &unhex("40011200ffff06002a0014000400"));
        // Answers for packs this session did not ask for are dropped: the
        // listed pack is [0x11; 32], and these are for other hashes
        // (decode-pack-unavailable, and a long-flag PACK_BLOB as a sized
        // transfer carries it).
        let mut unavailable = unhex("40010500ffff2100");
        unavailable.extend([0x3c; 32]);
        unavailable.push(1);
        s.handle_packet(0, &unavailable);
        let blob = ext::Frame {
            pack_idx: ext::CONTROL,
            long: true,
            message: ext::Message::PackBlob {
                sha256: [0x22; 32],
                zip: vec![0x50; 600],
            },
        }
        .encode(ext::Via::Sized)
        .unwrap();
        s.handle_packet(0, &blob);

        assert_eq!(
            drained(&mut s),
            [
                SessionEvent::ExtData {
                    pack_idx: 0,
                    payload: vec![1, 2]
                },
                SessionEvent::TileLayer(vec![1, 2, 3, 4, 5]),
                SessionEvent::ShipVisual(ext::ShipVisual {
                    pid: 42,
                    radius_px: 20,
                    ship_kind: 4,
                    sprite: None,
                }),
            ]
        );
    }

    /// What must be ignored is ignored, and nothing disconnects: an unknown
    /// proto or msg, a malformed frame, `DATA` for a pack not listed, and
    /// messages the grant did not cover. Settings that follow still apply.
    #[test]
    fn unknown_or_ungranted_extension_frames_are_dropped_and_play_goes_on() {
        let mut s = granted(ext::Capabilities::default());
        s.state = State::Playing;
        for frame in [
            "40020100ffff040001010000",     // decode-unknown-proto
            "40017f00ffff010000",           // decode-unknown-msg
            "40010100ffff04000101000000",   // decode-trailing-bytes
            "40011200ffff0600010010000800", // decode-ship-visual-bad-kind
            "40011000ffff02000102",         // decode-data-with-control-idx
            "40011000050002000102",         // DATA for a pack_idx not listed
            "40011100ffff05000102030405",   // TILE_LAYER, not granted
            "40011200ffff06002a0014000400", // SHIP_VISUAL, not granted
            "40010100ffff040001010000",     // a CAPS, which is the client's to send
        ] {
            s.handle_packet(0, &unhex(frame));
        }
        assert_eq!(drained(&mut s), []);
        assert_eq!(s.state, State::Playing);

        let mut settings = Vec::new();
        ClientSettings::default().encode(&mut settings);
        s.handle_packet(0, &settings);
        assert!(matches!(
            drained(&mut s).first(),
            Some(SessionEvent::Settings(_))
        ));
    }

    /// The zone's view cap comes from the last two zone-wide shorts
    /// (`Misc:MaxViewWidth`, `Misc:MaxViewHeight`); none sent, or 0, is no cap.
    /// The resolution set from it is what the next `GoArena` reports.
    #[test]
    fn the_view_cap_is_read_from_the_settings() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        assert_eq!(s.view_cap(), (0, 0), "no settings yet");
        s.state = State::Playing;
        let mut cs = ClientSettings::default();
        cs.shorts[56] = 1280;
        cs.shorts[57] = 800;
        let mut settings = Vec::new();
        cs.encode(&mut settings);
        s.handle_packet(0, &settings);
        assert_eq!(s.view_cap(), (1280, 800));
        // A negative value (a mistyped setting) is no cap, not a huge one.
        cs.shorts[57] = -1;
        settings.clear();
        cs.encode(&mut settings);
        s.handle_packet(0, &settings);
        assert_eq!(s.view_cap(), (1280, 0));

        s.set_resolution((1280, 800));
        assert_eq!(s.cfg.resolution, (1280, 800));
    }

    /// Before a valid handshake nothing but a `CAPS_ACK` is acted on, and a
    /// `CAPS_ACK` that grants what was not offered leaves the session classic.
    #[test]
    fn without_a_valid_ack_the_session_stays_classic() {
        // No CAPS sent yet: a CAPS_ACK is ignored (decode-caps-ack-minimal).
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.handle_packet(0, &unhex("40010200ffff0300010000"));
        assert_eq!(drained(&mut s), []);

        // Offered nothing; the ack grants tile_layer (check-ack-unoffered-flag).
        s.offer_extensions();
        s.handle_packet(0, &unhex("40010200ffff05000101020000"));
        assert_eq!(drained(&mut s), []);
        assert!(s.ext_grant.is_none());
        // So a DATA frame is not delivered.
        s.handle_packet(0, &unhex("40011000000002000102"));
        assert_eq!(drained(&mut s), []);

        // A valid one afterwards still turns extensions on, once.
        s.handle_packet(0, &unhex("40010200ffff0300010000"));
        assert!(matches!(
            drained(&mut s)[..],
            [SessionEvent::ExtGranted { .. }]
        ));
        s.handle_packet(0, &unhex("40010200ffff0300010000"));
        assert_eq!(drained(&mut s), [], "a second CAPS_ACK is ignored");
    }

    fn settings_session() -> Session {
        granted(ext::Capabilities {
            pack_settings: true,
            ..ext::Capabilities::default()
        })
    }

    fn settings_frames(revision: u32, can_write: bool, entries: &[(&str, String)]) -> Vec<Vec<u8>> {
        let entries: pack_settings::Entries = entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect();
        ext::settings::split_settings(0, 1, revision, can_write, &entries, 480)
            .unwrap()
            .into_iter()
            .map(|b| {
                ext::Frame::control(ext::Message::Settings(b))
                    .encode(ext::Via::DATAGRAM)
                    .unwrap()
            })
            .collect()
    }

    fn result_frame(request: u8, status: ext::settings::Status, revision: u32) -> Vec<u8> {
        let mut body = Vec::new();
        ext::settings::SettingsResult {
            pack_idx: 0,
            request,
            status,
            revision,
        }
        .encode(&mut body)
        .unwrap();
        ext::Frame::control(ext::Message::SettingsResult(body))
            .encode(ext::Via::DATAGRAM)
            .unwrap()
    }

    /// The `SETTINGS_SET` bodies among `packets`.
    fn settings_sets(packets: &[Vec<u8>]) -> Vec<ext::settings::SettingsSet> {
        packets
            .iter()
            .filter_map(|d| ext::Frame::decode(d, ext::Via::DATAGRAM).ok())
            .filter_map(|f| match f.message {
                ext::Message::SettingsSet(b) => ext::settings::SettingsSet::decode(&b).ok(),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn pack_settings_arrive_in_chunks_and_a_change_is_answered() {
        let mut s = settings_session();
        assert!(s.pack_settings(0).is_none());
        let long = "1,2,3;".repeat(150);
        let frames = settings_frames(4, true, &[("course.1", long.clone())]);
        assert!(frames.len() > 1);
        for f in &frames {
            s.handle_packet(0, f);
        }
        assert_eq!(
            drained(&mut s),
            [SessionEvent::PackSettings { pack_idx: 0 }]
        );
        let held = s.pack_settings(0).unwrap();
        assert_eq!((held.revision, held.can_write), (4, true));
        assert_eq!(held.entries["course.1"], long.as_bytes());

        // A change longer than a frame goes in several SETTINGS_SET.
        let change: pack_settings::Entries = [
            ("course.1".to_string(), Vec::new()),
            ("course.2".to_string(), long.as_bytes().to_vec()),
        ]
        .into();
        sent(&mut s);
        s.configure_pack(0, &change).unwrap();
        let sets = settings_sets(&sent(&mut s));
        assert!(sets.len() > 1);
        assert!(sets.iter().all(|x| x.header() == sets[0].header()));
        let (_, request, epoch, base) = sets[0].header();
        assert_eq!((epoch, base), (1, 4));
        let mut list = Vec::new();
        for x in &sets {
            list.extend_from_slice(&x.chunk.data);
        }
        assert_eq!(
            ext::settings::decode_list(ext::settings::ListKind::Changes, &list).unwrap(),
            change
        );
        assert_eq!(
            s.configure_pack(0, &change),
            Err(pack_settings::ConfigureError::Busy)
        );

        // The new settings, then the answer.
        for f in settings_frames(5, true, &[("course.2", long.clone())]) {
            s.handle_packet(0, &f);
        }
        s.handle_packet(0, &result_frame(request, ext::settings::Status::Ok, 5));
        assert_eq!(
            drained(&mut s),
            [
                SessionEvent::PackSettings { pack_idx: 0 },
                SessionEvent::PackConfigured {
                    pack_idx: 0,
                    status: "ok"
                }
            ]
        );
        assert!(!s.pack_configure_waiting(0));
    }

    #[test]
    fn a_pack_settings_change_times_out_or_ends_on_leaving_the_arena() {
        let mut s = settings_session();
        for f in settings_frames(1, true, &[]) {
            s.handle_packet(0, &f);
        }
        drained(&mut s);
        let change: pack_settings::Entries = [("mode".to_string(), b"2".to_vec())].into();
        // The test session never connects, so its transport would give up
        // on a tick: drive the clock and the timeout directly.
        s.last_now_ms = 1_000;
        s.configure_pack(0, &change).unwrap();
        s.pack_settings_timeout(1_000 + pack_settings::ANSWER_TIMEOUT_MS - 10);
        let early = drained(&mut s);
        assert!(
            early
                .iter()
                .all(|e| !matches!(e, SessionEvent::PackConfigured { .. })),
            "{early:?}"
        );
        s.pack_settings_timeout(1_000 + pack_settings::ANSWER_TIMEOUT_MS);
        assert!(drained(&mut s).contains(&SessionEvent::PackConfigured {
            pack_idx: 0,
            status: "timeout"
        }));

        s.configure_pack(0, &change).unwrap();
        s.handle_packet(0, &[0x01, 0x07, 0x00]);
        let events = drained(&mut s);
        assert_eq!(
            events[..2],
            [
                SessionEvent::PackConfigured {
                    pack_idx: 0,
                    status: "unavailable"
                },
                SessionEvent::EnteredArena { pid: 7 }
            ]
        );
        assert!(s.pack_settings(0).is_none());
        assert_eq!(
            s.configure_pack(0, &change),
            Err(pack_settings::ConfigureError::Unavailable)
        );
    }

    #[test]
    fn pack_settings_need_the_grant_and_write_permission() {
        let mut s = granted(ext::Capabilities {
            commands: true,
            ..ext::Capabilities::default()
        });
        for f in settings_frames(1, true, &[]) {
            s.handle_packet(0, &f);
        }
        assert!(drained(&mut s).is_empty());
        assert!(s.pack_settings(0).is_none());

        let mut s = settings_session();
        for f in settings_frames(1, false, &[("mode", "1".into())]) {
            s.handle_packet(0, &f);
        }
        drained(&mut s);
        let change: pack_settings::Entries = [("mode".to_string(), b"2".to_vec())].into();
        assert_eq!(
            s.configure_pack(0, &change),
            Err(pack_settings::ConfigureError::Denied)
        );
        // An answer nobody waits for is ignored.
        s.handle_packet(0, &result_frame(1, ext::settings::Status::Ok, 2));
        assert!(drained(&mut s).is_empty());
    }

    /// The offer is the protocol, the script API the client runs, and
    /// exactly the configured capabilities, and `None` offers nothing.
    #[test]
    fn the_offer_is_what_the_config_says() {
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.offer_extensions();
        let offer = s.ext_offer.clone().unwrap();
        assert_eq!(offer.ext_protocol, ext::PROTO);
        // A zone serves no pack whose api_version is above the offer's, so
        // an offer below the API the client runs keeps those packs away.
        assert_eq!(offer.api_version, pack::API_VERSION);
        assert_eq!(
            offer.caps,
            ext::Capabilities {
                positions_ext: true,
                position_rate: Some(POSITION_RATE_OFFER),
                max_datagram: Some(MAX_DATAGRAM_OFFER),
                ship_visual: true,
                commands: true,
                pack_list: true,
                pack_settings: true,
                animated_banners: true,
                pack_signatures: true,
                level_file_swap: true,
                staff_levels: true,
                hud_layout: true,
                pack_cues: true,
                compress: vec![ext::compression::ZSTD],
                ..Default::default()
            },
            "the default offers positions_ext, position_rate, max_datagram, ship_visual, commands, pack_list, pack_settings, animated_banners, pack_signatures, level_file_swap, staff_levels, hud_layout and pack_cues, which the session implements"
        );
        assert!(offer.packs.is_empty());
        s.offer_extensions();
        assert_eq!(s.ext_offer, Some(offer), "offered once");

        let mut off = Session::new(
            SessionConfig {
                extensions: None,
                ..SessionConfig::default()
            },
            0,
            1,
        );
        off.offer_extensions();
        assert_eq!(off.ext_offer, None);
    }

    /// A `POS_EXT` frame around `records`, as a server sends it.
    fn pos_ext_frame(base_time: u32, records: Vec<ext::pos::PosRecord>) -> Vec<u8> {
        ext::pos::PosExt { base_time, records }
            .into_frame()
            .encode(ext::Via::DATAGRAM)
            .unwrap()
    }

    fn pos_granted() -> Session {
        let mut s = granted(ext::Capabilities {
            positions_ext: true,
            ..Default::default()
        });
        s.state = State::Playing;
        for pid in [7, 8, 9] {
            s.players.insert(pid, arena_player(pid));
        }
        s
    }

    /// Tracing keeps every decoded update, each with the clock it came in
    /// at, even when a later one in the same pump has replaced the
    /// player's position; it is off unless asked for.
    #[test]
    fn traced_positions_keep_every_update() {
        let body = "a086010001\
                    0700fdff800002000004d00700000a002c0101b004";
        let mut frame = unhex("40011300ffff1a00");
        frame.extend(unhex(body));

        let mut s = pos_granted();
        s.handle_packet(0, &frame);
        assert!(s.take_traced_positions().is_empty());

        let mut s = pos_granted();
        s.trace_positions(true);
        s.last_now_ms = 4_321;
        s.handle_packet(0, &frame);
        s.handle_packet(0, &frame);
        let traced = s.take_traced_positions();
        assert_eq!(traced.len(), 2);
        assert!(traced.iter().all(|t| t.pid == 7 && t.now_ms == 4_321));
        assert_eq!(Some(traced[0].pos), s.players[&7].position);
        assert!(s.take_traced_positions().is_empty());
        s.trace_positions(false);
        s.handle_packet(0, &frame);
        assert!(s.take_traced_positions().is_empty());
    }

    /// The spec's worked example, as a whole frame written out by hand from
    /// the layout (not by the encoder): player 7 at (512.5, 1024) pixels,
    /// 3 ticks before base time 100000, 2000 px/10 s right, rotation 10,
    /// bounty 300, energy 1200. It moves the player like a `0x28` would, at
    /// the record's full 32-bit time, in whole pixels.
    #[test]
    fn a_granted_pos_ext_moves_the_player() {
        let mut s = pos_granted();
        let body = "a086010001\
                    0700fdff800002000004d00700000a002c0101b004";
        let mut frame = unhex("40011300ffff1a00");
        frame.extend(unhex(body));
        s.handle_packet(0, &frame);
        assert_eq!(
            s.players[&7].position,
            Some(RemotePosition {
                x: 512,
                y: 1024,
                x_speed: 2000,
                y_speed: 0,
                rotation: 10,
                status: 0,
                bounty: 300,
                energy: Some(1200),
                server_ticks: 99_997,
                weapon: None,
                uplink: 0,
            })
        );
        assert_eq!(
            drained(&mut s),
            [SessionEvent::PlayerMoved {
                pid: 7,
                pos: s.players[&7].position.unwrap()
            }]
        );
    }

    /// The tail: energy comes from the extra data when that is sent instead,
    /// a weapon word fires a weapon (and counts as a weapon received, as a
    /// `0x05` would), and negative coordinates round down to whole pixels.
    #[test]
    fn pos_ext_tails_fill_energy_and_weapons() {
        use ext::pos::PosRecord;
        let mut s = pos_granted();
        let before = s.weapons_received;
        let mut extra = [0u8; 10];
        extra[..2].copy_from_slice(&900u16.to_le_bytes());
        let fired = WeaponInfo(0x0021); // kind 1, level 1
        let recs = vec![
            PosRecord {
                extra: Some(extra),
                weapon: Some(fired.0),
                latency: Some(4),
                ..PosRecord::new(8, 0, -1, 256 * 3 + 255)
            },
            PosRecord {
                weapon: Some(0),
                ext: Some(vec![1, 2, 3]),
                ..PosRecord::new(9, 0, 0, 0)
            },
        ];
        s.handle_packet(0, &pos_ext_frame(500, recs));
        let p8 = s.players[&8].position.unwrap();
        assert_eq!((p8.x, p8.y, p8.energy), (-1, 3, Some(900)));
        assert_eq!(p8.weapon, Some(fired));
        let p9 = s.players[&9].position.unwrap();
        assert_eq!(
            (p9.weapon, p9.energy),
            (None, None),
            "weapon kind 0 fires nothing"
        );
        assert_eq!(s.weapons_received, before.wrapping_add(2));
    }

    /// Per player the newest record wins, comparing modulo 2^32: an older
    /// one later in the same frame, or in a later frame, changes nothing,
    /// across the wrap of the 32-bit clock too.
    #[test]
    fn pos_ext_keeps_the_newest_record_per_player() {
        use ext::pos::PosRecord;
        let mut s = pos_granted();
        let base = u32::MAX - 1;
        s.handle_packet(
            0,
            &pos_ext_frame(
                base,
                vec![
                    PosRecord::new(7, 5, 100 << 8, 0),
                    PosRecord::new(7, -5, 200 << 8, 0),
                ],
            ),
        );
        let p = s.players[&7].position.unwrap();
        assert_eq!((p.x, p.server_ticks), (100, 3), "base + 5 wraps to 3");
        // An older frame: ignored.
        s.handle_packet(
            0,
            &pos_ext_frame(base, vec![PosRecord::new(7, 0, 300 << 8, 0)]),
        );
        assert_eq!(s.players[&7].position.unwrap().x, 100);
        // A newer one: applied.
        s.handle_packet(
            0,
            &pos_ext_frame(10, vec![PosRecord::new(7, 0, 400 << 8, 0)]),
        );
        assert_eq!(s.players[&7].position.unwrap().x, 400);
    }

    /// Two updates from one player in one pump each raise their own event
    /// with their own position, oldest first, so the earlier one's weapon is
    /// not lost behind the later one (which is what the player's position
    /// already holds by the time the events are read).
    #[test]
    fn every_update_in_a_pump_is_its_own_event() {
        use ext::pos::PosRecord;
        let mut s = pos_granted();
        let fired = WeaponInfo(0x0021);
        s.handle_packet(
            0,
            &pos_ext_frame(
                1_000,
                vec![
                    PosRecord {
                        weapon: Some(fired.0),
                        ..PosRecord::new(8, 0, 100 << 8, 0)
                    },
                    PosRecord::new(8, 2, 104 << 8, 0),
                ],
            ),
        );
        let moved: Vec<RemotePosition> = drained(&mut s)
            .into_iter()
            .filter_map(|e| match e {
                SessionEvent::PlayerMoved { pid: 8, pos } => Some(pos),
                _ => None,
            })
            .collect();
        assert_eq!(moved.len(), 2);
        assert_eq!(
            (moved[0].x, moved[0].server_ticks, moved[0].weapon),
            (100, 1_000, Some(fired))
        );
        assert_eq!(
            (moved[1].x, moved[1].server_ticks, moved[1].weapon),
            (104, 1_002, None)
        );
        assert_eq!(s.players[&8].position, Some(moved[1]));
    }

    /// The millisecond clock is the tick clock times ten, plus the
    /// milliseconds since the tick.
    #[test]
    fn the_millisecond_clock_follows_the_ticks() {
        let s = pos_granted();
        for now in [50_000u64, 50_003, 50_009, 50_010] {
            assert_eq!(
                s.server_clock_ms(now),
                s.server_ticks(now).wrapping_mul(10) + (now % 10) as u32,
                "{now}"
            );
        }
        assert_eq!(s.server_clock_ms(50_009) - s.server_clock_ms(50_000), 9);
    }

    /// An update that arrives after a newer one from the same player is not
    /// applied, but a weapon fired in it is raised as a `LateWeapon`, once:
    /// not again for a second copy, nor for a copy of a weapon update that
    /// was already applied in order.
    #[test]
    fn a_weapon_in_an_out_of_order_update_is_still_raised_once() {
        let mut s = pos_granted();
        drained(&mut s);
        let fired = WeaponInfo(0x0021);
        let at = |x: i16, server_ticks: u32, weapon| RemotePosition {
            x,
            server_ticks,
            weapon,
            ..Default::default()
        };
        let (first, newer, late) = (
            at(96, 998, Some(WeaponInfo(0x0041))),
            at(104, 1_002, None),
            at(100, 1_000, Some(fired)),
        );
        s.update_position(8, first);
        s.update_position(8, newer);
        s.update_position(8, late);
        assert_eq!(
            drained(&mut s),
            [
                SessionEvent::PlayerMoved { pid: 8, pos: first },
                SessionEvent::PlayerMoved { pid: 8, pos: newer },
                SessionEvent::LateWeapon { pid: 8, pos: late },
            ]
        );
        assert_eq!(s.players[&8].position, Some(newer), "the ship stays put");

        // a second copy of the late one, a copy of the first (applied in
        // order), and a stale update with no weapon raise nothing
        s.update_position(8, late);
        s.update_position(8, first);
        s.update_position(8, at(90, 999, None));
        assert_eq!(drained(&mut s), []);
        assert_eq!(s.players[&8].position, Some(newer));
    }

    /// Each form that relays the sender's uplink latency carries it on the
    /// update, capped at [`MAX_UPLINK_TICKS`]; the stamp stays the zone's, so
    /// ordering and the jitter figure are unchanged.
    #[test]
    fn remote_updates_carry_the_relayed_uplink() {
        use ext::pos::PosRecord;
        let mut s = pos_granted();
        let now = 50_000u64;
        s.last_now_ms = now;
        let zone = s.server_ticks(now).wrapping_sub(3);
        let mut buf = Vec::new();
        oss_proto::position::S2CPosition {
            time: zone as u16,
            c2s_latency: 7,
            player_id: 7,
            ..Default::default()
        }
        .encode(&mut buf);
        s.handle_packet(now, &buf);
        let p7 = s.players[&7].position.unwrap();
        assert_eq!((p7.server_ticks, p7.uplink), (zone, 7), "0x28");

        buf.clear();
        oss_proto::position::S2CWeapon {
            time: zone as u16,
            c2s_latency: 12,
            player_id: 8,
            ..Default::default()
        }
        .encode(&mut buf);
        s.handle_packet(now, &buf);
        let p8 = s.players[&8].position.unwrap();
        assert_eq!((p8.server_ticks, p8.uplink), (zone, 12), "0x05");

        s.handle_packet(
            now,
            &pos_ext_frame(
                zone,
                vec![PosRecord {
                    latency: Some(200),
                    ..PosRecord::new(9, 0, 0, 0)
                }],
            ),
        );
        let p9 = s.players[&9].position.unwrap();
        assert_eq!(
            (p9.server_ticks, p9.uplink),
            (zone, MAX_UPLINK_TICKS),
            "POS_EXT, capped"
        );
        // A record without a latency has none.
        s.handle_packet(
            now,
            &pos_ext_frame(zone.wrapping_add(1), vec![PosRecord::new(9, 0, 0, 0)]),
        );
        assert_eq!(s.players[&9].position.unwrap().uplink, 0);
    }

    /// A frame with a bad record is dropped whole: the good record before it
    /// does not move its player, and nothing disconnects.
    #[test]
    fn a_bad_pos_ext_frame_moves_nobody() {
        let mut s = pos_granted();
        let mut frame = pos_ext_frame(
            1,
            vec![
                ext::pos::PosRecord::new(7, 0, 1 << 8, 1 << 8),
                ext::pos::PosRecord::new(8, 0, 2 << 8, 2 << 8),
            ],
        );
        // Rotation of the second record (header 8, body header 5, record 19,
        // rotation at 14) set to 40.
        frame[8 + 5 + 19 + 14] = 40;
        s.handle_packet(0, &frame);
        // Truncated: the second record cut short.
        let whole = pos_ext_frame(
            1,
            vec![
                ext::pos::PosRecord::new(7, 0, 1 << 8, 1 << 8),
                ext::pos::PosRecord::new(8, 0, 2 << 8, 2 << 8),
            ],
        );
        let mut cut = whole[..whole.len() - 4].to_vec();
        let len = (cut.len() - 8) as u16;
        cut[6..8].copy_from_slice(&len.to_le_bytes());
        s.handle_packet(0, &cut);
        assert_eq!(s.players[&7].position, None);
        assert_eq!(s.players[&8].position, None);
        assert_eq!(drained(&mut s), []);
        assert_ne!(s.state, State::Closed);
    }

    /// `POS_EXT` counts only after a grant of `positions_ext`: before any
    /// handshake, or under a grant without it, it is dropped.
    #[test]
    fn pos_ext_needs_the_grant() {
        let frame = pos_ext_frame(1, vec![ext::pos::PosRecord::new(7, 0, 1 << 8, 0)]);

        let mut classic = Session::new(SessionConfig::default(), 0, 1);
        classic.state = State::Playing;
        classic.players.insert(7, arena_player(7));
        classic.handle_packet(0, &frame);
        assert_eq!(classic.players[&7].position, None, "no handshake");

        let mut s = granted(ext::Capabilities::default());
        s.state = State::Playing;
        s.players.insert(7, arena_player(7));
        s.handle_packet(0, &frame);
        assert_eq!(
            s.players[&7].position, None,
            "granted without positions_ext"
        );
    }

    /// The original position packets still move players after the grant,
    /// ordered against `POS_EXT` by time.
    #[test]
    fn original_positions_still_count_after_the_grant() {
        let mut s = pos_granted();
        let now = 20_000;
        let ticks = s.server_ticks(now);
        s.handle_packet(
            now,
            &pos_ext_frame(
                ticks.wrapping_sub(50),
                vec![ext::pos::PosRecord::new(7, 0, 10 << 8, 0)],
            ),
        );
        assert_eq!(s.players[&7].position.unwrap().x, 10);
        // S2C 0x28 at the current time, written out from its layout:
        // type, rotation, time, x, ping, bounty, pid, status, y speed, y, x speed.
        let mut p = vec![0x28, 4];
        p.extend((ticks as u16).to_le_bytes());
        p.extend(50i16.to_le_bytes());
        p.push(0);
        p.push(3);
        p.push(7);
        p.push(0);
        p.extend(0i16.to_le_bytes());
        p.extend(60i16.to_le_bytes());
        p.extend(0i16.to_le_bytes());
        s.handle_packet(now, &p);
        let pos = s.players[&7].position.unwrap();
        assert_eq!((pos.x, pos.y), (50, 60));
    }

    /// oss-client#373: `server.set` comes out as the arena's settings, marked
    /// asked for after `?quickfix`; changes go out as `0x1D`; the zone's refusal
    /// soon after a send is reported, and only then.
    #[test]
    fn quickfix_settings_arrive_changes_go_and_refusals_are_seen() {
        let file = |s: &mut Session, now: u64| {
            s.last_now_ms = now;
            let mut data = Vec::new();
            s2c::IncomingFile {
                name: FixedStr::new(b"server.set"),
                data: b"Bomb:BombExplodeDelay:150:::How long\r\n".to_vec(),
            }
            .encode(&mut data);
            s.handle_packet(now, &data);
        };
        let refusal = |s: &mut Session, now: u64| {
            s.last_now_ms = now;
            let mut data = Vec::new();
            s2c::S2CChat(ChatBody {
                kind: chat_type::ARENA,
                sound: 0,
                pid: -1,
                text: quickfix::REFUSAL.as_bytes().to_vec(),
            })
            .encode(&mut data);
            s.handle_packet(now, &data);
        };
        let mut s = Session::new(SessionConfig::default(), 0, 1);
        s.last_now_ms = 1_000;
        s.send_chat(chat_type::PUBLIC, -1, "?quickfix bomb");
        file(&mut s, 2_000);
        let lines = vec![quickfix::SettingLine {
            section: "Bomb".into(),
            key: "BombExplodeDelay".into(),
            value: Some("150".into()),
            min: String::new(),
            max: String::new(),
            help: "How long".into(),
        }];
        assert_eq!(
            drained(&mut s),
            [SessionEvent::ArenaSettings {
                lines: lines.clone(),
                asked: true
            }]
        );
        // The next one wasn't asked for.
        file(&mut s, 3_000);
        assert_eq!(
            drained(&mut s),
            [SessionEvent::ArenaSettings {
                lines,
                asked: false
            }]
        );

        sent(&mut s);
        let change = [quickfix::Change::new("Bomb", "BombExplodeDelay", "120")];
        assert_eq!(s.send_setting_changes(&change, true), Ok(1));
        assert!(carries(&sent(&mut s), b"\x1dBomb:BombExplodeDelay:120\0\0"));
        refusal(&mut s, 4_000);
        let got = drained(&mut s);
        assert!(matches!(got[0], SessionEvent::Chat { .. }));
        assert_eq!(got[1..], [SessionEvent::SettingsRefused]);
        // Said again, or long after a send, it is only chat.
        refusal(&mut s, 4_500);
        assert_eq!(drained(&mut s).len(), 1);
        s.send_setting_changes(&change, false).unwrap();
        refusal(&mut s, 20_000);
        assert_eq!(drained(&mut s).len(), 1);
        // Bad changes send nothing.
        sent(&mut s);
        let bad = [quickfix::Change::new("Bo:mb", "K", "1")];
        assert!(s.send_setting_changes(&bad, true).is_err());
        assert!(sent(&mut s).is_empty());
    }

    // --- compress (spec page `compression`) ---

    fn zstd_caps() -> ext::Capabilities {
        ext::Capabilities {
            compress: vec![ext::compression::ZSTD],
            ..ext::Capabilities::default()
        }
    }

    /// About `n` bytes of invented, repetitive text.
    fn chatter(n: usize) -> String {
        let mut text = String::new();
        let mut i = 0;
        while text.len() < n {
            text.push_str(&format!(
                "Outpost {i:03}: cargo bay open, 3 ships waiting. "
            ));
            i += 1;
        }
        text.truncate(n);
        text
    }

    fn arena_chat(text: &str) -> Vec<u8> {
        let mut data = Vec::new();
        s2c::S2CChat(ChatBody {
            kind: chat_type::ARENA,
            sound: 0,
            pid: -1,
            text: text.as_bytes().to_vec(),
        })
        .encode(&mut data);
        data
    }

    /// `packet` as the zone would send it compressed.
    fn compressed_wire(packet: &[u8]) -> Vec<u8> {
        ext::compress::compress(ext::compress::Dir::S2C, packet)
            .expect("compressible")
            .encode(ext::Via::Sized)
            .unwrap()
    }

    /// A `COMPRESSED` frame around `body`, whatever it holds.
    fn compressed_frame(body: Vec<u8>) -> Vec<u8> {
        ext::Frame {
            long: body.len() > usize::from(u16::MAX),
            ..ext::Frame::control(ext::Message::Compressed(body))
        }
        .encode(ext::Via::Sized)
        .unwrap()
    }

    /// A `COMPRESSED` body holding `inner` (at most 255 bytes) in one raw
    /// zstd block: a way to send what no encoder would compress.
    fn raw_body(inner: &[u8]) -> Vec<u8> {
        let n = u8::try_from(inner.len()).unwrap();
        let mut body = vec![ext::compression::ZSTD];
        body.extend_from_slice(&u32::from(n).to_le_bytes());
        body.extend_from_slice(&ext::compress::ZSTD_MAGIC);
        // Single segment, one-byte content size.
        body.extend_from_slice(&[0x20, n]);
        let h = (u32::from(n) << 3) | 1; // raw block, last
        body.extend_from_slice(&h.to_le_bytes()[..3]);
        body.extend_from_slice(inner);
        body
    }

    /// With the grant, a `COMPRESSED` game packet is handled as the packet
    /// itself, and an inner extension frame as if it came by sized transfer,
    /// long flag and all.
    #[test]
    fn a_granted_session_handles_the_packet_inside() {
        let mut s = granted(zstd_caps());
        let text = chatter(1500);
        let chat = arena_chat(&text);
        let wire = compressed_wire(&chat);
        assert!(wire.len() < chat.len() / 2);
        s.handle_packet(0, &wire);
        assert!(matches!(
            drained(&mut s).as_slice(),
            [SessionEvent::Chat { text: t, .. }] if *t == text
        ));

        let payload = chatter(70_000).into_bytes();
        let data = ext::Frame {
            pack_idx: 0,
            long: true,
            message: ext::Message::Data(payload.clone()),
        }
        .encode(ext::Via::Sized)
        .unwrap();
        let wire2 = compressed_wire(&data);
        s.handle_packet(0, &wire2);
        assert_eq!(
            drained(&mut s),
            [SessionEvent::ExtData {
                pack_idx: 0,
                payload
            }]
        );

        let stats = s.compression();
        assert_eq!(stats.frames_in, 2);
        assert_eq!(stats.wire_in, (wire.len() + wire2.len()) as u64);
        assert_eq!(stats.raw_in, (chat.len() + data.len()) as u64);
        assert_eq!(stats.dropped, 0);
    }

    /// Without the grant, `COMPRESSED` is ignored: in a session whose zone
    /// granted other things, and in one with no handshake at all.
    #[test]
    fn without_the_grant_compressed_is_ignored() {
        let wire = compressed_wire(&arena_chat(&chatter(1500)));
        let mut others = granted(ext::Capabilities {
            commands: true,
            ..ext::Capabilities::default()
        });
        others.handle_packet(0, &wire);
        assert!(drained(&mut others).is_empty());
        assert_eq!(others.compression(), CompressionStats::default());

        let mut classic = Session::new(SessionConfig::default(), 0, 1);
        classic.handle_packet(0, &wire);
        assert!(drained(&mut classic).is_empty());
        assert_eq!(classic.compression(), CompressionStats::default());
    }

    /// Hostile and broken frames are dropped whole: nothing inside is
    /// handled, nothing panics, the session stays open, and a good frame
    /// after them still works.
    #[test]
    fn hostile_compressed_frames_are_dropped() {
        let mut s = granted(zstd_caps());
        let chat = arena_chat(&chatter(1500));
        let good = compressed_wire(&chat);
        let ext::Message::Compressed(good_body) =
            ext::Frame::decode(&good, ext::Via::Sized).unwrap().message
        else {
            panic!("not COMPRESSED")
        };

        // A bomb: raw_len 1100, then 200 RLE blocks of 1 KiB each (about
        // 200 KiB from a few hundred bytes). Refused once past raw_len.
        let mut bomb = vec![ext::compression::ZSTD];
        bomb.extend_from_slice(&1100u32.to_le_bytes());
        bomb.extend_from_slice(&ext::compress::ZSTD_MAGIC);
        bomb.extend_from_slice(&[0x00, 0x00]); // window descriptor: 1 KiB
        for i in 0..200 {
            let last = u32::from(i == 199);
            let h = (1024u32 << 3) | (1 << 1) | last;
            bomb.extend_from_slice(&h.to_le_bytes()[..3]);
            bomb.push(0x61);
        }
        let mut huge = good_body.clone();
        huge[1..5].copy_from_slice(&(ext::compress::MAX_RAW + 1).to_le_bytes());
        let mut zero = good_body.clone();
        zero[1..5].copy_from_slice(&0u32.to_le_bytes());
        let mut other_algorithm = good_body.clone();
        other_algorithm[0] = 0x02;
        let cut = good_body[..good_body.len() - 3].to_vec();
        let mut trailing = good_body.clone();
        trailing.push(0);
        let mut corrupt = good_body.clone();
        let mid = corrupt.len() / 2;
        corrupt[mid] ^= 0xff;
        let caps_ack = ext::Frame::control(ext::Message::CapsAck(ext::CapsAck {
            ext_protocol: 1,
            caps: zstd_caps(),
            packs: Vec::new(),
        }))
        .encode(ext::Via::DATAGRAM)
        .unwrap();
        let nested = compressed_frame(raw_body(&[0x61; 8]));
        let bodies = [
            bomb,
            huge,
            zero,
            other_algorithm,
            cut,
            trailing,
            corrupt,
            Vec::new(),
            vec![ext::compression::ZSTD, 1, 0],
            // Packets that are never compressed: the map file, a core
            // packet, a position, CAPS_ACK, and COMPRESSED itself.
            raw_body(&[0x2A, 0, 0, 0, 0]),
            raw_body(&[0x00, 0x03, 0, 0, 0, 0]),
            raw_body(&[0x28; 16]),
            raw_body(&caps_ack),
            raw_body(&nested),
        ];
        let dropped = bodies.len() as u64;
        for body in bodies {
            s.handle_packet(0, &compressed_frame(body));
            assert!(drained(&mut s).is_empty());
            assert_ne!(s.state(), State::Closed);
        }
        assert_eq!(s.compression().dropped, dropped);
        assert_eq!(s.compression().frames_in, 0);

        s.handle_packet(0, &good);
        assert!(matches!(
            drained(&mut s).as_slice(),
            [SessionEvent::Chat { .. }]
        ));
    }

    /// With the grant, a reliable packet of at least 1024 bytes goes as a
    /// `COMPRESSED` frame when that is shorter and fits a datagram; every
    /// other packet goes as it is.
    #[test]
    fn large_reliables_are_sent_compressed_with_the_grant() {
        let data = |n: usize| {
            ext::Frame {
                pack_idx: 0,
                long: false,
                message: ext::Message::Data(chatter(n).into_bytes()),
            }
            .encode(ext::Via::Sized)
            .unwrap()
        };
        let mut s = granted(zstd_caps());
        sent(&mut s);
        let big = data(2000);
        s.send_bytes(&big, true);
        let out = sent(&mut s);
        let [wire] = out.as_slice() else {
            panic!("one packet: {out:?}")
        };
        assert!(wire.len() < big.len() && wire.len() <= 480);
        let ext::Message::Compressed(body) = ext::Frame::decode(wire, ext::Via::DATAGRAM)
            .unwrap()
            .message
        else {
            panic!("not COMPRESSED")
        };
        assert_eq!(
            ext::compress::decompress(ext::compress::Dir::C2S, Some(ext::compression::ZSTD), &body)
                .unwrap(),
            Some(big.clone())
        );
        let stats = s.compression();
        assert_eq!(
            (stats.frames_out, stats.wire_out, stats.raw_out),
            (1, wire.len() as u64, big.len() as u64)
        );

        // Unreliable, or under 1024 bytes: as it is.
        s.send_bytes(&big, false);
        let small = data(900);
        assert!(small.len() < ext::compress::MIN_LEN);
        s.send_bytes(&small, true);
        assert_eq!(sent(&mut s), [big.clone(), small]);

        // Shorter compressed, but too large for a datagram: as it is.
        let mut x = 0x2545_f491u32;
        let mut noise: Vec<u8> = (0..3000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        noise.extend_from_slice(&[0; 3000]);
        let mixed = ext::Frame {
            pack_idx: 0,
            long: false,
            message: ext::Message::Data(noise),
        }
        .encode(ext::Via::Sized)
        .unwrap();
        assert!(ext::compress::compress(ext::compress::Dir::C2S, &mixed).is_some());
        s.send_bytes(&mixed, true);
        assert_eq!(sent(&mut s), [mixed]);
        assert_eq!(s.compression().frames_out, 1);

        // No grant: as it is.
        let mut others = granted(ext::Capabilities {
            commands: true,
            ..ext::Capabilities::default()
        });
        sent(&mut others);
        others.send_bytes(&big, true);
        assert_eq!(sent(&mut others), [big]);
        assert_eq!(others.compression(), CompressionStats::default());
    }

    /// A recording holds the packet a `COMPRESSED` frame carried, not the
    /// frame, so it plays back without the grant: here the zone also granted
    /// `personal_packs`, which a default playback session never offered, so
    /// the replayed `CAPS_ACK` does not validate there.
    #[test]
    fn a_recording_holds_the_packet_inside_compressed() {
        #[derive(Clone, Default)]
        struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Shared {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let caps = ext::Capabilities {
            personal_packs: vec![ext::personal_scope::ALL],
            ..zstd_caps()
        };
        let mut s = Session::new(
            SessionConfig {
                extensions: Some(caps.clone()),
                ..SessionConfig::default()
            },
            0,
            1,
        );
        let out = Shared::default();
        s.record_to(
            replay::Recorder::new(Box::new(out.clone()), 0, &[]).unwrap(),
            0,
        );
        s.offer_extensions();
        let ack = ext::Frame::control(ext::Message::CapsAck(ext::CapsAck {
            ext_protocol: 1,
            caps,
            packs: Vec::new(),
        }))
        .encode(ext::Via::DATAGRAM)
        .unwrap();
        s.handle_packet(0, &ack);
        let text = chatter(1500);
        let chat = arena_chat(&text);
        s.handle_packet(10, &compressed_wire(&chat));
        assert_eq!(s.compression().frames_in, 1);
        s.stop_recording();

        let bytes = out.0.lock().unwrap().clone();
        let mut player = replay::Player::from_bytes(&bytes).unwrap();
        let records = player.due(u32::MAX).to_vec();
        let mut p = Session::playback(SessionConfig::default(), 0);
        for r in &records {
            p.feed(u64::from(r.time_ms), r);
        }
        assert!(
            drained(&mut p)
                .iter()
                .any(|e| matches!(e, SessionEvent::Chat { text: t, .. } if *t == text))
        );

        let server: Vec<&[u8]> = records
            .iter()
            .filter(|r| r.kind == oss_formats::replay::RecordKind::ServerPacket)
            .map(|r| &r.data[..])
            .collect();
        assert_eq!(server, [&ack[..], &chat[..]]);
    }
}
