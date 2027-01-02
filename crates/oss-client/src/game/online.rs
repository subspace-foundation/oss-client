//! The network side of the client: a session to a zone, its socket and its cache of
//! maps, LVZ files and the zone's news; or a replay file played back through the
//! same session code.

use std::fmt;
use std::path::{Path, PathBuf};
use web_time::Instant;

#[cfg(target_arch = "wasm32")]
use crate::web::link::WebDriver as UdpDriver;
use oss_session::map::MapCache;
#[cfg(not(target_arch = "wasm32"))]
use oss_session::map::default_cache_dir;
use oss_session::replay::{Player as ReplayPlayer, Recorder};
use oss_session::security::{
    Identities, KnownServers, MechanismRegistry, SecurityMode, client_handshake, context,
    fingerprint,
};
#[cfg(not(target_arch = "wasm32"))]
use oss_session::udp::UdpDriver;
use oss_session::{Profile, RegistrationForm, Session, SessionConfig, SessionEvent, State};

/// The pack cache: one for every zone, in the per-user cache folder on the
/// desktop and in the page's storage in a browser.
pub(crate) fn pack_cache() -> oss_session::pack::PackCache {
    #[cfg(target_arch = "wasm32")]
    {
        oss_session::pack::PackCache::with_store(crate::web::storage::packs())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        oss_session::pack::PackCache::new(oss_session::pack::default_pack_dir())
    }
}

/// The map cache for `server`: its own folder on the desktop, its own area of
/// the page's storage in a browser.
fn map_cache(server: &str) -> MapCache {
    #[cfg(target_arch = "wasm32")]
    {
        MapCache::with_store(crate::web::storage::maps(server))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        MapCache::new(default_cache_dir(server))
    }
}

/// The mechanisms a connection can use and the client it presents itself as.
/// The default is this repository's own: the built-in mechanisms and
/// [`oss_session::VieClient`].
///
/// A build outside this repository **adds** to the built-ins rather than
/// replacing them: one line, `supplied.mechanisms.register(mechanism)?`, and the
/// mechanism is in the automatic order at its place by strength, is a word
/// `--security` and the settings file take, and is in the start-up line.
///
/// The client goes with the mechanisms: a zone picks which login form it expects
/// from the encryption rather than from the packet. The session checks the form
/// against the era the winning mechanism declares, and says so in the log when
/// they disagree. See [`oss_session::client`].
#[derive(Debug, Clone)]
pub struct Supplied {
    /// The mechanisms the client can speak:
    /// [`MechanismRegistry::builtin`] unless more are registered.
    pub mechanisms: MechanismRegistry,
    /// Which client the session presents itself as. `None` is
    /// [`oss_session::VieClient`], as [`SessionConfig`] defaults to.
    pub client: Option<Profile>,
}

impl Default for Supplied {
    fn default() -> Self {
        Self {
            mechanisms: MechanismRegistry::builtin(),
            client: None,
        }
    }
}

/// The zone's news, cached beside its maps under Continuum's name for it.
const NEWS_FILE: &str = "news.txt";

/// How many redirects in a row are followed before the client stops and says
/// so. A zone that sends players on does it once; two zones pointing at each
/// other would otherwise bounce the player between them for ever. The count
/// starts again once an arena is entered.
const MAX_REDIRECTS: u8 = 4;

/// What it took to reach the zone, kept so a redirect can reach the next one
/// the same way: the same name, password, security and supplied client.
struct Reach {
    opts: ServerOptions,
    resolution: (u16, u16),
    supplied: Supplied,
}

/// Where packets come from.
enum Source {
    Live(UdpDriver),
    Replay {
        player: Box<ReplayPlayer>,
        start: Instant,
        /// Said "end of replay" already.
        ended: bool,
    },
    /// No socket and no recording: a test drives the session by hand.
    #[cfg(test)]
    Detached,
}

/// How to reach a zone and who to be.
///
/// `Debug` is written out rather than derived so the password cannot be printed.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerOptions {
    pub server: String,
    pub name: String,
    pub password: String,
    pub arena: Option<String>,
    /// 0..=7, or 8 for spectator.
    pub ship: u8,
    /// Team to join after entering, if not the server's choice.
    pub freq: Option<i16>,
    /// Spectate and follow this player (name) once they're in a ship.
    pub follow: Option<String>,
    /// Attach to this player (name) as a turret once you're both in ships.
    pub attach: Option<String>,
    /// Record the visit to this replay file.
    pub record: Option<PathBuf>,
    /// Encryption: the automatic order, or one mechanism by name, from
    /// [`Supplied::mechanisms`].
    pub security: SecurityMode,
    /// Where OpenSec server keys are remembered (trust on first use).
    pub known_servers: Option<PathBuf>,
    /// Your OpenSec identity keys, one per zone; `None` offers no identity.
    pub identities: Option<PathBuf>,
    /// Where to keep a machine id on a computer with no volume serial to send
    /// ([`oss_session::machine::machine_id`]); `None` makes one per run there.
    pub machine_id_file: Option<PathBuf>,
    /// Say yes, without asking, when the zone offers to create a name it does
    /// not know ([`SessionConfig::new_user`]). The graphical client asks the
    /// player instead; this is for scripted runs.
    pub new_user: bool,
    /// Send no extension `CAPS` after login and stay a classic client
    /// ([`SessionConfig::extensions`]): `--no-extensions`, for comparing a
    /// zone's original protocol with its extensions.
    pub no_extensions: bool,
}

/// Everything but the password, which prints as `<redacted>`. Redacted at the
/// field rather than on the type: the rest is what anyone debugging a connection
/// came for.
impl fmt::Debug for ServerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerOptions")
            .field("server", &self.server)
            .field("name", &self.name)
            .field("password", &oss_proto::wire::Redacted)
            .field("arena", &self.arena)
            .field("ship", &self.ship)
            .field("freq", &self.freq)
            .field("follow", &self.follow)
            .field("attach", &self.attach)
            .field("record", &self.record)
            .field("security", &self.security)
            .field("known_servers", &self.known_servers)
            .field("identities", &self.identities)
            .field("machine_id_file", &self.machine_id_file)
            .field("new_user", &self.new_user)
            .field("no_extensions", &self.no_extensions)
            .finish()
    }
}

/// The extension events a zone sends during login, kept until the game
/// screen exists to act on them.
///
/// A zone grants extensions and sends its packs straight after login, while
/// the connecting screen drives [`Online::pump`] and drops what it returns
/// (it has no pack host and no game). Dropped, a zone's pack downloaded and
/// was cached but never started: its key was never bound and its data went
/// nowhere. The first arena's pack settings, which the zone sends right after
/// the arena response, were lost the same way, so a layout an arena's owner
/// picked never reached its HUD (oss-client#374). So until
/// [`Online::game_started`] these are held, in arrival order, and handed over
/// first once the game is pumping. The server's map object toggles and
/// changes are held the same way, so the first arena's objects get the
/// server's state, and so are its pack cues, after the packs they play from
/// (a music loop for an encounter already under way as the player enters).
/// (A live swap of a level file needs no holding: the game screen starts by
/// wearing the session's level files as they stand.)
#[derive(Debug, Default)]
struct HeldForGame {
    started: bool,
    events: Vec<SessionEvent>,
}

impl HeldForGame {
    /// `Some(ev)` to pass on now, or `None` when it is kept for the game.
    fn offer(&mut self, ev: SessionEvent) -> Option<SessionEvent> {
        let for_the_game = matches!(
            ev,
            SessionEvent::ExtGranted { .. }
                | SessionEvent::PacksAdded { .. }
                | SessionEvent::PackReady { .. }
                | SessionEvent::PackFailed { .. }
                | SessionEvent::PackSettings { .. }
                | SessionEvent::PackConfigured { .. }
                | SessionEvent::Commands
                | SessionEvent::ExtData { .. }
                | SessionEvent::Cue { .. }
                | SessionEvent::TileLayer(_)
                | SessionEvent::ShipVisual(_)
                | SessionEvent::ObjectsToggled(_)
                | SessionEvent::ObjectsChanged(_)
        );
        if for_the_game && !self.started {
            self.events.push(ev);
            None
        } else {
            Some(ev)
        }
    }

    /// What was held, once the game has started; nothing before.
    fn release(&mut self) -> Vec<SessionEvent> {
        if self.started {
            std::mem::take(&mut self.events)
        } else {
            Vec::new()
        }
    }
}

/// How far the way into the arena has got, for a loading screen to show.
///
/// The browser build tells the page ([`crate::web::loading_stage`]); a native
/// build keeps it without sending it anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Opening the connection to the zone.
    Connect,
    /// Connected; the login is on its way.
    SignIn,
    /// Logged in; entering the arena.
    Enter,
    /// The arena's map (and LVZ files) are being fetched or loaded.
    Download,
    /// Playing a recording back.
    Replay,
}

impl Stage {
    /// The name the page is given.
    pub fn key(self) -> &'static str {
        match self {
            Stage::Connect => "connect",
            Stage::SignIn => "signin",
            Stage::Enter => "enter",
            Stage::Download => "download",
            Stage::Replay => "replay",
        }
    }

    /// The stage once `ev` has arrived: connected is signing in, logged in is
    /// entering the arena, and a map wanted is the downloads. A recording stays
    /// a recording, and other events leave the stage as it is.
    pub fn after(self, ev: &SessionEvent) -> Stage {
        match (self, ev) {
            (Stage::Replay, _) => Stage::Replay,
            (_, SessionEvent::Connected) => Stage::SignIn,
            (_, SessionEvent::LoggedIn) => Stage::Enter,
            (_, SessionEvent::MapNeeded { .. }) => Stage::Download,
            (stage, _) => stage,
        }
    }
}

pub struct Online {
    /// How far the way in has got ([`Stage`]).
    pub stage: Stage,
    pub session: Session,
    source: Source,
    cache: MapCache,
    /// The arena's map once loaded: (name, `.lvl` bytes).
    pub map: Option<(String, Vec<u8>)>,
    /// Latest seeds from the server: (green, door, server tick they date from).
    pub seeds: Option<(u32, u32, u32)>,
    /// Human-readable progress while connecting.
    pub status: String,
    /// Set when the session failed or closed.
    pub error: Option<String>,
    /// The zone does not know the name and offers to create it: the name, and
    /// anything the zone said with the offer. The connection is still open,
    /// waiting for [`Online::create_account`] or a disconnect. Held here rather
    /// than in [`Online::error`], which would take the player back to the
    /// login form and the connection with it.
    pub new_account: Option<(String, Option<String>)>,
    /// The zone let us in and asks for its registration form. The arena waits
    /// for [`Online::send_registration`] or a disconnect.
    pub registration: bool,
    /// Team requested on the command line.
    pub freq: Option<i16>,
    /// Player to follow (`--follow`), until found.
    pub follow: Option<String>,
    /// Player to attach to (`--attach`), until done.
    pub attach: Option<String>,
    /// LVZ files received and not yet loaded by the game: (name, bytes).
    pub files: Vec<(String, Vec<u8>)>,
    /// This arena's downloads, counted in bytes, for the progress line and bar.
    downloads: Downloads,
    /// How far through this arena's downloads we are, 0 to 1, while there are
    /// any: the connecting screen draws it as a bar.
    pub progress: Option<f32>,
    /// Chat that arrived before there was a game screen to show it in.
    ///
    /// While the client is still connecting, `pump()` is driven by the connecting
    /// screen, which has nowhere to put chat and drops what `pump()` returns. The
    /// zone has already said things by then -- a login that answers
    /// `NO_SCORES` reports it there -- so those lines are kept here and the game
    /// takes them with [`Online::take_early_chat`] when it starts.
    early_chat: Vec<SessionEvent>,
    /// The zone's last arena or server line on this connection since the
    /// arena was last ready to play: what it said while the player was being
    /// let in, cleared once they are. Not carried over a redirect, which is
    /// another zone. `closed_error` shows it when the zone hangs up.
    zone_said: Option<String>,
    /// The extension events (grant, packs, pack data) that arrive while the
    /// connecting screen is up, kept for the game screen: see [`HeldForGame`].
    held: HeldForGame,
    /// OpenSec keys on record, and whether this server's was already known.
    known: KnownServers,
    pinned: bool,
    server: String,
    /// How this zone was reached; `None` when playing a recording back.
    reach: Option<Reach>,
    /// Redirects followed since an arena was last entered.
    redirects: u8,
}

impl Online {
    /// The zone's address and how the session to it is encrypted.
    ///
    /// The cipher is settled at connect and said once, in a connecting status
    /// that login then replaces. A session that offered OpenSec and got no
    /// answer inside its window falls back to VIE -- no encryption worth the
    /// name, and no server key pinned -- so the one thing a player needs to be
    /// able to ask after the fact is this.
    pub fn connection(&self) -> (&str, &'static str) {
        (&self.server, self.session.cipher_name().unwrap_or("none"))
    }

    /// Opens a session to the zone.
    ///
    /// `supplied` holds the mechanisms and the client; [`Supplied::default`] is
    /// this repository's own, which is what the binary here passes. See
    /// [`crate::Options::supplied`].
    pub fn connect(
        opts: &ServerOptions,
        resolution: (u16, u16),
        supplied: &Supplied,
    ) -> Result<Self, String> {
        Self::open(opts, resolution, supplied, 0)
    }

    /// [`Online::connect`], with the login id a redirect handed over (0 for none).
    fn open(
        opts: &ServerOptions,
        resolution: (u16, u16),
        supplied: &Supplied,
        redirect_id: u32,
    ) -> Result<Self, String> {
        #[cfg(not(target_arch = "wasm32"))]
        let driver =
            UdpDriver::connect(&opts.server).map_err(|e| format!("{}: {e}", opts.server))?;
        #[cfg(target_arch = "wasm32")]
        let driver =
            crate::web::open_driver(&opts.server).map_err(|e| format!("{}: {e}", opts.server))?;
        let cfg = SessionConfig {
            name: opts.name.clone(),
            password: opts.password.clone(),
            arena: opts.arena.clone(),
            ship: opts.ship,
            resolution,
            machine_id: oss_session::machine::machine_id(opts.machine_id_file.as_deref()),
            want_lvz: true,
            new_user: opts.new_user,
            extensions: if opts.no_extensions {
                None
            } else {
                transport_offer(SessionConfig::default().extensions)
            },
            client: supplied
                .client
                .clone()
                .unwrap_or_else(|| SessionConfig::default().client),
            redirect_id,
            ..Default::default()
        };
        let seed = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
            .unwrap_or(1);
        let now = driver.now_ms();
        let known = opts
            .known_servers
            .as_deref()
            .map(KnownServers::load)
            .unwrap_or_default();
        // Unreadable, its keys are unknown, and a server whose key changed
        // would look like one met for the first time.
        if let Some(why) = known.unreadable() {
            return Err(format!(
                "The file of known server keys could not be read ({why}). Without it a \
                 changed server key would go unnoticed, so the client did not connect. \
                 Fix or remove the file and try again."
            ));
        }
        let pin = known.get(&opts.server);
        let identity = opts.identities.as_deref().and_then(|path| {
            match Identities::load(path).for_server(&opts.server) {
                Ok(id) => {
                    log::info!(
                        "offering OpenSec identity {} to {}",
                        fingerprint(&id.public()),
                        opts.server
                    );
                    Some(id)
                }
                Err(e) => {
                    log::warn!("couldn't save an identity key, offering none: {e}");
                    None
                }
            }
        });
        // A key on record is OpenSec's, so `auto` then uses OpenSec alone; a
        // mechanism asked for by name wins over it.
        let negotiation = client_handshake(
            &supplied.mechanisms,
            &opts.security,
            &context(seed, pin, identity),
        )
        .map_err(|e| format!("--security {}: {e}", opts.security))?;
        let mut session = Session::with_negotiation(cfg, now, negotiation);
        if let Some(path) = &opts.record {
            let started = web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs())
                .to_string();
            let meta = [
                ("zone", opts.server.as_str()),
                ("player", opts.name.as_str()),
                ("arena", opts.arena.as_deref().unwrap_or("")),
                ("client", concat!("oss-client ", env!("CARGO_PKG_VERSION"))),
                ("started", started.as_str()),
            ];
            let rec = Recorder::create(path, now, &meta)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            session.record_to(rec, now);
            log::info!("recording to {}", path.display());
        }
        // One pack cache for every zone, beside the maps: two zones serving
        // the same archive share one copy.
        session.set_pack_cache(Some(pack_cache()));
        // This zone's command list from the last visit, shown until the
        // zone's own arrives.
        session.set_command_cache(Some(oss_session::commands::CommandCache::new(
            oss_session::commands::default_cache_path(&opts.server),
        )));
        Ok(Self {
            session,
            source: Source::Live(driver),
            cache: map_cache(&opts.server),
            map: None,
            seeds: None,
            status: format!("Connecting to {}...", opts.server),
            error: None,
            new_account: None,
            registration: false,
            freq: opts.freq,
            follow: opts.follow.clone(),
            attach: opts.attach.clone(),
            files: Vec::new(),
            early_chat: Vec::new(),
            zone_said: None,
            held: HeldForGame::default(),
            downloads: Downloads::default(),
            progress: None,
            known,
            pinned: pin.is_some(),
            server: opts.server.clone(),
            reach: Some(Reach {
                opts: opts.clone(),
                resolution,
                supplied: supplied.clone(),
            }),
            redirects: 0,
            stage: Stage::Connect,
        })
    }

    /// Plays a replay file back: the session is fed from the recording, and the game
    /// spectates, following the player who recorded it.
    pub fn open_replay(path: &Path) -> Result<Self, String> {
        let player = ReplayPlayer::open(path)?;
        let recorder = player.replay.meta_value("player").map(str::to_string);
        let session = Session::playback(SessionConfig::default(), 0);
        let secs = player.duration_ms() / 1000;
        Ok(Self {
            session,
            source: Source::Replay {
                player: Box::new(player),
                start: Instant::now(),
                ended: false,
            },
            cache: MapCache::new(std::env::temp_dir()),
            map: None,
            seeds: None,
            status: format!(
                "Playing {} ({}:{:02})...",
                path.display(),
                secs / 60,
                secs % 60
            ),
            error: None,
            new_account: None,
            registration: false,
            freq: None,
            follow: recorder,
            attach: None,
            files: Vec::new(),
            early_chat: Vec::new(),
            zone_said: None,
            held: HeldForGame::default(),
            downloads: Downloads::default(),
            progress: None,
            known: KnownServers::default(),
            pinned: false,
            server: String::new(),
            reach: None,
            redirects: 0,
            stage: Stage::Replay,
        })
    }

    pub fn is_replay(&self) -> bool {
        matches!(self.source, Source::Replay { .. })
    }

    /// Playing back and every record has been shown (true once).
    pub fn replay_just_ended(&mut self) -> bool {
        match &mut self.source {
            Source::Replay { player, ended, .. } if player.finished() && !*ended => {
                *ended = true;
                true
            }
            _ => false,
        }
    }

    /// `session` with no socket behind it, for a test to read what it sends
    /// ([`Session::poll_transmit`]) and feed it answers.
    #[cfg(test)]
    pub(crate) fn detached(session: Session) -> Self {
        Self {
            session,
            source: Source::Detached,
            cache: MapCache::new(std::env::temp_dir()),
            map: None,
            seeds: None,
            status: String::new(),
            error: None,
            new_account: None,
            registration: false,
            freq: None,
            follow: None,
            attach: None,
            files: Vec::new(),
            early_chat: Vec::new(),
            zone_said: None,
            held: HeldForGame::default(),
            downloads: Downloads::default(),
            progress: None,
            known: KnownServers::default(),
            pinned: false,
            server: String::new(),
            reach: None,
            redirects: 0,
            stage: Stage::Connect,
        }
    }

    /// A test's zone address for a [`Self::detached`] session, as a
    /// connection (or a redirect) would set it.
    #[cfg(all(test, feature = "scripts"))]
    pub(crate) fn set_server(&mut self, server: &str) {
        self.server = server.to_string();
    }

    pub fn now_ms(&self) -> u64 {
        match &self.source {
            Source::Live(d) => d.now_ms(),
            Source::Replay { start, .. } => start.elapsed().as_millis() as u64,
            #[cfg(test)]
            Source::Detached => 0,
        }
    }

    /// A file for the session: from the replay when playing back, else the cache.
    fn stored_file(&self, name: &str) -> Option<Vec<u8>> {
        match &self.source {
            Source::Replay { player, .. } => player.file(name).map(<[u8]>::to_vec),
            Source::Live(_) => self.cache.load(name),
            #[cfg(test)]
            Source::Detached => None,
        }
    }

    /// Sends and receives, handles the map and connection progress itself and
    /// returns the remaining events for the game.
    pub fn pump(&mut self) -> Vec<SessionEvent> {
        let now = self.now_ms();
        match &mut self.source {
            Source::Live(driver) => {
                if let Err(e) = driver.pump(&mut self.session) {
                    self.error = Some(format!("network error: {e}"));
                    self.session.disconnect();
                }
            }
            Source::Replay { player, .. } => {
                let t = now.min(u32::MAX as u64) as u32;
                let due: Vec<_> = player.due(t).to_vec();
                for r in &due {
                    self.session.feed(now, r);
                }
            }
            #[cfg(test)]
            Source::Detached => {}
        }
        if self.ready() {
            self.zone_said = None;
        }
        let mut out = self.held.release();
        let mut redirect = None;
        while let Some(ev) = self.session.poll_event() {
            let Some(ev) = self.held.offer(ev) else {
                continue;
            };
            self.stage = self.stage.after(&ev);
            match &ev {
                // The zone has sent the player on, and the session has hung up
                // on it: whatever else it reported goes with it. Followed once
                // this loop is done, since following it replaces the session.
                SessionEvent::Redirected {
                    server,
                    arena,
                    login_id,
                } if self.reach.is_some() => {
                    redirect = Some((server.clone(), arena.clone(), *login_id));
                    break;
                }
                SessionEvent::Redirected { server, .. } => {
                    self.status = format!("The zone sent the player on to {server}.");
                }
                SessionEvent::Playing => self.redirects = 0,
                SessionEvent::Connected => {
                    let cipher = self.session.cipher_name().unwrap_or("?");
                    self.status = format!("Logging in ({cipher})...");
                    log::info!("connected to {} with {cipher}", self.server);
                    // Trust on first use: remember an OpenSec server's key.
                    if let (false, Some(key)) = (self.pinned, self.session.server_key()) {
                        match self.known.remember(&self.server, key) {
                            Ok(()) => log::info!("remembered {}'s OpenSec key", self.server),
                            Err(e) => log::warn!("couldn't save the server key: {e}"),
                        }
                    }
                }
                SessionEvent::LoggedIn => {
                    // Logged, because its absence is a diagnostic hole: without it a
                    // log cannot distinguish "the zone refused us" from "it took us
                    // and dropped us later".
                    log::info!("logged in to {}", self.server);
                    self.status = "Entering arena...".into();
                    // Continuum takes the zone's news on login, and only when its
                    // checksum differs from the copy it kept.
                    let cached = self.stored_file(NEWS_FILE);
                    self.session.request_news_if_new(cached.as_deref());
                }
                SessionEvent::NewUserRequired { name, zone_text } => {
                    log::info!(
                        "{} does not know {name:?} and offers to create it",
                        self.server
                    );
                    self.status = format!("No account named '{name}' on this zone.");
                    self.new_account = Some((name.clone(), zone_text.clone()));
                }
                SessionEvent::RegistrationWanted => {
                    log::info!("{} asks for the registration form", self.server);
                    self.status = "The zone asks you to register.".into();
                    self.registration = true;
                }
                SessionEvent::LoginFailed {
                    code,
                    message,
                    zone_text,
                } => {
                    log::info!("login refused, code {code:#04x}: {message}");
                    // The zone's own words, when it sent some, are what to read:
                    // they say why and for how long, which a code cannot. Ours
                    // would only talk over them -- "busy" beside "try again in a
                    // few hours" -- so they are shown alone.
                    self.error = Some(match zone_text {
                        Some(text) => format!("The zone refused the login: {text}"),
                        None => message.to_string(),
                    });
                }
                SessionEvent::MapNeeded { name, .. } => {
                    // The arena's content starts here, so the count starts here too.
                    self.downloads = Downloads::default();
                    self.progress = None;
                    if self
                        .stored_file(name)
                        .is_some_and(|d| self.session.use_cached_map(&d))
                    {
                        log::info!("map {name} from cache");
                    } else {
                        // The map's size is learnt from its first progress report.
                        self.downloads.expect(name, 0);
                        self.status = format!("Downloading {name}...");
                        self.session.download_map();
                    }
                }
                SessionEvent::TransferProgress {
                    name,
                    received,
                    total,
                } if *total > 0 => {
                    self.downloads.sized(name, *total);
                    self.status = self.downloads.line(name, *received);
                    self.progress = Some(self.downloads.fraction(*received));
                }
                SessionEvent::MapReady {
                    name,
                    data,
                    downloaded,
                } => {
                    if *downloaded {
                        self.downloads.finished(name, data.len());
                        if !self.is_replay()
                            && let Err(e) = self.cache.store(name, data)
                        {
                            log::warn!("couldn't cache map {name}: {e}");
                        }
                    }
                    self.map = Some((name.clone(), data.clone()));
                }
                // The session has hung up already; the `Closed` that follows
                // keeps this sentence rather than its own.
                SessionEvent::MapRejected { name, reason } => {
                    log::error!("map {name} {reason}; left the zone");
                    self.error = Some(format!(
                        "The zone's map {name} {reason}, so the client left rather than \
                         play on a map the zone would not accept. Try again; if it keeps \
                         happening, please report it."
                    ));
                }
                // As for the map: the `Closed` that follows keeps this sentence.
                SessionEvent::Refused { reason } => {
                    log::error!("{reason}; left the zone");
                    self.error = Some(format!(
                        "{reason}, so the client left rather than answer the zone's                          checks with it. Please report it."
                    ));
                }
                SessionEvent::Seeds {
                    green_seed,
                    door_seed,
                    timestamp,
                } => self.seeds = Some((*green_seed, *door_seed, *timestamp)),
                SessionEvent::FilesListed(files) => {
                    for f in files {
                        let cached = self.stored_file(&f.name);
                        if cached.is_some_and(|d| self.session.use_cached_file(&f.name, &d)) {
                            log::info!("{} from cache", f.name);
                        } else {
                            self.downloads.expect(&f.name, f.size as usize);
                            self.session.download_file(&f.name);
                        }
                    }
                }
                SessionEvent::FileReady {
                    name,
                    data,
                    downloaded,
                } => {
                    if *downloaded {
                        self.downloads.finished(name, data.len());
                        if !self.is_replay()
                            && let Err(e) = self.cache.store(name, data)
                        {
                            log::warn!("couldn't cache {name}: {e}");
                        }
                    }
                    self.files.push((name.clone(), data.clone()));
                }
                // Left out, so the arena is shown without it; counted as done so
                // the progress line still reaches the end.
                SessionEvent::FileRejected { name, reason } => {
                    log::warn!("{name} arrived damaged twice ({reason}); shown without it");
                    self.downloads.finished(name, 0);
                }
                SessionEvent::News(text) => {
                    if !self.is_replay()
                        && let Err(e) = self.cache.store(NEWS_FILE, text.as_bytes())
                    {
                        log::warn!("couldn't cache the zone news: {e}");
                    }
                }
                SessionEvent::Closed(reason) => self.on_closed(*reason),
                // Keep chat that arrives before the game screen exists; see
                // `early_chat`. `ready()` needs the arena, its settings and its
                // files, so anything the zone says during login would otherwise
                // be dropped by the connecting screen.
                SessionEvent::Chat { .. } if !self.ready() => self.hold_chat(&ev),
                _ => {}
            }
            out.push(ev);
        }
        if let Some((server, arena, login_id)) = redirect {
            self.follow_redirect(server, arena, login_id);
            return out;
        }
        if let Source::Live(d) = &mut self.source {
            let _ = d.send_pending(&mut self.session);
        }
        out
    }

    /// Connects to the zone a redirect named, as the player who reached this one,
    /// and replaces this connection with it. Continuum does the same: a zone
    /// that sends players on is left, and the one it names is joined with the
    /// same name and password, into the arena the redirect asked for.
    ///
    /// The new zone gets its own address's map cache, OpenSec key and identity,
    /// exactly as if it had been picked from the zone list. A recording carries
    /// on in a second file beside the first (`visit.ossr`, then
    /// `visit-redirect1.ossr`), since the new connection keeps its own clock.
    fn follow_redirect(&mut self, server: String, arena: Option<String>, login_id: u32) {
        let Some(reach) = self.reach.as_ref() else {
            return;
        };
        if self.redirects >= MAX_REDIRECTS {
            log::warn!(
                "{} redirects to {server}: {} redirects in a row, not following",
                self.server,
                self.redirects + 1
            );
            self.error = Some(format!(
                "The zone kept sending the connection on to another zone \
                 ({} times in a row), so the client stopped following.",
                self.redirects + 1
            ));
            return;
        }
        let count = self.redirects + 1;
        let mut opts = reach.opts.clone();
        opts.server = server.clone();
        opts.arena = arena;
        opts.record = opts.record.as_deref().map(|p| redirect_recording(p, count));
        log::info!("following the redirect from {} to {server}", self.server);
        let (resolution, supplied) = (reach.resolution, reach.supplied.clone());
        match Online::open(&opts, resolution, &supplied, login_id) {
            Ok(mut next) => {
                next.redirects = count;
                next.early_chat = std::mem::take(&mut self.early_chat);
                // A redirect from inside the game keeps the same game screen,
                // which will not say it started again.
                next.held.started = self.held.started;
                next.status = format!("The zone sent you on to {server}. Connecting...");
                *self = next;
            }
            Err(e) => {
                log::warn!("couldn't follow the redirect to {server}: {e}");
                self.error = Some(format!(
                    "The zone sent you on to {server}, which couldn't be reached: {e}"
                ));
            }
        }
    }

    /// Keeps a chat line that arrived before the arena is ready (see
    /// `early_chat`), until the game screen has started, and notes the zone's
    /// own lines in `zone_said`. Once the game runs, it shows every line
    /// `pump()` returns, so a line during an in-game arena change or redirect
    /// is not kept twice.
    fn hold_chat(&mut self, ev: &SessionEvent) {
        use oss_proto::common::chat_type;
        if let SessionEvent::Chat { kind, text, .. } = ev
            && matches!(*kind, chat_type::ARENA | chat_type::SERVER_ERROR)
            && let Some(line) = error_line(text)
        {
            self.zone_said = Some(line);
        }
        if !self.held.started {
            self.early_chat.push(ev.clone());
        }
    }

    /// The connection has ended: logs why and sets the error the player is
    /// shown, unless an earlier one (a refused login, say) already says why.
    fn on_closed(&mut self, reason: oss_session::Reason) {
        // Logged before anything else is decided. A disconnect used to
        // reach only the login screen, so the log simply stopped
        // mid-session with no reason in it -- which looks complete, and
        // is worse than no log at all. Diagnosing one meant
        // screenshotting the window: no use to anyone reading the log
        // afterwards, and impossible headless.
        log::warn!("disconnected from {}: {reason:?}", self.server);
        if self.error.is_some() {
            return;
        }
        let handshake = matches!(reason, oss_session::Reason::HandshakeFailed(_));
        self.error = Some(if handshake && self.pinned {
            format!(
                "{} didn't prove the OpenSec key on record. If the zone really \
                 changed its key, remove its line from known_servers.txt.",
                self.server
            )
        } else if let oss_session::Reason::HandshakeFailed(why) = reason {
            // The handshake's own sentence, rather than the
            // debug form of the reason wrapped around it. A
            // connection setup can now fail for a reason the
            // player can act on -- a zone that will not encrypt
            // needs `--security none` to reach, deliberately --
            // and that reading should not need the source.
            format!("Couldn't connect to {}: {why}.", self.server)
        } else {
            self.closed_error(reason)
        });
    }

    /// What the player is told when the connection ends for `reason`, other
    /// than a failed handshake. When the zone hangs up while letting the
    /// player in, what it said last (`zone_said`) is likely why: a
    /// zone with no arena to let them into says so and then disconnects them,
    /// as the protocol has no message that refuses arena entry (pack-format
    /// 0.8.0). That line would otherwise be held back unseen, so it is shown,
    /// as the zone's last message rather than as a certain reason.
    fn closed_error(&self, reason: oss_session::Reason) -> String {
        match &self.zone_said {
            Some(line) if reason == oss_session::Reason::Remote && !self.ready() => {
                format!("The zone closed the connection. Its last message: \"{line}\"")
            }
            _ => format!("Disconnected ({reason:?})"),
        }
    }

    /// Whether the arena is ready to play (entered, settings and map loaded).
    /// The arena is entered and every file is in. Downloads must finish before you
    /// take a ship: ASSS-style servers put anyone who requests a file into spectator
    /// mode (Continuum downloads everything before it plays).
    pub fn ready(&self) -> bool {
        self.session.state() == State::Playing
            && self.map.is_some()
            && self.session.settings().is_some()
            && !self.session.downloads_pending()
    }

    /// The arena asked for, or `None` for whichever public one the zone picks.
    pub fn arena_name(&self) -> Option<&str> {
        let arena = self.reach.as_ref()?.opts.arena.as_deref()?.trim();
        (!arena.is_empty()).then_some(arena)
    }

    /// Chat the zone sent before the game screen existed, in arrival order, taken
    /// once. The game shows these as its first lines so nothing the zone said
    /// during login is lost.
    pub fn take_early_chat(&mut self) -> Vec<SessionEvent> {
        std::mem::take(&mut self.early_chat)
    }

    /// The game screen has started and pumps from now on: the extension events
    /// held while connecting come out of the next [`Online::pump`], ahead of
    /// anything newer, and nothing more is held.
    pub fn game_started(&mut self) {
        self.held.started = true;
    }

    /// The yes to the zone's offer to create the name ([`Online::new_account`]):
    /// the same login again, on the same connection, asking for the account.
    pub fn create_account(&mut self) {
        if self.new_account.take().is_some() && self.session.create_account() {
            self.status = "Creating the account...".into();
            self.flush();
        }
    }

    /// Sends the zone's registration form ([`Online::registration`]) and goes on
    /// into the arena.
    pub fn send_registration(&mut self, form: &RegistrationForm) {
        if !std::mem::take(&mut self.registration) {
            return;
        }
        // The form answers the zone's question, so the way in moves on to the
        // arena. (`registration` is set only once the session has asked.)
        self.stage = Stage::Enter;
        if self.session.send_registration(form) {
            log::info!("sent the registration form to {}", self.server);
            self.status = "Entering arena...".into();
            self.flush();
        }
    }

    /// Tells the zone we are leaving, and puts it on the wire before we go.
    ///
    /// Nothing sends this on drop, so without it every quit reached the server as a
    /// timeout: it keeps the slot and waits the connection out. That is rude on our
    /// own zone and worse on someone else's.
    pub fn disconnect(&mut self) {
        self.session.disconnect();
        self.flush();
    }

    pub fn flush(&mut self) {
        let now = self.now_ms();
        self.session.flush(now);
        if let Source::Live(d) = &mut self.source {
            let _ = d.send_pending(&mut self.session);
        }
    }
}

/// One arena's downloads, counted in bytes.
///
/// The figure used to be counted in files: a zone sends its map and up to a
/// dozen LVZ files, and each was one share of the bar however big it was. An
/// 800 KB map and a 2 KB file were each "one of thirteen", so the bar sat still
/// through the map, which is most of the wait, and then leapt through the small
/// files. Counted in bytes, it moves at the speed the data does.
///
/// The sizes are the zone's own: it lists each LVZ file's size with the arena,
/// and the map's comes with its first progress report -- the map always
/// downloads first, so every size is known before the bar has moved.
#[derive(Debug, Default)]
struct Downloads {
    /// Every file being downloaded for this arena, and its size (0 until known).
    sizes: Vec<(String, usize)>,
    /// How many have finished, and the bytes they came to.
    done: usize,
    done_bytes: usize,
}

impl Downloads {
    /// A file about to be downloaded, `size` bytes (0 if not known yet).
    fn expect(&mut self, name: &str, size: usize) {
        self.sizes.push((name.to_string(), size));
    }

    /// A transfer said how big it is. A file the zone sent without listing it
    /// is added, so the total still covers it.
    fn sized(&mut self, name: &str, total: usize) {
        match self.sizes.iter_mut().find(|(n, _)| n == name) {
            Some((_, size)) if *size == 0 => *size = total,
            Some(_) => {}
            None => self.sizes.push((name.to_string(), total)),
        }
    }

    /// A file finished; `len` is what arrived, used where no size was known.
    fn finished(&mut self, name: &str, len: usize) {
        let size = self
            .sizes
            .iter()
            .find(|(n, _)| n == name)
            .map_or(len, |&(_, s)| if s > 0 { s } else { len });
        self.done += 1;
        self.done_bytes += size;
    }

    fn total(&self) -> usize {
        self.sizes.iter().map(|(_, s)| s).sum()
    }

    /// How far through the whole set, 0 to 1, with `received` bytes of the
    /// current file in. It rises with the data and never falls back.
    fn fraction(&self, received: usize) -> f32 {
        match self.total() {
            0 => 0.0,
            total => ((self.done_bytes + received) as f32 / total as f32).min(1.0),
        }
    }

    /// The line under the bar: which file, where it sits in the set, how much
    /// of the whole has arrived, and the same as a percentage.
    fn line(&self, name: &str, received: usize) -> String {
        let percent = (self.fraction(received) * 100.0).floor() as usize;
        let n = self.sizes.len();
        if n <= 1 {
            return format!("Downloading {name}... {percent}%");
        }
        format!(
            "Downloading {name} ({} of {n})... {} of {}, {percent}%",
            (self.done + 1).min(n),
            size_text((self.done_bytes + received).min(self.total())),
            size_text(self.total()),
        )
    }
}

/// A size as a player reads one: kilobytes below a megabyte, megabytes to one
/// place above.
/// Where a recording carries on after the `n`th redirect: beside the first,
/// with `-redirect<n>` added to its name (`visit.ossr` → `visit-redirect1.ossr`).
fn redirect_recording(path: &Path, n: u8) -> PathBuf {
    let stem = path
        .file_stem()
        .map_or_else(|| "recording".into(), |s| s.to_string_lossy().into_owned());
    let name = match path.extension() {
        Some(ext) => format!("{stem}-redirect{n}.{}", ext.to_string_lossy()),
        None => format!("{stem}-redirect{n}"),
    };
    path.with_file_name(name)
}

fn size_text(bytes: usize) -> String {
    const KB: usize = 1024;
    const MB: usize = 1024 * 1024;
    if bytes < MB {
        format!("{} KB", bytes.div_ceil(KB))
    } else {
        format!("{:.1} MB", bytes as f32 / MB as f32)
    }
}

/// The largest datagram the browser's WebTransport gateway carries each way
/// (the test-zone gateway's `MAX_PACKET`; `web/transport.mjs` has the same
/// limit). In the browser the game offers the zone no larger `max_datagram`,
/// so the zone never sends a datagram the gateway would drop; the page's link
/// lowers it further to the browser's own limit
/// ([`oss_session::transport::DatagramLink::max_datagram`]).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub const WEB_MAX_DATAGRAM: u16 = 1152;

/// The capabilities to offer over this build's transport: in the browser,
/// with `max_datagram` lowered to what the gateway carries
/// ([`WEB_MAX_DATAGRAM`]); elsewhere as given.
fn transport_offer(
    caps: Option<oss_proto::ext::Capabilities>,
) -> Option<oss_proto::ext::Capabilities> {
    #[cfg(target_arch = "wasm32")]
    let caps = caps.map(|c| cap_max_datagram(c, WEB_MAX_DATAGRAM));
    #[cfg(not(target_arch = "wasm32"))]
    let caps = caps.map(with_personal_packs);
    caps
}

/// `caps` offering `personal_packs` with the scopes this game runs
/// (pack-format "Personal packs"): `all` and `hud_style`, in that order; the
/// HUD menu offers the player's own styles. The browser has no
/// personal-packs folder, so it offers none.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn with_personal_packs(mut caps: oss_proto::ext::Capabilities) -> oss_proto::ext::Capabilities {
    caps.personal_packs = vec![
        oss_proto::ext::personal_scope::ALL,
        oss_proto::ext::personal_scope::HUD_STYLE,
    ];
    caps
}

/// `caps` with its `max_datagram` offer lowered to at most `limit`.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn cap_max_datagram(
    mut caps: oss_proto::ext::Capabilities,
    limit: u16,
) -> oss_proto::ext::Capabilities {
    caps.max_datagram = caps.max_datagram.map(|n| n.min(limit));
    caps
}

/// The most characters of a zone's line shown in an error.
const ERROR_LINE_CHARS: usize = 200;

/// A zone's chat line made fit to show in an error, or `None` when nothing is
/// left. It comes off the wire, so it may hold anything up to a full packet:
/// the characters [`super::chat::unshowable`] names (control,
/// direction-formatting, zero-width and the like) are dropped, runs of
/// whitespace (newlines and the line separators included) become one space, and a line over [`ERROR_LINE_CHARS`] is cut on a
/// character boundary and ends in an ellipsis.
fn error_line(text: &str) -> Option<String> {
    let kept: String = text
        .chars()
        .filter(|&c| c.is_whitespace() || !super::chat::unshowable(c))
        .collect();
    let line = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= ERROR_LINE_CHARS {
        return Some(line);
    }
    let mut cut: String = line.chars().take(ERROR_LINE_CHARS - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    Some(cut)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_browser_offers_no_larger_datagrams_than_its_gateway_carries() {
        let caps = super::SessionConfig::default().extensions.unwrap();
        assert!(caps.max_datagram.unwrap() > super::WEB_MAX_DATAGRAM);
        assert_eq!(
            super::cap_max_datagram(caps.clone(), super::WEB_MAX_DATAGRAM).max_datagram,
            Some(1152)
        );
        assert!(oss_proto::ext::MAX_DATAGRAM_RANGE.contains(&super::WEB_MAX_DATAGRAM));
        let none = oss_proto::ext::Capabilities {
            max_datagram: None,
            ..caps
        };
        assert_eq!(
            super::cap_max_datagram(none, super::WEB_MAX_DATAGRAM).max_datagram,
            None
        );
    }

    #[test]
    fn the_game_offers_personal_packs_with_the_all_and_hud_style_scopes() {
        let caps = super::SessionConfig::default().extensions.unwrap();
        assert!(caps.personal_packs.is_empty());
        assert_eq!(
            super::with_personal_packs(caps).personal_packs,
            vec![
                oss_proto::ext::personal_scope::ALL,
                oss_proto::ext::personal_scope::HUD_STYLE
            ]
        );
        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(
            super::transport_offer(super::SessionConfig::default().extensions)
                .unwrap()
                .personal_packs,
            vec![
                oss_proto::ext::personal_scope::ALL,
                oss_proto::ext::personal_scope::HUD_STYLE
            ]
        );
    }

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use oss_session::security::{Era, Mechanism, MechanismInUse, SecurityMode};
    use oss_session::test_zone::dummy_mechanism;
    use oss_session::{ClientProfile, LoginForm, Profile, SecurityAnswer, SecurityChallenge};

    use super::{
        Downloads, HeldForGame, Online, ServerOptions, Stage, Supplied, redirect_recording,
        size_text,
    };
    use oss_session::{RegistrationForm, Session, SessionConfig, SessionEvent};

    #[test]
    fn each_stage_has_its_page_name() {
        let keys: Vec<_> = [
            Stage::Connect,
            Stage::SignIn,
            Stage::Enter,
            Stage::Download,
            Stage::Replay,
        ]
        .map(Stage::key)
        .to_vec();
        assert_eq!(keys, ["connect", "signin", "enter", "download", "replay"]);
    }

    /// The way in, event by event: connect, then sign in, enter, download.
    #[test]
    fn the_stage_follows_the_session() {
        let map = SessionEvent::MapNeeded {
            name: "arena.lvl".into(),
            checksum: 1,
        };
        let mut stage = Stage::Connect;
        for (ev, want) in [
            (SessionEvent::Connected, Stage::SignIn),
            (SessionEvent::LoggedIn, Stage::Enter),
            (map.clone(), Stage::Download),
            // Something else arriving does not move it back.
            (SessionEvent::Commands, Stage::Download),
        ] {
            stage = stage.after(&ev);
            assert_eq!(stage, want, "after {ev:?}");
        }
        // A recording is a recording throughout.
        assert_eq!(Stage::Replay.after(&SessionEvent::LoggedIn), Stage::Replay);
        assert_eq!(Stage::Replay.after(&map), Stage::Replay);
    }

    /// A filled-in registration form with invented answers.
    fn form() -> RegistrationForm {
        RegistrationForm {
            real_name: "Ada Vega".into(),
            email: "ada@example.com".into(),
            city: "Lyon".into(),
            state: "France".into(),
            age: 30,
            from_home: true,
            from_work: false,
            from_school: false,
            sex: None,
        }
    }

    /// Once the game screen has started, chat during an arena change is not
    /// kept for it again (oss-client#500): the game shows what `pump()`
    /// returns, and nothing would ever take the copy. The zone's own line is
    /// still noted for a hang-up.
    #[test]
    fn chat_after_the_game_started_is_not_kept_again() {
        use oss_proto::common::chat_type;
        let mut net = Online::detached(Session::new(SessionConfig::default(), 0, 1));
        net.hold_chat(&chat(chat_type::ARENA, "Welcome to the test zone."));
        assert_eq!(net.take_early_chat().len(), 1);
        net.game_started();
        net.hold_chat(&chat(chat_type::ARENA, "Entering the new arena."));
        net.hold_chat(&chat(chat_type::PUBLIC, "anyone here?"));
        assert!(
            net.early_chat.is_empty(),
            "nothing is kept once the game runs"
        );
        assert_eq!(net.zone_said.as_deref(), Some("Entering the new arena."));
    }

    /// A zone that says why and then hangs up while letting the player in is
    /// heard: its last arena or server line, held back while connecting, is
    /// in the error the player sees (oss-client#499). A player's chat is not
    /// the zone's, a connection this end closed or that timed out keeps its
    /// own message, and an error already set (a refused login) wins.
    #[test]
    fn a_zone_that_hangs_up_while_connecting_is_heard() {
        use oss_proto::common::chat_type;
        use oss_session::Reason;
        let mut net = Online::detached(Session::new(SessionConfig::default(), 0, 1));
        net.on_closed(Reason::Remote);
        assert_eq!(net.error.as_deref(), Some("Disconnected (Remote)"));

        let mut net = Online::detached(Session::new(SessionConfig::default(), 0, 1));
        net.hold_chat(&chat(chat_type::ARENA, "Welcome to the test zone."));
        net.hold_chat(&chat(
            chat_type::ARENA,
            " Arena 0 requires add-on packs you don't have. There is no other arena to join. ",
        ));
        net.hold_chat(&chat(chat_type::PUBLIC, "anyone here?"));
        net.hold_chat(&chat(chat_type::ARENA, "  "));
        assert_eq!(
            net.early_chat.len(),
            4,
            "every line is still kept for the game"
        );
        net.on_closed(Reason::Remote);
        assert_eq!(
            net.error.as_deref(),
            Some(
                "The zone closed the connection. Its last message: \"Arena 0 requires add-on \
                 packs you don't have. There is no other arena to join.\""
            )
        );
        assert_eq!(net.closed_error(Reason::Timeout), "Disconnected (Timeout)");
        assert_eq!(net.closed_error(Reason::Local), "Disconnected (Local)");

        let mut net = Online::detached(Session::new(SessionConfig::default(), 0, 1));
        net.hold_chat(&chat(chat_type::SERVER_ERROR, "You have been kicked."));
        assert_eq!(
            net.closed_error(Reason::Remote),
            "The zone closed the connection. Its last message: \"You have been kicked.\""
        );
        net.error = Some("No account named 'Ada' on this zone.".into());
        net.on_closed(Reason::Remote);
        assert_eq!(
            net.error.as_deref(),
            Some("No account named 'Ada' on this zone."),
            "an earlier error wins"
        );
    }

    /// The zone's line comes off the wire, so it is made fit to show before
    /// it reaches an error: control, direction-formatting and zero-width
    /// characters go, whitespace runs (newlines included) become one space,
    /// and a line of up to a full packet is cut to at most 200 characters on a
    /// character boundary.
    #[test]
    fn the_zone_line_is_cleaned_and_capped() {
        use oss_proto::common::chat_type;
        use oss_session::Reason;
        let mut net = Online::detached(Session::new(SessionConfig::default(), 0, 1));
        net.hold_chat(&chat(
            chat_type::ARENA,
            "No\u{1b}[31m arena\r\nfor\tyou\u{0}\u{7}.\u{202e}gnissim\u{202c}\u{61c}\u{200b}\u{feff}  ",
        ));
        assert_eq!(
            net.closed_error(Reason::Remote),
            "The zone closed the connection. Its last message: \"No[31m arena for you.gnissim\""
        );

        let mut net = Online::detached(Session::new(SessionConfig::default(), 0, 1));
        net.hold_chat(&chat(chat_type::ARENA, "\u{1b}\u{7}\r\n"));
        assert!(net.zone_said.is_none(), "nothing left to show");

        // Multi-byte characters, so a cut on a byte count would split one.
        let long = "é".repeat(150) + &"x".repeat(450);
        let mut net = Online::detached(Session::new(SessionConfig::default(), 0, 1));
        net.hold_chat(&chat(chat_type::SERVER_ERROR, &long));
        let said = net.zone_said.clone().unwrap();
        assert_eq!(said.chars().count(), 200);
        assert!(said.starts_with(&"é".repeat(150)));
        assert!(said.ends_with('…'));
        assert_eq!(
            net.closed_error(Reason::Remote),
            format!("The zone closed the connection. Its last message: \"{said}\"")
        );
        let exactly = "y".repeat(200);
        assert_eq!(
            super::error_line(&exactly).as_deref(),
            Some(exactly.as_str())
        );
    }

    fn chat(kind: u8, text: &str) -> SessionEvent {
        SessionEvent::Chat {
            kind,
            pid: -1,
            name: None,
            text: text.into(),
            sound: 0,
        }
    }

    /// Sending the zone's registration form moves the way in to the arena;
    /// with no form asked for, nothing changes.
    #[test]
    fn sending_the_registration_form_enters_the_arena() {
        let session = Session::new(SessionConfig::default(), 0, 1);
        let mut net = Online::detached(session);
        assert_eq!(net.stage, Stage::Connect);
        net.send_registration(&form());
        assert_eq!(net.stage, Stage::Connect, "no form was asked for");
        net.stage = Stage::SignIn;
        net.registration = true;
        net.send_registration(&form());
        assert_eq!(net.stage, Stage::Enter);
        assert!(!net.registration);
    }

    /// A zone's pack data sent during login reaches the game screen, in order and
    /// ahead of anything newer, instead of being dropped by the connecting screen
    /// (which left a zone's pack downloaded but never started). Other events pass
    /// straight on, and once the game pumps nothing more is held.
    #[test]
    fn extension_events_wait_for_the_game_screen() {
        let data = |n: u8| SessionEvent::ExtData {
            pack_idx: 0,
            payload: vec![n],
        };
        let mut held = HeldForGame::default();
        assert!(held.offer(data(1)).is_none(), "held while connecting");
        assert!(matches!(
            held.offer(SessionEvent::LoggedIn),
            Some(SessionEvent::LoggedIn)
        ));
        assert!(held.offer(data(2)).is_none());
        assert!(
            held.release().is_empty(),
            "nothing comes out before the game"
        );

        held.started = true;
        let out = held.release();
        let payloads: Vec<_> = out
            .iter()
            .map(|e| match e {
                SessionEvent::ExtData { payload, .. } => payload[0],
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(payloads, [1, 2], "in arrival order");
        assert!(held.release().is_empty(), "handed over once");
        assert!(held.offer(data(3)).is_some(), "passed straight on in game");
    }

    /// A pack cue sent during login (an encounter's music as the player
    /// enters) waits for the game screen behind the pack it plays from, as the
    /// pack's data does, instead of being dropped by the connecting screen.
    #[test]
    fn a_cue_during_login_waits_for_the_game_screen() {
        use oss_proto::ext::cues::{Cue, CueKind, CueOp};
        let cue = SessionEvent::Cue {
            pack_idx: 2,
            cue: Cue {
                version: 0,
                op: CueOp::Loop,
                kind: CueKind::Music,
                name: "vesper-1".into(),
            },
        };
        let mut held = HeldForGame::default();
        let data = SessionEvent::ExtData {
            pack_idx: 2,
            payload: vec![1],
        };
        assert!(held.offer(data).is_none());
        assert!(held.offer(cue.clone()).is_none(), "held while connecting");
        held.started = true;
        let out = held.release();
        assert!(
            matches!(
                &out[..],
                [SessionEvent::ExtData { pack_idx: 2, .. }, SessionEvent::Cue { pack_idx: 2, cue }]
                    if cue.name == "vesper-1"
            ),
            "{out:?}"
        );
        assert!(held.offer(cue).is_some(), "passed straight on in game");
    }

    /// What the zone sends a pack on entering the first arena reaches the game
    /// screen too: the arena's settings for each pack (`SETTINGS`, sent right
    /// after the arena response), packs the arena adds (`PACK_LIST_ADD`), the
    /// command list and a change's answer. Dropped, an owner's HUD layout never
    /// reached the pack and every player saw the default (oss-client#374).
    #[test]
    fn pack_settings_from_the_first_arena_wait_for_the_game_screen() {
        let mut held = HeldForGame::default();
        for ev in [
            SessionEvent::PacksAdded { packs: Vec::new() },
            SessionEvent::PackSettings { pack_idx: 12 },
            SessionEvent::Commands,
            SessionEvent::PackConfigured {
                pack_idx: 12,
                status: "ok",
            },
        ] {
            assert!(
                held.offer(ev.clone()).is_none(),
                "{ev:?} held while connecting"
            );
        }
        held.started = true;
        let out = held.release();
        assert!(matches!(out[0], SessionEvent::PacksAdded { .. }));
        assert!(matches!(
            out[1],
            SessionEvent::PackSettings { pack_idx: 12 }
        ));
        assert!(matches!(out[2], SessionEvent::Commands));
        assert!(matches!(
            out[3],
            SessionEvent::PackConfigured { pack_idx: 12, .. }
        ));
        assert!(
            held.offer(SessionEvent::PackSettings { pack_idx: 12 })
                .is_some(),
            "passed straight on in game"
        );
    }

    /// A recording carries on beside the first after a redirect, never over it.
    #[test]
    fn a_redirect_records_beside_the_first_file() {
        let dir = std::path::Path::new("captures");
        assert_eq!(
            redirect_recording(&dir.join("visit.ossr"), 1),
            dir.join("visit-redirect1.ossr")
        );
        assert_eq!(
            redirect_recording(std::path::Path::new("visit"), 2),
            std::path::Path::new("visit-redirect2")
        );
    }

    /// A stand-in for the client a build outside this repository supplies. The
    /// login form is the SubSpace one, because what a supplied client *is* is
    /// not this repository's business; what this proves is that the session
    /// presents the client it was given.
    #[derive(Debug)]
    struct StubSupplied;

    impl ClientProfile for StubSupplied {
        fn login(&self) -> LoginForm {
            LoginForm::vie()
        }
        fn security(&self, _challenge: SecurityChallenge) -> SecurityAnswer {
            SecurityAnswer {
                exe_checksum: 0,
                continuum: None,
            }
        }
    }

    fn options() -> ServerOptions {
        ServerOptions {
            server: "127.0.0.1:5000".into(),
            name: "Ace".into(),
            password: String::new(),
            arena: None,
            ship: oss_session::SPECTATOR,
            freq: None,
            follow: None,
            attach: None,
            record: None,
            security: SecurityMode::Auto,
            known_servers: None,
            identities: None,
            machine_id_file: None,
            new_user: false,
            no_extensions: false,
        }
    }

    /// The seam the graphical client gains: a mechanism a build outside this
    /// repository registers is used, and the built-ins are still there. Its
    /// client half is called when the session is opened, in the automatic order
    /// at its place by strength and by name; the session presents the client
    /// supplied with it; and every built-in is still a word the connection
    /// takes. Nothing is sent here (a UDP socket is connected, not a zone), so
    /// this needs no server.
    #[test]
    fn a_registered_mechanism_is_used_and_the_built_ins_are_still_there() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = {
            let calls = Arc::clone(&calls);
            let inner = dummy_mechanism("dummy@example.org", "Dummy", Era::Modern, 2000);
            Mechanism::new(
                "dummy@example.org",
                "Dummy",
                Era::Modern,
                2000,
                oss_session::security::Selection::Automatic,
            )
            .unwrap()
            .client(move |ctx| {
                calls.fetch_add(1, Ordering::SeqCst);
                inner.handshake(ctx).unwrap()
            })
        };
        let stub = Arc::new(StubSupplied);
        let mut supplied = Supplied {
            client: Some(Arc::clone(&stub) as Profile),
            ..Supplied::default()
        };
        supplied.mechanisms.register(counted).unwrap();

        // Automatic: built as a ladder with the registered mechanism between
        // the two built-ins.
        let opts = options();
        let net = Online::connect(&opts, (800, 600), &supplied).expect("a local socket");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "its client half was asked");
        let Some(MechanismInUse::Automatic(progress)) = net.session.mechanism() else {
            panic!("the automatic order")
        };
        let rungs: Vec<&str> = progress.rungs().map(|id| id.as_str()).collect();
        assert_eq!(rungs, ["opensec", "dummy@example.org", "vie"]);
        assert!(
            Arc::ptr_eq(&net.session.config().client, &(stub as Profile)),
            "the session presents the client it was given"
        );
        assert_eq!(net.session.cipher_name(), None, "nothing has connected yet");
        drop(net);

        // By name: that one, alone.
        let mut named = options();
        named.security = SecurityMode::parse("dummy@example.org", &supplied.mechanisms).unwrap();
        let net = Online::connect(&named, (800, 600), &supplied).expect("a local socket");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            net.session
                .mechanism()
                .and_then(MechanismInUse::id)
                .map(|id| id.as_str()),
            Some("dummy@example.org")
        );
        drop(net);

        // The built-ins are still there, each by name, without the dummy.
        for word in ["none", "vie", "opensec"] {
            let mut built_in = options();
            built_in.security = SecurityMode::parse(word, &supplied.mechanisms).unwrap();
            let net = Online::connect(&built_in, (800, 600), &supplied).expect("a local socket");
            assert_eq!(
                net.session
                    .mechanism()
                    .and_then(MechanismInUse::id)
                    .map(|id| id.as_str()),
                Some(word)
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2, "the dummy was not asked");

        // And with nothing supplied the client is this repository's own: the
        // dummy is not there, and the session is back on the default profile.
        let net = Online::connect(&opts, (800, 600), &Supplied::default()).expect("a local socket");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let Some(MechanismInUse::Automatic(progress)) = net.session.mechanism() else {
            panic!("the automatic order")
        };
        let rungs: Vec<&str> = progress.rungs().map(|id| id.as_str()).collect();
        assert_eq!(rungs, ["opensec", "vie"]);
        assert_eq!(net.session.config().client.login().kind, 0x09);
        drop(net);

        // A name the supplied mechanisms do not hold is an error, not a panic.
        let mut unknown = options();
        unknown.security =
            SecurityMode::Named(oss_session::security::MechanismId::new("x@example.org").unwrap());
        assert!(Online::connect(&unknown, (800, 600), &supplied).is_err());
    }

    /// An arena as it arrives: a big map, then a handful of small files.
    fn arena() -> Downloads {
        let mut d = Downloads::default();
        d.expect("jun2018.lvl", 0);
        for i in 0..12 {
            d.expect(&format!("pack{i}.lvz"), 20 * 1024);
        }
        // The map's size comes with its first progress report.
        d.sized("jun2018.lvl", 800 * 1024);
        d
    }

    /// Counted in bytes, the map is most of the bar: halfway through the map is
    /// about a third of the way, where counting files said under four percent.
    #[test]
    fn the_bar_moves_with_the_data_not_the_file_count() {
        let d = arena();
        let half_map = d.fraction(400 * 1024);
        assert!((0.3..0.4).contains(&half_map), "{half_map}");
        assert_eq!(
            d.line("jun2018.lvl", 400 * 1024),
            "Downloading jun2018.lvl (1 of 13)... 400 KB of 1.0 MB, 38%"
        );
    }

    /// The figure never falls back, from nothing to finished, and ends at 100%.
    #[test]
    fn the_percentage_never_goes_backwards_across_a_set() {
        let mut d = arena();
        let mut last = 0.0;
        let files: Vec<(String, usize)> = d.sizes.clone();
        for (name, size) in files {
            for received in (0..=size).step_by(4096) {
                let now = d.fraction(received);
                assert!(now >= last, "fell from {last} to {now} in {name}");
                assert!(now <= 1.0);
                last = now;
            }
            d.finished(&name, size);
        }
        assert_eq!(d.fraction(0), 1.0);
    }

    /// A lone file reports itself, without a meaningless "1 of 1"; a file the
    /// zone did not list is counted rather than pushing past 100%; and a zone
    /// that reports a zero-length transfer does not divide by zero.
    #[test]
    fn odd_sets_are_survivable() {
        let mut one = Downloads::default();
        one.expect("smallmap.lvl", 0);
        one.sized("smallmap.lvl", 100);
        assert_eq!(
            one.line("smallmap.lvl", 40),
            "Downloading smallmap.lvl... 40%"
        );

        let mut d = arena();
        d.sized("extra.lvz", 4096);
        assert_eq!(d.sizes.len(), 14);
        assert!(d.fraction(usize::MAX / 2) <= 1.0);

        assert_eq!(Downloads::default().fraction(0), 0.0);
        assert_eq!(size_text(1), "1 KB");
        assert_eq!(size_text(3_460_000), "3.3 MB");
    }
}
