//! The in-game screen: offline (the sandbox) or online (a zone through
//! [`Online`]).
//!
//! The simulation runs at a fixed 100 Hz; rendering runs as fast as the display allows
//! and interpolates positions between the last two ticks. Online, your ship is
//! simulated here and reported to the server; other ships follow their position
//! packets and their weapons are recreated locally.

use std::collections::BTreeSet;
use std::time::Duration;

use web_time::Instant;

use oss_assets::AssetDirs;
use oss_proto::objects::layer;
use oss_sandbox::hud_slots::{self as slots, Slot};
use oss_session::sim::{arena_world, own_position, remote_state, remote_weapon, weapon_for};
use oss_session::{SPECTATOR, SessionEvent, chat_type};
use oss_sim::{
    ArenaSettings, Event, MapObject, Pos, Prize, ProjectileKind, Ship, ShipInput, ShipState,
    TileMap, World, toggle,
};
use winit::keyboard::KeyCode;

use super::art::{self, Art};
use super::balls::{BallAction, BallPlayer, BallRules, Balls};
use super::banner;
use super::banner_seq::{self, Place};
use super::chat::{self, ChatContext, ChatLog, ChatPlayer, Line, Message};
use super::flags::{Flags, Toucher};
use super::hud::{self, RadarCache};
use super::input::{Action, InputState, PadButton, Stroke};
use super::lvz::{Lvz, ObjectLog, Objects, ScreenRefs};
use super::online::Online;
use super::pack_list::PackList;
use super::packs::{self, Packs};
use super::start_spots::Rect;
use super::statbox::{self, StatBox};
use super::view::{self, Canvas, Quads, color};
use crate::audio::Audio;
use crate::gfx::{Renderer, StarParams, TextureId};
use scripts::LOCAL_PACK_IDX;
pub(crate) use scripts::flags_hidden;

mod arena_settings_panel;
mod banner_editor_panel;
mod hud_panel;
pub use banner_editor_panel::OWN_BANNER_FILE;
mod arenas;
mod clock;
mod commands;
mod help;
mod menu;
mod pacing;
mod packs_panel;
mod scripts;
mod ticker;

const TICK: Duration = Duration::from_millis(10);
/// Most sim ticks run per frame before we give up catching up (e.g. after a stall).
const MAX_TICKS_PER_FRAME: u32 = 25;
/// The most real time one frame counts; a longer stall is cut to this.
const LONGEST_FRAME: Duration = Duration::from_millis(250);
/// The most ticks one frame runs while the window can't be seen (a hidden
/// browser tab, a minimised window). Hidden, no real time is ever given up:
/// the ship is a ship whose pilot fell asleep, flying on with no keys,
/// bouncing, taking every hit and dying as it would if seen
/// (oss-client#272). A browser runs a hidden tab's timers about once a
/// second, after a while once a minute, so a frame runs that whole gap; what
/// is left past this many ticks runs in the next frames, and no position is
/// sent until the ship is caught up. Two minutes of ticks.
const HIDDEN_MAX_TICKS_PER_FRAME: u32 = 12_000;
/// Spectator camera speed, pixels per second.
const SPEC_SPEED: f32 = 1200.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    BulletExplosion,
    BombExplosion,
    EmpExplosion,
    ShipExplosion,
    Warp,
    Repel,
    Exhaust,
    RocketExhaust,
    /// A puff of a bomb's trail, by weapon level (0-3).
    Trail(u8),
}

impl EffectKind {
    /// (frame width, frame height, duration seconds)
    pub fn params(self) -> (u32, u32, f32) {
        match self {
            EffectKind::BulletExplosion => (16, 16, 0.4),
            EffectKind::BombExplosion => (80, 80, 1.25),
            EffectKind::EmpExplosion => (80, 80, 0.5),
            EffectKind::ShipExplosion => (48, 48, 0.8),
            EffectKind::Warp => (48, 48, 0.5),
            EffectKind::Repel => (96, 96, 0.5),
            EffectKind::Exhaust => (16, 16, 0.3),
            EffectKind::RocketExhaust => (24, 24, 0.3),
            EffectKind::Trail(_) => (16, 16, TRAIL_SECS),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Effect {
    pub kind: EffectKind,
    /// Centre in game pixels.
    pub x: f32,
    pub y: f32,
    pub start: f32,
}

pub struct Sandbox {
    pub(super) world: World,
    /// Your ship's id in `world` (your player id online).
    me_id: u16,
    pub(super) objects: Vec<MapObject>,
    pub(super) art: Art,
    pub(super) atlas: TextureId,
    /// What the atlas was built from, to rebuild it when an LVZ replaces a sheet.
    asset_dirs: AssetDirs,
    tileset: Option<Vec<u8>>,
    pub(super) radar: Option<RadarCache>,
    /// Bumped whenever doors or bricks change, so the radar image is rebuilt.
    pub(super) map_revision: u64,
    /// Online: the server moved us to another arena and its map hasn't arrived yet.
    arena_change: bool,
    /// Online, in a zone that granted `hud_layout` and an arena that has
    /// sent no `HUD_POLICY` yet: until when the player's own HUD style waits
    /// for it, from the first frame the player is in the arena; `None`
    /// before then ([`Self::follow_personal_style_policy`]).
    personal_style_wait: Option<f32>,
    /// The zone whose grant includes `hud_layout`, so its arenas send a
    /// `HUD_POLICY`.
    hud_policy_zone: Option<String>,
    /// The player's own HUD style waits for the arena's `HUD_POLICY` now
    /// (or for the first arena): the HUD menu says so.
    personal_style_waiting: bool,
    /// The player was told an arena keeps their own HUD style off; told
    /// again only after an arena allows it.
    personal_style_warned: bool,
    pub(super) statbox: StatBox,
    /// The player moved the statbox's selection; the next layout gives it
    /// to the packs as theirs.
    statbox_moved: bool,
    /// The statbox's selection after the player moved it, for the packs at
    /// their next tick.
    statbox_pick: Option<Option<i16>>,
    /// Bottom-right of the stat box as last drawn (an LVZ anchor, and where the
    /// F12 frame-rate line starts looking for clear space). `(0.0, 0.0)` while the
    /// player list is hidden.
    pub(super) statbox_corner: (f32, f32),
    /// The stat box's own rect as last drawn, `(x, y, w, h)`, before any
    /// move: its classic HUD slot. `None` while it is closed.
    pub(super) statbox_rect: Option<(f32, f32, f32, f32)>,
    /// The player list as this frame lays it out, before anything is drawn
    /// (see [`Sandbox::lay_out_frame`]); `None` while it is closed.
    statbox_layout: Option<statbox::Layout>,
    /// Where each HUD part is this frame (see [`hud::Layout`]).
    pub(super) hud_layout: hud::Layout,
    pub(super) lvz: Lvz,
    /// What the server did to map objects in this arena stay, put back after
    /// a live swap rebuilds them ([`Sandbox::wear_level_files`]).
    object_log: ObjectLog,
    /// The arena's level files worn now, by name, with their SHA-256: an
    /// entry copy that is already worn, or that a live swap decided, is not
    /// loaded again ([`Sandbox::wear_entry_files`]).
    worn: std::collections::BTreeMap<String, [u8; 32]>,
    /// Files loaded by hand ([`Sandbox::load_lvz`], `--lvz`) in this arena,
    /// worn again after a live swap rebuilds the arena's own.
    extra_lvz: Vec<(String, Vec<u8>)>,
    /// Packs ready to use: downloaded from the zone or loaded with `--pack`.
    /// Their scripts run in `pack_host`.
    pub(super) packs: Vec<oss_session::pack::Pack>,
    /// The ready packs' ship sheets (spec page `ship-visual`), by `pack_idx`
    /// and sheet id, for the atlas.
    pack_sheets: std::collections::HashMap<(u16, u16), art::PackSheet>,
    /// Set when `pack_sheets` changed and the atlas needs rebuilding.
    pack_sheets_changed: bool,
    /// `SHIP_VISUAL`s by player id that come before the zone's: the skins a
    /// browser preview's page tries (`try_skin`), and in tests a zone's
    /// stand-in, so the drawing decisions can be tested without a
    /// connection. Empty otherwise.
    tried_visuals: std::collections::HashMap<u16, oss_proto::ext::ShipVisual>,
    /// Tests only: every pack whose script was started, in order, so a test
    /// can tell a script that never ran from one started and stopped again.
    #[cfg(test)]
    test_starts: Vec<String>,
    /// Tests only: every pack whose audio a request stopped, in order.
    #[cfg(test)]
    test_audio_stops: Vec<String>,
    /// Every ship's drawn roll (spec page `ship-visual`): drawing only.
    rolls: super::roll::Rolls,
    /// Other players' ships a "dead" position report hid while they were
    /// alive: where they were and the tick it happened. A Kill that comes
    /// soon after still explodes there ([`HIDDEN_KILL_TICKS`]).
    hidden_alive: std::collections::HashMap<u16, (Pos, u32)>,
    /// The packs' scripts, running in the sandbox.
    pack_host: Packs,
    /// Keys packs may not bind: the game's own, and every key that types.
    pack_reserved: BTreeSet<String>,
    /// `--pack` packs waiting for the first frame, which knows the key table.
    pack_pending: Vec<oss_session::pack::Pack>,
    /// Packs that arrived since the last "Packs loaded" chat line
    /// ([`Self::say_packs_loaded`]): one line for them all, not one each.
    pack_batch: PackBatch,
    /// Packs already said to be still downloading (`say_packs_loaded`), so
    /// they are said once and no longer hold back later lines.
    packs_late: BTreeSet<String>,
    /// `--pack-watch`: the `--pack` paths to reload when their files change.
    pack_watch: Option<scripts::PackWatch>,
    /// The browser preview (`start_preview`): when its stats were last
    /// reported. `None` outside a preview.
    preview: Option<web_time::Instant>,
    /// The browser preview's pack whose ship sheets skins are tried from:
    /// the first pack its page handed over. `None` until then.
    preview_sheets_of: Option<String>,
    /// The browser preview's `"pair"` scene: its second ship is kept in
    /// view, turning. Off outside a preview.
    preview_pair: bool,
    /// The Packs menu: every pack, its state, and the player's choices.
    pack_list: PackList,
    /// The player's personal packs read from the folder, by entry name.
    personal_packs: Vec<(String, oss_session::pack::Pack)>,
    /// The personal-packs folder, once it has been read: read again each time
    /// the Packs menu opens.
    personal_dir: Option<std::path::PathBuf>,
    /// Where a browser keeps the player's packs in place of the folder
    /// ([`Self::load_personal_store`]): read again each time the Packs menu
    /// opens, as the folder is.
    personal_store: Option<std::sync::Arc<dyn oss_session::store::BlobStore>>,
    /// The arena settings window (`?quickfix`), while it is up.
    arena_settings: Option<crate::game::arena_settings::ArenaSettingsUi>,
    /// The banner editor (Esc+B), while it is up.
    banner_editor: Option<crate::game::banner_editor::BannerEditor>,
    /// The HUD menu and layout editor (Esc+H, `?hud`), and the reset key's
    /// undo.
    pub(super) hud_edit: hud_panel::HudEdit,
    /// The last `?quickfix` or `?getsettings` line sent, which the window
    /// sends again to reload.
    settings_query: String,
    /// Where the pointer is, in UI pixels, for what it is over.
    pointer_at: Option<(f32, f32)>,
    pub(super) flags: Flags,
    pub(super) balls: Balls,
    /// The chat box, its log and its history.
    pub(super) chat: ChatLog,
    /// The last player you killed and the last who killed you (,
    /// ).
    last_killed: Option<String>,
    last_killer: Option<String>,
    /// The zone's news file, wrapped into lines, and whether it is on screen.
    news: Vec<String>,
    news_open: bool,
    news_scroll: usize,
    /// The F1 help pages are up, and which one.
    help_open: bool,
    help_page: usize,
    /// How many pages the help came to when it was last drawn, which depends on
    /// the screen as well as the file: a page too tall goes on over two.
    help_count: usize,
    /// The key table, for the help page to read the player's own keys out of.
    /// Copied from the live one while the help is open, which is when it is read.
    bindings: super::input::Bindings,
    /// Macro keys: binding and the line they send.
    pub macros: Vec<(super::input::Binding, String)>,
    /// Accessibility: colour palette and extra interface scale.
    pub palette: super::palette::PaletteKind,
    pub ui_scale_extra: u32,
    /// The player's own view cap in game pixels (0 = none), used only when the
    /// zone sets none: a way to see what a capped zone looks like.
    pub view_cap_local: (u16, u16),
    /// Client-only effects from the settings (trails, engine pitch, the radar's
    /// view box). They change nothing sent to the zone.
    pub cosmetics: crate::config::Cosmetics,
    /// The player's caps on a zone's lighting.
    pub lighting_caps: crate::config::LightingCaps,
    /// The Esc menu's display switches (Esc+F3, F4, F5, F8).
    pub display: crate::config::Display,
    /// A display switch was flipped; the app saves them.
    pub display_changed: bool,
    /// `[hud]`: the player's own HUD layout and "Let packs change my HUD".
    pub hud: crate::config::Hud,
    /// The player changed `hud`; the app saves it.
    pub hud_changed: bool,
    /// Your banner's file (`[profile] banner`), sent to each arena you enter
    /// and with L in the banner editor (Esc+B).
    pub banner_file: Option<std::path::PathBuf>,
    /// This arena has not had your banner yet: it goes once you are a
    /// spectator, the only time a zone takes one.
    banner_due: bool,
    /// Animated banners: the sequences this arena's zone sent, and where and
    /// how they show.
    pub(super) banners: banner_seq::Banners,
    /// Your own sequence, from `[profile] banner` and `banner_hold`, once read.
    pub(super) own_banner: Option<banner_seq::Sequence>,
    /// A banner saved in the editor, for the app to keep in the settings
    /// folder ([`Sandbox::write_own_banner`]) and in `[profile]`.
    pub banner_to_save: Option<banner_seq::Sequence>,
    /// Your own sequence is newer than `banner_file`: the editor saved it,
    /// and it isn't in the file yet (the write failed, or there is no
    /// settings folder). Arenas then get it, not the file.
    own_banner_unsaved: bool,
    /// The art rules' warning on the banner last saved (team colours),
    /// shown with each answer to that save.
    banner_warning: Option<String>,
    /// How long each frame of your banner shows, in 10 ms units
    /// (`[profile] banner_hold`).
    pub banner_hold: u8,
    /// The banners of each ready banner pack, by `pack_idx`, for form-2
    /// sequences (spec page `banners`, "Banner packs").
    pack_banners: std::collections::HashMap<
        u16,
        std::collections::BTreeMap<u16, oss_session::banner_pack::PackBanner>,
    >,
    /// Your own sequence is to be offered to the zone (`BANNER_SEQ_SET`)
    /// once the zone has had time to send back the copy it holds.
    own_seq_wait: bool,
    /// When to compare your sequence with the zone's copy, in ms.
    own_seq_due: Option<u32>,
    /// Your sequence went to this zone without your asking (once a zone, so
    /// a zone that refuses it is not asked again in every arena).
    own_seq_sent: bool,
    /// The player was told that this zone shows only part of their banner.
    banner_cut_noted: bool,
    /// Keys the menu used this frame, which then drive nothing until let go.
    keys_taken: Vec<KeyCode>,
    /// `?ignore` and Esc+I: whose lines and which lines are hidden.
    pub(super) chat_filters: chat::Filters,
    /// A kill notice shown in the middle of the screen (`?kill`), its
    /// colour, and the clock time it goes at.
    centre_note: Option<(String, u32, f32)>,
    /// The help ticker (Esc+F6): where it is, its tips with the player's keys
    /// in them, and the keys they were made with.
    ticker: ticker::Ticker,
    tips: Vec<String>,
    /// The lighting pack whose look and masks the atlas was last built with:
    /// its id and content hash. `None` is no lighting.
    lit_by: Option<(String, [u8; 32])>,
    /// The lighting pack the last atlas rebuild was asked for, whether or not
    /// the rebuild worked: a failed rebuild is not retried every frame.
    lit_wanted: Option<(String, [u8; 32])>,
    /// The packs the last atlas rebuild was asked to take stock sheets from:
    /// the zone packs ([`PackList::sheet_packs`]) in order, the running
    /// personal packs ([`PackList::personal_sheet_packs`]), then the
    /// player's HUD style ([`PackList::style_sheet_pack`]), each with where
    /// it comes from, its id (a personal pack's entry name) and its content
    /// hash.
    sheets_wanted: Vec<(oss_session::stock_sheets::Origin, String, [u8; 32])>,
    /// The ignored stock sheet entries already named to the player: where
    /// the pack comes from, its id (a personal pack's entry name), its
    /// content hash, the sheet and the code. Each is named once.
    sheets_reported: std::collections::HashSet<SheetReported>,
    /// The world's view in game pixels as last drawn, after the view cap: what
    /// the radar's view box outlines.
    pub(super) world_view: (f32, f32),
    /// The world between a view cap's bars as last drawn, in physical
    /// pixels: what the screen objects Boxed HUD draws after the bars are
    /// kept inside, as the bars would keep them. `None` before the first
    /// frame, and in a test's recorded frame, which has no bars.
    world_inside: Option<[f32; 4]>,
    /// The ship you're attached to as a turret.
    attached_to: Option<u16>,
    /// Every turret in the arena: rider → host.
    attachments: std::collections::BTreeMap<u16, u16>,
    /// Players wearing a crown (king of the hill).
    crowned: std::collections::BTreeSet<u16>,
    /// When your crown runs out (world tick).
    crown_deadline: Option<u32>,
    pub(super) ball_rules: BallRules,
    /// When your carried flags will be dropped (game clock), if timed.
    flag_deadline: Option<f32>,
    /// Flags were dropped because the server went quiet (once per silence).
    dropped_for_silence: bool,
    /// Screen shake after a bomb hit you (`Bomb:JitterTime`): seconds left.
    jitter_left: f32,
    /// LVZ screen anchors for this frame.
    pub(super) screen_refs: ScreenRefs,
    /// The line drawn above the radar this frame (clock and map square). Built once
    /// because reference point 9 is the top-left of this very run, so the anchor and
    /// the drawing have to be the same string.
    pub(super) radar_line: String,
    /// Keeps the world's ticks on the server's (online), and its log lines.
    clock_sync: clock::ClockSync,
    clock_log: clock::ClockLog,
    brick_count: usize,
    last: Instant,
    acc: Duration,
    /// The window can't be seen ([`Sandbox::set_hidden`]).
    hidden: bool,
    /// Ticks from a hidden window are still to run (more than one frame's
    /// [`HIDDEN_MAX_TICKS_PER_FRAME`]): they run first, whether the window is
    /// seen again or not, and no position goes out until they have.
    behind: bool,
    /// While catching up, the server's clock (ms) at this frame's end: the
    /// other players' reports are released tick by tick against it.
    catch_up_ms: Option<u32>,
    /// The session's events that wait for the catch-up ticks to run
    /// ([`Sandbox::take_events`]), in the order they came.
    after_catch_up: Vec<Held>,
    /// The server's clock (ticks, ms) at the pump that brought the last of
    /// them: the time they are applied at.
    after_catch_up_at: (u32, u32),
    /// A held event is being applied at its place among the reports
    /// ([`Sandbox::apply_held_through`]).
    placing_held: bool,
    pub(super) clock: f32,
    pub(super) effects: Vec<Effect>,
    pub(super) menu: bool,
    pub(super) fps_view: hud::FpsView,
    /// The net graph's readings, taken while online (see [`super::netgraph`]).
    net_graph: super::netgraph::NetGraph,
    /// Other players' positions, held until they are due (see
    /// [`super::playout`]).
    playout: super::playout::Playout<oss_session::RemotePosition>,
    /// The zone's arena list, while it is on screen (Esc then A, or `?arena`).
    arena_list: Option<arenas::ArenaList>,
    /// The ship F11 goes back to after spectating.
    last_ship: u8,
    pub(super) big_radar: bool,
    /// How often the game is updated and drawn (F12 and the log).
    pacing: pacing::Pacing,
    /// One-shot ship keys (portal, warp, the toggles) waiting for a tick.
    tick_edges: TickEdges,
    /// The player asked to leave. In SubSpace and Continuum the menu's Q goes back
    /// to the front end rather than ending the program, and it waits until you have
    /// half your energy, so that quitting cannot dodge a death.
    leaving: bool,
    /// The wait is over: the app takes you back to the front end.
    pub leave: bool,
    /// The player chose Options in the menu; the app opens the settings window.
    pub open_settings: bool,
    /// The player asked for a screenshot; the app saves the next frame.
    pub screenshot_request: bool,
    /// Integer pixel scale (game pixel → physical pixels).
    pub scale: u32,
    audio: Option<Audio>,
    net: Option<Online>,
    /// Where the Esc menu's rows were drawn last frame, and the keystroke each
    /// one answers to. Filled as the menu is drawn, so a row can never be
    /// somewhere other than where it is shown.
    menu_spots: Vec<(Rect, menu::Spot)>,
    /// Where the links in the chat log were drawn last frame, and the address
    /// each one is. Filled as the log is drawn, like `menu_spots`.
    link_spots: Vec<(Rect, String)>,
    /// Where the message log was last drawn, for the wheel; `None` while
    /// it is hidden.
    log_spot: Option<Rect>,
    /// A link the player clicked, waiting for Y or N. Nothing opens without it.
    pub(super) link_prompt: Option<String>,
    /// The question went up this frame: keys already on their way, typed
    /// before the player could read it, do not answer it.
    link_prompt_fresh: bool,
    /// Watching instead of flying (online spectator mode).
    pub(super) spectating: bool,
    spec_cam: (f32, f32),
    /// Spectating: the player the camera follows.
    spec_follow: Option<u16>,
    /// Spectating with X-radar on (End), unless `Spectator:NoXRadar`.
    spec_xradar: bool,
    /// Testing aid: steer toward the nearest enemy and shoot (overrides the keys
    /// whenever an enemy is alive).
    pub aim_bot: bool,
    /// Testing aid (`--send`): lines to type at the given clock times, soonest last
    /// so they pop off the end. They go through [`Sandbox::send_chat_line`], the same
    /// path a typed line takes, so a scripted `?go` is a real `?go`.
    pub scripted: Vec<(f32, String)>,
}

/// Sounds the game uses, loaded up front.
const SOUNDS: &[&str] = &[
    "gun1", "gun2", "gun3", "gun4", "bomb1", "bomb2", "bomb3", "bomb4", "ebomb1", "ebomb2",
    "ebomb3", "ebomb4", "mine1", "mine2", "mine3", "mine4", "explode0", "explode1", "explode2",
    "ebombex", "bounce", "warp", "multion", "multioff", "thrust", "rev", "prize", "repel", "burst",
    "thor", "decoy", "rocket1", "stealth", "cloak", "xradar", "antiwarp", "off", "warppnt",
];

/// Distance (pixels) at which positional sounds fade out completely.
const HEARING_RANGE: f32 = 1200.0;

fn time_seed() -> u32 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
        .unwrap_or(1)
}

/// How long after a "dead" position report hid another player's ship a
/// Kill for it still shows the explosion: 1 s, in ticks.
const HIDDEN_KILL_TICKS: u32 = 100;

/// Packs counted towards the next "Packs loaded" chat line.
#[derive(Debug, Default, Clone, Copy)]
struct PackBatch {
    /// Ready, started, and with their script running.
    loaded: u32,
    /// Ready, but off: the player turned them off, or "Show cosmetics" is off.
    off: u32,
    /// The game clock when this batch began (a list arrived, or a pack did).
    /// [`PACK_BATCH_WAIT_S`] after it, the line is written for what is here.
    since: Option<f32>,
}

/// How long the "Packs loaded" line waits for packs still downloading. A
/// pack the zone never sends would otherwise hold it back for good; after
/// this the line is written for the packs that came, and each one still
/// downloading gets its own line.
const PACK_BATCH_WAIT_S: f32 = 20.0;

impl Sandbox {
    /// Offline: fly `ship` around `level_bytes` with stock settings.
    pub fn new(
        renderer: &mut Renderer,
        dir: &AssetDirs,
        level_bytes: &[u8],
        ship: u8,
        scale: u32,
        audio: Option<Audio>,
    ) -> Result<Self, String> {
        let level = oss_formats::Level::parse(level_bytes).map_err(|e| format!("map: {e}"))?;
        let (map, objects) = TileMap::from_entries(level.tiles.iter().map(|t| (t.x, t.y, t.tile)));
        let mut world = World::new(map, ArenaSettings::sandbox(), time_seed());
        world.add_ship(0, ship.min(7), 0);
        let tileset = level.tileset.as_ref().map(|t| t.bytes.as_slice());
        let mut s = Self::build(
            renderer, dir, tileset, world, objects, 0, scale, audio, None,
        )?;
        s.last_ship = ship.min(7);
        s.message(
            "Welcome to the Open SubSpace sandbox. Type to chat, Esc for the menu.",
            color::GREEN,
        );
        Ok(s)
    }

    /// Online: the arena `net` has finished entering.
    /// The address of the zone this game is connected to, if it is online.
    /// A redirect changes it.
    pub fn zone_address(&self) -> Option<&str> {
        self.net.as_ref().map(|n| n.connection().0)
    }

    /// Why the connection to the zone ended, once it has: the session's own
    /// sentence ("Disconnected (Timeout)"). None offline or while connected.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn lost(&self) -> Option<&str> {
        self.net.as_ref().and_then(|n| n.error.as_deref())
    }

    pub fn new_online(
        renderer: &mut Renderer,
        dir: &AssetDirs,
        mut net: Online,
        scale: u32,
        audio: Option<Audio>,
    ) -> Result<Self, String> {
        let (_, map_bytes) = net.map.clone().ok_or("no map")?;
        let settings = net.session.settings().cloned().ok_or("no settings")?;
        let green_seed = net.seeds.map_or(0, |s| s.0);
        let (mut world, objects) = arena_world(&map_bytes, &settings, green_seed);
        // Online the world counts the server's ticks, so doors and greens line up with
        // everyone else's.
        world.set_tick(net.session.server_ticks(net.now_ms()));
        world.player_count = Some(net.session.players().count() as u32);
        if let Some((_, door_seed, timestamp)) = net.seeds {
            world.sync_doors(door_seed, timestamp);
        }
        let me = net.session.me().cloned().ok_or("not in an arena")?;
        // Playing a replay you're a spectator; the recorder is one of the remote ships.
        let replay = net.is_replay();
        let me_id = if replay { REPLAY_VIEWER } else { me.pid as u16 };
        // Spawn where the arena says for your team.
        if let Some((center, radius)) = spawn_area(&settings, me.freq as u16) {
            world.spawn_center = center;
            world.spawn_radius = radius;
        }
        for p in net.session.players() {
            if (replay || p.pid != me.pid) && p.ship != SPECTATOR {
                world.add_remote_ship(p.pid as u16, p.ship, p.freq as u16);
            }
        }
        let own_ship = if replay { SPECTATOR } else { me.ship };
        add_own_ship(&mut world, me_id, own_ship, me.freq as u16);
        let level = oss_formats::Level::parse(&map_bytes).ok();
        let tileset = level
            .as_ref()
            .and_then(|l| l.tileset.as_ref())
            .map(|t| t.bytes.as_slice());
        let spectating = own_ship == SPECTATOR;
        // ASSS-style servers start everyone as a spectator and ignore the ship in the
        // arena request; ask for the one we want. The ship appears when the server
        // confirms with a ship change.
        let wanted = net.session.config().ship;
        if !replay && wanted != SPECTATOR && me.ship != wanted {
            net.session.set_ship(wanted);
        }
        if let Some(freq) = net.freq.filter(|&f| f != me.freq && !replay) {
            net.session.set_freq(freq);
        }
        let arena = net
            .session
            .config()
            .arena
            .clone()
            .unwrap_or_else(|| "(public)".into());
        net.flush();
        let files = std::mem::take(&mut net.files);
        // Anything the zone said while the connecting screen was up, which had
        // nowhere to show it.
        let early_chat = net.take_early_chat();
        // The zone's packs, granted during login, start on the first pump.
        net.game_started();
        let mut s = Self::build(
            renderer,
            dir,
            tileset,
            world,
            objects,
            me_id,
            scale,
            audio,
            Some(net),
        )?;
        s.wear_first_arena(files);
        // The first arena of the connection: packs hear `on_arena_enter`
        // here, and ones started later (the zone's, on the first pump) hear
        // it right after `on_load`. Later arenas go through `enter_arena`.
        s.packs_enter_arena();
        for ev in early_chat {
            if let SessionEvent::Chat {
                kind,
                pid,
                name,
                text,
                ..
            } = ev
            {
                s.chat_message(kind, pid, name, text);
            }
        }
        s.spectating = spectating;
        s.last_ship = [own_ship, wanted]
            .into_iter()
            .find(|&k| k != SPECTATOR)
            .unwrap_or(0);
        s.spec_cam = (8192.0, 8192.0);
        if s.is_replay() {
            s.message(
                "Playing a replay. Arrows move the camera, Ctrl follows the stat box selection.",
                color::GREEN,
            );
        } else {
            s.message(
                format!("Entered arena {arena}. Type to chat, Esc for the menu."),
                color::GREEN,
            );
            // Said here as well as in `?status`, because a session that quietly
            // fell back to VIE is exactly the thing a player should not have to
            // think to ask about.
            if let Some(line) = s.connection_line() {
                s.message(line, color::GREEN);
            }
        }
        Ok(s)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        renderer: &mut Renderer,
        dir: &AssetDirs,
        tileset: Option<&[u8]>,
        world: World,
        objects: Vec<MapObject>,
        me_id: u16,
        scale: u32,
        mut audio: Option<Audio>,
        net: Option<Online>,
    ) -> Result<Self, String> {
        if let Some(a) = audio.as_mut() {
            a.preload(SOUNDS);
        }
        let (art, atlas_size, atlas_pixels) = art::load(dir, tileset)?;
        let atlas = renderer.create_texture(atlas_size, atlas_size, &atlas_pixels);
        Ok(Self::assemble(
            dir, tileset, art, atlas, world, objects, me_id, scale, audio, net,
        ))
    }

    /// An offline game on the built-in map with the bundled graphics, and no
    /// renderer: the atlas is a handle to nothing. For tests that drive the
    /// game's own input path.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = AssetDirs::locate(&oss_assets::AssetSearch {
            dev_dir: Some(root.join("assets/classic")),
            ..Default::default()
        })
        .expect("the bundled assets");
        let level = crate::game::default_map::default_map();
        let level = oss_formats::Level::parse(&level).expect("the built-in map");
        let (map, objects) = TileMap::from_entries(level.tiles.iter().map(|t| (t.x, t.y, t.tile)));
        let mut world = World::new(map, ArenaSettings::sandbox(), 1);
        world.add_ship(0, 0, 0);
        let (art, _, _) = art::load(&dir, None).expect("the bundled graphics");
        let atlas = crate::gfx::TextureId::for_test(0);
        Self::assemble(&dir, None, art, atlas, world, objects, 0, 1, None, None)
    }

    /// The game, from its graphics already in the renderer's `atlas`.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        dir: &AssetDirs,
        tileset: Option<&[u8]>,
        art: art::Art,
        atlas: crate::gfx::TextureId,
        world: World,
        objects: Vec<MapObject>,
        me_id: u16,
        scale: u32,
        audio: Option<Audio>,
        net: Option<Online>,
    ) -> Self {
        // Turf flags sit on the map's flag tiles, numbered in file order.
        let flag_tiles = objects
            .iter()
            .filter(|o| o.id == oss_sim::tile::FLAG)
            .map(|o| (o.x as i32, o.y as i32))
            .collect();
        let mut s = Self {
            menu_spots: Vec::new(),
            link_spots: Vec::new(),
            log_spot: None,
            link_prompt: None,
            link_prompt_fresh: false,
            world,
            me_id,
            objects,
            art,
            atlas,
            asset_dirs: dir.clone(),
            tileset: tileset.map(<[u8]>::to_vec),
            radar: None,
            map_revision: 0,
            arena_change: false,
            personal_style_wait: None,
            hud_policy_zone: None,
            personal_style_waiting: false,
            personal_style_warned: false,
            statbox: StatBox::default(),
            statbox_moved: false,
            statbox_pick: None,
            statbox_corner: (0.0, 0.0),
            statbox_rect: None,
            statbox_layout: None,
            hud_layout: hud::Layout::default(),
            lvz: Lvz::default(),
            object_log: ObjectLog::default(),
            worn: std::collections::BTreeMap::new(),
            extra_lvz: Vec::new(),
            packs: Vec::new(),
            pack_sheets: std::collections::HashMap::new(),
            pack_sheets_changed: false,
            tried_visuals: std::collections::HashMap::new(),
            #[cfg(test)]
            test_starts: Vec::new(),
            #[cfg(test)]
            test_audio_stops: Vec::new(),
            rolls: super::roll::Rolls::default(),
            hidden_alive: std::collections::HashMap::new(),
            pack_host: Packs::default(),
            pack_reserved: packs::always_reserved(),
            pack_list: PackList::default(),
            personal_packs: Vec::new(),
            personal_dir: None,
            personal_store: None,
            arena_settings: None,
            banner_editor: None,
            hud_edit: Default::default(),
            settings_query: String::new(),
            pointer_at: None,
            pack_pending: Vec::new(),
            pack_batch: PackBatch::default(),
            packs_late: BTreeSet::new(),
            pack_watch: None,
            preview: None,
            preview_sheets_of: None,
            preview_pair: false,
            flags: Flags::new(flag_tiles),
            flag_deadline: None,
            dropped_for_silence: false,
            jitter_left: 0.0,
            balls: Balls::default(),
            attached_to: None,
            attachments: Default::default(),
            chat: ChatLog::default(),
            last_killed: None,
            last_killer: None,
            news: Vec::new(),
            news_open: false,
            news_scroll: 0,
            help_open: false,
            help_page: 0,
            help_count: 0,
            bindings: Default::default(),
            macros: Vec::new(),
            palette: Default::default(),
            ui_scale_extra: 0,
            view_cap_local: (0, 0),
            cosmetics: Default::default(),
            lighting_caps: Default::default(),
            display: Default::default(),
            display_changed: false,
            hud: Default::default(),
            hud_changed: false,
            banner_file: None,
            banner_due: false,
            banners: banner_seq::Banners::default(),
            own_banner: None,
            banner_to_save: None,
            own_banner_unsaved: false,
            banner_warning: None,
            banner_hold: banner_seq::DEFAULT_HOLD,
            pack_banners: std::collections::HashMap::new(),
            own_seq_wait: false,
            own_seq_due: None,
            own_seq_sent: false,
            banner_cut_noted: false,
            keys_taken: Vec::new(),
            chat_filters: chat::Filters::default(),
            centre_note: None,
            ticker: Default::default(),
            tips: Vec::new(),
            lit_by: None,
            lit_wanted: None,
            sheets_wanted: Vec::new(),
            sheets_reported: std::collections::HashSet::new(),
            world_view: (0.0, 0.0),
            world_inside: None,
            crowned: Default::default(),
            crown_deadline: None,
            ball_rules: net
                .as_ref()
                .and_then(|n| n.session.settings())
                .map(|cs| BallRules::from_arena(&ArenaSettings::from_client_settings(cs)))
                .unwrap_or_default(),
            screen_refs: [(0.0, 0.0); 12],
            radar_line: String::new(),
            clock_sync: clock::ClockSync::default(),
            clock_log: clock::ClockLog::default(),
            brick_count: 0,
            last: Instant::now(),
            acc: Duration::ZERO,
            hidden: false,
            behind: false,
            catch_up_ms: None,
            after_catch_up: Vec::new(),
            after_catch_up_at: (0, 0),
            placing_held: false,
            clock: 0.0,
            effects: Vec::new(),
            menu: false,
            fps_view: Default::default(),
            net_graph: Default::default(),
            playout: Default::default(),
            arena_list: None,
            last_ship: 0,
            big_radar: false,
            pacing: pacing::Pacing::default(),
            tick_edges: TickEdges::default(),
            leaving: false,
            leave: false,
            open_settings: false,
            screenshot_request: false,
            scale: scale.max(1),
            audio,
            net,
            spectating: false,
            spec_cam: (8192.0, 8192.0),
            spec_follow: None,
            spec_xradar: false,
            aim_bot: false,
            scripted: Vec::new(),
        };
        if s.me().is_alive() {
            s.spawn_warp_effect();
        }
        s
    }

    pub(super) fn me_index(&self) -> usize {
        self.world.ship_index(self.me_id).unwrap_or(0)
    }

    pub(super) fn me(&self) -> &Ship {
        &self.world.ships[self.me_index()]
    }

    /// Settings that arrive in play (a zone sends its settings again after a
    /// shop buy that changes the ship, say) replace the arena's settings at
    /// once, so every setting the ship reads as it flies (its radius, what a
    /// weapon costs, delays) takes effect as soon as they arrive. The five
    /// stats the ship was built with (maximum energy, recharge, rotation,
    /// thrust and speed) are raised here: each below the new initial value
    /// for its ship type rises to it, within the type's maximum. None is
    /// lowered, current energy is left as it is, and prizes, items and
    /// position are kept. A lowered initial or maximum of those stats, and
    /// new initial guns, bombs or items, wait for the next spawn or ship
    /// reset, which build the ship from the new settings in full. This follows
    /// nullspace's handling of the same packet, as the nearest available
    /// reference (oss-client#705). A spectator (or a replay's viewer), whose
    /// own ship is only a placeholder, is left alone.
    fn raise_to_settings(&mut self) {
        if self.spectating {
            return;
        }
        let Some(i) = self.world.ship_index(self.me_id) else {
            return;
        };
        let kind = self.world.ships[i].kind;
        let new = oss_sim::ShipStats::initial(&self.world.settings.ships[kind as usize % 8]);
        let stats = &mut self.world.ships[i].stats;
        stats.rotation = stats.rotation.max(new.rotation);
        stats.thrust = stats.thrust.max(new.thrust);
        stats.speed = stats.speed.max(new.speed);
        stats.recharge = stats.recharge.max(new.recharge);
        stats.max_energy = stats.max_energy.max(new.max_energy);
    }

    /// Keeps a ready pack's banners for form-2 sequences, and draws them for
    /// players who already wear one.
    fn add_pack_banners(&mut self, pack: &oss_session::pack::Pack, pack_idx: u16) {
        let banners = pack.banners();
        if banners.is_empty() {
            return;
        }
        self.pack_banners.insert(pack_idx, banners);
        let wearing: Vec<i16> = self
            .net
            .as_ref()
            .map(|n| {
                n.session
                    .players()
                    .map(|p| p.pid)
                    .filter(|&pid| {
                        matches!(
                            n.session.banner_seq(pid),
                            Some(oss_proto::ext::banners::Shown::Pack { pack_idx: i, .. })
                                if u16::from(*i) == pack_idx
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        for pid in wearing {
            self.refresh_banner(pid);
        }
    }

    /// Decodes a ready pack's usable ship sheets for the atlas (spec page
    /// `ship-visual`). An invalid sheet, or one whose image can't be read, is
    /// left out, and players drawn with it get the stock ship.
    fn add_pack_sheets(&mut self, pack: &oss_session::pack::Pack, pack_idx: u16) {
        let sheets = pack.ship_sheets();
        for i in &sheets.invalid {
            log::warn!(
                "pack {}: [[ship_sheet]] number {} is invalid; drawn stock",
                pack.manifest.pack_id,
                i + 1
            );
        }
        for sheet in sheets.valid {
            let Some(data) = pack.files.get(&sheet.asset) else {
                continue;
            };
            match oss_assets::decode_image(data) {
                Ok(image)
                    if image.width == sheet.frame_width * 10
                        && image.height == sheet.frame_height * 4 =>
                {
                    let roll = sheet.roll_asset.as_ref().and_then(|path| {
                        match pack.files.get(path).map(|d| oss_assets::decode_image(d)) {
                            Some(Ok(roll))
                                if roll.width == sheet.frame_width * 10
                                    && roll.height == sheet.frame_height * 40 =>
                            {
                                Some(roll)
                            }
                            _ => {
                                log::warn!(
                                    "pack {}: roll image {path} can't be used; drawn level",
                                    pack.manifest.pack_id
                                );
                                None
                            }
                        }
                    });
                    self.pack_sheets.insert(
                        (pack_idx, sheet.id),
                        art::PackSheet {
                            image,
                            frame_width: sheet.frame_width,
                            frame_height: sheet.frame_height,
                            roll,
                            skin: sheet.skin.clone(),
                        },
                    );
                    self.pack_sheets_changed = true;
                }
                Ok(_) => log::warn!(
                    "pack {}: {} is not the size its header says; drawn stock",
                    pack.manifest.pack_id,
                    sheet.asset
                ),
                Err(e) => log::warn!(
                    "pack {}: {} can't be read ({e}); drawn stock",
                    pack.manifest.pack_id,
                    sheet.asset
                ),
            }
        }
    }

    /// The `SHIP_VISUAL` that applies to player `id` now, if any.
    fn ship_visual(&self, id: u16) -> Option<oss_proto::ext::ShipVisual> {
        if let Some(v) = self.tried_visuals.get(&id) {
            return Some(*v);
        }
        self.net.as_ref()?.session.ship_visual(id as i16)
    }

    /// The radius in pixels of player `id`'s ship, a `kind`: its
    /// `SHIP_VISUAL`'s, else the arena's.
    pub(super) fn ship_radius(&self, id: u16, kind: u8) -> i32 {
        match self.ship_visual(id) {
            Some(v) if v.radius_px != 0 && v.ship_kind == kind => i32::from(v.radius_px),
            _ => self.world.settings.ships[kind as usize % 8].radius_pixels(),
        }
    }

    /// The frame to draw player `id`'s ship with, a `kind` facing `direction`
    /// and rolled `roll` steps (0 for level): its `SHIP_VISUAL`'s pack sheet
    /// if that is loaded and drawn (spec page `ship-visual`, "Drawing a
    /// skin": with the stock radius only a skin for `kind`, and no skins with
    /// the stock-ships option), else the stock (or LVZ) sheet. A sheet
    /// without roll frames draws level.
    pub(super) fn ship_frame(
        &self,
        id: u16,
        kind: u8,
        direction: u8,
        roll: i8,
    ) -> crate::gfx::Region {
        let stock_radius = self.world.settings.ships[kind as usize % 8].radius_pixels();
        self.ship_visual(id)
            .filter(|v| v.ship_kind == kind)
            .and_then(|v| v.sprite)
            .filter(|sp| {
                let sheet = self
                    .pack_sheets
                    .get(&(sp.sheet_pack_idx, sp.sprite_id))
                    .map(|s| s.skin.as_deref());
                oss_session::pack::draws_sheet(
                    kind,
                    self.ship_radius(id, kind),
                    stock_radius,
                    sheet,
                    self.cosmetics.hidden,
                )
            })
            .and_then(|sp| {
                self.art
                    .pack_ship_rolled(sp.sheet_pack_idx, sp.sprite_id, direction, roll)
            })
            .unwrap_or_else(|| self.art.ship_rolled(kind, direction, roll))
    }

    /// The roll step player `id`'s ship is drawn with now.
    pub(super) fn ship_roll(&self, id: u16) -> i8 {
        self.rolls.step(id)
    }

    /// "name(bounty)" for another player's ship, online; `None` while Esc+F3
    /// has the name tags off, so neither the view nor a pack sees one.
    pub(super) fn player_label(&self, id: u16) -> Option<String> {
        if !self.display.name_tags {
            return None;
        }
        let p = self.net.as_ref()?.session.player(id as i16)?;
        let bounty = self
            .world
            .ship_index(id)
            .map(|i| self.world.ships[i].bounty)
            .unwrap_or(0);
        let crown = if self.crowned.contains(&id) { "^" } else { "" };
        Some(format!("{crown}{}({bounty})", p.name))
    }

    pub(super) fn online(&self) -> bool {
        self.net.is_some()
    }

    /// Frames drawn a second.
    pub(super) fn fps(&self) -> f32 {
        self.pacing.latest().draws_per_sec
    }

    /// Updates and draws a second, and the longest waits between them.
    pub(super) fn pacing(&self) -> pacing::PacingFigures {
        self.pacing.latest()
    }

    /// The round trip to the zone, online and not in a replay, once one has
    /// been measured.
    ///
    /// Taken from the clock-sync exchange: the client asks the zone for its
    /// time and times the answer, which is a real request and reply, to 10 ms.
    /// Not from the connection's smoothed estimate, which starts at an assumed
    /// 200 ms and moves an eighth of the way per acknowledged reliable packet,
    /// so a few seconds in it read 279 ms against a zone on the same machine.
    pub(super) fn ping_ms(&self) -> Option<u64> {
        let net = self.net.as_ref().filter(|n| !n.is_replay())?;
        clock_sync_ping(&net.session)
    }

    /// The net graph, online and not in a replay.
    pub(super) fn net_graph(&self) -> Option<&super::netgraph::NetGraph> {
        self.net.as_ref().filter(|n| !n.is_replay())?;
        Some(&self.net_graph)
    }

    /// Camera centre (game pixels) for the current frame.
    fn camera(&self, alpha: f32) -> (f32, f32) {
        if self.spectating {
            if let Some(ship) = self.followed() {
                return view::lerp_pos(ship.prev_pos, ship.pos, alpha);
            }
            return self.spec_cam;
        }
        let me = self.me();
        let (x, y) = view::lerp_pos(me.prev_pos, me.pos, alpha);
        let (dx, dy) = self.jitter();
        (x + dx, y + dy)
    }

    /// `Bomb:JitterTime` screen shake: as in nullspace, up to 2 tiles, fading over
    /// the jitter time.
    fn jitter(&self) -> (f32, f32) {
        let total = self.jitter_time();
        if self.jitter_left <= 0.0 || total <= 0.0 {
            return (0.0, 0.0);
        }
        let strength = self.jitter_left / total;
        let reach = total.min(2.0) * 16.0 * strength;
        let t = self.world.tick as f32;
        ((t * 0.75).sin() * reach, (t * 0.63).sin() * reach)
    }

    /// `Bomb:JitterTime` in seconds (0 offline).
    fn jitter_time(&self) -> f32 {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .map_or(0.0, |cs| cs.jitter_time().max(0) as f32 / 100.0)
    }

    /// Moves your team's spawn area for `freq` (see [`spawn_area`]).
    fn place_spawn(&mut self, freq: u16) {
        let area = self
            .net
            .as_ref()
            .and_then(|n| n.session.settings())
            .and_then(|cs| spawn_area(cs, freq));
        (self.world.spawn_center, self.world.spawn_radius) = area.unwrap_or((
            (512, 512),
            self.world.settings.warp_radius_limit.clamp(3, 512) as i32,
        ));
    }

    /// The artwork this screen draws with, for a window drawn over it (the
    /// settings).
    pub fn artwork(&self) -> (&Art, TextureId) {
        (&self.art, self.atlas)
    }

    /// The window got the focus back: `Misc:ActivateAppShutdownTime` shuts your
    /// engine down for a moment, so switching back in can't be used to dodge.
    pub fn refocused(&mut self) {
        let Some(ticks) = self
            .net
            .as_ref()
            .and_then(|n| n.session.settings())
            .map(|s| s.activate_app_shutdown_time())
            .filter(|t| *t > 0)
        else {
            return;
        };
        if self.spectating || !self.me().is_alive() {
            return;
        }
        let i = self.me_index();
        let until = self.world.tick.wrapping_add(ticks as u32);
        let ship = &mut self.world.ships[i];
        // Keep a longer shutdown (an EMP hit) if one is running.
        ship.shutdown_end_tick = oss_sim::ship::later(ship.shutdown_end_tick, until);
    }

    /// `Spectator:NoXRadar`: spectators may not use X-radar (allowed offline).
    fn spec_xradar_allowed(&self) -> bool {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .is_none_or(|s| s.no_xradar() == 0)
    }

    /// Spectators toggle X-radar with the X-radar key, as in Continuum.
    fn toggle_spec_xradar(&mut self) {
        if !self.spec_xradar_allowed() {
            self.spec_xradar = false;
            self.message("Spectators can't use X-radar in this arena.", color::YELLOW);
            return;
        }
        self.spec_xradar = !self.spec_xradar;
        self.sound(if self.spec_xradar { "xradar" } else { "off" }, 0.8, None);
    }

    /// Whether you see cloaked and stealthed ships: your ship's X-radar, or a
    /// spectator's.
    pub(super) fn xradar(&self) -> bool {
        if self.spectating {
            self.spec_xradar && self.spec_xradar_allowed()
        } else {
            self.me().is_on(toggle::XRADAR)
        }
    }

    /// The ship being followed while spectating, if it's in play.
    fn followed(&self) -> Option<&Ship> {
        let id = self.spec_follow?;
        self.world
            .ships
            .iter()
            .find(|s| s.id == id && s.id != self.me_id)
    }

    /// Starts (or with `None`, stops) following a player while spectating. Only
    /// players in a ship can be followed; the server is asked for their extra data.
    fn follow(&mut self, pid: Option<u16>) {
        let pid = pid.filter(|&p| p != self.me_id && self.world.ship_index(p).is_some());
        if pid == self.spec_follow {
            return;
        }
        if pid.is_none()
            && let Some(ship) = self.followed()
        {
            // Carry on from where the followed ship was.
            self.spec_cam = ship.pos.to_f32();
        }
        self.spec_follow = pid;
        if let Some(net) = self.net.as_mut() {
            net.session.spectate(pid.map_or(-1, |p| p as i16));
            net.flush();
        }
    }

    pub fn message(&mut self, text: impl Into<String>, color: u32) {
        let text = text.into();
        log::debug!("message: {text}");
        self.chat.push(Message::local(text, color));
    }

    /// Adds a chat line that arrived (or was echoed) as chat type `kind`.
    fn chat_message(
        &mut self,
        kind: u8,
        pid: i16,
        sender: Option<String>,
        text: impl Into<String>,
    ) {
        let text = text.into();
        log::debug!("message: {text}");
        self.chat
            .push(Message::received(kind, sender, text).by_player(pid));
    }

    /// Sends your banner to the zone: the one the editor saved, while that
    /// isn't in the file yet, or else your banner's file (`[profile]
    /// banner`), matched to the game's colours. `Ok(false)` when it waits
    /// for you to be a spectator ([`Sandbox::offer_banner`]). The error says
    /// why not, in a sentence for the player.
    pub(super) fn send_banner(&mut self) -> Result<bool, String> {
        if self.own_banner_unsaved
            && let Some(own) = self.own_banner.clone()
        {
            return self.offer_banner(own);
        }
        let own = self.load_banner_file()?;
        self.offer_banner(own)
    }

    /// Your banner's file (`[profile] banner`), matched to the game's
    /// colours, or why it can't be read, in a sentence for the player.
    pub(super) fn load_banner_file(&self) -> Result<banner_seq::Sequence, String> {
        let path = self.banner_file.as_deref().ok_or(
            "No banner is set: put a 12x8 picture's file, or a strip of up to 16 of \
             them for an animated one, in the settings file, [profile] banner",
        )?;
        let palette = self
            .art
            .banner_palette
            .as_deref()
            .ok_or("The game's colours (tiles.bm2) are missing, so no banner can be made")?;
        super::banner_profile::load(path, palette, self.banner_hold)
    }

    /// `own` against the art rules for this zone: the refusal, in a
    /// sentence for the player.
    pub(super) fn check_banner(&self, own: &banner_seq::Sequence) -> Result<(), String> {
        let palette = self
            .art
            .banner_palette
            .as_deref()
            .ok_or("The game's colours (tiles.bm2) are missing, so no banner can be made")?;
        let max_frames = self
            .net
            .as_ref()
            .and_then(|n| n.session.banner_options())
            .map_or(banner_seq::MAX_FRAMES, |o| usize::from(o.max_frames));
        super::banner_editor::check_for_zone(own, palette, max_frames)
            .map(|_| ())
            .map_err(|fault| format!("Your banner wasn't sent. {}", fault.text))
    }

    /// Makes `own` your banner and sends it to the zone, once it passes the
    /// art rules for this zone (a flashing banner is refused, with the
    /// reason). A zone with animated banners gets the sequence once its own
    /// copy has had time to arrive; any other gets frame 0 as the classic
    /// banner, now if you are a spectator, or else (`Ok(false)`) when you
    /// next are one, since a zone refuses it from a player in a ship.
    fn offer_banner(&mut self, own: banner_seq::Sequence) -> Result<bool, String> {
        self.check_banner(&own)?;
        let net = self
            .net
            .as_mut()
            .filter(|n| !n.is_replay())
            .ok_or("A banner goes to a zone, and there is none here")?;
        let now = if net.session.animated_banners() {
            // The whole sequence goes as BANNER_SEQ_SET, once the zone's own
            // copy has had time to arrive. Not C2S 0x19 as well: a zone
            // takes that as a still banner in place of the sequence.
            self.own_seq_wait = true;
            true
        } else if self.spectating {
            // Frame 0 is the classic banner, which every zone takes.
            net.session.set_banner(&own.frames[0]);
            true
        } else {
            self.banner_due = true;
            false
        };
        self.own_banner = Some(own);
        Ok(now)
    }

    /// A new arena: your banner goes to it ([`Sandbox::send_banner_if_due`])
    /// if you have one, in the file or from the editor.
    fn banner_for_new_arena(&mut self) {
        self.banner_due = self.banner_file.is_some() || self.own_banner_unsaved;
        self.send_banner_if_due();
    }

    /// Sends your banner to this arena if it has not had it and you are a
    /// spectator: a zone refuses a banner from a player in a ship, so one
    /// who enters in a ship sends it on first going to spectator. Tried once
    /// an arena; a failure goes to the log (the editor's L says it to the
    /// player).
    pub(super) fn send_banner_if_due(&mut self) {
        if !self.banner_due || !self.spectating {
            return;
        }
        self.banner_due = false;
        if let Err(e) = self.send_banner() {
            log::warn!("banner not sent: {e}");
        }
    }

    /// How long after entering an arena (or choosing a banner) your sequence
    /// waits for the zone's copy before it is offered: the zone sends the
    /// arena's sequences, nearest players first, at up to 8 KiB a second.
    const OWN_BANNER_WAIT_MS: u32 = 3000;

    /// Draws `pid`'s banner from what the zone sent for them (`BANNER_SEQ`):
    /// their sequence, a pack's banner, or (form 0, or a pack banner while
    /// cosmetics are hidden or the pack is not here) their classic banner.
    fn refresh_banner(&mut self, pid: i16) {
        let shown = self.net.as_ref().and_then(|n| n.session.banner_seq(pid));
        let seq = banner_seq::resolve(shown, self.cosmetics.hidden, |idx, id| {
            self.pack_banners
                .get(&idx)
                .and_then(|b| b.get(&id))
                .map(|b| (b.hold, b.frames.as_slice()))
        });
        self.banners.set(pid, seq);
    }

    /// [`Sandbox::refresh_banner`] for every player in the arena and every
    /// banner drawn, as when "Show cosmetics" changes and pack banners show
    /// or hide.
    pub(super) fn refresh_banners(&mut self) {
        let mut pids: BTreeSet<i16> = self.banners.pids().collect();
        if let Some(n) = self.net.as_ref() {
            pids.extend(n.session.players().map(|p| p.pid));
        }
        for pid in pids {
            self.refresh_banner(pid);
        }
    }

    /// Offers your sequence to the zone unless it already holds it (spec page
    /// `banners`, "A player's own sequence in other zones"): its copy is your
    /// sequence, or your sequence cut to its `MaxFrames`, or you wear one of
    /// its banners. Where the zone sends no sequences (its options say not
    /// animated), frame 0 goes as the classic banner (C2S `0x19`) instead, as
    /// to a zone without the capability.
    fn offer_own_banner(&mut self) {
        let me = self.me_id as i16;
        let (Some(own), Some(net)) = (self.own_banner.as_ref(), self.net.as_mut()) else {
            return;
        };
        if !net.session.animated_banners() {
            return;
        }
        if net.session.banner_options().is_some_and(|o| !o.animated) {
            net.session.set_banner(&own.frames[0]);
            return;
        }
        if !self.own_seq_sent
            && banner_seq::should_offer(
                own,
                net.session.banner_seq(me),
                net.session.banner_options(),
            )
            && net.session.set_banner_seq(own.hold, &own.frames)
        {
            self.own_seq_sent = true;
        }
    }

    /// The zone's copy of your sequence came back: if it is cut short, tells
    /// you once in this zone. Your full sequence is kept for other zones.
    fn note_own_banner_cut(&mut self) {
        if self.banner_cut_noted {
            return;
        }
        let me = self.me_id as i16;
        let (Some(own), Some(net)) = (self.own_banner.as_ref(), self.net.as_ref()) else {
            return;
        };
        if let Some(n) = banner_seq::cut_to(own, net.session.banner_seq(me)) {
            self.banner_cut_noted = true;
            self.message(
                format!("This zone shows the first {n} frames of your banner."),
                color::YELLOW,
            );
        }
    }

    /// A chat line from the zone. Packs hear every line; the filters
    /// (`?ignore`, Esc+I) decide only what this player sees, and an ignored
    /// player's private does not become the one `::` answers.
    pub(super) fn receive_chat(&mut self, kind: u8, pid: i16, name: Option<String>, text: String) {
        self.pack_chat(kind, pid, &text);
        let from_me = pid == self.viewer_pid();
        if self.chat_filters.hides(
            kind,
            name.as_deref(),
            &text,
            from_me,
            self.display.ignore_macros,
        ) {
            return;
        }
        if let Some(from) = chat::private_sender(kind, name.as_deref(), &text) {
            self.chat.saw_private(&from);
        }
        self.chat_message(kind, pid, name, text);
    }

    /// A "killed by" line, where `?kill` has put them: the chat area, the
    /// middle of the screen for a few seconds, or nowhere.
    fn kill_notice(&mut self, text: String, colour: u32) {
        match self.display.kill_messages {
            crate::config::KillMessages::Chat => self.message(text, colour),
            crate::config::KillMessages::Center => {
                self.centre_note = Some((text, colour, self.clock + CENTRE_NOTE_SECS));
            }
            crate::config::KillMessages::Off => {}
        }
    }

    /// The HUD's classic slots on `ui` (see [`hud::classic`]), and the top
    /// of the chat log, LVZ reference 7.
    pub(super) fn classic_hud(&self, ui: &Canvas) -> (slots::Classic, f32) {
        let chat_top = ui.view_h - 16.0 - self.chat.visible_rows(ui.view_h, false) as f32 * 12.0;
        let cols = chat_width(ui, hud::radar_shown(self));
        (
            hud::classic(self, ui, self.statbox_rect, chat_top, cols),
            chat_top,
        )
    }

    /// What the HUD's slots are laid out from besides their classic rects:
    /// the arena's `HUD_POLICY`, the player's pins and "Let packs change my
    /// HUD", and the packs' requests and panels on the slot board.
    pub(super) fn hud_state(&self) -> slots::State {
        let board = self.pack_host.hud_board().state();
        slots::State {
            pack_slots: self
                .net
                .as_ref()
                .and_then(|n| n.session.hud_policy())
                .map(|p| p.pack_slots),
            packs_on: self.hud.packs_on,
            pins: self.hud_edit.pins(&self.hud.pins).clone(),
            claims: board.claims,
            panels: board.panels,
            // Pack panels the client places keep clear of the boxes.
            margin: if self.hud.boxed {
                hud::BOX_PAD + hud::BOX_GAP
            } else {
                0
            },
        }
    }

    /// Lays the HUD out from `classic`, telling the packs' slot board the
    /// client's side first, so what packs read with `ui.slot` is what is
    /// drawn. With Boxed HUD on, the client's default places are the boxed
    /// ones ([`hud::boxed`]), and packs read those.
    pub(super) fn lay_out_hud(&mut self, classic: slots::Classic) {
        let state = self.hud_state();
        let placed = if self.hud.boxed {
            hud::boxed(&classic, &state)
        } else {
            classic
        };
        self.pack_host.hud_board().set_view(placed, &state);
        self.hud_layout = hud::Layout::placed(classic, placed, &state);
    }

    /// The client's box under each shown pack panel with `frame = "box"`,
    /// beneath what the pack draws there: the background and border of its
    /// other boxes, the border 2 inside the panel's rect.
    fn draw_panel_frames(&self, c: &Canvas, r: &mut dyn Quads) {
        let Some(resolved) = &self.hud_layout.resolved else {
            return;
        };
        for (_, p) in &resolved.panels {
            if p.shown && p.boxed {
                let q = p.rect;
                // `panel` draws its border plies 1 to 3 outside the rect it
                // is given: inset by 3, the outermost is on the panel's edge.
                let (x, y) = (q.x as f32 + 3.0, q.y as f32 + 3.0);
                let (w, h) = ((q.w - 6).max(0) as f32, (q.h - 6).max(0) as f32);
                c.panel(r, x, y, w, h);
            }
        }
    }

    /// The kill notice in the middle of the screen, while it lasts: above
    /// the ship, clear of it.
    fn draw_centre_note(&mut self, c: &Canvas, r: &mut dyn Quads) {
        match &self.centre_note {
            Some((text, colour, until)) if self.clock < *until => {
                if self.hud_layout.drawn(Slot::CentreNote) {
                    let r = &mut self.hud_layout.scaled(Slot::CentreNote, c, r);
                    let (dx, dy) = self.hud_layout.offset(Slot::CentreNote);
                    let (x, y) = (c.view_w / 2.0 + dx, c.view_h / 2.0 - 60.0 + dy);
                    c.text_center(r, x, y, *colour, text);
                }
            }
            Some(_) => self.centre_note = None,
            None => {}
        }
    }

    fn spawn_warp_effect(&mut self) {
        let (x, y) = self.me().pos.to_f32();
        self.effect(EffectKind::Warp, x, y);
        self.sound("warp", 1.0, None);
    }

    fn effect(&mut self, kind: EffectKind, x: f32, y: f32) {
        self.effects.push(Effect {
            kind,
            x,
            y,
            start: self.clock,
        });
    }

    /// Plays a sound; with a position it is attenuated and panned relative to you.
    fn sound(&mut self, name: &str, gain: f32, at: Option<Pos>) {
        let (mut gain, mut pan) = (gain, 0.0);
        if let Some(p) = at {
            let (x, y) = p.to_f32();
            let (mx, my) = self.camera(0.0);
            let (dx, dy) = (x - mx, y - my);
            gain *= (1.0 - (dx * dx + dy * dy).sqrt() / HEARING_RANGE).max(0.0);
            pan = (dx / 600.0).clamp(-0.8, 0.8);
        }
        if let Some(a) = self.audio.as_mut() {
            a.play(name, gain, pan);
        }
    }

    /// The window can or can't be seen (`WindowEvent::Occluded`). Hidden, the
    /// ship gets no keys (a hidden browser tab gets no key-ups, so a key held
    /// when it went would hold on), and each frame runs all the real time
    /// since the last ([`HIDDEN_MAX_TICKS_PER_FRAME`]).
    pub fn set_hidden(&mut self, hidden: bool) {
        // The first frame seen again still runs the whole gap since the last
        // hidden one: cut to a seen frame's 250 ms, it would skip the rest.
        if self.hidden && !hidden {
            self.behind = true;
        }
        self.hidden = hidden;
    }

    /// Whether this frame catches up in full: hidden, or still behind from
    /// when it was.
    fn catching_up(&self) -> bool {
        self.hidden || self.behind
    }

    /// Handles UI keys, the network and advances the simulation to the current time.
    pub fn update(&mut self, input: &mut InputState) {
        self.update_at(input, Instant::now());
    }

    /// [`Sandbox::update`] at `now`: tests drive frames with gaps of their own.
    fn update_at(&mut self, input: &mut InputState, now: Instant) {
        let gap = now.saturating_duration_since(self.last);
        let catching_up = self.catching_up();
        let dt = if catching_up {
            gap
        } else {
            gap.min(LONGEST_FRAME)
        };
        self.last = now;
        self.clock += dt.as_secs_f32();
        if let Some(line) = self.pacing.updated(now) {
            // In the browser's console too, where a player can copy it from.
            let level = if cfg!(target_arch = "wasm32") {
                log::Level::Info
            } else {
                log::Level::Debug
            };
            log::log!(level, "{line}");
        }
        while self.scripted.last().is_some_and(|(t, _)| self.clock >= *t) {
            if let Some((_, line)) = self.scripted.pop() {
                log::info!("--send: {line}");
                self.send_chat_line(&line);
            }
        }

        // A pack's field may have taken focus as the last frame drew, after
        // the key table last heard whether the player is typing.
        if self.pack_host.field_focused() {
            input.retract_typed_edges();
        }
        let mut edges = input.take_edges();
        let mods = (input.shift(), input.ctrl());
        // With nothing on the chat line a key the game uses is the game's, so its
        // character is dropped; once the line has something on it the same key types
        // (nullspace `OnCharacter`). The key that typed each character rides on the
        // same keystroke all the way from the window event, so this holds on any
        // keyboard layout — and only the character goes, never the key, so a key
        // that is both still does its other job. A pack's focused text field
        // types the same way, so a letter the player has bound still reaches it.
        let typing = self.typing();
        let strokes: Vec<Stroke> = input
            .take_strokes()
            .into_iter()
            .map(|mut s| {
                let game_key = s.key.is_some_and(|k| {
                    input.key_is_bound(k, mods.0, mods.1) || self.is_macro_key(k, mods)
                });
                if !typing && game_key {
                    s.text = None;
                }
                s
            })
            .collect();
        self.update_pack_reserved(input);
        self.follow_personal_style_policy();
        for pack in std::mem::take(&mut self.pack_pending) {
            let id = &pack.manifest.pack_id;
            // The list may have changed its mind since the pack was queued:
            // a `--pack` style stops when the zone it connects to has
            // another pick (and may start again when it picks it).
            if self.pack_list.is_off(id) {
                self.count_off(id);
            } else if !self.pack_host.is_running(id) {
                self.start_pack(&pack, LOCAL_PACK_IDX);
            }
            self.count_started(id);
        }
        self.say_packs_loaded();
        self.poll_pack_watch();
        self.poll_preview();
        // Esc while a pack holds the key capture closes the pack's menu, not
        // the game's.
        // So does Esc in a pack's focused text field: it gives focus back.
        let captured = self.pack_host.capture_held() || self.pack_host.field_focused();
        if captured
            && strokes
                .iter()
                .any(|s| s.first_press() == Some(KeyCode::Escape))
        {
            edges.retain(|e| *e != Action::Menu);
        }
        let strokes = self.route_pack_keys(strokes);
        // The pad's Start or B puts the HUD menu or its editor away, as Esc
        // does, so a player with only a pad is never stuck in them.
        let pads = input.take_pad_presses();
        let closers: Vec<PadButton> = pads
            .iter()
            .copied()
            .filter(|b| matches!(b, PadButton::Start | PadButton::East))
            .collect();
        if self.hud_edit.open() && !closers.is_empty() {
            self.hud_edit_input(&[Stroke::press(KeyCode::Escape)], false);
            edges.clear();
            // Still held as the menu goes: each is the menu's until let go,
            // so B that closed it (with Start, or alone) drops no bomb on
            // the next tick.
            for b in closers {
                input.take_pad_button(b);
            }
        }
        self.ui_input(&mut edges, &strokes, mods);
        for key in std::mem::take(&mut self.keys_taken) {
            input.take_key(key);
        }
        // While the menu is up the keys that type are the menu's, so they must
        // not fly the ship -- but the ones that type nothing still do: the
        // arrows, Shift, Ctrl, Tab and the rest. Continuum's own change log:
        // "Message history (ESC) displays more chat, and you can fly while it
        // is on". The chat line's rule already draws exactly that line between
        // the two kinds of key, so the menu borrows it.
        input.set_typing(self.menu || self.typing() || self.pack_host.capture_held());
        input.set_editing(self.pack_host.edit_capture_held());
        // The help and the ticker show the player's own keys, so they read the
        // live table. Copied only while one of them is on, the only time
        // anything looks at it.
        if self.ticker_shown() {
            self.ticker.advance(dt.as_secs_f32());
        }
        if (self.help_open || self.display.help_ticker) && self.bindings != input.bindings {
            self.bindings.clone_from(&input.bindings);
            // The ticker's tips are built again from the new keys.
            self.tips.clear();
        }
        self.big_radar = !self.menu && input.action_held(Action::BigRadar);
        if self.spectating
            && !self.menu
            && self.chat.input.is_empty()
            && edges.contains(&Action::XRadar)
        {
            self.toggle_spec_xradar();
        }
        if self.spectating && self.chat.input.is_empty() {
            let step = SPEC_SPEED * dt.as_secs_f32() * if input.shift() { 3.0 } else { 1.0 };
            let (dx, dy) = (
                input.action_held(Action::Right) as i32 as f32
                    - input.action_held(Action::Left) as i32 as f32,
                input.action_held(Action::Backward) as i32 as f32
                    - input.action_held(Action::Forward) as i32 as f32,
            );
            if dx != 0.0 || dy != 0.0 {
                // Moving the camera stops following.
                self.follow(None);
                self.spec_cam.0 = (self.spec_cam.0 + dx * step).clamp(0.0, 16384.0);
                self.spec_cam.1 = (self.spec_cam.1 + dy * step).clamp(0.0, 16384.0);
            } else if input.action_held(Action::Gun) || input.action_held(Action::Bomb) {
                // As in Continuum: fire follows the player selected in the stat box.
                let target = self.statbox.selected().map(|p| p as u16);
                if target.is_some() && target != self.spec_follow {
                    self.follow(target);
                }
            }
        }
        if !self.spectating && self.spec_follow.is_some() {
            self.spec_follow = None;
        }
        // --attach: once you're both in ships.
        let host = self.net.as_ref().and_then(|n| {
            let name = n.attach.as_ref()?;
            n.session
                .players()
                .find(|p| p.name.eq_ignore_ascii_case(name) && p.ship != SPECTATOR)
                .map(|p| p.pid)
        });
        if !self.spectating
            && self.me().is_alive()
            && let Some(pid) = host
            && let Some(n) = self.net.as_mut()
        {
            n.attach = None;
            n.session.attach(pid);
            n.flush();
        }
        // --follow: once that player is in a ship.
        let wanted = self.net.as_ref().and_then(|n| {
            let name = n.follow.as_ref()?;
            n.session
                .players()
                .find(|p| p.name.eq_ignore_ascii_case(name) && p.ship != SPECTATOR)
                .map(|p| p.pid as u16)
        });
        if self.spectating
            && let Some(pid) = wanted
        {
            if let Some(n) = self.net.as_mut() {
                n.follow = None;
            }
            self.follow(Some(pid));
        }
        match self.followed().map(|s| s.pos.to_f32()) {
            // The server sends what's near your (camera) position, so keep it on them.
            Some(at) => self.spec_cam = at,
            // They left or went to spectator mode.
            None if self.spec_follow.is_some() => self.spec_follow = None,
            None => {}
        }

        self.pump_network();
        self.tick_packs(dt.as_secs_f32());

        if self.leaving && self.can_leave() {
            self.leave = true;
        }
        // What the screens above left of this update's one-shot keys is the
        // ship's, for the next tick, which may not come in this update: one
        // comes every 10 ms, and updates run more often than that.
        self.tick_edges.carry(edges);
        self.acc += dt;
        // The correction works off a share of each frame's time: a frame of a
        // minute, caught up, counts as the longest seen one, not a minute.
        self.sync_clock(dt.min(LONGEST_FRAME));
        let mut ticks = 0;
        let max_ticks = if catching_up {
            HIDDEN_MAX_TICKS_PER_FRAME
        } else {
            MAX_TICKS_PER_FRAME
        };
        let mut report_events = Vec::new();
        while self.acc >= TICK {
            if catching_up && let Some(end) = self.catch_up_ms {
                // The reports due by the end of this tick, aged to it: as a
                // window that was seen would have had them then.
                let left = self.acc.saturating_sub(TICK).as_millis() as u32;
                let at = end.wrapping_sub(left);
                self.apply_held_through(at, &mut report_events);
                let due = self.playout.release_through_ms(at);
                if !due.is_empty() || !report_events.is_empty() {
                    self.apply_reports(due, &mut report_events);
                    self.handle_events(&report_events);
                    report_events.clear();
                }
            }
            // The HUD menu and its editor have the keys, the pointer and the
            // pad: a held pad button or stick flies nothing under them.
            let mut ship_input = if self.spectating || self.hidden || self.hud_edit.open() {
                ShipInput::default()
            } else {
                let mut i = input.ship_input(self.tick_edges.waiting());
                if !self.chat.input.is_empty() {
                    // Tab completes names while typing rather than firing. The rest
                    // of the ship keys carry on: in SubSpace you fly while you talk.
                    (i.bomb, i.mine) = (false, false);
                }
                i
            };
            if self.aim_bot
                && let Some(aimed) = self.aim_input()
            {
                ship_input = aimed;
            }
            // Carrying a ball: Ctrl/Tab shoot it instead of weapons (unless allowed).
            if self.balls.carrying().is_some() && (ship_input.gun || ship_input.bomb) {
                let me = self.ball_player();
                let now = self.world.tick;
                let (gun, bomb) = (ship_input.gun, ship_input.bomb);
                if let Some(shot) = self.balls.fire(&me, &self.ball_rules, gun, bomb, now) {
                    self.send_ball_actions(vec![shot]);
                }
                ship_input.gun &= self.ball_rules.allow_guns;
                ship_input.bomb &= self.ball_rules.allow_bombs;
            }
            // Edge-triggered actions apply to one tick only.
            self.tick_edges.used();
            let mut inputs = vec![ShipInput::default(); self.world.ships.len()];
            let me = self.me_index();
            if let Some(slot) = inputs.get_mut(me) {
                *slot = ship_input;
            }
            // Flag carriers (and ball carriers under Soccer:UseFlagger) get the
            // Flag:Flagger* adjustments.
            let flagger = self.carried_flags() > 0
                || (self.balls.carrying().is_some() && self.world.settings.soccer.use_flagger);
            if let Some(i) = self.world.ship_index(self.me_id) {
                self.world.ships[i].flagger = flagger;
            }
            // Ship:Turret*Penalty: hosts carrying turrets.
            for ship in &mut self.world.ships {
                let riders = self.attachments.values().filter(|h| **h == ship.id).count();
                ship.turrets = riders.min(u8::MAX as usize) as u8;
            }
            let events = self.world.step(&inputs);
            // A change of thrust or turn goes out in this frame's position
            // packet rather than at the next send interval. Not while dead:
            // keys pressed then steer nothing, so they hurry no packet.
            let alive = self.world.ships.get(me).is_some_and(|s| s.is_alive());
            if let Some(net) = self.net.as_mut()
                && alive
            {
                net.session.set_steering(&ship_input);
            }
            self.turret_and_crown();
            self.step_balls();
            self.handle_events(&events);
            self.report(&events);
            self.spawn_exhaust();
            self.spawn_trails();
            let me = self
                .world
                .ship_index(self.me_id)
                .map(|i| &self.world.ships[i]);
            self.rolls.tick(me);
            let bricks = self.world.bricks().count();
            if bricks != self.brick_count {
                self.brick_count = bricks;
                self.map_revision += 1;
            }
            self.acc -= TICK;
            ticks += 1;
            if ticks >= max_ticks {
                if !catching_up {
                    self.acc = Duration::ZERO;
                }
                break;
            }
        }
        // Hidden, nothing is given up: what is left runs next frame, and
        // until then the ship is behind, so it sends nothing. A position from
        // a simulation that skipped time would be a ship that never was.
        self.behind = catching_up && self.acc >= TICK;
        if !self.behind {
            self.catch_up_ms = None;
            self.apply_after_catch_up();
            self.send_position_if_due();
        }
        self.check_flags();
        if self.world.tick / 100 != (self.world.tick.wrapping_sub(ticks)) / 100 {
            let me = self.me();
            log::debug!(
                "tick {} alive {} energy {} ships {} projectiles {}",
                self.world.tick,
                me.is_alive(),
                me.energy_points(),
                self.world.ships.len(),
                self.world.projectiles.len()
            );
        }
        let clock = self.clock;
        self.effects.retain(|e| clock - e.start < e.kind.params().2);
        self.lvz.expire(clock);
        self.jitter_left = (self.jitter_left - dt.as_secs_f32()).max(0.0);
        self.update_engine_sound();
    }

    /// Turns toward the nearest enemy, closes in and fires (testing aid).
    fn aim_input(&self) -> Option<ShipInput> {
        let me = self.me();
        if !me.is_alive() {
            return None;
        }
        let (mx, my) = me.pos.to_f32();
        let nearest = |points: &mut dyn Iterator<Item = (f32, f32)>| {
            points
                .map(|(x, y)| (x - mx, y - my))
                .min_by(|a, b| (a.0.hypot(a.1)).total_cmp(&b.0.hypot(b.1)))
        };
        let enemy = nearest(
            &mut self
                .world
                .ships
                .iter()
                .filter(|s| s.is_alive() && s.freq != me.freq)
                .map(|s| s.pos.to_f32()),
        );
        // No one to fight: chase a free ball, and shoot it once carried.
        if enemy.is_none() {
            if self.balls.carrying().is_some() {
                return Some(ShipInput {
                    gun: self.world.tick.is_multiple_of(200),
                    forward: true,
                    ..Default::default()
                });
            }
            let ball = nearest(
                &mut self
                    .balls
                    .balls
                    .iter()
                    .flatten()
                    .filter(|b| b.state == super::balls::BallState::World)
                    .map(|b| {
                        let (x, y) = b.pixels();
                        (x as f32, y as f32)
                    }),
            )?;
            let want =
                (ball.0.atan2(-ball.1).to_degrees().rem_euclid(360.0) / 9.0).round() as i32 % 40;
            let diff = (want - me.direction() as i32).rem_euclid(40);
            return Some(ShipInput {
                right: (1..20).contains(&diff),
                left: diff >= 20,
                forward: diff <= 3 || diff >= 37,
                backward: diff > 10 && diff < 30 && ball.0.hypot(ball.1) < 60.0,
                ..Default::default()
            });
        }
        let target = enemy?;
        let dist = target.0.hypot(target.1);
        // Direction 0 is up, clockwise, 40 steps per turn.
        let want =
            (target.0.atan2(-target.1).to_degrees().rem_euclid(360.0) / 9.0).round() as i32 % 40;
        let diff = (want - me.direction() as i32).rem_euclid(40);
        Some(ShipInput {
            right: (1..20).contains(&diff),
            left: diff >= 20,
            forward: dist > 250.0,
            backward: dist < 120.0,
            gun: diff <= 1 || diff >= 39,
            bomb: (diff <= 1 || diff >= 39) && dist < 500.0 && self.world.tick.is_multiple_of(300),
            ..Default::default()
        })
    }

    /// Menu, chat and other non-flying keys.
    ///
    /// There is no chat mode. Characters always land on the chat line, which is what
    /// SubSpace's own help tells the player: "To send a public message simply type
    /// it, then hit Enter." Enter sends; it opens nothing. A key that is both a
    /// character and a game key (the backquote for repel, a macro key) is settled by
    /// whether the line already has something on it, which is nullspace's rule in
    /// `OnCharacter`; the caller has already dropped the characters the game took.
    /// It is also why the menu's single letters work: they are live only while the
    /// menu is up.
    fn ui_input(
        &mut self,
        edges: &mut Vec<Action>,
        strokes: &[Stroke],
        (shift, ctrl): (bool, bool),
    ) {
        // The arena settings window is over everything while it is up.
        if self.arena_settings.is_some() {
            self.arena_settings_input(strokes, shift, ctrl);
            edges.clear();
            return;
        }
        if self.banner_editor.is_some() {
            self.banner_editor_input(strokes, shift, ctrl);
            edges.clear();
            return;
        }
        if self.hud_edit.open() {
            self.hud_edit_input(strokes, shift);
            edges.clear();
            return;
        }
        if self.help_open {
            self.help_input(strokes);
            edges.clear();
            return;
        }
        if self.link_prompt.is_some() {
            if !std::mem::take(&mut self.link_prompt_fresh) {
                self.link_prompt_input(strokes);
            }
            edges.clear();
            return;
        }
        if self.news_open {
            for stroke in strokes {
                // Scrolling takes the repeats, so the news can be held through;
                // closing it does not, so letting go does not close it twice.
                match stroke.key {
                    Some(KeyCode::ArrowUp) => self.news_scroll = self.news_scroll.saturating_sub(1),
                    Some(KeyCode::ArrowDown) => self.news_scroll += 1,
                    Some(KeyCode::PageUp) => self.news_scroll = self.news_scroll.saturating_sub(10),
                    Some(KeyCode::PageDown) => self.news_scroll += 10,
                    _ => {}
                }
                if let Some(KeyCode::Escape | KeyCode::Enter | KeyCode::NumpadEnter) =
                    stroke.first_press()
                {
                    self.news_open = false;
                }
            }
            self.news_scroll = self.news_scroll.min(self.news.len().saturating_sub(1));
            edges.clear();
            return;
        }
        if self.pack_list.open {
            self.packs_panel_input(strokes);
            edges.clear();
            return;
        }
        let kept = self.arena_list_input(edges, strokes);
        let strokes = kept.as_slice();
        if edges.contains(&Action::Menu) {
            self.menu = !self.menu;
            // Continuum shows the whole chat buffer while the menu is open
            // (nullspace `Game.cpp`); leaving it puts the log back at the newest.
            if !self.menu {
                self.chat.scroll_to_bottom();
            }
            edges.clear();
            return;
        }
        if self.menu {
            self.menu_input(edges, strokes, (shift, ctrl));
            edges.clear();
            return;
        }
        let mut send = false;
        for stroke in strokes {
            // The chat line is always live. Tab finishes a name (or a zone
            // command) on it rather than dropping a bomb, but only once there
            // is something to finish.
            if !self.chat.input.is_empty() && stroke.first_press() == Some(KeyCode::Tab) {
                self.complete_name();
                continue;
            }
            if let Some(c) = stroke.text {
                self.chat.type_char(c);
            }
            // Backspace takes the repeats, so a held Backspace clears the line;
            // Enter and F1 act once, so a held Enter sends one message.
            if stroke.key == Some(KeyCode::Backspace) {
                self.chat.backspace(ctrl);
            }
            match stroke.first_press() {
                Some(KeyCode::Enter | KeyCode::NumpadEnter) => send = true,
                Some(KeyCode::F1) => {
                    self.help_open = true;
                    self.help_page = 0;
                }
                _ => {}
            }
        }
        if send {
            let line = self.chat.submit();
            self.send_chat_line(&line);
        }
        // A command being typed is when the zone's command list is needed.
        if self.chat.input.starts_with(['?', '*'])
            && let Some(net) = self.net.as_mut()
            && net.session.want_commands()
        {
            net.flush();
        }
        self.run_macros(strokes, shift, ctrl);
        let paging = edges
            .iter()
            .any(|e| matches!(e, Action::StatBoxPageUp | Action::StatBoxPageDown));
        for e in edges.iter() {
            match e {
                Action::ShowFps => self.fps_view = self.fps_view.next(),
                Action::Spectate => self.toggle_spectator(),
                Action::HudReset => {
                    let again = self.hud_edit.reset_key.clone();
                    let text = self.hud_reset(&again);
                    self.message(text, color::YELLOW);
                }
                Action::HidePackWidgets => {
                    let hidden = !self.pack_host.widgets_hidden();
                    self.pack_host.set_widgets_hidden(hidden);
                    let text = if hidden {
                        "Pack widgets hidden."
                    } else {
                        "Pack widgets shown."
                    };
                    self.message(text, color::YELLOW);
                }
                Action::Screenshot => {
                    // Misc:DisableScreenshot: the arena forbids them.
                    let forbidden = self
                        .net
                        .as_ref()
                        .and_then(|n| n.session.settings())
                        .is_some_and(|s| s.disable_screenshot() != 0);
                    if forbidden {
                        self.message("This arena doesn't allow screenshots.", color::YELLOW);
                    } else {
                        self.screenshot_request = true;
                    }
                }
                Action::StatBox => self.statbox.cycle(),
                Action::Attach => self.toggle_attach(),
                Action::DetachTurrets => {
                    if let Some(net) = self.net.as_mut() {
                        net.session.detach_turrets();
                        net.flush();
                    }
                }
                // A page step wins over the one-row step a Shift+PgUp also
                // fires, as PgUp's own binding works with any modifier.
                Action::StatBoxUp | Action::StatBoxDown if paging => {}
                Action::StatBoxUp => {
                    self.statbox.move_selection(false);
                    self.statbox_moved = true;
                }
                Action::StatBoxDown => {
                    self.statbox.move_selection(true);
                    self.statbox_moved = true;
                }
                Action::StatBoxPageUp | Action::StatBoxPageDown => {
                    self.statbox.page_selection(*e == Action::StatBoxPageDown);
                    self.statbox_moved = true;
                }
                Action::ZoomIn => self.scale = (self.scale + 1).min(8),
                Action::ZoomOut => self.scale = self.scale.saturating_sub(1).max(1),
                _ => {}
            }
        }
    }

    /// The question a clicked link asks: Y or Enter opens it, N or Esc puts it
    /// away, and every other key does nothing, so a line being typed when the
    /// question came up cannot answer it by accident.
    fn link_prompt_input(&mut self, strokes: &[Stroke]) {
        for stroke in strokes {
            let key = stroke.first_press();
            let answer = chat::link_answer(
                stroke.text,
                matches!(key, Some(KeyCode::Enter | KeyCode::NumpadEnter)),
                key == Some(KeyCode::Escape),
                stroke.repeat,
            );
            match answer {
                chat::LinkAnswer::Open => {
                    if let Some(url) = self.link_prompt.take() {
                        match chat::open_link(&url) {
                            Ok(()) => self.message(format!("Opening {url}"), color::GREEN),
                            Err(e) => {
                                self.message(format!("Could not open the link: {e}"), color::RED)
                            }
                        }
                    }
                    return;
                }
                chat::LinkAnswer::Cancel => {
                    self.link_prompt = None;
                    return;
                }
                chat::LinkAnswer::Wait => {}
            }
        }
    }

    /// A click on a link in the chat log asks before opening it; `true` when the
    /// click was on one.
    pub(super) fn click_link(&mut self, x: f32, y: f32) -> bool {
        // The help and the news cover the log; a click there is on them.
        if self.help_open || self.news_open {
            return false;
        }
        let Some((_, url)) = self.link_spots.iter().find(|(rect, _)| rect.holds(x, y)) else {
            return false;
        };
        self.link_prompt = Some(url.clone());
        self.link_prompt_fresh = true;
        true
    }

    /// Sends (or, offline, handles) a typed chat line; see [`chat`] for the prefixes.
    fn send_chat_line(&mut self, line: &str) {
        self.send_chat_as(line, false);
    }

    /// Sends a chat line; `macro_key` sends public text as a public macro, as
    /// Continuum does for macro keys.
    fn send_chat_as(&mut self, line: &str, macro_key: bool) {
        if line.is_empty() {
            return;
        }
        if line.starts_with('?') && self.client_command(line) {
            return;
        }
        self.note_settings_query(line);
        // Continuum's % substitutions happen before the line is read as a prefix,
        // so ":%tickname:hi" works.
        let expanded = self.expand_macros(line);
        let line = expanded.as_str();
        let Some(net) = self.net.as_ref() else {
            self.local_command(line);
            return;
        };
        let players: Vec<ChatPlayer> = net
            .session
            .players()
            .map(|p| ChatPlayer {
                pid: p.pid,
                name: p.name.clone(),
                freq: p.freq,
            })
            .collect();
        let me_name = net.session.me().map(|p| p.name.clone()).unwrap_or_default();
        let me_squad = net
            .session
            .me()
            .map(|p| p.squad.clone())
            .unwrap_or_default();
        let ctx = ChatContext {
            players: &players,
            selected: self
                .statbox
                .selected()
                .filter(|&pid| pid != self.me_id as i16),
            last_private: self.chat.last_private(),
            squad: &me_squad,
        };
        let parsed = chat::parse(line, &ctx);
        let Some(net) = self.net.as_mut() else { return };
        match parsed {
            Line::SetFreq(freq) => {
                net.session.set_freq(freq);
                net.flush();
            }
            Line::Problem(why) => self.message(why, color::YELLOW),
            Line::Chat {
                kind,
                target,
                text,
                echo,
            } => {
                let kind = if macro_key && kind == chat_type::PUBLIC {
                    chat_type::PUBLIC_MACRO
                } else {
                    kind
                };
                net.session.send_chat(kind, target, &text);
                net.flush();
                // Servers don't echo your own messages; commands get their reply.
                // Your own line is shown as the type it was sent as, so it takes
                // the same colours and the same name column as everyone else's.
                // A command to the server never reaches a pack. The sandbox
                // checks this too, but only once it knows the player's id.
                if !(text.starts_with('?') || text.starts_with('*')) {
                    self.pack_chat(kind, self.me_id as i16, &text);
                }
                if let Some(echo) = echo {
                    self.chat_message(kind, self.me_id as i16, Some(me_name.clone()), echo);
                }
            }
        }
    }

    /// Tab while typing `:partial` or `?partial`: completes the player name
    /// or zone command, cycling on repeats.
    fn complete_name(&mut self) {
        let Some(net) = self.net.as_ref() else { return };
        let names: Vec<String> = net.session.players().map(|p| p.name.clone()).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let commands: Vec<&str> = net
            .session
            .commands()
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        self.chat.complete_name(&refs, &commands);
    }

    /// Whether the player is typing: the chat line has something on it, a
    /// pack's text field has focus, or the banner editor or the HUD menu or
    /// editor is up. Keys that type are then the line's, the field's or the
    /// editor's, not the game's.
    fn typing(&self) -> bool {
        !self.chat.input.is_empty()
            || self.pack_host.field_focused()
            || self.banner_editor.is_some()
            || self.hud_edit.open()
    }

    /// Whether `key` would fire a macro, and so belongs to the game rather than to
    /// the chat line while that line is empty.
    fn is_macro_key(&self, key: KeyCode, (shift, ctrl): (bool, bool)) -> bool {
        self.macros
            .iter()
            .any(|(b, _)| b.key == key && b.mods.matches(shift, ctrl, b.key))
    }

    /// Macro keys (from the settings file): send their line when pressed. A macro on
    /// a key that types gives way to the chat line once that line has something on
    /// it, exactly as a binding does.
    fn run_macros(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool) {
        let typing = self.typing();
        // A macro key fires on the key going down, not on the OS repeating it:
        // leaning on one must not send the line thirty times a second.
        let lines: Vec<String> = self
            .macros
            .iter()
            .filter(|(b, _)| {
                strokes.iter().any(|s| s.first_press() == Some(b.key))
                    && b.mods.matches(shift, ctrl, b.key)
                    && !(typing && super::input::yields_to_chat(*b))
            })
            .map(|(_, text)| text.clone())
            .collect();
        for line in lines {
            self.send_chat_as(&line, true);
        }
    }

    /// Continuum's `%` substitutions in a line you send (they work in any message,
    /// not only in a macro). The set and their meanings are Trench Wars' own help
    /// file for Continuum players (`twcore/src/data/HelpResponses.txt`, the
    /// "&Macro &How" entries): `%selfname`, `%tickname` (the player ticked in the
    /// stat box), `%squad`, `%freq`, `%bounty`, `%flags`, `%energy`, `%killed`,
    /// `%killer`, `%coord`, `%area`, `%red`, `%redname`, `%redbounty`, `%redflags`.
    ///
    /// `%area` ("your general area on the map") and `%red` (name, bounty and flags
    /// of the closest flag carrier, in one string) are left alone: both are free
    /// text whose exact wording in Continuum is not recorded anywhere we have, and
    /// a wrong wording would read as the real thing. `%redname`, `%redbounty` and
    /// `%redflags` carry the same information unambiguously and are substituted.
    fn expand_macros(&self, line: &str) -> String {
        if !line.contains('%') {
            return line.to_string();
        }
        let me = self.me();
        let (my_name, my_squad, my_freq) = match self.net.as_ref().and_then(|n| n.session.me()) {
            Some(p) => (p.name.clone(), p.squad.clone(), p.freq),
            None => (String::new(), String::new(), me.freq as i16),
        };
        let ticked = self
            .statbox
            .selected()
            .and_then(|pid| self.net.as_ref()?.session.player(pid))
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let carrier = self.closest_flag_carrier();
        let (x, y) = me.pos.to_f32();
        let mut out = line.to_string();
        // Longest names first, so `%redname` is not eaten by `%red`.
        let subs: [(&str, String); 10] = [
            (
                "%redbounty",
                carrier.as_ref().map_or(0, |c| c.1).to_string(),
            ),
            ("%redflags", carrier.as_ref().map_or(0, |c| c.2).to_string()),
            (
                "%redname",
                carrier.as_ref().map_or(String::new(), |c| c.0.clone()),
            ),
            ("%selfname", my_name),
            ("%tickname", ticked),
            ("%bounty", me.bounty.to_string()),
            ("%energy", me.energy_points().to_string()),
            ("%squad", my_squad),
            ("%coord", hud::map_coordinate(x, y)),
            ("%freq", my_freq.to_string()),
        ];
        for (key, value) in subs {
            if out.contains(key) {
                out = out.replace(key, &value);
            }
        }
        // These two are per-event rather than per-ship.
        if out.contains("%flags") {
            let carried = self
                .net
                .as_ref()
                .and_then(|n| n.session.me())
                .map_or(0, |p| p.flags);
            out = out.replace("%flags", &carried.to_string());
        }
        if out.contains("%killed") {
            out = out.replace("%killed", self.last_killed.as_deref().unwrap_or(""));
        }
        if out.contains("%killer") {
            out = out.replace("%killer", self.last_killer.as_deref().unwrap_or(""));
        }
        out
    }

    /// The nearest enemy carrying flags: (name, bounty, flags). Continuum draws
    /// enemy flag carriers red, which is where `%red*` gets its name.
    fn closest_flag_carrier(&self) -> Option<(String, u32, i16)> {
        let net = self.net.as_ref()?;
        let me = self.me();
        let my_freq = me.freq;
        let (mx, my) = me.pos.to_f32();
        let mut best: Option<(f32, (String, u32, i16))> = None;
        for p in net.session.players() {
            if p.flags <= 0 || p.freq as u16 == my_freq {
                continue;
            }
            let Some(i) = self.world.ship_index(p.pid as u16) else {
                continue;
            };
            let ship = &self.world.ships[i];
            let (x, y) = ship.pos.to_f32();
            let d = (x - mx).hypot(y - my);
            if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                best = Some((d, (p.name.clone(), ship.bounty, p.flags)));
            }
        }
        best.map(|(_, v)| v)
    }

    /// Asks for a ship (online the server decides; offline it happens at once).
    ///
    /// Spectator used to be refused offline -- `kind < SPECTATOR` -- so the
    /// sandbox had no way to stop flying, and the menu did not offer it. "There
    /// is no spectator mode anywhere in the game options menu" was that, and it
    /// was literally true wherever the player was offline. The offline arm now
    /// does exactly what the server's own ship change does online: the ship goes
    /// and the camera takes over where it was.
    /// Spectator mode on and off (F11, as in Continuum). Off goes back to the
    /// ship last flown.
    fn toggle_spectator(&mut self) {
        if self.is_replay() {
            return;
        }
        let kind = if self.spectating {
            self.last_ship
        } else {
            SPECTATOR
        };
        self.request_ship(kind);
    }

    fn request_ship(&mut self, kind: u8) {
        if kind != SPECTATOR {
            self.last_ship = kind;
        }
        if let Some(net) = self.net.as_mut() {
            net.session.set_ship(kind);
            net.flush();
            return;
        }
        // Where the ship was, read before it is taken away: stopping flying
        // leaves you watching from where you were, which is what a player means
        // by it. Online the zone decides where a spectator starts, so that path
        // takes the position of the placeholder the server put there instead.
        let (freq, was_at) = {
            let me = self.me();
            (me.freq, me.pos.to_f32())
        };
        let i = self.me_index();
        self.world.ships.remove(i);
        add_own_ship(&mut self.world, self.me_id, kind, freq);
        self.spectating = kind == SPECTATOR;
        if self.spectating {
            self.spec_cam = was_at;
        } else {
            self.spawn_warp_effect();
        }
    }

    // --- Network -------------------------------------------------------------------------

    /// The player a roster event is about, for its place among their
    /// reports while catching up: entering, leaving, a ship or team change,
    /// a death. Not our own: we get no reports of ours to order them by.
    fn roster_pid(&self, ev: &SessionEvent) -> Option<i16> {
        let pid = match ev {
            SessionEvent::PlayerEntered(pid) | SessionEvent::PlayerLeft(pid) => *pid,
            SessionEvent::ShipChanged { pid, .. } | SessionEvent::FreqChanged { pid, .. } => *pid,
            SessionEvent::Kill { killed, .. } => *killed,
            _ => return None,
        };
        (pid as u16 != self.me_id).then_some(pid)
    }

    /// A kill or ship change: `pid`'s held reports from before it go
    /// ([`super::playout::Playout::hold_back`]). Placed among the reports
    /// while catching up, those that came after it stay.
    fn hold_back_reports(&mut self, pid: i16, now_ticks: u32) {
        if self.placing_held {
            self.playout.hold_back_before(pid, now_ticks);
        } else {
            self.playout.hold_back(pid, now_ticks);
        }
    }

    /// Applies the held events whose place has come by `at` (the server's
    /// clock, ms): each after the reports stamped before its place, at that
    /// time, so they land on the roster as it was then.
    fn apply_held_through(&mut self, at: u32, sim_events: &mut Vec<Event>) {
        while let Some(k) = self.after_catch_up.iter().position(|h| {
            h.at.is_some_and(|t| t.wrapping_mul(10).wrapping_sub(at) as i32 <= 0)
        }) {
            let held = self.after_catch_up.remove(k);
            let Some(t) = held.at else { break };
            let a = t.wrapping_mul(10);
            let due = self.playout.release_through_ms(a.wrapping_sub(1));
            self.apply_reports(due, sim_events);
            self.placing_held = true;
            self.session_events(vec![held.ev], t, a, sim_events);
            self.placing_held = false;
        }
    }

    fn pump_network(&mut self) {
        let Some(net) = self.net.as_mut() else {
            self.net_graph.reset();
            return;
        };
        let events = net.pump();
        if !net.is_replay() {
            self.net_graph.playout(self.playout.stats());
            self.net_graph.sample(
                net.now_ms(),
                clock_sync_ping(&net.session),
                net.session.net_counters(),
                net.session.connection().stats(),
            );
        }
        let now_ticks = net.session.server_ticks(net.now_ms());
        // the jitter buffer keeps time in ms, so a report leaves it at the
        // first frame after it is due, not after the next tick boundary
        let now_ms = net.session.server_clock_ms(net.now_ms());
        self.take_events(events, now_ticks, now_ms);
    }

    /// What one pump of the session brought, at `now_ticks` and `now_ms` of
    /// the server's clock.
    fn take_events(&mut self, events: Vec<SessionEvent>, now_ticks: u32, now_ms: u32) {
        let mut sim_events = Vec::new();
        // Catching up, only the other players' reports go in now: they
        // are released tick by tick. Everything else (kills, ship changes,
        // leaving, flags, balls, prizes, late weapons) carries no time of
        // its own and came by the frame's end, so it is applied after the
        // ticks, once the reports before it have landed; applied first, a
        // kill would throw away the killed player's shots still to come in.
        let events = if self.catching_up() {
            // Their reports are buffered here, as they come; the rest is held.
            for ev in events {
                if let SessionEvent::PlayerMoved { pid, pos } = &ev {
                    // Events of theirs that came before any report: just
                    // before this one, the first after them.
                    let stamp = pos.server_ticks;
                    for h in &mut self.after_catch_up {
                        if h.pid == Some(*pid) && h.at.is_none() {
                            h.at = Some(stamp);
                        }
                    }
                    buffer_update(&mut self.playout, self.me_id, *pid, *pos, now_ms);
                    continue;
                }
                let pid = self.roster_pid(&ev);
                // A roster event goes just after the last report of that
                // player that came before it; with none, before the next.
                let at = pid
                    .and_then(|p| self.playout.newest(p))
                    .map(|t| t.wrapping_add(1));
                self.after_catch_up.push(Held { pid, at, ev });
            }
            self.after_catch_up_at = (now_ticks, now_ms);
            Vec::new()
        } else {
            events
        };
        self.session_events(events, now_ticks, now_ms, &mut sim_events);
        self.world.player_count = self
            .net
            .as_ref()
            .map(|n| n.session.players().count() as u32);
        if self.net.as_mut().is_some_and(|n| n.replay_just_ended()) {
            self.message("End of the replay. Esc then Q to go back.", color::YELLOW);
        }
        let files = self
            .net
            .as_mut()
            .map(|n| std::mem::take(&mut n.files))
            .unwrap_or_default();
        self.wear_entry_files(files);
        if self.catching_up() {
            // Released tick by tick as the frame catches up (`update_at`).
            self.catch_up_ms = Some(now_ms);
        } else {
            self.play_out(now_ms, &mut sim_events);
        }
        self.handle_events(&sim_events);
    }

    /// What the session told us this frame, applied.
    fn session_events(
        &mut self,
        events: Vec<SessionEvent>,
        now_ticks: u32,
        now_ms: u32,
        sim_events: &mut Vec<Event>,
    ) {
        if std::mem::take(&mut self.own_seq_wait) {
            self.own_seq_due = Some(now_ms.wrapping_add(Self::OWN_BANNER_WAIT_MS));
        }
        if self
            .own_seq_due
            .is_some_and(|due| now_ms.wrapping_sub(due) < u32::MAX / 2)
        {
            self.own_seq_due = None;
            self.offer_own_banner();
        }
        for ev in events {
            match ev {
                SessionEvent::EnteredArena { pid } => {
                    self.banners.clear();
                    self.leave_arena(pid);
                    self.personal_style_wait = None;
                    // A zone with no extensions sends no grant: the HUD
                    // styles follow this zone's pick from here.
                    let zone = self.zone_address().map(String::from);
                    let styles = self.pack_list.in_zone(zone.as_deref());
                    self.apply_switches(styles);
                }
                SessionEvent::BannerOptions(o) => {
                    self.banners.set_zone(banner_seq::ZoneOptions {
                        animated: o.animated,
                        chat: o.chat,
                        over_ship: o.over_ship,
                        max_frames: o.max_frames,
                    });
                }
                SessionEvent::BannerSeqChanged(pid) => {
                    self.refresh_banner(pid);
                    if pid as u16 == self.me_id {
                        self.note_own_banner_cut();
                    }
                }
                SessionEvent::Playing if self.arena_change => {
                    self.arena_change = false;
                    self.enter_arena();
                    self.banner_for_new_arena();
                }
                SessionEvent::PlayerEntered(pid) => {
                    let Some(p) = self
                        .net
                        .as_ref()
                        .and_then(|n| n.session.player(pid))
                        .cloned()
                    else {
                        continue;
                    };
                    if pid as u16 != self.me_id {
                        if p.ship != SPECTATOR {
                            self.world
                                .add_remote_ship(pid as u16, p.ship, p.freq as u16);
                        }
                        self.message(format!("{} entered arena", p.name), color::GREEN);
                    }
                }
                SessionEvent::PlayerLeft(pid) => {
                    self.banners.remove(pid);
                    let id = pid as u16;
                    self.pack_host.player_left(id);
                    self.attachments
                        .retain(|rider, host| *rider != id && *host != id);
                    if pid as u16 != self.me_id {
                        self.playout.forget(pid);
                        self.hidden_alive.remove(&id);
                        self.world.remove_ship(pid as u16);
                    }
                }
                SessionEvent::ShipChanged { pid, ship, freq } => {
                    if pid as u16 == self.me_id {
                        self.place_spawn(freq as u16);
                        let i = self.me_index();
                        self.world.ships.remove(i);
                        add_own_ship(&mut self.world, self.me_id, ship, freq as u16);
                        self.spectating = ship == SPECTATOR;
                        self.send_banner_if_due();
                        if !self.spectating {
                            self.last_ship = ship;
                            self.spawn_warp_effect();
                        } else {
                            self.spec_cam = self.me().pos.to_f32();
                        }
                    } else {
                        self.hold_back_reports(pid, now_ticks);
                        self.hidden_alive.remove(&(pid as u16));
                        self.world.remove_ship(pid as u16);
                        if ship != SPECTATOR {
                            self.world.add_remote_ship(pid as u16, ship, freq as u16);
                        }
                    }
                }
                SessionEvent::FreqChanged { pid, freq } => {
                    if let Some(i) = self.world.ship_index(pid as u16) {
                        self.world.ships[i].freq = freq as u16;
                    }
                    if pid as u16 == self.me_id {
                        self.place_spawn(freq as u16);
                    }
                }
                SessionEvent::PlayerMoved { pid, pos } => {
                    buffer_update(&mut self.playout, self.me_id, pid, pos, now_ms);
                }
                SessionEvent::LateWeapon { pid, pos } => {
                    fire_late(
                        &mut self.world,
                        self.me_id,
                        pid,
                        &pos,
                        now_ticks,
                        sim_events,
                    );
                }
                SessionEvent::Kill {
                    killer,
                    killed,
                    green,
                    bounty: reported,
                    flags,
                } => {
                    self.pack_kill(killer, killed, reported, flags);
                    let name = |pid: i16, s: &Self| {
                        s.net
                            .as_ref()
                            .and_then(|n| n.session.player(pid))
                            .map(|p| p.name.clone())
                            .unwrap_or_default()
                    };
                    let (kn, dn) = (name(killer, self), name(killed, self));
                    let bounty = self
                        .world
                        .ship_index(killed as u16)
                        .map_or(0, |i| self.world.ships[i].bounty);
                    let me = self.viewer_pid();
                    if killer == me {
                        self.last_killed = Some(dn.clone());
                    }
                    if killed == me {
                        self.last_killer = Some(kn.clone());
                    }
                    // nullspace: "name(bounty) killed by: killer", yellow when you
                    // are one of the two, green otherwise.
                    let colour = if killer == me || killed == me {
                        color::YELLOW
                    } else {
                        color::GREEN
                    };
                    self.kill_notice(format!("{dn}({bounty}) killed by: {kn}"), colour);
                    // A kill can leave a prize where the ship died, if it was moving.
                    if green > 0
                        && let Some(i) = self.world.ship_index(killed as u16)
                    {
                        let ship = &self.world.ships[i];
                        if ship.vel != Default::default() {
                            let p = ship.pos.pixels();
                            let (x, y) = ((p.x / 16).max(0) as u16, (p.y / 16).max(0) as u16);
                            self.world.spawn_death_green(x, y, green as i32);
                        }
                    }
                    if killed as u16 != self.me_id {
                        // a position held from before the kill would revive it
                        self.hold_back_reports(killed, now_ticks);
                        let before = sim_events.len();
                        self.world
                            .kill_ship(killed as u16, killer as u16, sim_events);
                        let hidden = self.hidden_alive.remove(&(killed as u16));
                        if sim_events.len() == before
                            && let Some((pos, at)) = hidden
                            && self.world.tick.wrapping_sub(at) <= HIDDEN_KILL_TICKS
                        {
                            // A "dead" report beat the Kill here and hid the
                            // ship: it still explodes where it was.
                            sim_events.push(Event::ShipKilled {
                                ship: killed as u16,
                                killer: killer as u16,
                                pos,
                            });
                        }
                    }
                }
                SessionEvent::Chat {
                    kind,
                    pid,
                    name,
                    text,
                    ..
                } => self.receive_chat(kind, pid, name, text),
                SessionEvent::ArenaSettings { lines, asked } => {
                    self.arena_settings_arrived(lines, asked)
                }
                SessionEvent::SettingsRefused => self.arena_settings_refused(),
                SessionEvent::News(text) => {
                    self.news = text.replace('\r', "").lines().map(str::to_string).collect();
                    self.message(
                        "Zone news received: Esc then N, or ?news, reads it.",
                        color::GREEN,
                    );
                }
                SessionEvent::Settings(cs) => {
                    self.world.settings = ArenaSettings::from_client_settings(&cs);
                    self.ball_rules = BallRules::from_arena(&self.world.settings);
                    self.raise_to_settings();
                }
                SessionEvent::Seeds {
                    green_seed,
                    door_seed,
                    timestamp,
                } => {
                    self.world.prize_seed = green_seed;
                    self.world.reset_green_timer();
                    sim_events.extend(self.world.sync_doors(door_seed, timestamp));
                }
                SessionEvent::FlagLocation { id, x, y, freq } => {
                    self.flags.location(id, x, y, freq)
                }
                SessionEvent::FlagPickup { id, pid } => {
                    let freq = self.player_freq(pid);
                    let carry = self.carry_flags();
                    let was_dropped = self.flags.flags.get(id as usize).is_some_and(|f| !f.turf);
                    self.flags.pickup(id, freq, carry);
                    if pid as u16 == self.me_id {
                        self.sound("flag", 1.0, None);
                        let delay = self.flag_drop_delay();
                        if was_dropped && carry > 0 && delay > 0 && self.flag_deadline.is_none() {
                            self.flag_deadline = Some(self.clock + delay as f32 / 100.0);
                        }
                    }
                }
                SessionEvent::FlagsDropped { pid } => {
                    if pid as u16 == self.me_id {
                        self.flag_deadline = None;
                    }
                }
                SessionEvent::FlagVictory { freq, points } => {
                    self.flags.victory();
                    self.flag_deadline = None;
                    self.message(
                        format!("Team {freq} won the flag game: {points} points"),
                        color::GREEN,
                    );
                    self.pack_flag_victory(freq, points);
                }
                SessionEvent::TurfFlags(owners) => self.flags.turf(&owners),
                SessionEvent::FlagReward(rewards) => {
                    let mine = self.me().freq as i16;
                    if let Some(&(_, points)) = rewards.iter().find(|r| r.0 == mine) {
                        self.message(format!("Flag reward: {points} points"), color::GREEN);
                    }
                }
                SessionEvent::Ball(p) => {
                    log::debug!("ball report {p:?} at tick {}", self.world.tick);
                    let me = self.ball_player();
                    let now = self.world.tick;
                    let Self {
                        balls,
                        ball_rules,
                        world,
                        net,
                        ..
                    } = self;
                    let carrier = |pid: i16| {
                        net.as_ref()
                            .and_then(|n| n.session.player(pid))
                            .map(|p| (p.freq as u16, p.ship))
                    };
                    let solid = |x: i32, y: i32, f: u16| world.solid_for(x, y, f);
                    balls.report(&p, now, &me, ball_rules, carrier, &solid);
                }
                SessionEvent::Attached { pid, host } => {
                    if host >= 0 {
                        self.attachments.insert(pid as u16, host as u16);
                    } else {
                        self.attachments.remove(&(pid as u16));
                    }
                    if pid as u16 == self.me_id {
                        self.attached_to = (host >= 0).then_some(host as u16);
                        let msg = match self.attached_to {
                            Some(h) => format!("Attached to {}", self.player_name(h as i16)),
                            None => "Detached".to_string(),
                        };
                        self.message(msg, color::GREEN);
                    }
                }
                SessionEvent::TurretsDetached { pid } => {
                    self.attachments.retain(|_, host| *host != pid as u16);
                    if self.attached_to == Some(pid as u16) {
                        self.attached_to = None;
                        self.message("Detached", color::GREEN);
                    }
                }
                SessionEvent::Crown { on, ticks, pid } => {
                    let me = self.me_id;
                    let ids: Vec<u16> = if pid < 0 {
                        self.world.ships.iter().map(|s| s.id).collect()
                    } else {
                        vec![pid as u16]
                    };
                    for id in ids {
                        if on {
                            self.crowned.insert(id);
                        } else {
                            self.crowned.remove(&id);
                        }
                        if id == me {
                            self.crown_deadline = on.then(|| self.world.tick.wrapping_add(ticks));
                        }
                    }
                }
                SessionEvent::CrownTimer { ticks, add } => {
                    let base = match (add, self.crown_deadline) {
                        (true, Some(d)) => d,
                        _ => self.world.tick,
                    };
                    self.crown_deadline = Some(base.wrapping_add(ticks));
                }
                SessionEvent::Goal { freq, points } => {
                    self.message(
                        format!("Team {freq} scored a goal: {points} points"),
                        color::GREEN,
                    );
                    self.sound("goal", 1.0, None);
                    self.pack_goal(freq);
                }
                SessionEvent::Bricks(bricks) => {
                    if bricks.is_empty() {
                        self.world.clear_bricks();
                    }
                    for b in bricks {
                        self.world.place_server_brick(
                            (b.x1 as i32, b.y1 as i32),
                            (b.x2 as i32, b.y2 as i32),
                            b.freq as u16,
                            b.start_time,
                        );
                    }
                }
                SessionEvent::ObjectsToggled(toggles) => {
                    for (id, on) in toggles {
                        self.lvz.toggle(id, on, self.clock);
                        self.object_log.toggle(id, on);
                    }
                }
                SessionEvent::ObjectsChanged(changes) => {
                    for c in &changes {
                        self.lvz.change(c);
                        self.object_log.change(c);
                    }
                }
                SessionEvent::LevelFilesChanged => self.wear_level_files(),
                SessionEvent::GreenTaken { pid, x, y, prize } => {
                    self.world.remove_green_at(x as u16, y as u16);
                    // `Ship:PrizeShareLimit`: a teammate's green is shared with every
                    // ship we simulate locally (online, that is ours alone) whose bounty
                    // is still under its ship's share limit. `World::share_prize` skips
                    // the taker, warp prizes and spectators, and leaves the prize seed
                    // alone. Behaviour from the nullspace client (MIT):
                    // `OnPlayerPrizePkt` in `Game.cpp`.
                    if let Some(freq) = self
                        .net
                        .as_ref()
                        .and_then(|n| n.session.player(pid))
                        .map(|p| p.freq)
                    {
                        self.world
                            .share_prize(freq as u16, pid as u16, prize as i32, sim_events);
                    }
                }
                SessionEvent::ShipReset => {
                    let i = self.me_index();
                    if self.world.ships[i].is_alive() {
                        self.world.respawn(i);
                        self.spawn_warp_effect();
                    }
                }
                SessionEvent::WarpTo { x, y } => {
                    let i = self.me_index();
                    let ship = &mut self.world.ships[i];
                    ship.pos = Pos::from_pixels(x as i32 * 16 + 8, y as i32 * 16 + 8);
                    ship.prev_pos = ship.pos;
                    ship.vel = Default::default();
                }
                SessionEvent::PrizeReceived { count, prize } => {
                    let i = self.me_index();
                    for _ in 0..count.clamp(0, 100) {
                        self.world.apply_prize(i, prize as i32, sim_events);
                    }
                }
                SessionEvent::ArenaList(arenas) => self.arenas_arrived(arenas),
                SessionEvent::Closed(_) => {
                    // The session dropped every pack's settings with the
                    // connection: packs drop them too.
                    let out = self.pack_host.settings(None, None);
                    self.pack_requests(out);
                    let msg = self
                        .net
                        .as_ref()
                        .and_then(|n| n.error.clone())
                        .unwrap_or_default();
                    self.message(format!("{msg}. Press Esc, then Q to go back."), color::RED);
                }
                // The extension protocol. Packs are fetched, checked and cached by
                // the session; nothing runs their scripts yet, so a ready pack is
                // reported and kept, and a failed one is reported and the player
                // flies on. Ship visuals are kept by the session and drawn from
                // the packs' ship sheets; tile layers are not drawn yet (the
                // default offer doesn't ask for them).
                SessionEvent::ExtGranted { grant, packs } => {
                    log::info!(
                        "zone extensions: protocol {}, {} pack(s) listed",
                        grant.ext_protocol,
                        packs.len()
                    );
                    // A new zone: "Zone scripts" may say once here that it
                    // holds back this zone's scripts, and its HUD style is
                    // the one picked for it.
                    let zone = self.zone_address().map(String::from);
                    self.hud_policy_zone = zone.clone().filter(|_| grant.caps.hud_layout);
                    self.personal_style_wait = None;
                    // Picks are kept per zone: a new one's is told afresh.
                    self.personal_style_warned = false;
                    let styles = self.pack_list.new_zone(zone.as_deref());
                    self.apply_switches(styles);
                    self.pack_list.listed(&packs);
                    // The player's own packs run as far as the grant goes,
                    // and none under the id of a pack the zone lists.
                    let scope = oss_session::personal::Scope::granted(&grant.caps.personal_packs);
                    let personal = self.pack_list.set_session(true, scope);
                    self.apply_switches(personal);
                    self.pack_batch.since.get_or_insert(self.clock);
                    // A list saved from the last visit, for packs that start.
                    self.pack_commands();
                }
                // Packs the zone added while the player is online: listed like
                // the rest, and fetched by the session.
                SessionEvent::PacksAdded { packs } => {
                    log::info!("zone extensions: {} pack(s) added", packs.len());
                    self.pack_list.listed(&packs);
                    // A personal pack under an added pack's id stops.
                    let personal = self.pack_list.settle_personal();
                    self.apply_switches(personal);
                    self.pack_batch.since.get_or_insert(self.clock);
                }
                SessionEvent::Commands => self.pack_commands(),
                SessionEvent::PackSettings { pack_idx } => self.pack_settings(pack_idx),
                SessionEvent::PackConfigured { pack_idx, status } => {
                    let out = self.pack_host.configured(pack_idx, status);
                    self.pack_requests(out);
                }
                SessionEvent::PackReady {
                    pack,
                    cached,
                    listing,
                } => {
                    let from = if cached {
                        "from the cache"
                    } else {
                        "downloaded"
                    };
                    // One "Packs loaded" line for the lot (#405); the
                    // detail goes to the log.
                    log::info!(
                        "pack {} {} ready ({from})",
                        pack.manifest.name,
                        pack.manifest.version
                    );
                    // A style can never reach the zone, nor change what
                    // others look like: its ship sheets and banners are
                    // never decoded.
                    if !pack.manifest.hud_style {
                        self.add_pack_sheets(&pack, listing.pack_idx);
                        self.add_pack_banners(&pack, listing.pack_idx);
                    }
                    if self.pack_list.ready(&listing, &pack, cached) {
                        self.start_pack(&pack, listing.pack_idx);
                        self.count_started(&pack.manifest.pack_id);
                    } else {
                        self.count_off(&pack.manifest.pack_id);
                    }
                    self.packs.push(*pack);
                }
                SessionEvent::PackFailed { listing, reason } => {
                    self.message(
                        format!("Pack {} is off: {reason}", listing.pack.id),
                        color::RED,
                    );
                    self.pack_list.failed(&listing, &reason);
                    // A failed zone pack keeps no personal pack off.
                    let personal = self.pack_list.settle_personal();
                    self.apply_switches(personal);
                }
                SessionEvent::ExtData { pack_idx, payload } => {
                    let out = self.pack_host.ext(pack_idx, &payload);
                    self.pack_requests(out);
                }
                SessionEvent::Cue { pack_idx, cue } => {
                    let allowed = crate::audio::pack_music_allowed();
                    let out = self.pack_host.cue(pack_idx, &cue, allowed);
                    self.pack_requests(out);
                }
                SessionEvent::TileLayer(bytes) => {
                    log::debug!("tile layer ({} bytes) not drawn", bytes.len())
                }
                SessionEvent::ShipVisual(v) => log::debug!(
                    "ship visual for {}: ship {}, radius {}, sprite {:?}",
                    v.pid,
                    v.ship_kind,
                    v.radius_px,
                    v.sprite
                ),
                _ => {}
            }
        }
    }

    /// The session's events held back while catching up, applied now that
    /// the ticks have run ([`Sandbox::pump_network`]).
    fn apply_after_catch_up(&mut self) {
        if self.after_catch_up.is_empty() {
            return;
        }
        let events = std::mem::take(&mut self.after_catch_up)
            .into_iter()
            .map(|h| h.ev)
            .collect();
        let (now_ticks, now_ms) = self.after_catch_up_at;
        let mut sim_events = Vec::new();
        self.session_events(events, now_ticks, now_ms, &mut sim_events);
        self.handle_events(&sim_events);
    }

    /// Applies the other players' positions that are due now (see
    /// [`super::playout`]): each carried forward to now by its age.
    /// `now_ms` is the server's clock in milliseconds
    /// ([`oss_session::Session::server_clock_ms`]).
    fn play_out(&mut self, now_ms: u32, sim_events: &mut Vec<Event>) {
        let due = self.playout.release_ms(now_ms);
        self.apply_reports(due, sim_events);
    }

    /// Applies released reports: each carried forward to now by its age.
    fn apply_reports(
        &mut self,
        due: Vec<super::playout::Due<oss_session::RemotePosition>>,
        sim_events: &mut Vec<Event>,
    ) {
        for due in due {
            let (pid, pos) = (due.pid, due.item);
            let Some(i) = self
                .world
                .ship_index(pid as u16)
                .filter(|_| pid as u16 != self.me_id)
            else {
                continue;
            };
            if pos.x < 0 || pos.y < 0 {
                // (-1, -1): dead or not yet spawned.
                if self.world.ships[i].is_alive() {
                    self.hidden_alive
                        .insert(pid as u16, (self.world.ships[i].pos, self.world.tick));
                    self.world.ships[i].state = ShipState::Dead {
                        respawn_tick: self.world.tick,
                    };
                }
                continue;
            }
            self.hidden_alive.remove(&(pid as u16));
            let st = remote_state(&pos);
            let age = full_age(due.age, &pos);
            self.world.set_remote_state(i, &st, age);
            if let Some(w) = pos.weapon.and_then(remote_weapon) {
                // From where it was fired, flown on by the same age as the ship.
                self.world.fire_remote(i, &st, w, age, sim_events);
            }
        }
    }

    /// Rebuilds the atlas with the replacement sheets: the LVZ's, over them
    /// the running zone packs' stock sheets, over those the running personal
    /// packs', and over all of them the HUD style's HUD sheets (pack-format
    /// "Stock sheets"). If
    /// the packs' sheets don't fit the atlas, it is built without them; on
    /// any other failure the current art stays.
    fn rebuild_art(&mut self, r: &mut Renderer) {
        let (overrides, ignored) = self.sheet_overrides();
        for line in self.sheet_notices(&ignored) {
            self.message(line, color::YELLOW);
        }
        let mut built = art::load_full(
            &self.asset_dirs,
            self.tileset.as_deref(),
            &overrides,
            &self.pack_sheets,
        );
        if let Err(e) = &built
            && overrides != self.lvz.art_overrides
        {
            // The packs' sheets are what didn't fit: draw without them.
            log::warn!("couldn't apply the packs' stock sheets: {e}");
            self.message(
                "The packs' replacement graphics don't fit; showing the standard ones.",
                color::YELLOW,
            );
            built = art::load_full(
                &self.asset_dirs,
                self.tileset.as_deref(),
                &self.lvz.art_overrides,
                &self.pack_sheets,
            );
        }
        match built {
            Ok((art, size, pixels)) => {
                // The old atlas is nobody's now: this frame's canvases are built from
                // `self.atlas` after this runs.
                r.free_texture(self.atlas);
                self.atlas = r.create_texture(size, size, &pixels);
                self.apply_lighting(r, &art, size, &pixels);
                self.art = art;
                self.map_revision += 1;
            }
            Err(e) => log::warn!("couldn't apply LVZ graphics: {e}"),
        }
    }

    /// The sheets to draw in place of the stock ones: the LVZ's, with the
    /// running zone packs' stock sheets over them, the running personal
    /// packs' over those, and the HUD style's HUD sheets ahead of all of
    /// them (see [`art::stock_overrides`]), and the pack entries that are
    /// ignored. A personal pack counts only while it runs: offline, or under
    /// the zone's `personal_packs` grant.
    fn sheet_overrides(
        &self,
    ) -> (
        std::collections::HashMap<String, oss_assets::Image>,
        Vec<oss_session::stock_sheets::Ignored>,
    ) {
        fn sheet_pack(p: &oss_session::pack::Pack) -> art::SheetPack<'_> {
            art::SheetPack {
                pack_id: &p.manifest.pack_id,
                decl: &p.manifest.stock_sheets,
                files: &p.files,
            }
        }
        let packs: Vec<art::SheetPack<'_>> = self
            .pack_list
            .sheet_packs(&self.packs)
            .into_iter()
            .map(sheet_pack)
            .collect();
        let personal: Vec<art::SheetPack<'_>> = self
            .pack_list
            .personal_sheet_packs(&self.personal_packs)
            .into_iter()
            .map(|(entry, p)| art::SheetPack {
                pack_id: entry,
                ..sheet_pack(p)
            })
            .collect();
        let style = self
            .pack_list
            .style_sheet_pack(&self.packs, &self.personal_packs)
            .map(sheet_pack);
        art::stock_overrides(&self.lvz.art_overrides, &packs, &personal, style.as_ref())
    }

    /// The chat lines for the ignored entries not named to the player yet:
    /// one each, up to [`MAX_SHEET_NOTICES`], then one that counts the rest.
    /// Every new one is logged.
    fn sheet_notices(&mut self, ignored: &[oss_session::stock_sheets::Ignored]) -> Vec<String> {
        use oss_session::stock_sheets::Origin;
        let mut fresh = Vec::new();
        for i in ignored {
            // A personal pack is named by its entry name, which may also be
            // a zone pack's id: the origin says which list it is in.
            let pack = match i.from {
                Origin::Personal => self
                    .personal_packs
                    .iter()
                    .find(|(name, _)| *name == i.source)
                    .map(|(_, p)| p),
                Origin::ZonePack | Origin::Style => {
                    self.packs.iter().find(|p| p.manifest.pack_id == i.source)
                }
                Origin::ZoneFiles => None,
            };
            let hash = pack.map_or([0; 32], |p| p.content_hash);
            if self.sheets_reported.insert((
                i.from,
                i.source.clone(),
                hash,
                i.sheet.clone(),
                i.code,
            )) {
                log::warn!(
                    "{} {}: {} ({})",
                    sheet_pack_word(i),
                    i.source,
                    i.message,
                    i.code
                );
                fresh.push(i);
            }
        }
        let mut lines: Vec<String> = fresh
            .iter()
            .take(MAX_SHEET_NOTICES)
            .map(|i| sheet_notice(i))
            .collect();
        if fresh.len() > MAX_SHEET_NOTICES {
            lines.push(format!(
                "...and {} more ignored stock_sheets entries (the log has them all).",
                fresh.len() - MAX_SHEET_NOTICES
            ));
        }
        lines
    }

    /// Notes which packs stock sheets come from now (packs starting or
    /// stopping, "Show cosmetics" included, a personal pack turned on or off
    /// or stopped by a session without the grant, and the HUD style picked).
    /// True
    /// when that changed since the last call: the atlas needs rebuilding.
    fn note_sheet_packs(&mut self) -> bool {
        use oss_session::stock_sheets::Origin;
        let style = self
            .pack_list
            .style_sheet_pack(&self.packs, &self.personal_packs);
        let now: Vec<(Origin, String, [u8; 32])> = self
            .pack_list
            .sheet_packs(&self.packs)
            .into_iter()
            .map(|p| (Origin::ZonePack, p.manifest.pack_id.as_str(), p))
            .chain(
                self.pack_list
                    .personal_sheet_packs(&self.personal_packs)
                    .into_iter()
                    .map(|(entry, p)| (Origin::Personal, entry, p)),
            )
            .chain(style.map(|p| (Origin::Style, p.manifest.pack_id.as_str(), p)))
            .map(|(from, name, p)| (from, name.to_string(), p.content_hash))
            .collect();
        if now == self.sheets_wanted {
            return false;
        }
        self.sheets_wanted = now;
        true
    }

    /// The pack that lights this zone for the player, a running personal
    /// pack's first; see [`super::pack_list::PackList::lighting_pack`].
    fn lighting_pack(&self) -> Option<&oss_session::pack::Pack> {
        self.pack_list
            .lighting_pack(&self.packs, &self.personal_packs)
    }

    /// Hands the renderer's lighting the new atlas, with the lighting pack's
    /// look and masks; with no lighting pack, the atlas alone (nothing is lit).
    fn apply_lighting(&mut self, r: &mut Renderer, art: &art::Art, size: u32, pixels: &[u8]) {
        let built = super::lighting::Atlas {
            texture: self.atlas,
            art,
            size,
            pixels,
        };
        let mut masks = std::collections::HashMap::new();
        let mut look = crate::gfx::lighting::Look::default();
        self.lit_by = None;
        if let Some(pack) = self.lighting_pack() {
            let sizes = super::lighting::sheet_sizes(art);
            let usage = pack.lighting(|name| sizes.get(name).copied());
            if let Some(text) = usage.look.as_ref().and_then(|p| pack.files.get(p)) {
                let (parsed, warnings) =
                    crate::gfx::lighting::Look::parse(&String::from_utf8_lossy(text));
                for w in warnings {
                    log::warn!("pack {}: look file: {w}", pack.manifest.pack_id);
                }
                look = parsed;
            }
            for (sheet, path) in &usage.emissive {
                match pack.files.get(path).map(|d| oss_assets::decode_image(d)) {
                    Some(Ok(mut img)) => {
                        img.key_black_transparent();
                        masks.insert(sheet.clone(), img);
                    }
                    Some(Err(e)) => log::warn!("pack {}: {path}: {e}", pack.manifest.pack_id),
                    None => {}
                }
            }
            log::info!("pack {} lights this zone", pack.manifest.pack_id);
            self.lit_by = Some((pack.manifest.pack_id.clone(), pack.content_hash));
        }
        super::lighting::apply(r, built, &masks, look);
    }

    fn player_name(&self, pid: i16) -> String {
        self.net
            .as_ref()
            .and_then(|n| n.session.player(pid))
            .map_or_else(|| "?".to_string(), |p| p.name.clone())
    }

    /// F7: attach to the stat box's selected player, or detach if attached.
    fn toggle_attach(&mut self) {
        let target = if self.attached_to.is_some() {
            -1
        } else {
            match self.statbox.selected().filter(|&p| p != self.me_id as i16) {
                Some(p) => p,
                None => {
                    self.message(
                        "Select a teammate in the stat box first (Page Up/Down).",
                        color::YELLOW,
                    );
                    return;
                }
            }
        };
        if let Some(net) = self.net.as_mut() {
            net.session.attach(target);
            net.flush();
        }
    }

    /// Whether player `pid` shows as a flagger on the radar: carrying flags (when
    /// `Flag:FlaggerOnRadar` is set) or a ball (always, as in nullspace).
    pub(super) fn radar_flagger(&self, pid: u16) -> bool {
        let flags = self
            .net
            .as_ref()
            .and_then(|n| n.session.player(pid as i16))
            .is_some_and(|p| p.flags > 0);
        let ball =
            self.balls.balls.iter().flatten().any(|b| {
                b.state == super::balls::BallState::Carried && b.carrier == Some(pid as i16)
            });
        (flags && self.world.settings.flagger.on_radar) || ball
    }

    /// Seconds left on your crown, if you wear one.
    pub(super) fn crown_time_left(&self) -> Option<f32> {
        self.crown_deadline
            .map(|d| (d.wrapping_sub(self.world.tick) as i32).max(0) as f32 / 100.0)
    }

    /// Rides on the host while attached; reports your crown running out.
    fn turret_and_crown(&mut self) {
        if let Some(host) = self.attached_to {
            match self.world.ship_index(host) {
                Some(h) if self.world.ships[h].is_alive() => {
                    let (pos, vel) = (self.world.ships[h].pos, self.world.ships[h].vel);
                    let i = self.me_index();
                    let me = &mut self.world.ships[i];
                    me.pos = pos;
                    me.vel = vel;
                }
                // Host gone or dead: the server detaches us; stop following meanwhile.
                _ => self.attached_to = None,
            }
        }
        if let Some(d) = self.crown_deadline
            && (self.world.tick.wrapping_sub(d) as i32) >= 0
        {
            self.crown_deadline = None;
            if let Some(net) = self.net.as_mut() {
                net.session.crown_expired();
                net.flush();
            }
        }
    }

    /// Applies saved settings that can change mid-game.
    pub fn apply_settings(
        &mut self,
        scale: Option<u32>,
        volume: u32,
        macros: Vec<(super::input::Binding, String)>,
        palette: super::palette::PaletteKind,
        ui_scale_extra: u32,
    ) {
        self.palette = palette;
        self.ui_scale_extra = ui_scale_extra.min(4);
        if let Some(s) = scale {
            self.scale = s.clamp(1, 8);
        }
        if let Some(a) = self.audio.as_mut() {
            a.set_volume(volume);
        }
        self.macros = macros;
    }

    /// Your ship as the ball code needs it.
    fn ball_player(&self) -> BallPlayer {
        let me = self.me();
        let p = me.pos.pixels();
        let v = me.vel.to_wire();
        BallPlayer {
            pid: self.me_id as i16,
            ship: if self.spectating { 8 } else { me.kind },
            freq: me.freq,
            x: p.x,
            y: p.y,
            vx: v.x,
            vy: v.y,
            direction: me.direction(),
            can_play: me.is_alive() && !self.spectating,
        }
    }

    /// Sends what the ball code decided (pickups, shots, goals).
    fn send_ball_actions(&mut self, actions: Vec<BallAction>) {
        let Some(net) = self.net.as_mut() else { return };
        if actions.is_empty() {
            return;
        }
        let now = net.now_ms();
        for a in actions {
            match a {
                BallAction::Pickup { id, time } => net.session.pickup_ball(id, time),
                BallAction::Fire { id, pos, vel } => net.session.shoot_ball(now, id, pos, vel),
                BallAction::Goal { id, x, y } => net.session.goal(id, x, y),
            }
        }
        net.flush();
    }

    /// One tick of the balls: movement, pickups, goals, the carry timer.
    fn step_balls(&mut self) {
        if self.net.is_none() {
            return;
        }
        let me = self.ball_player();
        let now = self.world.tick;
        let Self {
            balls,
            ball_rules,
            world,
            ..
        } = self;
        let solid = |x: i32, y: i32, f: u16| world.solid_for(x, y, f);
        let goal = |x: i32, y: i32| world.map.get(x, y) == oss_sim::tile::GOAL;
        let actions = balls.step(now, &me, ball_rules, &solid, &goal);
        self.send_ball_actions(actions);
    }

    /// A player's team (yours if unknown).
    fn player_freq(&self, pid: i16) -> u16 {
        self.net
            .as_ref()
            .and_then(|n| n.session.player(pid))
            .map_or(self.me().freq, |p| p.freq as u16)
    }

    /// `Radar:MapZoomFactor`, online.
    pub(super) fn map_zoom(&self) -> Option<u32> {
        let z = self.net.as_ref()?.session.settings()?.map_zoom_factor();
        (z > 0).then_some(z as u32)
    }

    /// `Flag:HideFlags`: spectators don't see dropped flags.
    pub(super) fn hide_flags(&self) -> bool {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .is_some_and(|s| s.hide_flags() != 0)
    }

    /// `Flag:CarryFlags` (0 offline).
    fn carry_flags(&self) -> u8 {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .map_or(0, |s| s.carry_flags())
    }

    /// `Flag:FlagDropDelay` in ticks (0 = never).
    fn flag_drop_delay(&self) -> i32 {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .map_or(0, |s| s.flag_drop_delay())
    }

    /// Flags you carry, as the server last said.
    pub(super) fn carried_flags(&self) -> u32 {
        self.net
            .as_ref()
            .and_then(|n| n.session.me())
            .map_or(0, |p| p.flags.max(0) as u32)
    }

    /// Seconds until your carried flags drop, if timed.
    pub(super) fn flag_time_left(&self) -> Option<f32> {
        self.flag_deadline.map(|d| (d - self.clock).max(0.0))
    }

    /// Whether flags show and can be taken: not during `Flag:EnterGameFlaggingDelay`
    /// after entering, nor while the server has been silent for `Flag:FlagBlankDelay`.
    pub(super) fn flags_visible(&self) -> bool {
        let Some(net) = self.net.as_ref() else {
            return true;
        };
        let Some(cs) = net.session.settings() else {
            return true;
        };
        let enter = cs.enter_game_flagging_delay().max(0) as f32 / 100.0;
        let blank = cs.flag_blank_delay().max(0) as u64 * 10;
        let quiet = net.session.ms_since_data(net.now_ms());
        self.clock >= enter && (blank == 0 || quiet < blank)
    }

    /// `Flag:NoDataFlagDropDelay`: drop carried flags once the server has been
    /// silent that long (once per silence).
    fn drop_flags_on_silence(&mut self) {
        let Some(net) = self.net.as_mut() else { return };
        let Some(delay) = net
            .session
            .settings()
            .map(|cs| cs.no_data_flag_drop_delay())
        else {
            return;
        };
        let quiet = net.session.ms_since_data(net.now_ms());
        if delay <= 0 || quiet < delay as u64 * 10 {
            self.dropped_for_silence = false;
            return;
        }
        let carried = net.session.me().is_some_and(|p| p.flags > 0);
        if carried && !self.dropped_for_silence {
            self.dropped_for_silence = true;
            self.flag_deadline = None;
            net.session.drop_flags();
            net.flush();
        }
    }

    /// Asks for flags your ship touches, and drops carried flags when their time
    /// runs out.
    fn check_flags(&mut self) {
        self.drop_flags_on_silence();
        if self.net.is_none() || self.spectating || !self.flags_visible() {
            return;
        }
        let me = self.me();
        if !me.is_alive() {
            return;
        }
        let p = me.pos.pixels();
        let toucher = Toucher {
            x: p.x,
            y: p.y,
            radius: self.ship_radius(me.id, me.kind),
            freq: me.freq,
            carried: self.carried_flags(),
        };
        let carry = self.carry_flags();
        let wanted = self.flags.touched(toucher, carry, self.clock);
        let expired = self.flag_deadline.is_some_and(|d| self.clock >= d);
        let Some(net) = self.net.as_mut() else { return };
        for id in wanted {
            net.session.pickup_flag(id);
        }
        if expired {
            self.flag_deadline = None;
            net.session.drop_flags();
        }
        net.flush();
    }

    /// Online: the server put us in a different arena (`?go`, or a server-side move).
    /// Everything the old arena owned goes now — its remote ships, bricks, flags,
    /// balls, turrets and crowns, and its LVZ objects together with the textures they
    /// uploaded, which until this existed stayed on the GPU for the rest of the
    /// session. Our own ship and the old map stay on screen until the new arena's map
    /// arrives at [`Sandbox::enter_arena`]; the arena gives us a new player id, so the
    /// ship takes it with it.
    fn leave_arena(&mut self, pid: i16) {
        log::info!(
            "leaving arena: dropping {} remote ship(s), {} LVZ object(s), {} LVZ image(s),              {} crowned player(s), {} turret(s)",
            self.world
                .ships
                .iter()
                .filter(|s| s.id != self.me_id)
                .count(),
            self.lvz.objects.len(),
            self.lvz.images.len(),
            self.crowned.len(),
            self.attachments.len(),
        );
        self.arena_change = true;
        self.playout.clear();
        self.hidden_alive.clear();
        let mut out = self.pack_host.arena(None);
        // The session dropped the last arena's pack settings.
        out.extend(self.pack_host.settings(None, None));
        self.pack_requests(out);
        let new_id = if self.is_replay() {
            self.me_id
        } else {
            pid as u16
        };
        self.world.ships.retain(|s| s.id == self.me_id);
        match self.world.ships.first_mut() {
            Some(s) => s.id = new_id,
            // Nothing to carry over (we were a spectator the world never held): the
            // screen still needs a ship to take its camera from until the new arena
            // builds its own.
            None => {
                let i = self.world.add_remote_ship(new_id, 0, 0);
                self.world.ships[i].takes_damage = false;
            }
        }
        self.me_id = new_id;
        self.world.clear_bricks();
        self.brick_count = 0;
        self.lvz.clear();
        self.object_log.clear();
        self.worn.clear();
        self.extra_lvz.clear();
        self.flags = Flags::new(Vec::new());
        self.flag_deadline = None;
        self.balls = Balls::default();
        self.attached_to = None;
        self.attachments.clear();
        self.crowned.clear();
        self.crown_deadline = None;
        self.effects.clear();
        self.statbox = StatBox::default();
        self.last_killed = None;
        self.last_killer = None;
    }

    /// Online: the new arena's map, settings and player list are all in, so the world
    /// is rebuilt around them. The atlas is left to [`Sandbox::rebuild_art`] on the
    /// next frame, which is where this has a renderer to hand.
    fn enter_arena(&mut self) {
        // A list of the arenas seen from the last one is stale in this one.
        self.arena_list = None;
        let Some(net) = self.net.as_ref() else { return };
        let (Some((_, map_bytes)), Some(settings)) =
            (net.map.clone(), net.session.settings().cloned())
        else {
            log::warn!("entered an arena with no map or no settings; keeping the old one");
            return;
        };
        let green_seed = net.seeds.map_or(0, |s| s.0);
        let (mut world, objects) = arena_world(&map_bytes, &settings, green_seed);
        world.set_tick(net.session.server_ticks(net.now_ms()));
        world.player_count = Some(net.session.players().count() as u32);
        if let Some((_, door_seed, timestamp)) = net.seeds {
            world.sync_doors(door_seed, timestamp);
        }
        let replay = net.is_replay();
        let me = net.session.me().cloned();
        let freq = me.as_ref().map_or(0, |p| p.freq as u16);
        if let Some((center, radius)) = spawn_area(&settings, freq) {
            world.spawn_center = center;
            world.spawn_radius = radius;
        }
        for p in net.session.players() {
            if (replay || Some(p.pid) != me.as_ref().map(|m| m.pid)) && p.ship != SPECTATOR {
                world.add_remote_ship(p.pid as u16, p.ship, p.freq as u16);
            }
        }
        let own_ship = match (replay, &me) {
            (false, Some(p)) => p.ship,
            _ => SPECTATOR,
        };
        add_own_ship(&mut world, self.me_id, own_ship, freq);
        let level = oss_formats::Level::parse(&map_bytes).ok();
        let tileset = level
            .as_ref()
            .and_then(|l| l.tileset.as_ref())
            .map(|t| t.bytes.clone());
        let tileset_changed = self.tileset != tileset;
        self.tileset = tileset;
        self.objects = objects;
        self.flags = Flags::new(
            self.objects
                .iter()
                .filter(|o| o.id == oss_sim::tile::FLAG)
                .map(|o| (o.x as i32, o.y as i32))
                .collect(),
        );
        self.ball_rules = BallRules::from_arena(&world.settings);
        self.world = world;
        self.spectating = own_ship == SPECTATOR;
        self.spec_follow = None;
        self.spec_cam = (8192.0, 8192.0);
        // The radar image always has to be built again; the atlas only when the new
        // map brought a different tileset. Watching a live `?go` showed it being built
        // twice per arena change otherwise — once for the LVZ teardown, then again
        // here for a tileset that had not moved.
        self.lvz.art_changed |= tileset_changed;
        self.map_revision += 1;
        // Packs read this map's walls from now on.
        self.pack_host.map_loaded();
        let (arena, map_name) = self
            .net
            .as_ref()
            .map(|n| {
                (
                    n.session.config().arena.clone(),
                    n.map.as_ref().map(|(name, _)| name.clone()),
                )
            })
            .unwrap_or_default();
        let arena = arena.unwrap_or_else(|| "(public)".into());
        log::info!(
            "entered arena {arena}: map {} ({} bytes, crc {:08x}, {} objects, tileset {}),              {} player(s), {} ship(s), map revision {}",
            map_name.unwrap_or_else(|| "?".into()),
            map_bytes.len(),
            oss_proto::checksum::crc32(&map_bytes),
            self.objects.len(),
            match &self.tileset {
                Some(t) => format!("{} bytes", t.len()),
                None => "none (bundled tiles)".to_string(),
            },
            self.net.as_ref().map_or(0, |n| n.session.players().count()),
            self.world.ships.len(),
            self.map_revision,
        );
        self.message(format!("Entered arena {arena}."), color::GREEN);
        self.packs_enter_arena();
    }

    /// Adds an LVZ file's objects (logged and skipped if it doesn't parse).
    /// Leaves the zone, when this game is an online one.
    pub fn disconnect(&mut self) {
        let out = self.pack_host.unload_all();
        self.pack_requests(out);
        if let Some(net) = self.net.as_mut() {
            net.disconnect();
        }
    }

    /// `--pack <dir|zip>`: a loose pack for development, checked like a
    /// downloaded one (a directory may omit `[files]`). A bad pack is
    /// reported and left out; the game goes on.
    pub fn load_local_pack(&mut self, path: &std::path::Path) {
        let loaded = oss_session::pack::load_local(path);
        if let Some(w) = self.pack_watch.as_mut() {
            w.add(path, loaded.as_ref().ok());
        }
        match loaded {
            Ok(pack) => {
                log::info!(
                    "pack {} {} loaded from {}",
                    pack.manifest.name,
                    pack.manifest.version,
                    path.display()
                );
                if self.pack_list.local(&pack, LOCAL_PACK_IDX) {
                    // Counted once it starts, on the first frame.
                    self.pack_pending.push(pack.clone());
                } else {
                    self.count_off(&pack.manifest.pack_id);
                }
                self.packs.push(pack);
            }
            Err(e) => self.message(format!("{}: {e}", path.display()), color::RED),
        }
    }

    /// Once no listed pack is still being fetched, says in one chat line how
    /// many packs arrived since the last time: `Packs loaded (3).`, or
    /// `Packs loaded (3, 1 off).` when the player left some off. A pack that
    /// failed or stopped has its own red line, and isn't counted.
    ///
    /// A pack still downloading [`PACK_BATCH_WAIT_S`] after the batch began
    /// stops holding it back: the line is written for what came, and that
    /// pack gets a red line of its own (once), and is counted in a later line
    /// if it arrives.
    fn say_packs_loaded(&mut self) {
        use crate::game::pack_list::State;
        let waiting: Vec<String> = self
            .pack_list
            .rows
            .iter()
            .filter(|r| r.state == State::Fetching && !self.packs_late.contains(&r.pack_id))
            .map(|r| r.pack_id.clone())
            .collect();
        let late = self
            .pack_batch
            .since
            .is_some_and(|t| self.clock - t >= PACK_BATCH_WAIT_S);
        if !waiting.is_empty() && !late {
            return;
        }
        for id in waiting {
            log::warn!("pack {id}: still downloading after {PACK_BATCH_WAIT_S} s");
            self.message(
                format!("Pack {id} is still downloading; it starts when it arrives."),
                color::RED,
            );
            self.packs_late.insert(id);
        }
        let PackBatch { loaded, off, .. } = std::mem::take(&mut self.pack_batch);
        if loaded + off == 0 {
            return;
        }
        let text = if off == 0 {
            format!("Packs loaded ({loaded}).")
        } else {
            format!("Packs loaded ({loaded}, {off} off).")
        };
        self.message(text, color::GREEN);
        // Once per zone: where to turn the zone's held-back scripts on.
        if let Some(line) = self.pack_list.scripts_notice() {
            self.message(line, color::YELLOW);
        }
    }

    /// A pack was started: it counts towards "Packs loaded" only if its
    /// script is running. One that is missing or stopped at load has its own
    /// red line already.
    fn count_started(&mut self, pack_id: &str) {
        if self.pack_host.is_running(pack_id) {
            self.pack_batch.loaded += 1;
            self.pack_batch.since.get_or_insert(self.clock);
        }
    }

    /// A pack that is here but not started: the player turned it off, or
    /// "Show cosmetics" is holding it back.
    fn count_off(&mut self, pack_id: &str) {
        use crate::game::pack_list::State;
        let state = self.pack_list.zone_row(pack_id).map(|r| r.state.clone());
        if state == Some(State::Held) {
            log::info!("pack {pack_id} is held back: Show cosmetics is off");
        } else if state == Some(State::ScriptsHeld) {
            log::info!("pack {pack_id}: its script is held back by Zone scripts");
        } else if state == Some(State::Style) {
            log::info!("pack {pack_id} is a HUD style not picked in this zone");
        } else {
            log::info!("pack {pack_id} is off, as the player left it");
        }
        self.pack_batch.off += 1;
        self.pack_batch.since.get_or_insert(self.clock);
    }

    /// A live swap or removal (`LEVEL_FILE`) changed the arena's level files:
    /// the objects, images and sheet replacements are rebuilt from the
    /// session's list, in order, and the server's last word on each object
    /// in this stay is put back. Entry copies still waiting to load are in
    /// that list already (the session notes each one it reports), so they
    /// are dropped here. A swapped file is never cached: it reaches the game
    /// only through this list, and the next entry takes the arena's files
    /// from the zone again.
    fn wear_level_files(&mut self) {
        let Some(net) = self.net.as_ref() else { return };
        let files: Vec<(String, [u8; 32], Vec<u8>)> = net
            .session
            .level_files()
            .files()
            .iter()
            .map(|f| (f.name.clone(), f.sha256, f.data.clone()))
            .collect();
        log::info!("level files: wearing {} file(s)", files.len());
        self.lvz.clear();
        self.worn.clear();
        for (name, sha, data) in &files {
            self.add_lvz(name, data);
            self.worn.insert(name.clone(), *sha);
        }
        for (name, data) in std::mem::take(&mut self.extra_lvz) {
            self.add_lvz(&name, &data);
            self.extra_lvz.push((name, data));
        }
        self.lvz.replay(&self.object_log, self.clock);
    }

    /// The first arena of the connection: its level files as the session
    /// holds them, with any live swap or removal that came while the
    /// connecting screen was up already applied, then whatever entry copies
    /// are still waiting.
    fn wear_first_arena(&mut self, waiting: Vec<(String, Vec<u8>)>) {
        self.wear_level_files();
        self.wear_entry_files(waiting);
    }

    /// Entry copies of the arena's level files, as they arrive. One already
    /// worn (loaded from the session's list by a rebuild) is not loaded
    /// again, and one a live swap or removal in this arena decided is left
    /// out: the swap wins.
    fn wear_entry_files(&mut self, files: Vec<(String, Vec<u8>)>) {
        for (name, data) in files {
            if self
                .net
                .as_ref()
                .is_some_and(|n| n.session.level_files().decided(&name))
            {
                log::info!("{name}: entry copy dropped, a live swap decided it");
                continue;
            }
            let sha = oss_session::level_files::sha256(&data);
            if self.worn.get(&name) == Some(&sha) {
                continue;
            }
            self.add_lvz(&name, &data);
            self.worn.insert(name, sha);
        }
    }

    /// Loads a level file by hand (`--lvz`): kept for this arena, and worn
    /// again after a live swap rebuilds the arena's own files.
    pub fn load_lvz(&mut self, name: &str, data: &[u8]) {
        self.extra_lvz.push((name.to_owned(), data.to_vec()));
        self.add_lvz(name, data);
    }

    fn add_lvz(&mut self, name: &str, data: &[u8]) {
        match self.lvz.add_file(name, data, self.clock) {
            // The shown count is the useful half: an object whose mode is
            // SHOW_ALWAYS or an arena/zone entry is drawn as soon as the file
            // loads, while a SERVER_CONTROLLED one waits to be toggled.
            Ok(n) => {
                // The waiting count is only meaningful after the arena's last file:
                // a pack that defines objects in one `.lvz` and their graphics in
                // another leaves images waiting until the second one lands.
                let waiting = match self.lvz.unresolved_images() {
                    0 => String::new(),
                    n => {
                        let mut names = self.lvz.unresolved_image_names();
                        let more = names.len().saturating_sub(4);
                        names.truncate(4);
                        let more = if more == 0 {
                            String::new()
                        } else {
                            format!(" and {more} more")
                        };
                        format!(", {n} image(s) waiting for {}{more}", names.join(", "))
                    }
                };
                log::info!(
                    "{name}: {n} LVZ objects ({} of {} shown){waiting}",
                    self.lvz.shown().count(),
                    self.lvz.objects.len()
                )
            }
            Err(e) => log::warn!("LVZ {e}"),
        }
    }

    /// Online, keeps the world's tick count on the server's clock (see
    /// [`clock::ClockSync`]), and logs jumps and finished corrections at info so
    /// they can be measured in the browser too. `dt` is the real time this frame
    /// covered, already in `acc`.
    fn sync_clock(&mut self, dt: Duration) {
        let Some(net) = self.net.as_ref() else { return };
        let server = net.session.server_ticks(net.now_ms());
        let (tick, acc) = (&mut self.world.tick, &mut self.acc);
        if let Some(fix) = self.clock_sync.frame(tick, acc, server, dt, self.clock) {
            self.clock_log.write(self.clock, fix);
        }
    }

    /// Reports what your ship did this tick (weapons, death) to the server.
    fn report(&mut self, events: &[Event]) {
        let Some(net) = self.net.as_mut() else { return };
        let i = self.world.ship_index(self.me_id).unwrap_or(0);
        let me = &self.world.ships[i];
        let now = net.now_ms();
        for e in events {
            if let Some(w) = weapon_for(e, me) {
                net.session.send_position(now, &own_position(me, Some(w)));
            }
            if let Event::GreenTaken { ship, x, y, prize } = e
                && *ship == self.me_id
            {
                net.session.send_take_green(now, *x, *y, *prize);
            }
            if let Event::ShipKilled { ship, killer, .. } = e
                && *ship == self.me_id
            {
                net.session
                    .send_death(*killer as i16, me.bounty.min(u16::MAX as u32) as u16);
                net.flush();
            }
        }
    }

    fn send_position_if_due(&mut self) {
        if self.spectating {
            let (x, y) = self.spec_cam;
            if let Some(net) = self.net.as_mut() {
                let now = net.now_ms();
                if net.session.position_due(now) {
                    let pos = oss_session::OwnPosition {
                        x: x as i16,
                        y: y as i16,
                        ..Default::default()
                    };
                    net.session.send_position(now, &pos);
                }
            }
            return;
        }
        let i = self.me_index();
        let Some(net) = self.net.as_mut() else { return };
        let now = net.now_ms();
        if net.session.position_due(now) {
            net.session
                .send_position(now, &own_position(&self.world.ships[i], None));
        }
    }

    // --- Sound and effects -------------------------------------------------------------------

    fn update_engine_sound(&mut self) {
        let ship = self.me();
        let on = ship.is_alive() && !self.spectating && self.display.engine_sounds;
        let (fwd, rev) = match (on, ship.thrusting) {
            (true, 1) => (Some("thrust"), None),
            (true, -1) => (None, Some("rev")),
            _ => (None, None),
        };
        let gain = if ship.afterburning { 0.55 } else { 0.4 };
        let rate = if self.cosmetics.engine_pitch {
            engine_rate(ship.vel.to_wire().length(), ship.stats.speed)
        } else {
            1.0
        };
        if let Some(a) = self.audio.as_mut() {
            a.set_loop(0, fwd, gain, rate);
            a.set_loop(1, rev, gain, rate);
        }
    }

    fn handle_events(&mut self, events: &[Event]) {
        let me = self.me_id;
        // A bomb went off this tick and you took damage: a bomb hit you.
        let bomb = events.iter().any(|e| {
            matches!(
                e,
                Event::Explosion {
                    kind: ProjectileKind::Bomb | ProjectileKind::Mine | ProjectileKind::Thor,
                    ..
                }
            )
        });
        if bomb
            && events
                .iter()
                .any(|e| matches!(e, Event::ShipHit { ship, .. } if *ship == me))
        {
            self.jitter_left = self.jitter_time();
        }
        let ship_pos = |w: &World, id: u16| w.ships.iter().find(|s| s.id == id).map(|s| s.pos);
        for e in events {
            match e {
                Event::FiredGun { ship, level, .. } => {
                    let at = ship_pos(&self.world, *ship);
                    self.sound(&format!("gun{}", (*level).min(3) + 1), 0.8, at);
                }
                Event::FiredBomb { ship, level } => {
                    let at = ship_pos(&self.world, *ship);
                    let emp = self
                        .world
                        .ships
                        .iter()
                        .find(|s| s.id == *ship)
                        .is_some_and(|s| self.world.settings.ships[s.kind as usize].emp_bomb);
                    let name = if emp { "ebomb" } else { "bomb" };
                    self.sound(&format!("{name}{}", (*level).min(3) + 1), 0.9, at);
                }
                Event::LaidMine { ship, level } => {
                    let at = ship_pos(&self.world, *ship);
                    self.sound(&format!("mine{}", (*level).min(3) + 1), 0.9, at);
                }
                Event::BurstFired { ship } => {
                    self.sound("burst", 0.9, ship_pos(&self.world, *ship))
                }
                Event::ThorFired { ship } => self.sound("thor", 0.9, ship_pos(&self.world, *ship)),
                Event::DecoyLaunched { ship } => {
                    self.sound("decoy", 0.9, ship_pos(&self.world, *ship))
                }
                Event::RocketStarted { ship } => {
                    self.sound("rocket1", 0.9, ship_pos(&self.world, *ship))
                }
                Event::Repelled { ship, pos } => {
                    let (x, y) = pos.to_f32();
                    self.effect(EffectKind::Repel, x, y);
                    self.sound("repel", 0.9, ship_pos(&self.world, *ship));
                }
                Event::BrickDropped { ship, x, y, .. } => {
                    self.map_revision += 1;
                    if *ship == me
                        && let Some(net) = self.net.as_mut()
                    {
                        net.session.send_brick(*x as i16, *y as i16);
                    }
                }
                Event::PortalPlaced { ship, .. } if *ship == me => self.sound("warppnt", 0.9, None),
                Event::Warped { ship, from, to } => {
                    let (x, y) = from.to_f32();
                    self.effect(EffectKind::Warp, x, y);
                    if *ship == me {
                        let (x, y) = to.to_f32();
                        self.effect(EffectKind::Warp, x, y);
                        self.sound("warp", 1.0, None);
                    }
                }
                Event::Antiwarped { ship } if *ship == me => {
                    self.message("Warp blocked by enemy antiwarp.", color::YELLOW)
                }
                Event::WarpNeedsEnergy { ship } if *ship == me => {
                    self.message("Not enough energy to warp.", color::YELLOW)
                }
                Event::MultifireToggled { on, ship } if *ship == me => {
                    self.sound(if *on { "multion" } else { "multioff" }, 0.8, None);
                }
                Event::Toggled {
                    ship,
                    toggle: t,
                    on,
                } if *ship == me => {
                    let name = match (*on, *t) {
                        (false, _) => "off",
                        (true, toggle::STEALTH) => "stealth",
                        (true, toggle::CLOAK) => "cloak",
                        (true, toggle::XRADAR) => "xradar",
                        (true, _) => "antiwarp",
                    };
                    self.sound(name, 0.8, None);
                }
                Event::PrizeTaken { ship, prize } if *ship == me => {
                    self.sound("prize", 0.8, None);
                    if let Some(p) = Prize::from_id(prize.unsigned_abs().min(255) as u8) {
                        let c = if *prize < 0 {
                            color::YELLOW
                        } else {
                            color::GREEN
                        };
                        self.message(p.message(*prize < 0), c);
                        if p == Prize::Warp && *prize > 0 {
                            self.spawn_warp_effect();
                        }
                    }
                }
                // Continuum only plays the bounce sound for hard hits (>= 3 tiles/s).
                Event::WallBounce { ship, speed } if *ship == me && *speed >= 480 => {
                    self.sound("bounce", 0.7, None);
                }
                Event::Explosion { pos, kind, emp, .. } => {
                    let (x, y) = pos.to_f32();
                    let (effect, name) = match kind {
                        ProjectileKind::Bullet
                        | ProjectileKind::Shrapnel
                        | ProjectileKind::Burst => (EffectKind::BulletExplosion, "explode0"),
                        _ if *emp => (EffectKind::EmpExplosion, "ebombex"),
                        _ => (EffectKind::BombExplosion, "explode2"),
                    };
                    self.effect(effect, x, y);
                    self.sound(name, 0.9, Some(*pos));
                }
                Event::ShipKilled {
                    pos, ship, killer, ..
                } => {
                    if *ship == me {
                        self.lvz
                            .trigger(oss_proto::objects::mode::DEATH, self.clock);
                    } else if *killer == me {
                        self.lvz.trigger(oss_proto::objects::mode::KILL, self.clock);
                    }
                    let (x, y) = pos.to_f32();
                    self.effect(EffectKind::ShipExplosion, x, y);
                    self.sound("explode1", 1.0, Some(*pos));
                }
                Event::Respawned { ship } if *ship == me => self.spawn_warp_effect(),
                Event::DoorsChanged { .. } => self.map_revision += 1,
                _ => {}
            }
        }
    }

    fn spawn_exhaust(&mut self) {
        if !self.world.tick.is_multiple_of(4) {
            return;
        }
        let mut puffs = Vec::new();
        for ship in &self.world.ships {
            if !ship.is_alive() || ship.thrusting == 0 {
                continue;
            }
            let rocket = oss_sim::ship::active(self.world.tick, ship.rocket_end_tick);
            let h = oss_sim::fixed::DIRECTION_HEADINGS[ship.direction() as usize];
            let back = if ship.thrusting > 0 { -1.0 } else { 1.0 };
            let (x, y) = ship.pos.to_f32();
            let one = oss_sim::fixed::UNIT_ONE as f32;
            let (hx, hy) = (h.x as f32 / one, h.y as f32 / one);
            let kind = if rocket {
                EffectKind::RocketExhaust
            } else {
                EffectKind::Exhaust
            };
            puffs.push((kind, x + hx * 14.0 * back, y + hy * 14.0 * back));
        }
        for (kind, x, y) in puffs {
            self.effect(kind, x, y);
        }
    }

    /// With the trails effect on, a puff behind every bomb, mine and thor in
    /// flight every other tick. Only drawn here: nothing is sent.
    fn spawn_trails(&mut self) {
        if !self.cosmetics.trails || !self.world.tick.is_multiple_of(2) {
            return;
        }
        let puffs: Vec<_> = self
            .world
            .projectiles
            .iter()
            .filter(|p| leaves_trail(p.kind, p.vel != Default::default()))
            .map(|p| {
                let (x, y) = p.pos.to_f32();
                (EffectKind::Trail(p.level.min(3)), x, y)
            })
            .collect();
        for (kind, x, y) in puffs {
            self.effect(kind, x, y);
        }
    }

    // --- Drawing ----------------------------------------------------------------------------

    /// Queues the whole frame on the renderer and returns the starfield parameters.
    pub fn draw(&mut self, r: &mut Renderer) -> StarParams {
        self.banners.player = banner_seq::PlayerOptions::from_display(&self.display);
        self.pacing.drawn(Instant::now());
        let alpha = self.acc.as_secs_f32() / TICK.as_secs_f32();
        let cam = self.camera(alpha);
        let tints = self.palette.text_tints();
        // Before the canvases below take a copy of `self.atlas`, or they spend the
        // frame drawing the old atlas with the new art's regions.
        self.lvz.upload(r);
        // A lighting pack turned on or off (or replaced) rebuilds the atlas,
        // which is where its look and masks are applied.
        let lit_by = self
            .lighting_pack()
            .map(|p| (p.manifest.pack_id.clone(), p.content_hash));
        if lit_by != self.lit_wanted {
            self.lit_wanted = lit_by;
            self.pack_sheets_changed = true;
        }
        // So do packs with stock sheets starting or stopping.
        if self.note_sheet_packs() {
            self.pack_sheets_changed = true;
        }
        if self.lvz.art_changed || self.pack_sheets_changed {
            self.lvz.art_changed = false;
            self.pack_sheets_changed = false;
            self.rebuild_art(r);
        }
        let world = view::world_rect(r.size(), self.scale, self.view_cap());
        self.world_view = world.view;
        self.world_inside = Some(world.inside);
        let mut c = Canvas::new(&self.art, self.atlas, r.size(), self.scale, cam);
        c.limit_to(&world);
        c.tints = tints;
        if let Some(net) = self.net.as_mut() {
            net.session.set_resolution(world.resolution());
        }
        // The interface (HUD, text, stat box, LVZ screen objects) can be drawn larger
        // than the world for readability.
        let mut ui = Canvas::new(
            &self.art,
            self.atlas,
            r.size(),
            self.scale + self.ui_scale_extra,
            cam,
        );
        ui.tints = tints;
        self.radar_line = hud::radar_text(ui.cam.0, ui.cam.1);
        let chat_top = self.lay_out_frame(&ui);
        self.screen_refs = hud::screen_refs(
            &ui,
            self.statbox_corner,
            chat_top,
            self.spectating,
            &self.radar_line,
        );
        self.hud_layout.move_refs(&mut self.screen_refs);
        // Lighting only where a zone's pack turns it on, and the player hasn't
        // turned it off; otherwise the world is drawn as it always was.
        let lit = self.lit_by.is_some() && self.lighting_caps.any();
        if lit {
            r.begin_world(self.lighting_caps.shares());
        }
        view::draw_map(self, &c, &ui, r);
        // Shapes that follow a ship are placed where this frame draws it.
        self.pack_host.place_ships(&self.world, alpha);
        // API 2 packs' under layer: over the map, under ships and names.
        self.draw_packs(oss_sandbox::Layer::Under, &c, &ui, r);
        view::draw_world(self, &c, &ui, r, alpha);
        if lit {
            r.end_world();
        }
        c.draw_bars(r, &world);
        self.draw_packs(oss_sandbox::Layer::World, &c, &ui, r);
        self.draw_interface(&c, &ui, r);
        self.draw_arena_list(&ui, r);
        if self.menu {
            self.draw_menu(&ui, r);
        }
        if self.news_open {
            self.draw_news(&ui, r);
        }
        if self.pack_list.open {
            self.draw_packs_panel(&ui, r);
        }
        self.draw_arena_settings(&ui, r);
        self.draw_banner_editor(&ui, r);
        self.draw_hud_edit(&ui, r);
        if self.help_open {
            self.draw_help(&ui, r);
        }
        if let Some(url) = self.link_prompt.clone() {
            draw_link_prompt(&ui, r, &url);
        }
        self.banners.end_frame();
        StarParams {
            camera: [cam.0, cam.1],
            scale: c.scale,
        }
    }

    /// Lays out what the interface is drawn from this frame, before anything
    /// is drawn: the player list first, then the HUD's slots from the list's
    /// box as it is now, so a list that has just opened, or changed view,
    /// is laid out with the rest, and the boxes are drawn round the parts
    /// where they are this frame. Returns the top of the chat log.
    pub(super) fn lay_out_frame(&mut self, ui: &Canvas) -> f32 {
        self.lay_out_statbox(ui);
        let (classic, chat_top) = self.classic_hud(ui);
        self.lay_out_hud(classic);
        chat_top
    }

    /// Draws the interface over the world, from the layout of
    /// [`Sandbox::lay_out_frame`]: with Boxed HUD on, every box first, then
    /// the screen objects a zone put over the ships, then the HUD's parts,
    /// the packs' HUD layer, the player list and the log, and the LVZ layers
    /// over the gauges and the chat in Continuum's places among them. The
    /// packs' layer needs the renderer itself, so a test's recorder leaves
    /// it out.
    pub(super) fn draw_interface(&mut self, c: &Canvas, ui: &Canvas, r: &mut dyn Quads) {
        let (clock, refs) = (self.clock, self.screen_refs);
        hud::draw_boxes(self, ui, r);
        // The world drew the map objects of this layer; the screen objects,
        // which a zone put over the ships, go over the boxes as they would
        // over the world, so no box hides one (`hud::lvz_in_world`). Those
        // put under the ships stay under the boxes too. Drawn after a view
        // cap's bars, they are kept inside the world, as the bars keep them
        // with Boxed HUD off.
        if self.hud.boxed {
            self.lvz.draw_only(
                layer::AFTER_SHIPS,
                Objects::Screen,
                c,
                ui,
                r,
                clock,
                &refs,
                self.world_inside,
            );
        }
        hud::draw(self, ui, r);
        self.draw_panel_frames(ui, r);
        if let Some(gpu) = r.renderer() {
            self.draw_packs(oss_sandbox::Layer::Hud, c, ui, gpu);
        }
        self.lvz.draw(layer::AFTER_GAUGES, c, ui, r, clock, &refs);
        self.draw_statbox(ui, r);
        self.draw_log(ui, r);
        self.draw_centre_note(ui, r);
        self.lvz.draw(layer::AFTER_CHAT, c, ui, r, clock, &refs);
        self.lvz.draw(layer::TOP_MOST, c, ui, r, clock, &refs);
    }

    /// The view cap in force: the zone's when it sets one, else the player's own.
    fn view_cap(&self) -> (u16, u16) {
        let zone = self.net.as_ref().map_or((0, 0), |n| n.session.view_cap());
        if zone != (0, 0) {
            zone
        } else {
            self.view_cap_local
        }
    }

    /// Whose point of view the stat box takes: yours, or the recorder's in a replay.
    fn viewer_pid(&self) -> i16 {
        if self.me_id == REPLAY_VIEWER {
            self.net
                .as_ref()
                .and_then(|n| n.session.pid())
                .unwrap_or(-1)
        } else {
            self.me_id as i16
        }
    }

    /// Whether this is a replay being played back.
    pub(super) fn is_replay(&self) -> bool {
        self.me_id == REPLAY_VIEWER
    }

    /// Recording the visit to a replay file.
    pub(super) fn recording(&self) -> bool {
        self.net.as_ref().is_some_and(|n| n.session.recording())
    }

    /// The players the stat box lists: everyone in the arena online, just you offline.
    fn statbox_entries(&self) -> Vec<statbox::Entry> {
        let Some(net) = self.net.as_ref() else {
            let me = self.me();
            return vec![statbox::Entry {
                pid: self.me_id as i16,
                name: "You".into(),
                freq: me.freq as i16,
                kill_points: me.bounty.min(i32::MAX as u32) as i32,
                ..Default::default()
            }];
        };
        let staff = self.display.staff_markers;
        net.session
            .players()
            .map(|p| statbox::Entry {
                pid: p.pid,
                name: p.name.clone(),
                staff: if staff {
                    net.session.staff_tag(p.pid)
                } else {
                    None
                },
                squad: p.squad.clone(),
                spectator: p.ship == SPECTATOR,
                freq: p.freq,
                kill_points: p.kill_points,
                flag_points: p.flag_points,
                wins: p.wins,
                losses: p.losses,
                flags: p.flags,
            })
            .collect()
    }

    /// Lays the player list out for this frame, before the HUD is laid out
    /// from its box (see [`Sandbox::lay_out_frame`]).
    fn lay_out_statbox(&mut self, c: &Canvas) {
        let entries = self.statbox_entries();
        self.statbox.set_rows(self.display.statbox_rows as usize);
        // The log's own rows and the typing line under them.
        let log_rows = self.chat.visible_rows(c.view_h, false) + 1 + self.ticker_shown() as usize;
        self.statbox.fit_to(c.view_h, log_rows);
        let layout = self.statbox.layout(self.viewer_pid(), &entries);
        if std::mem::take(&mut self.statbox_moved) {
            self.statbox_pick = Some(self.statbox.selected());
        }
        let Some(l) = layout else {
            // Measured: with the player list closed Continuum puts reference 3 at the
            // screen origin, on top of reference 0, rather than leaving it where the
            // box last was.
            self.statbox_corner = (0.0, 0.0);
            self.statbox_rect = None;
            self.statbox_layout = None;
            return;
        };
        let (x, y, w, h) = l.rect;
        self.statbox_corner = (x + w + 3.0, y + h);
        self.statbox_rect = Some((x, y, w + 3.0, h));
        self.statbox_layout = Some(l);
    }

    /// Draws the player list where [`Sandbox::lay_out_statbox`] put it this
    /// frame, moved as its slot is.
    fn draw_statbox(&mut self, c: &Canvas, r: &mut dyn Quads) {
        let Some(l) = self.statbox_layout.take() else {
            return;
        };
        if self.hud_layout.drawn(Slot::StatBox) {
            self.draw_statbox_from(&l, c, r);
        }
        self.statbox_layout = Some(l);
    }

    fn draw_statbox_from(&self, l: &statbox::Layout, c: &Canvas, r: &mut dyn Quads) {
        // at its slot's whole scale (lua-client-api 0.21.0)
        let r: &mut dyn Quads = &mut self.hud_layout.scaled(Slot::StatBox, c, r);
        let (x, y, w, h) = l.rect;
        // Moved as a whole while the player or a pack has its slot.
        let (dx, dy) = self.hud_layout.offset(Slot::StatBox);
        let (x, y) = (x + dx, y + dy);
        // Continuum's panel and rule, out of `colors.bm2`, as the Esc menu is.
        c.panel(r, x, y, w + 3.0, h);
        c.separator(r, x, l.separator + dy, w + 3.0);
        let tile = statbox::MARKER_TILE;
        let tiles = self.art.spectate.frame_count(tile, tile);
        for &(mx, my, m) in &l.markers {
            let (mx, my) = (mx + dx, my + dy);
            if m.tile() < tiles {
                let frame = self.art.spectate.frame(tile, tile, m.tile());
                c.ui(r, frame, mx, my, None, [1.0; 4]);
                continue;
            }
            // No `spectate.bm2` in the asset folders: a square still shows
            // the selection.
            let colour = match m {
                statbox::Marker::Selected => [0.95, 0.85, 0.2, 1.0],
                statbox::Marker::Spectator => [0.5, 0.5, 0.5, 1.0],
                statbox::Marker::SelectedSpectator => [0.95, 0.55, 0.2, 1.0],
            };
            c.rect(r, mx + 1.0, my + 1.0, 5.0, 5.0, colour);
        }
        for &(pid, bx, by) in &l.banners {
            self.draw_banner(c, r, Place::List, pid, bx + dx, by + dy, 1.0, 0.0);
        }
        for t in &l.texts {
            let width = t.text.chars().count() as f32 * 8.0;
            let x = match t.align {
                statbox::Align::Left => t.x,
                statbox::Align::Right => t.x - width,
                statbox::Align::Center => (t.x - width / 2.0).floor(),
            };
            c.text(r, x + dx, t.y + dy, t.color, &t.text);
        }
    }

    /// Draws `pid`'s banner at `place` with its top left at (`x`, `y`), each
    /// banner pixel `scale` units: the frame of their sequence this moment,
    /// or their classic banner. `dist` is how far a name tag is from the
    /// camera, for the budget of animated banners. Nothing without the
    /// game's colours or a banner.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_banner(
        &self,
        c: &Canvas,
        r: &mut dyn Quads,
        place: Place,
        pid: i16,
        x: f32,
        y: f32,
        scale: f32,
        dist: f32,
    ) {
        let (Some(palette), Some(net)) = (self.art.banner_palette.as_deref(), self.net.as_ref())
        else {
            return;
        };
        let t_ms = (f64::from(self.clock) * 1000.0) as u64;
        let Some(pixels) = self
            .banners
            .frame(place, pid, net.session.banner(pid), t_ms)
        else {
            return;
        };
        self.banners.want(place, pid, dist);
        for (bx, by, len, index) in banner::runs(pixels) {
            if index == 0 {
                continue;
            }
            let colour = banner::colour(palette, index);
            c.rect(
                r,
                x + bx as f32 * scale,
                y + by as f32 * scale,
                len as f32 * scale,
                scale,
                colour,
            );
        }
    }

    /// Where the log goes: its left edge, the top of its last row, its
    /// columns and rows, and whether the help ticker keeps its row above.
    /// Continuum's place and rows, as wide as the radar leaves, while its
    /// slot is the client's. Moved, and maybe narrowed, but with the same
    /// rows (the whole log while the menu is up) and the ticker's row,
    /// while only Boxed HUD moved it. Filling the slot when the player or a
    /// pack placed or sized it: a row on every line, as many columns as fit.
    pub(super) fn log_frame(&self, c: &Canvas) -> (f32, f32, usize, usize, bool) {
        let rows = self.chat.visible_rows(c.view_h, self.menu);
        match self.hud_layout.moved(Slot::Chat) {
            None => (
                0.0,
                c.view_h - 16.0,
                chat_width(c, hud::radar_shown(self)),
                rows,
                true,
            ),
            Some(m) if self.hud_layout.boxed_only(Slot::Chat) => {
                let y = (m.y + m.h) as f32 - hud::CHAT_LINE;
                let slot_rows = self.chat.visible_rows(c.view_h, false);
                (
                    m.x as f32,
                    y,
                    ((m.w - 4) / 8).max(1) as usize,
                    if self.menu {
                        rows.min(self.history_rows(m, y).max(slot_rows))
                    } else {
                        rows
                    },
                    true,
                )
            }
            Some(m) => {
                let (x, y, cols, rows) = hud::chat_in_slot(m);
                (x, y, cols, rows, false)
            }
        }
    }

    /// Boxed HUD: the most rows the log, its last row's top at `y` in the
    /// slot `m`, can show while the menu shows more of it than the slot
    /// holds: the rows in the slot, and those above its box. Those are not
    /// boxed: they start clear of the log's box ([`lift_above_box`]) and
    /// stop under the first box above the log, or the player list, with the
    /// gap boxes keep between them, the ticker's row above them included,
    /// so they never run over one.
    fn history_rows(&self, m: slots::Rect, y: f32) -> usize {
        let log = hud::box_of(m, hud::BOX_PAD);
        let list = hud::statbox_drawn(self)
            .map(|(x, y, w, h)| slots::Rect::new(x as i32, y as i32, w as i32, h as i32));
        let others = hud::boxes(self)
            .into_iter()
            .filter(|(slot, _)| *slot != Slot::Chat)
            .map(|(_, b)| b)
            .chain(list);
        let limit = others
            .filter(|b| b.x < log.x + log.w && log.x < b.x + b.w && b.y + b.h <= log.y)
            .map(|b| (b.y + b.h + hud::BOX_GAP) as f32)
            .fold(0.0, f32::max);
        // The line being typed puts the rows above it two pixels higher
        // (`draw_log`), which can leave one fewer in the slot.
        let typed = if self.chat.input.is_empty() { 0.0 } else { 2.0 };
        let in_slot = ((y - typed - m.y as f32) / hud::CHAT_LINE).floor() + 1.0;
        let above = ((history_top(m.y as f32) - limit) / hud::CHAT_LINE).floor();
        (in_slot.max(0.0) + above.max(0.0)) as usize
    }

    /// Boxed HUD with the menu up, while the box is only Boxed HUD's: the
    /// top of the log's slot, above which the log's rows are lifted so they
    /// clear its box's border (see [`lift_above_box`]). `None` draws the
    /// rows on, line after line.
    fn history_lift(&self) -> Option<f32> {
        if !self.menu || !self.hud.boxed {
            return None;
        }
        self.hud_layout
            .moved(Slot::Chat)
            .filter(|_| self.hud_layout.boxed_only(Slot::Chat))
            .map(|m| m.y as f32)
    }

    /// Whether the message log is drawn: Esc+F5 hides it, except while the
    /// menu is up.
    pub(super) fn log_shown(&self) -> bool {
        self.menu || self.display.messages
    }

    fn draw_log(&mut self, c: &Canvas, r: &mut dyn Quads) {
        self.link_spots.clear();
        // The log stops short of the radar, as in Continuum, and wraps there,
        // while its slot is the client's. In a slot someone moved or resized
        // it fills the slot: its last row on the slot's last line and a row
        // on every line above (a slot `lines` high shows that many), as many
        // columns as fit across. The tab strip takes a row inside it, and
        // the ticker shows only while its line fits.
        let (x0, mut y, width, mut rows, keep_ticker) = self.log_frame(c);
        if !self.chat.input.is_empty() {
            let line = &self.chat.input;
            // The line being typed wraps too, but cuts at the edge instead of at a
            // space so the cursor stays with the characters (nullspace).
            let colour = self.chat.input_color();
            let wrapped = chat::wrap(line, width, false);
            rows = rows.saturating_sub(wrapped.len());
            y -= 12.0 * (wrapped.len() - 1) as f32;
            for (i, part) in wrapped.iter().enumerate() {
                let cursor = if i + 1 == wrapped.len() && (self.clock * 2.0).fract() < 0.5 {
                    "_"
                } else {
                    ""
                };
                c.text(
                    r,
                    x0 + 4.0,
                    y + i as f32 * 12.0,
                    colour,
                    &format!("{part}{cursor}"),
                );
            }
            y -= 14.0;
            // A zone command being typed: what it takes and does, on one line
            // in blue, cut at the log's width.
            let hint = self
                .net
                .as_ref()
                .and_then(|n| chat::command_hint(line, n.session.commands()));
            if let Some(hint) = hint {
                let shown: String = hint.chars().take(width).collect();
                c.text(r, x0 + 4.0, y, COMMAND_HINT, &shown);
                rows = rows.saturating_sub(1);
                y -= 12.0;
            }
        }
        // The tab strip takes the top row while it shows: with the menu up, and
        // whenever a tab other than All is chosen, so the default log is
        // Continuum's to the pixel.
        let strip = self.menu || self.chat.tab() != chat::Tab::All;
        if strip {
            rows = rows.saturating_sub(1);
        }
        // Esc+F5 hides the log (the line being typed stays); the menu shows it
        // anyway, as it puts the whole log on screen.
        let chat_banners = self.banners.shows(Place::Chat);
        // A pack that took the slot draws the log itself, and one the player
        // hid shows only the line being typed, as Esc+F5 does.
        let shown = if self.log_shown() && self.hud_layout.drawn(Slot::Chat) {
            self.chat.lines_with_banners(width, rows, chat_banners)
        } else {
            Vec::new()
        };
        let log_drawn = self.log_shown() && self.hud_layout.drawn(Slot::Chat);
        let strip = strip && log_drawn;
        let log_bottom = y + 12.0;
        // Boxed HUD, menu up: the rows above the log's box clear its border.
        let mut lift = self.history_lift();
        for line in shown.iter().rev() {
            y = lift_above_box(y, &mut lift);
            if !line.prefix.is_empty() {
                c.text(r, x0 + 4.0, y, line.prefix_color, &line.prefix);
                // The banner sits 2 pixels before the name, in the slot the
                // column gained for it.
                if chat_banners && let Some(pid) = line.pid {
                    let pad = line.prefix.chars().take_while(|&ch| ch == ' ').count();
                    let name_x = x0 + 4.0 + pad as f32 * 8.0;
                    self.draw_banner(c, r, Place::Chat, pid, name_x - 14.0, y + 2.0, 1.0, 0.0);
                }
            }
            let x = x0 + 4.0 + line.prefix.chars().count() as f32 * 8.0;
            c.text(r, x, y, line.color, &line.text);
            for (a, b, url) in &line.links {
                let (lx, lw) = (x + *a as f32 * 8.0, (*b - *a) as f32 * 8.0);
                c.rect(r, lx, y + 10.0, lw, 1.0, LINK_UNDERLINE);
                self.link_spots
                    .push((Rect::new(lx, y - 1.0, lw, 12.0), url.clone()));
            }
            y -= 12.0;
        }
        if strip {
            y = lift_above_box(y, &mut lift);
            let mut x = x0 + 4.0;
            for tab in chat::Tab::ALL {
                let label = if self.chat.unread(tab) {
                    format!("{}*", tab.label())
                } else {
                    tab.label().to_string()
                };
                let shown = tab == self.chat.tab();
                let text = if shown {
                    format!("[{label}]")
                } else {
                    format!(" {label} ")
                };
                c.text(
                    r,
                    x,
                    y,
                    if shown { color::YELLOW } else { color::WHITE },
                    &text,
                );
                x += text.chars().count() as f32 * 8.0 + 8.0;
            }
            if self.menu {
                c.text(r, x, y, color::WHITE, "([ and ])");
            }
        }
        // The help ticker takes the row above the log (and above the tab
        // strip when that shows), the log's width.
        let ticker_y = lift_above_box(if strip { y - 12.0 } else { y }, &mut lift);
        // In a slot someone placed or sized, only while its line is inside
        // the slot; it keeps its row while only Boxed HUD moved the log.
        let ticker_fits = keep_ticker
            || self
                .hud_layout
                .moved(Slot::Chat)
                .is_none_or(|m| ticker_y >= m.y as f32);
        if self.hud_layout.drawn(Slot::Chat) && ticker_fits {
            self.draw_ticker(c, r, x0, ticker_y, width);
        }
        self.log_spot = log_drawn.then(|| {
            let top = y.min(log_bottom);
            Rect::new(x0, top, 4.0 + width as f32 * 8.0, log_bottom - top)
        });
        // The spectator line sits where the arena list's box does; the list is
        // what the player has just asked for, so it has the place to itself.
        if self.arena_list.is_some() {
            return;
        }
        // Under the frame-rate line when that is up: its detailed form is long
        // enough to reach the middle of the screen, where this line sits.
        let hint_y = if self.fps_view == hud::FpsView::Off {
            40.0
        } else {
            (hud::fps_line_y(hud::fps_list_bottom(self, c.view_w))
                + hud::fps_block_height(self.fps_view)
                + 2.0)
                .max(40.0)
        };
        if self.spectating
            && let Some(ship) = self.followed()
        {
            let name = self
                .net
                .as_ref()
                .and_then(|n| n.session.player(ship.id as i16))
                .map_or_else(|| "?".to_string(), |p| p.name.clone());
            let mut line = format!("Spectating {name}");
            if ship.is_alive() {
                line += &format!("  Engy:{}", ship.energy_points());
            }
            let x = ((c.view_w - line.len() as f32 * 8.0) / 2.0).floor();
            c.text(r, x, hint_y, color::YELLOW, &line);
        }
        // Spectating freely shows nothing here, as in the original; how to
        // move and follow is in the help ticker (Esc+F6) and the help page.
    }

    /// The zone's news, as a page over the game. Continuum opens it in a window of
    /// its own; this is our stand-in (Esc or Enter closes it, arrows scroll).
    fn draw_news(&self, c: &Canvas, r: &mut Renderer) {
        let width = ((c.view_w - 32.0) / 8.0).max(16.0) as usize;
        let rows = ((c.view_h - 60.0) / 12.0).max(1.0) as usize;
        let mut lines: Vec<String> = Vec::new();
        for raw in self.news.iter().skip(self.news_scroll) {
            lines.extend(chat::wrap(raw, width, true));
            if lines.len() >= rows {
                break;
            }
        }
        c.rect(
            r,
            8.0,
            8.0,
            c.view_w - 16.0,
            c.view_h - 16.0,
            [0.0, 0.0, 0.0, 0.9],
        );
        c.text(r, 16.0, 16.0, color::YELLOW, "Zone news (Esc closes)");
        for (i, line) in lines.iter().take(rows).enumerate() {
            c.text(r, 16.0, 36.0 + i as f32 * 12.0, color::WHITE, line);
        }
    }

    /// Puts one of the in-game screens up at start, so a screenshot can catch it
    /// (`--screen`, for testing).
    pub fn open_screen(&mut self, screen: Option<crate::app::StartScreen>) {
        match screen {
            Some(crate::app::StartScreen::Menu) => self.menu = true,
            Some(crate::app::StartScreen::Help(page)) => {
                self.help_open = true;
                // A page past the last is shown as the last when it is drawn,
                // since how many pages there are depends on the screen's size.
                self.help_page = page;
            }
            None => {}
        }
    }
}

/// The line under a link in the chat log.
const LINK_UNDERLINE: [f32; 4] = [0.55, 0.75, 1.0, 0.9];
/// The font colour of the zone-command line above the chat line.
const COMMAND_HINT: u32 = color::BLUE;

/// The question a clicked link asks, with the whole address on it so the
/// player sees exactly where it goes, however the line around it was worded.
fn draw_link_prompt(c: &Canvas, r: &mut Renderer, url: &str) {
    let cols = ((c.view_w - 24.0) / 8.0).max(20.0) as usize;
    let mut rows = chat::wrap(url, cols.min(60), false);
    rows.truncate(8);
    let widest = rows
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0)
        .max(34);
    let w = (widest as f32 + 2.0) * 8.0;
    let h = 20.0 + (rows.len() as f32 + 2.0) * 12.0;
    let x = ((c.view_w - w) / 2.0).floor();
    let y = ((c.view_h - h) / 2.0).floor();
    c.panel(r, x, y, w, h);
    c.text_center(
        r,
        x + w / 2.0,
        y + 1.0,
        color::YELLOW,
        "Open this link in your browser?",
    );
    c.separator(r, x, y + 13.0, w);
    for (i, line) in rows.iter().enumerate() {
        c.text(r, x + 8.0, y + 18.0 + i as f32 * 12.0, color::WHITE, line);
    }
    c.text_center(
        r,
        x + w / 2.0,
        y + 18.0 + (rows.len() as f32 + 0.5) * 12.0,
        color::GREEN,
        "Y = Open    N = Cancel",
    );
}

/// Most chat lines one rebuild spends on ignored stock sheet entries; the
/// rest are counted in one more line, and the log has them all.
const MAX_SHEET_NOTICES: usize = 4;

/// An ignored stock sheet entry named to the player: where its pack comes
/// from, the pack's id (a personal pack's entry name), its content hash, the
/// sheet and the code.
type SheetReported = (
    oss_session::stock_sheets::Origin,
    String,
    [u8; 32],
    Option<String>,
    &'static str,
);

/// Longest chat line about an ignored entry, in characters: a key or path in
/// a pack's manifest can be any length.
const MAX_SHEET_NOTICE_CHARS: usize = 120;

/// The chat line that tells the player a pack's stock sheet entry is
/// ignored: the pack, and the spec's message, with its `×` written `x`,
/// which the chat font has, cut to [`MAX_SHEET_NOTICE_CHARS`]. The message
/// quotes the pack's own key, which may hold any character, so a control,
/// line-breaking, direction-formatting or zero-width character is shown as
/// `?`: the key stays recognisable, and the cut still counts it. The log
/// keeps the key as written.
fn sheet_notice(i: &oss_session::stock_sheets::Ignored) -> String {
    let word = match sheet_pack_word(i) {
        "your pack" => "Your pack",
        _ => "Pack",
    };
    let line: String = format!("{word} {}: {}", i.source, i.message.replace('×', "x"))
        .chars()
        .map(|c| if super::chat::unshowable(c) { '?' } else { c })
        .collect();
    if line.chars().count() <= MAX_SHEET_NOTICE_CHARS {
        return line;
    }
    let cut: String = line.chars().take(MAX_SHEET_NOTICE_CHARS - 3).collect();
    format!("{cut}...")
}

/// What an ignored stock sheet entry's pack is called in its chat line and
/// log line: "your pack" for one of the player's personal packs, whose
/// entry name may also be a zone pack's id, and "pack" for any other.
fn sheet_pack_word(i: &oss_session::stock_sheets::Ignored) -> &'static str {
    match i.from {
        oss_session::stock_sheets::Origin::Personal => "your pack",
        _ => "pack",
    }
}

/// How many characters wide the chat area is: the view minus the radar beside it,
/// as Continuum lays it out (nullspace keeps `surface_dim.x - radar_size` clear).
/// The log's width in characters: it stops short of the radar, as in
/// Continuum, and takes the whole width while Esc+F4 has the radar off.
/// How far clear of the log's box its rows above it stay with Boxed HUD on
/// and the menu up: past the box's padding and the gap boxes keep between
/// them.
const HISTORY_LIFT: f32 = (hud::BOX_PAD + hud::BOX_GAP) as f32;

/// The top of the first log row above a boxed slot whose top is at `top`:
/// a whole row, [`HISTORY_LIFT`] clear of the slot's box.
fn history_top(top: f32) -> f32 {
    top - HISTORY_LIFT - hud::CHAT_LINE
}

/// A log row whose top is at `y`: where it is drawn. The first row above
/// the slot's top in `lift` (see `Sandbox::history_lift`) goes to
/// [`history_top`] or higher, wherever the rows under it left it (the line
/// being typed moves them by two pixels), and every row after it follows
/// from there; `lift` is spent on the first.
fn lift_above_box(y: f32, lift: &mut Option<f32>) -> f32 {
    match *lift {
        Some(top) if y < top => {
            *lift = None;
            y.min(history_top(top))
        }
        _ => y,
    }
}

fn chat_width(c: &Canvas, radar: bool) -> usize {
    chat_columns(c.view_w, radar)
}

/// [`chat_width`] for a view `view_w` wide.
fn chat_columns(view_w: f32, radar: bool) -> usize {
    let radar_w = if radar {
        hud::small_radar_dim(view_w)
    } else {
        0.0
    };
    ((view_w - radar_w - 12.0) / 8.0).max(16.0) as usize
}

/// How long a kill notice stays in the middle of the screen.
const CENTRE_NOTE_SECS: f32 = 3.0;

/// `me_id` while playing a replay: no real player, so everyone is a remote ship.
const REPLAY_VIEWER: u16 = u16::MAX - 1;

/// Adds your own ship to an online world; as a spectator it is a hidden placeholder.
/// Where a team spawns, as (centre tile, radius in tiles), following nullspace:
/// `Spawn:Team*` by frequency (an x or y of 0 is the map's middle); without those,
/// `Radar:RadarMode` 1 and 3 split the map into a left and right half by even and
/// odd frequency, and 2 and 4 into quarters. `None`: the middle of the map, within
/// `Misc:WarpRadiusLimit`.
fn spawn_area(cs: &oss_proto::settings::ClientSettings, freq: u16) -> Option<((i32, i32), i32)> {
    let set: Vec<_> = cs
        .spawns
        .iter()
        .filter(|s| s.x() != 0 || s.y() != 0 || s.radius() != 0)
        .collect();
    if !set.is_empty() {
        let sp = set[freq as usize % set.len()];
        let middle = |v: u16| if v == 0 { 512 } else { v as i32 };
        return Some(((middle(sp.x()), middle(sp.y())), sp.radius() as i32));
    }
    // A 256-tile square at the edge of the team's half or quarter.
    let side = |bit: u16| (bit & 1) as i32 * 0x300 + 0x80;
    match cs.radar_mode() {
        1 | 3 => Some(((side(freq), 0x180), 0x80)),
        2 | 4 => Some(((side(freq), side(freq / 2)), 0x80)),
        _ => None,
    }
}

fn add_own_ship(world: &mut World, id: u16, ship: u8, freq: u16) {
    if ship == SPECTATOR {
        let i = world.add_remote_ship(id, 0, freq);
        world.ships[i].takes_damage = false;
    } else {
        world.add_ship(id, ship, freq);
    }
}

/// One-shot keys pressed since the last tick. Each update hands over what it
/// took from the keyboard; the next tick reads them and they are gone. An
/// update that runs no tick (a quick frame, or the browser's steps between
/// frames) keeps them for the next one, rather than losing the press.
#[derive(Debug, Default)]
struct TickEdges(Vec<Action>);

impl TickEdges {
    /// Keeps an update's one-shot keys until a tick reads them.
    fn carry(&mut self, edges: Vec<Action>) {
        self.0.extend(edges);
    }

    /// The keys the next tick should act on.
    fn waiting(&self) -> &[Action] {
        &self.0
    }

    /// A tick has acted on them.
    fn used(&mut self) {
        self.0.clear();
    }
}

/// The round trip measured by the last clock-sync exchange, in ms (see
/// [`Sandbox::ping_ms`]).
fn clock_sync_ping(session: &oss_session::Session) -> Option<u64> {
    session
        .connection()
        .sync_rtt_ticks()
        .map(|t| u64::from(t) * 10)
}

/// How long a trail puff lasts, in seconds.
const TRAIL_SECS: f32 = 0.4;

/// Whether a projectile leaves a trail with the trails effect on: the heavy
/// ones a player watches travel (bombs, mines in flight, thors), not bullets.
fn leaves_trail(kind: oss_sim::ProjectileKind, moving: bool) -> bool {
    use oss_sim::ProjectileKind as K;
    matches!(kind, K::Bomb | K::Thor) || (kind == K::Mine && moving)
}

/// The engine loop's playback rate for the engine-pitch effect: as recorded
/// at rest, rising evenly to 1.3 at the ship's top speed (both in the
/// protocol's units), and no further past it (afterburners, a gravity well).
fn engine_rate(speed: i64, top_speed: u32) -> f32 {
    if top_speed == 0 {
        return 1.0;
    }
    let share = (speed as f32 / top_speed as f32).clamp(0.0, 1.0);
    1.0 + 0.3 * share
}

/// How far to carry a remote report forward (ticks): its age by the zone's
/// stamp, which the jitter buffer counts, plus the time it took from the
/// sender to the zone, which the zone relays. Without the second part a
/// moving ship is drawn behind where it is by the sender's one-way delay.
fn full_age(age: u32, pos: &oss_session::RemotePosition) -> u32 {
    age + u32::from(pos.uplink)
}

/// Fires the weapon from an update that arrived after a newer one from the
/// same player ([`SessionEvent::LateWeapon`]). It is already later than
/// anything the jitter buffer holds back for, so it is fired now; the ship
/// is not moved back to the stale position. Only another player's living
/// ship fires it, so a weapon from before a death is not fired by a dead
/// ship. (One from the old ship that arrives after a ship change would be
/// fired by the new one: rare, and not guarded.) The shot starts from the
/// late report and is flown on by its full age on arrival: the zone ticks
/// since its stamp plus the sender's uplink.
fn fire_late(
    world: &mut World,
    me: u16,
    pid: i16,
    pos: &oss_session::RemotePosition,
    now_ticks: u32,
    events: &mut Vec<Event>,
) {
    let Some(i) = world
        .ship_index(pid as u16)
        .filter(|&i| pid as u16 != me && world.ships[i].is_alive())
    else {
        return;
    };
    if let Some(w) = pos.weapon.and_then(remote_weapon) {
        let age = (now_ticks.wrapping_sub(pos.server_ticks) as i32).max(0) as u32;
        world.fire_remote(i, &remote_state(pos), w, full_age(age, pos), events);
    }
}

/// Hands one decoded position update to the jitter buffer, as decoded: every
/// update, not the player's newest position. Two from one player can arrive
/// in one pump, and a weapon fired in the first is only seen if the first is
/// pushed too. Your own ship is not drawn from the buffer. `now_ms` is the
/// server's clock in milliseconds.
/// A session event held while catching up, and its place among the
/// reports: the server's tick it is applied at, once known.
#[derive(Debug)]
struct Held {
    pid: Option<i16>,
    at: Option<u32>,
    ev: SessionEvent,
}

fn buffer_update(
    playout: &mut super::playout::Playout<oss_session::RemotePosition>,
    me: u16,
    pid: i16,
    pos: oss_session::RemotePosition,
    now_ms: u32,
) {
    if pid as u16 != me {
        playout.push_ms(pid, pos.server_ticks, now_ms, pos);
    }
}

#[cfg(test)]
mod tests {

    /// The kill notice and the player list at their slots' whole scale
    /// (lua-client-api 0.21.0): pinned at the same top left, each quad at
    /// scale 2 is the scale-1 quad grown twice about the slot's top left.
    #[test]
    fn the_kill_notice_and_player_list_draw_at_their_scale() {
        use super::{Canvas, Sandbox, Slot, slots};
        use crate::game::view::{Recorded, Recorder};
        use crate::gfx::{Region, TextureId};
        let region = |y, w, h| Region { x: 0, y, w, h };
        let art = crate::game::art::Art {
            // the 8 x 12 font's grid, a white texel and the panel's colours
            tallfont: region(0, 768, 96),
            white: region(100, 1, 1),
            colors: region(110, 64, 64),
            ..Default::default()
        };
        let c = Canvas::new(&art, TextureId::for_test(0), (1280, 720), 1, (0.0, 0.0));
        let drawn = |scale: &str| -> (Vec<Recorded>, Vec<Recorded>, [slots::Rect; 2]) {
            let mut s = Sandbox::for_test();
            for part in ["centre_note", "stat_box"] {
                s.hud.pins.insert(
                    part.into(),
                    crate::config::parse_pin(&format!("at=tl,100,300 {scale}")).unwrap(),
                );
            }
            s.centre_note = Some(("Killed by a test".into(), 0, s.clock + 5.0));
            s.lay_out_frame(&c);
            s.lay_out_frame(&c);
            let mut note = Recorder::default();
            s.draw_centre_note(&c, &mut note);
            let mut list = Recorder::default();
            s.draw_statbox(&c, &mut list);
            let at = [Slot::CentreNote, Slot::StatBox].map(|k| s.hud_layout.rect(k).unwrap());
            (note.quads, list.quads, at)
        };
        let (note1, list1, at1) = drawn("");
        let (note2, list2, at2) = drawn("scale=2");
        for (one, two, a1, a2) in [
            (&note1, &note2, at1[0], at2[0]),
            (&list1, &list2, at1[1], at2[1]),
        ] {
            assert!(!one.is_empty(), "drawn");
            assert_eq!((a1.x, a1.y), (a2.x, a2.y), "the same top left");
            assert_eq!((a2.w, a2.h), (2 * a1.w, 2 * a1.h));
            assert_eq!(one.len(), two.len());
            let (ox, oy) = (a1.x as f32, a1.y as f32);
            for (a, b) in one.iter().zip(two) {
                assert_eq!(a.region, b.region);
                let want = [
                    ox + (a.rect[0] - ox) * 2.0,
                    oy + (a.rect[1] - oy) * 2.0,
                    a.rect[2] * 2.0,
                    a.rect[3] * 2.0,
                ];
                assert_eq!(b.rect, want);
            }
        }
    }

    /// Boxed HUD (#633): the status box `hud::boxes` gives is round what the
    /// status part draws now, read from the sandbox. With no line it is the
    /// panel's box. A crown's "Crown 1:00" (80 wide) widens it to the line's
    /// left end, 4 left of the panel. While spectating there is no panel,
    /// so the box holds the line alone. The slot keeps its whole room
    /// throughout, so no other part moves.
    #[test]
    fn the_boxed_status_box_follows_the_status_line_and_spectating() {
        use super::Canvas;
        use crate::game::hud::{BOX_PAD, box_of, boxes};
        use oss_sandbox::hud_slots::{Rect, Slot};
        let art = crate::game::art::Art::default();
        let c = Canvas::new(
            &art,
            crate::gfx::TextureId::for_test(0),
            (1280, 720),
            1,
            (0.0, 0.0),
        );
        let mut s = super::Sandbox::for_test();
        s.hud.boxed = true;
        let lay_out = |s: &mut super::Sandbox| {
            for _ in 0..2 {
                let (classic, _) = s.classic_hud(&c);
                s.lay_out_hud(classic);
            }
            let slot = s.hud_layout.rect(Slot::Status).expect("the status slot");
            let status = boxes(s).into_iter().find(|(k, _)| *k == Slot::Status);
            (slot, status.map(|(_, b)| b))
        };

        let (slot, status) = lay_out(&mut s);
        let panel_x = slot.x + slot.w - 84;
        assert_eq!(
            status,
            Some(box_of(Rect::new(panel_x, slot.y, 84, slot.h), BOX_PAD)),
            "no line: the panel's box"
        );

        s.crown_deadline = Some(s.world.tick + 6000);
        let (with_line, status) = lay_out(&mut s);
        assert_eq!(with_line, slot, "the slot keeps its room");
        assert_eq!(
            status,
            Some(box_of(
                Rect::new(panel_x - 84, slot.y, 168, slot.h),
                BOX_PAD
            )),
            "Crown 1:00, 4 left of the panel, and the panel"
        );

        s.spectating = true;
        let (spectating, status) = lay_out(&mut s);
        assert_eq!(spectating, slot, "the slot keeps its room");
        assert_eq!(
            status,
            Some(box_of(Rect::new(panel_x - 84, slot.y, 80, slot.h), BOX_PAD)),
            "spectating: the line alone"
        );
    }

    /// Boxed HUD (#523) moves the log in from the screen's edges and keeps
    /// Continuum's rows: as many as the screen gives, with the help
    /// ticker's row above them inside the slot with a full log, and more of
    /// the log while the menu is up. The log's box is its slot, menu up
    /// or down, typing or not: on screen and clear of every other box, at
    /// 1024x768 with a full log and the player list open.
    #[test]
    fn a_boxed_log_keeps_its_rows_and_the_ticker() {
        use super::{Canvas, Slot, color};
        use crate::game::hud::{BOX_GAP, BOX_PAD, CHAT_LINE, boxes};
        let art = crate::game::art::Art::default();
        let c = Canvas::new(
            &art,
            crate::gfx::TextureId::for_test(0),
            (1024, 768),
            1,
            (0.0, 0.0),
        );
        let mut s = super::Sandbox::for_test();
        for i in 0..200 {
            s.message(format!("line {i}"), color::WHITE);
        }
        s.statbox_rect = Some((0.0, 0.0, 200.0, 300.0));
        s.statbox_corner = (200.0, 300.0);
        let (_, y0, _, rows0, _) = s.log_frame(&c);
        s.hud.boxed = true;
        let (classic, _) = s.classic_hud(&c);
        s.lay_out_hud(classic);
        assert!(s.hud_layout.boxed_only(Slot::Chat));
        let m = s.hud_layout.moved(Slot::Chat).expect("moved in");

        let (x, y, width, rows, keep_ticker) = s.log_frame(&c);
        assert_eq!(
            (x, rows),
            (BOX_PAD as f32, rows0),
            "Continuum's rows, moved in"
        );
        assert_eq!(
            y,
            (m.y + m.h) as f32 - CHAT_LINE,
            "its last row on the slot's last line"
        );
        // The slot already leaves the box's room below: as Continuum has it.
        assert_eq!(y, y0);
        assert!(keep_ticker);
        let shown = s.chat.lines_with_banners(width, rows, false).len();
        assert_eq!(shown, rows, "a full log");
        // The ticker's row is the one above the log's top row, inside the slot.
        let ticker_y = y - CHAT_LINE * shown as f32;
        assert!(ticker_y >= m.y as f32, "{ticker_y} in {m:?}");

        let slot_box = crate::game::hud::box_of(m, BOX_PAD);
        for (menu, typing) in [(false, false), (true, false), (false, true), (true, true)] {
            s.menu = menu;
            s.chat.input = if typing {
                "a line being typed".into()
            } else {
                String::new()
            };
            let (_, _, _, rows, _) = s.log_frame(&c);
            if menu {
                // More of the log, as far as the list over it allows
                // (`the_menu_s_history_stops_under_the_boxes`).
                assert!(rows <= s.chat.visible_rows(c.view_h, true));
                assert!(rows > rows0);
            }
            let all = boxes(&s);
            let log = all
                .iter()
                .find(|(slot, _)| *slot == Slot::Chat)
                .map(|(_, b)| *b);
            assert_eq!(
                log,
                Some(slot_box),
                "menu {menu}, typing {typing}: the slot's rows only"
            );
            let (sw, sh) = (c.view_w as i32, c.view_h as i32);
            let b = slot_box;
            assert!(
                b.x >= 0 && b.y >= 0 && b.x + b.w <= sw && b.y + b.h <= sh,
                "{b:?}"
            );
            for (other, o) in &all {
                let list = (0, 0, 200, 300);
                let meets = |o: (i32, i32, i32, i32)| {
                    b.x < o.0 + o.2 + BOX_GAP
                        && o.0 < b.x + b.w + BOX_GAP
                        && b.y < o.1 + o.3 + BOX_GAP
                        && o.1 < b.y + b.h + BOX_GAP
                };
                assert!(!meets(list), "clear of the player list");
                if *other != Slot::Chat {
                    assert!(!meets((o.x, o.y, o.w, o.h)), "{b:?} meets {other:?} {o:?}");
                }
            }
        }
    }

    use super::{Slot, layer};

    /// An [`Art`] with the one white texel and the font placed, so a
    /// recorded frame has its boxes' fills and its text.
    fn recording_art() -> crate::game::art::Art {
        use crate::gfx::Region;
        crate::game::art::Art {
            white: Region {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            tallfont: Region {
                x: 0,
                y: 16,
                w: 96 * 8,
                h: 8 * 12,
            },
            ..Default::default()
        }
    }

    /// The interface of one frame of `s` at `size`, laid out and drawn as
    /// the client draws it, to a recorder.
    fn record_frame(
        s: &mut super::Sandbox,
        art: &crate::game::art::Art,
        size: (u32, u32),
    ) -> crate::game::view::Recorder {
        let c = super::Canvas::new(art, crate::gfx::TextureId::for_test(0), size, 1, (0.0, 0.0));
        s.lay_out_frame(&c);
        let mut rec = crate::game::view::Recorder::default();
        s.draw_interface(&c, &c, &mut rec);
        rec
    }

    /// Where in `rec` the fill of a box on `b` is: `panel` fills the box
    /// inset by its three plies of border.
    fn box_fill_at(
        rec: &crate::game::view::Recorder,
        art: &crate::game::art::Art,
        b: super::slots::Rect,
    ) -> Option<usize> {
        let fill = [
            (b.x + 3) as f32,
            (b.y + 3) as f32,
            (b.w - 6).max(0) as f32,
            (b.h - 6).max(0) as f32,
        ];
        rec.quads
            .iter()
            .position(|q| q.region == art.white && q.rect == fill)
    }

    /// Where in `rec` each character of text is.
    fn glyphs_at(rec: &crate::game::view::Recorder, art: &crate::game::art::Art) -> Vec<usize> {
        (0..rec.quads.len())
            .filter(|&i| rec.quads[i].region.y >= art.tallfont.y && rec.quads[i].region.h == 12)
            .collect()
    }

    /// A sandbox with Boxed HUD on, a full log and the player list open.
    fn boxed_with_a_full_log() -> super::Sandbox {
        let mut s = super::Sandbox::for_test();
        for i in 0..200 {
            s.message(format!("line {i}"), super::color::WHITE);
        }
        s.statbox.cycle();
        s.hud.boxed = true;
        s
    }

    /// Boxed HUD draws every box before any of the HUD's text, so the log's
    /// box never hides the line being typed: in a frame drawn to a recorder,
    /// the fill of every box comes before the first character of text, and
    /// the log's box before the line being typed.
    #[test]
    fn boxes_are_drawn_before_the_hud_s_text() {
        use crate::game::hud::boxes;
        let art = recording_art();
        let mut s = boxed_with_a_full_log();
        s.chat.input = "a line being typed".into();
        let rec = record_frame(&mut s, &art, (1024, 768));
        let all = boxes(&s);
        assert!(all.iter().any(|(slot, _)| *slot == Slot::Chat), "{all:?}");
        let fills: Vec<(Slot, usize)> = all
            .iter()
            .map(|(slot, b)| {
                let at = box_fill_at(&rec, &art, *b);
                (
                    *slot,
                    at.unwrap_or_else(|| panic!("{slot:?}'s box is drawn")),
                )
            })
            .collect();
        let glyphs = glyphs_at(&rec, &art);
        let first_text = *glyphs.first().expect("text is drawn");
        for (slot, at) in &fills {
            assert!(at < &first_text, "{slot:?}'s box before any text");
        }
        // The line being typed: the log's first column on its last row.
        let c = super::Canvas::new(
            &art,
            crate::gfx::TextureId::for_test(0),
            (1024, 768),
            1,
            (0.0, 0.0),
        );
        let (x0, y, ..) = s.log_frame(&c);
        let typed = glyphs
            .iter()
            .copied()
            .find(|&i| rec.quads[i].rect[..2] == [x0 + 4.0, y])
            .expect("the line being typed is drawn");
        let log_box = fills.iter().find(|(slot, _)| *slot == Slot::Chat).unwrap();
        assert!(
            log_box.1 < typed,
            "the log's box before the line being typed"
        );
    }

    /// A list that opens, pinned to the bottom right where the radar's box
    /// was, is laid out before the boxes are drawn: the frame it opens draws
    /// every box where this frame's layout has it, round the list as it is
    /// now, and none where the list was closed; and the list flush in its
    /// corner, not off the screen.
    #[test]
    fn a_list_that_opens_is_boxed_round_in_the_frame_it_opens() {
        use crate::game::hud::{boxes, statbox_drawn};
        let art = recording_art();
        let mut s = boxed_with_a_full_log();
        s.hud.pins.insert(
            "stat_box".into(),
            crate::config::parse_pin("at=br,0,0").unwrap(),
        );
        // Closed: its views go round to closed.
        for _ in 0..8 {
            record_frame(&mut s, &art, (1280, 720));
            if s.statbox_rect.is_none() {
                break;
            }
            s.statbox.cycle();
        }
        assert_eq!(s.statbox_rect, None, "closed");
        let closed = boxes(&s);

        s.statbox.cycle();
        let rec = record_frame(&mut s, &art, (1280, 720));
        let open = boxes(&s);
        assert_ne!(closed, open, "the list's opening moves a box");
        for (slot, b) in &open {
            assert!(
                box_fill_at(&rec, &art, *b).is_some(),
                "{slot:?}'s box where this frame lays it out"
            );
        }
        for (slot, b) in closed.iter().filter(|c| !open.contains(c)) {
            assert!(
                box_fill_at(&rec, &art, *b).is_none(),
                "{slot:?}'s box not where it was with the list closed"
            );
        }
        let (x, y, w, h) = statbox_drawn(&s).expect("drawn");
        assert_eq!((x + w, y + h), (1280.0, 720.0), "flush in the corner");
    }

    /// With Boxed HUD on, the screen objects a zone put over the ships are
    /// drawn after the boxes, so no box hides them; those put under the
    /// ships stay with the world, under the boxes. With it off the world
    /// draws them as before.
    #[test]
    fn screen_objects_over_the_ships_are_drawn_over_the_boxes() {
        use crate::game::hud::{boxes, lvz_in_world};
        use crate::game::lvz::{LvzImage, LvzObject, Objects, ScreenAnchor};
        let art = recording_art();
        let mut s = boxed_with_a_full_log();
        let texture = |n| crate::gfx::TextureId::for_test(n);
        for n in [7, 8] {
            s.lvz.images.push(LvzImage {
                texture: Some(texture(n)),
                width: 8,
                height: 8,
                frame_w: 8,
                frame_h: 8,
                frames: 1,
                cols: 1,
                anim: 0,
            });
        }
        let object = |image: usize, layer: u8, map: bool| LvzObject {
            id: image as u16,
            map,
            x: 20,
            y: 700,
            x_ref: ScreenAnchor::Hud(0),
            y_ref: ScreenAnchor::Hud(0),
            image,
            image_base: 0,
            layer,
            time: 0,
            mode: 0,
            shown_at: Some(0.0),
        };
        s.lvz.objects = vec![
            object(0, layer::AFTER_SHIPS, false),
            object(1, layer::AFTER_WEAPONS, false),
        ];
        let rec = record_frame(&mut s, &art, (1024, 768));
        let at = |n| rec.quads.iter().position(|q| q.texture == texture(n));
        let over = at(7).expect("the screen object over the ships is drawn");
        for (slot, b) in boxes(&s) {
            let fill = box_fill_at(&rec, &art, b).expect("drawn");
            assert!(fill < over, "over {slot:?}'s box");
        }
        assert_eq!(at(8), None, "one under the ships stays with the world");
        assert_eq!(lvz_in_world(&s), Objects::Map);

        // Under a view cap the world stops short of the object (at 700, 8
        // high): with Boxed HUD off the bars would cover it, so here it is
        // kept inside the world too, whole texels only.
        s.world_inside = Some([0.0, 0.0, 1024.0, 700.0]);
        let rec = record_frame(&mut s, &art, (1024, 768));
        assert!(rec.quads.iter().all(|q| q.texture != texture(7)), "hidden");
        s.world_inside = Some([0.0, 0.0, 1024.0, 704.0]);
        let rec = record_frame(&mut s, &art, (1024, 768));
        let q = rec.quads.iter().find(|q| q.texture == texture(7));
        assert_eq!(
            q.map(|q| q.rect),
            Some([20.0, 700.0, 8.0, 4.0]),
            "its top half"
        );

        s.hud.boxed = false;
        let rec = record_frame(&mut s, &art, (1024, 768));
        assert!(rec.quads.iter().all(|q| q.texture != texture(7)));
        assert_eq!(lvz_in_world(&s), Objects::All, "the world draws them all");
    }

    /// With Boxed HUD on and the menu up, the rows of the log above its box
    /// clear its border, and stop under the first box above it, or the
    /// player list, rather than run over them; still more rows than with
    /// the menu down. So with nothing typed, with a line being typed (which
    /// moves the rows above it by two pixels), and with one long enough to
    /// wrap.
    #[test]
    fn the_menu_s_history_stops_under_the_boxes() {
        use crate::game::hud::{BOX_GAP, BOX_PAD, box_of, boxes, statbox_drawn};
        let art = recording_art();
        for typed in ["", "a line being typed", &"a long line ".repeat(20)] {
            let mut s = boxed_with_a_full_log();
            s.chat.input = typed.to_string();
            record_frame(&mut s, &art, (1024, 768));
            let down = s.log_spot.expect("the log is drawn");
            s.menu = true;
            let rec = record_frame(&mut s, &art, (1024, 768));
            let up = s.log_spot.expect("the log is drawn");
            // No row runs into the log's own box: each is in the slot, or
            // clear of the box's top by the gap boxes keep.
            let m = s.hud_layout.moved(Slot::Chat).expect("boxed");
            let log_box = box_of(m, BOX_PAD);
            let mut above = 0;
            for i in glyphs_at(&rec, &art) {
                let [x, y, _, h] = rec.quads[i].rect;
                if x >= (log_box.x + log_box.w) as f32 || y >= m.y as f32 {
                    continue;
                }
                above += 1;
                assert!(
                    y + h <= (log_box.y - BOX_GAP) as f32,
                    "typed {typed:?}: a row at {y} runs into the log's box {log_box:?}"
                );
            }
            assert!(above > 0, "typed {typed:?}: rows above the box");
            assert!(up.h > down.h, "typed {typed:?}: the menu shows more");
            let list = statbox_drawn(&s).expect("the list is drawn");
            let mut others: Vec<(f32, f32, f32, f32)> = boxes(&s)
                .into_iter()
                .filter(|(slot, _)| *slot != Slot::Chat)
                .map(|(_, b)| (b.x as f32, b.y as f32, b.w as f32, b.h as f32))
                .collect();
            others.push(list);
            // The ticker's row above the log's rows.
            let ticker = 12.0;
            for o in others {
                let meets = up.x < o.0 + o.2
                    && o.0 < up.x + up.w
                    && up.y - ticker < o.1 + o.3 + BOX_GAP as f32
                    && o.1 < up.y + up.h;
                assert!(!meets, "typed {typed:?}: {up:?} meets {o:?}");
            }
        }
    }

    /// With Esc+F4's radar off the log runs the full width; with it on it
    /// stops short of the radar.
    #[test]
    fn the_log_takes_the_radars_room_when_it_is_off() {
        let (on, off) = (
            super::chat_columns(1280.0, true),
            super::chat_columns(1280.0, false),
        );
        assert_eq!(off, (1280 - 12) / 8);
        assert_eq!(
            on,
            ((1280.0 - crate::game::hud::small_radar_dim(1280.0) - 12.0) / 8.0) as usize
        );
        assert!(on < off);
    }

    /// `ship_frame` with a pack sheet in the atlas (spec page `ship-visual`,
    /// "Drawing a skin"): a skin is drawn on the ship it lists, and stock on
    /// any other ship or when the viewer asked for stock ships; a sheet that
    /// is not a skin is drawn only at a radius other than the stock one.
    #[test]
    fn ship_frame_draws_a_skin_only_on_its_own_ship() {
        use oss_proto::ext::{ShipSprite, ShipVisual};

        let mut s = super::Sandbox::for_test();
        // Sheet 3 of pack 0 is a skin for the Warbird (0); sheet 4 is a skin
        // for the Javelin (1); sheet 5 is not a skin.
        let sheet = |skin: Option<Vec<u8>>| super::art::PackSheet {
            image: oss_assets::Image::filled(360, 144, [200, 40, 40, 255]).unwrap(),
            frame_width: 36,
            frame_height: 36,
            roll: None,
            skin,
        };
        s.pack_sheets.insert((0, 3), sheet(Some(vec![0])));
        s.pack_sheets.insert((0, 4), sheet(Some(vec![1])));
        s.pack_sheets.insert((0, 5), sheet(None));
        let (art, _, _) = super::art::load_full(
            &s.asset_dirs,
            None,
            &std::collections::HashMap::new(),
            &s.pack_sheets,
        )
        .expect("the atlas with the sheets");
        s.art = art;
        let wear = |s: &mut super::Sandbox, sprite_id: u16, radius_px: u16| {
            s.tried_visuals.insert(
                0,
                ShipVisual {
                    pid: 0,
                    radius_px,
                    ship_kind: 0,
                    sprite: Some(ShipSprite {
                        sprite_id,
                        sheet_pack_idx: 0,
                    }),
                },
            );
        };
        let (direction, roll) = (7, 0);
        let stock = s.art.ship_rolled(0, direction, roll);
        let sheet_frame = |s: &super::Sandbox, id: u16| {
            s.art
                .pack_ship_rolled(0, id, direction, roll)
                .expect("the sheet is in the atlas")
        };
        assert_ne!(stock, sheet_frame(&s, 3));
        assert_eq!(s.ship_frame(0, 0, direction, roll), stock, "no visual");

        // A Warbird skin on a Warbird is drawn.
        wear(&mut s, 3, 0);
        assert_eq!(s.ship_frame(0, 0, direction, roll), sheet_frame(&s, 3));
        // ... and drawn stock for a viewer who asked for stock ships.
        s.cosmetics.hidden = true;
        assert_eq!(s.ship_frame(0, 0, direction, roll), stock, "stock ships");
        s.cosmetics.hidden = false;

        // A Javelin skin on a Warbird is drawn stock.
        wear(&mut s, 4, 0);
        assert_eq!(s.ship_frame(0, 0, direction, roll), stock, "wrong ship");

        // A visual for another ship than the one flown draws nothing of it.
        wear(&mut s, 3, 0);
        assert_eq!(
            s.ship_frame(0, 1, direction, roll),
            s.art.ship_rolled(1, direction, roll)
        );

        // A sheet that is not a skin can't disguise a stock-sized ship, but
        // is drawn at another radius (a larger hull), stock-ships option or not.
        wear(&mut s, 5, 0);
        assert_eq!(s.ship_frame(0, 0, direction, roll), stock, "not a skin");
        wear(&mut s, 5, 40);
        assert_eq!(s.ship_frame(0, 0, direction, roll), sheet_frame(&s, 5));
        s.cosmetics.hidden = true;
        assert_eq!(s.ship_frame(0, 0, direction, roll), sheet_frame(&s, 5));
    }

    /// #627: the player's HUD style replaces HUD sheets only: its
    /// `hlthbar` is drawn, while its ships and bombs entries are named
    /// (`sheet_style`) and replace nothing, so the art keeps the LVZ's bombs
    /// and no ships. Picking none rebuilds the art without it.
    #[test]
    fn a_picked_styles_stock_sheets_replace_hud_sheets_only() {
        use oss_session::stock_sheets::StockSheetsDecl;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut s = super::Sandbox::for_test();
        s.load_local_pack(&examples.join("name-fx"));
        let png = |w: u32, h: u32| {
            let img = oss_assets::Image::filled(w, h, [200, 0, 0, 255]).unwrap();
            let mut png = Vec::new();
            let mut enc = png::Encoder::new(&mut png, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header()
                .unwrap()
                .write_image_data(&img.rgba)
                .unwrap();
            png
        };
        let pack = s
            .packs
            .iter_mut()
            .find(|p| p.manifest.pack_id == "foundation.name-fx")
            .expect("the example");
        pack.manifest.hud_style = true;
        pack.files
            .insert("assets/sheets/bombs.png".into(), png(160, 208));
        pack.files
            .insert("assets/sheets/ships.png".into(), png(360, 1152));
        pack.files
            .insert("assets/sheets/hlthbar.png".into(), png(232, 28));
        pack.manifest.stock_sheets = StockSheetsDecl::Table(
            [
                (
                    "hlthbar".to_string(),
                    Some("assets/sheets/hlthbar.png".to_string()),
                ),
                (
                    "bombs".to_string(),
                    Some("assets/sheets/bombs.png".to_string()),
                ),
                (
                    "ships".to_string(),
                    Some("assets/sheets/ships.png".to_string()),
                ),
            ]
            .into(),
        );
        let pack = pack.clone();
        // It arrives as a style, and the player picks it.
        s.pack_list.local(&pack, super::scripts::LOCAL_PACK_IDX);
        let choices = s.pack_list.pick_style(Some("foundation.name-fx".into()));
        s.apply_switches(choices);
        assert_eq!(s.pack_list.rows[0].state, crate::game::pack_list::State::On);
        s.lvz.art_overrides.insert(
            "bombs".into(),
            oss_assets::Image::filled(160, 208, [0, 0, 200, 255]).unwrap(),
        );
        assert!(s.note_sheet_packs(), "the style's sheets");
        let (sheets, ignored) = s.sheet_overrides();
        assert_eq!(sheets["hlthbar"].pixel(0, 0).unwrap(), [200, 0, 0, 255]);
        assert_eq!(sheets["bombs"].pixel(0, 0).unwrap(), [0, 0, 200, 255]);
        assert!(!sheets.contains_key("ships"));
        let mut named: Vec<_> = ignored
            .iter()
            .map(|i| (i.sheet.as_deref(), i.code))
            .collect();
        named.sort();
        assert_eq!(
            named,
            [
                (Some("bombs"), "sheet_style"),
                (Some("ships"), "sheet_style")
            ]
        );
        let choices = s.pack_list.pick_style(None);
        s.apply_switches(choices);
        assert!(s.note_sheet_packs(), "no style now");
        let (sheets, _) = s.sheet_overrides();
        assert!(!sheets.contains_key("hlthbar"));
    }

    /// #577: a personal pack's stock sheets apply only while it runs. Its
    /// ship3 replaces the stock one offline, and turning the pack off takes
    /// it away. In a session whose zone grants no personal packs, the zone's
    /// choice (here the LVZ's) stays; under the grant the personal pack's is
    /// drawn over it.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_personal_packs_stock_sheets_apply_only_while_it_runs() {
        use crate::game::input::InputState;
        use oss_proto::ext::{Capabilities, Grant, personal_scope};
        use oss_session::SessionEvent;
        use oss_session::stock_sheets::StockSheetsDecl;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-sheets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("arena-clock.zip"), folder.join("mine.zip")).unwrap();
        let red = oss_assets::Image::filled(360, 144, [200, 0, 0, 255]).unwrap();
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 360, 144);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header()
                .unwrap()
                .write_image_data(&red.rgba)
                .unwrap();
        }
        // The example pack, given a ship3 sheet as the folder's copy of it.
        let give = |s: &mut super::Sandbox| {
            let (_, pack) = s
                .personal_packs
                .iter_mut()
                .find(|(name, _)| name == "mine.zip")
                .expect("read from the folder");
            pack.files.insert("assets/ship3.png".into(), png.clone());
            pack.manifest.stock_sheets = StockSheetsDecl::Table(
                [("ship3".to_string(), Some("assets/ship3.png".to_string()))].into(),
            );
        };
        let mut input = InputState::default();

        // Offline: the pack runs, and its ship3 is drawn.
        let mut s = super::Sandbox::for_test();
        s.load_personal_packs(&folder);
        give(&mut s);
        s.update(&mut input);
        assert!(
            s.note_sheet_packs(),
            "a personal pack with stock sheets runs"
        );
        let (sheets, ignored) = s.sheet_overrides();
        assert!(ignored.is_empty(), "{ignored:?}");
        assert_eq!(sheets["ship3"].pixel(0, 0).unwrap(), [200, 0, 0, 255]);

        // Turned off in the Packs menu: the stock ship3 again.
        s.pack_list.selected = s
            .pack_list
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some("mine.zip"))
            .unwrap();
        let choice = s.pack_list.toggle_selected().unwrap();
        s.apply_switches(vec![choice]);
        assert!(s.note_sheet_packs(), "turned off");
        assert!(!s.sheet_overrides().0.contains_key("ship3"));
        let choice = s.pack_list.toggle_selected().unwrap();
        s.apply_switches(vec![choice]);
        assert!(s.note_sheet_packs(), "on again");
        assert!(s.sheet_overrides().0.contains_key("ship3"));

        // In a session: until the zone grants personal packs, the LVZ's
        // ship3; under the grant, the personal pack's over it.
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        let mut net = crate::game::online::Online::detached(session);
        net.set_server("a.example:5000");
        let mut s = super::Sandbox::for_test();
        s.net = Some(net);
        s.load_personal_packs(&folder);
        give(&mut s);
        let blue = oss_assets::Image::filled(360, 144, [0, 0, 200, 255]).unwrap();
        s.lvz.art_overrides.insert("ship3".into(), blue);
        s.update(&mut input);
        s.note_sheet_packs();
        let (sheets, _) = s.sheet_overrides();
        assert_eq!(
            sheets["ship3"].pixel(0, 0).unwrap(),
            [0, 0, 200, 255],
            "no grant: the zone's choice"
        );
        let grant = Grant {
            ext_protocol: 1,
            caps: Capabilities {
                personal_packs: vec![personal_scope::ALL],
                ..Capabilities::default()
            },
            max_frame: 1200,
        };
        s.session_events(
            vec![SessionEvent::ExtGranted {
                grant,
                packs: Vec::new(),
            }],
            0,
            0,
            &mut Vec::new(),
        );
        assert!(s.note_sheet_packs(), "granted");
        let (sheets, _) = s.sheet_overrides();
        assert_eq!(sheets["ship3"].pixel(0, 0).unwrap(), [200, 0, 0, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #638: the example lighting pack, kept as a personal pack, lights the
    /// game offline while it runs; turned off in the Packs menu, it doesn't.
    /// In a session whose zone grants no personal packs it lights nothing.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_personal_lighting_pack_lights_only_while_it_runs() {
        use crate::game::input::InputState;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-light-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("lighting.zip"), folder.join("light.zip")).unwrap();
        let lit = |s: &super::Sandbox| s.lighting_pack().map(|p| p.manifest.pack_id.clone());
        let mut input = InputState::default();

        let mut s = super::Sandbox::for_test();
        s.load_personal_packs(&folder);
        s.update(&mut input);
        assert_eq!(lit(&s).as_deref(), Some("example.lighting"), "offline");
        s.pack_list.selected = s
            .pack_list
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some("light.zip"))
            .unwrap();
        let choice = s.pack_list.toggle_selected().unwrap();
        s.apply_switches(vec![choice]);
        assert_eq!(lit(&s), None, "turned off");

        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        let mut net = crate::game::online::Online::detached(session);
        net.set_server("a.example:5000");
        let mut s = super::Sandbox::for_test();
        s.net = Some(net);
        s.load_personal_packs(&folder);
        s.update(&mut input);
        assert_eq!(lit(&s), None, "no grant");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #681 review: a personal pack's sheets, drawn under an `all` grant,
    /// leave the atlas when the player is redirected to a zone that sends no
    /// grant, and when a new grant covers HUD styles only.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_redirect_or_a_hud_style_grant_drops_personal_sheets() {
        use crate::game::input::InputState;
        use oss_proto::ext::{Capabilities, Grant, personal_scope};
        use oss_session::SessionEvent;
        use oss_session::stock_sheets::StockSheetsDecl;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("arena-clock.zip"), folder.join("mine.zip")).unwrap();
        let red = oss_assets::Image::filled(360, 144, [200, 0, 0, 255]).unwrap();
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 360, 144);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header()
                .unwrap()
                .write_image_data(&red.rgba)
                .unwrap();
        }
        let grant = |s: &mut super::Sandbox, scope: u8| {
            let grant = Grant {
                ext_protocol: 1,
                caps: Capabilities {
                    personal_packs: vec![scope],
                    ..Capabilities::default()
                },
                max_frame: 1200,
            };
            s.session_events(
                vec![SessionEvent::ExtGranted {
                    grant,
                    packs: Vec::new(),
                }],
                0,
                0,
                &mut Vec::new(),
            );
        };
        // In a zone that grants every personal pack, the pack's ship3.
        let granted = || {
            let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
            let mut net = crate::game::online::Online::detached(session);
            net.set_server("a.example:5000");
            let mut s = super::Sandbox::for_test();
            s.net = Some(net);
            s.load_personal_packs(&folder);
            let (_, pack) = s
                .personal_packs
                .iter_mut()
                .find(|(name, _)| name == "mine.zip")
                .expect("read from the folder");
            pack.files.insert("assets/ship3.png".into(), png.clone());
            pack.manifest.stock_sheets = StockSheetsDecl::Table(
                [("ship3".to_string(), Some("assets/ship3.png".to_string()))].into(),
            );
            s.update(&mut InputState::default());
            grant(&mut s, personal_scope::ALL);
            assert!(s.note_sheet_packs(), "granted");
            assert!(s.sheet_overrides().0.contains_key("ship3"));
            s
        };

        // Redirected to another zone, which sends no grant.
        let mut s = granted();
        s.net.as_mut().unwrap().set_server("b.example:5000");
        s.session_events(
            vec![SessionEvent::EnteredArena { pid: 0 }],
            0,
            0,
            &mut Vec::new(),
        );
        assert!(s.note_sheet_packs(), "redirected: the set changed");
        assert!(!s.sheet_overrides().0.contains_key("ship3"), "redirected");

        // A grant of HUD styles only: the pack isn't one.
        let mut s = granted();
        grant(&mut s, personal_scope::HUD_STYLE);
        assert!(s.note_sheet_packs(), "hud_style: the set changed");
        assert!(
            !s.sheet_overrides().0.contains_key("ship3"),
            "hud_style only"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A zone pack's stock sheets (here a `--pack`, which runs like one)
    /// replace the stock ones, and the LVZ's; a cosmetic pack's go away while
    /// "Show cosmetics" is off and come back when it is on; a wrong-size
    /// entry is ignored, and named to the player once, however often the
    /// packs change.
    #[test]
    fn zone_pack_stock_sheets_follow_show_cosmetics() {
        use oss_session::stock_sheets::StockSheetsDecl;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut s = super::Sandbox::for_test();
        s.load_local_pack(&examples.join("name-fx"));
        assert!(!s.note_sheet_packs(), "no pack has stock sheets yet");
        let bombs = oss_assets::Image::filled(160, 208, [200, 0, 0, 255]).unwrap();
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 160, 208);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header()
                .unwrap()
                .write_image_data(&bombs.rgba)
                .unwrap();
        }
        let pack = s
            .packs
            .iter_mut()
            .find(|p| p.manifest.pack_id == "foundation.name-fx")
            .expect("the example is cosmetic");
        assert!(pack.manifest.cosmetic);
        pack.files.insert("assets/sheets/bombs.png".into(), png);
        pack.manifest.stock_sheets = StockSheetsDecl::Table(
            [
                (
                    "bombs".to_string(),
                    Some("assets/sheets/bombs.png".to_string()),
                ),
                (
                    "wall".to_string(),
                    Some("assets/sheets/bombs.png".to_string()),
                ),
            ]
            .into(),
        );
        s.lvz.art_overrides.insert(
            "bombs".into(),
            oss_assets::Image::filled(160, 208, [0, 0, 200, 255]).unwrap(),
        );
        assert!(s.note_sheet_packs(), "a pack with stock sheets now runs");
        let (sheets, ignored) = s.sheet_overrides();
        assert_eq!(sheets["bombs"].pixel(0, 0).unwrap(), [200, 0, 0, 255]);
        let named: Vec<_> = ignored
            .iter()
            .map(|i| (i.sheet.as_deref(), i.code))
            .collect();
        assert_eq!(named, [(Some("wall"), "sheet_size")]);
        assert_eq!(
            s.sheet_notices(&ignored),
            ["Pack foundation.name-fx: stock_sheets.wall must be a 160x32 image."]
        );
        assert!(s.sheet_notices(&ignored).is_empty(), "named once");

        let mut c = s.cosmetics;
        c.hidden = true;
        s.set_cosmetics(c);
        assert!(s.note_sheet_packs(), "held back");
        let (sheets, _) = s.sheet_overrides();
        assert_eq!(
            sheets["bombs"].pixel(0, 0).unwrap(),
            [0, 0, 200, 255],
            "the LVZ's"
        );
        c.hidden = false;
        s.set_cosmetics(c);
        assert!(s.note_sheet_packs(), "running again");
        let (sheets, ignored) = s.sheet_overrides();
        assert_eq!(sheets["bombs"].pixel(0, 0).unwrap(), [200, 0, 0, 255]);
        assert!(
            s.sheet_notices(&ignored).is_empty(),
            "not named again after the toggle"
        );
    }

    /// #682: a personal pack whose entry name is a zone pack's id keeps its
    /// notices apart from the zone pack's. Both breaking the same sheet give
    /// a notice each, even with the same content, and an edited personal
    /// pack that still breaks it is named again, by its own content hash,
    /// while the zone pack isn't.
    #[test]
    fn a_personal_entry_named_like_a_zone_pack_keeps_its_own_notices() {
        use oss_session::stock_sheets::{Ignored, Origin};
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut s = super::Sandbox::for_test();
        s.load_local_pack(&examples.join("name-fx"));
        let zone = s
            .packs
            .iter()
            .find(|p| p.manifest.pack_id == "foundation.name-fx")
            .expect("the example loads")
            .clone();
        s.personal_packs
            .push(("foundation.name-fx".to_string(), zone.clone()));
        let broken = |from| Ignored {
            from,
            source: "foundation.name-fx".into(),
            sheet: Some("bombs".into()),
            code: "sheet_size",
            message: "stock_sheets.bombs must be a 160×208 image.".into(),
        };
        let both = [broken(Origin::ZonePack), broken(Origin::Personal)];
        assert_eq!(
            s.sheet_notices(&both),
            [
                "Pack foundation.name-fx: stock_sheets.bombs must be a 160x208 image.",
                "Your pack foundation.name-fx: stock_sheets.bombs must be a 160x208 image.",
            ],
            "one for each pack, the personal one named as the player's"
        );
        assert_eq!(super::sheet_pack_word(&both[0]), "pack");
        assert_eq!(super::sheet_pack_word(&both[1]), "your pack");
        assert_ne!(zone.content_hash, [8; 32]);
        assert!(s.sheet_notices(&both).is_empty(), "each named once");
        s.personal_packs[0].1.content_hash = [8; 32];
        assert_eq!(
            s.sheet_notices(&both),
            ["Your pack foundation.name-fx: stock_sheets.bombs must be a 160x208 image."],
            "the edited personal pack only"
        );
    }

    /// A manifest full of broken entries names a few in chat and counts the
    /// rest, and a long key is cut short.
    #[test]
    fn ignored_entries_cannot_flood_chat() {
        use oss_session::stock_sheets::Ignored;
        let mut s = super::Sandbox::for_test();
        let long = "k".repeat(300);
        let ignored: Vec<Ignored> = (0..10)
            .map(|n| Ignored {
                from: oss_session::stock_sheets::Origin::ZonePack,
                source: "zone.junk".into(),
                sheet: Some(format!("{long}{n}")),
                code: "sheet_unknown",
                message: format!("stock_sheets.{long}{n} is not a stock sheet."),
            })
            .collect();
        let lines = s.sheet_notices(&ignored);
        assert_eq!(lines.len(), super::MAX_SHEET_NOTICES + 1);
        assert!(
            lines[..super::MAX_SHEET_NOTICES]
                .iter()
                .all(|l| l.chars().count() == super::MAX_SHEET_NOTICE_CHARS && l.ends_with("..."))
        );
        assert_eq!(
            lines[super::MAX_SHEET_NOTICES],
            "...and 6 more ignored stock_sheets entries (the log has them all)."
        );
        assert!(s.sheet_notices(&ignored).is_empty());
    }

    /// #581: a key holding a line break, an escape or a direction override
    /// shows each as `?` in chat, so the line stays one line and reads left
    /// to right; the cut counts them like any character.
    #[test]
    fn a_key_cannot_break_or_garble_its_chat_line() {
        use oss_session::stock_sheets::Ignored;
        let mut s = super::Sandbox::for_test();
        let ignored = [Ignored {
            from: oss_session::stock_sheets::Origin::ZonePack,
            source: "zone.odd".into(),
            sheet: Some("a\nb\u{1b}[31mc\u{202e}d\u{200b}e\u{2028}f".into()),
            code: "sheet_unknown",
            message:
                "stock_sheets.a\nb\u{1b}[31mc\u{202e}d\u{200b}e\u{2028}f is not a stock sheet."
                    .into(),
        }];
        assert_eq!(
            s.sheet_notices(&ignored),
            ["Pack zone.odd: stock_sheets.a?b?[31mc?d?e?f is not a stock sheet."]
        );

        let long = Ignored {
            from: oss_session::stock_sheets::Origin::ZonePack,
            source: "zone.odd".into(),
            sheet: None,
            code: "sheet_unknown",
            message: format!("stock_sheets.{} is not a stock sheet.", "\n".repeat(300)),
        };
        let line = super::sheet_notice(&long);
        assert_eq!(line.chars().count(), super::MAX_SHEET_NOTICE_CHARS);
        assert!(line.ends_with("??...") && !line.contains('\n'));
    }

    /// Changing "Show cosmetics" re-reads every player's banner from what the
    /// zone sent, so a pack banner shows or hides at once; setting the same
    /// value again changes nothing.
    #[test]
    fn show_cosmetics_refreshes_every_banner() {
        let mut s = super::Sandbox::for_test();
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        s.net = Some(crate::game::online::Online::detached(session));
        // A banner drawn before the change: this zone sent nothing for pid 4,
        // so once re-read it is gone.
        let stale = super::banner_seq::Sequence::new(20, vec![[7; 96]; 2]);
        s.banners.set(4, stale.clone());
        let same = s.cosmetics;
        s.set_cosmetics(same);
        assert_eq!(s.banners.get(4), stale.as_ref(), "no change, no refresh");
        s.set_cosmetics(crate::config::Cosmetics {
            hidden: !same.hidden,
            ..same
        });
        assert_eq!(s.banners.get(4), None);
    }

    /// A one-shot key (portal, warp, a toggle) pressed in an update that runs
    /// no tick still reaches the next tick, and only that one. Updates run
    /// more often than ticks in a browser, so most of them run none.
    #[test]
    fn a_press_in_an_update_without_a_tick_reaches_the_next_tick() {
        use super::Action;
        use super::TickEdges;
        let mut edges = TickEdges::default();
        // Update 1: Portal pressed, no tick due.
        edges.carry(vec![Action::Portal]);
        // Update 2: nothing new pressed; a tick runs and reads it.
        edges.carry(Vec::new());
        assert_eq!(edges.waiting(), [Action::Portal]);
        edges.used();
        // A second tick in the same update has nothing left.
        assert!(edges.waiting().is_empty());
        // Presses from two quick updates both reach the tick.
        edges.carry(vec![Action::Warp]);
        edges.carry(vec![Action::Cloak]);
        assert_eq!(edges.waiting(), [Action::Warp, Action::Cloak]);
    }

    /// A weapon in a report that came after a newer one is fired, and the
    /// ship stays where the newer report put it; a dead ship fires nothing.
    #[test]
    fn a_late_weapon_is_fired_without_moving_the_ship_back() {
        use oss_session::RemotePosition;
        use oss_sim::{ArenaSettings, TileMap, World};
        let (map, _) = TileMap::from_entries(std::iter::empty());
        let mut world = World::new(map, ArenaSettings::sandbox(), 1);
        world.add_ship(0, 0, 0);
        let i = world.add_remote_ship(8, 0, 1);
        let newer = RemotePosition {
            x: 8000,
            y: 8000,
            server_ticks: 1_002,
            ..Default::default()
        };
        world.set_remote_state(i, &super::remote_state(&newer), 0);
        let at = (world.ships[i].pos.x, world.ships[i].pos.y);
        let late = RemotePosition {
            x: 7000,
            y: 7000,
            server_ticks: 1_000,
            uplink: 5,
            weapon: Some(oss_proto::WeaponInfo(0x0021)),
            ..Default::default()
        };
        let mut events = Vec::new();
        super::fire_late(&mut world, 0, 8, &late, 1_010, &mut events);
        assert_eq!(world.projectiles.len(), 1, "the late weapon is fired");
        assert_eq!((world.ships[i].pos.x, world.ships[i].pos.y), at);

        // from the late report, flown on by 10 ticks since its stamp plus
        // the 5-tick uplink
        let mut expect = World::new(
            TileMap::from_entries(std::iter::empty()).0,
            ArenaSettings::sandbox(),
            1,
        );
        expect.add_ship(0, 0, 0);
        let j = expect.add_remote_ship(8, 0, 1);
        let w = late.weapon.and_then(super::remote_weapon).unwrap();
        let st = super::remote_state(&late);
        expect.fire_remote(j, &st, w, 15, &mut Vec::new());
        assert_eq!(world.projectiles[0].pos, expect.projectiles[0].pos);
        let mut fresh = World::new(
            TileMap::from_entries(std::iter::empty()).0,
            ArenaSettings::sandbox(),
            1,
        );
        fresh.add_ship(0, 0, 0);
        let k = fresh.add_remote_ship(8, 0, 1);
        fresh.fire_remote(k, &st, w, 0, &mut Vec::new());
        assert_ne!(
            world.projectiles[0].pos, fresh.projectiles[0].pos,
            "advanced, not fired at age 0"
        );

        // not from your own ship, nor from a dead one
        super::fire_late(&mut world, 8, 8, &late, 1_010, &mut events);
        world.ships[i].state = super::ShipState::Dead { respawn_tick: 0 };
        super::fire_late(&mut world, 0, 8, &late, 1_010, &mut events);
        assert_eq!(world.projectiles.len(), 1);
    }

    /// A report is carried forward by its age in the buffer plus the
    /// sender's relayed uplink, which the zone's stamp leaves out.
    #[test]
    fn a_report_is_carried_forward_by_its_uplink_too() {
        let pos = oss_session::RemotePosition {
            uplink: 9,
            ..Default::default()
        };
        assert_eq!(super::full_age(4, &pos), 13);
        assert_eq!(super::full_age(4, &Default::default()), 4);
    }

    /// Two updates from one player handled in one frame both reach the
    /// buffer and both come out, oldest first, so a weapon fired in the
    /// earlier one is fired. Pushing the player's newest position for each
    /// event, as the client used to, pushed the later report twice and the
    /// weapon was never seen.
    #[test]
    fn two_updates_in_one_frame_both_play_out() {
        use super::buffer_update;
        use crate::game::playout::{Mode, Playout};
        use oss_proto::WeaponInfo;
        use oss_session::RemotePosition;
        let mut playout = Playout::new(Mode::Off);
        let fired = WeaponInfo(0x0021);
        let first = RemotePosition {
            x: 100,
            server_ticks: 1_000,
            weapon: Some(fired),
            ..Default::default()
        };
        let second = RemotePosition {
            x: 104,
            server_ticks: 1_002,
            ..Default::default()
        };
        for pos in [first, second] {
            buffer_update(&mut playout, 1, 8, pos, 10_100);
        }
        // and your own ship never goes in
        buffer_update(&mut playout, 1, 1, first, 10_100);
        let out: Vec<_> = playout
            .release_ms(10_100)
            .into_iter()
            .map(|d| (d.pid, d.item))
            .collect();
        assert_eq!(out, [(8, first), (8, second)]);
        assert!(super::remote_weapon(out[0].1.weapon.unwrap()).is_some());
    }

    use super::spawn_area;

    /// Engine pitch: as recorded at rest, 1.3 at top speed, no higher past it,
    /// and as recorded for a ship whose top speed is unknown.
    #[test]
    fn engine_rate_follows_speed() {
        use super::engine_rate;
        assert_eq!(engine_rate(0, 3000), 1.0);
        assert!((engine_rate(1500, 3000) - 1.15).abs() < 1e-6);
        assert!((engine_rate(3000, 3000) - 1.3).abs() < 1e-6);
        assert!((engine_rate(9000, 3000) - 1.3).abs() < 1e-6);
        assert_eq!(engine_rate(500, 0), 1.0);
    }

    /// Trails follow the heavy weapons only, and a mine only while it moves.
    #[test]
    fn trails_follow_bombs_mines_in_flight_and_thors() {
        use super::leaves_trail;
        use oss_sim::ProjectileKind as K;
        assert!(leaves_trail(K::Bomb, true));
        assert!(leaves_trail(K::Thor, true));
        assert!(leaves_trail(K::Mine, true));
        assert!(!leaves_trail(K::Mine, false), "a laid mine stays put");
        assert!(!leaves_trail(K::Bullet, true));
        assert!(!leaves_trail(K::Shrapnel, true));
    }
    use super::view::lerp_direction;
    use oss_proto::settings::{ClientSettings, SpawnPosition};

    #[test]
    fn team_spawns_and_radar_mode_halves() {
        let mut cs = ClientSettings::default();
        assert_eq!(spawn_area(&cs, 0), None);
        // RadarMode 1: even frequencies on the left, odd on the right.
        cs.set_radar_mode(1);
        assert_eq!(spawn_area(&cs, 0), Some(((0x80, 0x180), 0x80)));
        assert_eq!(spawn_area(&cs, 1), Some(((0x380, 0x180), 0x80)));
        // RadarMode 4: quarters.
        cs.set_radar_mode(4);
        assert_eq!(spawn_area(&cs, 2), Some(((0x80, 0x380), 0x80)));
        assert_eq!(spawn_area(&cs, 3), Some(((0x380, 0x380), 0x80)));
        // Spawn points win, by frequency over those set; x = 0 is the middle.
        cs.spawns[0] = SpawnPosition::new(100, 200, 5);
        cs.spawns[1] = SpawnPosition::new(0, 900, 10);
        assert_eq!(spawn_area(&cs, 0), Some(((100, 200), 5)));
        assert_eq!(spawn_area(&cs, 1), Some(((512, 900), 10)));
        assert_eq!(spawn_area(&cs, 2), Some(((100, 200), 5)));
    }

    #[test]
    fn direction_interpolates_the_short_way() {
        assert_eq!(lerp_direction(39_500, 500, 0.5), 0);
        assert_eq!(lerp_direction(0, 10_000, 0.5), 5);
    }
}

/// A hidden window (oss-client#272): the ship stays in real time while the
/// browser runs the tab about once a second, stops when it can't, and flies
/// on no key held from before.
#[cfg(test)]
mod hidden_tests {
    use super::*;
    use oss_sim::{Pos, Vel};
    use winit::keyboard::KeyCode;

    /// A sandbox with our ship in play at `at` (pixels) moving at `vel`
    /// (pixels per 10 s, the wire's unit), its clock at `t0`.
    fn flying(at: (i32, i32), vel: (i32, i32)) -> (Sandbox, Instant) {
        let mut s = Sandbox::for_test();
        s.spectating = false;
        let i = s.me_index();
        s.world.ships[i].pos = Pos::from_pixels(at.0, at.1);
        s.world.ships[i].vel = Vel::from_wire(vel.0, vel.1);
        let t0 = Instant::now();
        s.last = t0;
        (s, t0)
    }

    /// What our next position packet would carry: place and velocity, the
    /// packet's own fields.
    fn packet(s: &Sandbox) -> (i16, i16, i16, i16) {
        let p = own_position(s.me(), None);
        (p.x, p.y, p.x_speed, p.y_speed)
    }

    /// Hidden, with a frame a second: each packet's place is where the one
    /// before, stamped a second earlier, said the ship would be by now, so a
    /// viewer's copy flies on and never hops back.
    #[test]
    fn a_hidden_ship_keeps_to_real_time() {
        let (mut s, t0) = flying((8192, 5000), (1000, 0));
        s.set_hidden(true);
        let mut input = InputState::default();
        let mut sent = vec![packet(&s)];
        for k in 1..=5 {
            s.update_at(&mut input, t0 + Duration::from_secs(k));
            sent.push(packet(&s));
        }
        for w in sent.windows(2) {
            let (before, now) = (w[0], w[1]);
            // pixels per 10 s, over one second
            let ahead = i32::from(before.0) + i32::from(before.2) / 10;
            assert!(
                (i32::from(now.0) - ahead).abs() <= 2,
                "a viewer showed x {ahead} by now; the packet says {}: {sent:?}",
                now.0
            );
            assert!(now.2 > 0, "still flying: {sent:?}");
        }
        assert!(!s.behind);
    }

    /// The same ship, seen at 100 frames a second: what a hidden frame
    /// covering `secs` has to come out as, tick for tick. It ends at
    /// [`end`], half a tick past the whole seconds, so the clock's rounding
    /// over thousands of frames can't leave the last tick unrun.
    fn seen_for(mut s: Sandbox, t0: Instant, secs: u64) -> Sandbox {
        s.last = t0;
        let mut input = InputState::default();
        for k in 1..=secs * 100 {
            s.update_at(&mut input, t0 + Duration::from_millis(k * 10));
        }
        s.update_at(&mut input, end(t0, secs));
        s
    }

    fn end(t0: Instant, secs: u64) -> Instant {
        t0 + Duration::from_millis(secs * 1000 + 5)
    }

    /// Our ship's place, speed, energy and life.
    fn state(s: &Sandbox) -> (Pos, Vel, i32, bool) {
        let me = s.me();
        (me.pos, me.vel, me.energy_points(), me.is_alive())
    }

    /// A minute between two frames (a browser's timers, a while after the
    /// tab went) runs every tick of it: the ship ends exactly where the same
    /// ship seen frame by frame does, bounces off walls included. Nothing is
    /// frozen and nothing is skipped.
    #[test]
    fn a_minute_long_gap_runs_every_tick() {
        let (mut hidden, t0) = flying((8192, 5000), (1500, 700));
        let (seen, _) = flying((8192, 5000), (1500, 700));
        let seen = seen_for(seen, t0, 60);
        hidden.set_hidden(true);
        let tick = hidden.world.tick;
        hidden.update_at(&mut InputState::default(), end(t0, 60));
        assert_eq!(hidden.world.tick.wrapping_sub(tick), 6_000);
        assert_eq!(state(&hidden), state(&seen));
        assert!(!hidden.behind);
    }

    /// A gap longer than a frame runs (two minutes of ticks) is carried
    /// into the next frames, not given up, and the ship sends no position
    /// until it is caught up, even once the window is seen again.
    #[test]
    fn a_gap_past_one_frame_is_carried_over() {
        let (mut s, t0) = flying((8192, 5000), (0, 0));
        s.set_hidden(true);
        let tick = s.world.tick;
        let mut input = InputState::default();
        s.update_at(&mut input, t0 + Duration::from_secs(150));
        assert!(s.behind, "15 000 ticks owed, 12 000 run");
        s.set_hidden(false);
        s.update_at(&mut input, t0 + Duration::from_millis(150_010));
        assert!(!s.behind);
        assert_eq!(s.world.tick.wrapping_sub(tick), 15_001);
    }

    /// Another ship, `id`, at `at` facing east (rotation 10), on another
    /// team.
    fn enemy(s: &mut Sandbox, id: u16, at: (i32, i32)) -> usize {
        let i = s.world.add_ship(id, 0, 1);
        s.world.ships[i].pos = Pos::from_pixels(at.0, at.1);
        s.world.ships[i].vel = Vel::default();
        i
    }

    /// A shot fired at a hidden ship at a frame a second hits it as it hits
    /// the same ship seen: the same energy lost (or the same death).
    #[test]
    fn a_hidden_ship_takes_a_hit_as_a_seen_one() {
        let shoot = |s: &mut Sandbox| {
            let i = enemy(s, 8, (8000, 5000));
            let st = oss_sim::RemoteState {
                x: 8000,
                y: 5000,
                direction: 10,
                ..Default::default()
            };
            let w = super::remote_weapon(oss_proto::WeaponInfo(0x0021)).unwrap();
            s.world.fire_remote(i, &st, w, 0, &mut Vec::new());
        };
        let (mut hidden, t0) = flying((8192, 5000), (0, 0));
        let (mut seen, _) = flying((8192, 5000), (0, 0));
        let full = state(&seen).2;
        shoot(&mut hidden);
        shoot(&mut seen);
        let seen = seen_for(seen, t0, 1);
        hidden.set_hidden(true);
        hidden.update_at(&mut InputState::default(), end(t0, 1));
        assert!(state(&seen).2 < full || !state(&seen).3, "the shot hits");
        assert_eq!(state(&hidden).2, state(&seen).2, "the same energy lost");
        assert_eq!(state(&hidden).3, state(&seen).3);
    }

    /// What the session hands over when the tab wakes after `secs`: a
    /// report from ship 8 a second before the end, firing a bullet east at
    /// us, as `pump_network` gets it.
    fn shot_report(end_ms: u32) -> SessionEvent {
        SessionEvent::PlayerMoved {
            pid: 8,
            pos: oss_session::RemotePosition {
                x: 8000,
                y: 5000,
                rotation: 10,
                server_ticks: (end_ms - 1_000) / 10,
                weapon: Some(oss_proto::WeaponInfo(0x0021)),
                ..Default::default()
            },
        }
    }

    /// The server's clock (ms) at the hidden frame's end, in these tests.
    const END_MS: u32 = 1_000_000;

    /// A ship at rest with ship 8 west of it, hidden, and the session's
    /// `events` taken in as `pump_network` takes them, then the minute-long
    /// frame they came in run. Returns our energy at full, and the sandbox.
    fn wake_with(events: Vec<SessionEvent>) -> (i32, Sandbox) {
        let (mut s, t0) = flying((8192, 5000), (0, 0));
        let full = state(&s).2;
        enemy(&mut s, 8, (8000, 5000));
        enemy(&mut s, 9, (8000, 4000));
        s.set_hidden(true);
        s.take_events(events, END_MS / 10, END_MS);
        s.update_at(&mut InputState::default(), end(t0, 60));
        (full, s)
    }

    /// A shot that comes in while the tab is throttled, fired a second
    /// before the end of a minute-long gap, lands as the frame catches up,
    /// at the tick it stands for. (Released before the first tick, as a
    /// frame's reports used to be, it would land a minute early and the
    /// energy would long have come back.)
    #[test]
    fn a_shot_during_a_long_gap_lands_at_its_tick() {
        let (full, s) = wake_with(vec![shot_report(END_MS)]);
        let (_, _, energy, alive) = state(&s);
        assert!(
            energy < full || !alive,
            "the shot landed: energy {energy} of {full}, alive {alive}"
        );
    }

    /// The shooter is killed in the same gap, after firing: the kill comes
    /// in with the shot, but is applied after the ticks, so the shot still
    /// lands and the shooter still dies. (Applied first, it threw away the
    /// shooter's reports still queued, the shot among them.)
    #[test]
    fn a_shot_lands_though_its_shooter_was_killed_after() {
        let kill = SessionEvent::Kill {
            killer: 9,
            killed: 8,
            bounty: 0,
            green: 0,
            flags: 0,
        };
        let (full, s) = wake_with(vec![shot_report(END_MS), kill]);
        let (_, _, energy, alive) = state(&s);
        assert!(
            energy < full || !alive,
            "the shot landed: energy {energy} of {full}, alive {alive}"
        );
        let shooter = s.world.ship_index(8).unwrap();
        assert!(!s.world.ships[shooter].is_alive(), "and the kill too");
    }

    /// The first frame after the window is seen again runs the whole gap
    /// since the last hidden one, not a seen frame's 250 ms.
    #[test]
    fn the_frame_that_wakes_runs_its_whole_gap() {
        let (mut s, t0) = flying((8192, 5000), (1000, 0));
        let mut input = InputState::default();
        s.set_hidden(true);
        s.update_at(&mut input, end(t0, 1));
        let tick = s.world.tick;
        s.set_hidden(false);
        s.update_at(&mut input, end(t0, 2));
        assert_eq!(s.world.tick.wrapping_sub(tick), 100);
        // and after it, frames are seen ones again
        assert!(!s.behind);
        s.update_at(&mut input, end(t0, 4));
        assert_eq!(s.world.tick.wrapping_sub(tick), 125, "cut to 250 ms");
    }

    /// The minute-long hidden frame of [`wake_with`], with ship type 1
    /// given two barrels so a shot from it differs from type 0's, and ship
    /// 8 placed by `setup` first.
    fn wake_two_barrels(setup: impl FnOnce(&mut Sandbox), events: Vec<SessionEvent>) -> Sandbox {
        let (mut s, t0) = flying((8192, 5000), (0, 0));
        s.world.settings.ships[1].double_barrel = true;
        setup(&mut s);
        s.set_hidden(true);
        s.take_events(events, END_MS / 10, END_MS);
        s.update_at(&mut InputState::default(), end(t0, 60));
        s
    }

    fn ship_changed(pid: i16, ship: u8) -> SessionEvent {
        SessionEvent::ShipChanged { pid, ship, freq: 1 }
    }

    /// Ship 8 changes from type 0 to type 1 in the gap, then fires: the shot
    /// is type 1's (two barrels), as from a ship that was type 1 all along.
    /// (Applied after the ticks, the change came too late, and the shot
    /// flew as type 0's.)
    #[test]
    fn a_ship_change_then_a_shot_fires_the_new_ships_shot() {
        let at_8 = |kind: u8| {
            move |s: &mut Sandbox| {
                let i = s.world.add_ship(8, kind, 1);
                s.world.ships[i].pos = Pos::from_pixels(8000, 5000);
            }
        };
        let changed = wake_two_barrels(at_8(0), vec![ship_changed(8, 1), shot_report(END_MS)]);
        let all_along = wake_two_barrels(at_8(1), vec![shot_report(END_MS)]);
        let single = wake_two_barrels(at_8(0), vec![shot_report(END_MS)]);
        assert_ne!(
            state(&single).2,
            state(&all_along).2,
            "two barrels hit harder"
        );
        assert_eq!(state(&changed).2, state(&all_along).2);
    }

    /// Ship 8 comes out of spectator mode in the gap, then fires: it is in
    /// the arena for the shot, which lands. (Applied after the ticks, the
    /// shot found no ship and was lost; an entry to the arena is the same
    /// path.)
    #[test]
    fn a_ship_out_of_spectator_then_a_shot_lands() {
        let s = wake_two_barrels(|_| {}, vec![ship_changed(8, 0), shot_report(END_MS)]);
        let (_, _, energy, alive) = state(&s);
        assert!(energy < 1700 || !alive, "the shot landed: energy {energy}");
    }

    /// Ship 8 fires, is killed, comes back and reports again, all in the
    /// gap: the shot lands, and ship 8 ends alive where its last report put
    /// it. (Applied after the ticks, the kill marked the living ship dead.)
    #[test]
    fn a_kill_then_a_respawn_leaves_the_ship_alive() {
        let kill = SessionEvent::Kill {
            killer: 9,
            killed: 8,
            bounty: 0,
            green: 0,
            flags: 0,
        };
        let back = SessionEvent::PlayerMoved {
            pid: 8,
            pos: oss_session::RemotePosition {
                x: 9000,
                y: 6000,
                server_ticks: (END_MS - 200) / 10,
                ..Default::default()
            },
        };
        let (full, s) = wake_with(vec![shot_report(END_MS), kill, back]);
        let (_, _, energy, alive) = state(&s);
        assert!(energy < full || !alive, "the shot landed: energy {energy}");
        let i = s.world.ship_index(8).unwrap();
        assert!(s.world.ships[i].is_alive(), "alive again");
        assert_eq!(s.world.ships[i].pos.pixels().x / 100, 90);
    }

    /// As [`a_kill_then_a_respawn_leaves_the_ship_alive`], with the
    /// server's tick count past the point where its clock in milliseconds
    /// wraps: the whole catch-up path, with the kill's place kept in ticks.
    #[test]
    fn a_kills_place_survives_the_clock_wrapping() {
        let end_ticks: u32 = u32::MAX / 10 + 300; // ms wrap 3 s before the end
        let end_ms = end_ticks.wrapping_mul(10);
        let report = |ticks: u32, x: i16, weapon| SessionEvent::PlayerMoved {
            pid: 8,
            pos: oss_session::RemotePosition {
                x,
                y: 5000,
                rotation: 10,
                server_ticks: ticks,
                weapon,
                ..Default::default()
            },
        };
        let kill = SessionEvent::Kill {
            killer: 9,
            killed: 8,
            bounty: 0,
            green: 0,
            flags: 0,
        };
        let (mut s, t0) = flying((8192, 5000), (0, 0));
        let full = state(&s).2;
        enemy(&mut s, 8, (8000, 5000));
        enemy(&mut s, 9, (8000, 4000));
        s.set_hidden(true);
        let fired = report(end_ticks - 100, 8000, Some(oss_proto::WeaponInfo(0x0021)));
        let back = report(end_ticks - 20, 9000, None);
        s.take_events(vec![fired, kill, back], end_ticks, end_ms);
        s.update_at(&mut InputState::default(), end(t0, 60));
        let (_, _, energy, alive) = state(&s);
        assert!(energy < full || !alive, "the shot landed: energy {energy}");
        let i = s.world.ship_index(8).unwrap();
        assert!(s.world.ships[i].is_alive(), "alive again");
        assert_eq!(s.world.ships[i].pos.pixels().x / 100, 90);
    }

    /// Thrust held as the tab went: hidden, the ship coasts at the speed it
    /// had and doesn't speed up on the stale key. Seen, the same key does.
    #[test]
    fn a_key_held_when_hidden_does_not_fly_the_ship() {
        let speed = |s: &Sandbox| s.me().vel.to_wire().length();
        let mut input = InputState::default();
        input.press(Stroke::press(KeyCode::ArrowUp));

        let (mut seen, t0) = flying((8192, 5000), (0, -200));
        let before = speed(&seen);
        seen.update_at(&mut input, t0 + Duration::from_millis(200));
        assert!(speed(&seen) > before, "the key is thrust while seen");

        let (mut hidden, t0) = flying((8192, 5000), (0, -200));
        hidden.set_hidden(true);
        for k in 1..=3 {
            hidden.update_at(&mut input, t0 + Duration::from_secs(k));
        }
        assert_eq!(speed(&hidden), before, "it coasts");
    }

    /// The pad doesn't fly the ship while the HUD menu or its editor is
    /// up; put away, the same held button does.
    #[test]
    fn the_pad_flies_nothing_under_the_hud_menu() {
        let speed = |s: &Sandbox| s.me().vel.to_wire().length();
        let mut input = InputState::default();
        input.pad_button(PadButton::DPadUp, true);
        let (mut s, t0) = flying((8192, 5000), (0, -200));
        let before = speed(&s);
        s.open_hud_menu();
        s.update_at(&mut input, t0 + Duration::from_millis(200));
        assert_eq!(speed(&s), before, "it coasts under the menu");
        s.hud_edit = Default::default();
        s.update_at(&mut input, t0 + Duration::from_millis(400));
        assert!(speed(&s) > before, "thrust once it is put away");
    }

    /// A player with only a pad gets out of the HUD menu and its editor:
    /// B cancels the editor, and Start closes the menu, without opening the
    /// game's Esc menu. B is also the bomb: held on after it closes the
    /// editor it drops none, however long it stays down; let go and
    /// pressed again, it bombs.
    #[test]
    fn the_pad_puts_the_hud_menu_away() {
        let (mut s, t0) = flying((8192, 5000), (0, 0));
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut input = InputState::default();
        s.open_hud_menu();
        s.open_hud_editor(None);
        input.pad_button(PadButton::East, true);
        s.update_at(&mut input, at(50));
        assert!(!s.hud_edit.editing(), "B cancels the editor");
        assert!(!s.hud_edit.open());
        for ms in [150, 300, 600, 900] {
            s.update_at(&mut input, at(ms));
        }
        assert_eq!(
            s.world.projectiles.len(),
            0,
            "the B that closed it is no bomb"
        );
        input.pad_button(PadButton::East, false);
        s.update_at(&mut input, at(1000));
        input.pad_button(PadButton::East, true);
        s.update_at(&mut input, at(1100));
        assert!(!s.world.projectiles.is_empty(), "a fresh B bombs");
        input.pad_button(PadButton::East, false);

        s.open_hud_menu();
        input.pad_button(PadButton::Start, true);
        s.update_at(&mut input, at(1200));
        assert!(!s.hud_edit.open(), "Start closes the menu");
        assert!(!s.menu, "and doesn't open the Esc menu");
        s.update_at(&mut input, at(1400));
        assert!(!s.menu, "nor does Start still held");

        // Start and B in the same update: both are the menu's.
        let (mut s, t0) = flying((8192, 5000), (0, 0));
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut input = InputState::default();
        s.open_hud_menu();
        input.pad_button(PadButton::Start, true);
        input.pad_button(PadButton::East, true);
        for ms in [50, 200, 500, 800] {
            s.update_at(&mut input, at(ms));
        }
        assert!(!s.hud_edit.open());
        assert!(
            s.world.projectiles.is_empty(),
            "B pressed with Start is no bomb"
        );
    }

    /// A remote ship 8, alive at (8000, 5000), in a sandbox flying ship 0.
    fn with_remote() -> Sandbox {
        let (mut s, _) = flying((8192, 5000), (0, 0));
        let i = s.world.add_remote_ship(8, 0, 1);
        let at = oss_session::RemotePosition {
            x: 8000,
            y: 5000,
            ..Default::default()
        };
        s.world.set_remote_state(i, &super::remote_state(&at), 0);
        s
    }

    fn dead_report(s: &mut Sandbox) {
        let due = super::super::playout::Due {
            pid: 8,
            age: 0,
            item: oss_session::RemotePosition {
                x: -1,
                y: -1,
                ..Default::default()
            },
        };
        let mut ev = Vec::new();
        s.apply_reports(vec![due], &mut ev);
        assert!(explosions(&ev).is_empty(), "a dead report alone is silent");
    }

    fn kill_8(s: &mut Sandbox) -> Vec<Event> {
        let kill = SessionEvent::Kill {
            killer: 9,
            killed: 8,
            bounty: 0,
            green: 0,
            flags: 0,
        };
        let mut ev = Vec::new();
        let (t, ms) = (s.world.tick, s.world.tick.wrapping_mul(10));
        s.session_events(vec![kill], t, ms, &mut ev);
        ev
    }

    fn explosions(ev: &[Event]) -> Vec<Pos> {
        ev.iter()
            .filter_map(|e| match e {
                Event::ShipKilled { ship: 8, pos, .. } => Some(*pos),
                _ => None,
            })
            .collect()
    }

    /// A Kill for a ship that is still shown explodes it, once.
    #[test]
    fn a_kill_explodes_a_shown_ship() {
        let mut s = with_remote();
        assert_eq!(explosions(&kill_8(&mut s)).len(), 1);
    }

    /// A "dead" report that beat the Kill hid the ship: the Kill still
    /// explodes it where it was hidden.
    #[test]
    fn a_kill_after_a_dead_report_still_explodes() {
        let mut s = with_remote();
        let i = s.world.ship_index(8).unwrap();
        let at = s.world.ships[i].pos;
        dead_report(&mut s);
        assert!(!s.world.ships[i].is_alive(), "hidden by the report");
        assert_eq!(explosions(&kill_8(&mut s)), vec![at]);
        assert!(explosions(&kill_8(&mut s)).is_empty(), "only once");
    }

    /// Hidden too long ago, or hidden and then gone to spectator: no
    /// explosion.
    #[test]
    fn a_late_kill_or_a_spectator_does_not_explode() {
        let mut s = with_remote();
        dead_report(&mut s);
        s.world.tick += super::HIDDEN_KILL_TICKS + 1;
        assert!(explosions(&kill_8(&mut s)).is_empty(), "too late");

        let mut s = with_remote();
        dead_report(&mut s);
        let mut ev = Vec::new();
        let (t, ms) = (s.world.tick, s.world.tick.wrapping_mul(10));
        s.session_events(vec![ship_changed(8, SPECTATOR)], t, ms, &mut ev);
        assert!(explosions(&kill_8(&mut s)).is_empty(), "went to spectator");
    }

    #[test]
    fn a_kill_cannot_explode_a_ship_hidden_in_the_previous_arena() {
        let mut s = with_remote();
        dead_report(&mut s);
        s.leave_arena(1);
        assert!(explosions(&kill_8(&mut s)).is_empty());
    }

    /// A Kill exactly [`HIDDEN_KILL_TICKS`] (1 s) after the dead report
    /// still explodes the ship: the window includes its edge.
    #[test]
    fn a_kill_at_the_window_edge_still_explodes() {
        let mut s = with_remote();
        let i = s.world.ship_index(8).unwrap();
        let at = s.world.ships[i].pos;
        dead_report(&mut s);
        s.world.tick += super::HIDDEN_KILL_TICKS;
        assert_eq!(explosions(&kill_8(&mut s)), vec![at]);
    }

    /// Only your own ship rolls: any other ship is drawn level, for the
    /// world and for packs alike (both use `ship_roll`).
    #[test]
    fn other_ships_are_drawn_level() {
        let (mut s, _) = flying((8192, 5000), (0, 2000));
        let me = s.me_id;
        let i = s.me_index();
        s.world.ships[i].rotation = 10_000;
        s.world.ships[i].thrusting = 1;
        let j = enemy(&mut s, 8, (8000, 5000));
        s.world.ships[j].vel = Vel::from_wire(0, 2000);
        s.world.ships[j].rotation = 10_000;
        s.world.ships[j].thrusting = 1;
        for _ in 0..20 {
            let me_ship = s.world.ships.iter().find(|x| x.id == me);
            s.rolls.tick(me_ship);
        }
        assert_ne!(s.ship_roll(me), 0, "your ship rolls");
        assert_eq!(s.ship_roll(8), 0, "another ship stays level");
    }
}

/// A live swap (`LEVEL_FILE`) through a real session: the zone grants
/// `level_file_swap`, the player enters, the server shows an object no file
/// holds yet, then swaps in a graphics file that brings it, then removes the
/// file.
#[cfg(test)]
mod level_file_swap_tests {
    use oss_formats::{Lvz as LvzFile, ObjectSection, Section};
    use oss_proto::ObjectData;
    use oss_proto::common::ObjectToggle;
    use oss_proto::ext::{
        self, Capabilities, CapsAck, Frame, LevelFile, LevelFileAction, Message, Via,
    };
    use oss_proto::objects::mode;
    use oss_proto::s2c::{
        EnteringArena, LoginResponse, MapFile, MapFilename, PlayerId, ToggleObjects,
    };
    use oss_proto::{C2SPacket, FixedStr, Packet, checksum};

    use super::Sandbox;
    use crate::game::input::InputState;

    const NAME: &str = "zlgfx-0123456789abcdef.lvz";

    /// A zone that logs the player in and answers the extension handshake,
    /// granting `level_file_swap` only when `grant` is set.
    struct Zone {
        server: oss_net::Server<u8>,
        grant: bool,
    }

    impl Zone {
        fn new(grant: bool) -> Self {
            let mut server = oss_net::Server::new(oss_net::Config::server());
            server.add_acceptor(Box::new(oss_net::VieAcceptor::default()));
            Zone { server, grant }
        }

        fn send(&mut self, packet: &impl Packet) {
            let mut out = Vec::new();
            packet.encode(&mut out);
            self.server.send(&0, &out, true);
        }

        fn send_frame(&mut self, m: LevelFile) {
            let f = Frame::control(Message::LevelFile(m))
                .encode(Via::DATAGRAM)
                .unwrap();
            self.server.send(&0, &f, true);
        }

        fn handle(&mut self, pkt: &[u8]) {
            if pkt.first() == Some(&ext::TYPE) {
                if let Ok(Frame {
                    message: Message::Caps(_),
                    ..
                }) = Frame::decode(pkt, Via::DATAGRAM)
                {
                    let ack = Frame::control(Message::CapsAck(CapsAck {
                        ext_protocol: ext::PROTO,
                        caps: Capabilities {
                            level_file_swap: self.grant,
                            ..Capabilities::default()
                        },
                        packs: Vec::new(),
                    }))
                    .encode(Via::DATAGRAM)
                    .unwrap();
                    self.server.send(&0, &ack, true);
                }
                return;
            }
            if let Ok(C2SPacket::Login(_) | C2SPacket::ContLogin(_)) = C2SPacket::decode(pkt) {
                self.send(&LoginResponse {
                    code: 0,
                    server_version: 134,
                    ..Default::default()
                });
            }
        }
    }

    fn pump(s: &mut Sandbox, zone: &mut Zone, now: &mut u64, ms: u64) {
        let session = &mut s.net.as_mut().unwrap().session;
        let end = *now + ms;
        while *now < end {
            *now += 10;
            session.tick(*now);
            session.flush(*now);
            zone.server.tick(*now);
            while let Some(d) = session.poll_transmit() {
                zone.server.handle_datagram(*now, 0, &d);
            }
            while let Some((_, e)) = zone.server.poll_event() {
                if let oss_net::Event::Packet(p) = e {
                    zone.handle(&p);
                }
            }
            while let Some((_, d)) = zone.server.poll_transmit() {
                session.handle_datagram(*now, &d);
            }
        }
    }

    /// A graphics file holding one server-controlled screen object, 42.
    fn graphics_file() -> Vec<u8> {
        let mut obj = ObjectData::screen(42, 0, 0, 0, 0);
        obj.set_mode(mode::SERVER_CONTROLLED);
        LvzFile {
            sections: vec![Section::objects(&ObjectSection {
                version: *b"CLV2",
                objects: vec![obj],
                images: vec![],
            })],
        }
        .to_bytes()
    }

    fn swap(seq: u32, file: Vec<u8>) -> LevelFile {
        LevelFile {
            version: 0,
            stay: 1,
            seq,
            name: NAME.into(),
            action: LevelFileAction::Swap {
                sha256: oss_session::level_files::sha256(&file),
                file,
            },
        }
    }

    fn remove(seq: u32) -> LevelFile {
        LevelFile {
            version: 0,
            stay: 1,
            seq,
            name: NAME.into(),
            action: LevelFileAction::Remove,
        }
    }

    /// Logged in to `zone`, with the connecting screen up: no game yet.
    fn connecting(zone: &mut Zone, now: &mut u64) -> Sandbox {
        let mut s = Sandbox::for_test();
        let cfg = oss_session::SessionConfig {
            name: "tester".into(),
            ..Default::default()
        };
        s.net = Some(crate::game::online::Online::detached(
            oss_session::Session::new(cfg, 0, 1),
        ));
        pump(&mut s, zone, now, 2_000);
        s
    }

    /// The connecting screen pumps and drops what it gets, as the app does.
    fn connecting_screen_pumps(s: &mut Sandbox) {
        let _ = s.net.as_mut().unwrap().pump();
    }

    /// The game screen takes over, as [`Sandbox::new_online`] does it.
    fn game_starts(s: &mut Sandbox) {
        let net = s.net.as_mut().unwrap();
        let files = std::mem::take(&mut net.files);
        net.game_started();
        s.wear_first_arena(files);
    }

    /// Logged in to `zone` and entered its arena, the server having shown
    /// object 42 before any file holds it.
    fn entered(zone: &mut Zone, now: &mut u64) -> (Sandbox, InputState) {
        let mut s = connecting(zone, now);
        game_starts(&mut s);
        zone.send(&PlayerId {
            pid: 3,
            arena: None,
        });
        zone.send(&EnteringArena {});
        zone.send(&ToggleObjects {
            toggles: vec![ObjectToggle::new(42, true)],
        });
        pump(&mut s, zone, now, 500);
        let mut input = InputState::default();
        s.update(&mut input);
        assert!(s.lvz.objects.is_empty(), "no level file yet");
        (s, input)
    }

    fn shown(s: &Sandbox) -> Vec<u16> {
        s.lvz.shown().map(|o| o.id).collect()
    }

    /// Settings whose ship type 0 starts with `energy` and `recharge`, within
    /// maxima of 2000 and 1000, and with rotation, thrust and speed that
    /// follow `energy` (a fifth, a fiftieth and twice it), within maxima of
    /// 1000, 100 and 5000.
    fn ship_settings(energy: u16, recharge: u16) -> oss_proto::settings::ClientSettings {
        let mut cs = oss_proto::settings::ClientSettings::default();
        let ship = &mut cs.ships[0];
        ship.set_maximum_energy(2000);
        ship.set_initial_energy(energy);
        ship.set_maximum_recharge(1000);
        ship.set_initial_recharge(recharge);
        ship.set_maximum_rotation(1000);
        ship.set_initial_rotation(energy / 5);
        ship.set_maximum_thrust(100);
        ship.set_initial_thrust(energy / 50);
        ship.set_maximum_speed(5000);
        ship.set_initial_speed(energy * 2);
        cs
    }

    /// The stats of the player's ship that settings in play raise:
    /// maximum energy, recharge, rotation, thrust and speed.
    fn raised(s: &Sandbox) -> (u32, u32, u32, u32, u32) {
        let st = s.me().stats;
        (st.max_energy, st.recharge, st.rotation, st.thrust, st.speed)
    }

    /// oss-client#705: settings that arrive in play, after a shop buy's
    /// `RESULT` and `INVENTORY`, raise the player's ship at once, with no
    /// respawn: the HUD's energy cap and the recharge follow a higher
    /// initial value, while current energy, items and guns stay. A lower
    /// initial value shrinks nothing, and a spectator is left alone.
    #[test]
    fn settings_in_play_raise_the_ship_and_never_lower_it() {
        use oss_session::SessionEvent;
        let mut zone = Zone::new(false);
        let mut now = 0;
        let (mut s, mut input) = entered(&mut zone, &mut now);
        zone.send(&ship_settings(1000, 400));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        // The test sandbox starts from the sandbox's own settings, and the
        // entry's packet never lowers them, so the ship is set to what it
        // would have been built with online (from the session's settings).
        let i = match s.world.ship_index(s.me_id) {
            Some(i) => i,
            None => s.world.add_ship(s.me_id, 0, 0),
        };
        let ship = &mut s.world.ships[i];
        ship.kind = 0;
        ship.stats = oss_sim::ShipStats::initial(&s.world.settings.ships[0]);
        assert_eq!(ship.stats.max_energy, 1000, "the entry's settings");
        assert_eq!(
            (ship.stats.rotation, ship.stats.thrust, ship.stats.speed),
            (200, 20, 2000)
        );
        ship.energy = 600;
        ship.items.repels = 2;
        ship.guns = 2;

        // The buy's answers, addressed to the shop pack (none runs here),
        // then the settings again with Energy +1 applied.
        let (t, ms) = (s.world.tick, s.world.tick.wrapping_mul(10));
        s.session_events(
            vec![
                SessionEvent::ExtData {
                    pack_idx: 0,
                    payload: b"RESULT".to_vec(),
                },
                SessionEvent::ExtData {
                    pack_idx: 0,
                    payload: b"INVENTORY".to_vec(),
                },
            ],
            t,
            ms,
            &mut Vec::new(),
        );
        zone.send(&ship_settings(1100, 450));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        let me = s.me();
        assert_eq!(me.stats.max_energy, 1100, "the HUD's energy cap, at once");
        assert_eq!(me.stats.recharge, 450);
        assert_eq!(
            raised(&s),
            (1100, 450, 220, 22, 2200),
            "every stat, at once"
        );
        let me = s.me();
        // Energy is in thousandths of a point: not refilled to the new cap,
        // only recharged a little over the ticks run since.
        assert!(
            (600..100_000).contains(&me.energy),
            "energy kept: {}",
            me.energy
        );
        assert_eq!((me.items.repels, me.guns), (2, 2), "prizes kept");

        // Lower initial values shrink nothing.
        zone.send(&ship_settings(900, 300));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        assert_eq!(raised(&s), (1100, 450, 220, 22, 2200));

        // A spectator's placeholder ship is not raised: the player goes to
        // spectator mode as the client does on the zone's word.
        let (t, ms) = (s.world.tick, s.world.tick.wrapping_mul(10));
        s.session_events(
            vec![SessionEvent::ShipChanged {
                pid: s.me_id as i16,
                ship: oss_session::SPECTATOR,
                freq: 0,
            }],
            t,
            ms,
            &mut Vec::new(),
        );
        s.update(&mut input);
        assert!(s.spectating, "in spectator mode");
        let before = s.me().stats;
        assert!(before.max_energy < 1200, "{before:?}");
        zone.send(&ship_settings(1200, 500));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        assert_eq!(s.me().stats, before);
    }

    #[test]
    fn a_swap_is_worn_with_the_servers_object_state_and_a_removal_takes_it_away() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, mut input) = entered(&mut zone, &mut now);
        assert!(s.net.as_ref().unwrap().session.level_file_swap());
        assert!(oss_session::level_files::level_ok(&graphics_file()));

        zone.send_frame(swap(1, graphics_file()));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        assert_eq!(s.lvz.objects.len(), 1, "the swapped file is worn");
        assert_eq!(
            shown(&s),
            [42],
            "the object the server showed before any file held it is shown"
        );
        // the zone's older entry copy of the same file, under the 16 bytes
        // of its name the map listing holds, reaches the game afterwards, as
        // a download that ends late does: the swap stays worn
        let mut older = ObjectData::screen(42, 5, 5, 0, 0);
        older.set_mode(mode::SERVER_CONTROLLED);
        let older = LvzFile {
            sections: vec![Section::objects(&ObjectSection {
                version: *b"CLV2",
                objects: vec![older],
                images: vec![],
            })],
        }
        .to_bytes();
        s.net
            .as_mut()
            .unwrap()
            .files
            .push((NAME[..16].into(), older));
        s.update(&mut input);
        assert_eq!(s.lvz.objects.len(), 1, "the entry copy is not added");

        // a file that fails the level file check is refused: the worn file
        // stays
        zone.send_frame(swap(2, b"not a level file".to_vec()));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        assert_eq!(shown(&s), [42]);
        assert_eq!(s.net.as_ref().unwrap().session.level_files().refused(), 1);

        zone.send_frame(remove(3));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        assert!(s.lvz.objects.is_empty(), "the removal takes the file away");
    }

    /// An entry level file still waiting to load when a swap lands is loaded
    /// once, by the rebuild, not again from the waiting queue.
    #[test]
    fn an_entry_file_waiting_when_a_swap_lands_is_loaded_once() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, mut input) = entered(&mut zone, &mut now);
        let other = LvzFile {
            sections: vec![Section::objects(&ObjectSection {
                version: *b"CLV2",
                objects: vec![ObjectData::map(7, 100, 100)],
                images: vec![],
            })],
        }
        .to_bytes();
        let entry = |name: &str, sum: u32| MapFile {
            name: FixedStr::new(name.as_bytes()),
            checksum: sum,
            size: 1,
        };
        zone.send(&MapFilename::Files(vec![
            entry("arena.lvl", 1),
            entry("other.lvz", checksum::crc32(&other)),
        ]));
        pump(&mut s, &mut zone, &mut now, 500);
        // the entry copy is accepted, and the swap lands before the game
        // has loaded it
        assert!(
            s.net
                .as_mut()
                .unwrap()
                .session
                .use_cached_file("other.lvz", &other)
        );
        zone.send_frame(swap(1, graphics_file()));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        let mut ids: Vec<u16> = s.lvz.objects.iter().map(|o| o.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, [7, 42], "each file loaded once");
    }

    /// A swap that lands while the connecting screen is up, after the
    /// server showed object 42, is worn when the game starts, with 42 shown.
    #[test]
    fn a_swap_before_the_game_starts_is_worn_when_it_does() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let mut s = connecting(&mut zone, &mut now);
        zone.send(&PlayerId {
            pid: 3,
            arena: None,
        });
        zone.send(&EnteringArena {});
        zone.send(&ToggleObjects {
            toggles: vec![ObjectToggle::new(42, true)],
        });
        zone.send_frame(swap(1, graphics_file()));
        pump(&mut s, &mut zone, &mut now, 500);
        connecting_screen_pumps(&mut s);
        game_starts(&mut s);
        let mut input = InputState::default();
        s.update(&mut input);
        assert_eq!(shown(&s), [42]);
    }

    /// A removal of a listed file still downloading while the connecting
    /// screen is up: its entry copy, arriving afterwards, is not worn.
    #[test]
    fn a_removal_before_the_game_starts_wins_over_the_entry_copy() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let mut s = connecting(&mut zone, &mut now);
        let file = graphics_file();
        // the map listing holds 16 bytes of the graphics file's name
        let listed = &NAME[..16];
        zone.send(&PlayerId {
            pid: 3,
            arena: None,
        });
        zone.send(&EnteringArena {});
        zone.send(&MapFilename::Files(vec![
            MapFile {
                name: FixedStr::new(b"arena.lvl"),
                checksum: 1,
                size: 1,
            },
            MapFile {
                name: FixedStr::new(NAME.as_bytes()),
                checksum: checksum::crc32(&file),
                size: 1,
            },
        ]));
        zone.send_frame(remove(1));
        pump(&mut s, &mut zone, &mut now, 500);
        connecting_screen_pumps(&mut s);
        let net = s.net.as_mut().unwrap();
        assert!(
            net.session.level_files().decided(listed),
            "the removal decided it"
        );
        assert!(
            net.session.use_cached_file(listed, &file),
            "the entry copy arrives"
        );
        connecting_screen_pumps(&mut s);
        assert_eq!(s.net.as_ref().unwrap().files.len(), 1, "and waits to load");
        game_starts(&mut s);
        let mut input = InputState::default();
        s.update(&mut input);
        assert!(s.lvz.objects.is_empty(), "the removal wins");
    }

    /// A file loaded by hand (`--lvz`) stays worn when a swap rebuilds the
    /// arena's own files.
    #[test]
    fn a_hand_loaded_file_stays_across_a_swap() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, mut input) = entered(&mut zone, &mut now);
        let other = LvzFile {
            sections: vec![Section::objects(&ObjectSection {
                version: *b"CLV2",
                objects: vec![ObjectData::map(7, 100, 100)],
                images: vec![],
            })],
        }
        .to_bytes();
        s.load_lvz("by-hand.lvz", &other);
        zone.send_frame(swap(1, graphics_file()));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        let mut ids: Vec<u16> = s.lvz.objects.iter().map(|o| o.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, [7, 42]);
    }

    #[test]
    fn without_the_grant_a_swap_is_ignored() {
        let mut zone = Zone::new(false);
        let mut now = 0;
        let (mut s, mut input) = entered(&mut zone, &mut now);
        assert!(!s.net.as_ref().unwrap().session.level_file_swap());
        zone.send_frame(swap(1, graphics_file()));
        pump(&mut s, &mut zone, &mut now, 500);
        s.update(&mut input);
        assert!(s.lvz.objects.is_empty());
    }
}

/// Staff markers (`STAFF_LEVELS`) through a real session: the zone grants
/// `staff_levels` and lists a sysop, and the player list tags them `Z`, only
/// while the player's staff markers are on and only for whom the zone named.
#[cfg(test)]
mod staff_marker_tests {
    use oss_proto::common::PlayerData;
    use oss_proto::ext::{
        self, Capabilities, CapsAck, Frame, Message, StaffEntry, StaffLevels, Via,
    };
    use oss_proto::s2c::{LoginResponse, PlayerEntering, PlayerId};
    use oss_proto::wire::FixedStr;
    use oss_proto::{C2SPacket, Packet};

    use super::Sandbox;

    /// A zone that logs the player in and answers the extension handshake,
    /// granting `staff_levels` only when `grant` is set.
    struct Zone {
        server: oss_net::Server<u8>,
        grant: bool,
    }

    impl Zone {
        fn new(grant: bool) -> Self {
            let mut server = oss_net::Server::new(oss_net::Config::server());
            server.add_acceptor(Box::new(oss_net::VieAcceptor::default()));
            Zone { server, grant }
        }

        fn send(&mut self, packet: &impl Packet) {
            let mut out = Vec::new();
            packet.encode(&mut out);
            self.server.send(&0, &out, true);
        }

        fn handle(&mut self, pkt: &[u8]) {
            if pkt.first() == Some(&ext::TYPE) {
                if let Ok(Frame {
                    message: Message::Caps(_),
                    ..
                }) = Frame::decode(pkt, Via::DATAGRAM)
                {
                    let ack = Frame::control(Message::CapsAck(CapsAck {
                        ext_protocol: ext::PROTO,
                        caps: Capabilities {
                            staff_levels: self.grant,
                            ..Capabilities::default()
                        },
                        packs: Vec::new(),
                    }))
                    .encode(Via::DATAGRAM)
                    .unwrap();
                    self.server.send(&0, &ack, true);
                }
                return;
            }
            if let Ok(C2SPacket::Login(_) | C2SPacket::ContLogin(_)) = C2SPacket::decode(pkt) {
                self.send(&LoginResponse {
                    code: 0,
                    server_version: 134,
                    ..Default::default()
                });
            }
        }
    }

    fn pump(s: &mut Sandbox, zone: &mut Zone, now: &mut u64, ms: u64) {
        let session = &mut s.net.as_mut().unwrap().session;
        let end = *now + ms;
        while *now < end {
            *now += 10;
            session.tick(*now);
            session.flush(*now);
            zone.server.tick(*now);
            while let Some(d) = session.poll_transmit() {
                zone.server.handle_datagram(*now, 0, &d);
            }
            while let Some((_, e)) = zone.server.poll_event() {
                if let oss_net::Event::Packet(p) = e {
                    zone.handle(&p);
                }
            }
            while let Some((_, d)) = zone.server.poll_transmit() {
                session.handle_datagram(*now, &d);
            }
        }
    }

    /// Logged in to `zone` and in its arena with ann (5) and bob (9); the zone
    /// then lists ann as its sysop.
    fn in_arena(grant: bool) -> Sandbox {
        let mut zone = Zone::new(grant);
        let mut now = 0;
        let mut s = Sandbox::for_test();
        let cfg = oss_session::SessionConfig {
            name: "tester".into(),
            ..Default::default()
        };
        s.net = Some(crate::game::online::Online::detached(
            oss_session::Session::new(cfg, 0, 1),
        ));
        pump(&mut s, &mut zone, &mut now, 2_000);
        zone.send(&PlayerId {
            pid: 3,
            arena: None,
        });
        let player = |pid, name: &[u8]| PlayerData {
            pid,
            name: FixedStr::new(name),
            ship: 0,
            attached_to: -1,
            ..Default::default()
        };
        zone.send(&PlayerEntering {
            players: vec![player(5, b"ann"), player(9, b"bob")],
        });
        let staff = Frame::control(Message::StaffLevels(StaffLevels {
            version: 0,
            full: true,
            entries: vec![StaffEntry {
                pid: 5,
                level: ext::staff_level::SYSOP,
            }],
        }))
        .encode(Via::DATAGRAM)
        .unwrap();
        zone.server.send(&0, &staff, true);
        pump(&mut s, &mut zone, &mut now, 500);
        s
    }

    fn tags(s: &Sandbox) -> Vec<(String, Option<char>)> {
        let mut t: Vec<_> = s
            .statbox_entries()
            .into_iter()
            .map(|e| (e.name, e.staff))
            .collect();
        t.sort();
        t
    }

    #[test]
    fn the_player_list_tags_whom_the_zone_names_while_markers_are_on() {
        let mut s = in_arena(true);
        assert!(s.display.staff_markers, "on by default");
        assert_eq!(tags(&s), [("ann".into(), Some('Z')), ("bob".into(), None)]);
        s.display.staff_markers = false;
        assert_eq!(
            tags(&s),
            [("ann".into(), None), ("bob".into(), None)],
            "markers off"
        );
    }

    #[test]
    fn without_the_grant_nobody_is_tagged() {
        let s = in_arena(false);
        assert_eq!(tags(&s), [("ann".into(), None), ("bob".into(), None)]);
    }
}
