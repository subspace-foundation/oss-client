//! Client packs' scripts in the game.
//!
//! Each pack with an entry script runs in its own [`oss_sandbox`] script with
//! the client profile. The game feeds it what it may see (its own ship, the
//! ships the game would draw anyway, the arena), calls its hooks, draws what it
//! drew, and carries out its sends and sounds. A pack never touches the ship:
//! the keys it can bind are the ones the game does not use, and when a script
//! overruns its budget three times it is disabled and the player flies on.
//!
//! What a script prints and every error it raises (with its line number and
//! traceback) go to the log and to a console overlay at the top of the
//! screen, which stays up for a few seconds after its newest line. A pack
//! can be [reloaded](Packs::reload) in place: if the new version fails to
//! load, the old one keeps running.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use web_time::Instant;

use oss_proto::ext::cues::Cue;
use oss_sandbox::client::SOUNDS_PER_SECOND;
use oss_sandbox::client::{
    ClientApi, ClientState, Command, GameEvent, Pack as Script, PackSettings, Player, Screen,
    UiEvent, Walls,
};
use oss_sandbox::game_hud::GameClock;
use oss_sandbox::graphics::{self, Blend, Paint, Style};
use oss_sandbox::hud_slots::{Board, Rank};
use oss_sandbox::item_rows::{self, Column, Placed, Row};
use oss_sandbox::sound::MUSIC_PER_SECOND;
use oss_sandbox::store::Store;
use oss_sandbox::{Align, Color, DrawOp, Effect, ErrorClass, Layer, Limits, Outcome, Release};
use oss_session::look;
use oss_session::pack::Pack;
use oss_session::store::{BlobStore, FolderStore, MemoryStore};
use oss_sim::World;
use oss_sim::map::{is_solid_id, tile};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use oss_sandbox::actions::{self, Bindings};

use super::look_page;
use super::pack_fx::{self, Fx, Look};
use super::pack_ui::{self, Paints};
use super::start_spots::Rect;
use super::view::{Canvas, color};
use crate::gfx::{QuadLook, Region, Renderer, TextureId};

/// Lines the console overlay keeps.
const CONSOLE_LINES: usize = 12;
/// Lines the Packs menu's Console page keeps, prints included.
pub(super) const CONSOLE_HISTORY: usize = 500;
/// How long the console stays up after its newest line, in milliseconds.
const CONSOLE_SHOW_MS: u64 = 10_000;
/// Longest console line kept, in bytes.
const CONSOLE_LINE_BYTES: usize = 200;
/// Lines of one error kept in the console: its message and the top of its
/// traceback.
const ERROR_LINES: usize = 8;
/// Seconds of frame time between pack ticks: the game's logic rate (100 a
/// second). `on_tick` runs at most this often, however fast the frames are,
/// with the time since its last run; draw hooks run only when something
/// could have changed (oss-client#106). Calling every hook on every frame
/// let an uncapped frame rate push even an empty hook over the sandbox's
/// CPU budget.
const TICK_SECS: f64 = 0.01;

/// A line of the console overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleLine {
    pub text: String,
    /// An error (drawn red) rather than something the script printed.
    pub error: bool,
}

/// What pack scripts printed and the errors they raised, newest last.
///
/// Only errors and the host's own notes (a reload) are drawn at the top of
/// the screen. What a script prints goes to the log and is kept here for
/// the pack's author, who reads it on the Packs menu's Console page; it is
/// not put in front of players (lua-sandbox, "Print"): a pack tells the
/// player things in its own UI, and its keys are in the Esc menu, so
/// load-time hints ("press B") were noise. Under `--pack-watch` the author
/// is at work, so prints are drawn at the top too ([`Console::show_prints`]).
#[derive(Default)]
pub(super) struct Console {
    /// Every line, prints included: the last [`CONSOLE_HISTORY`].
    lines: VecDeque<ConsoleLine>,
    /// The lines the overlay draws: everything but prints.
    shown: VecDeque<ConsoleLine>,
    /// Host time of the newest shown line.
    last: Option<u64>,
    /// Prints are drawn at the top too.
    show_prints: bool,
}

impl Console {
    /// Adds `text` from the pack called `pack`. A print keeps its first line;
    /// an error keeps up to [`ERROR_LINES`] lines (message and traceback).
    fn push(&mut self, pack: &str, text: &str, error: bool, now: u64) {
        self.add(pack, text, error, true, now);
    }

    /// Adds a line the script printed: kept (and logged by the caller), and
    /// drawn only with [`Console::show_prints`].
    fn print(&mut self, pack: &str, text: &str, now: u64) {
        self.add(pack, text, false, self.show_prints, now);
    }

    fn add(&mut self, pack: &str, text: &str, error: bool, shown: bool, now: u64) {
        let keep = if error { ERROR_LINES } else { 1 };
        let lines = text
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty());
        for (i, line) in lines.take(keep).enumerate() {
            let text = if i == 0 {
                format!("[{pack}] {line}")
            } else {
                format!("    {}", line.trim_start())
            };
            let line = ConsoleLine {
                text: oss_sandbox::truncate(text, CONSOLE_LINE_BYTES),
                error,
            };
            for (list, add, max) in [
                (&mut self.shown, shown, CONSOLE_LINES),
                (&mut self.lines, true, CONSOLE_HISTORY),
            ] {
                if add {
                    list.push_back(line.clone());
                    if list.len() > max {
                        list.pop_front();
                    }
                }
            }
        }
        if shown {
            self.last = Some(now);
        }
    }

    /// Every line, prints included, oldest first.
    pub fn lines(&self) -> impl Iterator<Item = &ConsoleLine> {
        self.lines.iter()
    }

    /// The lines the overlay draws, oldest first.
    pub fn shown(&self) -> impl Iterator<Item = &ConsoleLine> {
        self.shown.iter()
    }

    /// Whether the overlay is up at host time `now`.
    pub fn visible(&self, now: u64) -> bool {
        self.last
            .is_some_and(|t| !self.shown.is_empty() && now.saturating_sub(t) < CONSOLE_SHOW_MS)
    }
}

/// Something the game does for a pack.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Request {
    /// A `DATA` payload, already stamped with the pack's own index.
    Send { pack_idx: u16, payload: Vec<u8> },
    /// One of the pack's sounds: the audio cache key, the volume and an
    /// optional world position, and (API 2) its pitch and its own key.
    Sound {
        pack: String,
        key: String,
        data: Vec<u8>,
        volume: f32,
        at: Option<(f32, f32)>,
        pitch: f32,
        name: Option<String>,
        /// Decode it as Ogg Vorbis ([`is_ogg`]).
        ogg: bool,
        /// Play it again and again until stopped or replaced: a zone's
        /// sound `loop` cue ([`Packs::cue`]).
        looped: bool,
    },
    /// `oss.stop_sound` (API 2): stop the pack's sound named `name`.
    StopSound { pack: String, name: String },
    /// `oss.music` (API 2): the pack's track changes.
    Music {
        pack: String,
        track: Option<Track>,
        /// Seconds a stop fades over.
        fade: f32,
    },
    /// The pack stopped or reloaded: its sounds and music stop.
    StopAudio { pack: String },
    /// A line for the chat log.
    Message { text: String, color: u32 },
    /// `oss.chat_input`: put this text in the chat line, unsent.
    ChatInput(String),
    /// `oss.configure`: a change of the pack's settings for the zone, an
    /// empty value deleting the key. Answer it with [`Packs::configured`].
    Configure {
        pack_idx: u16,
        changes: BTreeMap<String, Vec<u8>>,
    },
}

/// A pack's new music track.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Track {
    pub data: Vec<u8>,
    /// Decode it as Ogg Vorbis ([`is_ogg`]).
    pub ogg: bool,
    pub volume: f32,
    pub looped: bool,
    pub fade: f32,
    pub crossfade: f32,
}

/// The audio cache key a pack's sound plays under. `generation` counts the
/// pack's reloads, so a reloaded sound is not served from the cache.
pub(super) fn sound_key(pack_id: &str, generation: u32, path: &str) -> String {
    format!("pack:{pack_id}:{generation}:{path}")
}

/// Logs each problem with the pack's look (`[[variant]]`, `[[setting]]`)
/// once, when it starts, for its author: the pack runs on its own defaults.
fn log_look_problems(pack: &Pack) {
    for p in pack.look().problems {
        log::warn!("[{}] look: {}", pack.manifest.pack_id, p.message);
    }
}

fn sounds(files: &BTreeMap<String, Vec<u8>>) -> BTreeSet<String> {
    files.keys().filter(|p| is_sound(p)).cloned().collect()
}

/// The pack files `oss.read` may return (`assets/*.txt` and `*.json`).
fn readable(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    files
        .iter()
        .filter(|(p, _)| oss_sandbox::client::readable_asset(p))
        .map(|(p, b)| (p.clone(), b.clone()))
        .collect()
}

/// Host milliseconds without a key down after which a pack's key capture
/// ends by itself.
pub(super) const CAPTURE_IDLE_MS: u64 = 4000;

/// Whether a pack's sound is decoded as Ogg Vorbis: a `.ogg` file, and only
/// in an API 2 pack. Anything else is read as WAV, whatever its bytes are.
fn is_ogg(path: &str, api2: bool) -> bool {
    api2 && path.to_ascii_lowercase().ends_with(".ogg")
}

fn is_sound(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with(".wav") || p.ends_with(".wa2") || p.ends_with(".ogg")
}

/// Keys a pack may never bind besides the game's own bindings: every key that
/// types a character, and the keys the chat line and menus use.
pub(super) fn always_reserved() -> BTreeSet<String> {
    let mut keys: BTreeSet<String> = [
        "Enter",
        "Numpad Enter",
        "Esc",
        "Backspace",
        "Tab",
        "Space",
        "F1",
        "Shift",
        "Ctrl",
        "Alt",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for c in 'A'..='Z' {
        keys.insert(c.to_string());
    }
    for d in 0..=9 {
        keys.insert(d.to_string());
        keys.insert(format!("Numpad {d}"));
    }
    for p in [
        "`",
        "-",
        "=",
        "[",
        "]",
        "\\",
        ";",
        "'",
        ",",
        ".",
        "/",
        "Numpad +",
        "Numpad -",
        "Numpad *",
        "Numpad /",
        "NumpadDecimal",
    ] {
        keys.insert(p.to_string());
    }
    keys
}

/// The client's art an item row is drawn with (lua-client-api 0.20.0): the
/// marker it draws for an empty item slot, the count tab's sheet
/// (`icondoor`), and whether the column is turned into a row.
#[derive(Clone, Copy, Debug)]
pub(super) struct ItemArt {
    pub atlas: TextureId,
    pub marker: Region,
    pub tab: Region,
    pub row: bool,
}

thread_local! {
    // Set by the HUD's draw, before the packs' HUD hooks run and draw, on
    // the same thread.
    static ITEM_FRAME: std::cell::Cell<Option<(Column, ItemArt)>> = const { std::cell::Cell::new(None) };
}

/// This frame's item column and the art its rows are drawn with.
pub(super) fn set_item_frame(column: Column, art: ItemArt) {
    ITEM_FRAME.set(Some((column, art)));
}

/// The area of the icon cell right of the marker that a row's icon is fitted
/// into: the 26 by 24 cell less the 4 wide marker.
const ROW_ICON: (f32, f32) = (22.0, 24.0);

/// A hook run again only because its rows moved keeps their cooldowns
/// counting: the pack's own clock may be up to a tick behind, so a row that
/// is the same row as before (same place in the call order, icon and id)
/// keeps the earlier of its two deadlines, and one that has ended stays
/// ended: kept at 0 left, which draws as no cooldown, so that every later
/// move still finds it ended. `old` are the rows of the run `elapsed`
/// seconds before.
fn keep_countdowns(rows: &mut [Row], old: &[Row], elapsed: f64) {
    for (row, was) in rows.iter_mut().zip(old) {
        if row.icon != was.icon || row.id != was.id {
            continue;
        }
        if let (Some(now), Some(before)) = (row.cooldown, was.cooldown) {
            row.cooldown = Some(now.min((before - elapsed).max(0.0)));
        }
    }
}

/// How many of `rows`, placed after `before` rows, are drawn.
fn drawn_rows(column: &Column, before: usize, rows: &[Row]) -> usize {
    (0..rows.len())
        .take_while(|i| column.place(before + i).is_some())
        .count()
}

struct Running {
    name: String,
    pack_id: String,
    api: ClientApi,
    script: Script,
    files: BTreeMap<String, Vec<u8>>,
    /// How many times the pack was reloaded.
    generation: u32,
    hud: Vec<DrawOp>,
    world: Vec<DrawOp>,
    /// The API 2 options of each of `hud` and `world`, `None` for an API 1
    /// pack.
    hud_style: Vec<Option<Box<Style>>>,
    world_style: Vec<Option<Box<Style>>>,
    /// API 2's under layer: what `on_draw_under` drew, and its options.
    under: Vec<DrawOp>,
    under_style: Vec<Option<Box<Style>>>,
    /// The pack's motion and particles (API 2).
    fx: Fx,
    /// The pack has API 2's graphics.
    api2: bool,
    /// Its images' sizes, for grid fonts and sprite frames.
    image_sizes: BTreeMap<String, (u32, u32)>,
    buttons: Vec<(Rect, String)>,
    /// The `ui.item_row` calls of the last HUD hook run, and when it ran
    /// (seconds of [`Packs::started`]), for the cooldowns.
    item_rows: Vec<Row>,
    rows_at: f64,
    /// Whether each draw hook is due: set by any other call into the pack
    /// (a hook, defined or not, a timer, input, `DATA`, an arena change), by
    /// a change of the screen's size, and, in an API 2 pack, on every tick
    /// while [`Running::live`] holds; cleared by the draw. Between those the
    /// pack's last drawing is kept ("When draw hooks run"). An API 1 pack's
    /// hooks are due on every tick, as before.
    redraw: [bool; pack_fx::LAYERS],
    /// Whether each draw hook's last run read state the client may change
    /// without calling the pack (`oss.visible_players()` and the like), or
    /// failed, so it runs on every tick.
    live: [bool; pack_fx::LAYERS],
    /// Players who left the arena since each draw hook last ran: shapes
    /// that follow them are not drawn, so a later player given the same pid
    /// doesn't inherit them.
    gone: [HashSet<u16>; pack_fx::LAYERS],
    told_disabled: bool,
    /// What it cost since the last [`Packs::take_stats`], for the preview.
    tally: Tally,
    /// The pack path of the last sound it started, for the preview; kept
    /// across reloads.
    last_sound: Option<String>,
    /// The player muted it in the Packs menu: its sounds are not played.
    muted: bool,
    /// Saved data not yet written to disk, and when it was last written.
    unsaved: Option<Store>,
    written: Option<Instant>,
    /// The player's look overrides for it in this zone, which its look
    /// resolves from.
    overrides: Rc<RefCell<look::Overrides>>,
    /// Its manifest's `game_hud`: whether, and which of, its `DATA` the
    /// client reads for the game clock.
    game_hud: Option<[u32; 3]>,
    /// The game clock has dropped what this pack set since it stopped
    /// running ([`Packs::settle_clock`]).
    clock_dropped: bool,
}

mod cues;
mod widgets;

/// A pack image uploaded to the GPU, with its width and height.
type Image = (TextureId, u32, u32);

/// The running packs.
pub(super) struct Packs {
    started: Instant,
    /// Tests only: host time set by the test, in place of the real clock,
    /// so that timers fire at known times.
    #[cfg(test)]
    test_now: Option<u64>,
    /// Tests only: the sandbox limits a pack starts with, by pack id, in
    /// place of [`Limits::default`].
    #[cfg(test)]
    test_limits: std::collections::HashMap<String, Limits>,
    /// Frames rendered, for the API 2 area budget.
    frame: u64,
    list: Vec<Running>,
    images: HashMap<(String, String), Option<Image>>,
    /// Textures of a reloaded pack's old images, freed at the next render.
    stale: Vec<TextureId>,
    console: Console,
    /// Packs with no script whose manifest asks for HUD slots or panels:
    /// they are on the HUD slot board until they stop.
    hud_only: BTreeSet<String>,
    /// Packs with no script that the zone may cue ([`Packs::cue`]), by
    /// pack id, until they stop or the player leaves the arena.
    quiet: BTreeMap<String, cues::Quiet>,
    /// Cue names a pack lacked, by pack id: each is logged once, up to
    /// [`cues::MAX_UNKNOWN`] a pack.
    cue_unknown: BTreeSet<(String, String)>,
    /// Pack ids the player muted, so a pack started later is muted from its
    /// first call (`on_load` included).
    muted: BTreeSet<String>,
    /// Packs muted since the last [`Packs::tick`]: their sounds and music
    /// stop on it.
    silenced: Vec<String>,
    /// Frame time not yet given to the packs' `on_tick` (see [`TICK_SECS`]).
    tick_due: f64,
    /// Where each ship drawn on screen is, by pid: what a shape with
    /// `follow` is placed from. The tick decides which ships are in it; each
    /// frame's [`Packs::place_ships`] moves them to where that frame draws
    /// them.
    ships: HashMap<u16, (f64, f64)>,
    /// The screen's size and scale at each layer's last draw: a change makes
    /// every pack's hook for that layer due.
    screen_size: [Option<(f64, f64, f64)>; pack_fx::LAYERS],
    /// [`oss_sandbox::client::hud_refs_changes`] at the last HUD draw.
    hud_refs_seen: u64,
    /// The HUD's slot board, shared by every pack (lua-client-api, "HUD
    /// slots"): the client lays its HUD out from it.
    board: Board,
    /// The keys every running pack holds, shared by every pack
    /// (lua-client-api 0.19.0, "Actions"): no key has two holders.
    keys: actions::Board,
    /// [`Board::changes`] at the last HUD draw: slots that moved make HUD
    /// hooks due, as the screen changing does.
    board_seen: u64,
    /// The packs the zone requires in this arena: they rank ahead of the
    /// others for a slot.
    required: BTreeSet<String>,
    /// The HUD style the player picked here, by pack id (lua-client-api
    /// "HUD styles"): it starts with the HUD part of the API only, and its
    /// slot requests rank as a style's, after the zone's required packs.
    style: Option<String>,
    /// The zone's command list, as `oss.commands()` returns it.
    commands: Vec<Command>,
    /// The zone's settings for each `pack_idx` in this arena.
    settings: BTreeMap<u16, PackSettings>,
    /// The arena the player is in, if any: a pack started there is told it
    /// entered it.
    arena: Option<String>,
    /// Where the game was last drawn, for what packs may see.
    view: Option<View>,
    /// The player the client has selected (`oss.selected()`), by pid.
    selected: Option<i64>,
    /// The map's fixed walls, for the map load they were built from.
    base_walls: Option<(u64, Walls)>,
    /// Maps loaded since the game began: the game is built with its first
    /// (load 0), online as well as offline, and each arena entered after
    /// that is one more.
    map_loads: u64,
    /// Between leaving an arena and its successor's map being in: the
    /// game's world still holds the old map then, so packs get no walls.
    between_maps: bool,
    /// The map's walls as they are now, for `oss.is_wall`; `None` before
    /// the client has a map.
    walls: Option<Walls>,
    /// Where packs' saved data is kept (`<root>/<zone>/<pack_id>.dat`);
    /// `None` keeps it for this run only.
    data_root: Option<PathBuf>,
    /// The zone packs save for: its address and port, or `offline`.
    zone: String,
    /// Where packs' saved data, window places and look overrides are kept
    /// when there is no `data_root`: the browser's storage, or memory for
    /// this run only. Keys are `<zone> pack-<id>.<kind>`.
    data_store: Arc<dyn BlobStore>,
    /// Saved sizes of packs not running, read from disk once for the menu.
    sizes: HashMap<String, usize>,
    /// When the pack holding the key capture last got a key down.
    capture_key_at: u64,
    /// A press on a widget the player is still holding (API 2).
    held: Option<widgets::Held>,
    /// Lists' scrolls, by pack id and list id.
    scrolls: HashMap<(String, String), f32>,
    /// The player hid every pack's widgets.
    widgets_hidden: bool,
    /// The chat line is open.
    chat_open: bool,
    /// Which packs had a focused field before the HUD hooks ran.
    focus_before: Vec<bool>,
    /// The game clock and arena timers, read from game HUD packs' `DATA`
    /// (lua-client-api 0.24.0). Held here, not by a pack: every pack's
    /// `ClientState` gets a copy when it starts and whenever this changes.
    game_clock: GameClock,
}

/// The most bytes of a kept file of saved data read back: the largest a
/// valid store takes written out. Each entry counts at least one byte
/// toward the cap (its key) and adds at most six of framing (a byte of key
/// length, a type byte, a 4-byte text length), so a store within the cap is
/// at most seven times it, after a 64-byte header allowance. Past that a
/// file was never a store; within it, `Store::from_bytes` checks the limits.
const MAX_STORED: usize = 64 + oss_sandbox::store::MAX_STORE * 7;

/// The most bytes of a kept file of window places or look overrides read
/// back; a larger one was never written by the client.
pub(super) const MAX_KEPT: usize = 64 * 1024;

/// How often a pack's saved data is written while it keeps changing.
const SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Tiles whose state changes during play (doors, bricks): whether each
/// stops a ship now.
pub type TileStates = BTreeMap<(u16, u16), bool>;

/// API 2's game state, as the client shows it ("Game state (API 2)"):
/// the stat box's players, and the flags, balls and scores drawn. The host
/// fills it from what it draws, after its own hiding.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub players: Vec<oss_sandbox::client::Listed>,
    pub flags: Vec<oss_sandbox::client::FlagSeen>,
    pub balls: Vec<oss_sandbox::client::BallSeen>,
    pub scores: oss_sandbox::client::Scores,
}

/// Where the game was last drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The world pixel at the centre of the screen.
    pub cam: (f32, f32),
    /// The screen's size in world pixels.
    pub world: (f32, f32),
    /// The HUD's size in HUD units.
    pub hud: (f32, f32),
    /// HUD units per world pixel.
    pub zoom: f32,
}

impl Default for Packs {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            #[cfg(test)]
            test_now: None,
            #[cfg(test)]
            test_limits: std::collections::HashMap::new(),
            frame: 0,
            list: Vec::new(),
            images: HashMap::new(),
            stale: Vec::new(),
            console: Console::default(),
            hud_only: BTreeSet::new(),
            quiet: BTreeMap::new(),
            cue_unknown: BTreeSet::new(),
            muted: BTreeSet::new(),
            silenced: Vec::new(),
            tick_due: 0.0,
            ships: HashMap::new(),
            screen_size: [None; pack_fx::LAYERS],
            hud_refs_seen: 0,
            board: Board::default(),
            keys: actions::Board::default(),
            board_seen: 0,
            required: BTreeSet::new(),
            style: None,
            commands: Vec::new(),
            settings: BTreeMap::new(),
            arena: None,
            view: None,
            selected: None,
            base_walls: None,
            map_loads: 0,
            between_maps: false,
            walls: None,
            data_root: None,
            zone: "offline".to_string(),
            data_store: Arc::new(MemoryStore::new()),
            sizes: HashMap::new(),
            capture_key_at: 0,
            held: None,
            scrolls: HashMap::new(),
            widgets_hidden: false,
            chat_open: false,
            focus_before: Vec::new(),
            game_clock: GameClock::default(),
        }
    }
}

impl Packs {
    /// Host time in milliseconds since the packs started.
    /// The sandbox limits `pack_id` starts with.
    fn limits(&self, pack_id: &str) -> Limits {
        #[cfg(test)]
        if let Some(l) = self.test_limits.get(pack_id) {
            return l.clone();
        }
        let _ = pack_id;
        Limits::default()
    }

    fn now(&self) -> u64 {
        #[cfg(test)]
        if let Some(now) = self.test_now {
            return now;
        }
        self.started.elapsed().as_millis() as u64
    }

    /// Whether any pack is running.
    pub fn any(&self) -> bool {
        self.list.iter().any(|p| p.script.is_running())
    }

    /// Starts a pack's script, if it has one. A pack whose script fails to
    /// load is reported and stays off; the game goes on.
    #[cfg(test)]
    pub fn start(
        &mut self,
        pack: &Pack,
        pack_idx: u16,
        reserved_keys: BTreeSet<String>,
    ) -> Vec<Request> {
        self.start_as(pack, pack_idx, reserved_keys, true)
    }

    /// Starts one of the player's personal packs (pack-format "Personal
    /// packs"). It runs on the control index, `0xFFFF`, which is never a
    /// pack's: the zone lists no pack there and sends no `DATA` on it, so
    /// `on_ext` never reaches it, and `oss.send` returns false.
    pub fn start_personal(
        &mut self,
        pack: &Pack,
        reserved_keys: BTreeSet<String>,
        letter_key: bool,
    ) -> Vec<Request> {
        self.start_as(pack, oss_proto::ext::CONTROL, reserved_keys, letter_key)
    }

    /// [`Packs::start`], saying whether the pack may hold a letter as its
    /// menu key: not a pack the zone requires, nor one whose letter key the
    /// player turned off.
    pub fn start_as(
        &mut self,
        pack: &Pack,
        pack_idx: u16,
        reserved_keys: BTreeSet<String>,
        letter_key: bool,
    ) -> Vec<Request> {
        self.settle_clock();
        let name = pack.manifest.name.clone();
        self.hud_problems(pack);
        let Some(entry) = &pack.entry else {
            // A pack of art and a manifest still makes its HUD requests,
            // and plays the zone's cues.
            let id = &pack.manifest.pack_id;
            // started again (a reconnect, a new version): what the old one
            // plays stops, and its decoded sounds are let go
            let mut out = Vec::new();
            if self
                .quiet
                .insert(id.clone(), cues::Quiet::new(pack_idx, &pack.files))
                .is_some()
            {
                out.push(Request::StopAudio { pack: id.clone() });
            }
            if pack.manifest.hud.is_empty() {
                if self.hud_only.remove(id) {
                    self.board.leave(id);
                }
            } else {
                self.board.join(id, pack_idx, self.rank(id));
                self.board.apply(id, &pack.manifest.hud.requests());
                self.hud_only.insert(id.clone());
            }
            return out;
        };
        let Some(source) = pack.files.get(entry) else {
            return vec![Request::Message {
                text: format!("Pack {name}: its script {entry} is missing."),
                color: color::RED,
            }];
        };
        // A pack started again (reconnect, or the same one twice) replaces the old.
        // What the old one saved is written first, so the new one reads it.
        if let Some(i) = self
            .list
            .iter()
            .position(|p| p.pack_id == pack.manifest.pack_id)
        {
            let mut old = self.list.remove(i);
            self.write_saved(&mut old, true);
        }
        let image_sizes = oss_session::pack::image_sizes(&pack.files);
        log_look_problems(pack);
        let overrides = Rc::new(RefCell::new(self.read_overrides(&pack.manifest.pack_id)));
        let api = ClientApi::new(ClientState {
            look: look::source(pack, Some(overrides.clone())),
            pack_paths: pack.files.keys().cloned().collect(),
            pack_idx,
            api_version: pack.manifest.api_version,
            images: image_sizes.clone(),
            sounds: sounds(&pack.files),
            reserved_keys,
            commands: self.commands.clone(),
            settings: self.settings.get(&pack_idx).cloned(),
            arena_name: self.arena.clone(),
            walls: self.walls.clone(),
            store: self.read_store(&pack.manifest.pack_id),
            hud_style: self.style.as_deref() == Some(pack.manifest.pack_id.as_str()),
            selected: self.selected,
            files: readable(&pack.files),
            menu_keys_taken: self
                .list
                .iter()
                .filter(|p| p.pack_id != pack.manifest.pack_id)
                .flat_map(|p| p.api.menu_keys())
                .collect(),
            no_letter_menu_key: !letter_key,
            windows: self.read_places(&pack.manifest.pack_id),
            bindings: self.read_bindings(&pack.manifest.pack_id),
            game_clock: self.game_clock.clone(),
            ..Default::default()
        });
        // The manifest's requests are made as it joins, before its script.
        self.hud_only.remove(&pack.manifest.pack_id);
        let was_quiet = self.quiet.remove(&pack.manifest.pack_id).is_some();
        api.set_hud_requests(pack.manifest.hud.requests());
        api.join_hud(
            &self.board,
            &pack.manifest.pack_id,
            pack_idx,
            self.rank(&pack.manifest.pack_id),
        );
        api.join_keys(&self.keys, &pack.manifest.pack_id);
        let now = self.now();
        let (script, outcome) = Script::load(
            api.clone(),
            source,
            pack.files.clone(),
            self.limits(&pack.manifest.pack_id),
            now,
        );
        let mut running = Running {
            name: name.clone(),
            pack_id: pack.manifest.pack_id.clone(),
            api,
            script,
            files: pack.files.clone(),
            generation: 0,
            hud: Vec::new(),
            world: Vec::new(),
            hud_style: Vec::new(),
            world_style: Vec::new(),
            under: Vec::new(),
            under_style: Vec::new(),
            fx: Fx::default(),
            api2: pack.manifest.api_version >= graphics::API_GRAPHICS,
            image_sizes,
            buttons: Vec::new(),
            item_rows: Vec::new(),
            rows_at: 0.0,
            redraw: [true; pack_fx::LAYERS],
            live: [false; pack_fx::LAYERS],
            gone: Default::default(),
            told_disabled: false,
            tally: Tally::default(),
            last_sound: None,
            muted: self.muted.contains(&pack.manifest.pack_id),
            unsaved: None,
            written: None,
            overrides,
            game_hud: pack.manifest.game_hud,
            clock_dropped: false,
        };
        let mut out = Vec::new();
        // It ran with no script before: what it played from its cues stops.
        if was_quiet {
            out.push(Request::StopAudio {
                pack: pack.manifest.pack_id.clone(),
            });
        }
        // The chat gets one "Packs loaded" line for every pack (#405), so
        // this goes to the log.
        if running.script.is_running() {
            log::info!("pack {name}: script running");
        }
        running.take(&outcome, now, &mut out, &mut self.console);
        self.list.push(running);
        out
    }

    /// Whether a pack with this id was started (running or not).
    pub fn has(&self, pack_id: &str) -> bool {
        self.list.iter().any(|p| p.pack_id == pack_id) || self.quiet.contains_key(pack_id)
    }

    /// Whether this pack's entry here runs on `pack_idx`: a `--pack` pack
    /// on its own index, say, not a personal pack with its id on the control
    /// index.
    pub fn has_on(&self, pack_id: &str, pack_idx: u16) -> bool {
        self.list
            .iter()
            .any(|p| p.pack_id == pack_id && p.api.pack_idx() == pack_idx)
            || self.quiet_on(pack_id) == Some(pack_idx)
    }

    /// The index a pack with no script runs on, if it is one started here.
    pub fn quiet_on(&self, pack_id: &str) -> Option<u16> {
        self.quiet.get(pack_id).map(|q| q.pack_idx)
    }

    /// How many times this pack's entry here took a new version of its
    /// files, if it is one started here with a script: a reload whose new
    /// script failed leaves it as it was.
    pub fn generation(&self, pack_id: &str) -> Option<u32> {
        self.list
            .iter()
            .find(|p| p.pack_id == pack_id)
            .map(|p| p.generation)
    }

    /// Whether this pack's script is running.
    pub fn any_running(&self, pack_id: &str) -> bool {
        self.list
            .iter()
            .any(|p| p.pack_id == pack_id && p.script.is_running())
    }

    /// Whether the pack's script runs on `pack_idx`: a zone pack on its
    /// own, a personal pack on the control index.
    #[cfg(all(test, feature = "scripts"))]
    pub fn is_running_on(&self, pack_id: &str, pack_idx: u16) -> bool {
        self.list
            .iter()
            .any(|p| p.pack_id == pack_id && p.script.is_running() && p.api.pack_idx() == pack_idx)
    }

    /// Whether the pack's script is running.
    pub fn is_running(&self, pack_id: &str) -> bool {
        self.list
            .iter()
            .any(|p| p.pack_id == pack_id && p.script.is_running())
    }

    /// Stops one pack (the player turned it off in the Packs menu). Its
    /// `on_unload` runs; what it sends then still goes out.
    pub fn stop(&mut self, pack_id: &str) -> Vec<Request> {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        if self.hud_only.remove(pack_id) {
            self.board.leave(pack_id);
        }
        if self.quiet.remove(pack_id).is_some() {
            out.push(Request::StopAudio {
                pack: pack_id.to_string(),
            });
        }
        if let Some(i) = self.list.iter().position(|p| p.pack_id == pack_id) {
            let mut p = self.list.remove(i);
            // A pack turned off stops: what it set last goes from the game
            // clock (a reload is not a stop).
            self.game_clock.pack_stopped(&p.pack_id);
            self.share_game_clock();
            // Said by the menu instead: this stop is the player's.
            p.told_disabled = true;
            let o = p.script.unload(now);
            p.take(&o, now, &mut out, &mut self.console);
            self.board.leave(&p.pack_id);
            self.keys.leave(&p.pack_id);
            out.push(Request::StopAudio {
                pack: p.pack_id.clone(),
            });
            self.write_saved(&mut p, true);
        }
        out
    }

    /// Where packs keep saved data from now on (`None`: this run only).
    pub fn set_data_root(&mut self, root: Option<PathBuf>) {
        self.flush_saved();
        self.sizes.clear();
        self.data_root = root;
    }

    /// Where packs' data is kept when there is no data root: the browser's
    /// storage (`web::storage`), in place of memory for this run only. Data
    /// saved so far is written first.
    #[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
    pub fn set_data_store(&mut self, store: Arc<dyn BlobStore>) {
        self.flush_saved();
        self.sizes.clear();
        self.data_store = store;
    }

    /// The zone packs save for now: its address and port, or `offline`.
    #[cfg(all(test, feature = "scripts"))]
    pub fn zone(&self) -> &str {
        &self.zone
    }

    /// The zone packs save for from now on: its address and port, or
    /// `None` offline. Data saved for the old one is written first.
    pub fn set_zone(&mut self, zone: Option<&str>) {
        let zone = zone.unwrap_or("offline");
        if zone != self.zone {
            self.flush_saved();
            self.sizes.clear();
            self.zone = zone.to_string();
        }
    }

    /// Where a pack's file of `kind` (`dat` saved data, `windows` window
    /// places, `look` look overrides, `keys` action bindings) for the
    /// current zone is kept: a
    /// store and a key in it. On the desktop, `<data_root>/<zone>/pack-<id>.<kind>`;
    /// otherwise `<zone> pack-<id>.<kind>` in [`Packs::data_store`].
    fn data_blob(&self, pack_id: &str, kind: &str) -> Option<(Arc<dyn BlobStore>, String)> {
        // A pack id is `a`-`z`, digits, `.`, `_` and `-` (pack format page);
        // anything else never reaches the disk.
        let ok = !pack_id.is_empty()
            && !pack_id.starts_with('.')
            && pack_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
        if !ok {
            return None;
        }
        let zone = match oss_session::map::safe_server(&self.zone) {
            z if z.is_empty() || z.chars().all(|c| c == '.') => "_".to_string(),
            z => z,
        };
        // `pack-` keeps names like `con` clear of Windows' device names.
        let name = format!("pack-{pack_id}.{kind}");
        Some(match &self.data_root {
            Some(root) => (Arc::new(FolderStore::new(root.join(zone))), name),
            None => (self.data_store.clone(), format!("{zone} {name}")),
        })
    }

    /// A pack's file of `kind` for the current zone, if it is kept and no
    /// larger than `max` bytes; a larger one is ignored with a log line.
    pub(super) fn read_blob(&self, pack_id: &str, kind: &str, max: usize) -> Option<Vec<u8>> {
        let (store, key) = self.data_blob(pack_id, kind)?;
        let data = store.read(&key)?;
        if data.len() > max {
            log::warn!("pack {pack_id}: its stored {key} is over {max} bytes; ignored");
            return None;
        }
        Some(data)
    }

    /// Keeps a pack's file of `kind` for the current zone, or removes it
    /// (`None`). A failure is logged.
    pub(super) fn write_blob(&self, pack_id: &str, kind: &str, data: Option<&[u8]>) {
        let Some((store, key)) = self.data_blob(pack_id, kind) else {
            return;
        };
        let done = match data {
            Some(d) => store.write(&key, d),
            None => store.remove(&key),
        };
        if let Err(e) = done {
            log::warn!("pack {pack_id}: keeping its {key}: {e}");
        }
    }

    /// A pack's saved data for the current zone: the running pack's, else
    /// what was last written.
    fn read_store(&self, pack_id: &str) -> Store {
        if let Some(p) = self.list.iter().find(|p| p.pack_id == pack_id) {
            return p.api.store();
        }
        // Past the cap with room for its framing is never a store: ignored
        // here, the rest by `Store::from_bytes`.
        match self.read_blob(pack_id, "dat", MAX_STORED) {
            Some(data) => Store::from_bytes(&data).unwrap_or_else(|| {
                log::warn!("pack {pack_id}: not saved pack data; ignored");
                Store::default()
            }),
            None => Store::default(),
        }
    }

    /// How many bytes of saved data a pack has for the current zone, as
    /// the cap counts them.
    pub fn saved_size(&mut self, pack_id: &str) -> usize {
        if let Some(p) = self.list.iter().find(|p| p.pack_id == pack_id) {
            return p.api.store_size();
        }
        if let Some(&n) = self.sizes.get(pack_id) {
            return n;
        }
        let n = self.read_store(pack_id).size();
        self.sizes.insert(pack_id.to_string(), n);
        n
    }

    /// Clears a pack's saved data for the current zone (the Packs menu).
    pub fn clear_saved(&mut self, pack_id: &str) {
        self.sizes.remove(pack_id);
        if let Some(p) = self.list.iter_mut().find(|p| p.pack_id == pack_id) {
            p.api.update(|s| s.store = Store::default());
            p.unsaved = None;
        }
        self.write_blob(pack_id, "dat", None);
    }

    /// The player's look overrides of a pack for the current zone.
    pub fn look_overrides(&self, pack_id: &str) -> look::Overrides {
        if let Some(p) = self.list.iter().find(|p| p.pack_id == pack_id) {
            return p.overrides.borrow().clone();
        }
        self.read_overrides(pack_id)
    }

    /// What a pack's Look page shows: its player settings (`player = true`),
    /// each with the value in effect in this arena (the player's override,
    /// else the zone's `look.<key>`, else the default) and whether that is
    /// the player's own.
    pub fn look_items(&self, pack: &Pack, pack_idx: u16) -> Vec<look_page::Item> {
        let loaded = pack.look();
        let o = self.look_overrides(&pack.manifest.pack_id);
        let entries = self.settings.get(&pack_idx).map(|s| &s.entries);
        look_page::player_settings(&loaded)
            .into_iter()
            .map(|s| {
                let own = o.0.get(&s.key);
                look_page::Item {
                    value: look::resolve(s, &loaded.variants, entries, own),
                    mine: own
                        .and_then(|v| look::check_value(s, &loaded.variants, v))
                        .is_some(),
                    setting: s.clone(),
                }
            })
            .collect()
    }

    fn read_overrides(&self, pack_id: &str) -> look::Overrides {
        let Some(data) = self.read_blob(pack_id, "look", MAX_KEPT) else {
            return look::Overrides::default();
        };
        std::str::from_utf8(&data)
            .ok()
            .and_then(look::Overrides::from_text)
            .unwrap_or_else(|| {
                log::warn!("pack {pack_id}: not look overrides; ignored");
                look::Overrides::default()
            })
    }

    fn write_overrides(&mut self, pack_id: &str, o: &look::Overrides) {
        let text = (!o.0.is_empty()).then(|| o.to_text());
        self.write_blob(pack_id, "look", text.as_deref().map(str::as_bytes));
    }

    /// Changes the player's look overrides of a pack for the current zone
    /// with `change`, keeps them, and tells the pack if what `oss.look()`
    /// returns changed (`on_look`). The pack's Look page calls it.
    fn change_overrides(
        &mut self,
        pack_id: &str,
        change: impl FnOnce(&mut look::Overrides),
    ) -> Vec<Request> {
        let mut out = Vec::new();
        let now = self.now();
        let o = match self.list.iter_mut().find(|p| p.pack_id == pack_id) {
            Some(p) => {
                let overrides = p.overrides.clone();
                let o = p
                    .script
                    .change_look(|| change(&mut overrides.borrow_mut()), now);
                p.take(&o, now, &mut out, &mut self.console);
                overrides.borrow().clone()
            }
            None => {
                let mut o = self.read_overrides(pack_id);
                change(&mut o);
                o
            }
        };
        self.write_overrides(pack_id, &o);
        out
    }

    /// Sets or clears (`None`) the player's override of a pack's look
    /// setting `key`, in `load_look`'s form of a default.
    pub fn set_look_override(
        &mut self,
        pack_id: &str,
        key: &str,
        value: Option<look::Toml>,
    ) -> Vec<Request> {
        self.settle_clock();
        self.change_overrides(pack_id, |o| match value {
            Some(v) => {
                o.0.insert(key.to_string(), v);
            }
            None => {
                o.0.remove(key);
            }
        })
    }

    /// Clears every look override of a pack ("Reset to the zone's look").
    pub fn reset_look(&mut self, pack_id: &str) -> Vec<Request> {
        self.settle_clock();
        self.change_overrides(pack_id, |o| o.0.clear())
    }

    /// Writes every pack's changed saved data now.
    pub fn flush_saved(&mut self) {
        let mut list = std::mem::take(&mut self.list);
        for p in &mut list {
            self.write_saved(p, true);
        }
        self.list = list;
    }

    /// Writes a pack's saved data if `oss.save` changed it, at most every
    /// [`SAVE_EVERY`] unless `now`.
    fn write_saved(&mut self, p: &mut Running, now: bool) {
        // The player's action bindings change seldom: kept at once.
        if let Some(b) = p.api.take_bindings() {
            let text = b.to_text();
            self.write_blob(
                &p.pack_id,
                "keys",
                (!text.is_empty()).then_some(text.as_bytes()),
            );
        }
        if let Some(store) = p.api.take_saved() {
            p.unsaved = Some(store);
        }
        if !now && p.written.is_some_and(|t| t.elapsed() < SAVE_EVERY) {
            return;
        }
        let Some(store) = p.unsaved.take() else {
            return;
        };
        p.written = Some(Instant::now());
        self.sizes.remove(&p.pack_id);
        let bytes = (!store.is_empty()).then(|| store.to_bytes());
        self.write_blob(&p.pack_id, "dat", bytes.as_deref());
    }

    /// The player's saved action bindings for a pack in the current zone.
    fn read_bindings(&self, pack_id: &str) -> Bindings {
        self.read_blob(pack_id, "keys", MAX_KEPT)
            .and_then(|d| String::from_utf8(d).ok())
            .map(|t| Bindings::from_text(&t))
            .unwrap_or_default()
    }

    /// Plays or silences one pack's sounds, now and after it is started
    /// again. Muting stops what it is playing, its music too, on the next
    /// [`Packs::tick`].
    pub fn set_muted(&mut self, pack_id: &str, muted: bool) {
        if muted {
            self.muted.insert(pack_id.to_string());
            if self.list.iter().any(|p| p.pack_id == pack_id) || self.quiet.contains_key(pack_id) {
                self.silenced.push(pack_id.to_string());
            }
        } else {
            self.muted.remove(pack_id);
            // Unmuted before the stop went out: nothing stops.
            self.silenced.retain(|p| p != pack_id);
        }
        for p in self.list.iter_mut().filter(|p| p.pack_id == pack_id) {
            p.muted = muted;
        }
    }

    /// The stops of packs muted since the last call: what they play stops.
    /// [`Packs::tick`] sends them too; this is for when no script runs and
    /// the tick is skipped, as a muted pack with no script still plays the
    /// zone's cues.
    pub fn take_silenced(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.silenced)
            .into_iter()
            .map(|pack| Request::StopAudio { pack })
            .collect()
    }

    /// Started packs whose scripts have stopped by themselves, with why.
    pub fn stopped(&self) -> impl Iterator<Item = (&str, String)> {
        self.list
            .iter()
            .filter(|p| !p.script.is_running() && p.told_disabled)
            .map(|p| (p.pack_id.as_str(), p.why_stopped()))
    }

    /// Reloads a started pack with a new version of its files, without
    /// reconnecting. If the new script fails to load, the old version keeps
    /// running with its old files and the error goes to the console. A pack
    /// that was stopped (it failed to load, or overran) starts again.
    pub fn reload(&mut self, pack: &Pack) -> Vec<Request> {
        self.settle_clock();
        self.reload_with(pack, false)
    }

    /// [`Packs::reload`], but a reload that succeeds tells the console
    /// nothing (the browser preview's `reload_pack_quiet`: the console would
    /// cover the HUD being checked). A failed one still says why.
    pub fn reload_quiet(&mut self, pack: &Pack) -> Vec<Request> {
        self.settle_clock();
        self.reload_with(pack, true)
    }

    fn reload_with(&mut self, pack: &Pack, quiet: bool) -> Vec<Request> {
        let now = self.now();
        let mut out = Vec::new();
        if self.has(&pack.manifest.pack_id) {
            self.hud_problems(pack);
        }
        let rank = self.rank(&pack.manifest.pack_id);
        let Some(p) = self
            .list
            .iter_mut()
            .find(|p| p.pack_id == pack.manifest.pack_id)
        else {
            return out;
        };
        let Some(source) = pack.entry.as_ref().and_then(|e| pack.files.get(e)) else {
            self.console.push(
                &p.name,
                "reload failed: the new version has no script; the previous version keeps running",
                true,
                now,
            );
            return out;
        };
        // A pack that stopped left the HUD slot board: it starts again in
        // its place, at its rank, before its new `on_load` asks for slots.
        if !p.script.is_running() {
            p.api
                .join_hud(&self.board, &p.pack_id, p.api.pack_idx(), rank);
            p.api.join_keys(&self.keys, &p.pack_id);
        }
        p.api.set_hud_requests(pack.manifest.hud.requests());
        match p.script.try_reload(source, Some(pack.files.clone()), now) {
            Ok(o) => {
                self.board.settle();
                p.name.clone_from(&pack.manifest.name);
                p.files.clone_from(&pack.files);
                p.generation += 1;
                p.told_disabled = false;
                out.push(Request::StopAudio {
                    pack: p.pack_id.clone(),
                });
                p.hud.clear();
                p.world.clear();
                p.under.clear();
                p.hud_style.clear();
                p.world_style.clear();
                p.under_style.clear();
                p.fx.clear();
                p.buttons.clear();
                p.api2 = pack.manifest.api_version >= graphics::API_GRAPHICS;
                p.game_hud = pack.manifest.game_hud;
                p.clock_dropped = false;
                p.image_sizes = oss_session::pack::image_sizes(&pack.files);
                log_look_problems(pack);
                let sizes = p.image_sizes.clone();
                let look = look::source(pack, Some(p.overrides.clone()));
                p.api.update(|s| {
                    s.look = look;
                    s.pack_paths = pack.files.keys().cloned().collect();
                    s.sounds = sounds(&pack.files);
                    s.files = readable(&pack.files);
                    s.api_version = pack.manifest.api_version;
                    s.images = sizes;
                });
                let id = p.pack_id.clone();
                let stale = &mut self.stale;
                self.images.retain(|(pack_id, _), tex| {
                    if *pack_id != id {
                        return true;
                    }
                    if let Some((t, _, _)) = tex {
                        stale.push(*t);
                    }
                    false
                });
                log::info!("[{id}] reloaded version {}", pack.manifest.version);
                if !quiet {
                    self.console.push(
                        &p.name,
                        &format!("reloaded version {}", pack.manifest.version),
                        false,
                        now,
                    );
                }
                p.take(&o, now, &mut out, &mut self.console);
            }
            Err(o) => {
                log::warn!(
                    "[{}] reload failed; the previous version keeps running",
                    p.pack_id
                );
                self.console.push(
                    &p.name,
                    "reload failed; the previous version keeps running",
                    true,
                    now,
                );
                p.take(&o, now, &mut out, &mut self.console);
            }
        }
        out
    }

    /// Every line packs printed or raised, prints included, oldest first:
    /// the Packs menu's Console page.
    pub fn console_lines(&self) -> Vec<ConsoleLine> {
        self.console.lines().cloned().collect()
    }

    /// Draws what scripts print at the top of the screen too, as errors are
    /// (`--pack-watch`: the pack's author is at work).
    pub fn show_prints(&mut self, on: bool) {
        self.console.show_prints = on;
    }

    /// The manifest's `[[hud_slot]]` and `[[hud_panel]]` entries that were
    /// skipped, for the log and the console, where the pack's author looks:
    /// the pack runs without them.
    fn hud_problems(&mut self, pack: &Pack) {
        let now = self.now();
        let id = &pack.manifest.pack_id;
        for p in &pack.manifest.hud.problems {
            log::warn!("[{id}] {}", p.message);
            self.console.print(id, &p.message, now);
        }
    }

    /// An error about a pack that is not a script's own (its files could not
    /// be read, say), for the log and the console.
    pub fn console_error(&mut self, pack: &str, text: &str) {
        let now = self.now();
        log::warn!("[{pack}] {text}");
        self.console.push(pack, text, true, now);
    }

    /// Draws the console overlay while it is up.
    pub fn render_console(&self, ui: &Canvas, r: &mut Renderer) {
        if !self.console.visible(self.now()) {
            return;
        }
        let lines: Vec<&ConsoleLine> = self.console.shown().collect();
        let w = (ui.view_w * 0.7).clamp(240.0, 960.0).min(ui.view_w - 16.0);
        let x = ((ui.view_w - w) / 2.0).floor();
        let y = 24.0;
        let cols = ((w - 8.0) / 8.0).max(1.0) as usize;
        ui.panel(r, x, y, w, lines.len() as f32 * 12.0 + 8.0);
        for (i, line) in lines.iter().enumerate() {
            let text: String = line.text.chars().take(cols).collect();
            let c = if line.error { color::RED } else { color::WHITE };
            ui.text(r, x + 4.0, y + 4.0 + i as f32 * 12.0, c, &text);
        }
    }

    /// Whether the console overlay is up now (for tests).
    #[cfg(all(test, feature = "scripts"))]
    pub(crate) fn is_console_visible(&self) -> bool {
        self.console.visible(self.now())
    }

    /// The console's lines (for tests).
    #[cfg(all(test, feature = "scripts"))]
    pub(crate) fn console_text(&self) -> Vec<String> {
        self.console.lines().map(|l| l.text.clone()).collect()
    }

    /// Updates what the packs see, calls `on_tick` and fires due timers,
    /// once [`TICK_SECS`] of frame time has built up since the last time.
    pub fn tick(
        &mut self,
        dt: f64,
        me: Option<Player>,
        visible: &[Player],
        shown: Shown,
        arena: Option<&str>,
        reserved: &BTreeSet<String>,
    ) -> Vec<Request> {
        self.settle_clock();
        let mut out: Vec<Request> = std::mem::take(&mut self.silenced)
            .into_iter()
            .map(|pack| Request::StopAudio { pack })
            .collect();
        self.tick_due += dt;
        if self.tick_due < TICK_SECS {
            return out;
        }
        let dt = std::mem::take(&mut self.tick_due);
        let now = self.now();
        self.ships = visible
            .iter()
            .filter(|p| p.on_screen != Some(false))
            .filter_map(|p| Some((u16::try_from(p.pid?).ok()?, (p.x?, p.y?))))
            .collect();
        for p in &mut self.list {
            if !p.script.is_running() {
                continue;
            }
            p.api.update(|s| {
                s.me.clone_from(&me);
                s.visible_players = visible.to_vec();
                s.players.clone_from(&shown.players);
                s.flags.clone_from(&shown.flags);
                s.balls.clone_from(&shown.balls);
                s.scores.clone_from(&shown.scores);
                s.arena_name = arena.map(String::from);
                s.reserved_keys.clone_from(reserved);
                s.walls.clone_from(&self.walls);
            });
            // A key the player gave a game control is the game's now: an
            // action on it becomes unbound (lua-client-api 0.19.0).
            let lost: Vec<String> = p
                .api
                .actions()
                .iter()
                .filter_map(|(_, a)| a.key.clone())
                .filter(|k| reserved.contains(k))
                .collect();
            for key in lost {
                let o = p.script.key_taken(&key, now);
                p.take(&o, now, &mut out, &mut self.console);
            }
            // A tick of a pack without `on_tick`, with no timer due, calls
            // nothing: its draw hooks are due only if they read what the
            // tick changed.
            // An API 1 pack's draw hooks run on every tick, as before.
            let ticks = !p.api2 || p.script.has_function("on_tick");
            let due = p.redraw;
            let o = p.script.tick(dt, now);
            p.take(&o, now, &mut out, &mut self.console);
            if !ticks {
                p.redraw = due;
            }
            for (slot, live) in p.live.iter().enumerate() {
                p.redraw[slot] |= *live;
            }
            if p.api.has_capture() && now.saturating_sub(self.capture_key_at) >= CAPTURE_IDLE_MS {
                let o = p.script.release_keys(Release::Idle, now);
                p.take(&o, now, &mut out, &mut self.console);
            }
            let timers = !p.api2 || p.script.timer_due(now);
            let due = p.redraw;
            let o = p.script.advance_to(now);
            p.take(&o, now, &mut out, &mut self.console);
            if !timers {
                p.redraw = due;
            }
        }
        self.hud_slot_events(now, &mut out);
        self.settle_clock();
        let mut list = std::mem::take(&mut self.list);
        for p in &mut list {
            self.write_saved(p, false);
        }
        self.list = list;
        out
    }

    /// The HUD's slot board.
    pub fn hud_board(&self) -> &Board {
        &self.board
    }

    /// Where a pack ranks for a slot: the player's HUD style ranks as a
    /// style even if the zone lists it as required (pack-format, "HUD
    /// styles": a style is always optional); otherwise ahead of the others
    /// if the zone requires it here.
    fn rank(&self, pack_id: &str) -> Rank {
        if self.style.as_deref() == Some(pack_id) {
            Rank::Style
        } else if self.required.contains(pack_id) {
            Rank::Required
        } else {
            Rank::Pack
        }
    }

    /// The HUD style the player picked here, if any. Set before the style
    /// starts: it decides the API the style gets and where it ranks.
    pub fn set_style(&mut self, style: Option<String>) {
        self.style = style;
    }

    /// Whether `pack_id` runs as the player's HUD style.
    #[cfg(all(test, feature = "scripts"))]
    pub fn runs_as_style(&self, pack_id: &str) -> bool {
        self.style.as_deref() == Some(pack_id) && self.is_running(pack_id)
    }

    /// The packs the zone requires in this arena. A pack whose rank
    /// changes keeps its requests, which are weighed again.
    pub fn set_required(&mut self, required: BTreeSet<String>) {
        if self.required == required {
            return;
        }
        self.required = required;
        for p in &self.list {
            self.board.set_rank(&p.pack_id, self.rank(&p.pack_id));
        }
        for id in &self.hud_only {
            self.board.set_rank(id, self.rank(id));
        }
    }

    /// Calls `on_hud_slot` on each pack whose request got or lost its slot
    /// since the last time. A pack that stopped running gives its slots
    /// and panels back first. What the calls change in turn is told on
    /// the next tick.
    fn hud_slot_events(&mut self, now: u64, out: &mut Vec<Request>) {
        for p in &self.list {
            if !p.script.is_running() {
                self.board.leave(&p.pack_id);
                self.keys.leave(&p.pack_id);
            }
        }
        for e in self.board.take_events() {
            let Some(p) = self
                .list
                .iter_mut()
                .find(|p| p.pack_id == e.pack && p.script.is_running())
            else {
                continue;
            };
            let why = match (e.got, e.why) {
                (true, _) => None,
                (false, why) => Some(why.map_or("", |w| w.name())),
            };
            let o = p.script.hud_slot(e.slot.name(), why, now);
            p.take(&o, now, out, &mut self.console);
        }
    }

    /// A key went down or up. Delivered to every pack that bound it (as a
    /// key, or as a menu key that is not a letter); returns whether any did.
    pub fn key(&mut self, name: &str, down: bool) -> (bool, Vec<Request>) {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        let mut taken = false;
        let held = self.capture_held();
        for i in 0..self.list.len() {
            // Each pack learns whether another holds the capture just before
            // its key: one earlier in this loop may have taken it.
            self.mark_capture_elsewhere();
            let p = &mut self.list[i];
            let menu = !oss_sandbox::client::is_letter_key(name)
                && p.api.menu_keys().iter().any(|k| k == name);
            if p.script.is_running() && (p.api.is_bound(name) || menu) {
                taken = true;
                // The client delivers only a key's first press, never its
                // repeats, so each one is fresh.
                if down {
                    p.api.key_released(name);
                }
                let o = p.script.ui_event(
                    &UiEvent::Key {
                        key: name.to_string(),
                        down,
                    },
                    now,
                );
                p.take(&o, now, &mut out, &mut self.console);
            }
        }
        // Only captured keys keep a capture alive; a key that started one
        // starts its idle time.
        if !held && self.capture_held() {
            self.capture_key_at = now;
        }
        (taken, out)
    }

    /// The player pressed `name` (lua-client-api 0.19.0): the pack whose
    /// action is bound to it is told, as the player's own input, unless the
    /// chat line is open or a field has focus. Returns whether an action
    /// holds the key: no other holder gets it then.
    pub fn press(&mut self, name: &str) -> (bool, Vec<Request>) {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        let Some((pack, _)) = self.keys.action_on(name) else {
            return (false, out);
        };
        let held = self.capture_held();
        self.mark_capture_elsewhere();
        // The chat line and the fields as they are now, not at the last
        // HUD draw.
        let (chat_open, focus_elsewhere) = (
            self.chat_open,
            self.list
                .iter()
                .any(|p| p.pack_id != pack && p.api.focused().is_some()),
        );
        let Some(p) = self
            .list
            .iter_mut()
            .find(|p| p.pack_id == pack && p.script.is_running())
        else {
            return (false, out);
        };
        p.api.update(|s| {
            s.chat_open = chat_open;
            s.focus_elsewhere = focus_elsewhere;
        });
        let o = p.script.press(name, now);
        p.take(&o, now, &mut out, &mut self.console);
        // A capture the press started starts its idle time.
        if !held && self.capture_held() {
            self.capture_key_at = now;
        }
        (true, out)
    }

    /// Every running pack's declared actions, in load order, with the
    /// pack's id and name: what the client's key map lists.
    #[cfg_attr(
        not(all(test, feature = "scripts")),
        expect(dead_code, reason = "the Esc menu's key map (#437) lists them")
    )]
    pub fn actions(&self) -> Vec<(String, String, actions::Actions)> {
        self.list
            .iter()
            .filter(|p| p.script.is_running())
            .map(|p| (p.pack_id.clone(), p.name.clone(), p.api.actions()))
            .filter(|(_, _, a)| !a.is_empty())
            .collect()
    }

    /// The player binds the action `id` of the pack `pack_id` to `key`, or
    /// unbinds it (`None`), in the client's key map (lua-client-api 0.19.0).
    /// The player wins over another pack's action on `key`, which becomes
    /// unbound first. A key the client refuses for an action, or one a pack
    /// holds with `oss.bind_key` or as a menu key, changes nothing: the
    /// player frees it first.
    #[cfg_attr(
        not(all(test, feature = "scripts")),
        expect(dead_code, reason = "the Esc menu's key map (#437) calls it")
    )]
    pub fn rebind_action(&mut self, pack_id: &str, id: &str, key: Option<&str>) -> Vec<Request> {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        let Some(i) = self.list.iter().position(|p| {
            p.pack_id == pack_id && p.script.is_running() && p.api.actions().declared(id)
        }) else {
            return out;
        };
        if let Some(k) = key
            && let Some((other, _)) = self.keys.action_on(k)
            && other != pack_id
            && let Some(o) = self.list.iter_mut().find(|p| p.pack_id == other)
        {
            let r = o.script.key_taken(k, now);
            o.take(&r, now, &mut out, &mut self.console);
        }
        let p = &mut self.list[i];
        let o = p.script.rebind(id, key, now);
        p.take(&o, now, &mut out, &mut self.console);
        out
    }

    /// Whether a running pack holds the key capture.
    pub fn capture_held(&self) -> bool {
        self.list
            .iter()
            .any(|p| p.script.is_running() && p.api.has_capture())
    }

    /// Running packs that bound a menu key, as `(pack id, name, key)`: the
    /// Esc menu lists them (#407), sorted by pack id there so each set of
    /// packs gets the same letters whatever order they started in.
    pub fn menu_entries(&self) -> Vec<(String, String, String)> {
        self.list
            .iter()
            .filter(|p| p.script.is_running())
            .filter_map(|p| {
                let key = p.api.menu_keys().into_iter().next()?;
                Some((p.pack_id.clone(), p.name.clone(), key))
            })
            .collect()
    }

    /// The Esc menu's row for a pack (#407): that pack's first menu key,
    /// pressed and released, delivered to it alone, as if the player had
    /// pressed it in flight. Nothing while another pack holds the key
    /// capture, as for [`Packs::menu_key`].
    pub fn open_menu(&mut self, pack_id: &str) -> Vec<Request> {
        self.settle_clock();
        let mut out = Vec::new();
        let held = self.capture_held();
        if held {
            return out;
        }
        self.mark_capture_elsewhere();
        let now = self.now();
        let Some(p) = self
            .list
            .iter_mut()
            .find(|p| p.script.is_running() && p.pack_id == pack_id)
        else {
            return out;
        };
        let Some(key) = p.api.menu_keys().into_iter().next() else {
            return out;
        };
        for down in [true, false] {
            if down {
                p.api.key_released(&key);
            }
            let o = p.script.ui_event(
                &UiEvent::Key {
                    key: key.clone(),
                    down,
                },
                now,
            );
            p.take(&o, now, &mut out, &mut self.console);
        }
        if self.capture_held() {
            self.capture_key_at = now;
        }
        out
    }

    /// A letter key pressed with the chat line empty: if a running pack holds
    /// it as its menu key, and no pack holds the capture, the pack gets it
    /// (down, then up) instead of the chat line. Returns whether one did.
    pub fn menu_key(&mut self, name: &str) -> (bool, Vec<Request>) {
        self.settle_clock();
        let mut out = Vec::new();
        if self.capture_held() {
            return (false, out);
        }
        self.mark_capture_elsewhere();
        let now = self.now();
        let Some(p) = self
            .list
            .iter_mut()
            .find(|p| p.script.is_running() && p.api.menu_keys().iter().any(|k| k == name))
        else {
            return (false, out);
        };
        self.capture_key_at = now;
        for down in [true, false] {
            let key = name.to_string();
            let o = p.script.ui_event(&UiEvent::Key { key, down }, now);
            p.take(&o, now, &mut out, &mut self.console);
        }
        (true, out)
    }

    /// Tells every pack whether another running pack holds the key capture,
    /// so `oss.capture_keys` refuses while one does (lua-client-api: it
    /// "returns false, and changes nothing, when another pack holds the
    /// capture"), and whether the chat line has text, so it refuses while
    /// the player is writing a message. Called before each input a pack may
    /// answer by capturing.
    fn mark_capture_elsewhere(&self) {
        let chat_open = self.chat_open;
        let held: Vec<bool> = self
            .list
            .iter()
            .map(|p| p.script.is_running() && p.api.has_capture())
            .collect();
        for (i, p) in self.list.iter().enumerate() {
            let elsewhere = held.iter().enumerate().any(|(k, h)| *h && k != i);
            p.api.update(|s| {
                s.capture_elsewhere = elsewhere;
                s.chat_open = chat_open;
            });
        }
    }

    /// The running pack that holds the key capture, if one does.
    fn capture_holder(&self) -> Option<&Running> {
        self.list
            .iter()
            .find(|p| p.script.is_running() && p.api.has_capture())
    }

    /// Whether the pack holding the key capture holds an editing one
    /// (lua-client-api 0.17.0): Enter, Delete and the arrows are then its,
    /// and no game key.
    pub fn edit_capture_held(&self) -> bool {
        self.capture_holder()
            .is_some_and(|p| p.api.has_edit_capture())
    }

    /// Whether the capture held now takes the key `name`: letters, digits,
    /// Backspace and Esc for any capture, and an editing capture's keys
    /// ([`oss_sandbox::client::is_edit_key`]) while one is held.
    pub fn captures(&self, name: &str) -> bool {
        oss_sandbox::client::is_captured_key(name)
            || (oss_sandbox::client::is_edit_key(name) && self.edit_capture_held())
    }

    /// A key while a pack holds the key capture: letters, digits, Backspace
    /// and Esc go to that pack alone (down, then up), and with an editing
    /// capture Enter, Delete and the arrows too; Esc then ends the capture.
    /// Every key it takes restarts the idle time. Returns whether the pack
    /// took the key.
    pub fn captured_key(&mut self, name: &str) -> (bool, Vec<Request>) {
        self.settle_clock();
        let mut out = Vec::new();
        if !self.captures(name) {
            return (false, out);
        }
        let now = self.now();
        let Some(p) = self
            .list
            .iter_mut()
            .find(|p| p.script.is_running() && p.api.has_capture())
        else {
            return (false, out);
        };
        self.capture_key_at = now;
        for down in [true, false] {
            let key = name.to_string();
            let o = p.script.ui_event(&UiEvent::Key { key, down }, now);
            p.take(&o, now, &mut out, &mut self.console);
        }
        if name == "Esc" && p.api.has_capture() {
            let o = p.script.release_keys(Release::Esc, now);
            p.take(&o, now, &mut out, &mut self.console);
        }
        (true, out)
    }

    /// The client ends any pack's key capture (one of its own menus opened,
    /// the player left the arena): the pack hears `release`.
    pub fn release_capture(&mut self) -> Vec<Request> {
        self.settle_clock();
        self.release_capture_for(Release::Client)
    }

    /// A key that types, and is not one the capture takes (Space, a
    /// punctuation mark), ends the capture: the pack hears `release` with
    /// reason `typing` and may hand what it held to the chat line (its
    /// `chat_input` comes first in the requests), and the key then goes on to
    /// the chat line.
    pub fn release_capture_typing(&mut self) -> Vec<Request> {
        self.settle_clock();
        // The key goes on to the chat line: the player is writing a message,
        // so the pack can't take the capture back in its `release`. Only
        // for the release: the host says what the line holds after it.
        let was = std::mem::replace(&mut self.chat_open, true);
        self.mark_capture_elsewhere();
        self.chat_open = was;
        let out = self.release_capture_for(Release::Typing);
        // And each pack's state back to the line as the host last said.
        self.mark_capture_elsewhere();
        out
    }

    fn release_capture_for(&mut self, reason: Release) -> Vec<Request> {
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if p.script.is_running() && p.api.has_capture() {
                let o = p.script.release_keys(reason, now);
                p.take(&o, now, &mut out, &mut self.console);
            } else {
                p.api.drop_capture();
            }
        }
        out
    }

    /// A digit typed while a pack's panel is on screen goes to that pack (the
    /// last one to draw a panel). Returns whether one took it.
    pub fn digit(&mut self, digit: char) -> (bool, Vec<Request>) {
        self.settle_clock();
        self.mark_capture_elsewhere();
        let now = self.now();
        let mut out = Vec::new();
        let Some(p) = self.list.iter_mut().rev().find(|p| {
            p.script.is_running() && p.hud.iter().any(|op| matches!(op, DrawOp::Panel { .. }))
        }) else {
            return (false, out);
        };
        // A digit for a pack panel never lets a field take focus.
        let allowed = p.api.focus_allowed();
        let o = p.script.ui_event(
            &UiEvent::Key {
                key: digit.to_string(),
                down: true,
            },
            now,
        );
        p.api.set_focus_allowed(allowed);
        p.take(&o, now, &mut out, &mut self.console);
        (true, out)
    }

    /// A click at a UI position: a pack button there gets a click event.
    pub fn click(&mut self, x: f32, y: f32) -> (bool, Vec<Request>) {
        self.settle_clock();
        self.mark_capture_elsewhere();
        let now = self.now();
        let held = self.capture_held();
        let mut out = Vec::new();
        for p in self.list.iter_mut().rev() {
            // A HUD style's buttons take no clicks: it gets no `on_ui_event`.
            if !p.script.is_running() || self.style.as_deref() == Some(p.pack_id.as_str()) {
                continue;
            }
            if let Some(id) = p
                .buttons
                .iter()
                .rev()
                .find(|(r, _)| r.holds(x, y))
                .map(|(_, id)| id.clone())
            {
                let o = p.script.ui_event(&UiEvent::Click { id }, now);
                p.take(&o, now, &mut out, &mut self.console);
                if !held && self.capture_held() {
                    self.capture_key_at = now;
                }
                return (true, out);
            }
        }
        (false, out)
    }

    /// Places every pack's item rows in this frame (lua-client-api 0.20.0),
    /// in load order, each after the rows earlier packs drew, and makes a
    /// row with an `id` take clicks as a button does. Clears the HUD
    /// buttons first: the pack's own drawing adds its own after. A pack with
    /// no `on_ui_event` (a HUD style) gets no clicks from its rows. Returns
    /// each pack's places, empty with no item frame yet.
    fn place_item_rows(&mut self) -> Vec<Vec<Option<Placed>>> {
        let clock = self.started.elapsed().as_secs_f64();
        let column = ITEM_FRAME.get().map(|(c, _)| c);
        let mut before = 0;
        let mut all = Vec::with_capacity(self.list.len());
        for p in &mut self.list {
            p.buttons.clear();
            let Some(column) = column else {
                all.push(Vec::new());
                continue;
            };
            let (placed, _) =
                item_rows::item_rows(&column, before, &p.item_rows, clock - p.rows_at);
            before += placed.iter().flatten().count();
            if p.script.takes_ui_events() {
                for (row, at) in p.item_rows.iter().zip(&placed) {
                    if let (Some(at), Some(id)) = (at, &row.id) {
                        let a = at.at;
                        p.buttons.push((
                            Rect::new(a.x as f32, a.y as f32, a.w as f32, a.h as f32),
                            id.clone(),
                        ));
                    }
                }
            }
            all.push(placed);
        }
        all
    }

    /// `DATA` for `pack_idx` arrived from the zone.
    pub fn ext(&mut self, pack_idx: u16, payload: &[u8]) -> Vec<Request> {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        // The game clock, from a running game HUD pack's DATA, before the
        // pack hears it: it reads the same clock in its `on_ext`.
        let mut changed = false;
        for p in &self.list {
            if p.script.is_running() && p.api.pack_idx() == pack_idx {
                changed |= self.game_clock.data(&p.pack_id, p.game_hud, payload, now);
            }
        }
        if changed {
            self.share_game_clock();
        }
        for p in &mut self.list {
            if p.script.is_running() && p.api.pack_idx() == pack_idx {
                let o = p.script.ext(payload, now);
                p.take(&o, now, &mut out, &mut self.console);
            }
        }
        self.settle_clock();
        out
    }

    /// A zone's `CUE` for the pack on `pack_idx` (pack-cues): plays, loops
    /// or stops one of its own sounds or its track, whether or not it has a
    /// script. A pack with a script counts the cue with its own `oss.sound`
    /// and `oss.music` calls, and one whose script stopped plays none; a
    /// pack with no script keeps its own count. A pack not started here
    /// (off, still downloading, failed) drops it. `music_allowed` is "Allow
    /// pack music": off, a music cue starts nothing.
    pub fn cue(&mut self, pack_idx: u16, cue: &Cue, music_allowed: bool) -> Vec<Request> {
        let now = self.now();
        let muted = &self.muted;
        let unknown = &mut self.cue_unknown;
        let played = if let Some(p) = self.list.iter().find(|p| p.api.pack_idx() == pack_idx) {
            if !p.script.is_running() {
                log::debug!("[{}] cue dropped: the pack stopped", p.pack_id);
                return Vec::new();
            }
            let api = p.api.clone();
            let api2 = api.clone();
            let (mut s, mut m) = (
                move || api.take_sound_start(now),
                move || api2.take_music_change(now),
            );
            cues::play(
                cues::Cued {
                    pack_id: &p.pack_id,
                    generation: p.generation,
                    files: &p.files,
                    muted: p.muted,
                    take_sound: &mut s,
                    take_music: &mut m,
                },
                cue,
                music_allowed,
                unknown,
            )
        } else if let Some((id, q)) = self.quiet.iter_mut().find(|(_, q)| q.pack_idx == pack_idx) {
            let cues::Quiet {
                files,
                sounds,
                music,
                ..
            } = q;
            let (mut s, mut m) = (
                || oss_sandbox::client::per_second(sounds, now, SOUNDS_PER_SECOND),
                || oss_sandbox::client::per_second(music, now, MUSIC_PER_SECOND),
            );
            cues::play(
                cues::Cued {
                    pack_id: id,
                    generation: 0,
                    files,
                    muted: muted.contains(id),
                    take_sound: &mut s,
                    take_music: &mut m,
                },
                cue,
                music_allowed,
                unknown,
            )
        } else {
            log::debug!("cue on pack_idx {pack_idx} dropped: no pack started there");
            return Vec::new();
        };
        played.into_iter().collect()
    }

    /// Something happened in the arena: each running pack hears of it if
    /// the sandbox's rules allow (`on_kill`, `on_chat`).
    pub fn game(&mut self, ev: &GameEvent) -> Vec<Request> {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if p.script.is_running() {
                let o = p.script.game(ev, now);
                p.take(&o, now, &mut out, &mut self.console);
            }
        }
        out
    }

    /// The player selected `pid` (a click on a ship, or the statbox), or
    /// cleared the selection. `visible` is what the game shows now, so a
    /// ship that just came into view can be selected. Each running pack
    /// whose `oss.selected()` changes hears of it in `on_ui_event`.
    pub fn select(&mut self, pid: Option<i64>, visible: &[Player]) -> Vec<Request> {
        self.settle_clock();
        self.selected = pid;
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            p.api.update(|s| s.visible_players = visible.to_vec());
            if p.script.is_running() {
                let o = p.script.select(pid, now);
                p.take(&o, now, &mut out, &mut self.console);
            } else {
                p.api.update(|s| s.selected = pid);
            }
        }
        out
    }

    /// The player the client has selected, as last given to [`Self::select`].
    pub fn selected(&self) -> Option<i64> {
        self.selected
    }

    /// The zone's settings for the pack at `pack_idx` arrived (`Some`), or
    /// the client dropped every pack's (`None`: another arena). Packs are
    /// told as the client API says: `on_settings` for new settings,
    /// `on_configured(false, "unavailable")` for a change still waiting
    /// when they are dropped.
    pub fn settings(
        &mut self,
        pack_idx: Option<u16>,
        settings: Option<PackSettings>,
    ) -> Vec<Request> {
        self.settle_clock();
        match (pack_idx, &settings) {
            (Some(idx), Some(s)) => {
                self.settings.insert(idx, s.clone());
            }
            _ => self.settings.clear(),
        }
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if pack_idx.is_some_and(|idx| idx != p.api.pack_idx()) {
                continue;
            }
            let o = p.script.settings_arrived(settings.clone(), now);
            p.take(&o, now, &mut out, &mut self.console);
        }
        out
    }

    /// The zone answered the change of the pack at `pack_idx`: `"ok"` or a
    /// reason (`on_configured`).
    pub fn configured(&mut self, pack_idx: u16, status: &str) -> Vec<Request> {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if p.api.pack_idx() == pack_idx && p.script.is_running() {
                let o = p.script.configured(status, now);
                p.take(&o, now, &mut out, &mut self.console);
            }
        }
        out
    }

    /// The zone's command list is now `commands`. When that changes what
    /// `oss.commands()` returns, each running pack's `on_commands` runs.
    pub fn set_commands(&mut self, commands: Vec<Command>) -> Vec<Request> {
        self.settle_clock();
        if commands == self.commands {
            return Vec::new();
        }
        self.commands = commands;
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            p.api.update(|s| s.commands.clone_from(&self.commands));
            if p.script.is_running() {
                let o = p.script.commands_changed(now);
                p.take(&o, now, &mut out, &mut self.console);
            }
        }
        out
    }

    /// Whether a running pack has read the command list, so it should be
    /// kept current.
    /// Where the game was last drawn (see [`View`]), if it was.
    pub fn view(&self) -> Option<View> {
        self.view
    }

    pub fn set_view(&mut self, view: View) {
        self.view = Some(view);
    }

    /// Sets the walls packs see: map load `revision`'s, with the tiles that
    /// change (doors, bricks) as they are now. `build` gives every tile's
    /// state and runs only when the revision changed. `None` is no map.
    pub fn set_walls(&mut self, map: Option<(u64, TileStates)>, build: impl FnOnce() -> Walls) {
        let Some((revision, now)) = map else {
            self.walls = None;
            return;
        };
        let base = match &self.base_walls {
            Some((r, w)) if *r == revision => w,
            _ => &self.base_walls.insert((revision, build())).1,
        };
        self.walls = Some(base.with_changes(now));
    }

    /// Sets the walls packs see from the game's `world`, with the doors and
    /// bricks as team `freq` meets them now; none between arenas (see
    /// [`Packs::map_loaded`]).
    pub fn set_walls_from(&mut self, world: &World, freq: u16) {
        let map_load = (!self.between_maps).then_some(self.map_loads);
        let changing = map_load.map(|load| {
            let tiles = world
                .doors()
                .iter()
                .map(|&(x, y, _)| (x, y))
                .chain(world.bricks().map(|(&t, _)| t));
            let now = tiles
                .filter_map(|(x, y)| {
                    let t = (u16::try_from(x).ok()?, u16::try_from(y).ok()?);
                    Some((t, world.solid_for(x, y, freq)))
                })
                .collect();
            (load, now)
        });
        self.set_walls(changing, || {
            Walls::from_fn(|x, y| {
                let id = world.map.get(x as i32, y as i32);
                // Doors and bricks change; they are given as they are now.
                !matches!(id, 162..=169 | tile::FLAG | tile::BRICK) && is_solid_id(id)
            })
        });
    }

    pub fn wants_commands(&self) -> bool {
        self.list
            .iter()
            .any(|p| p.script.is_running() && p.api.commands_read())
    }

    /// Player `pid` left the arena: shapes following them are dropped until
    /// the hook that drew them runs again, so whoever gets the pid next
    /// doesn't inherit them.
    pub fn player_left(&mut self, pid: u16) {
        self.ships.remove(&pid);
        for p in &mut self.list {
            for gone in &mut p.gone {
                gone.insert(pid);
            }
        }
    }

    /// The new arena's map is in the game's world, after the player left
    /// the last arena: packs see its walls from now on.
    pub fn map_loaded(&mut self) {
        self.map_loads += 1;
        self.between_maps = false;
    }

    /// The player entered (`Some(name)`) or left (`None`) an arena. After
    /// leaving one, packs get no walls until [`Packs::map_loaded`].
    pub fn arena(&mut self, entered: Option<&str>) -> Vec<Request> {
        self.settle_clock();
        // Leaving an arena (or entering another) ends a key capture, and a
        // field's focus.
        let mut out = self.release_capture();
        self.drop_focus();
        self.held = None;
        self.arena = entered.map(String::from);
        if entered.is_none() {
            self.between_maps = true;
            self.game_clock.leave_arena();
            self.share_game_clock();
            // A pack with no script stops playing as the player leaves the
            // arena: its loops end (pack-cues).
            out.extend(
                self.quiet
                    .keys()
                    .map(|id| Request::StopAudio { pack: id.clone() }),
            );
        }
        let now = self.now();
        for p in &mut self.list {
            p.fx.clear();
            // `oss.arena_name()` gives the new arena in its `on_arena_enter`
            // (and nil in `on_arena_leave`), not only from the next tick.
            p.api.update(|s| s.arena_name = entered.map(String::from));
            let o = match entered {
                Some(name) => {
                    p.script
                        .call("on_arena_enter", &[oss_sandbox::Value::str(name)], now)
                }
                None => p.script.call("on_arena_leave", &[], now),
            };
            p.take(&o, now, &mut out, &mut self.console);
        }
        out
    }

    /// Stops every pack (leaving the zone).
    pub fn unload_all(&mut self) -> Vec<Request> {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            self.game_clock.pack_stopped(&p.pack_id);
            let o = p.script.unload(now);
            p.take(&o, now, &mut out, &mut self.console);
            p.told_disabled = true;
            out.push(Request::StopAudio {
                pack: p.pack_id.clone(),
            });
        }
        self.flush_saved();
        for p in &self.list {
            self.board.leave(&p.pack_id);
            self.keys.leave(&p.pack_id);
        }
        for id in std::mem::take(&mut self.hud_only) {
            self.board.leave(&id);
        }
        for id in std::mem::take(&mut self.quiet).into_keys() {
            out.push(Request::StopAudio { pack: id });
        }
        self.cue_unknown.clear();
        self.list.clear();
        out
    }

    /// A pack that stopped running by itself (disabled by the sandbox, say,
    /// after its third overrun, or stopped by an error) is disabled as
    /// lua-client-api 0.24.1 says: the game clock drops what it set last,
    /// and every pack gets the clock without it. Run before each call into
    /// packs and after the ones made every tick and frame, so no hook reads
    /// the clock of a pack that stopped in an earlier call.
    fn settle_clock(&mut self) {
        let mut changed = false;
        for p in &mut self.list {
            if !p.script.is_running() && !p.clock_dropped {
                p.clock_dropped = true;
                let before = self.game_clock.clone();
                self.game_clock.pack_stopped(&p.pack_id);
                changed |= self.game_clock != before;
            }
        }
        if changed {
            self.share_game_clock();
        }
    }

    /// Gives every pack, running or not, a copy of the game clock held now,
    /// for `oss.game_clock()` and `oss.arena_timers()`.
    fn share_game_clock(&self) {
        for p in &self.list {
            let held = self.game_clock.clone();
            p.api.update(|s| s.game_clock = held);
        }
    }

    /// Calls each pack's draw hook for `layer`, if it is due, and keeps what
    /// it drew.
    pub fn draw_hooks(&mut self, layer: Layer, screen: Screen) -> Vec<Request> {
        self.settle_clock();
        let now = self.now();
        let mut out = Vec::new();
        let slot = pack_fx::slot(layer);
        if layer == Layer::Hud {
            self.before_hud();
        }
        let size = Some((screen.width, screen.height, screen.scale));
        let mut resized = self.screen_size[slot] != size;
        self.screen_size[slot] = size;
        if layer == Layer::Hud {
            // `ui.ref`'s points moved (the HUD changed): like a screen change.
            let refs = oss_sandbox::client::hud_refs_changes();
            resized |= self.hud_refs_seen != refs;
            self.hud_refs_seen = refs;
            // So do the slots (`ui.slot`): a pin, a pack's request, a panel.
            let slots = self.board.changes();
            resized |= self.board_seen != slots;
            self.board_seen = slots;
        }
        // Item rows (lua-client-api 0.20.0): each pack's rows go after the
        // rows earlier packs drew this frame, in load order.
        let column = match layer {
            Layer::Hud => ITEM_FRAME.get().map(|(c, _)| c),
            _ => None,
        };
        let clock = self.started.elapsed().as_secs_f64();
        let mut rows_before = 0;
        for p in &mut self.list {
            p.redraw[slot] |= resized;
            if !p.script.is_running() {
                p.hud.clear();
                p.world.clear();
                p.under.clear();
                p.hud_style.clear();
                p.world_style.clear();
                p.under_style.clear();
                if layer == Layer::Hud {
                    p.item_rows.clear();
                }
                continue;
            }
            // Whether the hook runs again only because its rows moved.
            let mut moved_only = false;
            if let Some(column) = column {
                // A row that would be somewhere else than its call returned
                // (the column moved, an earlier pack's rows changed, the chat
                // grew): the hook runs again, so what it returned stays true.
                let (_, rerun) =
                    item_rows::item_rows(&column, rows_before, &p.item_rows, clock - p.rows_at);
                moved_only = rerun && !p.redraw[slot];
                p.redraw[slot] |= rerun;
                oss_sandbox::client::publish_item_column(column, rows_before);
            }
            if !p.redraw[slot] {
                if let Some(column) = column {
                    rows_before += drawn_rows(&column, rows_before, &p.item_rows);
                }
                continue;
            }
            let o = p.script.draw(layer, screen, now);
            if layer == Layer::Hud {
                let mut rows: Vec<Row> = match o.result {
                    Ok(_) => o
                        .effects
                        .iter()
                        .filter_map(|e| match e {
                            Effect::ItemRow(r) => Some((**r).clone()),
                            _ => None,
                        })
                        .collect(),
                    Err(_) => Vec::new(),
                };
                if moved_only {
                    keep_countdowns(&mut rows, &p.item_rows, clock - p.rows_at);
                }
                p.item_rows = rows;
                p.rows_at = clock;
                if let Some(column) = column {
                    rows_before += drawn_rows(&column, rows_before, &p.item_rows);
                }
            }
            p.gone[slot].clear();
            // A hook that failed runs again on every tick too, so the
            // overrun rule stops a pack whose hook keeps failing.
            p.live[slot] = p.api.read_live() || o.result.is_err();
            let (ops, styles): (Vec<DrawOp>, Vec<Option<Box<Style>>>) = if o.result.is_ok() {
                o.effects
                    .iter()
                    .filter_map(|e| {
                        if let Effect::Draw { op, style, .. } = e {
                            Some((op.clone(), style.clone()))
                        } else {
                            None
                        }
                    })
                    .unzip()
            } else {
                (Vec::new(), Vec::new())
            };
            p.fx.drew(layer, &ops, &styles, self.started.elapsed().as_secs_f64());
            match layer {
                Layer::Hud => (p.hud, p.hud_style) = (ops, styles),
                Layer::World => (p.world, p.world_style) = (ops, styles),
                Layer::Under => (p.under, p.under_style) = (ops, styles),
            }
            // The draw itself does not make the other layer due.
            let due = p.redraw;
            p.take(&o, now, &mut out, &mut self.console);
            p.redraw = due;
            p.redraw[slot] = false;
        }
        if layer == Layer::Hud {
            self.after_hud();
        }
        self.settle_clock();
        out
    }

    /// What each pack cost since the last call (the browser preview's
    /// stats), and starts counting afresh.
    pub fn take_stats(&mut self) -> Vec<crate::game::preview::Stat> {
        self.list
            .iter_mut()
            .map(|p| {
                let t = std::mem::take(&mut p.tally);
                let particles = [Layer::World, Layer::Hud, Layer::Under]
                    .iter()
                    .map(|l| p.fx.particles(*l).count())
                    .sum();
                crate::game::preview::Stat {
                    pack_id: p.pack_id.clone(),
                    draws: p.hud.len() + p.world.len() + p.under.len(),
                    keyed: p.fx.keyed(),
                    particles,
                    area: t.area,
                    sounds: t.sounds,
                    music: t.music,
                    last_sound: p.last_sound.clone(),
                    errors: t.errors,
                    overruns: t.overruns,
                    disabled: (!p.script.is_running()).then(|| p.why_stopped()),
                }
            })
            .collect()
    }

    /// Draws what the packs drew, on `ui`. HUD-layer positions are `ui` pixels;
    /// world-layer positions are world pixels, placed where `world` draws them,
    /// so they stay on the thing they mark when the interface is scaled up.
    /// Sizes are `ui` pixels on both layers, so a pack's text and panels grow
    /// with the interface scale like the rest of the HUD.
    /// Moves each followed ship to where this frame draws it: between its
    /// last two ticks by `alpha`, as the ship's own sprite is. Without this
    /// a shape following a moving ship sat at its latest tick, ahead of the
    /// sprite by a different amount each frame, and shimmered against it.
    pub fn place_ships(&mut self, world: &World, alpha: f32) {
        for (&pid, at) in &mut self.ships {
            if let Some(i) = world.ship_index(pid) {
                let ship = &world.ships[i];
                let (x, y) = super::view::lerp_pos(ship.prev_pos, ship.pos, alpha);
                *at = (x as f64, y as f64);
            }
        }
    }

    pub fn render(&mut self, layer: Layer, world: &Canvas, ui: &Canvas, r: &mut Renderer) {
        for t in self.stale.drain(..) {
            r.free_texture(t);
        }
        let clock = self.started.elapsed().as_secs_f64();
        let now_ms = self.now();
        // The HUD is the last layer of a frame: the area budget is per
        // frame, across both layers.
        let frame = self.frame as f64;
        if layer == Layer::Hud {
            self.frame += 1;
        }
        let (sw, sh) = r.size();
        let full_area = graphics::AREA_SCREENS * sw as f64 * sh as f64;
        // Item rows are placed (and take their clicks) before the packs draw.
        let (art, mut placed) = match layer {
            Layer::Hud => (ITEM_FRAME.get().map(|(_, a)| a), self.place_item_rows()),
            _ => (None, Vec::new()),
        };
        let images = &mut self.images;
        let console = &mut self.console;
        let (held, scrolls, hidden) = (&self.held, &self.scrolls, self.widgets_hidden);
        let ships = &self.ships;
        let slot = pack_fx::slot(layer);
        let caret = (clock * 2.0) as i64 % 2 == 0;
        for (n, p) in self.list.iter_mut().enumerate() {
            let (ops, styles) = match layer {
                // The buttons were cleared, and the item rows' put in, by
                // `place_item_rows`.
                Layer::Hud => (&p.hud, &p.hud_style),
                Layer::World => (&p.world, &p.world_style),
                Layer::Under => (&p.under, &p.under_style),
            };
            let looks = if p.api2 {
                r.set_area_budget(Some(p.fx.area_left(frame, full_area)));
                p.fx.frame(layer, ops, styles, clock)
            } else {
                Vec::new()
            };
            let c = Draw {
                layer,
                world,
                ui,
                pack_id: &p.pack_id,
                files: &p.files,
                sizes: &p.image_sizes,
            };
            // The pack's item rows, in the client's art, under its own
            // drawing (so it can draw over a row it got the rect of).
            if let Some(art) = art
                && let Some(placed) = placed.get_mut(n)
            {
                r.set_look(None);
                for (row, at) in p.item_rows.iter().zip(placed.iter()) {
                    if let Some(at) = at {
                        c.item_row(images, r, art, row, at);
                    }
                }
            }
            for (i, op) in ops.iter().enumerate() {
                let style = styles.get(i).and_then(|s| s.as_deref());
                if let DrawOp::Widget(w) = op {
                    // Widgets take no motion: always where the player
                    // clicks them.
                    if !hidden {
                        let w = widgets::drawn(w, widgets::dragged(held, &p.pack_id, &w.id));
                        let scroll = scrolls
                            .get(&(p.pack_id.clone(), w.id.clone()))
                            .copied()
                            .unwrap_or(0.0);
                        c.widget(images, r, &w, style, scroll, caret);
                    }
                    continue;
                }
                let look = looks.get(i).copied().unwrap_or(Look::PLAIN);
                let Some(look) = follow(ships, &p.gone[slot], style, look) else {
                    continue;
                };
                c.op(images, r, &mut p.buttons, op, style, look);
            }
            r.set_look(None);
            if layer == Layer::Hud
                && !hidden
                && let Some(f) = p.api.focused()
                && let Some(w) = p.api.widgets().iter().find(|w| w.id == f)
            {
                pack_ui::focus_mark(ui, r, w, &p.name);
            }
            if p.api2 {
                c.particles(images, r, &p.fx);
                r.set_look(None);
                let (left, spent) = r.set_area_budget(None);
                p.fx.set_area_left(left.unwrap_or(0.0));
                let screen = sw as f64 * sh as f64;
                if screen > 0.0 {
                    let used = (full_area - left.unwrap_or(0.0)) / screen;
                    p.tally.area = p.tally.area.max(used);
                }
                if spent && !p.fx.capped {
                    p.fx.capped = true;
                    console.push(
                        &p.name,
                        "drew more than four screens of area in one frame; the rest was left out",
                        true,
                        now_ms,
                    );
                }
            }
        }
    }
}

/// A shape following a ship (`follow`) is placed from where that ship is
/// drawn, and not drawn (`None`) while the ship isn't, or once its player
/// has left (`gone`) until the hook draws it again. Any other shape is as
/// its look says.
fn follow(
    ships: &HashMap<u16, (f64, f64)>,
    gone: &HashSet<u16>,
    style: Option<&Style>,
    look: Look,
) -> Option<Look> {
    let Some(pid) = style.and_then(|s| s.follow) else {
        return Some(look);
    };
    if gone.contains(&pid) {
        return None;
    }
    let &(x, y) = ships.get(&pid)?;
    Some(Look {
        dx: look.dx + x,
        dy: look.dy + y,
        ..look
    })
}

/// What drawing one pack's layer needs to know.
struct Draw<'a> {
    layer: Layer,
    world: &'a Canvas,
    ui: &'a Canvas,
    pack_id: &'a str,
    files: &'a BTreeMap<String, Vec<u8>>,
    sizes: &'a BTreeMap<String, (u32, u32)>,
}

/// A hex colour as the renderer's floats.
fn rgba_hex(c: graphics::Rgba) -> [f32; 4] {
    c.map(|v| v as f32 / 255.0)
}

impl Draw<'_> {
    /// Where a point of the layer is on `ui`.
    fn at(&self, x: f64, y: f64) -> (f32, f32) {
        match self.layer {
            Layer::Hud => (x as f32, y as f32),
            Layer::World | Layer::Under => self.world.world_to(self.ui, x as f32, y as f32),
        }
    }

    /// One of the pack's images on the GPU, uploaded the first time. Its
    /// header is checked first (pack-format 0.5.0 "Image limits"): an image
    /// over 2048 pixels a side, or one that would take the pack's decoded
    /// images past 64 MiB, is never decoded; it draws nothing, and the log
    /// says why once.
    fn texture(
        &self,
        images: &mut HashMap<(String, String), Option<Image>>,
        r: &mut Renderer,
        asset: &str,
    ) -> Option<Image> {
        let key = (self.pack_id.to_string(), asset.to_string());
        if let Some(held) = images.get(&key) {
            return *held;
        }
        let held: u64 = images
            .iter()
            .filter(|((pack, _), _)| pack == self.pack_id)
            .filter_map(|(_, img)| img.map(|(_, w, h)| u64::from(w) * u64::from(h) * 4))
            .sum();
        *images.entry(key).or_insert_with(|| {
            let data = self.files.get(asset)?;
            if let Err(why) = oss_session::pack::check_image(data, held) {
                log::warn!("[{}] image {asset} not loaded: {why}", self.pack_id);
                return None;
            }
            let img = oss_assets::decode_image(data).ok()?;
            Some((
                r.create_texture(img.width, img.height, &img.rgba),
                img.width,
                img.height,
            ))
        })
    }

    /// How the quads of a shape whose box is (`bx`, `by`, `bw`, `bh`) on
    /// `ui` are drawn: moved, turned and scaled about its pivot when
    /// `transform`, faded and blended. `None` for an API 1 shape.
    fn quad_look(
        &self,
        op: &DrawOp,
        style: Option<&Style>,
        look: Look,
        b: (f32, f32, f32, f32),
        transform: bool,
    ) -> Option<QuadLook> {
        let st = style?;
        let s = self.ui.scale;
        let (px, py) = st.pivot.unwrap_or((0.5, 0.5));
        let pivot = ((b.0 + px as f32 * b.2) * s, (b.1 + py as f32 * b.3) * s);
        let (ax, ay) = pack_fx::anchor(op);
        let (x0, y0) = self.at(ax, ay);
        let (x1, y1) = self.at(ax + look.dx, ay + look.dy);
        let (scale, rotate) = if transform {
            (look.scale as f32, look.rotate as f32)
        } else {
            (1.0, 0.0)
        };
        Some(QuadLook {
            m: pack_fx::affine(pivot, scale, rotate, ((x1 - x0) * s, (y1 - y0) * s)),
            alpha: look.alpha as f32,
            add: look.blend == Blend::Add,
        })
    }

    /// One of a pack's widgets ([`pack_ui`]), with its list's icons.
    fn widget(
        &self,
        images: &mut HashMap<(String, String), Option<Image>>,
        r: &mut Renderer,
        w: &oss_sandbox::widgets::Widget,
        style: Option<&Style>,
        scroll: f32,
        caret: bool,
    ) {
        let ui = self.ui;
        let accent = match w.accent {
            Some(Paint::Name(c)) => rgba(ui, Some(c)),
            Some(Paint::Hex(h)) => rgba_hex(h),
            None => WIDGET_ACCENT,
        };
        let row = |row: &oss_sandbox::widgets::Row| match row.color {
            Paint::Name(c) => (font_row(Some(c)), None),
            Paint::Hex(h) => (color::WHITE, Some(rgba_hex(h))),
        };
        pack_ui::draw(
            r,
            w,
            style,
            &Paints {
                ui,
                accent,
                row: &row,
                scroll,
                caret,
            },
        );
        if let oss_sandbox::widgets::Kind::List { rows, .. } = &w.kind {
            let alpha = style.and_then(|s| s.alpha).unwrap_or(1.0) as f32;
            for (k, row) in rows.iter().enumerate() {
                let (Some(icon), Some((ix, iy))) = (&row.icon, pack_ui::icon_at(w, k, scroll))
                else {
                    continue;
                };
                let Some((tex, iw, ih)) = self.texture(images, r, icon) else {
                    continue;
                };
                r.set_look(Some(QuadLook {
                    alpha,
                    ..QuadLook::IDENTITY
                }));
                let region = Region {
                    x: 0,
                    y: 0,
                    w: iw,
                    h: ih,
                };
                ui.ui_tex(r, tex, region, ix, iy, Some((10.0, 10.0)), [1.0; 4]);
            }
            r.set_look(None);
        }
    }

    /// A shape's colour: its hex `color`, else its name in the palette.
    fn paint(&self, color: Option<Color>, style: Option<&Style>) -> [f32; 4] {
        match style.and_then(|s| s.color) {
            Some(c) => rgba_hex(c),
            None => rgba(self.ui, color),
        }
    }

    fn op(
        &self,
        images: &mut HashMap<(String, String), Option<Image>>,
        r: &mut Renderer,
        buttons: &mut Vec<(Rect, String)>,
        op: &DrawOp,
        style: Option<&Style>,
        look: Look,
    ) {
        let ui = self.ui;
        match op {
            DrawOp::Panel { x, y, w, h, title } => {
                let (x, y) = self.at(*x, *y);
                let (w, h) = (*w as f32, *h as f32);
                r.set_look(self.quad_look(op, style, look, (x, y, w, h), true));
                ui.panel(r, x, y, w, h);
                if let Some(t) = title {
                    ui.text(r, x + 4.0, y + 2.0, color::WHITE, t);
                }
            }
            DrawOp::Text {
                x,
                y,
                text,
                color,
                align,
            } => {
                let (x, y) = self.at(*x, *y);
                let n = text.chars().count() as f32;
                let font = style
                    .and_then(|s| s.font.as_deref())
                    .and_then(|f| Some((f, *self.sizes.get(f)?)));
                let (advance, height) = match font {
                    Some((_, size)) => {
                        let cell = graphics::font_cell(size);
                        let adv = style
                            .and_then(|s| s.font_advance)
                            .map_or(cell.0 as f32, |a| a as f32);
                        (adv, cell.1 as f32)
                    }
                    None => (GLYPH_WIDTH, 12.0),
                };
                let w = n * advance;
                let x = match align.unwrap_or(Align::Left) {
                    Align::Left => x,
                    Align::Center => (x - w / 2.0).floor(),
                    Align::Right => x - w,
                };
                r.set_look(self.quad_look(op, style, look, (x, y, w, height), true));
                if let Some((f, size)) = font {
                    let Some((tex, _, _)) = self.texture(images, r, f) else {
                        return;
                    };
                    let cell = graphics::font_cell(size);
                    let tint = match style.and_then(|s| s.color) {
                        Some(c) => rgba_hex(c),
                        None if color.is_some() => rgba(ui, *color),
                        None => [1.0; 4],
                    };
                    for (i, ch) in text.chars().enumerate() {
                        let g = graphics::font_glyph(ch);
                        let region = Region {
                            x: (g % graphics::FONT_GRID.0) * cell.0,
                            y: (g / graphics::FONT_GRID.0) * cell.1,
                            w: cell.0,
                            h: cell.1,
                        };
                        let size = Some((cell.0 as f32, cell.1 as f32));
                        ui.ui_tex(r, tex, region, x + i as f32 * advance, y, size, tint);
                    }
                } else if let Some(c) = style.and_then(|s| s.color) {
                    // The font's white row, tinted.
                    if ui.font.w == 0 {
                        return;
                    }
                    for (i, ch) in text.chars().enumerate() {
                        let code = ch as u32;
                        if !(32..128).contains(&code) {
                            continue;
                        }
                        let glyph = ui.font.frame(8, 12, code - 32);
                        ui.ui(r, glyph, x + i as f32 * 8.0, y, None, rgba_hex(c));
                    }
                } else {
                    ui.text(r, x, y, font_row(*color), text);
                }
            }
            DrawOp::Rect {
                x,
                y,
                w,
                h,
                color,
                fill,
            } => {
                // Both corners are placed, so a world rect covers the world
                // pixels it names.
                let (x1, y1) = self.at(*x, *y);
                let (x2, y2) = self.at(x + w, y + h);
                let (x, y) = (x1.min(x2), y1.min(y2));
                let (w, h) = ((x2 - x1).abs(), (y2 - y1).abs());
                let rgba = self.paint(*color, style);
                r.set_look(self.quad_look(op, style, look, (x, y, w, h), true));
                if fill.unwrap_or(false) {
                    ui.rect(r, x, y, w, h, rgba);
                } else {
                    let (t, s) = (h.min(1.0), w.min(1.0));
                    ui.rect(r, x, y, w, t, rgba);
                    ui.rect(r, x, y + h - t, w, t, rgba);
                    ui.rect(r, x, y, s, h, rgba);
                    ui.rect(r, x + w - s, y, s, h, rgba);
                }
            }
            DrawOp::Line {
                x1,
                y1,
                x2,
                y2,
                color,
            } => {
                let a = self.at(*x1, *y1);
                let b = self.at(*x2, *y2);
                let view = (ui.view_w, ui.view_h);
                let rgba = self.paint(*color, style);
                let width = style.and_then(|s| s.width).unwrap_or(1.0) as f32;
                r.set_look(self.quad_look(op, style, look, (a.0, a.1, 0.0, 0.0), false));
                let grow = width - 1.0;
                for (x, y, w, h) in line_runs(a, b, view) {
                    // A wider line: each run is thickened across its own
                    // direction, centred on it.
                    if w >= h {
                        ui.rect(r, x, y - grow / 2.0, w, h + grow, rgba);
                    } else {
                        ui.rect(r, x - grow / 2.0, y, w + grow, h, rgba);
                    }
                }
            }
            DrawOp::Button {
                x,
                y,
                w,
                h,
                label,
                id,
            } => {
                let (x, y) = self.at(*x, *y);
                let (w, h) = (*w as f32, *h as f32);
                r.set_look(self.quad_look(op, style, look, (x, y, w, h), false));
                ui.panel(r, x, y, w, h);
                ui.text(
                    r,
                    x + 4.0,
                    y + ((h - 12.0) / 2.0).max(0.0),
                    color::YELLOW,
                    label,
                );
                if self.layer == Layer::Hud
                    && let Some(id) = id
                {
                    buttons.push((Rect::new(x, y, w, h), id.clone()));
                }
            }
            // Drawn by `widget`, never here.
            DrawOp::Widget(_) => {}
            DrawOp::Image { asset, x, y, w, h } => {
                let (x, y) = self.at(*x, *y);
                let Some((tex, iw, ih)) = self.texture(images, r, asset) else {
                    return;
                };
                let Some(region) = src_region(style.and_then(|s| s.src), iw, ih) else {
                    return;
                };
                let size = (
                    w.map_or(region.w as f32, |w| w as f32),
                    h.map_or(region.h as f32, |h| h as f32),
                );
                let tint = style.and_then(|s| s.tint).map_or([1.0; 4], rgba_hex);
                r.set_look(self.quad_look(op, style, look, (x, y, size.0, size.1), true));
                ui.ui_tex(r, tex, region, x, y, Some(size), tint);
            }
        }
    }

    /// One item row (lua-client-api 0.20.0) placed at `at`: the client's
    /// empty item slot marker at its left, the pack's `icon` fitted into the
    /// rest of the icon cell (aspect kept, centred), and the count tab as the
    /// client draws its own items' counts. Dimmed while its cooldown runs.
    fn item_row(
        &self,
        images: &mut HashMap<(String, String), Option<Image>>,
        r: &mut Renderer,
        art: ItemArt,
        row: &Row,
        at: &Placed,
    ) {
        let ui = self.ui;
        let tint = super::hud::item_row_tint(at);
        let (x, y) = (at.at.x as f32, at.at.y as f32);
        if let Some((tex, iw, ih)) = self.texture(images, r, &row.icon)
            && iw > 0
            && ih > 0
        {
            let (bx, bw, bh) = (x + art.marker.w as f32, ROW_ICON.0, ROW_ICON.1);
            let k = (bw / iw as f32).min(bh / ih as f32);
            let (w, h) = (iw as f32 * k, ih as f32 * k);
            let whole = Region {
                x: 0,
                y: 0,
                w: iw,
                h: ih,
            };
            ui.ui_tex(
                r,
                tex,
                whole,
                bx + (bw - w) / 2.0,
                y + (bh - h) / 2.0,
                Some((w, h)),
                tint,
            );
        }
        super::hud::item_row_frame(ui, r, art, at);
    }

    /// The layer's particles, each centred on its place.
    fn particles(
        &self,
        images: &mut HashMap<(String, String), Option<Image>>,
        r: &mut Renderer,
        fx: &Fx,
    ) {
        for pt in fx.particles(self.layer) {
            let (x, y) = self.at(pt.x, pt.y);
            let image = pt.image.as_deref().and_then(|a| self.texture(images, r, a));
            let size = image.map_or((4.0, 4.0), |(_, w, h)| (w as f32, h as f32));
            let (x, y, w, h) = pt.rect(size, (x, y));
            let mut c = match pt.color {
                Paint::Name(n) => rgba(self.ui, Some(n)),
                Paint::Hex(h) => rgba_hex(h),
            };
            c[3] *= pt.alpha() as f32;
            r.set_look(Some(QuadLook {
                add: pt.blend == Blend::Add,
                ..QuadLook::IDENTITY
            }));
            match image {
                Some((tex, iw, ih)) => {
                    let region = Region {
                        x: 0,
                        y: 0,
                        w: iw,
                        h: ih,
                    };
                    self.ui.ui_tex(r, tex, region, x, y, Some((w, h)), c);
                }
                None => self.ui.rect(r, x, y, w, h, c),
            }
        }
    }
}

/// The part of an `iw` × `ih` image that `src` draws, clipped to the image,
/// or `None` when it lies wholly outside it. No `src` is the whole image.
fn src_region(src: Option<[f64; 4]>, iw: u32, ih: u32) -> Option<Region> {
    let region = match src {
        Some([sx, sy, sw, sh]) => {
            let x0 = (sx as u32).min(iw);
            let y0 = (sy as u32).min(ih);
            Region {
                x: x0,
                y: y0,
                w: (sw as u32).min(iw - x0),
                h: (sh as u32).min(ih - y0),
            }
        }
        None => Region {
            x: 0,
            y: 0,
            w: iw,
            h: ih,
        },
    };
    (region.w > 0 && region.h > 0).then_some(region)
}

impl Drop for Packs {
    /// The client is closing: what packs saved is written.
    fn drop(&mut self) {
        self.flush_saved();
    }
}

/// A widget's accent when the pack gives none.
const WIDGET_ACCENT: [f32; 4] = [0.45, 0.65, 1.0, 1.0];

/// How wide each character of the HUD font is, in HUD units: what a pack's
/// `ui.text_width` measures with.
pub const GLYPH_WIDTH: f32 = 8.0;

/// The font row a pack's colour name is drawn in.
fn font_row(c: Option<Color>) -> u32 {
    match c.unwrap_or(Color::White) {
        Color::White => color::WHITE,
        Color::Yellow => color::YELLOW,
        Color::Green => color::GREEN,
        Color::Blue => color::BLUE,
        Color::Red => color::RED,
    }
}

/// A pack's colour name for shapes: the player's text palette when one is
/// set, otherwise colours close to the font's own rows.
fn rgba(ui: &Canvas, c: Option<Color>) -> [f32; 4] {
    if let Some(t) = ui.tints {
        return t[(font_row(c) % 8) as usize];
    }
    match c.unwrap_or(Color::White) {
        Color::White => [1.0, 1.0, 1.0, 1.0],
        Color::Yellow => [1.0, 0.89, 0.3, 1.0],
        Color::Green => [0.42, 0.9, 0.42, 1.0],
        Color::Blue => [0.55, 0.72, 1.0, 1.0],
        Color::Red => [1.0, 0.32, 0.32, 1.0],
    }
}

/// A one-unit line from `a` to `b` as rectangles `(x, y, w, h)`: the part
/// inside a `view` (width, height) with a unit of margin, stepped along its
/// longer axis, with steps on the same row or column joined.
fn line_runs(a: (f32, f32), b: (f32, f32), view: (f32, f32)) -> Vec<(f32, f32, f32, f32)> {
    let finite = [a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite());
    if !finite {
        return Vec::new();
    }
    // Liang-Barsky: the part of the segment inside the view, in f64 so a
    // very long line is cut exactly.
    let (a, b, view) = (
        (a.0 as f64, a.1 as f64),
        (b.0 as f64, b.1 as f64),
        (view.0 as f64, view.1 as f64),
    );
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a.0 + 1.0),
        (dx, view.0 + 1.0 - a.0),
        (-dy, a.1 + 1.0),
        (dy, view.1 + 1.0 - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return Vec::new();
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    if t0 > t1 {
        return Vec::new();
    }
    let (ax, ay) = (a.0 + dx * t0, a.1 + dy * t0);
    let (bx, by) = (a.0 + dx * t1, a.1 + dy * t1);
    let (dx, dy) = (bx - ax, by - ay);
    let steps = dx.abs().max(dy.abs()).round().max(1.0) as usize;
    let mut runs: Vec<(f32, f32, f32, f32)> = Vec::new();
    let along_x = dx.abs() >= dy.abs();
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let (x, y) = ((ax + dx * t).floor() as f32, (ay + dy * t).floor() as f32);
        match runs.last_mut() {
            Some(r) if along_x && r.1 == y && (x == r.0 + r.2 || x + 1.0 == r.0) => {
                r.0 = r.0.min(x);
                r.2 += 1.0;
            }
            Some(r) if !along_x && r.0 == x && (y == r.1 + r.3 || y + 1.0 == r.1) => {
                r.1 = r.1.min(y);
                r.3 += 1.0;
            }
            Some(r) if r.0 == x && r.1 == y => {}
            _ => runs.push((x, y, 1.0, 1.0)),
        }
    }
    runs
}

/// What a pack cost over a stretch of time, for [`Packs::take_stats`].
#[derive(Debug, Default)]
struct Tally {
    sounds: u32,
    /// Music started or stopped.
    music: u32,
    errors: u32,
    overruns: u32,
    /// The most area drawn in one frame, in screens.
    area: f64,
}

impl Running {
    /// Why the script is not running, in the words the player is told.
    fn why_stopped(&self) -> String {
        match self.script.disabled() {
            Some(f) if f.class == ErrorClass::Budget => "it used too much time".to_string(),
            Some(f) if f.class == ErrorClass::Memory => "it used too much memory".to_string(),
            Some(f) => format!("its script failed ({}: {})", f.class, f.message),
            None => "it stopped".to_string(),
        }
    }

    /// Turns a call's outcome into requests: sends, sounds, script log lines,
    /// errors and, once, why the pack stopped.
    fn take(&mut self, o: &Outcome, now: u64, out: &mut Vec<Request>, console: &mut Console) {
        self.redraw = [true; pack_fx::LAYERS];
        let failed_hard = matches!(o.error(), Some(ErrorClass::Budget | ErrorClass::Memory));
        for e in &o.effects {
            match e {
                Effect::Print(line) => {
                    log::info!("[{}] {line}", self.pack_id);
                    console.print(&self.name, line, now);
                }
                // What a call asked for before it ran out of budget or memory
                // is dropped: a runaway call does nothing.
                Effect::Send { pack_idx, payload } if !failed_hard => out.push(Request::Send {
                    pack_idx: *pack_idx,
                    payload: payload.clone(),
                }),
                Effect::Sound {
                    asset,
                    volume,
                    pos,
                    opts,
                } if !failed_hard && !self.muted => {
                    self.tally.sounds += 1;
                    self.last_sound = Some(asset.clone());
                    out.push(Request::Sound {
                        pack: self.pack_id.clone(),
                        key: sound_key(&self.pack_id, self.generation, asset),
                        data: self.files.get(asset).cloned().unwrap_or_default(),
                        volume: *volume as f32,
                        at: pos.map(|(x, y)| (x as f32, y as f32)),
                        pitch: opts.as_ref().map_or(1.0, |o| o.pitch as f32),
                        name: opts.as_ref().and_then(|o| o.key.clone()),
                        ogg: is_ogg(asset, self.api2),
                        looped: false,
                    })
                }
                Effect::StopSound(name) if !failed_hard => out.push(Request::StopSound {
                    pack: self.pack_id.clone(),
                    name: name.clone(),
                }),
                // A muted pack starts no music, but may stop its own.
                Effect::Music(m) if !failed_hard && (!self.muted || m.asset.is_none()) => {
                    self.tally.music += 1;
                    out.push(Request::Music {
                        pack: self.pack_id.clone(),
                        track: m.asset.as_ref().map(|a| Track {
                            data: self.files.get(a).cloned().unwrap_or_default(),
                            ogg: is_ogg(a, self.api2),
                            volume: m.volume as f32,
                            looped: m.looped,
                            fade: m.fade as f32,
                            crossfade: m.crossfade as f32,
                        }),
                        fade: m.fade as f32,
                    });
                }
                Effect::Burst(b) if !failed_hard => self.fx.burst(b),
                Effect::ChatInput(text) if !failed_hard => {
                    out.push(Request::ChatInput(text.clone()));
                }
                // Sent even after a hard failure: the pack waits for an
                // answer, and the zone's is the one it gets.
                Effect::Configure { changes, .. } => out.push(Request::Configure {
                    pack_idx: self.api.pack_idx(),
                    changes: changes
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone().unwrap_or_default()))
                        .collect(),
                }),
                _ => {}
            }
        }
        if let Err(f) = &o.result
            && f.class != ErrorClass::Disabled
        {
            if matches!(f.class, ErrorClass::Budget | ErrorClass::Memory) {
                self.tally.overruns += 1;
            } else {
                self.tally.errors += 1;
            }
            log::warn!("[{}] {}: {}", self.pack_id, f.class, f.message);
            console.push(
                &self.name,
                &format!("{}: {}", f.class, f.message),
                true,
                now,
            );
        }
        if !self.script.is_running() && !self.told_disabled {
            self.told_disabled = true;
            out.push(Request::StopAudio {
                pack: self.pack_id.clone(),
            });
            let why = self.why_stopped();
            out.push(Request::Message {
                text: format!("Pack {} stopped: {why}. You fly on without it.", self.name),
                color: color::RED,
            });
        }
    }
}

/// A build without Lua (the `scripts` feature off, as in the browser): a
/// pack's script does not run, and the player is told why.
#[cfg(all(test, not(feature = "scripts")))]
mod without_scripts {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{Packs, Request};

    #[test]
    fn a_pack_script_says_scripts_are_not_available() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        pack.files = BTreeMap::from([(
            "scripts/main.lua".to_string(),
            b"function on_tick() end".to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        let mut packs = Packs::default();
        let out = packs.start(&pack, 0, BTreeSet::new());
        let said: Vec<&str> = out
            .iter()
            .filter_map(|r| match r {
                Request::Message { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            said.iter()
                .any(|t| t.contains("scripts are not available in this build")),
            "{said:?}"
        );
        assert!(!packs.any_running(&pack.manifest.pack_id));
    }
}

#[cfg(test)]
mod src_tests {
    use super::src_region;
    use crate::gfx::Region;

    #[test]
    fn src_is_clipped_to_the_image_and_draws_nothing_outside_it() {
        let r = |x, y, w, h| Some(Region { x, y, w, h });
        assert_eq!(src_region(None, 64, 32), r(0, 0, 64, 32));
        assert_eq!(
            src_region(Some([16.0, 8.0, 16.0, 16.0]), 64, 32),
            r(16, 8, 16, 16)
        );
        assert_eq!(
            src_region(Some([48.0, 24.0, 64.0, 64.0]), 64, 32),
            r(48, 24, 16, 8)
        );
        assert_eq!(
            src_region(Some([64.0, 0.0, 8.0, 8.0]), 64, 32),
            None,
            "x at the width"
        );
        assert_eq!(
            src_region(Some([500.0, 0.0, 8.0, 8.0]), 64, 32),
            None,
            "x past it"
        );
        assert_eq!(
            src_region(Some([0.0, 32.0, 8.0, 8.0]), 64, 32),
            None,
            "y at the height"
        );
    }
}

// These run pack scripts, so they need the engine.
#[cfg(all(test, feature = "scripts"))]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use oss_proto::ext::cues::{Cue, CueKind, CueOp};
    use oss_sandbox::client::{PackSettings, Screen};
    use oss_sandbox::{DrawOp, Layer};
    use oss_session::pack::{Manifest, Pack};
    use oss_sim::{ArenaSettings, ShipInput, TileMap, World};

    use super::{MAX_KEPT, MAX_STORED, Packs, Request, Shown, Store, always_reserved};
    use oss_session::store::{BlobStore, MemoryStore};
    use std::sync::Arc;

    const SCREEN: Screen = Screen::new(640.0, 480.0, 1.0);

    /// The key table's default bindings that matter here: F3 fires rockets.
    fn reserved() -> BTreeSet<String> {
        let mut keys = always_reserved();
        for k in [
            "F2", "F3", "F4", "F5", "F6", "F7", "F11", "F12", "Up", "Down", "Left", "Right",
            "Insert", "Delete", "Home", "End", "PgUp", "PgDn",
        ] {
            keys.insert(k.to_string());
        }
        keys
    }

    fn example() -> Pack {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        oss_session::pack::load_local(&dir).expect("the example pack loads")
    }

    fn script_pack(source: &str) -> Pack {
        let mut pack = example();
        pack.manifest = Manifest {
            pack_id: "test.script".into(),
            name: "Test".into(),
            ..pack.manifest
        };
        pack.files = BTreeMap::from([("scripts/main.lua".to_string(), source.as_bytes().to_vec())]);
        pack.entry = Some("scripts/main.lua".into());
        pack
    }

    /// A click is input a pack may answer by capturing the keys: with text
    /// on the chat line the capture is refused there too, and with the line
    /// empty it is the pack's.
    #[test]
    fn a_click_cannot_take_the_letters_from_a_message_being_written() {
        let mut packs = on_test_clock();
        packs.start(
            &script_pack(
                "function on_ui_event(ev)
                   if ev.kind == 'click' then
                     print('captured ' .. tostring(oss.capture_keys()))
                   end
                 end",
            ),
            3,
            BTreeSet::new(),
        );
        let said = |packs: &Packs| packs.console_text().last().cloned().unwrap_or_default();
        let r = super::Rect::new(0.0, 0.0, 10.0, 10.0);
        packs.list[0].buttons = vec![(r, "b".to_string())];
        packs.set_chat_open(true);
        assert!(packs.click(1.0, 1.0).0);
        assert!(said(&packs).ends_with("captured false"), "{}", said(&packs));
        assert!(!packs.capture_held());

        packs.list[0].buttons = vec![(r, "b".to_string())];
        packs.set_chat_open(false);
        assert!(packs.click(1.0, 1.0).0);
        assert!(said(&packs).ends_with("captured true"), "{}", said(&packs));
        assert!(packs.capture_held());
    }

    fn messages(out: &[Request]) -> Vec<String> {
        out.iter()
            .filter_map(|r| {
                if let Request::Message { text, .. } = r {
                    Some(text.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    /// `--sandbox --pack examples/voice-menu`: the script binds a free key
    /// (F3 is the game's), and that key opens the Voice menu it draws.
    #[test]
    fn the_example_pack_opens_the_voice_menu_from_lua() {
        let mut packs = Packs::default();
        let out = packs.start(&example(), 9, reserved());
        let said = messages(&out);
        assert!(packs.is_running("example.voice-menu"), "{said:?}");
        // No key hint (oss-client#423): F8 opening the menu below shows
        // which key it bound.
        let console = packs.console_text();
        assert!(!console.iter().any(|m| m.contains("press")), "{console:?}");
        assert!(!packs.is_console_visible(), "nothing at the top");
        assert!(!packs.key("F3", true).0, "F3 stays the game's");

        packs.draw_hooks(Layer::Hud, SCREEN);
        assert!(packs.list[0].hud.is_empty(), "closed until the key");
        assert!(packs.key("F8", true).0);
        packs.draw_hooks(Layer::Hud, SCREEN);
        let hud = &packs.list[0].hud;
        assert!(matches!(&hud[0], DrawOp::Panel { title: Some(t), .. } if t == "Voice"));
        assert_eq!(
            hud.iter()
                .filter(|op| matches!(op, DrawOp::Button { .. }))
                .count(),
            3
        );

        // A digit while the panel is up asks for that clip on the pack's index.
        let (taken, out) = packs.digit('2');
        assert!(taken);
        assert_eq!(
            out,
            [Request::Send {
                pack_idx: 9,
                payload: vec![0x01, 0x02]
            }]
        );
        // The zone's PLAY plays the pack's own sound.
        let out = packs.ext(9, &[0x02, 0x03]);
        assert!(
            matches!(&out[..], [Request::Sound { key, data, .. }] if key == "pack:example.voice-menu:0:sounds/clip3.wav" && !data.is_empty())
        );
        // DATA for another index is not this pack's.
        assert!(packs.ext(8, &[0x02, 0x01]).is_empty());
    }

    /// `HUD_STATE`, the game-hud page's worked example: six minutes left,
    /// running, counting down.
    const HUD_STATE: &str = "01020300407e05000316436170747572652074686520656e656d7920666c616702010002000000000001000000";
    /// `HUD_TIMER` `set` of "wave", the page's worked example.
    const HUD_TIMER: &str =
        "0e010477617665e0930400e093040001010000300000ffc83cffff094e6578742077617665";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// An API 2 pack `id`, with `game_hud` as its manifest gives it.
    fn game_hud_pack(id: &str, game_hud: Option<[u32; 3]>) -> Pack {
        let mut pack = script_pack("function on_load() end");
        pack.manifest.pack_id = id.into();
        pack.manifest.api_version = 2;
        pack.manifest.game_hud = game_hud;
        pack
    }

    /// The clock and timers pack `id` reads now, as `oss.game_clock()` and
    /// `oss.arena_timers()` give them: (seconds, running), and the timers' ids.
    fn reads(packs: &Packs, id: &str, now: u64) -> (Option<(f64, bool)>, Vec<String>) {
        let p = packs
            .list
            .iter()
            .find(|p| p.pack_id == id)
            .expect("started");
        let mut held = None;
        p.api.update(|s| held = Some(s.game_clock.clone()));
        let held = held.unwrap();
        (
            held.clock(now).map(|c| (c.seconds, c.running)),
            held.timers(now).into_iter().map(|t| t.id).collect(),
        )
    }

    /// lua-client-api 0.24.0, "The game clock": the client reads the clock
    /// from a running game HUD pack's `DATA` and every pack reads it, those
    /// that start later too. Another pack's `DATA` is not read, and
    /// `HUD_TIMER` only from a pack with game_hud 0.4.0 or later.
    #[test]
    fn every_pack_reads_the_clock_from_the_game_hud_pack_s_data() {
        let mut packs = Packs::default();
        packs.test_now = Some(1_000);
        packs.start(
            &game_hud_pack("test.game-hud", Some([0, 4, 0])),
            5,
            reserved(),
        );
        packs.start(&game_hud_pack("test.other", None), 6, reserved());
        packs.start(
            &game_hud_pack("test.old-hud", Some([0, 3, 0])),
            7,
            reserved(),
        );
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));

        // DATA for a pack without game_hud is its own: nothing is read.
        packs.ext(6, &hex(HUD_STATE));
        packs.ext(6, &hex(HUD_TIMER));
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));
        // A 0.3 game HUD pack: its HUD_STATE is read, its HUD_TIMER not.
        packs.ext(7, &hex(HUD_TIMER));
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));
        packs.ext(7, &hex(HUD_STATE));
        assert_eq!(reads(&packs, "test.other", 1_000).0, Some((360.0, true)));

        // The 0.4 pack's messages: every pack reads them, moving with host
        // time.
        packs.test_now = Some(2_000);
        packs.ext(5, &hex(HUD_STATE));
        packs.ext(5, &hex(HUD_TIMER));
        let wave = vec!["wave".to_string()];
        for id in ["test.game-hud", "test.other", "test.old-hud"] {
            assert_eq!(
                reads(&packs, id, 3_000),
                (Some((359.0, true)), wave.clone()),
                "{id}"
            );
        }
        // A pack that starts now reads what is held.
        packs.start(&game_hud_pack("test.late", None), 8, reserved());
        assert_eq!(
            reads(&packs, "test.late", 3_000),
            (Some((359.0, true)), wave.clone())
        );
        // The clock goes after 15 s without a HUD_STATE; the timer stays.
        assert_eq!(reads(&packs, "test.late", 16_999).0, Some((345.001, true)));
        assert_eq!(reads(&packs, "test.late", 17_000), (None, wave));
    }

    /// lua-client-api 0.24.1: a game HUD pack turned off (or unloaded with
    /// the rest) takes its clock and its timers with it, but a reload keeps
    /// them; leaving the arena drops everything; a HUD_STATE for a pack that
    /// stopped, once it runs again, counts as before.
    #[test]
    fn the_clock_goes_when_its_pack_stops_or_the_player_leaves() {
        let mut packs = Packs::default();
        packs.test_now = Some(1_000);
        let hud = game_hud_pack("test.game-hud", Some([0, 4, 0]));
        packs.start(&hud, 5, reserved());
        packs.start(&game_hud_pack("test.other", None), 6, reserved());
        packs.ext(5, &hex(HUD_STATE));
        packs.ext(5, &hex(HUD_TIMER));
        let held = (Some((360.0, true)), vec!["wave".to_string()]);
        assert_eq!(reads(&packs, "test.other", 1_000), held);

        // A reload is not a stop.
        packs.reload(&hud);
        assert_eq!(reads(&packs, "test.other", 1_000), held);
        assert_eq!(reads(&packs, "test.game-hud", 1_000), held);
        // And the reloaded pack's DATA is still read.
        packs.test_now = Some(1_500);
        packs.ext(5, &hex(HUD_STATE));
        assert_eq!(reads(&packs, "test.other", 1_500).0, Some((360.0, true)));
        packs.test_now = Some(1_000);

        // Turned off: both go, for every pack.
        packs.stop("test.game-hud");
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));
        // Running again, its next HUD_STATE counts.
        packs.start(&hud, 5, reserved());
        packs.ext(5, &hex(HUD_STATE));
        assert_eq!(reads(&packs, "test.other", 1_000).0, Some((360.0, true)));

        // Leaving the arena drops the clock and the timers.
        packs.ext(5, &hex(HUD_TIMER));
        packs.arena(Some("Arena One"));
        assert_eq!(
            reads(&packs, "test.other", 1_000),
            held,
            "entering keeps them"
        );
        packs.arena(None);
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));

        // Unloading every pack (leaving the zone) stops the game HUD pack
        // too: a pack started after reads nothing.
        packs.ext(5, &hex(HUD_STATE));
        packs.ext(5, &hex(HUD_TIMER));
        packs.unload_all();
        packs.start(&game_hud_pack("test.next", None), 6, reserved());
        assert_eq!(reads(&packs, "test.next", 1_000), (None, vec![]));
    }

    /// lua-client-api 0.24.1: a game HUD pack the sandbox disables (its
    /// third overrun) is disabled too, so its clock and timers go, whether
    /// its own `on_ext` overran just after its DATA was read or another
    /// hook did.
    #[test]
    fn the_clock_goes_when_the_sandbox_disables_its_pack() {
        // Its own on_ext overruns: the DATA is read, then the pack is
        // disabled by the third one.
        let mut packs = Packs::default();
        packs.test_now = Some(1_000);
        let mut spin = game_hud_pack("test.game-hud", Some([0, 4, 0]));
        spin.files.insert(
            "scripts/main.lua".into(),
            b"function on_ext(data) while true do end end".to_vec(),
        );
        packs.start(&spin, 5, reserved());
        packs.start(&game_hud_pack("test.other", None), 6, reserved());
        packs.ext(5, &hex(HUD_TIMER));
        packs.ext(5, &hex(HUD_STATE));
        assert!(packs.is_running("test.game-hud"), "two overruns so far");
        let held = (Some((360.0, true)), vec!["wave".to_string()]);
        assert_eq!(reads(&packs, "test.other", 1_000), held);
        packs.ext(5, &hex(HUD_STATE));
        assert!(!packs.is_running("test.game-hud"), "the third disables it");
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));
        // A reload runs it again, and its DATA counts again.
        let fixed = game_hud_pack("test.game-hud", Some([0, 4, 0]));
        packs.reload(&fixed);
        packs.ext(5, &hex(HUD_STATE));
        assert_eq!(reads(&packs, "test.other", 1_000).0, Some((360.0, true)));
        // Reloaded as the overrunning version and disabled again, it drops
        // its clock again.
        packs.reload(&spin);
        assert!(packs.is_running("test.game-hud"));
        for _ in 0..5 {
            packs.ext(5, &hex(HUD_STATE));
            if !packs.is_running("test.game-hud") {
                break;
            }
            assert_eq!(reads(&packs, "test.other", 1_000).0, Some((360.0, true)));
        }
        assert!(!packs.is_running("test.game-hud"), "disabled again");
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));

        // Another hook overruns (on_tick here): the clock goes with the
        // tick that disables it.
        let mut packs = Packs::default();
        packs.test_now = Some(1_000);
        let mut spin = game_hud_pack("test.game-hud", Some([0, 4, 0]));
        spin.files.insert(
            "scripts/main.lua".into(),
            b"function on_tick(dt) while true do end end".to_vec(),
        );
        packs.start(&spin, 5, reserved());
        packs.start(&game_hud_pack("test.other", None), 6, reserved());
        packs.ext(5, &hex(HUD_STATE));
        packs.ext(5, &hex(HUD_TIMER));
        assert_eq!(reads(&packs, "test.other", 1_000), held);
        for _ in 0..10 {
            packs.tick(0.5, None, &[], Shown::default(), None, &reserved());
            if !packs.is_running("test.game-hud") {
                break;
            }
            assert_eq!(reads(&packs, "test.other", 1_000), held, "still running");
        }
        assert!(!packs.is_running("test.game-hud"), "disabled");
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));

        // A draw hook overruns (an API 1 pack's hooks are due every tick):
        // the clock goes with the draw that disables it.
        let mut packs = Packs::default();
        packs.test_now = Some(1_000);
        let mut spin = game_hud_pack("test.game-hud", Some([0, 4, 0]));
        spin.manifest.api_version = 1;
        spin.files.insert(
            "scripts/main.lua".into(),
            b"function on_draw_hud(ui) while true do end end".to_vec(),
        );
        packs.start(&spin, 5, reserved());
        packs.start(&game_hud_pack("test.other", None), 6, reserved());
        packs.ext(5, &hex(HUD_STATE));
        packs.ext(5, &hex(HUD_TIMER));
        for _ in 0..10 {
            packs.tick(0.5, None, &[], Shown::default(), None, &reserved());
            assert_eq!(reads(&packs, "test.other", 1_000), held, "still running");
            packs.draw_hooks(Layer::Hud, SCREEN);
            if !packs.is_running("test.game-hud") {
                break;
            }
        }
        assert!(!packs.is_running("test.game-hud"), "disabled");
        assert_eq!(reads(&packs, "test.other", 1_000), (None, vec![]));
    }

    /// The Packs menu's switches: a muted pack plays nothing until unmuted,
    /// and a pack turned off is gone, without the "stopped" message that a
    /// script stopping by itself gets.
    #[test]
    fn a_pack_can_be_muted_and_turned_off() {
        let mut packs = Packs::default();
        packs.start(&example(), 9, reserved());
        packs.set_muted("example.voice-menu", true);
        assert!(packs.ext(9, &[0x02, 0x03]).is_empty(), "muted");
        packs.set_muted("example.voice-menu", false);
        assert!(matches!(
            &packs.ext(9, &[0x02, 0x03])[..],
            [Request::Sound { .. }]
        ));
        assert_eq!(packs.stopped().count(), 0);

        let out = packs.stop("example.voice-menu");
        assert!(
            !messages(&out).iter().any(|m| m.contains("stopped")),
            "{out:?}"
        );
        assert!(!packs.has("example.voice-menu"));
        assert!(packs.ext(9, &[0x02, 0x03]).is_empty(), "off");
        assert!(packs.stop("example.voice-menu").is_empty(), "already off");

        // Muted before it starts: silent from its first call. Unmuted, the
        // same pack plays on load, so the silence is the mute's.
        let mut noisy = script_pack("oss.sound('sounds/x.wav')");
        noisy.files.insert("sounds/x.wav".into(), vec![0; 64]);
        let plays = |out: &[Request]| out.iter().any(|r| matches!(r, Request::Sound { .. }));
        assert!(plays(&packs.start(&noisy, 2, reserved())));
        packs.set_muted("test.script", true);
        let out = packs.start(&noisy, 2, reserved());
        assert!(!plays(&out), "{out:?}");
        assert!(packs.any_running("test.script"));
    }

    fn cue(op: CueOp, kind: CueKind, name: &str) -> Cue {
        Cue {
            version: 0,
            op,
            kind,
            name: name.into(),
        }
    }

    /// A pack of sounds alone, with no script.
    fn sound_pack() -> Pack {
        let mut pack = example();
        pack.manifest = Manifest {
            pack_id: "test.sounds".into(),
            name: "Sounds".into(),
            ..pack.manifest
        };
        pack.files = BTreeMap::from([
            ("sounds/hum.wav".to_string(), vec![1; 64]),
            ("sounds/boss.ogg".to_string(), vec![2; 64]),
        ]);
        pack.entry = None;
        pack
    }

    /// A pack with no script plays the zone's cues on its own `pack_idx`
    /// only, and stops playing when the player leaves the arena or turns it
    /// off; a cue for a pack not started is dropped.
    #[test]
    fn a_pack_with_no_script_plays_its_cues_until_it_stops() {
        let mut packs = Packs::default();
        let loop_hum = cue(CueOp::Loop, CueKind::Sound, "hum");
        assert!(packs.cue(5, &loop_hum, true).is_empty(), "not started yet");
        assert!(packs.start(&sound_pack(), 5, reserved()).is_empty());
        let out = packs.cue(5, &loop_hum, true);
        assert!(
            matches!(&out[..], [Request::Sound { pack, name: Some(n), looped: true, ogg: false, data, .. }]
                if pack == "test.sounds" && n == "hum" && data.len() == 64),
            "{out:?}"
        );
        assert!(
            packs.cue(6, &loop_hum, true).is_empty(),
            "another pack's index"
        );
        let out = packs.cue(5, &cue(CueOp::Loop, CueKind::Music, "boss"), true);
        assert!(
            matches!(&out[..], [Request::Music { track: Some(t), .. }] if t.looped && t.ogg),
            "{out:?}"
        );
        // started again: the old one's audio stops, its decoded sounds go
        let out = packs.start(&sound_pack(), 5, reserved());
        assert!(
            matches!(&out[..], [Request::StopAudio { pack }] if pack == "test.sounds"),
            "{out:?}"
        );

        let out = packs.arena(None);
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::StopAudio { pack } if pack == "test.sounds")),
            "its loops end as the player leaves: {out:?}"
        );
        let out = packs.stop("test.sounds");
        assert!(
            matches!(&out[..], [Request::StopAudio { pack }] if pack == "test.sounds"),
            "{out:?}"
        );
        assert!(packs.cue(5, &loop_hum, true).is_empty(), "off: dropped");
    }

    /// #674 review: muting a pack with no script queues its stop, and one
    /// that starts again with a script stops what its cues played; either
    /// way it is still the pack on its index.
    #[test]
    fn a_pack_with_no_script_stops_on_a_mute_or_a_start_with_a_script() {
        let mut packs = Packs::default();
        packs.start(&sound_pack(), 5, reserved());
        assert!(packs.has("test.sounds") && packs.has_on("test.sounds", 5));
        packs.set_muted("test.sounds", true);
        let out = packs.take_silenced();
        assert!(
            matches!(&out[..], [Request::StopAudio { pack }] if pack == "test.sounds"),
            "{out:?}"
        );
        packs.set_muted("test.sounds", false);
        // a missing name is kept until the packs unload
        assert!(
            packs
                .cue(5, &cue(CueOp::Play, CueKind::Sound, "none"), true)
                .is_empty()
        );
        assert_eq!(packs.cue_unknown.len(), 1);
        packs.unload_all();
        assert!(packs.cue_unknown.is_empty());
        packs.start(&sound_pack(), 5, reserved());

        let mut scripted = sound_pack();
        scripted
            .files
            .insert("scripts/main.lua".into(), b"-- nothing".to_vec());
        scripted.entry = Some("scripts/main.lua".into());
        let out = packs.start(&scripted, 5, reserved());
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::StopAudio { pack } if pack == "test.sounds")),
            "{out:?}"
        );
        assert_eq!(packs.quiet_on("test.sounds"), None);
        assert!(packs.has_on("test.sounds", 5));
    }

    /// A pack with no script keeps its own limits: 8 sound starts a second.
    #[test]
    fn a_pack_with_no_script_keeps_the_sound_limits() {
        let mut packs = Packs::default();
        packs.test_now = Some(1_000);
        packs.start(&sound_pack(), 5, reserved());
        let play = cue(CueOp::Play, CueKind::Sound, "hum");
        let started = (0..9)
            .filter(|_| !packs.cue(5, &play, true).is_empty())
            .count();
        assert_eq!(started, 8);
        packs.test_now = Some(2_000);
        assert!(!packs.cue(5, &play, true).is_empty(), "a new second");
    }

    /// A pack with a script counts the zone's cues with its own `oss.sound`
    /// and `oss.music` calls; one whose script stopped plays none.
    #[test]
    fn cues_share_a_running_pack_s_limits_with_its_script() {
        let mut packs = Packs::default();
        packs.test_now = Some(1_000);
        let mut pack = script_pack(
            "for i = 1, 5 do oss.sound('sounds/hum.wav') end
oss.music('sounds/boss.ogg')",
        );
        pack.manifest.api_version = 2;
        pack.files.insert("sounds/hum.wav".into(), vec![1; 64]);
        pack.files.insert("sounds/boss.ogg".into(), vec![2; 64]);
        let out = packs.start(&pack, 3, reserved());
        let sounds = out
            .iter()
            .filter(|r| matches!(r, Request::Sound { .. }))
            .count();
        assert_eq!(sounds, 5, "{out:?}");
        let play = cue(CueOp::Play, CueKind::Sound, "hum");
        let started = (0..4)
            .filter(|_| !packs.cue(3, &play, true).is_empty())
            .count();
        assert_eq!(started, 3, "8 a second, the script's 5 included");
        let music = cue(CueOp::Loop, CueKind::Music, "boss");
        assert!(!packs.cue(3, &music, true).is_empty());
        assert!(packs.cue(3, &music, true).is_empty(), "2 changes a second");

        let mut failed = script_pack("error('no')");
        failed.manifest.pack_id = "test.failed".into();
        failed.files.insert("sounds/hum.wav".into(), vec![1; 64]);
        packs.start(&failed, 4, reserved());
        assert!(packs.cue(4, &play, true).is_empty(), "its script stopped");
    }

    /// Muting a pack stops what it plays, its looping music too, and a
    /// muted pack may still stop its own music, though it starts none.
    /// Only an API 2 pack's `.ogg` file is decoded as Ogg Vorbis.
    #[test]
    fn muting_a_pack_stops_its_music() {
        let mut packs = Packs::default();
        let mut pack = script_pack(
            "local n = 0
function on_tick()
  n = n + 1
  if n == 1 then oss.music('sounds/m.ogg', { loop = true }) end
  if n == 2 then oss.music(nil) end
  if n == 3 then oss.music('sounds/m.ogg') end
end",
        );
        pack.manifest.api_version = 2;
        pack.files.insert("sounds/m.ogg".into(), vec![0; 64]);
        packs.start(&pack, 0, reserved());
        let tick =
            |packs: &mut Packs| packs.tick(1.0, None, &[], Shown::default(), None, &reserved());
        let out = tick(&mut packs);
        assert!(
            matches!(&out[..], [Request::Music { track: Some(t), .. }] if t.ogg && t.looped),
            "{out:?}"
        );
        packs.set_muted("test.script", true);
        let out = tick(&mut packs);
        assert!(
            matches!(&out[..], [Request::StopAudio { pack }, Request::Music { track: None, .. }] if pack == "test.script"),
            "{out:?}"
        );
        assert!(tick(&mut packs).is_empty(), "a muted pack starts no music");
        packs.set_muted("test.script", false);
        packs.set_muted("test.script", true);
        packs.set_muted("test.script", false);
        assert!(
            !tick(&mut packs)
                .iter()
                .any(|r| matches!(r, Request::StopAudio { .. })),
            "muted and unmuted between ticks: nothing stops"
        );

        packs.set_muted("test.script", false);
        let mut api1 = script_pack("oss.sound('sounds/x.ogg')");
        api1.files.insert("sounds/x.ogg".into(), vec![0; 64]);
        let out = packs.start(&api1, 1, reserved());
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::Sound { ogg: false, .. })),
            "{out:?}"
        );
    }

    /// A script that loops forever is stopped after three overruns and says
    /// so; the ship flies the whole time.
    #[test]
    fn a_runaway_script_is_stopped_while_the_ship_flies() {
        let (map, _) = TileMap::from_entries(std::iter::empty());
        let mut world = World::new(map, ArenaSettings::sandbox(), 1);
        world.add_ship(0, 0, 0);
        let start = world.ships[0].pos;
        let thrust = [ShipInput {
            forward: true,
            ..Default::default()
        }];

        let mut packs = Packs::default();
        packs.start(
            &script_pack("function on_tick() oss.send('x') while true do end end"),
            2,
            reserved(),
        );
        let mut said = Vec::new();
        let mut sends = 0;
        for _ in 0..10 {
            let out = packs.tick(0.01, None, &[], Shown::default(), None, &reserved());
            sends += out
                .iter()
                .filter(|r| matches!(r, Request::Send { .. }))
                .count();
            said.extend(messages(&out));
            for _ in 0..4 {
                world.step(&thrust);
            }
        }
        assert!(!packs.any(), "the pack is disabled");
        assert_eq!(sends, 0, "a call that overran sends nothing");
        assert!(
            said.iter()
                .any(|m| m.contains("Pack Test stopped") && m.contains("too much time")),
            "{said:?}"
        );
        assert_ne!(world.ships[0].pos, start, "the ship kept flying");
        assert!(world.ships[0].is_alive());
        // The Packs menu reads why.
        let stopped: Vec<_> = packs.stopped().collect();
        assert_eq!(
            stopped,
            [("test.script", "it used too much time".to_string())]
        );
    }

    /// Every send carries the index the host gave the pack, whatever the
    /// script passes.
    #[test]
    fn a_pack_cannot_send_as_another_pack() {
        let mut packs = Packs::default();
        let out = packs.start(
            &script_pack("function on_load() oss.send('a', 1) oss.send('b', { pack_idx = 2 }) end"),
            4,
            reserved(),
        );
        let sends: Vec<u16> = out
            .iter()
            .filter_map(|r| {
                if let Request::Send { pack_idx, .. } = r {
                    Some(*pack_idx)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(sends, [4, 4]);
    }

    /// Keys the game uses or that type are refused; a free one binds.
    #[test]
    fn packs_cannot_take_flying_firing_or_chat_keys() {
        let mut packs = Packs::default();
        let src = "function on_load() local t = {} for _, k in ipairs({'Up', 'Ctrl', 'F3', 'Enter', 'A', '1', 'F9'}) do t[#t + 1] = tostring(oss.bind_key(k)) end print(table.concat(t, ',')) end";
        packs.start(&script_pack(src), 1, reserved());
        let said = packs.console_text();
        assert!(
            said.iter()
                .any(|m| m.ends_with("false,false,false,false,false,false,true")),
            "{said:?}"
        );
    }

    /// The text a pack's HUD layer drew.
    fn hud_text(packs: &mut Packs) -> Vec<String> {
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs.list[0]
            .hud
            .iter()
            .filter_map(|op| match op {
                DrawOp::Panel { title: Some(t), .. } => Some(t.clone()),
                DrawOp::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    const MENU: &str =
        "function on_draw_hud(ui) ui.panel(10, 10, 100, 40, { title = 'TITLE' }) end";

    /// Edit the script, reload: the menu text changes, with no reconnect.
    #[test]
    fn a_reload_changes_the_menu_text() {
        let mut packs = Packs::default();
        packs.start(&script_pack(&MENU.replace("TITLE", "Voice")), 3, reserved());
        assert_eq!(hud_text(&mut packs), ["Voice"]);

        let out = packs.reload(&script_pack(&MENU.replace("TITLE", "Voices")));
        assert!(messages(&out).is_empty(), "{:?}", messages(&out));
        assert_eq!(hud_text(&mut packs), ["Voices"]);
        assert!(
            packs.console_text().iter().any(|l| l.contains("reloaded")),
            "{:?}",
            packs.console_text()
        );
        // The pack keeps its index; its sounds get a fresh cache key.
        assert_eq!(packs.list[0].api.pack_idx(), 3);
        assert_eq!(packs.list[0].generation, 1);
    }

    /// The preview's quiet reload swaps the new version in and tells the
    /// console nothing; a failed one still says why.
    #[test]
    fn a_quiet_reload_tells_the_console_nothing_unless_it_fails() {
        let mut packs = Packs::default();
        packs.start(&script_pack(&MENU.replace("TITLE", "Voice")), 3, reserved());
        packs.reload_quiet(&script_pack(&MENU.replace("TITLE", "Voices")));
        assert_eq!(hud_text(&mut packs), ["Voices"]);
        assert!(
            packs.console_text().is_empty(),
            "{:?}",
            packs.console_text()
        );
        assert!(!packs.is_console_visible());
        assert_eq!(packs.list[0].generation, 1);

        let broken = format!("{}\nfunction oops(", MENU.replace("TITLE", "Broken"));
        packs.reload_quiet(&script_pack(&broken));
        assert_eq!(hud_text(&mut packs), ["Voices"]);
        let console = packs.console_text();
        assert!(
            console.iter().any(|l| l.contains("reload failed")),
            "{console:?}"
        );
        assert!(
            console.iter().any(|l| l.contains("main:2")),
            "the error names its line: {console:?}"
        );
    }

    /// The preview's stats count music started and stopped in the window,
    /// and name the last sound a pack started, across a reload too.
    #[test]
    fn the_stats_count_music_and_name_the_last_sound() {
        let mut packs = Packs::default();
        let src = "local n = 0
function on_tick()
  n = n + 1
  if n == 1 then oss.sound('sounds/chime.wav'); oss.music('sounds/m.ogg', { loop = true }) end
  if n == 2 then oss.sound('sounds/bell.wav'); oss.music(nil) end
end";
        let mut pack = script_pack(src);
        pack.manifest.api_version = 2;
        for f in ["sounds/chime.wav", "sounds/bell.wav", "sounds/m.ogg"] {
            pack.files.insert(f.into(), vec![0; 64]);
        }
        packs.start(&pack, 0, reserved());
        let tick =
            |packs: &mut Packs| packs.tick(1.0, None, &[], Shown::default(), None, &reserved());
        let stats = packs.take_stats();
        assert_eq!((stats[0].music, stats[0].last_sound.as_deref()), (0, None));
        tick(&mut packs);
        tick(&mut packs);
        let stats = packs.take_stats();
        assert_eq!(stats[0].music, 2, "a start and a stop");
        assert_eq!(stats[0].sounds, 2);
        assert_eq!(stats[0].last_sound.as_deref(), Some("sounds/bell.wav"));
        // a new window counts afresh, and the last sound stays named
        let stats = packs.take_stats();
        assert_eq!(stats[0].music, 0);
        assert_eq!(stats[0].last_sound.as_deref(), Some("sounds/bell.wav"));
        // across a reload: still named, then the new version's
        let mut next = script_pack("function on_tick() oss.sound('sounds/chime.wav') end");
        next.manifest.api_version = 2;
        next.files.insert("sounds/chime.wav".into(), vec![0; 64]);
        packs.reload_quiet(&next);
        assert_eq!(
            packs.take_stats()[0].last_sound.as_deref(),
            Some("sounds/bell.wav")
        );
        tick(&mut packs);
        assert_eq!(
            packs.take_stats()[0].last_sound.as_deref(),
            Some("sounds/chime.wav")
        );
    }

    /// A syntax error in the new version goes to the console, with its line,
    /// and the old version keeps running.
    #[test]
    fn a_failed_reload_keeps_the_previous_version() {
        let mut packs = Packs::default();
        packs.start(&script_pack(&MENU.replace("TITLE", "Voice")), 3, reserved());
        let broken = format!("{}\nfunction oops(", MENU.replace("TITLE", "Broken"));
        packs.reload(&script_pack(&broken));
        assert!(packs.any());
        assert_eq!(hud_text(&mut packs), ["Voice"]);
        let console = packs.console_text();
        assert!(
            console.iter().any(|l| l.contains("reload failed")),
            "{console:?}"
        );
        assert!(
            console.iter().any(|l| l.contains("main:2")),
            "the error names its line: {console:?}"
        );
        assert!(packs.console.visible(packs.now()));
    }

    /// A pack whose first version does not load shows the error and stays
    /// off; fixing it and reloading starts it.
    #[test]
    fn a_pack_that_failed_to_load_starts_on_reload() {
        let mut packs = Packs::default();
        packs.start(&script_pack("function ("), 3, reserved());
        assert!(!packs.any());
        assert!(
            packs.console_text().iter().any(|l| l.contains("main:1")),
            "{:?}",
            packs.console_text()
        );
        packs.reload(&script_pack(&MENU.replace("TITLE", "Fixed")));
        assert!(packs.any());
        assert_eq!(hud_text(&mut packs), ["Fixed"]);
    }

    /// A runtime error shows its traceback in the console, kept to a few
    /// lines, and the pack keeps running.
    #[test]
    fn a_runtime_error_goes_to_the_console() {
        let mut packs = Packs::default();
        let src = "local function inner() error('boom') end\nfunction on_tick() inner() end";
        packs.start(&script_pack(src), 3, reserved());
        packs.tick(0.01, None, &[], Shown::default(), None, &reserved());
        let console = packs.console_text();
        assert!(
            console
                .iter()
                .any(|l| l.contains("boom") && l.contains("main:1")),
            "{console:?}"
        );
        assert!(console.len() <= super::ERROR_LINES);
        assert!(packs.any());
    }

    /// A pack started or reloaded inside an arena hears `on_arena_enter`
    /// once, right after `on_load`; one started outside an arena does not.
    #[test]
    fn a_pack_started_in_an_arena_is_told_it_entered() {
        let src = "function on_load() print('load') end\nfunction on_arena_enter(n) print('enter ' .. n) end";
        let lines = |packs: &Packs| {
            packs
                .console_text()
                .into_iter()
                .filter(|l| l.ends_with("] load") || l.contains("] enter"))
                .collect::<Vec<_>>()
        };
        let mut packs = Packs::default();
        packs.start(&script_pack(src), 3, reserved());
        assert_eq!(lines(&packs).len(), 1, "{:?}", lines(&packs));
        packs.arena(Some("Arena One"));
        packs.arena(None);
        let mut packs = Packs::default();
        packs.arena(Some("Arena One"));
        packs.start(&script_pack(src), 3, reserved());
        let got = lines(&packs);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(
            got[0].ends_with("load") && got[1].ends_with("enter Arena One"),
            "{got:?}"
        );
        packs.reload(&script_pack(src));
        let got = lines(&packs);
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(got[3].ends_with("enter Arena One"), "{got:?}");
    }

    /// Online, the way `Sandbox` calls `Packs`: the game is built in the
    /// connection's first arena (`Sandbox::new_online` tells the packs), the
    /// zone's packs start on the first pump, then an arena change leaves and
    /// enters. Each pack hears `on_load`, then `on_arena_enter` with the
    /// arena's name (which `oss.arena_name()` gives in both), and
    /// `on_arena_leave` only after an enter, with no arena name.
    #[test]
    fn online_packs_hear_the_first_arena() {
        let src = "function on_load() print('load ' .. tostring(oss.arena_name())) end\n\
                   function on_arena_enter(n) print('enter ' .. n .. ' ' .. tostring(oss.arena_name())) end\n\
                   function on_arena_leave() print('leave ' .. tostring(oss.arena_name())) end";
        let lines = |packs: &Packs| {
            packs
                .console_text()
                .into_iter()
                .filter_map(|l| {
                    let (_, said) = l.split_once("] ")?;
                    ["load", "enter", "leave"]
                        .iter()
                        .any(|w| said.starts_with(w))
                        .then(|| said.to_owned())
                })
                .collect::<Vec<_>>()
        };
        let mut packs = Packs::default();
        // `Sandbox::new_online`, before any pack runs.
        packs.arena(Some("Arena One"));
        // The first pump starts the zone's pack.
        packs.start(&script_pack(src), 3, reserved());
        assert_eq!(
            lines(&packs),
            ["load Arena One", "enter Arena One Arena One"]
        );
        // An arena change: `leave_arena`, then `enter_arena` once the map
        // is in.
        packs.arena(None);
        packs.map_loaded();
        packs.arena(Some("Arena Two"));
        assert_eq!(
            lines(&packs),
            [
                "load Arena One",
                "enter Arena One Arena One",
                "leave nil",
                "enter Arena Two Arena Two",
            ]
        );
    }

    /// `oss.is_wall` is nil until the client has a map, then reads the
    /// map's walls with the doors as they are now; the map's own walls are
    /// built once per map.
    #[test]
    fn packs_read_the_walls_as_they_are_now() {
        use oss_sandbox::client::Walls;
        let src = "function on_tick() print(tostring(oss.is_wall(16, 16)) .. ' ' .. tostring(oss.is_wall(48, 16))) end";
        let mut packs = Packs::default();
        packs.start(&script_pack(src), 3, reserved());
        let tick = |packs: &mut Packs| {
            packs.tick(0.05, None, &[], Shown::default(), None, &reserved());
            packs.console_text().last().cloned().unwrap_or_default()
        };
        assert!(tick(&mut packs).ends_with("nil nil"));
        let built = std::cell::Cell::new(0);
        let build = || {
            built.set(built.get() + 1);
            Walls::from_fn(|x, y| (x, y) == (1, 1))
        };
        packs.set_walls(Some((1, BTreeMap::from([((3, 1), true)]))), build);
        assert!(tick(&mut packs).ends_with("true true"));
        packs.set_walls(Some((1, BTreeMap::from([((3, 1), false)]))), build);
        assert!(tick(&mut packs).ends_with("true false"));
        assert_eq!(built.get(), 1, "the same map is not built again");
        packs.set_walls(None, build);
        assert!(tick(&mut packs).ends_with("nil nil"));
    }

    /// API 2's game state reaches an API 2 pack as the host gave it, and an
    /// API 1 pack sees none of it: no functions, no added fields, no under
    /// layer and no announcements.
    #[test]
    fn game_state_reaches_api_2_packs_only() {
        use oss_sandbox::client::{BallSeen, FlagSeen, GameEvent, Listed, Scores};
        let src = "function on_tick()\n  local o = oss.visible_players()[1]\n  if not oss.players then print('v1 ' .. tostring(o.on_screen) .. ' ' .. tostring(oss.me().flags)) return end\n  local p, f, b, s = oss.players(), oss.flags(), oss.balls(), oss.scores()\n  print(#p .. ' ' .. p[1].name .. ' ' .. p[1].kills .. ' ' .. f[1].id .. ' ' .. tostring(f[1].freq) .. ' ' .. b[1].carrier .. ' ' .. s.teams[1] .. ' ' .. oss.me().flags .. ' ' .. tostring(o.on_screen) .. ' ' .. o.rotation .. ' ' .. o.label.w)\nend\nfunction on_draw_under(g) g.rect(0, 0, 4, 4, { fill = true }) end\nfunction on_goal(ev) print('goal ' .. ev.freq) end\nfunction on_flag_victory(ev) print('won ' .. ev.points) end";
        let pack = |api: u8| {
            let mut p = script_pack(src);
            p.manifest.api_version = api;
            p
        };
        let shown = || Shown {
            players: vec![Listed {
                pid: 1,
                name: "Pilot One".into(),
                freq: 0,
                kills: Some(4),
                deaths: Some(1),
                points: Some(1200),
            }],
            flags: vec![FlagSeen {
                id: 2,
                x: 8200.0,
                y: 8200.0,
                freq: None,
            }],
            balls: vec![BallSeen {
                id: 0,
                x: 8300.0,
                y: 8100.0,
                carrier: Some(2),
            }],
            scores: Scores {
                teams: [(1, 3)].into(),
                timer: None,
            },
        };
        let me = oss_sandbox::client::Player {
            flags: Some(2),
            ..player(1, 1)
        };
        let other = oss_sandbox::client::Player {
            on_screen: Some(true),
            rotation: Some(12),
            label: Some([10.0, 20.0, 72.0, 12.0]),
            ..player(2, 1)
        };
        for api in [2, 1] {
            let mut packs = Packs::default();
            packs.start(&pack(api), 3, reserved());
            packs.tick(
                0.05,
                Some(me.clone()),
                std::slice::from_ref(&other),
                shown(),
                None,
                &reserved(),
            );
            packs.draw_hooks(Layer::Under, SCREEN);
            packs.game(&GameEvent::Goal { freq: 1, pid: None });
            packs.game(&GameEvent::FlagVictory {
                freq: 0,
                points: 5000,
            });
            let got = packs.console_text();
            let tail: Vec<&str> = got.iter().rev().take(3).rev().map(|l| l.as_str()).collect();
            if api == 2 {
                assert!(
                    tail[0].ends_with("1 Pilot One 4 2 nil 2 3 2 true 12 72"),
                    "{tail:?}"
                );
                assert!(
                    tail[1].ends_with("goal 1") && tail[2].ends_with("won 5000"),
                    "{tail:?}"
                );
                assert_eq!(packs.list[0].under.len(), 1, "on_draw_under drew");
            } else {
                assert!(got.last().unwrap().ends_with("v1 nil nil"), "{got:?}");
                assert!(packs.list[0].under.is_empty(), "no under layer in API 1");
            }
        }
    }

    /// In API 2 a ship shown only as a radar dot gives its place and team,
    /// not its ship type, rotation or label; API 1 is unchanged.
    #[test]
    fn a_radar_dot_gives_no_ship_type_in_api_2() {
        let src = "function on_tick()\n  local o = oss.visible_players()[1]\n  print(tostring(o.on_screen) .. ' ' .. tostring(o.ship) .. ' ' .. tostring(o.rotation) .. ' ' .. tostring(o.label) .. ' ' .. o.freq .. ' ' .. o.x)\nend";
        for (api, want) in [(2, "false nil nil nil 0 100"), (1, "nil 3 nil nil 0 100")] {
            let mut pack = script_pack(src);
            pack.manifest.api_version = api;
            let mut packs = Packs::default();
            packs.start(&pack, 3, reserved());
            let dot = oss_sandbox::client::Player {
                ship: Some(3),
                x: Some(100.0),
                on_screen: Some(false),
                rotation: Some(20),
                ..player(2, 1)
            };
            packs.tick(0.05, None, &[dot], Shown::default(), None, &reserved());
            let got = packs.console_text();
            assert!(got.last().unwrap().ends_with(want), "API {api}: {got:?}");
        }
    }

    /// `on_kill` names the killer and the killed only as chat shows them:
    /// pid, name, ship and freq, never their place, energy or bounty,
    /// whatever the host passes.
    #[test]
    fn a_kill_names_only_what_chat_shows() {
        use oss_sandbox::client::GameEvent;
        let src = "function on_kill(ev)\n  local keys = {}\n  for k in pairs(ev.killer) do keys[#keys + 1] = k end\n  for k in pairs(ev.killed) do keys[#keys + 1] = k end\n  table.sort(keys)\n  print(table.concat(keys, ','))\nend";
        let mut packs = Packs::default();
        packs.start(&script_pack(src), 3, reserved());
        let full = |pid| oss_sandbox::client::Player {
            ship: Some(1),
            x: Some(100.0),
            y: Some(200.0),
            vx: Some(3.0),
            energy: Some(900),
            bounty: Some(40),
            rotation: Some(10),
            ..player(pid, 1)
        };
        packs.game(&GameEvent::Kill {
            killer: full(2),
            killed: full(3),
            bounty: 40,
            flags: 0,
        });
        let got = packs.console_text();
        assert!(
            got.last()
                .unwrap()
                .ends_with("freq,freq,name,name,pid,pid,ship,ship"),
            "{got:?}"
        );
    }

    /// The browser preview's `fire`: each event reaches its hook, the
    /// player's kill and death the right way round.
    #[test]
    fn preview_events_reach_the_hooks() {
        use crate::game::preview::{Fired, event, parse};
        let src = "function on_kill(ev) print('kill ' .. ev.killer.pid .. '>' .. ev.killed.pid) end\nfunction on_goal(ev) print('goal ' .. ev.freq) end\nfunction on_flag_victory(ev) print('won ' .. ev.freq .. ' ' .. ev.points) end\nfunction on_chat(ev) print('chat ' .. ev.kind .. ' ' .. ev.text) end";
        let mut packs = Packs::default();
        let mut pack = script_pack(src);
        pack.manifest.api_version = 2;
        packs.start(&pack, 3, reserved());
        let me = player(7, 0);
        for (kind, arg) in [
            ("kill.mine", ""),
            ("death", ""),
            ("goal", "2"),
            ("flag_victory", "1 500"),
            ("arena", "gg"),
        ] {
            let fired: Fired = parse(kind, arg).unwrap();
            packs.game(&event(&fired, me.clone()));
        }
        let got = packs.console_text();
        let tail: Vec<&str> = got.iter().rev().take(5).rev().map(|l| l.as_str()).collect();
        let want = [
            "kill 7>1000",
            "kill 1000>7",
            "goal 2",
            "won 1 500",
            "chat arena gg",
        ];
        for (line, w) in tail.iter().zip(want) {
            assert!(line.ends_with(w), "{got:?}");
        }
    }

    /// The player's own state reaches `oss.me()`; other players never carry
    /// velocity, energy or bounty, whatever the host passes.
    #[test]
    fn me_has_own_state_and_others_do_not() {
        let src = "function on_tick()\n  local m = oss.me()\n  local o = oss.visible_players()[1]\n  print(m.vx .. ' ' .. m.rotation .. ' ' .. m.energy .. ' ' .. tostring(m.alive) .. ' ' .. tostring(o.vx) .. ' ' .. tostring(o.energy))\nend";
        let mut packs = Packs::default();
        packs.start(&script_pack(src), 3, reserved());
        let me = oss_sandbox::client::Player {
            vx: Some(12.5),
            rotation: Some(10),
            energy: Some(1500),
            alive: Some(true),
            ..player(1, 1)
        };
        let other = oss_sandbox::client::Player {
            vx: Some(3.0),
            energy: Some(900),
            ..player(2, 1)
        };
        packs.tick(
            0.05,
            Some(me),
            &[other],
            Shown::default(),
            None,
            &reserved(),
        );
        let got = packs.console_text();
        assert!(
            got.last().unwrap().ends_with("12.5 10 1500 true nil nil"),
            "{got:?}"
        );
    }

    /// The selection reaches every pack as a `select` event, only for a
    /// player the game shows; `oss.chat_input` in the pack's own key event
    /// becomes a request to fill the chat line.
    #[test]
    fn packs_hear_the_selection_and_fill_the_chat_line() {
        let src = "function on_load() oss.bind_key('F8') end\nfunction on_ui_event(ev)\n  if ev.kind == 'select' then print('select ' .. tostring(ev.pid))\n  elseif ev.kind == 'key' and ev.down then oss.chat_input(':Pilot' .. tostring(oss.selected()) .. ':') end\nend";
        let mut packs = Packs::default();
        packs.start(&script_pack(src), 3, reserved());
        let shown = [player(1, 1), player(2, 3)];
        packs.select(Some(2), &shown);
        assert_eq!(
            packs.console_text().last().map(String::as_str),
            Some("[Test] select 2")
        );
        let (taken, out) = packs.key("F8", true);
        assert!(taken);
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::ChatInput(t) if t == ":Pilot2:")),
            "the chat line is filled"
        );
        // A player the game does not show clears the selection.
        packs.select(Some(9), &shown);
        assert_eq!(
            packs.console_text().last().map(String::as_str),
            Some("[Test] select nil")
        );
        // chat_input outside the player's own key or click is an error.
        let src = "function on_tick() oss.chat_input('hi') end";
        let mut packs = Packs::default();
        packs.start(&script_pack(src), 3, reserved());
        let out = packs.tick(0.05, None, &[], Shown::default(), None, &reserved());
        assert!(!out.iter().any(|r| matches!(r, Request::ChatInput(_))));
        assert!(
            packs
                .console_text()
                .iter()
                .any(|l| l.contains("chat_input"))
        );
    }

    /// A pack's saved data survives stopping, starting and a client
    /// restart; it is per zone and per pack, so another zone or pack sees
    /// none of it; a save past the cap changes nothing; the menu clears it.
    #[test]
    fn saved_data_is_kept_per_zone_and_pack() {
        let root = std::env::temp_dir().join(format!("oss-pack-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let named = |id: &str, src: &str| {
            let mut p = script_pack(src);
            p.manifest.pack_id = id.into();
            p
        };
        let saver = "function on_load() print('best ' .. tostring(oss.load('best'))) end\n\
                     function on_ext(d) print('ok ' .. tostring(oss.save('best', tonumber(d) or d))) end";
        let last = |packs: &Packs| packs.console_text().last().cloned().unwrap_or_default();
        let fresh = || {
            let mut packs = Packs::default();
            packs.set_data_root(Some(root.clone()));
            packs.set_zone(Some("zone.test:5000"));
            packs
        };

        let mut packs = fresh();
        packs.start(&named("test.saver", saver), 3, reserved());
        assert!(last(&packs).ends_with("best nil"));
        packs.ext(3, b"38.25");
        assert!(last(&packs).ends_with("ok true"));
        // Past the cap: false, and the old value stays.
        packs.ext(3, &vec![b'x'; 16384]);
        assert!(last(&packs).ends_with("ok false"), "{:?}", last(&packs));
        packs.stop("test.saver");
        let file = root.join("zone.test_5000").join("pack-test.saver.dat");
        assert!(file.exists(), "written on stop");
        assert_eq!(packs.saved_size("test.saver"), 4 + 8);

        // A restart of the client reads it back.
        drop(packs);
        let mut packs = fresh();
        packs.start(&named("test.saver", saver), 3, reserved());
        assert!(last(&packs).ends_with("best 38.25"), "{:?}", last(&packs));

        // Another pack in the same zone, and the same pack in another zone,
        // see nothing.
        packs.start(&named("test.other", saver), 4, reserved());
        assert!(last(&packs).ends_with("best nil"));
        packs.set_zone(Some("elsewhere.test:5000"));
        packs.start(&named("test.saver", saver), 3, reserved());
        assert!(last(&packs).ends_with("best nil"));

        // Clearing from the menu empties it, running or not.
        packs.set_zone(Some("zone.test:5000"));
        packs.unload_all();
        assert_eq!(packs.saved_size("test.saver"), 12);
        packs.clear_saved("test.saver");
        assert_eq!(packs.saved_size("test.saver"), 0);
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Starting a running pack again (a reconnect) keeps what it saved a
    /// moment ago, with or without a data folder; the menu's size follows
    /// the zone.
    #[test]
    fn a_restarted_pack_keeps_its_latest_saves() {
        let root = std::env::temp_dir().join(format!("oss-pack-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = "function on_load() print('n ' .. tostring(oss.load('n'))) oss.save('n', (oss.load('n') or 0) + 1) end";
        for folder in [Some(root.clone()), None] {
            let mut packs = Packs::default();
            packs.set_data_root(folder);
            packs.set_zone(Some("zone.test:5000"));
            packs.start(&script_pack(src), 3, reserved());
            // Started again at once: well inside the time between writes.
            packs.start(&script_pack(src), 3, reserved());
            packs.start(&script_pack(src), 3, reserved());
            let got = packs.console_text();
            assert!(got.last().unwrap().ends_with("n 2"), "{got:?}");
            assert_eq!(packs.saved_size("test.script"), 1 + 8);
            packs.set_zone(Some("other.test:5000"));
            assert_eq!(
                packs.saved_size("test.script"),
                1 + 8,
                "running: its own zone's"
            );
            packs.unload_all();
            assert_eq!(
                packs.saved_size("test.script"),
                0,
                "the other zone has none"
            );
            packs.set_zone(Some("zone.test:5000"));
            assert_eq!(packs.saved_size("test.script"), 1 + 8);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// With no data folder (no settings file), saved data lasts the run.
    #[test]
    fn saved_data_without_a_folder_lasts_the_run() {
        let src = "function on_load() print(tostring(oss.load('n'))) oss.save('n', (oss.load('n') or 0) + 1) end";
        let mut packs = Packs::default();
        packs.start(&script_pack(src), 3, reserved());
        packs.stop("test.script");
        packs.start(&script_pack(src), 3, reserved());
        assert!(
            packs.console_text().last().unwrap().ends_with('1'),
            "{:?}",
            packs.console_text()
        );
    }

    /// A line is cut to the view and drawn as joined runs of pixels.
    #[test]
    fn lines_are_clipped_and_joined() {
        use super::line_runs;
        let view = (100.0, 50.0);
        assert_eq!(
            line_runs((0.0, 10.0), (9.0, 10.0), view),
            [(0.0, 10.0, 10.0, 1.0)]
        );
        assert_eq!(
            line_runs((5.0, 9.0), (5.0, 0.0), view),
            [(5.0, 0.0, 1.0, 10.0)]
        );
        let diag = line_runs((0.0, 0.0), (3.0, 3.0), view);
        assert_eq!(diag.len(), 4, "{diag:?}");
        // A line a billion units long draws only the part on screen.
        let long = line_runs((-1e9, 20.0), (1e9, 20.0), view);
        assert_eq!(long.len(), 1);
        assert!(long[0].2 <= 103.0, "{long:?}");
        assert!(line_runs((-50.0, -5.0), (-10.0, -40.0), view).is_empty());
        assert!(line_runs((f32::NAN, 0.0), (1.0, 1.0), view).is_empty());
    }

    /// The Voice Menu's clips play in the voice category, reloaded or not;
    /// other packs' sounds are pack sounds.
    #[test]
    fn voice_menu_clips_play_in_the_voice_category() {
        use crate::audio::Category;
        for generation in [0, 3] {
            let key = super::sound_key("example.voice-menu", generation, "sounds/clip2.wav");
            assert_eq!(Category::of_sound(&key), Category::Voice, "{key}");
        }
        let other = super::sound_key("example.lights", 0, "sounds/clip2.wav");
        assert_eq!(Category::of_sound(&other), Category::Packs);
    }

    /// The Neon HUD showcase (API 2): a pretend kill fills the feed and the
    /// cards, a second one shows the streak banner in its own font, with
    /// motion options and sparks.
    #[test]
    fn neon_hud_shows_a_streak() {
        let mut packs = Packs::default();
        packs.start(&load_example("neon-hud"), 4, reserved());
        assert!(packs.list[0].api2, "an API 2 pack");
        packs.arena(Some("scf"));
        let me = player(1, 1);
        let r = reserved();
        let tick = |packs: &mut Packs| {
            packs.tick(
                0.1,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("scf"),
                &r,
            )
        };
        tick(&mut packs);
        let (taken, out) = packs.key("F9", true);
        assert!(taken);
        assert_eq!(sounds(&out), ["sounds/kill.wav"]);
        let text = hud_text(&mut packs);
        for want in ["KILLS", "1", "PILOT1", "VORTEX"] {
            assert!(text.contains(&want.to_owned()), "{want}: {text:?}");
        }
        assert!(!text.contains(&"DOUBLE KILL".to_owned()));

        tick(&mut packs);
        let (_, out) = packs.key("F9", true);
        assert_eq!(sounds(&out), ["sounds/streak.wav"]);
        let text = hud_text(&mut packs);
        for want in ["DOUBLE KILL", "2 IN A ROW"] {
            assert!(text.contains(&want.to_owned()), "{want}: {text:?}");
        }
        let p = &packs.list[0];
        let font = p
            .hud_style
            .iter()
            .flatten()
            .filter(|s| s.font.as_deref() == Some("assets/fonts/display.png"))
            .count();
        assert!(font > 10, "text in the pack's font: {font}");
        assert!(
            p.hud_style
                .iter()
                .flatten()
                .any(|s| s.key.is_some() && s.from.is_some() && s.ease.is_some()),
            "elements that slide in"
        );
        assert!(
            p.fx.particles(Layer::Hud).count() > 16,
            "the banner's sparks"
        );
        assert!(
            p.fx.particles(Layer::World).count() > 0,
            "sparks in the world"
        );
    }

    /// Runs `packs` for `secs` seconds of its test clock the way the client does
    /// at 100 Hz: each frame `frame` (the place of the player's ship, and any
    /// input or events), a tick, then the under, world and HUD hooks.
    fn run_at_100hz(
        packs: &mut Packs,
        secs: f64,
        mut frame: impl FnMut(&mut Packs, f64) -> oss_sandbox::client::Player,
    ) -> Load {
        // On the test clock, one tick every 10 ms of it and no sleeping: the
        // pack's timers, and so its steps, fall at the same points of `frame`
        // on every run however fast the machine is. On the wall clock a slow
        // runner shifted where along the path each step sampled the ship.
        let start = packs.now();
        let cpu = packs.list[0].script.cpu_time();
        let instructions = packs.list[0].script.instructions();
        let mut runs = [0u32; 3];
        let mut steps = 0u32;
        let r = reserved();
        for i in 0..(secs * 100.0).round() as u64 {
            packs.test_now = Some(start + i * 10);
            let t = i as f64 * 0.01;
            let me = frame(packs, t);
            let before = packs.list[0].script.cpu_time();
            packs.tick(
                0.01,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                packs.arena.clone().as_deref(),
                &r,
            );
            if packs.list[0].script.cpu_time() > before {
                steps += 1;
            }
            let screen = Screen {
                camera_x: me.x.unwrap_or(0.0),
                camera_y: me.y.unwrap_or(0.0),
                ..SCREEN
            };
            for (n, layer) in [Layer::Under, Layer::World, Layer::Hud]
                .into_iter()
                .enumerate()
            {
                // A hook that runs is charged some CPU, however little.
                let before = packs.list[0].script.cpu_time();
                packs.draw_hooks(layer, screen);
                if packs.list[0].script.cpu_time() > before {
                    runs[n] += 1;
                }
            }
        }
        packs.test_now = Some(start + ((secs * 100.0).round() as u64) * 10);
        let used = packs.list[0].script.cpu_time() - cpu;
        Load {
            ms: used.as_secs_f64() * 1000.0 / secs,
            instructions: (packs.list[0].script.instructions() - instructions) as f64 / secs,
            world_runs: f64::from(runs[1]) / secs,
            hud_runs: f64::from(runs[2]) / secs,
            steps,
        }
    }

    /// What [`run_at_100hz`] measured for pack 0.
    struct Load {
        /// Wall-clock milliseconds a second: what the backstop counts. It
        /// depends on the machine, so the tests print it and assert nothing
        /// on it; a pack the backstop stopped fails their `is_running` check.
        ms: f64,
        /// Instructions a second: what the per-second budget counts. The
        /// same on any machine.
        instructions: f64,
        /// World and HUD hook runs a second. These do not depend on the
        /// machine's speed: a pack whose hooks run on every tick runs them
        /// about 100 times a second.
        world_runs: f64,
        hud_runs: f64,
        /// Frames whose tick ran any of the pack's code (its timers and
        /// events, before the draw hooks): work spread over slices takes
        /// one of these a slice. A count, the same on any machine.
        steps: u32,
    }

    /// The most draw-hook runs a second a pack that draws only after a step
    /// or an event may make in these tests, out of about 100 ticks.
    const MAX_RUNS_A_SECOND: f64 = 20.0;

    /// Neon HUD draws only after a timer step or an event, not on every
    /// tick, with its feed full, a streak banner up and the energy ring
    /// shown, and stays under the CPU cap. 1.0.0 drew its whole HUD on every
    /// tick and was stopped within seconds once it showed kills. The run
    /// count, not the CPU, is the main check: it is the same on a slow
    /// machine.
    #[test]
    fn neon_hud_draws_after_a_step_or_an_event_not_every_tick() {
        let mut packs = Packs::default();
        packs.start(&load_example("neon-hud"), 4, reserved());
        packs.arena(Some("scf"));
        let mut kills = 0;
        let load = run_at_100hz(&mut packs, 3.0, |packs, t| {
            // A pretend kill every 0.4 s: the feed fills and a streak runs.
            if t >= kills as f64 * 0.4 {
                kills += 1;
                packs.key("F9", true);
            }
            oss_sandbox::client::Player {
                x: Some(8192.0),
                y: Some(8192.0),
                energy: Some(800 - (t * 100.0) as i64 % 800),
                alive: Some(true),
                on_screen: Some(true),
                ..player(1, 1)
            }
        });
        eprintln!(
            "Neon HUD at 100 Hz: {:.2} ms and {:.0} instructions a second, {:.1} world and {:.1} HUD runs a second",
            load.ms, load.instructions, load.world_runs, load.hud_runs
        );
        assert!(
            load.hud_runs < MAX_RUNS_A_SECOND && load.world_runs < MAX_RUNS_A_SECOND,
            "the hooks run on a step or an event, not every tick: {:.1} world and {:.1} HUD runs a second",
            load.world_runs,
            load.hud_runs
        );
        let p = &packs.list[0];
        assert!(p.script.is_running(), "stopped: {:?}", p.script.disabled());
        let console = packs.console_text();
        assert!(!console.iter().any(|l| l.contains("error")), "{console:?}");
        assert!(kills >= 7, "{kills} pretend kills");
        assert_no_overrun(&packs);
        assert!(
            p.world_style
                .iter()
                .flatten()
                .any(|s| s.follow == Some(1) && s.key.as_deref() == Some("ring")),
            "the ring follows the player's ship: {:?}",
            p.world_style
        );
    }

    /// A shop catalogue (spec page `shop`, `CATALOG`) of `n` items in four
    /// categories, item 1 an ability with a 15 s cooldown.
    fn shop_catalog(n: u16) -> Vec<u8> {
        shop_catalog_with(n, "A part that does something useful for a ship.", 2)
    }

    /// [`shop_catalog`] with each item's description and number of props.
    fn shop_catalog_with(n: u16, desc: &str, props: usize) -> Vec<u8> {
        let mut out = vec![0x11, 7, 0, 0, 0, 4];
        for (c, name) in [
            (1u8, "Power"),
            (2, "Engines"),
            (3, "Ordnance"),
            (4, "Utility"),
        ] {
            out.push(c);
            out.push(name.len() as u8);
            out.extend_from_slice(name.as_bytes());
        }
        out.extend_from_slice(&n.to_le_bytes());
        for id in 1..=n {
            let name = format!("Part {id}");
            out.extend_from_slice(&id.to_le_bytes());
            out.push((id % 4 + 1) as u8);
            out.push(name.len() as u8);
            out.extend_from_slice(name.as_bytes());
            out.push(desc.len() as u8);
            out.extend_from_slice(desc.as_bytes());
            out.extend_from_slice(&400u32.to_le_bytes());
            out.extend_from_slice(&200u32.to_le_bytes());
            out.push(0xff);
            out.extend_from_slice(&4u16.to_le_bytes());
            out.push(if id == 1 { 1 } else { 0 });
            out.extend_from_slice(&(if id == 1 { 1500u32 } else { 0 }).to_le_bytes());
            out.push(props as u8);
            for (k, d) in [("energy", 150i32), ("recharge", -20)]
                .into_iter()
                .take(props)
            {
                out.push(k.len() as u8);
                out.extend_from_slice(k.as_bytes());
                out.extend_from_slice(&d.to_le_bytes());
            }
        }
        out
    }

    fn shop_inventory(money: u32, items: &[(u16, u16)]) -> Vec<u8> {
        let mut out = vec![0x12];
        out.extend_from_slice(&money.to_le_bytes());
        out.push(1);
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        for (id, c) in items {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&c.to_le_bytes());
        }
        out
    }

    /// The BUY the shop example sends when its "buy:<item>" button is
    /// clicked, the click given by id as [`Packs::click`] gives it.
    fn shop_buy(packs: &mut Packs, item: u16) -> Option<Vec<u8>> {
        shop_click(packs, &format!("buy:{item}"))
            .into_iter()
            .find_map(|r| match r {
                Request::Send { payload, .. } if payload.first() == Some(&0x02) => Some(payload),
                _ => None,
            })
    }

    /// A click on the shop example's button `id`, given by id as
    /// [`Packs::click`] gives it; what the pack asked for in answer.
    fn shop_click(packs: &mut Packs, id: &str) -> Vec<Request> {
        let now = packs.now();
        let Packs { list, console, .. } = packs;
        let p = &mut list[0];
        let o = p
            .script
            .ui_event(&oss_sandbox::client::UiEvent::Click { id: id.into() }, now);
        let mut out = Vec::new();
        p.take(&o, now, &mut out, console);
        out
    }

    /// The shop example draws its HUD after a message, the player's input
    /// or its cooldown clock (4 times a second), not on every tick, and
    /// is not stopped for CPU: the window open on a catalogue of 200
    /// items, a buy clicked every half second and answered a quarter of a
    /// second later with its own RESULT, the new inventory and a cooldown.
    /// The pack sends a buy only once the last one is answered, so each
    /// new BUY shows that the RESULT before it was taken.
    #[test]
    fn shop_draws_after_a_message_or_input_not_every_tick() {
        let mut packs = Packs::default();
        packs.start(&load_example("shop"), 4, reserved());
        packs.arena(Some("scf"));
        packs.ext(4, &shop_catalog(200));
        packs.ext(4, &shop_inventory(5000, &[(1, 1), (5, 2)]));
        let mut opened = false;
        let mut bought = 0u32;
        let mut asked: Option<(Vec<u8>, f64)> = None;
        let load = run_at_100hz(&mut packs, 3.0, |packs, t| {
            if !opened && t > 0.3 {
                opened = true;
                shop_click(packs, "open");
            }
            match asked.take() {
                Some((buy, at)) if t >= at + 0.25 => {
                    bought += 1;
                    // RESULT ok for that request: its req, action buy, item 1.
                    packs.ext(4, &[0x13, buy[1], buy[2], 1, 0, 1, 0, 0]);
                    let money = 5000 - 400 * bought;
                    packs.ext(4, &shop_inventory(money, &[(1, 1), (5, 2)]));
                    packs.ext(4, &[0x14, 1, 0, 0xdc, 0x05, 0, 0]);
                }
                Some(waiting) => asked = Some(waiting),
                None if opened && t >= 0.5 * f64::from(bought + 1) => {
                    asked = shop_buy(packs, 1).map(|buy| (buy, t));
                }
                None => {}
            }
            oss_sandbox::client::Player {
                x: Some(8192.0),
                y: Some(8192.0),
                ..player(1, 1)
            }
        });
        eprintln!(
            "Shop at 100 Hz: {:.2} ms and {:.0} instructions a second, {:.1} HUD runs a second",
            load.ms, load.instructions, load.hud_runs
        );
        assert!(
            load.hud_runs < MAX_RUNS_A_SECOND,
            "the HUD runs after a message, input or the cooldown clock: {:.1} a second",
            load.hud_runs
        );
        let p = &packs.list[0];
        assert!(p.script.is_running(), "stopped: {:?}", p.script.disabled());
        let console = packs.console_text();
        assert!(!console.iter().any(|l| l.contains("error")), "{console:?}");
        assert!(bought >= 4, "{bought} buys answered");
        // No assert on the CPU measured here: it is the test machine's wall
        // clock, and a slow CI runner put this pack at 20.9 ms a second
        // against the cap of 20 (oss-client#267). What this test holds the
        // pack to is how often it draws, the bound above, which does not
        // depend on the machine. The cap itself is the pack runtime's, which
        // stops a pack over it; `is_running` above says it did not.
    }

    /// The largest catalogue the page allows, 4096 items, is read in slices
    /// without the HUD rerunning more than the bound allows, and the CPU
    /// stays under the cap while it loads.
    #[test]
    fn shop_reads_a_full_catalogue_in_bounded_slices() {
        let mut packs = Packs::default();
        packs.start(&load_example("shop"), 4, reserved());
        packs.arena(Some("scf"));
        let mut sent = false;
        let load = run_at_100hz(&mut packs, 9.0, |packs, _| {
            if !sent {
                sent = true;
                packs.ext(4, &shop_catalog_with(4096, "", 1));
                packs.ext(4, &shop_inventory(5000, &[(1, 1)]));
            }
            player(1, 1)
        });
        eprintln!(
            "Shop catalogue of 4096: {:.2} ms and {:.0} instructions a second, {:.1} HUD runs a second, {} steps",
            load.ms, load.instructions, load.hud_runs, load.steps
        );
        let p = &packs.list[0];
        assert!(p.script.is_running(), "stopped: {:?}", p.script.disabled());
        let console = packs.console_text();
        assert!(!console.iter().any(|l| l.contains("error")), "{console:?}");
        assert!(
            load.hud_runs < MAX_RUNS_A_SECOND,
            "{:.1} HUD runs a second while the catalogue loads",
            load.hud_runs
        );
        assert_no_overrun(&packs);
        assert_sliced(&load);
    }

    /// A full catalogue and, 30 ms later, a 4096-stack inventory: both are
    /// read by one queue on one timer, so the HUD still reruns within the
    /// bound.
    #[test]
    fn shop_reads_a_catalogue_and_an_inventory_on_one_timer() {
        let mut packs = Packs::default();
        packs.start(&load_example("shop"), 4, reserved());
        packs.arena(Some("scf"));
        let (mut catalogue, mut stacks) = (false, false);
        let full: Vec<(u16, u16)> = (1..=4096).map(|i| (i, 1)).collect();
        let load = run_at_100hz(&mut packs, 9.0, |packs, t| {
            if !catalogue {
                catalogue = true;
                packs.ext(4, &shop_catalog_with(4096, "", 1));
            } else if !stacks && t >= 0.03 {
                stacks = true;
                packs.ext(4, &shop_inventory(5000, &full));
            }
            player(1, 1)
        });
        eprintln!(
            "Shop catalogue and inventory together: {:.2} ms and {:.0} instructions a second, {:.1} HUD runs a second, {} steps",
            load.ms, load.instructions, load.hud_runs, load.steps
        );
        let p = &packs.list[0];
        assert!(p.script.is_running(), "stopped: {:?}", p.script.disabled());
        assert!(
            load.hud_runs < MAX_RUNS_A_SECOND,
            "{:.1} HUD runs a second",
            load.hud_runs
        );
        assert_no_overrun(&packs);
        assert_sliced(&load);
    }

    /// No call of the pack ran out of its instruction or memory budget, and
    /// none failed (the runtime prints each to the console). Counted in
    /// instructions, the budget is the same on any machine. The wall-clock
    /// backstops are not asserted: on a loaded machine a call can pass its
    /// 50 ms with no change to the pack, and the runtime prints that as a
    /// `budget` line too. (The 200 ms a second backstop prints nothing; a
    /// pack it stops fails the tests' `is_running`.) The CPU time is printed
    /// by each test, for reading.
    fn assert_no_overrun(packs: &Packs) {
        let console = packs.console_text();
        assert!(overruns(&console).is_empty(), "{console:?}");
    }

    /// The console lines [`assert_no_overrun`] refuses: every budget,
    /// memory or error line but the wall-clock backstops'.
    fn overruns(console: &[String]) -> Vec<&String> {
        console
            .iter()
            .filter(|l| !is_wall_clock_backstop(l))
            .filter(|l| l.contains("budget") || l.contains("memory") || l.contains("error"))
            .collect()
    }

    /// A line of a wall-clock backstop, not of a budget. Per call the
    /// runtime says `budget: call took over <n> ms of wall-clock time`; per
    /// second, `budget: over <n> ms of wall-clock time in one second`. The
    /// per-second one disables the pack without a console line, but is
    /// left out here too, should it ever be printed.
    fn is_wall_clock_backstop(line: &str) -> bool {
        line.contains("budget: ")
            && (line.ends_with(" ms of wall-clock time")
                || line.ends_with(" ms of wall-clock time in one second"))
    }

    /// The console of a pack whose `on_tick` is `source`, started with
    /// `limits`, after one tick.
    fn console_after_one_tick(source: &str, limits: oss_sandbox::Limits) -> Vec<String> {
        let mut packs = Packs::default();
        packs.test_now = Some(0);
        packs.test_limits.insert("test.limit".into(), limits);
        packs.start(&named_pack("test.limit", source), 1, reserved());
        packs.tick(0.05, None, &[], Shown::default(), None, &reserved());
        packs.console_text()
    }

    /// `assert_no_overrun` tells the limits apart (oss-client#440). The
    /// instruction and memory budgets count work, the same on any machine,
    /// so their lines fail it. The per-call wall-clock backstop is the
    /// machine's time: a loaded machine can stop a call that a quiet one
    /// finishes, so its line alone passes. Each line here is the runtime's
    /// own, made by a pack that hits that limit.
    #[test]
    fn assert_no_overrun_fails_on_budgets_but_not_on_the_wall_clock_backstop() {
        let spin = "function on_tick(dt) while true do end end";
        let backstop = console_after_one_tick(
            spin,
            oss_sandbox::Limits {
                instructions: u64::MAX,
                call_time: Some(std::time::Duration::ZERO),
                wall_per_second: None,
                ..oss_sandbox::Limits::default()
            },
        );
        assert!(
            backstop.iter().any(|l| l.contains("wall-clock time")),
            "{backstop:?}"
        );
        assert_eq!(overruns(&backstop), Vec::<&String>::new());

        let instructions = console_after_one_tick(
            spin,
            oss_sandbox::Limits {
                call_time: None,
                wall_per_second: None,
                ..oss_sandbox::Limits::default()
            },
        );
        assert!(
            instructions
                .iter()
                .any(|l| l.contains("instruction budget exceeded")),
            "{instructions:?}"
        );
        assert_eq!(overruns(&instructions).len(), 1, "{instructions:?}");

        let memory = console_after_one_tick(
            "function on_tick(dt) local t = {} for i = 1, 1e7 do t[i] = i end end",
            oss_sandbox::Limits {
                instructions: u64::MAX,
                memory: 1 << 20,
                call_time: None,
                wall_per_second: None,
                ..oss_sandbox::Limits::default()
            },
        );
        assert!(
            memory.iter().any(|l| l.contains("] memory: ")),
            "{memory:?}"
        );
        assert_eq!(overruns(&memory).len(), 1, "{memory:?}");

        // The per-second caps record why they stop a pack without a console
        // line. Their reasons, put as the console puts a call's: the wall
        // cap's passes, the instruction cap's fails.
        let wall = per_second_reason(oss_sandbox::Limits {
            instructions_per_second: None,
            call_time: None,
            wall_per_second: Some(std::time::Duration::ZERO),
            ..oss_sandbox::Limits::default()
        });
        assert_eq!(
            wall.0,
            Vec::<String>::new(),
            "the per-second wall cap prints nothing"
        );
        assert!(
            wall.1.ends_with("ms of wall-clock time in one second"),
            "{wall:?}"
        );
        assert_eq!(
            overruns(std::slice::from_ref(&wall.1)),
            Vec::<&String>::new()
        );

        let per_second = per_second_reason(oss_sandbox::Limits {
            instructions_per_second: Some(10),
            call_time: None,
            wall_per_second: None,
            ..oss_sandbox::Limits::default()
        });
        assert!(
            per_second.1.ends_with("over 10 instructions in one second"),
            "{per_second:?}"
        );
        assert_eq!(overruns(std::slice::from_ref(&per_second.1)).len(), 1);

        // Any other error still fails it.
        let mut packs = Packs::default();
        packs.console_error("test.limit", "could not read the pack: read error");
        let error = packs.console_text();
        assert_eq!(overruns(&error).len(), 1, "{error:?}");
    }

    /// Ticks a light pack started with `limits` until a per-second cap
    /// stops it: its console, and the reason it stopped, as a console line.
    fn per_second_reason(limits: oss_sandbox::Limits) -> (Vec<String>, String) {
        let mut packs = Packs::default();
        packs.test_now = Some(0);
        packs.test_limits.insert("test.limit".into(), limits);
        packs.start(
            &named_pack(
                "test.limit",
                "function on_tick(dt) local n = 0 for i = 1, 1000 do n = n + i end end",
            ),
            1,
            reserved(),
        );
        for i in 1..=500 {
            packs.test_now = Some(i * 20);
            packs.tick(0.02, None, &[], Shown::default(), None, &reserved());
        }
        let p = &packs.list[0];
        let why = p.script.disabled().expect("stopped by a per-second cap");
        (
            packs.console_text(),
            format!("[{}] {}: {}", p.name, why.class, why.message),
        )
    }

    /// The catalogue's work ran over many steps, a slice each, not in one.
    /// The shop reads at most 32 entries a slice, every 80 ms: 4096 take
    /// 128 slices, more than the run holds (about 112 steps). 32 is a floor
    /// a slow machine still reaches; a pack doing it all in one call makes
    /// none, its one call stopped by the budget.
    fn assert_sliced(load: &Load) {
        assert!(load.steps >= 32, "{} steps", load.steps);
    }

    fn load_example(name: &str) -> Pack {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        oss_session::pack::load_local(&dir).expect("the example pack loads")
    }

    fn player(pid: i64, ship: i64) -> oss_sandbox::client::Player {
        oss_sandbox::client::Player {
            pid: Some(pid),
            name: Some(format!("Pilot{pid}")),
            ship: Some(ship),
            freq: Some(0),
            x: Some(512.0),
            y: Some(512.0),
            ..oss_sandbox::client::Player::default()
        }
    }

    /// The sounds asked for, by pack path.
    fn sounds(out: &[Request]) -> Vec<String> {
        out.iter()
            .filter_map(|r| match r {
                Request::Sound { key, data, .. } if !data.is_empty() => {
                    key.rsplit(':').next().map(String::from)
                }
                _ => None,
            })
            .collect()
    }

    /// `examples/arena-clock`: its panel names the arena, counts the time
    /// there and the other players in view, and its key hides it.
    #[test]
    fn the_arena_clock_counts_time_and_players() {
        let mut packs = Packs::default();
        packs.start(&load_example("arena-clock"), 4, reserved());
        // No key hint (oss-client#423): F9 hiding it below shows the key.
        assert!(
            packs.console_text().is_empty(),
            "{:?}",
            packs.console_text()
        );
        packs.arena(Some("Arena One"));
        let me = player(1, 0);
        let seen = [player(1, 0), player(2, 3), player(3, 8)];
        packs.tick(
            75.4,
            Some(me),
            &seen,
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert_eq!(
            hud_text(&mut packs),
            ["Arena One", "Here 1:15", "2 in view"]
        );
        packs.tick(
            3600.0,
            None,
            &[],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert_eq!(hud_text(&mut packs)[1], "Here 1:01:15");
        // A new arena starts the clock again.
        packs.arena(Some("Arena Two"));
        assert_eq!(hud_text(&mut packs)[..2], ["Arena Two", "Here 0:00"]);
        assert!(packs.key("F9", true).0);
        assert!(hud_text(&mut packs).is_empty(), "F9 hides it");
        packs.key("F9", false);
        packs.key("F9", true);
        assert_eq!(hud_text(&mut packs).len(), 3, "and shows it again");
    }

    /// `examples/chimes`: a tone on entering an arena, on the ship changing,
    /// and on a player coming into view, in the pack sounds category.
    #[test]
    fn chimes_play_on_game_events() {
        use crate::audio::Category;
        let mut packs = Packs::default();
        packs.start(&load_example("chimes"), 4, reserved());
        let out = packs.arena(Some("Arena One"));
        assert_eq!(sounds(&out), ["sounds/arena.wav"]);
        let key = match &out[..] {
            [Request::Sound { key, .. }] => key.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(Category::of_sound(&key), Category::Packs);

        let r = reserved();
        let spec = player(1, 8);
        let tick = |packs: &mut Packs, dt: f64, me: &oss_sandbox::client::Player, seen: &[_]| {
            sounds(&packs.tick(
                dt,
                Some(me.clone()),
                seen,
                Shown::default(),
                Some("Arena One"),
                &r,
            ))
        };
        // Players already in view on arrival make no blip.
        assert!(tick(&mut packs, 0.1, &spec, &[spec.clone(), player(2, 0)]).is_empty());
        assert!(tick(&mut packs, 2.0, &spec, &[spec.clone(), player(2, 0)]).is_empty());
        // Into a ship.
        let flying = player(1, 0);
        assert_eq!(
            tick(&mut packs, 0.1, &flying, std::slice::from_ref(&flying)),
            ["sounds/ship.wav"]
        );
        assert!(tick(&mut packs, 0.1, &flying, std::slice::from_ref(&flying)).is_empty());
        // Someone comes into view; a second one straight after waits its turn.
        assert_eq!(
            tick(&mut packs, 0.1, &flying, &[flying.clone(), player(5, 2)]),
            ["sounds/contact.wav"]
        );
        assert!(
            tick(
                &mut packs,
                0.1,
                &flying,
                &[flying.clone(), player(5, 2), player(6, 1)]
            )
            .is_empty()
        );
        assert_eq!(
            tick(&mut packs, 1.0, &flying, &[flying.clone(), player(7, 1)]),
            ["sounds/contact.wav"]
        );
    }

    /// Time Trial draws after its step, 20 times a second, not on every
    /// tick: two laps of its `scf` course in real time at 100 Hz, with the
    /// map's walls in, the gates and guide on screen and the first lap's
    /// ghost flying beside the second. The run count, not the CPU, is the
    /// main check: it is the same on a slow machine. 1.2.1 had an `on_tick`
    /// and drew everything on every tick.
    #[test]
    fn time_trial_draws_after_its_step_not_every_tick() {
        let mut packs = Packs::default();
        packs.start(&load_example("time-trial"), 4, reserved());
        packs.arena(Some("scf"));
        packs.set_walls(Some((1, BTreeMap::new())), || {
            oss_sandbox::client::Walls::from_fn(|_, _| false)
        });
        // From below START, round the course and on: about 2 s a lap.
        let gates = [
            (7968.0, 7520.0),
            (8576.0, 6800.0),
            (8576.0, 5360.0),
            (7968.0, 4896.0),
            (7376.0, 5360.0),
            (7376.0, 6800.0),
        ];
        let mut path = vec![(7968.0, 7900.0)];
        for _ in 0..4 {
            path.extend(gates);
        }
        let speed = 3200.0;
        let load = run_at_100hz(&mut packs, 4.5, |_, t| {
            let mut left = t * speed;
            let mut here = path[0];
            for w in path.windows(2) {
                let (a, b): ((f64, f64), (f64, f64)) = (w[0], w[1]);
                let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
                if left <= len {
                    let k = left / len;
                    here = (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
                    break;
                }
                left -= len;
                here = b;
            }
            oss_sandbox::client::Player {
                alive: Some(true),
                on_screen: Some(true),
                ..at(here.0, here.1)
            }
        });
        eprintln!(
            "Time Trial at 100 Hz: {:.2} ms and {:.0} instructions a second, {:.1} world and {:.1} HUD runs a second",
            load.ms, load.instructions, load.world_runs, load.hud_runs
        );
        assert!(
            load.hud_runs < MAX_STEP_RUNS_A_SECOND && load.world_runs < MAX_STEP_RUNS_A_SECOND,
            "the hooks run after a step or an event, not every tick: {:.1} world and {:.1} HUD runs a second",
            load.world_runs,
            load.hud_runs
        );
        let p = &packs.list[0];
        assert!(p.script.is_running(), "stopped: {:?}", p.script.disabled());
        let console = packs.console_text();
        assert!(!console.iter().any(|l| l.contains("error")), "{console:?}");
        let text = hud_text(&mut packs);
        assert!(
            text.iter().any(|t| t.starts_with("best 0:0")),
            "a lap was timed: {text:?}"
        );
        assert_no_overrun(&packs);
    }

    /// The most draw-hook runs a second a pack that steps 20 times a second
    /// may make in these tests, out of about 100 ticks: its steps, plus
    /// events.
    const MAX_STEP_RUNS_A_SECOND: f64 = 30.0;

    fn at(x: f64, y: f64) -> oss_sandbox::client::Player {
        oss_sandbox::client::Player {
            x: Some(x),
            y: Some(y),
            rotation: Some(0),
            ..player(1, 1)
        }
    }

    /// Packs on the test clock, from 0 ms, so that timers fire at known
    /// times.
    fn on_test_clock() -> Packs {
        let mut packs = Packs::default();
        packs.test_now = Some(0);
        packs
    }

    /// Flies for `secs` of the test clock, in 10 ms ticks as the client
    /// ticks. The ship stays where it was (`last`) until the last tick,
    /// which puts it at `me`: a pack's step sees the whole move at once, at
    /// the end of `secs`. Returns the sounds played.
    fn fly(
        packs: &mut Packs,
        last: &mut Option<oss_sandbox::client::Player>,
        secs: f64,
        me: oss_sandbox::client::Player,
        arena: &str,
        reserved: &BTreeSet<String>,
    ) -> Vec<String> {
        let ticks = (secs / super::TICK_SECS).round() as u64;
        let mut out = Vec::new();
        for i in 1..=ticks {
            packs.test_now = Some(packs.test_now.expect("on the test clock") + 10);
            let here = match last {
                Some(was) if i < ticks => was.clone(),
                _ => me.clone(),
            };
            out.extend(sounds(&packs.tick(
                super::TICK_SECS,
                Some(here.clone()),
                &[here],
                Shown::default(),
                Some(arena),
                reserved,
            )));
        }
        *last = Some(me);
        out
    }

    /// `examples/time-trial` on its bundled `scf` course: START starts a
    /// lap, each gate in order ticks, back through START finishes the lap,
    /// a faster lap is a new best, and leaving the ship ends a lap.
    #[test]
    fn time_trial_times_laps_through_its_gates() {
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, reserved());
        packs.arena(Some("scf"));
        let gates = [
            (7968.0, 7520.0),
            (8576.0, 6800.0),
            (8576.0, 5360.0),
            (7968.0, 4896.0),
            (7376.0, 5360.0),
            (7376.0, 6800.0),
        ];
        let r = reserved();
        let mut last = None;
        let mut go = |packs: &mut Packs, dt: f64, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, dt, me, "scf", &r)
        };
        // The first step in a ship only notes the ship, the second the place.
        assert!(go(&mut packs, 0.5, at(7968.0, 7800.0)).is_empty());
        assert!(go(&mut packs, 0.5, at(7968.0, 7800.0)).is_empty());
        assert!(hud_text(&mut packs).contains(&"Fly through START".to_owned()));
        assert_eq!(
            go(&mut packs, 0.5, at(7968.0, 7520.0)),
            ["sounds/start.wav"]
        );
        for &(x, y) in &gates[1..] {
            assert_eq!(go(&mut packs, 3.0, at(x, y)), ["sounds/gate.wav"]);
        }
        // Back through START: the first lap, 16 seconds, is the best so far.
        assert_eq!(go(&mut packs, 1.0, at(7968.0, 7520.0)), ["sounds/best.wav"]);
        let text = hud_text(&mut packs);
        assert!(text.contains(&"First lap  0:16.00".to_owned()), "{text:?}");
        assert!(text.contains(&"best 0:16.00".to_owned()), "{text:?}");
        // The next lap runs at once; two seconds a gate is a new best. (A
        // pack plays at most 8 sounds a second, so from here the test reads
        // the panel.)
        for (i, &(x, y)) in gates[1..].iter().enumerate() {
            go(&mut packs, 2.0, at(x, y));
            let gate = if i == 4 {
                "finish".to_owned()
            } else {
                format!("gate {}/5", i + 2)
            };
            assert!(hud_text(&mut packs).contains(&gate), "{gate}");
        }
        go(&mut packs, 1.0, at(7968.0, 7520.0));
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"New best  0:11.00  -5.00".to_owned()),
            "{text:?}"
        );
        // A slower lap is just a lap.
        for &(x, y) in &gates[1..] {
            go(&mut packs, 3.0, at(x, y));
        }
        go(&mut packs, 1.0, at(7968.0, 7520.0));
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Lap  0:16.00  +5.00".to_owned()), "{text:?}");
        // Spectating ends the lap that had started.
        go(&mut packs, 1.0, at(8576.0, 6800.0));
        let spec = oss_sandbox::client::Player {
            ship: Some(8),
            ..at(8576.0, 6800.0)
        };
        go(&mut packs, 0.5, spec);
        assert!(hud_text(&mut packs).contains(&"Lap over".to_owned()));
    }

    /// Time Trial steps 20 times a second, and dates a crossing by where
    /// between two steps the ship passed closest to the gate's centre, so a
    /// lap is timed as finely as the ticks the ship flew in, not to the step.
    /// Here a straight course: through START at x = 1000, out to gate 2 at
    /// x = 3000 and back through START, at 1100 px a second: 4000 px, a lap
    /// of 3.636 s, which the step (0.05 s) does not divide.
    #[test]
    fn time_trial_times_a_lap_between_its_steps() {
        use oss_sandbox::client::PackSettings;
        let mut packs = on_test_clock();
        let free = always_reserved();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("scf"));
        let course = "v1|Line|1000,1000,100;3000,1000,100|";
        packs.settings(
            Some(4),
            Some(PackSettings {
                revision: 1,
                entries: [("course.1".to_string(), course.as_bytes().to_vec())].into(),
                can_configure: false,
            }),
        );
        let speed = 1100.0;
        let mut t = 0.0;
        // From x = 523, out to 3000 and back to 400: the ship's place at
        // each 10 ms tick, as it flies.
        let x_at = |t: f64| {
            let out = 523.0 + speed * t;
            if out <= 3000.0 {
                out
            } else {
                3000.0 - (out - 3000.0)
            }
        };
        while x_at(t) > 400.0 || t < 1.0 {
            t += 0.01;
            packs.test_now = Some(packs.test_now.expect("on the test clock") + 10);
            let me = at(x_at(t), 1000.0);
            packs.tick(
                0.01,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("scf"),
                &free,
            );
        }
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"First lap  0:03.64".to_owned()),
            "4000 px at 1100 px a second: {text:?}"
        );
    }

    /// Time Trial on a zone course `gates` (`x,y,r;...`) in "scf", on the
    /// test clock, with the ship held at `x` (y = 1000) for two steps so it
    /// has a place to fly from.
    fn time_trial_on(
        gates: &str,
        x: f64,
    ) -> (Packs, Option<oss_sandbox::client::Player>, BTreeSet<String>) {
        use oss_sandbox::client::PackSettings;
        let mut packs = on_test_clock();
        let free = always_reserved();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("scf"));
        let course = format!("v1|Test|{gates}|");
        packs.settings(
            Some(4),
            Some(PackSettings {
                revision: 1,
                entries: [("course.1".to_string(), course.into_bytes())].into(),
                can_configure: false,
            }),
        );
        let mut last = None;
        assert!(fly(&mut packs, &mut last, 0.5, at(x, 1000.0), "scf", &free).is_empty());
        assert!(fly(&mut packs, &mut last, 0.5, at(x, 1000.0), "scf", &free).is_empty());
        (packs, last, free)
    }

    /// Gates closer together than a step's flight all count, in order: the
    /// rest of the step is checked from where the ship passed each one. (A
    /// step that counted one gate would leave gate 2 behind, and the lap
    /// would wait for it for ever.)
    #[test]
    fn time_trial_counts_two_gates_passed_in_one_step() {
        let (mut packs, mut last, free) =
            time_trial_on("1000,1000,20;1030,1000,20;3000,1000,100", 900.0);
        let mut go =
            |packs: &mut Packs, x: f64| fly(packs, &mut last, 0.5, at(x, 1000.0), "scf", &free);
        // One step from 900 to 1100 passes START and gate 2.
        assert_eq!(
            go(&mut packs, 1100.0),
            ["sounds/start.wav", "sounds/gate.wav"]
        );
        assert!(hud_text(&mut packs).contains(&"gate 2/2".to_owned()));
        assert_eq!(go(&mut packs, 3000.0), ["sounds/gate.wav"]);
        // Back past gate 2 (not due) and through START: the lap is done.
        assert_eq!(go(&mut packs, 900.0), ["sounds/best.wav"]);
        let text = hud_text(&mut packs);
        assert!(text.iter().any(|t| t.starts_with("First lap")), "{text:?}");
    }

    /// A gate counts once a step: on a loop course whose START and gate 2
    /// overlap, a step through both does not go on to finish the lap at
    /// START again, which the ship is still inside, as a lap of no time.
    #[test]
    fn time_trial_counts_a_gate_once_a_step() {
        let (mut packs, mut last, free) = time_trial_on("1000,1000,50;1040,1000,50", 900.0);
        let mut go =
            |packs: &mut Packs, x: f64| fly(packs, &mut last, 0.5, at(x, 1000.0), "scf", &free);
        assert_eq!(
            go(&mut packs, 1100.0),
            ["sounds/start.wav", "sounds/gate.wav"]
        );
        let text = hud_text(&mut packs);
        assert!(text.contains(&"finish".to_owned()), "{text:?}");
        assert!(
            !text.iter().any(|t| t.to_lowercase().contains("lap")),
            "{text:?}"
        );
        // Back past gate 2 (passed already, so not due) and through START:
        // one lap. The next lap starts there, inside gate 2's ring, so the
        // rest of the step passes its gate 2 too.
        assert_eq!(
            go(&mut packs, 900.0),
            ["sounds/best.wav", "sounds/gate.wav"]
        );
        let text = hud_text(&mut packs);
        assert!(text.iter().any(|t| t.starts_with("First lap")), "{text:?}");
    }

    /// A ship that ends a step inside a gate's ring while still closing on
    /// its centre has not passed it yet: the next step does, from where it
    /// was, whether the gate is the first of the step or comes after one.
    #[test]
    fn time_trial_dates_a_gate_still_closing_by_the_next_step() {
        let (mut packs, mut last, free) =
            time_trial_on("1000,1000,100;1200,1000,50;3000,1000,100", 800.0);
        let mut go =
            |packs: &mut Packs, x: f64| fly(packs, &mut last, 0.5, at(x, 1000.0), "scf", &free);
        // Inside START's ring, still closing: nothing yet.
        assert!(go(&mut packs, 950.0).is_empty());
        // Through START, and on into gate 2's ring, still closing.
        assert_eq!(go(&mut packs, 1170.0), ["sounds/start.wav"]);
        assert!(hud_text(&mut packs).contains(&"gate 1/2".to_owned()));
        // Through gate 2.
        assert_eq!(go(&mut packs, 1300.0), ["sounds/gate.wav"]);
        assert!(hud_text(&mut packs).contains(&"gate 2/2".to_owned()));
    }

    /// Time Trial 1.2.0 races the zone's course (from its pack settings)
    /// before the one in courses.lua, and a player the zone lets configure
    /// sets one up in Setup: the course goes to the zone as a change, and
    /// the zone's answer is shown. A player it does not let is told so.
    #[test]
    fn time_trial_races_zone_courses_and_staff_set_them_up() {
        use oss_sandbox::client::PackSettings;
        let zone = |revision: u32, value: &str, can_configure: bool| PackSettings {
            revision,
            entries: [("course.1".to_string(), value.as_bytes().to_vec())].into(),
            can_configure,
        };
        // The game's default keys are refused: the editor has F8, Setup F9.
        let free = default_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("scf"));
        let course = "v1|Hall Run|7968,7520,80;8576,6800,80;7376,6800,80|";
        packs.settings(Some(4), Some(zone(2, course, true)));
        let mut last = None;
        let mut go = |packs: &mut Packs, dt: f64, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, dt, me, "scf", &free)
        };
        go(&mut packs, 0.5, at(7968.0, 7800.0));
        go(&mut packs, 0.5, at(7968.0, 7800.0));
        assert!(hud_text(&mut packs).contains(&"Hall Run".to_owned()));
        assert_eq!(
            go(&mut packs, 0.5, at(7968.0, 7520.0)),
            ["sounds/start.wav"]
        );
        assert_eq!(go(&mut packs, 2.0, at(8576.0, 6800.0)), ["sounds/gate.wav"]);
        assert_eq!(go(&mut packs, 2.0, at(7376.0, 6800.0)), ["sounds/gate.wav"]);
        assert_eq!(go(&mut packs, 2.0, at(7968.0, 7520.0)), ["sounds/best.wav"]);

        // Setup edits the zone course the player is at: one gate more, then
        // S, which asks first, and S again.
        let press = |packs: &mut Packs, key: &str| route_key(packs, key).1;
        assert!(press(&mut packs, "F9").is_empty());
        assert!(hud_text(&mut packs).contains(&"Zone setup: 3 gates".to_owned()));
        go(&mut packs, 0.5, at(7968.0, 4896.0));
        press(&mut packs, "A");
        assert!(press(&mut packs, "S").is_empty(), "the first S only asks");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"S again: save for all".to_owned()),
            "{text:?}"
        );
        let out = press(&mut packs, "S");
        let want = "v1|Hall Run|7968,7520,80;8576,6800,80;7376,6800,80;7968,4896,112|";
        let sent: Vec<_> = out
            .iter()
            .filter_map(|r| match r {
                Request::Configure { pack_idx, changes } => Some((*pack_idx, changes.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            [(
                4,
                [("course.1".to_string(), want.as_bytes().to_vec())].into()
            )]
        );
        // The zone's new settings, then its answer.
        packs.settings(Some(4), Some(zone(3, want, true)));
        packs.configured(4, "ok");
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Saved for the zone".to_owned()), "{text:?}");
        assert!(
            text.contains(&"best -:--.--".to_owned()),
            "a new course has no best yet: {text:?}"
        );

        // A player the zone does not let configure gets no Setup.
        packs.settings(Some(4), Some(zone(3, want, false)));
        press(&mut packs, "F9");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"Only zone staff can set up courses here".to_owned()),
            "{text:?}"
        );
        assert!(
            !press(&mut packs, "S")
                .iter()
                .any(|r| matches!(r, Request::Configure { .. }))
        );

        // Leaving the arena drops the zone's courses: courses.lua's again.
        packs.settings(None, None);
        packs.arena(Some("scf"));
        assert!(hud_text(&mut packs).contains(&"Spine Loop".to_owned()));
    }

    /// Time Trial 1.4.0 races the course the arena's owner placed on its map,
    /// from the feature's pack choices in its settings (pack-settings 0.3.0):
    /// a start line of two tiles becomes a gate between them, wide enough to
    /// span both, and each checkpoint tile a gate around it. A value not in
    /// the store's form is skipped: courses.lua's course again.
    #[test]
    fn time_trial_races_the_course_placed_on_the_arenas_map() {
        use oss_sandbox::client::PackSettings;
        let placed = |revision: u32, entries: &[(&str, &str)]| PackSettings {
            revision,
            entries: entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
                .collect(),
            can_configure: false,
        };
        let free = always_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("scf"));
        // Start line from tile 495 to 501 on row 470: centres 7928 and 8024,
        // so a gate at 7976, 7528 of radius 48 + 8. Two checkpoints.
        packs.settings(
            Some(4),
            Some(placed(
                1,
                &[
                    ("feature.start", "495,470;501,470"),
                    ("feature.gates", "536,425;461,425"),
                ],
            )),
        );
        let mut last = None;
        let mut go = |packs: &mut Packs, dt: f64, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, dt, me, "scf", &free)
        };
        go(&mut packs, 0.5, at(7976.0, 7800.0));
        go(&mut packs, 0.5, at(7976.0, 7800.0));
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Arena course".to_owned()), "{text:?}");
        assert_eq!(
            go(&mut packs, 0.5, at(8020.0, 7528.0)),
            ["sounds/start.wav"],
            "the start gate spans the line, near its end too"
        );
        assert_eq!(go(&mut packs, 2.0, at(8584.0, 6808.0)), ["sounds/gate.wav"]);
        assert_eq!(go(&mut packs, 2.0, at(7384.0, 6808.0)), ["sounds/gate.wav"]);
        assert_eq!(go(&mut packs, 2.0, at(7976.0, 7528.0)), ["sounds/best.wav"]);

        // Not the store's form (a leading zero, a space, off the map, one tile
        // for a line): skipped, and courses.lua's course is raced.
        for (n, start) in [
            "0495,470;501,470",
            "495, 470;501,470",
            "495,470;501,1024",
            "495,470",
        ]
        .into_iter()
        .enumerate()
        {
            packs.settings(
                Some(4),
                Some(placed(2 + n as u32, &[("feature.start", start)])),
            );
            packs.arena(Some("scf"));
            let text = hud_text(&mut packs);
            assert!(text.contains(&"Spine Loop".to_owned()), "{start}: {text:?}");
            assert!(
                !text.contains(&"Arena course".to_owned()),
                "{start}: {text:?}"
            );
        }
    }

    /// Time Trial binds its Setup key only once the zone lets the player
    /// configure, so everyone else keeps the keys it would take; and Setup edits the
    /// zone's course even while the player races a course of their own.
    #[test]
    fn time_trial_setup_is_bound_for_staff_and_edits_beside_a_private_course() {
        use oss_sandbox::client::PackSettings;
        let course = "v1|Hall Run|7968,7520,80;8576,6800,80;7376,6800,80|";
        let zone = |can_configure: bool| PackSettings {
            revision: 2,
            entries: [("course.1".to_string(), course.as_bytes().to_vec())].into(),
            can_configure,
        };
        let free = default_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.settings(Some(4), Some(zone(false)));
        packs.arena(Some("scf"));
        let mut last = None;
        let mut go = |packs: &mut Packs, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, 0.5, me, "scf", &free);
        };
        go(&mut packs, at(7968.0, 7800.0));
        // Not staff: neither key Setup might take is taken (the editor
        // has F8).
        for key in ["F9", "F10"] {
            let (taken, _) = packs.key(key, true);
            packs.key(key, false);
            assert!(!taken, "{key} stays the player's");
        }

        // The zone now allows it: F9 is bound for Setup, F10 stays free.
        packs.settings(Some(4), Some(zone(true)));
        let press = route_key;

        // A course of the player's own, laid with the editor, is raced instead.
        press(&mut packs, "F8");
        go(&mut packs, at(2000.0, 2000.0));
        press(&mut packs, "A");
        go(&mut packs, at(2400.0, 2000.0));
        press(&mut packs, "A");
        press(&mut packs, "S");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"S again: save, best reset".to_owned()),
            "{text:?}"
        );
        press(&mut packs, "S");
        go(&mut packs, at(2000.0, 2100.0));
        assert!(hud_text(&mut packs).contains(&"Your course".to_owned()));

        // Setup still opens the zone's course, and saving it keeps its gates.
        let (taken, _) = press(&mut packs, "F9");
        assert!(taken);
        assert!(
            !press(&mut packs, "F10").0,
            "only one key is bound for Setup"
        );
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Zone setup: 3 gates".to_owned()), "{text:?}");
        press(&mut packs, "S");
        let sent: Vec<_> = press(&mut packs, "S")
            .1
            .into_iter()
            .filter_map(|r| match r {
                Request::Configure { changes, .. } => Some(changes),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            [[("course.1".to_string(), course.as_bytes().to_vec())].into()]
        );

        // When the settings are dropped (the connection closed), the pack's
        // zone courses go with them.
        packs.settings(None, None);
        assert!(packs.settings.is_empty());
        go(&mut packs, at(2000.0, 2100.0));
        assert!(hud_text(&mut packs).contains(&"Your course".to_owned()));
    }

    /// The keys a pack may not bind with the game's default key table, as
    /// the client works them out: the game's own bindings and the keys that
    /// type.
    fn default_reserved() -> BTreeSet<String> {
        use crate::game::input::{Action, Bindings, key_name};
        let bindings = Bindings::default();
        let mut keys = always_reserved();
        for action in Action::ALL {
            for b in bindings.get(action) {
                keys.insert(key_name(b.key));
            }
        }
        keys
    }

    /// A key pressed and let go, routed as the client routes it
    /// (`route_pack_keys`): to the pack holding the capture if it takes that
    /// key, as a letter to the pack whose menu key it is, or to the pack that
    /// bound it. Returns whether a pack took it, and the requests. Simpler
    /// than the client: no reserved-key check (a pack cannot bind one), no
    /// typing release for Space and the like, and no chat line, HUD editor
    /// or client menu to hold keys back; it also sends a key-up through
    /// [`Packs::key`], which Time Trial ignores.
    fn route_key(packs: &mut Packs, key: &str) -> (bool, Vec<Request>) {
        if packs.capture_held() && packs.captures(key) {
            return packs.captured_key(key);
        }
        if oss_sandbox::client::is_letter_key(key) {
            return packs.menu_key(key);
        }
        let (taken, mut out) = packs.key(key, true);
        out.extend(packs.key(key, false).1);
        (taken, out)
    }

    /// A pack that binds `keys` first, as other example packs do: menu
    /// keys for letters, bound keys for the rest.
    fn holding(keys: &[&str]) -> Pack {
        let binds: Vec<String> = keys
            .iter()
            .map(|k| {
                let f = if k.len() == 1 {
                    "bind_menu_key"
                } else {
                    "bind_key"
                };
                format!("assert(oss.{f}('{k}'))")
            })
            .collect();
        script_pack(&format!("function on_load() {} end", binds.join(" ")))
    }

    /// The HUD text of the last pack started, as [`hud_text`] gives the
    /// first's.
    fn last_hud_text(packs: &mut Packs) -> Vec<String> {
        packs.draw_hooks(Layer::Hud, SCREEN);
        let last = packs.list.last().expect("a pack");
        last.hud
            .iter()
            .filter_map(|op| match op {
                DrawOp::Panel { title: Some(t), .. } => Some(t.clone()),
                DrawOp::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// The key that opens Time Trial's editor (the last pack started), of
    /// those it may try: each is pressed in turn, and the first that opens
    /// it is closed again.
    fn time_trial_editor_key(packs: &mut Packs) -> Option<String> {
        packs.arena(Some("nowhere"));
        for key in ["F8", "F9", "F10"] {
            route_key(packs, key);
            let text = last_hud_text(packs);
            if text.iter().any(|t| t.starts_with("Course editor:")) {
                assert!(text.contains(&format!("Esc or {key} cancels")), "{text:?}");
                route_key(packs, key);
                assert!(
                    !last_hud_text(packs)
                        .iter()
                        .any(|t| t.starts_with("Course editor:"))
                );
                return Some(key.to_owned());
            }
        }
        None
    }

    /// Time Trial 1.5.0's editor key is F8, then F9 and F10, skipping those
    /// the game holds (a player's own bindings), and with none free it says
    /// so once, on the console. It never takes a letter, so no chat message
    /// opens it. A key from `bind_key` is shared: another pack binding F8
    /// to F10 leaves it F8, and a press reaches both packs.
    #[test]
    fn time_trial_editor_key_falls_back_past_the_games_keys() {
        let got = |others: &[&str], game: &[&str]| {
            let mut reserved = default_reserved();
            reserved.extend(game.iter().map(|k| k.to_string()));
            let mut packs = on_test_clock();
            if !others.is_empty() {
                packs.start(&holding(others), 3, reserved.clone());
            }
            packs.start(&load_example("time-trial"), 4, reserved.clone());
            let key = time_trial_editor_key(&mut packs);
            let said = packs
                .console_lines()
                .iter()
                .filter(|l| l.text.contains("no key is free"))
                .count();
            (key, said)
        };
        let key = |k: &str| (Some(k.to_owned()), 0);
        assert_eq!(got(&[], &[]), key("F8"));
        assert_eq!(got(&[], &["F8"]), key("F9"));
        assert_eq!(got(&[], &["F8", "F9"]), key("F10"));
        assert_eq!(got(&[], &["F8", "F9", "F10"]), (None, 1));
        assert_eq!(
            got(&["F8", "F9", "F10"], &[]),
            key("F8"),
            "shared with a pack"
        );
    }

    /// oss-client#699: entering an arena with no course, Time Trial draws no
    /// panel but says so once in a banner, with its editor key, or that none
    /// is free; an arena with a course shows no such banner.
    #[test]
    fn time_trial_says_once_that_an_arena_has_no_course() {
        let banner = |game: &[&str], arena: &str| {
            let mut reserved = default_reserved();
            reserved.extend(game.iter().map(|k| k.to_string()));
            let mut packs = on_test_clock();
            packs.start(&load_example("time-trial"), 4, reserved.clone());
            packs.arena(Some(arena));
            fly(
                &mut packs,
                &mut None,
                0.2,
                at(2000.0, 2000.0),
                arena,
                &reserved,
            );
            last_hud_text(&mut packs)
                .into_iter()
                .filter(|t| t.starts_with("No course here"))
                .collect::<Vec<_>>()
        };
        assert_eq!(banner(&[], "nowhere"), ["No course here: F8 lays one"]);
        assert_eq!(
            banner(&["F8", "F9", "F10"], "nowhere"),
            ["No course here, and no key is free for the editor"]
        );
        assert!(banner(&[], "scf").is_empty(), "scf has a course");

        // The zone's course arriving just after the entry (a connection's
        // first arena, with the pack already on disk) takes it down.
        let free = default_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("nowhere"));
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        let no_course = |packs: &mut Packs| {
            last_hud_text(packs)
                .iter()
                .any(|t| t.starts_with("No course here"))
        };
        assert!(no_course(&mut packs));
        packs.settings(
            Some(4),
            Some(oss_sandbox::client::PackSettings {
                revision: 1,
                entries: [(
                    "course.1".to_string(),
                    b"v1|Hall Run|7968,7520,80;8576,6800,80;7376,6800,80|".to_vec(),
                )]
                .into(),
                can_configure: false,
            }),
        );
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert!(!no_course(&mut packs), "{:?}", last_hud_text(&mut packs));
        assert!(
            last_hud_text(&mut packs)
                .iter()
                .any(|t| t.contains("Hall Run")),
            "the zone's course is raced: {:?}",
            last_hud_text(&mut packs)
        );
    }

    /// Zone staff with no course in the arena are told Setup's key too,
    /// whether the zone's settings came before the arena entry or just after
    /// it (the banner then changes for the time it had left, and goes when
    /// that is up); a player who may not set courses up is not. A banner
    /// still showing when the player enters the next arena goes.
    #[test]
    fn time_trial_tells_staff_setups_key_with_no_course() {
        let zone = |staff: bool| oss_sandbox::client::PackSettings {
            revision: 1,
            entries: Default::default(),
            can_configure: staff,
        };
        let free = default_reserved();
        let banner = |packs: &mut Packs| -> Vec<String> {
            last_hud_text(packs)
                .into_iter()
                .filter(|t| t.starts_with("No course here"))
                .collect()
        };
        let staff = "No course here: F8 lays one, F9 sets one for the zone";

        // Settings before the entry.
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.settings(Some(4), Some(zone(true)));
        packs.arena(Some("nowhere"));
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert_eq!(banner(&mut packs), [staff]);

        // Just after it: the banner gains Setup's key, and still goes five
        // seconds after the entry.
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("nowhere"));
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert_eq!(banner(&mut packs), ["No course here: F8 lays one"]);
        packs.settings(Some(4), Some(zone(true)));
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert_eq!(banner(&mut packs), [staff]);
        // 4.8 s after the entry it is still up, and by 5.1 s it is gone.
        fly(
            &mut packs,
            &mut None,
            4.4,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert_eq!(banner(&mut packs), [staff], "still within its five seconds");
        fly(
            &mut packs,
            &mut None,
            0.3,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert!(banner(&mut packs).is_empty(), "five seconds are up");
        // Settings once it has gone (a new revision, so the pack hears
        // them) show nothing again.
        let mut again = zone(true);
        again.revision = 2;
        packs.settings(Some(4), Some(again));
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert!(banner(&mut packs).is_empty(), "not shown again");

        // Not staff: no Setup key.
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("nowhere"));
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        packs.settings(Some(4), Some(zone(false)));
        fly(
            &mut packs,
            &mut None,
            0.2,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        assert_eq!(banner(&mut packs), ["No course here: F8 lays one"]);

        // The next arena, which has a course, takes a banner still showing
        // down.
        packs.arena(Some("scf"));
        fly(&mut packs, &mut None, 0.2, at(2000.0, 2000.0), "scf", &free);
        assert!(
            banner(&mut packs).is_empty(),
            "{:?}",
            last_hud_text(&mut packs)
        );
    }

    /// Setup never takes the editor's key: for zone staff the editor has F8
    /// and Setup the next free, F9. Setup closed by the zone gives the
    /// letters back.
    #[test]
    fn time_trial_setup_skips_the_editors_key() {
        let zone = PackSettings {
            revision: 2,
            entries: [(
                "course.1".to_string(),
                b"v1|Hall Run|7968,7520,80;8576,6800,80;7376,6800,80|".to_vec(),
            )]
            .into(),
            can_configure: true,
        };
        let free = default_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.settings(Some(4), Some(zone.clone()));
        packs.arena(Some("scf"));
        fly(&mut packs, &mut None, 0.5, at(7968.0, 7800.0), "scf", &free);
        route_key(&mut packs, "F8");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"Course editor: 3 gates".to_owned()),
            "{text:?}"
        );
        assert!(text.contains(&"Esc or F8 cancels".to_owned()), "{text:?}");
        route_key(&mut packs, "F9");
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Zone setup: 3 gates".to_owned()), "{text:?}");
        assert!(text.contains(&"Esc or F9 cancels".to_owned()), "{text:?}");

        // The zone stops allowing it: Setup closes and the letters go back.
        assert!(packs.capture_held());
        let revoked = PackSettings {
            revision: 3,
            can_configure: false,
            ..zone
        };
        packs.settings(Some(4), Some(revoked));
        assert!(!packs.capture_held(), "Setup closed gives the letters back");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"Setup closed: the zone no longer allows it".to_owned()),
            "{text:?}"
        );
    }

    /// The editor takes the keyboard's letters while it is open: A adds a
    /// gate, D takes the last off, Esc closes it unsaved. When the client
    /// hands the letters back (four seconds without one), the editor stays
    /// open, its letters do nothing, and the editor key takes them again.
    #[test]
    fn time_trial_editor_holds_the_letters_and_takes_them_back() {
        let free = default_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("nowhere"));
        let mut last = None;
        let mut go = |packs: &mut Packs, secs: f64, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, secs, me, "nowhere", &free);
        };
        go(&mut packs, 0.5, at(2000.0, 2000.0));
        assert!(route_key(&mut packs, "F8").0);
        assert!(packs.capture_held(), "the editor holds the letters");
        route_key(&mut packs, "A");
        go(&mut packs, 0.5, at(2400.0, 2000.0));
        route_key(&mut packs, "A");
        route_key(&mut packs, "A");
        route_key(&mut packs, "D");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"Course editor: 2 gates".to_owned()),
            "{text:?}"
        );
        assert!(
            text.contains(&"A add  D remove  S save".to_owned()),
            "{text:?}"
        );
        assert!(text.contains(&"Esc or F8 cancels".to_owned()), "{text:?}");

        // Flying to the next gate's place takes longer than the client's
        // idle time: it hands the letters back, and the editor stays open.
        go(&mut packs, 5.0, at(2800.0, 2000.0));
        assert!(!packs.capture_held());
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"Course editor: 2 gates".to_owned()),
            "{text:?}"
        );
        assert!(text.contains(&"F8 to go on editing".to_owned()), "{text:?}");
        assert!(!route_key(&mut packs, "A").0, "A is not the pack's now");
        assert!(route_key(&mut packs, "F8").0);
        assert!(packs.capture_held(), "F8 took the letters again");
        route_key(&mut packs, "A");
        assert!(hud_text(&mut packs).contains(&"Course editor: 3 gates".to_owned()));

        // Esc closes it unsaved (the arena has no course: nothing is drawn),
        // and the letters go back.
        route_key(&mut packs, "Esc");
        assert!(!packs.capture_held());
        assert_eq!(hud_text(&mut packs), Vec::<String>::new());

        // F8 while it holds the letters closes it too, unsaved.
        route_key(&mut packs, "F8");
        assert!(packs.capture_held());
        assert!(hud_text(&mut packs).contains(&"Course editor: 0 gates".to_owned()));
        route_key(&mut packs, "F8");
        assert!(!packs.capture_held());
        assert_eq!(hud_text(&mut packs), Vec::<String>::new());
    }

    /// The player writing a message while the editor holds the letters:
    /// a letter that is not the editor's hands everything typed since the
    /// letters were taken to the chat line (the capture ends, the editor
    /// stays open), and so does Space. Only the commands before it acted.
    #[test]
    fn time_trial_editor_hands_a_message_to_the_chat_line() {
        let free = default_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("nowhere"));
        fly(
            &mut packs,
            &mut None,
            0.5,
            at(2000.0, 2000.0),
            "nowhere",
            &free,
        );
        let chat = |out: &[Request]| -> Vec<String> {
            out.iter()
                .filter_map(|r| match r {
                    Request::ChatInput(t) => Some(t.clone()),
                    _ => None,
                })
                .collect()
        };
        route_key(&mut packs, "F8");
        route_key(&mut packs, "A");
        let (taken, out) = route_key(&mut packs, "H");
        assert!(taken);
        assert_eq!(chat(&out), ["ah"]);
        assert!(!packs.capture_held(), "the chat line has the keys");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"Course editor: 1 gates".to_owned()),
            "{text:?}"
        );
        assert!(text.contains(&"F8 to go on editing".to_owned()), "{text:?}");

        // Space ends the capture: what was typed goes to the line, and
        // nothing is saved by a word that ends in S.
        route_key(&mut packs, "F8");
        route_key(&mut packs, "S");
        let out = packs.release_capture_typing();
        assert_eq!(chat(&out), ["s"]);
        assert!(!packs.capture_held());
        route_key(&mut packs, "F8");
        route_key(&mut packs, "S");
        assert!(
            hud_text(&mut packs).contains(&"S again: drop yours".to_owned()),
            "a fresh capture asks again, and one gate is no course"
        );

        // Backspace takes a gate off and a letter off what goes back; a
        // digit is a message too.
        route_key(&mut packs, "A");
        route_key(&mut packs, "Backspace");
        let (_, out) = route_key(&mut packs, "7");
        assert_eq!(chat(&out), ["s7"]);
        assert!(hud_text(&mut packs).contains(&"Course editor: 1 gates".to_owned()));
    }

    /// Saving a course of the player's own resets their best lap on it, so
    /// the first S only says so, and A or D in between asks again.
    #[test]
    fn time_trial_editor_asks_before_saving() {
        let free = default_reserved();
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, free.clone());
        packs.arena(Some("nowhere"));
        let mut last = None;
        let mut go = |packs: &mut Packs, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, 0.5, me, "nowhere", &free);
        };
        go(&mut packs, at(2000.0, 2000.0));
        route_key(&mut packs, "F8");
        route_key(&mut packs, "A");
        go(&mut packs, at(2400.0, 2000.0));
        route_key(&mut packs, "A");
        route_key(&mut packs, "S");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"S again: save, best reset".to_owned()),
            "{text:?}"
        );
        assert!(
            text.contains(&"Course editor: 2 gates".to_owned()),
            "not saved yet"
        );
        route_key(&mut packs, "A");
        route_key(&mut packs, "S");
        route_key(&mut packs, "D");
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"Esc or F8 cancels".to_owned()),
            "D cleared it: {text:?}"
        );
        route_key(&mut packs, "S");
        route_key(&mut packs, "S");
        assert!(!packs.capture_held(), "saving gives the letters back");
        go(&mut packs, at(2000.0, 2100.0));
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Your course".to_owned()), "{text:?}");
        assert!(!packs.capture_held());
    }

    /// A best lap that Time Trial 1.0.0 saved for its one course (under
    /// `best:<arena>`, no course id) is still the best in 1.1.0, and a
    /// faster lap is measured against it.
    #[test]
    fn time_trial_keeps_a_best_saved_by_1_0_0() {
        use oss_sandbox::store::{Saved, Store};
        let root = std::env::temp_dir().join(format!("oss-tt-carry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut old = Store::default();
        old.set(b"best:scf", Some(Saved::Number(16.0)));
        let splits = b"3.00,6.00,9.00,12.00,15.00,16.00".to_vec();
        old.set(b"splits:scf", Some(Saved::Text(splits)));
        let dir = root.join("zone.test_5000");
        std::fs::create_dir_all(&dir).expect("data folder");
        std::fs::write(dir.join("pack-foundation.time-trial.dat"), old.to_bytes())
            .expect("saved data");

        let mut packs = on_test_clock();
        packs.set_data_root(Some(root.clone()));
        packs.set_zone(Some("zone.test:5000"));
        packs.start(&load_example("time-trial"), 4, reserved());
        packs.arena(Some("scf"));
        let r = reserved();
        let mut last = None;
        let mut go = |packs: &mut Packs, dt: f64, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, dt, me, "scf", &r);
        };
        go(&mut packs, 0.5, at(7968.0, 7800.0));
        go(&mut packs, 0.5, at(7968.0, 7800.0));
        let text = hud_text(&mut packs);
        assert!(text.contains(&"best 0:16.00".to_owned()), "{text:?}");
        // A lap at two seconds a gate beats the old best.
        go(&mut packs, 0.5, at(7968.0, 7520.0));
        for (x, y) in [
            (8576.0, 6800.0),
            (8576.0, 5360.0),
            (7968.0, 4896.0),
            (7376.0, 5360.0),
            (7376.0, 6800.0),
        ] {
            go(&mut packs, 2.0, at(x, y));
        }
        go(&mut packs, 1.0, at(7968.0, 7520.0));
        let text = hud_text(&mut packs);
        assert!(
            text.contains(&"New best  0:11.00  -5.00".to_owned()),
            "{text:?}"
        );
        drop(packs);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A course in `examples/time-trial`'s courses.lua: name, gates (x, y)
    /// and finish gate.
    type Course = (String, Vec<(f64, f64)>, (f64, f64));

    /// The `race` arena's courses, read from courses.lua so the test follows
    /// the gates if they are traced again.
    fn race_courses() -> Vec<Course> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/time-trial/scripts/courses.lua");
        let src = std::fs::read_to_string(path).expect("courses.lua");
        let body = &src[src.find("\n  race = {").expect("a race entry") + 1..];
        let xy = |s: &str| {
            let v: Vec<f64> = s
                .trim_matches(|c: char| !c.is_ascii_digit())
                .split(',')
                .map(|n| n.trim().parse().expect("a number"))
                .collect();
            (v[0], v[1])
        };
        let (mut out, mut name, mut gates) = (Vec::new(), String::new(), Vec::new());
        for line in body.lines().skip(1) {
            let t = line.trim();
            if line == "  }," {
                break;
            } else if let Some(n) = t.strip_prefix("name = '") {
                name = n.trim_end_matches("',").to_owned();
            } else if let Some(f) = t.strip_prefix("finish = ") {
                out.push((name.clone(), std::mem::take(&mut gates), xy(f)));
            } else if t.starts_with("{ ") && t.ends_with("},") {
                gates.push(xy(t));
            }
        }
        out
    }

    /// An arena with a list of courses: every START is live between laps,
    /// the one flown through is raced, a course with its own finish ends the
    /// lap there (gate 1 does not), each course keeps its own best, and
    /// skipping a gate doesn't finish.
    #[test]
    fn time_trial_races_the_course_whose_start_is_flown() {
        let courses = race_courses();
        let names: Vec<&str> = courses.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(
            names,
            ["Witch Doom West", "Witch Doom East", "Witch Doom South"]
        );
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, reserved());
        packs.arena(Some("race"));
        let r = reserved();
        let mut last = None;
        let mut go = |packs: &mut Packs, dt: f64, me: oss_sandbox::client::Player| {
            fly(packs, &mut last, dt, me, "race", &r)
        };
        let hub = (8192.0, 7200.0);
        go(&mut packs, 0.5, at(hub.0, hub.1));
        go(&mut packs, 0.5, at(hub.0, hub.1));
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Fly through a START".to_owned()), "{text:?}");
        assert!(
            text.contains(&"Witch Doom map by ZiGNoTZaG".to_owned()),
            "{text:?}"
        );
        assert_eq!(
            text.iter().filter(|t| *t == "START").count(),
            0,
            "off screen"
        );

        // East: its START starts it; every gate, then its finish, is a lap.
        let (_, east, east_finish) = &courses[1];
        assert_eq!(
            go(&mut packs, 0.5, at(east[0].0, east[0].1)),
            ["sounds/start.wav"]
        );
        assert!(hud_text(&mut packs).contains(&"Witch Doom East".to_owned()));
        let n = east.len();
        for (i, &(x, y)) in east[1..].iter().enumerate() {
            go(&mut packs, 1.0, at(x, y));
            let want = if i + 2 == n {
                "finish".to_owned()
            } else {
                format!("gate {}/{}", i + 2, n - 1)
            };
            assert!(hud_text(&mut packs).contains(&want), "{want}");
        }
        // Gate 1 again is not the finish on a course with its own.
        go(&mut packs, 1.0, at(east[0].0, east[0].1));
        assert!(hud_text(&mut packs).contains(&"finish".to_owned()));
        go(&mut packs, 1.0, at(east_finish.0, east_finish.1));
        let text = hud_text(&mut packs);
        let lap = format!("First lap  0:{:05.2}", n as f64 + 1.0);
        assert!(text.contains(&lap), "{lap}: {text:?}");
        // The lap is over: back to the STARTs, not straight into another.
        go(&mut packs, 0.5, at(hub.0, hub.1));
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Fly through a START".to_owned()), "{text:?}");

        // West has a best of its own, and its finish is no use before its
        // gates.
        let (_, west, west_finish) = &courses[0];
        go(&mut packs, 0.5, at(west[0].0, west[0].1));
        let text = hud_text(&mut packs);
        assert!(text.contains(&"Witch Doom West".to_owned()), "{text:?}");
        assert!(text.contains(&"best -:--.--".to_owned()), "{text:?}");
        assert!(text.contains(&format!("gate 1/{}", west.len() - 1)));
        go(&mut packs, 0.5, at(west_finish.0, west_finish.1));
        assert!(
            hud_text(&mut packs).contains(&format!("gate 1/{}", west.len() - 1)),
            "skipping the gates doesn't finish"
        );
    }

    /// Time Trial's "inside a wall" check as the game runs it online: the
    /// packs are started after the game is built with the arena's map (the
    /// pack takes the arena from `oss.arena_name()`). They see that map's
    /// walls from the first tick,
    /// so a course with a gate in a wall is "for another map". After an
    /// arena change they see no walls until the new map is in, so the check
    /// does not judge the new arena's course by the old arena's map.
    #[test]
    fn time_trial_finds_a_gate_in_a_wall_online() {
        use oss_sim::{ArenaSettings, TileMap, World};
        let world = |walls: &[(u16, u16)]| {
            let (map, _) = TileMap::from_entries(walls.iter().map(|&(x, y)| (x, y, 1)));
            World::new(map, ArenaSettings::sandbox(), 1)
        };
        // The `scf` course's third gate is at (8576, 5360): tile (536, 335).
        let walled = world(&[(536, 335)]);
        let open = world(&[]);
        let mut packs = on_test_clock();
        packs.start(&load_example("time-trial"), 4, reserved());
        let r = reserved();
        let me = at(7968.0, 7800.0);
        let mut last = None;
        let mut tick = |packs: &mut Packs, w: &World| {
            packs.set_walls_from(w, 0);
            fly(packs, &mut last, 0.5, me.clone(), "scf", &r);
            hud_text(packs)
        };
        let text = tick(&mut packs, &walled);
        assert!(text.contains(&"another map".to_owned()), "{text:?}");
        assert!(
            packs
                .console_text()
                .iter()
                .any(|l| l.contains("8576,5360") && l.contains("inside a wall")),
            "{:?}",
            packs.console_text()
        );

        // To another arena with the same name's course: until its map is
        // in, the old map's walls are not given and nothing is decided.
        packs.arena(None);
        let text = tick(&mut packs, &walled);
        assert!(text.contains(&"Fly through START".to_owned()), "{text:?}");
        packs.map_loaded();
        let text = tick(&mut packs, &open);
        assert!(text.contains(&"Fly through START".to_owned()), "{text:?}");
        assert!(!text.contains(&"another map".to_owned()), "{text:?}");
    }

    /// A hill `STATE` (spec page `hill`): ring at 7936,6752 radius 160,
    /// `owner` and `capturing` as given, contested if asked, target 300,
    /// freq 0 on 90 and freq 1 on 40.
    fn hill_state(owner: u16, capturing: u16, progress: u8, contested: bool) -> Vec<u8> {
        let mut b = vec![0x11, 0x00, 0x1f, 0x60, 0x1a, 0xa0, 0x00];
        b.extend_from_slice(&owner.to_le_bytes());
        b.extend_from_slice(&capturing.to_le_bytes());
        b.extend_from_slice(&[progress, u8::from(contested), 0x2c, 0x01, 2]);
        b.extend_from_slice(&[0, 0, 90, 0, 1, 0, 40, 0]);
        b
    }

    /// `examples/hill` draws what the zone's hill module sends and nothing
    /// else: who holds the ring, the scores, a banner and a tone for each
    /// take and win, and an arrow to the ring while it is off screen.
    #[test]
    fn the_hill_pack_shows_the_zones_hill() {
        let mut packs = on_test_clock();
        packs.start(&load_example("hill"), 4, reserved());
        packs.arena(Some("scf"));
        let me = player(1, 1); // freq 0, far from the ring
        let r = reserved();
        packs.tick(
            0.1,
            Some(me.clone()),
            std::slice::from_ref(&me),
            Shown::default(),
            Some("scf"),
            &r,
        );
        assert!(
            hud_text(&mut packs).is_empty(),
            "nothing before the zone says"
        );

        assert!(packs.ext(4, &hill_state(0, 0xFFFF, 0, false)).is_empty());
        let text = hud_text(&mut packs);
        for want in [
            "Hill  (first to 300)",
            "Held by your team",
            "You",
            "90",
            "Freq 1",
            "40",
        ] {
            assert!(text.contains(&want.to_owned()), "{want}: {text:?}");
        }
        assert!(
            text.iter().any(|t| t.starts_with("HILL ")),
            "an arrow to the ring: {text:?}"
        );

        // Freq 1 takes it from us; then we win a round.
        let out = packs.ext(4, &[0x12, 0x01, 0x01, 0x00]);
        assert_eq!(sounds(&out), ["sounds/lost.wav"]);
        assert!(hud_text(&mut packs).contains(&"Freq 1 took the hill from you".to_owned()));
        packs.ext(4, &hill_state(1, 0, 128, true));
        assert!(hud_text(&mut packs).contains(&"Contested!".to_owned()));
        let out = packs.ext(4, &[0x12, 0x02, 0x00, 0x00]);
        assert_eq!(sounds(&out), ["sounds/won.wav"]);
        assert!(hud_text(&mut packs).contains(&"Your team wins the round!".to_owned()));

        // Junk is ignored, and the hill goes away when the zone stops sending
        // (3 s on the pack's clock), the banner with it.
        for junk in [&[][..], &[0x11, 1, 2], &[0x12, 9, 0, 0], &[0x55; 40]] {
            assert!(packs.ext(4, junk).is_empty());
        }
        packs.test_now = Some(6000);
        packs.tick(
            6.0,
            Some(me.clone()),
            std::slice::from_ref(&me),
            Shown::default(),
            Some("scf"),
            &r,
        );
        assert!(
            hud_text(&mut packs).is_empty(),
            "{:?}",
            hud_text(&mut packs)
        );
    }

    /// `examples/hill` in a contested fight on the ring, on screen, at
    /// 100 Hz, with STATE as often as the spec allows (10 a second): the
    /// world hook runs once per message and the HUD twice, not on every
    /// tick, and no call overruns. 1.0.0 drew it all in the HUD on every
    /// tick, several hundred lines, and the CPU cap stopped it within a
    /// second (#246). Counts, the same on any machine; the CPU is printed.
    #[test]
    fn the_hill_pack_draws_a_contested_ring_only_when_told() {
        let mut packs = Packs::default();
        packs.start(&load_example("hill"), 4, reserved());
        packs.arena(Some("scf"));
        let mut sent = 0u32;
        let load = run_at_100hz(&mut packs, 3.0, |packs, t| {
            if t >= f64::from(sent) * 0.1 {
                sent += 1;
                packs.ext(4, &hill_state(1, 2, (sent * 7 % 250) as u8 + 2, true));
            }
            oss_sandbox::client::Player {
                alive: Some(true),
                on_screen: Some(true),
                ..at(7936.0, 6752.0)
            }
        });
        let per_state = |runs: f64| runs * 3.0 / f64::from(sent);
        eprintln!(
            "Hill, contested, at 100 Hz: {:.2} ms of CPU a second, {} STATEs, {:.1} world and {:.1} HUD runs a second",
            load.ms, sent, load.world_runs, load.hud_runs
        );
        let p = &packs.list[0];
        assert!(p.script.is_running(), "stopped: {:?}", p.script.disabled());
        assert_no_overrun(&packs);
        assert!(
            per_state(load.world_runs) <= 1.2,
            "the ring is drawn once a STATE: {:.1} world runs a second",
            load.world_runs
        );
        assert!(
            per_state(load.hud_runs) <= 2.4,
            "the HUD runs twice a STATE: {:.1} HUD runs a second",
            load.hud_runs
        );
        assert!(
            p.world.iter().any(|op| matches!(op, DrawOp::Line { .. })),
            "the ring is drawn"
        );
    }

    /// Where a world point marked by a pack lands on screen, frame by frame,
    /// while the camera moves (oss-client#244). Each frame the client hands
    /// the hooks that frame's camera, then draws. A world-layer shape is
    /// placed with that same camera, so it is on its point every frame at any
    /// frame rate. A HUD shape placed with `ui.from_world` is placed by the
    /// hook, which runs again only on a tick (100 Hz): above 100 frames a
    /// second it holds still between ticks while the camera moves on.
    #[test]
    fn a_world_layer_shape_stays_on_its_point_every_frame() {
        use super::{Draw, Layer as L};
        use crate::game::art::Art;
        use crate::game::view::Canvas;
        use crate::gfx::TextureId;
        const SRC: &str = "\
function on_draw_world(g)
  g.line(5040, 5000, 5000, 5040, {color = '#ffffff'})
end
function on_draw_hud(ui)
  local x1, y1 = ui.from_world(5040, 5000)
  local x2, y2 = ui.from_world(5000, 5040)
  ui.line(x1, y1, x2, y2, {color = '#ffffff'})
end";
        let art = Art::default();
        let files = BTreeMap::new();
        let sizes = BTreeMap::new();
        // the largest distance, in screen pixels, between where each shape is
        // drawn and where its world point is this frame
        let off_by = |rate: f64| -> (f32, f32) {
            let mut packs = Packs::default();
            let mut pack = script_pack(SRC);
            pack.manifest.api_version = 2;
            packs.start(&pack, 1, reserved());
            let (mut world_off, mut hud_off) = (0.0f32, 0.0f32);
            let frames = (rate * 1.5) as u32;
            for n in 1..=frames {
                let t = f64::from(n) / rate;
                // a ship crossing the point at 320 pixels a second, the camera on it
                let cam = (4760.0 + 320.0 * t as f32, 5000.0);
                let me = oss_sandbox::client::Player {
                    x: Some(f64::from(cam.0)),
                    y: Some(f64::from(cam.1)),
                    ..player(1, 1)
                };
                packs.tick(
                    1.0 / rate,
                    Some(me.clone()),
                    std::slice::from_ref(&me),
                    Shown::default(),
                    Some("Arena One"),
                    &reserved(),
                );
                let world = Canvas::new(&art, TextureId::for_test(0), (640, 480), 1, cam);
                let ui = Canvas::new(&art, TextureId::for_test(0), (640, 480), 1, cam);
                // as `draw_packs` builds it from the frame's canvases
                let screen = Screen {
                    camera_x: f64::from(world.cam.0),
                    camera_y: f64::from(world.cam.1),
                    zoom: f64::from(world.scale / ui.scale),
                    ..Screen::new(
                        f64::from(ui.view_w),
                        f64::from(ui.view_h),
                        f64::from(ui.scale),
                    )
                };
                packs.draw_hooks(L::World, screen);
                packs.draw_hooks(L::Hud, screen);
                let want = world.world_to(&ui, 5040.0, 5000.0);
                let p = &packs.list[0];
                let at = |layer, ops: &[DrawOp]| {
                    let Some(&DrawOp::Line { x1, y1, .. }) = ops.first() else {
                        panic!("no line on {layer:?}: {ops:?}");
                    };
                    let c = Draw {
                        layer,
                        world: &world,
                        ui: &ui,
                        pack_id: &p.pack_id,
                        files: &files,
                        sizes: &sizes,
                    };
                    let (x, y) = c.at(x1, y1);
                    (x - want.0).abs().max((y - want.1).abs())
                };
                world_off = world_off.max(at(L::World, &p.world));
                hud_off = hud_off.max(at(L::Hud, &p.hud));
            }
            assert!(p_running(&packs), "the pack stopped");
            (world_off, hud_off)
        };
        fn p_running(packs: &Packs) -> bool {
            packs.list[0].script.is_running()
        }
        for rate in [60.0, 120.0, 1000.0] {
            let (world, hud) = off_by(rate);
            assert!(
                world < 0.01,
                "at {rate} Hz the world-layer line was {world} px off its point"
            );
            if rate > 100.0 {
                // what the issue reported: the HUD line lags the camera by
                // up to a tick of travel (3.2 px at 320 px/s)
                assert!(hud > 1.0, "at {rate} Hz the HUD line was only {hud} px off");
            } else {
                assert!(hud <= 1.0, "at {rate} Hz the HUD line was {hud} px off");
            }
        }
    }

    /// The console keeps its newest lines and goes away after a while.
    #[test]
    fn the_console_keeps_its_newest_lines_for_a_while() {
        let mut c = super::Console::default();
        for i in 0..30 {
            c.push("P", &format!("line {i}"), true, 100);
        }
        let lines: Vec<String> = c.shown().map(|l| l.text.clone()).collect();
        assert_eq!(lines.len(), super::CONSOLE_LINES);
        assert_eq!(lines.last().unwrap(), "[P] line 29");
        assert!(c.visible(100 + super::CONSOLE_SHOW_MS - 1));
        assert!(!c.visible(100 + super::CONSOLE_SHOW_MS));
    }

    /// What a script prints is kept but never drawn: no overlay at the top
    /// of the screen for "press B". An error still shows, and later prints
    /// don't push it out of the overlay.
    #[test]
    fn prints_are_kept_but_not_shown() {
        let mut c = super::Console::default();
        c.print("Bots", "Bots: press B", 100);
        assert!(!c.visible(100), "a print alone shows nothing");
        assert_eq!(c.lines().count(), 1, "but it is kept");
        c.push("Bots", "error: main:3: oops", true, 200);
        for i in 0..30 {
            c.print("Bots", &format!("status {i}"), 300);
        }
        let shown: Vec<String> = c.shown().map(|l| l.text.clone()).collect();
        assert_eq!(shown, vec!["[Bots] error: main:3: oops".to_string()]);
        assert!(c.visible(200 + super::CONSOLE_SHOW_MS - 1));
        assert!(
            !c.visible(200 + super::CONSOLE_SHOW_MS),
            "prints don't keep it up"
        );
    }

    /// #441: the Console page's history keeps far more than the overlay,
    /// prints included, and drops the oldest past [`CONSOLE_HISTORY`].
    #[test]
    fn the_console_keeps_a_long_history_for_the_console_page() {
        let mut c = super::Console::default();
        for i in 0..super::CONSOLE_HISTORY + 5 {
            c.print("P", &format!("print {i}"), 100);
        }
        c.push("P", "error: boom", true, 200);
        let all: Vec<String> = c.lines().map(|l| l.text.clone()).collect();
        assert_eq!(all.len(), super::CONSOLE_HISTORY);
        assert_eq!(all[0], "[P] print 6");
        assert_eq!(all.last().unwrap(), "[P] error: boom");
        assert_eq!(c.shown().count(), 1, "the overlay still has the error only");
    }

    /// #441: under `--pack-watch` ([`Console::show_prints`]) prints are drawn
    /// at the top as they come, for the author at work.
    #[test]
    fn show_prints_draws_prints_at_the_top() {
        let mut packs = Packs::default();
        packs.show_prints(true);
        packs.console.print("Bots", "Bots: press B", 100);
        let shown: Vec<String> = packs.console.shown().map(|l| l.text.clone()).collect();
        assert_eq!(shown, ["[Bots] Bots: press B"]);
        assert!(packs.console.visible(100));
        assert_eq!(packs.console_lines().len(), 1);
        packs.show_prints(false);
        packs.console.print("Bots", "quiet", 200);
        assert_eq!(
            packs.console.shown().count(),
            1,
            "off again: kept, not drawn"
        );
        assert_eq!(packs.console_lines().len(), 2);
    }

    /// Flies `packs` at an uncapped frame rate on the test clock: `fps`
    /// frames a second for `secs` seconds of host time, however long they
    /// take, so the frames, ticks and instructions are the same on every
    /// machine. Returns the frames run.
    fn fly_uncapped_on_test_clock(packs: &mut Packs, secs: f64, fps: u64) -> u64 {
        let frames = (secs * fps as f64).round() as u64;
        let start = packs.test_now.expect("on the test clock");
        let dt = 1.0 / fps as f64;
        for i in 1..=frames {
            packs.test_now = Some(start + i * 1000 / fps);
            packs.tick(
                dt,
                Some(player(1, 1)),
                &[player(1, 1)],
                Shown::default(),
                Some("Arena One"),
                &reserved(),
            );
            packs.draw_hooks(Layer::World, SCREEN);
            packs.draw_hooks(Layer::Hud, SCREEN);
        }
        frames
    }

    /// A pack whose id and name are `id`, running `source`.
    fn named_pack(id: &str, source: &str) -> Pack {
        let mut pack = script_pack(source);
        pack.manifest.pack_id = id.into();
        pack.manifest.name = id.into();
        pack
    }

    /// The packs share one HUD slot board (#526). Of two packs asking for
    /// the radar the earlier has it; when it stops, the later one is told
    /// it got it, on the next tick. A pack the zone requires ranks ahead of
    /// it, whatever their order, and a reload drops what the old version
    /// asked for.
    #[test]
    fn packs_share_the_hud_slot_board() {
        const TAKES: &str = "heard = ''\n\
            function on_load()\n\
              local ok, why = oss.hud_take('radar')\n\
              heard = tostring(ok) .. (why and (' ' .. why) or '')\n\
            end\n\
            function on_hud_slot(n, ev)\n\
              heard = heard .. '; ' .. n .. ' ' .. ev.kind .. (ev.why and (' ' .. ev.why) or '')\n\
            end\n\
            function on_draw_hud(ui) ui.text(0, 0, heard) end";
        let pack = |id: &str, source: &str| {
            let mut pack = named_pack(id, source);
            pack.manifest.api_version = 2;
            pack
        };
        let me = player(1, 1);
        let tick = |packs: &mut Packs| {
            packs.tick(
                super::TICK_SECS,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("Arena One"),
                &reserved(),
            );
        };
        let heard = |packs: &mut Packs, id: &str| {
            packs.draw_hooks(Layer::Hud, SCREEN);
            let p = packs.list.iter().find(|p| p.pack_id == id).unwrap();
            match p.hud.first() {
                Some(DrawOp::Text { text, .. }) => text.clone(),
                other => panic!("{id}: {other:?}"),
            }
        };
        let mut packs = Packs::default();
        packs.start(&pack("test.first", TAKES), 1, reserved());
        packs.start(&pack("test.later", TAKES), 2, reserved());
        assert_eq!(heard(&mut packs, "test.first"), "true");
        assert_eq!(heard(&mut packs, "test.later"), "false earlier");
        packs.stop("test.first");
        tick(&mut packs);
        assert_eq!(heard(&mut packs, "test.later"), "false earlier; radar got");

        // Started last, but the zone requires it.
        packs.start(&pack("test.zone", TAKES), 3, reserved());
        assert_eq!(heard(&mut packs, "test.zone"), "false earlier");
        packs.set_required(BTreeSet::from(["test.zone".to_string()]));
        tick(&mut packs);
        assert_eq!(heard(&mut packs, "test.zone"), "false earlier; radar got");
        assert_eq!(
            heard(&mut packs, "test.later"),
            "false earlier; radar got; radar lost zone_pack"
        );

        // Its new version asks for nothing: the radar goes back.
        let quiet = "heard = 'reloaded'\nfunction on_draw_hud(ui) ui.text(0, 0, heard) end";
        packs.reload(&pack("test.zone", quiet));
        tick(&mut packs);
        assert_eq!(heard(&mut packs, "test.zone"), "reloaded");
        assert_eq!(
            heard(&mut packs, "test.later"),
            "false earlier; radar got; radar lost zone_pack; radar got"
        );
    }

    /// #522: the player's HUD style starts with the HUD part of the API
    /// only, ranks ahead of the other packs and behind the zone's required
    /// ones (even when the zone lists the style as required), and its
    /// buttons take no clicks.
    #[test]
    fn the_hud_style_ranks_as_a_style_with_the_hud_api_only() {
        const TAKES: &str = "heard = ''\n\
            function on_load()\n\
              heard = type(oss.send) .. ' ' .. type(oss.bind_key) .. ' ' .. type(oss.hud_take)\n\
              local ok, why = oss.hud_take('radar')\n\
              heard = heard .. ' ' .. tostring(ok) .. (why and (' ' .. why) or '')\n\
            end\n\
            function on_hud_slot(n, ev)\n\
              heard = heard .. '; ' .. n .. ' ' .. ev.kind .. (ev.why and (' ' .. ev.why) or '')\n\
            end\n\
            function on_ui_event(ev) heard = heard .. '; clicked' end\n\
            function on_draw_hud(ui) ui.text(0, 0, heard) end";
        let pack = |id: &str| {
            let mut pack = named_pack(id, TAKES);
            pack.manifest.api_version = 2;
            pack
        };
        let me = player(1, 1);
        let tick = |packs: &mut Packs| {
            packs.tick(
                super::TICK_SECS,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("Arena One"),
                &reserved(),
            );
        };
        let heard = |packs: &mut Packs, id: &str| {
            packs.draw_hooks(Layer::Hud, SCREEN);
            let p = packs.list.iter().find(|p| p.pack_id == id).unwrap();
            match p.hud.first() {
                Some(DrawOp::Text { text, .. }) => text.clone(),
                other => panic!("{id}: {other:?}"),
            }
        };
        let mut packs = Packs::default();
        packs.start(&pack("test.plain"), 1, reserved());
        assert_eq!(
            heard(&mut packs, "test.plain"),
            "function function function true"
        );
        // The style starts later, as the style: it has no oss.send nor
        // oss.bind_key, and takes the radar from the plain pack.
        packs.set_style(Some("test.style".into()));
        packs.start(&pack("test.style"), 2, reserved());
        tick(&mut packs);
        assert_eq!(heard(&mut packs, "test.style"), "nil nil function true");
        assert_eq!(
            heard(&mut packs, "test.plain"),
            "function function function true; radar lost style"
        );
        // The zone requires another pack here, and lists the style too: the
        // style still ranks as one, behind the required pack.
        packs.start(&pack("test.zone"), 3, reserved());
        packs.set_required(BTreeSet::from([
            "test.zone".to_string(),
            "test.style".to_string(),
        ]));
        tick(&mut packs);
        assert_eq!(
            heard(&mut packs, "test.style"),
            "nil nil function true; radar lost zone_pack"
        );
        assert_eq!(
            heard(&mut packs, "test.zone"),
            "function function function false style; radar got"
        );
        // Its button takes no click, and its on_ui_event never runs.
        let r = super::Rect::new(0.0, 0.0, 10.0, 10.0);
        let style = packs
            .list
            .iter()
            .position(|p| p.pack_id == "test.style")
            .unwrap();
        packs.list[style].buttons = vec![(r, "b".to_string())];
        assert!(
            !packs.click(1.0, 1.0).0,
            "the style's button took the click"
        );
        assert_eq!(
            heard(&mut packs, "test.style"),
            "nil nil function true; radar lost zone_pack"
        );
    }

    /// A pack that failed to load leaves the HUD slot board; reloaded with
    /// a version that works, it joins again and can take slots and add
    /// panels, as a fresh start can (the `--pack-watch` path).
    #[test]
    fn a_pack_reloaded_after_failing_takes_slots_and_adds_panels() {
        let mut broken = named_pack("test.watch", "function on_load( end");
        broken.manifest.api_version = 2;
        let mut packs = Packs::default();
        packs.start(&broken, 1, reserved());
        let me = player(1, 1);
        packs.tick(
            super::TICK_SECS,
            Some(me.clone()),
            std::slice::from_ref(&me),
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert!(!packs.list[0].script.is_running(), "the broken one stopped");
        let mut fixed = named_pack(
            "test.watch",
            "heard = ''\n\
             function on_load()\n\
               local ok, why = oss.hud_take('radar')\n\
               local p, full = oss.hud_panel('flags', { w = 96, h = 24, place = { anchor = 'tr' } })\n\
               heard = tostring(ok) .. ' ' .. tostring(why) .. ' ' .. tostring(p) .. ' ' .. tostring(full)\n\
             end\n\
             function on_draw_hud(ui)\n\
               local f = ui.slot('test.watch:flags')\n\
               ui.text(0, 0, heard .. ' ' .. (f and 'panel' or 'nil'))\n\
             end",
        );
        fixed.manifest.api_version = 2;
        packs.reload(&fixed);
        assert!(packs.list[0].script.is_running());
        packs.draw_hooks(Layer::Hud, SCREEN);
        match packs.list[0].hud.first() {
            Some(DrawOp::Text { text, .. }) => assert_eq!(text, "true nil true nil panel"),
            other => panic!("{other:?}"),
        }
    }

    /// `on_hud_slot` tells the net change since the pack last heard, once:
    /// a pack that takes and releases a slot over and over within a tick
    /// makes no calls for the pack waiting on it, and a reload whose
    /// `on_load` adds a panel and then takes the slot again makes none
    /// either (#568 review).
    #[test]
    fn on_hud_slot_tells_only_the_net_change() {
        const WAITS: &str = "heard = ''\n\
            function on_load() oss.hud_take('radar') end\n\
            function on_hud_slot(n, ev) heard = heard .. n .. ' ' .. ev.kind .. ';' end\n\
            function on_draw_hud(ui) ui.text(0, 0, heard) end";
        const FIRST: &str = "function on_load()\n\
              oss.hud_panel('flags', { w = 96, h = 24, place = { anchor = 'tr' } })\n\
              oss.hud_take('radar')\n\
            end\n\
            function on_tick()\n\
              for i = 1, 50 do oss.hud_release('radar'); oss.hud_take('radar') end\n\
            end\n\
            function on_draw_hud(ui) end";
        let pack = |id: &str, source: &str| {
            let mut pack = named_pack(id, source);
            pack.manifest.api_version = 2;
            pack
        };
        let me = player(1, 1);
        let tick = |packs: &mut Packs| {
            packs.tick(
                super::TICK_SECS,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("Arena One"),
                &reserved(),
            );
        };
        let heard = |packs: &mut Packs| {
            packs.draw_hooks(Layer::Hud, SCREEN);
            let p = packs
                .list
                .iter()
                .find(|p| p.pack_id == "test.waits")
                .unwrap();
            match p.hud.first() {
                Some(DrawOp::Text { text, .. }) => text.clone(),
                other => panic!("{other:?}"),
            }
        };
        let mut packs = Packs::default();
        packs.start(&pack("test.first", FIRST), 1, reserved());
        packs.start(&pack("test.waits", WAITS), 2, reserved());
        for _ in 0..3 {
            tick(&mut packs);
        }
        assert_eq!(heard(&mut packs), "", "the loop is no change");
        packs.reload(&pack("test.first", FIRST));
        tick(&mut packs);
        assert_eq!(heard(&mut packs), "", "nor is the reload");
        // A real change is still told, once.
        packs.stop("test.first");
        tick(&mut packs);
        tick(&mut packs);
        assert_eq!(heard(&mut packs), "radar got;");
    }

    /// A HUD hook that reads `ui.slot` runs again when the slots move, as it
    /// does when the screen changes, without running on every tick (#526).
    #[test]
    fn a_hud_reading_ui_slot_runs_when_the_slots_move() {
        use oss_sandbox::hud_slots::{Anchor, Classic, Pin, Place, Rect, Slot, State};
        let mut packs = Packs::default();
        let mut pack = named_pack(
            "test.slot",
            "function on_draw_hud(ui)\n  ui.rect(ui.slot('radar').x, 0, 4, 4)\nend",
        );
        pack.manifest.api_version = 2;
        packs.start(&pack, 1, reserved());
        let x = |packs: &mut Packs| {
            packs.draw_hooks(Layer::Hud, SCREEN);
            match packs.list[0].hud.first() {
                Some(DrawOp::Rect { x, .. }) => *x as i32,
                other => panic!("{other:?}"),
            }
        };
        let mut classic = Classic {
            screen: (640, 480),
            ..Classic::default()
        };
        classic.rects[Slot::Radar as usize] = Rect::new(526, 366, 114, 114);
        packs.hud_board().set_view(classic, &State::default());
        assert_eq!(x(&mut packs), 526);
        assert_eq!(x(&mut packs), 526, "nothing moved: kept");
        // The player pins the radar at the bottom left.
        let mut pinned = State::default();
        pinned.pins.insert(
            "radar".into(),
            Pin {
                place: Some(Place {
                    anchor: Anchor::BL,
                    dx: 0,
                    dy: 0,
                }),
                ..Pin::default()
            },
        );
        packs.hud_board().set_view(classic, &pinned);
        assert_eq!(x(&mut packs), 0, "drawn again where it is now");
    }

    /// A HUD hook that reads `ui.ref` runs again when the HUD's points move,
    /// not on every tick (#395).
    #[test]
    fn a_hud_reading_ui_ref_runs_when_the_points_move_not_every_tick() {
        let mut packs = Packs::default();
        let mut pack = named_pack(
            "test.refs",
            "local n = 0\nfunction on_draw_hud(g)\n  local _ = g.ref('energy_below')\n  n = n + 1\n  g.rect(n, 0, 4, 4)\nend",
        );
        pack.manifest.api_version = 2;
        packs.start(&pack, 1, reserved());
        let runs = |packs: &Packs| match packs.list[0].hud.first() {
            Some(DrawOp::Rect { x, .. }) => *x as u32,
            other => panic!("{other:?}"),
        };
        let mut points = [(0.0, 0.0); 12];
        points[6] = (320.0, 28.0);
        let me = player(1, 1);
        let frame = |packs: &mut Packs, points: [(f32, f32); 12], half: f32| {
            oss_sandbox::client::publish_hud_refs(points, half);
            packs.tick(
                super::TICK_SECS,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("Arena One"),
                &reserved(),
            );
            packs.draw_hooks(Layer::Hud, SCREEN);
        };
        for _ in 0..5 {
            frame(&mut packs, points, 240.0);
        }
        assert_eq!(runs(&packs), 1, "drew once, then kept it");
        // the energy bar goes (spectating): the points moved, so it runs once
        frame(&mut packs, points, 0.0);
        assert_eq!(runs(&packs), 2);
        frame(&mut packs, points, 0.0);
        assert_eq!(runs(&packs), 2);
    }

    /// Draw hooks run after a call into the pack, on a screen change, and
    /// on every tick only while their last run read state that changes every
    /// tick ("When draw hooks run", lua-client-api 0.14).
    #[test]
    fn draw_hooks_run_on_ticks_only_when_they_read_what_ticks_change() {
        // Each pack draws a rectangle at x = how many times its hook ran.
        let mut packs = Packs::default();
        let sources = [
            ("test.still", ""),
            ("test.reader", "local _ = oss.visible_players()\n  "),
            ("test.ticker", ""),
            ("test.selected", "local _ = oss.selected()\n  "),
            ("test.api1", ""),
        ];
        for (i, (id, read)) in sources.into_iter().enumerate() {
            let tick = if id == "test.ticker" {
                "function on_tick(dt) end\n"
            } else {
                ""
            };
            let mut pack = named_pack(
                id,
                &format!(
                    "local n = 0\n{tick}function on_draw_world(g)\n  {read}n = n + 1\n  g.rect(n, 0, 4, 4)\nend"
                ),
            );
            pack.manifest.api_version = if id == "test.api1" { 1 } else { 2 };
            packs.start(&pack, i as u16 + 1, reserved());
        }
        let runs = |packs: &Packs, i: usize| match packs.list[i].world.first() {
            Some(DrawOp::Rect { x, .. }) => *x as u32,
            other => panic!("{other:?}"),
        };
        let me = player(1, 1);
        let frame = |packs: &mut Packs, screen: Screen| {
            packs.tick(
                super::TICK_SECS,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("Arena One"),
                &reserved(),
            );
            packs.draw_hooks(Layer::World, screen);
        };
        for _ in 0..5 {
            frame(&mut packs, SCREEN);
        }
        assert_eq!(runs(&packs, 0), 1, "drew once, then kept it");
        assert_eq!(runs(&packs, 1), 5, "it reads the players");
        assert_eq!(runs(&packs, 2), 5, "it has on_tick");
        assert_eq!(runs(&packs, 3), 5, "it reads the selection");
        assert_eq!(runs(&packs, 4), 5, "an API 1 pack draws as before");

        // A screen of another size, and DATA, make it due again.
        let bigger = Screen::new(800.0, 600.0, 1.0);
        frame(&mut packs, bigger);
        assert_eq!(runs(&packs, 0), 2);
        frame(&mut packs, bigger);
        assert_eq!(runs(&packs, 0), 2);
        packs.ext(1, b"x");
        frame(&mut packs, bigger);
        assert_eq!(runs(&packs, 0), 3);

        // An arena change, though the pack has no arena hooks: its elements
        // were cleared, and it draws again.
        packs.arena(None);
        packs.map_loaded();
        packs.arena(Some("Arena Two"));
        frame(&mut packs, bigger);
        assert_eq!(runs(&packs, 0), 4);
        frame(&mut packs, bigger);
        assert_eq!(runs(&packs, 0), 4);

        // A player leaving drops shapes following them until the hook runs
        // again.
        packs.player_left(7);
        assert!(
            packs
                .list
                .iter()
                .all(|p| p.gone.iter().all(|g| g.contains(&7)))
        );
        frame(&mut packs, bigger);
        assert!(
            !packs.list[1].gone[super::pack_fx::slot(Layer::World)].contains(&7),
            "redrawn"
        );
        assert!(
            packs.list[0].gone[super::pack_fx::slot(Layer::World)].contains(&7),
            "not redrawn"
        );
    }

    /// A shape with `follow` is placed from where its ship is drawn, and not
    /// drawn while the ship isn't.
    #[test]
    fn a_followed_shape_is_placed_from_its_ship() {
        let ships: std::collections::HashMap<u16, (f64, f64)> = [(2, (8300.0, 8100.0))].into();
        let style = |follow| oss_sandbox::graphics::Style {
            follow,
            ..oss_sandbox::graphics::Style::default()
        };
        let look = super::Look {
            dx: 3.0,
            dy: -1.0,
            ..super::Look::PLAIN
        };
        let none = std::collections::HashSet::new();
        let at = super::follow(&ships, &none, Some(&style(Some(2))), look).unwrap();
        assert_eq!((at.dx, at.dy), (8303.0, 8099.0));
        assert_eq!(
            super::follow(&ships, &none, Some(&style(Some(9))), look),
            None
        );
        assert_eq!(
            super::follow(&ships, &none, Some(&style(None)), look),
            Some(look)
        );
        assert_eq!(super::follow(&ships, &none, None, look), Some(look));
        // Its player left: not drawn, even on a ship that has its pid.
        let left: std::collections::HashSet<u16> = [2].into();
        assert_eq!(
            super::follow(&ships, &left, Some(&style(Some(2))), look),
            None
        );

        // The client keeps where each ship on screen is from the last tick.
        let mut packs = Packs::default();
        let off = oss_sandbox::client::Player {
            on_screen: Some(false),
            ..player(3, 1)
        };
        let on = oss_sandbox::client::Player {
            on_screen: Some(true),
            ..player(2, 1)
        };
        packs.tick(
            super::TICK_SECS,
            None,
            &[on, off],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert_eq!(packs.ships.get(&2), Some(&(512.0, 512.0)));
        assert_eq!(packs.ships.get(&3), None, "a radar dot is not drawn");
    }

    /// oss-client#241: a shape following a moving ship stays on the ship's
    /// sprite in every frame between ticks. The sprite is drawn between the
    /// ship's last two ticks (`lerp_pos`); the shape used to stay at the
    /// latest tick, ahead of the sprite by up to a tick of motion, and
    /// shimmered against it as the ship flew.
    #[test]
    fn a_followed_shape_moves_with_its_drawn_ship() {
        use oss_sim::fixed::Pos;
        use oss_sim::{ArenaSettings, TileMap, World};
        let mut world = World::new(TileMap::empty(), ArenaSettings::sandbox(), 1);
        let i = world.add_remote_ship(2, 0, 0);
        // Flying right at 6 pixels a tick.
        world.ships[i].prev_pos = Pos::from_pixels(8000, 8000);
        world.ships[i].pos = Pos::from_pixels(8006, 8000);
        let mut packs = Packs::default();
        let seen = oss_sandbox::client::Player {
            on_screen: Some(true),
            x: Some(8006.0),
            y: Some(8000.0),
            ..player(2, 0)
        };
        packs.tick(
            super::TICK_SECS,
            None,
            &[seen],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        let style = oss_sandbox::graphics::Style {
            follow: Some(2),
            ..oss_sandbox::graphics::Style::default()
        };
        let none = std::collections::HashSet::new();
        let ship = &world.ships[i];
        for alpha in [0.0, 0.25, 0.5, 0.75, 1.0] {
            packs.place_ships(&world, alpha);
            let at = super::follow(&packs.ships, &none, Some(&style), super::Look::PLAIN).unwrap();
            let (x, y) = crate::game::view::lerp_pos(ship.prev_pos, ship.pos, alpha);
            assert_eq!((at.dx, at.dy), (x as f64, y as f64), "alpha {alpha}");
        }
        // A ship the tick did not see stays out, wherever it is drawn.
        world.add_remote_ship(5, 0, 0);
        packs.place_ships(&world, 0.5);
        assert_eq!(packs.ships.get(&5), None);
    }

    /// oss-client#106: an uncapped frame rate must not push light per-frame
    /// hooks (Arena Clock, empty hooks) over the budget, while a pack that
    /// really does too much is still stopped: one whose hooks each run a long
    /// loop (the per-second budget), and one that never returns (the per-call
    /// budget).
    ///
    /// It runs on the test clock, 2000 frames a second for 4 s, so every
    /// machine runs the same frames, ticks and instructions (oss-client#343:
    /// on wall-clock time a slow runner ran fewer). The light packs and the
    /// endless loop keep every default limit, the wall-clock backstops too.
    /// The heavy pack runs without the backstops, as the conformance vectors
    /// do: on a slow machine its 50 000-step loops can reach 200 ms of
    /// wall-clock time in a second before they reach a million instructions,
    /// and it is the instruction budget this test checks it against.
    #[test]
    fn an_uncapped_frame_rate_stops_only_packs_that_use_too_much_time() {
        let mut packs = Packs::default();
        packs.test_now = Some(0);
        packs.test_limits.insert(
            "test.heavy".into(),
            oss_sandbox::Limits {
                wall_per_second: None,
                call_time: None,
                ..oss_sandbox::Limits::default()
            },
        );
        packs.start(&load_example("arena-clock"), 1, reserved());
        packs.start(
            &named_pack(
                "test.empty",
                "function on_tick(dt) end\nfunction on_draw_hud(ui) end\nfunction on_draw_world(g) end",
            ),
            2,
            reserved(),
        );
        packs.start(
            &named_pack(
                "test.heavy",
                "local function work() local n = 0 for i = 1, 50000 do n = n + i end return n end\n\
                 function on_tick(dt) work() end\nfunction on_draw_hud(ui) work() end",
            ),
            3,
            reserved(),
        );
        packs.start(
            &named_pack(
                "test.busy",
                "function on_draw_hud(ui) while true do end end",
            ),
            4,
            reserved(),
        );
        let frames = fly_uncapped_on_test_clock(&mut packs, 4.0, 2000);
        assert_eq!(frames, 8000);
        let state = |id: &str| {
            let p = packs.list.iter().find(|p| p.pack_id == id).unwrap();
            (p.script.is_running(), p.script.disabled().cloned())
        };
        for id in ["example.arena-clock", "test.empty"] {
            let (running, why) = state(id);
            assert!(running, "{id} stopped after {frames} frames: {why:?}");
        }
        for id in ["test.heavy", "test.busy"] {
            let (running, why) = state(id);
            assert!(!running, "{id} still running after {frames} frames");
            assert_eq!(
                why.map(|f| f.class),
                Some(oss_sandbox::ErrorClass::Budget),
                "{id}"
            );
        }
        let (_, heavy) = state("test.heavy");
        assert!(
            heavy
                .unwrap()
                .message
                .contains("instructions in one second"),
            "stopped by the per-second budget"
        );
    }

    /// `examples/kill-streak` works from `on_kill` alone: the second and
    /// later kills in a row show a banner and a rising tone, a death resets
    /// the count, and `!streak` in open chat (never a private message) shows
    /// the arena's streaks.
    #[test]
    fn the_kill_streak_example_counts_from_on_kill() {
        use oss_sandbox::client::{ChatKind, GameEvent};
        let mut packs = Packs::default();
        packs.start(&load_example("kill-streak"), 1, reserved());
        let me = player(5, 1);
        packs.tick(
            0.02,
            Some(me.clone()),
            std::slice::from_ref(&me),
            Shown::default(),
            Some("0"),
            &reserved(),
        );
        let kill = |packs: &mut Packs, killer: i64, killed: i64| {
            sounds(&packs.game(&GameEvent::Kill {
                killer: player(killer, 1),
                killed: player(killed, 2),
                bounty: 10,
                flags: 0,
            }))
        };
        let hud_text = |packs: &mut Packs| -> Vec<String> {
            packs.draw_hooks(Layer::Hud, SCREEN);
            packs.list[0]
                .hud
                .iter()
                .filter_map(|op| match op {
                    DrawOp::Text { text, .. } => Some(text.clone()),
                    DrawOp::Panel { title: Some(t), .. } => Some(t.clone()),
                    _ => None,
                })
                .collect()
        };
        assert!(kill(&mut packs, 5, 9).is_empty(), "one kill is no streak");
        assert!(hud_text(&mut packs).is_empty());
        assert_eq!(kill(&mut packs, 5, 9), ["sounds/streak2.wav"]);
        assert_eq!(hud_text(&mut packs), ["Double kill!"]);
        assert_eq!(kill(&mut packs, 5, 7), ["sounds/streak3.wav"]);
        assert_eq!(kill(&mut packs, 5, 9), ["sounds/streak4.wav"]);
        assert_eq!(hud_text(&mut packs), ["4 kills in a row!"]);
        // Another player's kills are counted, but make no sound for you.
        assert!(kill(&mut packs, 7, 9).is_empty());
        assert!(kill(&mut packs, 7, 9).is_empty());
        // Your death ends your streak; the next kill starts again at one.
        assert!(kill(&mut packs, 9, 5).is_empty());
        assert_eq!(hud_text(&mut packs), ["Your streak of 4 is over"]);
        assert!(kill(&mut packs, 5, 9).is_empty());

        let chat = |packs: &mut Packs, kind: ChatKind| {
            packs.game(&GameEvent::Chat {
                kind,
                from: Some(player(9, 2)),
                text: "!streak".into(),
            });
        };
        // The banner has run out by now.
        for _ in 0..400 {
            packs.tick(
                0.01,
                Some(me.clone()),
                std::slice::from_ref(&me),
                Shown::default(),
                Some("0"),
                &reserved(),
            );
        }
        chat(&mut packs, ChatKind::Private);
        assert!(
            hud_text(&mut packs).is_empty(),
            "private chat never reaches a pack"
        );
        chat(&mut packs, ChatKind::Public);
        assert_eq!(hud_text(&mut packs), ["Streaks", "Pilot7  2"]);
    }

    // --- the Voice Menu pack (packs/voice-menu) ------------------------------

    fn voice_menu() -> Pack {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/voice-menu");
        oss_session::pack::load_local(&dir).expect("the Voice Menu pack loads")
    }

    fn sent(out: &[Request]) -> Vec<Vec<u8>> {
        out.iter()
            .filter_map(|r| match r {
                Request::Send { payload, .. } => Some(payload.clone()),
                _ => None,
            })
            .collect()
    }

    fn started_voice_menu() -> Packs {
        let mut packs = Packs::default();
        packs.start(&voice_menu(), 2, reserved());
        packs.arena(Some("Arena One"));
        packs
    }

    /// A pack whose F8 takes the capture (an editing one when `edit`) and
    /// that writes every key it gets on the HUD.
    fn capturing(edit: bool) -> Packs {
        let source = format!(
            "local seen = {{}}\n\
             function on_load() oss.bind_menu_key('F8') end\n\
             function on_ui_event(ev)\n\
               if ev.kind == 'key' and ev.down then\n\
                 if ev.key == 'F8' then oss.capture_keys({{ edit = {edit} }}) end\n\
                 seen[#seen + 1] = ev.key\n\
               end\n\
             end\n\
             function on_draw_hud(ui) ui.text(0, 0, table.concat(seen, ' ')) end"
        );
        let mut packs = Packs::default();
        packs.start(&script_pack(&source), 2, reserved());
        packs.arena(Some("Arena One"));
        packs.key("F8", true);
        packs.key("F8", false);
        assert!(packs.capture_held());
        packs
    }

    /// A pack `id` whose `key` asks for a capture (an editing one when
    /// `edit`) and prints whether it got it, and prints every other key.
    fn asking(id: &str, key: &str, edit: bool) -> Pack {
        named_pack(
            id,
            &format!(
                "function on_load() oss.bind_menu_key('{key}') end\n\
                 function on_ui_event(ev)\n\
                   if ev.kind == 'key' and ev.down then\n\
                     if ev.key == '{key}' then\n\
                       print('{id} took ' .. tostring(oss.capture_keys({{ edit = {edit} }})))\n\
                     else print('{id} got ' .. ev.key) end\n\
                   end\n\
                 end"
            ),
        )
    }

    fn press(packs: &mut Packs, key: &str) {
        packs.key(key, true);
        packs.key(key, false);
    }

    /// #416 review: while one pack holds the capture another cannot take
    /// one, plain or editing, so its keys never go to the wrong pack and an
    /// editing capture asked for by another pack masks nothing.
    #[test]
    fn a_pack_cannot_take_the_capture_another_holds() {
        let mut packs = Packs::default();
        packs.start(&asking("test.plain", "F8", false), 2, reserved());
        packs.start(&asking("test.edit", "F9", true), 3, reserved());
        packs.arena(Some("Arena One"));

        // The plain capture first: the editing one is refused.
        press(&mut packs, "F8");
        press(&mut packs, "F9");
        let log = packs.console_text();
        assert!(
            log.iter().any(|l| l.ends_with("test.plain took true")),
            "{log:?}"
        );
        assert!(
            log.iter().any(|l| l.ends_with("test.edit took false")),
            "{log:?}"
        );
        assert!(!packs.edit_capture_held(), "nothing masks the arrows");
        assert!(!packs.captures("Enter") && !packs.captures("Up"));
        assert!(!packs.captured_key("Enter").0);
        assert!(packs.captured_key("X").0);
        let log = packs.console_text();
        assert!(
            log.iter().any(|l| l.ends_with("test.plain got X")),
            "{log:?}"
        );
        assert!(!log.iter().any(|l| l.contains("test.edit got")), "{log:?}");

        // Once it is given back, the editing capture is taken, and a plain
        // one is then refused in turn.
        packs.release_capture();
        press(&mut packs, "F9");
        press(&mut packs, "F8");
        let log = packs.console_text();
        assert!(
            log.iter().any(|l| l.ends_with("test.edit took true")),
            "{log:?}"
        );
        assert!(
            log.iter().any(|l| l.ends_with("test.plain took false")),
            "{log:?}"
        );
        assert!(packs.edit_capture_held());
        assert!(packs.captured_key("Up").0);
        let log = packs.console_text();
        assert!(
            log.iter().any(|l| l.ends_with("test.edit got Up")),
            "{log:?}"
        );
    }

    /// Moves the packs' clock on and ticks, as the frames would.
    fn advance(packs: &mut Packs, ms: u64) {
        packs.started -= std::time::Duration::from_millis(ms);
        packs.tick(
            ms as f64 / 1000.0,
            None,
            &[],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
    }

    /// #416: an editing capture takes Enter, Delete and the arrows, and
    /// tells the key table so ([`Packs::edit_capture_held`]).
    #[test]
    fn an_editing_capture_gets_enter_delete_and_the_arrows() {
        let mut packs = capturing(true);
        assert!(packs.edit_capture_held());
        for k in ["Enter", "Up", "Down", "Left", "Right", "Delete", "A"] {
            assert!(packs.captured_key(k).0, "{k}");
        }
        assert_eq!(
            hud_text(&mut packs),
            vec!["F8 Enter Up Down Left Right Delete A"]
        );
        assert!(!packs.captured_key("Space").0, "a key it never takes");
    }

    /// #416: a plain capture is as before: no Enter, Delete or arrows.
    #[test]
    fn a_plain_capture_leaves_enter_and_the_arrows_alone() {
        let mut packs = capturing(false);
        assert!(!packs.edit_capture_held());
        for k in ["Enter", "Up", "Delete"] {
            assert!(!packs.captures(k), "{k}");
            assert!(!packs.captured_key(k).0, "{k}");
        }
        assert!(packs.captured_key("A").0);
        assert_eq!(hud_text(&mut packs), vec!["F8 A"]);
    }

    /// #416 (from the #212 review): Up counts as a captured key for the idle
    /// seconds, so a player stepping through a form keeps the capture; four
    /// seconds after the last key it ends as before.
    #[test]
    fn up_keeps_an_editing_capture_from_idling() {
        let mut packs = capturing(true);
        for _ in 0..3 {
            advance(&mut packs, 3000);
            assert!(packs.capture_held(), "3 s after a key");
            assert!(packs.captured_key("Up").0);
        }
        advance(&mut packs, 3000);
        assert!(packs.capture_held());
        advance(&mut packs, 1100);
        assert!(!packs.capture_held(), "four idle seconds end it");
        assert!(!packs.edit_capture_held());
        assert!(!packs.captures("Up"), "the arrows steer again");
    }

    fn started_bots() -> Packs {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/bots");
        let pack = oss_session::pack::load_local(&dir).expect("the Bots pack loads");
        let mut packs = Packs::default();
        packs.start(&pack, 3, reserved());
        packs.arena(Some("Arena One"));
        packs
    }

    /// Four seconds pass with no captured key: the client takes the keys back.
    fn idle(packs: &mut Packs) {
        packs.started -= std::time::Duration::from_millis(super::CAPTURE_IDLE_MS + 100);
        packs.tick(
            1.0,
            None,
            &[],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert!(!packs.capture_held(), "the idle seconds end the capture");
    }

    /// The window's buttons as drawn: (label, rectangle).
    fn bots_buttons(packs: &mut Packs) -> Vec<(String, super::Rect)> {
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs.list[0]
            .hud
            .iter()
            .filter_map(|op| match op {
                DrawOp::Button {
                    x, y, w, h, label, ..
                } => Some((
                    label.clone(),
                    super::Rect::new(*x as f32, *y as f32, *w as f32, *h as f32),
                )),
                _ => None,
            })
            .collect()
    }

    /// The Bots window closes with B on the first press, whether or not it
    /// still holds the keys, and the letters then type again.
    #[test]
    fn the_bots_window_closes_with_b_after_the_idle_seconds() {
        let mut packs = started_bots();
        assert!(packs.menu_key("B").0, "B is the window's key");
        assert!(packs.capture_held());
        assert!(!hud_text(&mut packs).is_empty(), "open");
        idle(&mut packs);
        assert!(!hud_text(&mut packs).is_empty(), "still open for the mouse");
        assert!(packs.menu_key("B").0);
        assert!(hud_text(&mut packs).is_empty(), "closed on the first press");
        assert!(!packs.capture_held());
        assert!(!packs.captured_key("A").0, "letters type in the chat again");
        // Held, B closes it too.
        packs.menu_key("B");
        assert!(packs.capture_held());
        assert!(packs.captured_key("B").0);
        assert!(hud_text(&mut packs).is_empty());
    }

    /// Esc closes the window while it holds the keys. Once they have gone
    /// back, Esc is the client's (its menu) and never reaches the pack, so the
    /// close button names B and still closes it.
    #[test]
    fn the_bots_window_closes_with_esc_or_its_button() {
        let mut packs = started_bots();
        packs.menu_key("B");
        assert!(packs.captured_key("Esc").0);
        assert!(hud_text(&mut packs).is_empty(), "Esc closed it");
        assert!(!packs.capture_held());

        packs.menu_key("B");
        let labels: Vec<String> = bots_buttons(&mut packs).into_iter().map(|b| b.0).collect();
        assert!(labels.iter().any(|l| l == "Esc Close"), "{labels:?}");
        idle(&mut packs);
        assert!(!packs.captured_key("Esc").0, "Esc is not the pack's now");
        let buttons = bots_buttons(&mut packs);
        let (_, close) = buttons
            .iter()
            .find(|(l, _)| l == "B Close")
            .unwrap_or_else(|| panic!("{buttons:?}"));
        packs.list[0].buttons = vec![(*close, "close".to_string())];
        assert!(packs.click(close.x + 1.0, close.y + 1.0).0);
        assert!(hud_text(&mut packs).is_empty(), "the button closed it");
        assert!(!packs.capture_held());
    }

    use oss_proto::ext::bots::{
        ArenaSenses, Behaviour as BotDoes, BotEntry, BotsMessage, MatchSize, Seat, Skill, State,
    };

    /// The Bots window with a `LIST` from the zone (manage, room for 8).
    fn bots_listing(bots: Vec<BotEntry>, matches: Vec<MatchSize>) -> Packs {
        let mut packs = started_bots();
        let (_, out) = packs.menu_key("B");
        assert_eq!(
            bots_sent(&out),
            vec![BotsMessage::ListReq],
            "opening asks for the list"
        );
        let list = BotsMessage::List {
            manage: true,
            max: 8,
            bots,
            matches,
            senses: ArenaSenses::default(),
            fill_teams: false,
        };
        packs.ext(3, &list.encode().expect("a LIST"));
        packs
    }

    fn bots_sent(out: &[Request]) -> Vec<BotsMessage> {
        sent(out)
            .iter()
            .map(|p| BotsMessage::decode(p).expect("the pack sends 0.2.0 messages"))
            .collect()
    }

    /// Keys, one after another, while the window holds them; what was sent.
    fn bots_keys(packs: &mut Packs, keys: &str) -> Vec<BotsMessage> {
        let mut out = Vec::new();
        for k in keys.split(' ') {
            let (taken, o) = packs.captured_key(k);
            assert!(taken, "{k} reached the window");
            out.extend(o);
        }
        bots_sent(&out)
    }

    /// A click on the window's button `id`.
    fn bots_click(packs: &mut Packs, id: &str) -> Vec<BotsMessage> {
        let r = super::Rect::new(0.0, 0.0, 10.0, 10.0);
        packs.list[0].buttons = vec![(r, id.to_string())];
        let (taken, out) = packs.click(1.0, 1.0);
        assert!(taken, "{id}");
        bots_sent(&out)
    }

    fn bot(state: State, does: BotDoes, team: u16, priority: u8, name: &str) -> BotEntry {
        BotEntry {
            state,
            ship: 3,
            behaviour: does,
            team,
            priority,
            name: name.into(),
            skill: None,
            senses: None,
            fill: None,
        }
    }

    /// A patrol: R twice from roam, a priority, and a route typed as tile
    /// pairs (x, Enter, y, Enter), sent as `ADD_REQ` with its waypoints.
    #[test]
    fn the_bots_window_adds_a_patrol_with_its_route_and_priority() {
        let mut packs = bots_listing(Vec::new(), Vec::new());
        assert!(bots_keys(&mut packs, "A 2 R R T 2 T P 8").is_empty());
        let shown = hud_text(&mut packs).join("\n");
        assert!(shown.contains("patrol flies its route"), "{shown}");
        // Without a waypoint the zone is not asked.
        assert!(bots_keys(&mut packs, "D").is_empty());
        assert!(
            hud_text(&mut packs)
                .join("\n")
                .contains("A patrol needs a waypoint")
        );
        let typed = bots_keys(&mut packs, "W 1 0 Enter 2 0 Enter 2 0 0 Enter 2 0 W D");
        assert_eq!(
            typed,
            vec![BotsMessage::AddReq {
                ship: 2,
                behaviour: BotDoes::Patrol,
                team: 2,
                priority: 8,
                name: String::new(),
                route: Some(vec![(10, 20), (200, 20)]),
                region: None,
                skill: Some(Skill::Default),
                senses: None,
            }]
        );
    }

    /// A tile is at most 1023: a number that would pass it is cleared, with
    /// what tile it would be as pixels, and an x without its y is left out
    /// of the route.
    #[test]
    fn the_bots_window_keeps_a_route_to_whole_tiles() {
        let mut packs = bots_listing(Vec::new(), Vec::new());
        bots_keys(&mut packs, "A R R W 1 0 2 4");
        let shown = hud_text(&mut packs).join("\n");
        assert!(shown.contains("1024 looks like pixels: tile 64"), "{shown}");
        bots_keys(&mut packs, "1 0 2 Enter 5 0 0 Enter 7");
        let shown = hud_text(&mut packs).join("\n");
        assert!(shown.contains("B10 (102,500)  7"), "{shown}");
        bots_keys(&mut packs, "W");
        let sent = bots_keys(&mut packs, "D");
        let [BotsMessage::AddReq { route, .. }] = &sent[..] else {
            panic!("{sent:?}")
        };
        assert_eq!(route.as_deref(), Some(&[(102, 500)][..]));
    }

    /// A guard names its region; letters are lower case unless Caps is on.
    #[test]
    fn the_bots_window_adds_a_guard_for_a_region() {
        let mut packs = bots_listing(Vec::new(), Vec::new());
        bots_keys(&mut packs, "A 5 R R R D");
        assert!(
            hud_text(&mut packs)
                .join("\n")
                .contains("A guard needs a region")
        );
        bots_keys(&mut packs, "G");
        bots_click(&mut packs, "caps");
        bots_keys(&mut packs, "B");
        bots_click(&mut packs, "caps");
        bots_keys(&mut packs, "A S E 2");
        bots_click(&mut packs, "back");
        assert_eq!(
            bots_keys(&mut packs, "D"),
            vec![BotsMessage::AddReq {
                ship: 5,
                behaviour: BotDoes::Guard,
                team: 0,
                priority: 5,
                name: String::new(),
                route: None,
                region: Some("Base2".into()),
                skill: Some(Skill::Default),
                senses: None,
            }]
        );
    }

    /// R goes round all five behaviours; chase sends no route or region.
    #[test]
    fn the_bots_window_offers_every_behaviour() {
        let mut packs = bots_listing(Vec::new(), Vec::new());
        bots_keys(&mut packs, "A");
        for does in ["chase", "patrol", "guard", "idle", "roam", "chase"] {
            bots_keys(&mut packs, "R");
            let shown = hud_text(&mut packs);
            assert!(
                shown
                    .iter()
                    .any(|t| t.contains("Behaviour") && t.ends_with(does)),
                "{does}: {shown:?}"
            );
        }
        let sent = bots_keys(&mut packs, "D");
        let [
            BotsMessage::AddReq {
                behaviour,
                route,
                region,
                ..
            },
        ] = &sent[..]
        else {
            panic!("{sent:?}")
        };
        assert_eq!((*behaviour, route, region), (BotDoes::Chase, &None, &None));
    }

    /// The list shows each bot's priority, says in words what a waiting or
    /// stepping-aside bot is doing, and lists the team sizes with how each
    /// team's bots compare with its size (#540).
    #[test]
    fn the_bots_window_lists_priorities_waiting_bots_and_match_sizes() {
        let mut packs = bots_listing(
            vec![
                bot(State::Playing, BotDoes::Roam, 1, 5, "Vega"),
                bot(State::Waiting, BotDoes::Guard, 2, 2, "Lyra"),
            ],
            vec![
                MatchSize { team: 1, size: 4 },
                MatchSize { team: 2, size: 3 },
            ],
        );
        let shown = hud_text(&mut packs).join("\n");
        assert!(shown.contains("Vega"), "{shown}");
        assert!(shown.contains("guard"), "{shown}");
        assert!(
            shown.contains("waiting: out of the arena until its team has room"),
            "{shown}"
        );
        assert!(
            !shown.contains("stepping aside"),
            "only states shown: {shown}"
        );
        assert!(
            shown.contains("Team sizes: pilots play first, then bots by priority"),
            "{shown}"
        );
        assert!(
            shown.contains("Team 1, size 4: 1 bot, fewer than its size"),
            "{shown}"
        );
        assert!(
            shown.contains("Team 2, size 3: 1 bot, fewer than its size"),
            "{shown}"
        );
        assert!(shown.contains("2 of 8 bots"), "{shown}");
    }

    /// A bot's Set button changes its team and priority with `SET_REQ`.
    #[test]
    fn the_bots_window_sets_a_bot_s_team_and_priority() {
        let mut packs = bots_listing(
            vec![bot(State::Playing, BotDoes::Roam, 1, 5, "Vega")],
            Vec::new(),
        );
        assert!(bots_click(&mut packs, "set:Vega").is_empty());
        let shown = hud_text(&mut packs).join("\n");
        assert!(shown.contains("-= Vega =-"), "{shown}");
        assert_eq!(
            bots_keys(&mut packs, "P 9 T 3 T D"),
            vec![BotsMessage::SetReq {
                name: "Vega".into(),
                team: 3,
                priority: 9,
                skill: Some(Skill::Default),
                senses: None,
            }]
        );
        // The zone's answer is said on the status line.
        packs.ext(3, &[0x11, 0x05, 0x00]);
        assert!(hud_text(&mut packs).iter().any(|t| t == "Changed."));
    }

    /// M sets a team's match size with `MATCH_REQ`; 0 removes it.
    #[test]
    fn the_bots_window_sets_and_removes_match_sizes() {
        let mut packs = bots_listing(Vec::new(), Vec::new());
        assert_eq!(
            bots_keys(&mut packs, "M T 2 T S 4 S D"),
            vec![BotsMessage::MatchReq { team: 2, size: 4 }]
        );
        assert_eq!(
            bots_keys(&mut packs, "M T 2 T S 0 S D"),
            vec![BotsMessage::MatchReq { team: 2, size: 0 }]
        );
        // More than 16 is not typed.
        assert_eq!(
            bots_keys(&mut packs, "M S 1 7 S D"),
            vec![BotsMessage::MatchReq { team: 2, size: 1 }]
        );
        assert!(
            bots_keys(&mut packs, "M D").is_empty(),
            "no size, no request"
        );
    }

    /// The new answers are said in words.
    #[test]
    fn the_bots_window_says_the_new_answers() {
        let mut packs = bots_listing(Vec::new(), Vec::new());
        for (code, says) in [
            (8, "This map has no region of that name."),
            (9, "This arena has match sizes for 8 teams already."),
            (10, "That team is the spectators."),
            (11, "You have added as many bots as one player may."),
        ] {
            packs.ext(3, &[0x11, 0x02, code]);
            assert!(hud_text(&mut packs).iter().any(|t| t == says), "{code}");
        }
    }

    /// #540, through the spec's own `who_plays`: the zone places team 1's
    /// bots as oss-server does, for each size and number of pilots, and the
    /// window's line, from the count of team 1's bots alone, holds whatever
    /// the pilots: at most the size plays, and it never says more play than
    /// do. The `LIST` after a raise can still show a bot waiting (it is due
    /// back in a few seconds): its states come from the size before.
    #[test]
    fn the_bots_window_says_what_holds_as_who_plays_places_the_bots() {
        use oss_proto::ext::bots::who_plays;
        // Added in this order: three bots on team 1 (priorities 5, 9, 2) and
        // one on team 2, which never counts for team 1.
        let seats = [
            (1, 5, "Vega"),
            (1, 9, "Lyra"),
            (1, 2, "Rhea"),
            (2, 5, "Juno"),
        ];
        let placed = |size: u8, pilots: u32| {
            who_plays(
                &seats.map(|(team, priority, _)| Seat { team, priority }),
                |t| (t == 1).then_some(size),
                |t| if t == 1 { pilots } else { 0 },
            )
        };
        let entries = |play: &[bool]| -> Vec<BotEntry> {
            seats
                .iter()
                .zip(play)
                .map(|(&(team, prio, name), &plays)| {
                    let state = if plays {
                        State::Playing
                    } else {
                        State::Waiting
                    };
                    bot(state, BotDoes::Roam, team, prio, name)
                })
                .collect()
        };
        let zone_list = |size: u8, play: &[bool]| {
            BotsMessage::List {
                manage: true,
                max: 8,
                bots: entries(play),
                matches: vec![MatchSize { team: 1, size }],
                senses: ArenaSenses::default(),
                fill_teams: false,
            }
            .encode()
            .expect("a LIST")
        };
        // (size before, size, pilots on team 1, the window's line)
        for (before, size, pilots, says) in [
            (3, 2, 0, "Team 1, size 2: 3 bots, at most 2 play"),
            (3, 2, 1, "Team 1, size 2: 3 bots, at most 2 play"),
            (3, 1, 3, "Team 1, size 1: 3 bots, at most 1 plays"),
            (3, 3, 0, "Team 1, size 3: 3 bots, as many as its size"),
            // Room left over with pilots: no count of places is given.
            (3, 5, 1, "Team 1, size 5: 3 bots, fewer than its size"),
            // Raised from 1: the list still shows two bots waiting, due back.
            (1, 3, 0, "Team 1, size 3: 3 bots, as many as its size"),
            (1, 2, 0, "Team 1, size 2: 3 bots, at most 2 play"),
        ] {
            let now = placed(size, pilots);
            let playing = now[..3].iter().filter(|&&p| p).count();
            let at_most = usize::from(size).min(3);
            assert!(playing <= at_most, "who_plays keeps to the size");
            // The window open on the arena as it was, at the size before.
            let mut packs = bots_listing(
                entries(&placed(before, pilots)),
                vec![MatchSize {
                    team: 1,
                    size: before,
                }],
            );
            let keys = format!("M T 1 T S {size} S D");
            assert_eq!(
                bots_keys(&mut packs, &keys),
                vec![BotsMessage::MatchReq { team: 1, size }]
            );
            packs.ext(3, &[0x11, 0x06, 0]);
            // The list the zone sends right after: states from the size before.
            packs.ext(3, &zone_list(size, &placed(before, pilots)));
            let shown = hud_text(&mut packs);
            assert!(
                shown.iter().any(|t| t == says),
                "{before} to {size}, {pilots} pilots: {shown:?}"
            );
            let status = format!("Team 1's size is {size} now: {}", &says[16..]);
            assert!(
                shown.contains(&status),
                "{before} to {size}, {pilots} pilots, the status line {status:?}: {shown:?}"
            );
        }
    }

    /// A `LIST` that breaks the page's rules is dropped: the window keeps the
    /// last good one.
    #[test]
    fn the_bots_window_drops_a_bad_list() {
        let mut packs = bots_listing(
            vec![bot(State::Playing, BotDoes::Roam, 1, 5, "Vega")],
            Vec::new(),
        );
        // Priority 0, then a match size out of order.
        packs.ext(
            3,
            &[
                0x10, 0x01, 0x08, 0x01, 2, 3, 2, 1, 0, 0, 4, b'R', b'h', b'e', b'a', 0,
            ],
        );
        packs.ext(3, &[0x10, 0x01, 0x08, 0x00, 2, 2, 0, 4, 1, 0, 4]);
        // Names the page refuses: 21 bytes, a control byte, DEL.
        let one = |name: &[u8]| {
            let mut p = vec![0x10, 0x01, 0x08, 0x01, 2, 3, 2, 1, 0, 5, name.len() as u8];
            p.extend(name);
            p.push(0);
            p
        };
        for name in [&b"RheaRheaRheaRheaRhea1"[..], b"Rhea\x07", b"Rhea\x7f"] {
            packs.ext(3, &one(name));
        }
        let shown = hud_text(&mut packs).join("\n");
        assert!(shown.contains("Vega") && !shown.contains("Rhea"), "{shown}");
        assert!(!shown.contains("Team sizes"), "{shown}");
        // And the longest name it takes, 20 bytes, is shown.
        packs.ext(3, &one(b"RheaRheaRheaRheaRhea"));
        let shown = hud_text(&mut packs).join("\n");
        assert!(
            shown.contains("RheaRheaRheaRheaRhea roam") && !shown.contains("Vega"),
            "{shown}"
        );
    }

    /// V opens the menu with the chat line empty; G then H says "Hi!" as
    /// `SAY_REQ` voice 1, code "gh", and gives the keys back.
    #[test]
    fn the_voice_menu_says_a_line_from_letters() {
        let mut packs = started_voice_menu();
        assert!(packs.menu_key("V").0, "V is the menu key");
        assert!(packs.capture_held());
        assert!(hud_text(&mut packs).iter().any(|t| t == "V"));
        assert!(hud_text(&mut packs).iter().any(|t| t == "G  Global >"));
        assert!(packs.captured_key("G").0);
        let shown = hud_text(&mut packs);
        assert!(shown.iter().any(|t| t == "V G  (everyone)"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "C  Compliment >"), "{shown:?}");
        let (taken, out) = packs.captured_key("H");
        assert!(taken);
        assert_eq!(sent(&out), vec![b"\x04\x01\x02gh".to_vec()]);
        assert!(!packs.capture_held(), "a line said gives the keys back");
        assert!(hud_text(&mut packs).is_empty());
    }

    /// Team menus say so; Backspace goes up, Esc closes and ends the capture.
    #[test]
    fn the_voice_menu_goes_back_and_closes() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        packs.captured_key("D");
        assert!(hud_text(&mut packs).iter().any(|t| t == "V D  (team)"));
        packs.captured_key("Backspace");
        assert!(hud_text(&mut packs).iter().any(|t| t == "V"));
        let (taken, out) = packs.captured_key("Esc");
        assert!(taken && sent(&out).is_empty());
        assert!(!packs.capture_held());
        assert!(hud_text(&mut packs).is_empty());
        // Closed, letters are not the pack's
        assert!(!packs.captured_key("G").0);
    }

    /// Four idle seconds close the menu and give the keys back.
    #[test]
    fn the_voice_menu_closes_after_four_idle_seconds() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        packs.started -= std::time::Duration::from_millis(super::CAPTURE_IDLE_MS + 100);
        packs.tick(
            1.0,
            None,
            &[],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert!(!packs.capture_held());
        assert!(hud_text(&mut packs).is_empty());
    }

    /// A letter that is no menu at the top was the start of a message: the
    /// chat line gets "v" and that letter.
    #[test]
    fn a_message_starting_with_v_still_types() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        let (_, out) = packs.captured_key("E");
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::ChatInput(t) if t == "ve")),
            "{out:?}"
        );
        assert!(!packs.capture_held());
    }

    /// "vs the team": V, then S (the Self menu), then a space. The space
    /// types, so the capture ends and the chat line gets "vs" back before it;
    /// nothing is said.
    #[test]
    fn a_message_whose_second_letter_is_a_menu_still_types() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        let (_, out) = packs.captured_key("S");
        assert!(sent(&out).is_empty());
        assert!(packs.capture_held(), "S is the Self menu");
        let out = packs.release_capture_typing();
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::ChatInput(t) if t == "vs")),
            "{out:?}"
        );
        assert!(sent(&out).is_empty());
        assert!(!packs.capture_held());
        assert!(hud_text(&mut packs).is_empty());
    }

    /// Deeper down too: a letter with no line or menu under V G hands
    /// "vgx" to the chat line, and Backspace takes a letter off what is
    /// handed back.
    #[test]
    fn a_letter_that_leads_nowhere_hands_back_everything_typed() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        packs.captured_key("G");
        let (_, out) = packs.captured_key("X");
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::ChatInput(t) if t == "vgx")),
            "{out:?}"
        );
        assert!(sent(&out).is_empty() && !packs.capture_held());

        packs.menu_key("V");
        packs.captured_key("G");
        packs.captured_key("C");
        packs.captured_key("Backspace");
        let (_, out) = packs.captured_key("E");
        assert!(
            out.iter()
                .any(|r| matches!(r, Request::ChatInput(t) if t == "vge")),
            "{out:?}"
        );
    }

    /// Only captured keys keep the menu open: a function key or a click
    /// does not put off the four idle seconds.
    #[test]
    fn only_captured_keys_keep_the_menu_open() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        packs.started -= std::time::Duration::from_millis(super::CAPTURE_IDLE_MS - 500);
        packs.key("F5", true);
        packs.click(1.0, 1.0);
        packs.started -= std::time::Duration::from_millis(600);
        packs.tick(
            1.0,
            None,
            &[],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert!(!packs.capture_held());
    }

    /// A captured key does keep it open.
    #[test]
    fn a_captured_key_keeps_the_menu_open() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        packs.started -= std::time::Duration::from_millis(super::CAPTURE_IDLE_MS - 500);
        packs.captured_key("G");
        packs.started -= std::time::Duration::from_millis(600);
        packs.tick(
            1.0,
            None,
            &[],
            Shown::default(),
            Some("Arena One"),
            &reserved(),
        );
        assert!(packs.capture_held());
    }

    /// A pack allowed no letter (the zone requires it, or the player said
    /// no) opens with F8 instead, and V types.
    #[test]
    fn a_pack_without_a_letter_key_opens_with_a_function_key() {
        let mut packs = Packs::default();
        packs.start_as(&voice_menu(), 2, reserved(), false);
        packs.arena(Some("Arena One"));
        assert!(!packs.menu_key("V").0, "V is not the pack's");
        assert!(packs.key("F8", true).0, "F8 is");
        assert!(packs.capture_held());
    }

    /// `SAY` from the zone plays the phrase's clip in that voice; a silence
    /// shows in the menu.
    #[test]
    fn the_voice_menu_plays_the_zone_s_say_and_shows_a_silence() {
        let mut packs = started_voice_menu();
        let out = packs.ext(2, b"\x05\x07\x00\x02\x01\x02db");
        assert_eq!(sounds(&out), vec!["sounds/voice1/db.wav"]);
        packs.ext(2, b"\x03\x04\x0a\x00");
        packs.menu_key("V");
        assert!(
            hud_text(&mut packs)
                .iter()
                .any(|t| t.starts_with("Silenced - "))
        );
    }

    /// Leaving the arena ends the capture.
    #[test]
    fn leaving_the_arena_gives_the_keys_back() {
        let mut packs = started_voice_menu();
        packs.menu_key("V");
        packs.arena(None);
        assert!(!packs.capture_held());
    }

    const WIDGETS: &str = "oss.bind_key('F8')
local text, on = '', false
function on_ui_event(ev)
  print(ev.kind .. ' ' .. tostring(ev.id) .. ' ' .. tostring(ev.value))
  if ev.kind == 'change' and ev.id == 'name' then text = ev.value end
  if ev.kind == 'change' and ev.id == 't' then on = ev.value end
end
function on_draw_hud(ui)
  ui.window('w', 300, 100, 200, 120, { title = 'Pack', draggable = true })
  ui.toggle('t', 10, 10, 'Feed', on)
  ui.input('name', 10, 40, 120, text, { focus = true })
end";

    fn widget_packs() -> Packs {
        let mut packs = Packs::default();
        let mut pack = script_pack(WIDGETS);
        pack.manifest.api_version = 2;
        packs.start(&pack, 0, reserved());
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs
    }

    fn typed(s: &str) -> Vec<crate::game::input::Stroke> {
        use winit::keyboard::KeyCode;
        s.chars()
            .map(|c| crate::game::input::Stroke::press(KeyCode::KeyX).typing(c))
            .collect()
    }

    fn key(code: winit::keyboard::KeyCode) -> crate::game::input::Stroke {
        crate::game::input::Stroke::press(code)
    }

    /// A toggle, a text field and a window, used with the mouse and keys.
    #[test]
    fn widgets_work_with_the_mouse_and_the_keys() {
        use winit::keyboard::KeyCode;
        let mut packs = widget_packs();
        assert!(packs.widget_press(12.0, 15.0).0, "the toggle");
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert!(packs.widget_press(20.0, 45.0).0, "the field");
        assert!(packs.field_focused());
        let (kept, _) = packs.field_keys(typed("Ace"));
        assert!(kept.is_empty(), "the field takes what types");
        packs.draw_hooks(Layer::Hud, SCREEN);
        // Flying keys still fly.
        let (kept, _) = packs.field_keys(vec![key(KeyCode::ArrowUp), key(KeyCode::Enter)]);
        assert_eq!(kept.len(), 1);
        assert!(!packs.field_focused(), "Enter gives focus back");
        // A drag by the title bar moves the window; its place is kept.
        assert!(packs.widget_press(310.0, 105.0).0);
        packs.widget_motion(360.0, 150.0);
        packs.widget_release(410.0, 205.0);
        packs.draw_hooks(Layer::Hud, SCREEN);
        let w = packs.list[0].api.widgets();
        assert_eq!(w[0].kind.at(), (400.0, 200.0));
        assert_eq!(
            packs.read_places("test.script").get("w"),
            Some((400.0, 200.0))
        );
        assert_eq!(
            packs.console_text(),
            [
                "[Test] change t true",
                "[Test] focus name true",
                "[Test] change name Ace",
                "[Test] submit name Ace",
                "[Test] move w nil",
            ]
        );
    }

    /// lua-client-api "Focus": typing in the chat line with a pack's field
    /// on screen never reaches the pack, and `focus = true` gives it no
    /// focus while the line is open, even after its bound key. Once the line
    /// is closed, a fresh press of that key lets the field take focus.
    #[test]
    fn typing_in_chat_never_reaches_a_pack() {
        use winit::keyboard::KeyCode;
        let mut packs = widget_packs();
        packs.set_chat_open(true);
        assert!(packs.key("F8", true).0);
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert!(!packs.field_focused());
        let mut strokes = typed("hello there");
        strokes.push(key(KeyCode::Backspace));
        strokes.push(key(KeyCode::Enter));
        let (kept, out) = packs.field_keys(strokes.clone());
        assert_eq!(kept, strokes, "every key goes on to the chat line");
        assert!(out.is_empty());
        for letter in ["H", "E", "L", "O"] {
            assert!(!packs.key(letter, true).0, "letters are chat's");
        }
        assert_eq!(packs.console_text(), ["[Test] key nil nil"]);

        packs.set_chat_open(false);
        assert!(packs.key("F8", true).0);
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert!(packs.field_focused(), "a fresh press of a bound key");
        packs.field_keys(vec![key(KeyCode::Escape)]);
        assert!(!packs.field_focused());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert!(!packs.field_focused(), "Esc cannot be taken back");
    }

    /// A window drawn somewhere new forgets the place the player dropped it
    /// at, and the stored places forget it too, not only on the next drop.
    #[test]
    fn a_forgotten_window_place_is_stored() {
        let mut packs = Packs::default();
        let mut pack = script_pack(
            "oss.bind_key('F8')
local x = 300
function on_ui_event(ev) if ev.kind == 'key' and ev.down then x = 50 end end
function on_draw_hud(ui) ui.window('w', x, 100, 200, 120, { title = 'Pack', draggable = true }) end",
        );
        pack.manifest.api_version = 2;
        packs.start(&pack, 0, reserved());
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs.widget_press(310.0, 105.0);
        packs.widget_motion(360.0, 150.0);
        packs.widget_release(410.0, 205.0);
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(
            packs.read_places("test.script").get("w"),
            Some((400.0, 200.0))
        );
        packs.key("F8", true);
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(packs.list[0].api.widgets()[0].kind.at(), (50.0, 100.0));
        assert_eq!(packs.read_places("test.script").get("w"), None);
    }

    /// The wheel scrolls a list under the pointer, and nothing else: over a
    /// window, or over nothing, it is not a pack's.
    #[test]
    fn the_wheel_is_for_lists_only() {
        let mut packs = Packs::default();
        let mut pack = script_pack(
            "local rows = {}
for i = 1, 40 do rows[i] = 'row ' .. i end
function on_draw_hud(ui)
  ui.window('w', 300, 100, 200, 300, { title = 'Pack' })
  ui.list('l', 310, 130, 180, 100, rows)
end",
        );
        pack.manifest.api_version = 2;
        packs.start(&pack, 0, reserved());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert!(!packs.widget_wheel(320.0, 300.0, -1.0), "the window's body");
        assert!(!packs.widget_wheel(50.0, 50.0, -1.0), "nothing");
        assert_eq!(packs.scroll("test.script", "l"), 0.0);
        assert!(packs.widget_wheel(320.0, 150.0, -1.0), "the list");
        assert!(packs.scroll("test.script", "l") > 0.0);
    }

    /// The player's way past: hidden widgets take no clicks and keep no
    /// focus.
    #[test]
    fn hidden_widgets_take_no_input() {
        let mut packs = widget_packs();
        packs.widget_press(20.0, 45.0);
        assert!(packs.field_focused());
        packs.set_widgets_hidden(true);
        assert!(!packs.field_focused());
        assert!(!packs.widget_press(12.0, 15.0).0);
        packs.set_widgets_hidden(false);
        assert!(packs.widget_press(12.0, 15.0).0);
    }

    /// A pack with a look (pack-format 0.5.0): team colours a player may
    /// override, a zone-only bool, and a banner set of two variants, only
    /// the default of which has `flag.png`. Its script prints each
    /// `on_look` with what it then reads.
    fn look_pack() -> Pack {
        let script = "function on_look(changed)\n\
            local l = oss.look()\n\
            print('look ' .. table.concat(changed, ',') .. ' ' .. table.concat(l.team_colors, ',')\n\
              .. ' ' .. tostring(l.arrows) .. ' ' .. tostring(oss.variant_path('banner', 'flag.png'))\n\
              .. ' ' .. tostring(oss.variant_path('banner', 'capture.png')))\n\
            end";
        let mut pack = script_pack(script);
        for f in [
            "assets/banners/classic/flag.png",
            "assets/banners/classic/capture.png",
            "assets/banners/neon/capture.png",
        ] {
            pack.files.insert(f.to_string(), Vec::new());
        }
        pack.manifest.look = oss_session::look::LookDecl::parse(
            "\
            [[variant]]\nset = \"banner\"\nid = \"classic\"\nname = \"Classic\"\ndir = \"assets/banners/classic\"\n\
            [[variant]]\nset = \"banner\"\nid = \"neon\"\nname = \"Neon\"\ndir = \"assets/banners/neon\"\n\
            [[setting]]\nkey = \"team_colors\"\nname = \"Team colours\"\ntype = \"color\"\nplayer = true\n\
            per_team = 2\ndefault = [\"#F5D04A\", \"#4AA8F5\"]\n\
            [[setting]]\nkey = \"arrows\"\nname = \"Arrows\"\ntype = \"bool\"\ndefault = true\n\
            [[setting]]\nkey = \"banner\"\nname = \"Banner\"\ntype = \"variant\"\nfrom = \"banner\"\n",
        )
        .unwrap();
        assert!(
            pack.look().problems.is_empty(),
            "{:?}",
            pack.look().problems
        );
        pack
    }

    fn look_settings(revision: u32, entries: &[(&str, &str)]) -> Option<PackSettings> {
        Some(PackSettings {
            revision,
            entries: entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
                .collect(),
            can_configure: false,
        })
    }

    fn looks(packs: &Packs) -> Vec<String> {
        packs
            .console_text()
            .into_iter()
            .filter_map(|l| l.strip_prefix("[Test] ").map(str::to_string))
            .filter(|l| l.starts_with("look "))
            .collect()
    }

    /// #381: a pack with one setting of each type a player may change, and
    /// one only the zone may. Its script prints the keys of each `on_look`.
    fn player_look_pack() -> Pack {
        let mut pack = script_pack(
            "function on_look(changed) print('look ' .. table.concat(changed, ',')) end",
        );
        pack.manifest.look = oss_session::look::LookDecl::parse(
            "\
            [[setting]]\nkey = \"teams\"\nname = \"Teams\"\ntype = \"color\"\nplayer = true\n\
            per_team = 2\ndefault = [\"#F5D04A\", \"#4AA8F5\"]\n\
            [[setting]]\nkey = \"marker\"\nname = \"Marker\"\ntype = \"color\"\nplayer = true\n\
            default = \"#FFFFFF\"\n\
            [[setting]]\nkey = \"arrows\"\nname = \"Arrows\"\ntype = \"bool\"\nplayer = true\n\
            default = true\n\
            [[setting]]\nkey = \"size\"\nname = \"Size\"\ntype = \"scale\"\nplayer = true\n\
            [[setting]]\nkey = \"volume\"\nname = \"Volume\"\ntype = \"volume\"\nplayer = true\n\
            [[setting]]\nkey = \"banner\"\nname = \"Banner\"\ntype = \"text\"\ndefault = \"\"\n",
        )
        .unwrap();
        assert!(
            pack.look().problems.is_empty(),
            "{:?}",
            pack.look().problems
        );
        pack
    }

    /// #381: the Look page offers exactly the player settings; each change
    /// it makes reaches `on_look`; Reset clears every override and names the
    /// keys that changed back; and the overrides last a restart, kept in a
    /// folder and in the browser's storage alike.
    #[test]
    fn the_look_page_changes_reach_the_pack_reset_and_last_a_restart() {
        use crate::game::look_page::{Edit, Key, LookPage};
        let pack = player_look_pack();
        let root = std::env::temp_dir().join(format!("oss-look-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let page_store = Arc::new(MemoryStore::new());
        for folder in [true, false] {
            let fresh = || {
                let mut packs = on_test_clock();
                if folder {
                    packs.set_data_root(Some(root.clone()));
                } else {
                    packs.set_data_store(page_store.clone());
                }
                packs.set_zone(Some("zone.test:5000"));
                packs.start(&pack, 4, always_reserved());
                packs
            };
            let mut packs = fresh();
            let items = packs.look_items(&pack, 4);
            let keys: Vec<&str> = items.iter().map(|i| i.setting.key.as_str()).collect();
            assert_eq!(keys, ["teams", "marker", "arrows", "size", "volume"]);

            // Each change the page makes, carried out as the Packs menu does.
            let mut page = LookPage::new("test.script", "Test");
            let mut press = |packs: &mut Packs, key: Key, at: usize| {
                page.selected = at;
                let items = packs.look_items(&pack, 4);
                match page.input(key, &items) {
                    Some(Edit::Set(k, v)) => packs.set_look_override("test.script", &k, Some(v)),
                    Some(Edit::ResetAll) => packs.reset_look("test.script"),
                    other => panic!("{other:?}"),
                };
            };
            press(&mut packs, Key::Preset(0), 0);
            press(&mut packs, Key::Right, 1);
            press(&mut packs, Key::Left, 2);
            press(&mut packs, Key::Right, 3);
            press(&mut packs, Key::Left, 4);
            assert_eq!(
                looks(&packs),
                [
                    "look teams",
                    "look marker",
                    "look arrows",
                    "look size",
                    "look volume"
                ]
            );
            assert!(packs.look_items(&pack, 4).iter().all(|i| i.mine));

            // A restart: the overrides are read back, and the page shows them.
            let mut packs = fresh();
            assert_eq!(
                packs.look_overrides("test.script").0.len(),
                5,
                "folder: {folder}"
            );
            let items = packs.look_items(&pack, 4);
            assert!(items.iter().all(|i| i.mine), "folder: {folder}");
            assert_eq!(items[2].value, oss_session::look::Value::Bool(false));

            // Reset, R twice: every key changed back is named, once.
            page.selected = 0;
            assert_eq!(page.input(Key::Reset, &items), None);
            assert_eq!(page.input(Key::Reset, &items), Some(Edit::ResetAll));
            packs.reset_look("test.script");
            assert_eq!(looks(&packs), ["look teams,marker,arrows,size,volume"]);
            assert!(packs.look_overrides("test.script").0.is_empty());
            assert!(!fresh().look_items(&pack, 4).iter().any(|i| i.mine));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_zones_look_reaches_the_pack_once_and_bad_values_fall_back() {
        let mut packs = on_test_clock();
        packs.start(&look_pack(), 4, always_reserved());
        assert!(packs.is_running("test.script"));
        assert_eq!(looks(&packs), Vec::<String>::new(), "no on_look at load");

        packs.settings(
            Some(4),
            look_settings(1, &[("look.team_colors", "#000000;#111111")]),
        );
        let classic = "assets/banners/classic";
        assert_eq!(
            looks(&packs),
            [format!(
                "look team_colors #000000,#111111 true {classic}/flag.png {classic}/capture.png"
            )]
        );
        // The same look again, under a new revision: on_settings only.
        packs.settings(
            Some(4),
            look_settings(
                2,
                &[("look.team_colors", "#000000;#111111"), ("other", "1")],
            ),
        );
        assert_eq!(looks(&packs).len(), 1);

        // Not a colour, and a banner: the colours fall back to the default;
        // the neon banner has no flag, so its path falls back to classic's.
        packs.settings(
            Some(4),
            look_settings(
                3,
                &[("look.team_colors", "red;#111111"), ("look.banner", "neon")],
            ),
        );
        assert_eq!(
            looks(&packs)[1],
            "look team_colors,banner #F5D04A,#4AA8F5 true \
             assets/banners/classic/flag.png assets/banners/neon/capture.png"
        );

        // Leaving the arena drops the zone's look.
        packs.settings(None, None);
        assert_eq!(
            looks(&packs)[2],
            format!("look banner #F5D04A,#4AA8F5 true {classic}/flag.png {classic}/capture.png")
        );
    }

    #[test]
    fn a_players_look_overrides_change_only_what_they_may_and_are_kept() {
        use oss_session::look::Toml;
        let root = std::env::temp_dir().join(format!(
            "oss-look-overrides-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let fresh = || {
            let mut packs = on_test_clock();
            packs.set_data_root(Some(root.clone()));
            packs.set_zone(Some("zone.test:5000"));
            packs.start(&look_pack(), 4, always_reserved());
            packs
        };
        let mut packs = fresh();
        packs.settings(Some(4), look_settings(1, &[("look.arrows", "0")]));
        assert_eq!(looks(&packs).len(), 1);

        // `arrows` is the zone's alone: an override of it changes nothing.
        packs.set_look_override("test.script", "arrows", Some(Toml::Bool(true)));
        assert_eq!(looks(&packs).len(), 1);
        let colors = Toml::List(vec![
            Toml::Str("#000000".into()),
            Toml::Str("#FFFFFF".into()),
        ]);
        packs.set_look_override("test.script", "team_colors", Some(colors.clone()));
        assert!(looks(&packs)[1].starts_with("look team_colors #000000,#FFFFFF false "));
        // Not a valid value: kept, but skipped.
        packs.set_look_override(
            "test.script",
            "team_colors",
            Some(Toml::Str("#000000".into())),
        );
        assert!(looks(&packs)[2].starts_with("look team_colors #F5D04A,#4AA8F5 false "));
        packs.set_look_override("test.script", "team_colors", Some(colors.clone()));
        assert_eq!(looks(&packs).len(), 4);

        // Kept beside saved data, for the next start.
        let mut again = fresh();
        assert_eq!(
            again.look_overrides("test.script").0.get("team_colors"),
            Some(&colors)
        );
        again.settings(Some(4), look_settings(1, &[("look.arrows", "0")]));
        assert!(looks(&again)[0].starts_with("look arrows #000000,#FFFFFF false "));

        // "Reset to the zone's look".
        again.reset_look("test.script");
        assert!(looks(&again)[1].starts_with("look team_colors #F5D04A,#4AA8F5 false "));
        assert!(again.look_overrides("test.script").0.is_empty());
        assert!(fresh().look_overrides("test.script").0.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// In a browser there is no data folder: packs' saved data, window
    /// places and look overrides go to the page's storage. Here one store
    /// stands in for it, kept across two clients as the page keeps it
    /// across a reload: written, read back after the reload, and cleared.
    #[test]
    fn pack_data_in_the_browsers_storage_lasts_a_reload() {
        use oss_session::look::Toml;
        let page = Arc::new(MemoryStore::new());
        let fresh = || {
            let mut packs = on_test_clock();
            packs.set_data_store(page.clone());
            packs.set_zone(Some("zone.test:5000"));
            packs
        };
        let last = |packs: &Packs| packs.console_text().last().cloned().unwrap_or_default();
        let saver = "function on_load() print('best ' .. tostring(oss.load('best'))) end\n\
                     function on_ext(d) print('ok ' .. tostring(oss.save('best', tonumber(d) or d))) end";
        let mut saving = script_pack(saver);
        saving.manifest.pack_id = "test.saver".into();
        let mut windows = script_pack(WIDGETS);
        windows.manifest.api_version = 2;
        let colors = Toml::List(vec![
            Toml::Str("#000000".into()),
            Toml::Str("#FFFFFF".into()),
        ]);

        let mut packs = fresh();
        packs.start(&saving, 3, reserved());
        packs.ext(3, b"38.25");
        packs.stop("test.saver");
        packs.start(&windows, 0, reserved());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert!(packs.widget_press(310.0, 105.0).0);
        packs.widget_motion(360.0, 150.0);
        packs.widget_release(410.0, 205.0);
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs.set_look_override("test.look", "team_colors", Some(colors.clone()));
        let mut keys: Vec<String> = page.list().into_iter().map(|e| e.key).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "zone.test_5000 pack-test.look.look",
                "zone.test_5000 pack-test.saver.dat",
                "zone.test_5000 pack-test.script.windows",
            ]
        );

        // The reload: a new client, the same page storage.
        drop(packs);
        let mut packs = fresh();
        packs.start(&saving, 3, reserved());
        assert!(last(&packs).ends_with("best 38.25"), "{:?}", last(&packs));
        assert_eq!(packs.saved_size("test.saver"), 4 + 8);
        assert_eq!(
            packs.read_places("test.script").get("w"),
            Some((400.0, 200.0))
        );
        assert_eq!(
            packs.look_overrides("test.look").0.get("team_colors"),
            Some(&colors)
        );
        // Another zone sees none of it.
        packs.set_zone(Some("elsewhere.test:5000"));
        assert_eq!(packs.read_places("test.script").get("w"), None);
        assert!(packs.look_overrides("test.look").0.is_empty());
        packs.set_zone(Some("zone.test:5000"));

        // Cleared: the Packs menu's clear and "Reset to the zone's look".
        packs.clear_saved("test.saver");
        packs.reset_look("test.look");
        let keys: Vec<String> = page.list().into_iter().map(|e| e.key).collect();
        assert_eq!(keys, ["zone.test_5000 pack-test.script.windows"]);
    }

    /// The largest saved data on disk for its cap: many entries of two-byte
    /// keys and empty text, each counting two bytes and taking eight. It is
    /// kept and read back, in a folder and in the page's storage alike.
    #[test]
    fn a_full_store_of_small_entries_is_read_back() {
        use oss_sandbox::store::{MAX_STORE, Saved};
        let mut full = Store::default();
        for i in 0..MAX_STORE / 2 {
            let key = [(i >> 8) as u8, i as u8];
            assert!(full.set(&key, Some(Saved::Text(Vec::new()))), "entry {i}");
        }
        assert_eq!(full.size(), MAX_STORE);
        assert!(
            !full.set(b"z", Some(Saved::Text(Vec::new()))),
            "the cap is reached"
        );
        let on_disk = full.to_bytes().len();
        assert!(
            on_disk > 4 * MAX_STORE && on_disk <= MAX_STORED,
            "{on_disk}"
        );

        let root = std::env::temp_dir().join(format!("oss-full-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let page = Arc::new(MemoryStore::new());
        for folder in [true, false] {
            let mut packs = on_test_clock();
            if folder {
                packs.set_data_root(Some(root.clone()));
            } else {
                packs.set_data_store(page.clone());
            }
            packs.set_zone(Some("zone.test:5000"));
            packs.write_blob("test.full", "dat", Some(&full.to_bytes()));
            assert_eq!(packs.read_store("test.full"), full, "folder: {folder}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A kept entry that is damaged or larger than the client ever writes is
    /// ignored with a log line, the pack starting with none: in the page's
    /// storage as in a folder.
    #[test]
    fn damaged_or_oversized_pack_data_is_ignored() {
        let page = Arc::new(MemoryStore::new());
        let mut packs = on_test_clock();
        packs.set_data_store(page.clone());
        packs.set_zone(Some("zone.test:5000"));
        let key = |kind: &str| format!("zone.test_5000 pack-test.script.{kind}");
        page.write(&key("dat"), b"not a store").unwrap();
        page.write(&key("look"), b"= not toml =").unwrap();
        assert!(packs.read_store("test.script").is_empty());
        assert!(packs.look_overrides("test.script").0.is_empty());
        page.write(&key("dat"), &vec![0; MAX_STORED + 1]).unwrap();
        page.write(&key("windows"), &vec![b'1'; MAX_KEPT + 1])
            .unwrap();
        assert!(packs.read_store("test.script").is_empty());
        assert_eq!(packs.read_places("test.script"), Default::default());
    }

    /// The pack `id` with `hud`, TOML of `[[hud_slot]]` and `[[hud_panel]]`,
    /// as its manifest's HUD entries, and `source` as its script, or no
    /// script for `None`.
    fn hud_pack(id: &str, hud: &str, source: Option<&str>) -> Pack {
        let mut pack = named_pack(id, source.unwrap_or(""));
        pack.manifest.api_version = 2;
        let text = format!(
            "pack_id = \"{id}\"\nversion = \"1.0.0\"\napi_version = 2\nname = \"{id}\"\ndescription = \"A HUD.\"\n{hud}"
        );
        pack.manifest.hud = oss_session::pack::validate_manifest(&text, 2, u8::MAX)
            .expect("a valid manifest")
            .hud;
        if source.is_none() {
            pack.entry = None;
            pack.files.clear();
        }
        pack
    }

    /// The classic HUD on a 640 x 480 screen, with the radar at the bottom
    /// right.
    fn classic() -> oss_sandbox::hud_slots::Classic {
        use oss_sandbox::hud_slots::{Classic, Rect, Slot};
        let mut c = Classic {
            screen: (640, 480),
            ..Classic::default()
        };
        c.rects[Slot::Radar as usize] = Rect::new(526, 366, 114, 114);
        c
    }

    const RADAR_TOP_LEFT: &str =
        "[[hud_slot]]\nname = \"radar\"\nplace = { anchor = \"tl\", dx = 4, dy = 40 }\n";

    /// A pack of art and a manifest (#606): its `[[hud_slot]]` moves the
    /// radar and its `[[hud_panel]]` adds a boxed panel, with no script at
    /// all; when it stops they go.
    #[test]
    fn a_pack_with_no_script_moves_the_radar_and_adds_a_panel() {
        use oss_sandbox::hud_slots::{Seen, State};
        let mut packs = Packs::default();
        packs.hud_board().set_view(classic(), &State::default());
        let hud = format!(
            "{RADAR_TOP_LEFT}[[hud_panel]]\nname = \"score\"\nw = 160\nh = 24\nplace = {{ anchor = \"tc\", dy = 32 }}\nframe = \"box\"\n"
        );
        packs.start(&hud_pack("test.art", &hud, None), 1, reserved());
        assert!(!packs.is_running("test.art"), "no script runs");
        let board = packs.hud_board();
        let radar = board.slot("test.art", "radar").unwrap();
        assert_eq!((radar.rect.x, radar.rect.y), (4, 40));
        assert_eq!(radar.by, Seen::You);
        let score = board.slot("test.art", "test.art:score").unwrap();
        assert!(score.shown);
        assert_eq!(score.boxed, Some(true));
        assert_eq!((score.rect.w, score.rect.h, score.rect.y), (160, 24, 32));

        packs.stop("test.art");
        let radar = packs.hud_board().slot("test.other", "radar").unwrap();
        assert_eq!((radar.rect.x, radar.by), (526, Seen::Classic), "back home");
        assert!(
            packs.hud_board().state().panels.is_empty(),
            "the panel went"
        );
    }

    /// The manifest's requests are made before `on_load`: the script finds
    /// the radar its own, and can change and release what the manifest
    /// asked for.
    #[test]
    fn a_script_finds_the_manifest_requests_in_on_load() {
        use oss_sandbox::hud_slots::{Seen, State};
        // What `on_load` finds: the radar's request (`hud_release` says
        // whether there was one) and the items' slot already the pack's.
        const SCRIPT: &str = "heard = ''\n\
            function on_load()\n\
              local items = oss.hud_take('items', { row = true, place = { anchor = 'br' } })\n\
              heard = tostring(oss.hud_release('radar')) .. ' ' .. tostring(items)\n\
            end\n\
            function on_draw_hud(ui) ui.text(0, 0, heard) end";
        let hud = format!("{RADAR_TOP_LEFT}[[hud_slot]]\nname = \"items\"\n");
        let mut packs = Packs::default();
        packs.hud_board().set_view(classic(), &State::default());
        packs.start(&hud_pack("test.both", &hud, Some(SCRIPT)), 1, reserved());
        assert!(packs.is_running("test.both"));
        packs.draw_hooks(Layer::Hud, SCREEN);
        match packs.list[0].hud.first() {
            Some(DrawOp::Text { text, .. }) => {
                assert_eq!(text, "true true", "the radar's request was there")
            }
            other => panic!("{other:?}"),
        }
        let board = packs.hud_board();
        assert_eq!(
            board.slot("test.both", "radar").unwrap().by,
            Seen::Classic,
            "released in on_load: so it was there"
        );
        let state = board.state();
        let items = state
            .claims
            .iter()
            .find(|c| c.pack == "test.both" && c.slot == oss_sandbox::hud_slots::Slot::Items)
            .expect("the items request");
        assert!(items.how.row, "changed by on_load");
        assert_eq!(
            items.how.place.map(|p| p.anchor),
            Some(oss_sandbox::hud_slots::Anchor::BR)
        );
    }

    /// A reload starts the new version as the pack starts: with its
    /// manifest's requests made, the new manifest's.
    #[test]
    fn a_reload_makes_the_new_manifest_requests() {
        use oss_sandbox::hud_slots::{Seen, State};
        let mut packs = Packs::default();
        packs.hud_board().set_view(classic(), &State::default());
        let src = Some("function on_load() end");
        packs.start(&hud_pack("test.re", RADAR_TOP_LEFT, src), 1, reserved());
        assert_eq!(
            packs.hud_board().slot("test.re", "radar").unwrap().by,
            Seen::You
        );
        packs.reload(&hud_pack("test.re", RADAR_TOP_LEFT, src));
        assert_eq!(
            packs.hud_board().slot("test.re", "radar").unwrap().by,
            Seen::You,
            "kept across the reload"
        );
        let chat = "[[hud_slot]]\nname = \"chat\"\ndraw = \"hidden\"\n";
        packs.reload(&hud_pack("test.re", chat, src));
        let board = packs.hud_board();
        assert_eq!(board.slot("test.re", "radar").unwrap().by, Seen::Classic);
        assert!(!board.slot("test.re", "chat").unwrap().shown, "the new one");
    }

    /// A bad entry is skipped and said in the console; the others apply.
    #[test]
    fn a_bad_hud_entry_is_skipped_and_said() {
        use oss_sandbox::hud_slots::{Seen, State};
        let hud = format!("[[hud_slot]]\nname = \"minimap\"\n{RADAR_TOP_LEFT}");
        let mut packs = Packs::default();
        packs.hud_board().set_view(classic(), &State::default());
        packs.start(&hud_pack("test.bad", &hud, None), 1, reserved());
        assert_eq!(
            packs.hud_board().slot("test.bad", "radar").unwrap().by,
            Seen::You
        );
        let lines: Vec<String> = packs.console_lines().into_iter().map(|l| l.text).collect();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("hud_slot 1 name \"minimap\" is not a HUD slot.")),
            "{lines:?}"
        );
    }

    /// A pack with no script ranks as the zone says, as a running one does.
    #[test]
    fn a_pack_with_no_script_ranks_as_the_zone_says() {
        use oss_sandbox::hud_slots::{Seen, State};
        let mut packs = Packs::default();
        packs.hud_board().set_view(classic(), &State::default());
        packs.start(&hud_pack("test.first", RADAR_TOP_LEFT, None), 1, reserved());
        let br = "[[hud_slot]]\nname = \"radar\"\nplace = { anchor = \"br\" }\n";
        packs.start(&hud_pack("test.zone", br, None), 2, reserved());
        assert_eq!(
            packs.hud_board().slot("test.zone", "radar").unwrap().by,
            Seen::Pack
        );
        packs.set_required(BTreeSet::from(["test.zone".to_string()]));
        assert_eq!(
            packs.hud_board().slot("test.zone", "radar").unwrap().by,
            Seen::You
        );
        packs.unload_all();
        assert!(packs.hud_board().state().claims.is_empty(), "all gone");
    }

    // Item rows (lua-client-api 0.20.0, oss-client#609).

    use super::{Column, ItemArt, item_rows, set_item_frame};
    use crate::gfx::{Region, TextureId};

    /// A column of the client's items: 26 wide, 7 rows of 25.
    fn item_column_at(x: f64, y: f64, row: bool) -> Column {
        Column {
            width: 640.0,
            height: 480.0,
            items: Some(item_rows::Items {
                at: item_rows::Rect {
                    x,
                    y,
                    w: 26.0,
                    h: 175.0,
                },
                row,
            }),
            frame: super::super::hud::ITEM_FRAME,
            chat: None,
        }
    }

    fn item_art() -> ItemArt {
        ItemArt {
            atlas: TextureId::for_test(0),
            marker: Region {
                x: 152,
                y: 120,
                w: 4,
                h: 24,
            },
            tab: Region {
                x: 0,
                y: 0,
                w: 132,
                h: 26,
            },
            row: false,
        }
    }

    /// A pack with the arena board example's images, whose HUD hook adds `rows`
    /// item rows and keeps what each call returned in `got`, and counts its
    /// runs in `runs`.
    fn rows_pack(id: &str, rows: usize) -> Pack {
        let mut pack = load_example("arena-board");
        let source = format!(
            "runs, got = 0, {{}}\n\
             function on_ui_event(ev) if ev.kind == 'click' then clicked = ev.id end end\n\
             function peek(what)\n\
               if what == 'got' then return table.concat(got, ' ') end\n\
               return tostring(_G[what])\n\
             end\n\
             function on_draw_hud(ui)\n\
               runs = runs + 1\n\
               for i = 1, {rows} do\n\
                 local x, y, w, h = ui.item_row('assets/img/flag.png', {{ count = i, id = 'row' .. i }})\n\
                 got[i] = x and (x .. ',' .. y .. ',' .. w .. ',' .. h) or 'nil'\n\
               end\n\
             end\n"
        );
        pack.manifest.pack_id = id.into();
        pack.manifest.api_version = 2;
        pack.files
            .insert("scripts/main.lua".into(), source.into_bytes());
        pack.entry = Some("scripts/main.lua".into());
        pack
    }

    /// The pack's `peek(what)`: its rows' returns (`got`), `runs` or `clicked`.
    fn peek(packs: &mut Packs, n: usize, what: &str) -> String {
        let now = packs.now();
        let o = packs.list[n]
            .script
            .call("peek", &[oss_sandbox::Value::String(what.into())], now);
        match o.result.expect("peek runs").first() {
            Some(oss_sandbox::Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn item_rows_continue_the_column_and_run_the_hook_again_when_it_moves() {
        let mut packs = Packs::default();
        packs.start(&rows_pack("test.rows", 2), 0, reserved());
        set_item_frame(item_column_at(0.0, 100.0, false), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        let returned = |packs: &Packs| {
            packs.list[0]
                .item_rows
                .iter()
                .map(|r| r.returned)
                .collect::<Vec<_>>()
        };
        let rect = |x, y| {
            Some(item_rows::Rect {
                x,
                y,
                w: 26.0,
                h: 25.0,
            })
        };
        assert_eq!(returned(&packs), [rect(0.0, 275.0), rect(0.0, 300.0)]);
        assert_eq!(packs.list[0].item_rows[0].count, Some(1));
        assert_eq!(peek(&mut packs, 0, "got"), "0,275,26,25 0,300,26,25");

        // Nothing changed: the hook doesn't run again.
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(peek(&mut packs, 0, "runs"), "1");

        // The player moved the column: the rows move with it, and the hook
        // runs again so what it returned is where they are.
        set_item_frame(item_column_at(400.0, 50.0, false), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(peek(&mut packs, 0, "runs"), "2");
        assert_eq!(returned(&packs), [rect(400.0, 225.0), rect(400.0, 250.0)]);

        // No column (dead, spectating): nil, and again when it is back.
        let mut gone = item_column_at(400.0, 50.0, false);
        gone.items = None;
        set_item_frame(gone, item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(peek(&mut packs, 0, "got"), "nil nil");
        assert_eq!(peek(&mut packs, 0, "runs"), "3");
        set_item_frame(item_column_at(400.0, 50.0, false), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(peek(&mut packs, 0, "runs"), "4");
    }

    /// A hook run again only because the column moved keeps each row's
    /// countdown: the pack's own clock is up to a tick behind, so the value it
    /// gives again (here always the same) must not restart the cooldown, nor
    /// bring back one that has ended. A run for any other reason takes the
    /// pack's value as it is.
    #[test]
    fn a_rerun_for_a_moved_column_keeps_the_cooldowns_counting() {
        let mut packs = Packs::default();
        let mut pack = load_example("arena-board");
        pack.manifest.pack_id = "test.cooldown".into();
        pack.manifest.api_version = 2;
        pack.files.insert(
            "scripts/main.lua".into(),
            b"function on_draw_hud(ui)\n\
              ui.item_row('assets/img/flag.png', { cooldown = 10, id = 'a' })\n\
              ui.item_row('assets/img/flag.png', { cooldown = 10 })\n\
              end\n"
                .to_vec(),
        );
        pack.entry = Some("scripts/main.lua".into());
        packs.start(&pack, 0, reserved());
        let at = |x: f64| item_column_at(x, 100.0, false);
        set_item_frame(at(0.0), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        let later = |packs: &mut Packs, s: f64| {
            packs.started = packs
                .started
                .checked_sub(std::time::Duration::from_secs_f64(s))
                .expect("an earlier start");
        };
        let cooldowns = |packs: &Packs| {
            packs.list[0]
                .item_rows
                .iter()
                .map(|r| r.cooldown)
                .collect::<Vec<_>>()
        };
        let near = |c: Option<f64>, want: f64| c.is_some_and(|c| (c - want).abs() < 0.05);

        // Four seconds on, the player moves the column: the rows still end
        // six seconds from now, though the pack said 10 again.
        later(&mut packs, 4.0);
        set_item_frame(at(300.0), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        let c = cooldowns(&packs);
        assert!(near(c[0], 6.0) && near(c[1], 6.0), "{c:?}");

        // Seven more on, they have ended: a move doesn't bring them back,
        // and neither does the next one.
        later(&mut packs, 7.0);
        set_item_frame(at(0.0), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(cooldowns(&packs), [Some(0.0), Some(0.0)]);
        later(&mut packs, 2.0);
        set_item_frame(at(300.0), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(cooldowns(&packs), [Some(0.0), Some(0.0)]);
        // An ended row draws as one with no cooldown: not dimmed.
        let column = at(300.0);
        let (placed, _) = item_rows::item_rows(&column, 0, &packs.list[0].item_rows, 0.0);
        assert!(
            placed.iter().all(|p| p.is_some_and(|p| !p.dim)),
            "{placed:?}"
        );

        // A run for another reason (a hook call, an event) takes the pack's
        // value: a new cooldown.
        packs.list[0].redraw = [true; super::pack_fx::LAYERS];
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(cooldowns(&packs), [Some(10.0), Some(10.0)]);
    }

    /// What a pack's `on_ui_event` prints for the action events.
    const TELL: &str =
        "function on_ui_event(ev) print(ev.kind .. ' ' .. ev.id .. ' ' .. tostring(ev.key)) end\n";

    /// A pack action (lua-client-api 0.19.0): a press fires it, the key map
    /// lists and rebinds it, and the player's binding is kept per zone and
    /// pack across a client restart, winning over the suggestion.
    #[test]
    fn a_pack_action_fires_rebinds_and_keeps_its_key_across_a_restart() {
        let root = std::env::temp_dir().join(format!("oss-pack-actions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = format!(
            "{TELL}function on_load() oss.action('cap.bank', {{label = 'Use Capacitor Bank', group = 'Abilities', key = 'F9'}}); print('key ' .. tostring(oss.action_key('cap.bank'))) end"
        );
        let fresh = || {
            let mut packs = Packs::default();
            packs.set_data_root(Some(root.clone()));
            packs.set_zone(Some("zone.test:5000"));
            packs
        };
        let last = |packs: &Packs| packs.console_text().last().cloned().unwrap_or_default();

        let mut packs = fresh();
        packs.start(&script_pack(&src), 3, reserved());
        assert!(last(&packs).ends_with("key F9"), "{:?}", last(&packs));
        assert!(packs.press("F9").0);
        assert!(
            last(&packs).ends_with("action cap.bank nil"),
            "{:?}",
            last(&packs)
        );
        assert!(!packs.press("F10").0, "no action holds F10");
        assert!(
            !packs.key("F9", true).0,
            "an action's key is not a bound key"
        );

        // Nothing fires while the chat line is open.
        let lines = packs.console_text().len();
        packs.set_chat_open(true);
        packs.press("F9");
        assert_eq!(packs.console_text().len(), lines);
        packs.set_chat_open(false);

        // The key map lists it under its pack, and rebinds it.
        let listed = packs.actions();
        assert_eq!(listed.len(), 1);
        let (id, name, actions) = &listed[0];
        assert_eq!((id.as_str(), name.as_str()), ("test.script", "Test"));
        let a = actions.get("cap.bank").expect("declared");
        assert_eq!(
            (a.label.as_str(), a.group.as_deref(), a.key.as_deref()),
            ("Use Capacitor Bank", Some("Abilities"), Some("F9"))
        );
        packs.rebind_action("test.script", "cap.bank", Some("F10"));
        assert!(
            last(&packs).ends_with("rebind cap.bank F10"),
            "{:?}",
            last(&packs)
        );
        // The game's key is refused: nothing changes.
        let lines = packs.console_text().len();
        packs.rebind_action("test.script", "cap.bank", Some("F3"));
        assert_eq!(packs.console_text().len(), lines);
        assert!(!packs.press("F9").0);
        packs.press("F10");
        assert!(last(&packs).ends_with("action cap.bank nil"));
        packs.stop("test.script");
        let file = root.join("zone.test_5000").join("pack-test.script.keys");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "cap.bank F10\n");

        // After a restart the player's key wins over the suggestion.
        drop(packs);
        let mut packs = fresh();
        packs.start(&script_pack(&src), 3, reserved());
        assert!(last(&packs).ends_with("key F10"), "{:?}", last(&packs));
        // Unbound by the player: kept so too.
        packs.rebind_action("test.script", "cap.bank", None);
        assert!(last(&packs).ends_with("rebind cap.bank nil"));
        packs.flush_saved();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "cap.bank\n");
        // In another zone the pack has none of them.
        packs.stop("test.script");
        packs.set_zone(Some("zone.other:5000"));
        packs.start(&script_pack(&src), 3, reserved());
        assert!(last(&packs).ends_with("key F9"), "{:?}", last(&packs));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// No key has two holders across packs (lua-client-api 0.19.0): an
    /// action takes no key another pack holds, no pack's `bind_key` or
    /// `bind_menu_key` takes another pack's action key, and the player's
    /// rebind wins over another pack's action, which is told first.
    #[test]
    fn no_key_has_two_holders_across_packs() {
        let named = |id: &str, src: &str| {
            let mut p = script_pack(src);
            p.manifest.pack_id = id.into();
            p
        };
        let mut packs = Packs::default();
        packs.start(
            &named(
                "test.keys",
                "function on_load() print('bind ' .. tostring(oss.bind_key('F10'))) end",
            ),
            1,
            reserved(),
        );
        packs.start(
            &named(
                "test.first",
                &format!(
                    "{TELL}function on_load() oss.action('a', {{label = 'A', key = 'F9'}}); oss.action('b', {{label = 'B', key = 'F10'}}); print('first ' .. tostring(oss.action_key('a')) .. ' ' .. tostring(oss.action_key('b'))) end"
                ),
            ),
            2,
            reserved(),
        );
        packs.start(
            &named(
                "test.second",
                &format!(
                    "{TELL}function on_load() oss.action('x', {{label = 'X', key = 'F9'}}); print('second ' .. tostring(oss.action_key('x')) .. ' ' .. tostring(oss.bind_key('F9')) .. ' ' .. tostring(oss.bind_menu_key('F9'))) end"
                ),
            ),
            3,
            reserved(),
        );
        let text = packs.console_text();
        assert!(text.iter().any(|l| l.ends_with("bind true")), "{text:?}");
        assert!(text.iter().any(|l| l.ends_with("first F9 nil")), "{text:?}");
        assert!(
            text.iter().any(|l| l.ends_with("second nil false false")),
            "{text:?}"
        );

        // The player puts the second pack's action on F9: the first pack's
        // loses it, and is told first.
        let before = packs.console_text().len();
        packs.rebind_action("test.second", "x", Some("F9"));
        let said = packs.console_text()[before..].to_vec();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].ends_with("rebind a nil"), "{said:?}");
        assert!(said[1].ends_with("rebind x F9"), "{said:?}");
        packs.press("F9");
        assert!(
            packs
                .console_text()
                .last()
                .unwrap()
                .ends_with("action x nil")
        );

        // A key a pack holds with bind_key stays its: the player frees it
        // first.
        let before = packs.console_text().len();
        packs.rebind_action("test.second", "x", Some("F10"));
        assert_eq!(packs.console_text().len(), before);

        // A pack that stops frees its actions' keys.
        packs.stop("test.second");
        assert!(!packs.press("F9").0);
        packs.rebind_action("test.first", "a", Some("F9"));
        assert!(
            packs
                .console_text()
                .last()
                .unwrap()
                .ends_with("rebind a F9")
        );
    }

    /// An action a pack removes frees its key for the other packs at once:
    /// another pack's action may take it.
    #[test]
    fn a_removed_action_frees_its_key_for_other_packs() {
        let named = |id: &str, src: &str| {
            let mut p = script_pack(src);
            p.manifest.pack_id = id.into();
            p
        };
        let mut packs = Packs::default();
        packs.start(
            &named(
                "test.first",
                "function on_load() oss.action('a', {label = 'A', key = 'F9'}) end\n\
                 function on_ext() oss.remove_action('a') end",
            ),
            2,
            reserved(),
        );
        packs.start(
            &named(
                "test.second",
                "local function show() print('x ' .. tostring(oss.action_key('x'))) end\n\
                 function on_load() oss.action('x', {label = 'X', key = 'F9'}); show() end\n\
                 function on_ext() oss.remove_action('x'); oss.action('x', {label = 'X', key = 'F9'}); show() end",
            ),
            3,
            reserved(),
        );
        let last = |packs: &Packs| packs.console_text().last().cloned().unwrap_or_default();
        assert!(last(&packs).ends_with("x nil"), "{:?}", last(&packs));
        packs.ext(2, b"");
        packs.ext(3, b"");
        assert!(last(&packs).ends_with("x F9"), "{:?}", last(&packs));
        assert!(packs.press("F9").0, "the second pack's action holds it");
    }

    /// The player gives a game control an action's key: the game has it,
    /// and the action is unbound and told.
    #[test]
    fn a_game_key_moved_onto_an_action_s_key_unbinds_it() {
        let src = format!(
            "{TELL}function on_load() oss.action('cap.bank', {{label = 'Use', key = 'F9'}}) end"
        );
        let mut packs = Packs::default();
        packs.start(&script_pack(&src), 3, reserved());
        assert!(packs.press("F9").0);
        let mut game = reserved();
        game.insert("F9".into());
        packs.tick(1.0, None, &[], Shown::default(), None, &game);
        let text = packs.console_text();
        assert!(
            text.iter().any(|l| l.ends_with("rebind cap.bank nil")),
            "{text:?}"
        );
        assert!(!packs.press("F9").0);
    }

    #[test]
    fn item_rows_stack_in_load_order() {
        let mut packs = Packs::default();
        packs.start(&rows_pack("test.first", 1), 0, reserved());
        packs.start(&rows_pack("test.second", 2), 1, reserved());
        set_item_frame(item_column_at(0.0, 100.0, false), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        assert_eq!(peek(&mut packs, 0, "got"), "0,275,26,25");
        assert_eq!(peek(&mut packs, 1, "got"), "0,300,26,25 0,325,26,25");
    }

    #[test]
    fn a_click_on_an_item_row_goes_to_its_pack_and_selects_no_ship() {
        let mut packs = Packs::default();
        packs.start(&rows_pack("test.rows", 2), 0, reserved());
        set_item_frame(item_column_at(0.0, 100.0, false), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs.place_item_rows();
        let (taken, _) = packs.click(10.0, 305.0);
        assert!(taken, "the second row takes it, so it selects no ship");
        assert_eq!(peek(&mut packs, 0, "clicked"), "row2");
        assert!(
            !packs.click(10.0, 200.0).0,
            "the client's own column is no row"
        );
    }

    /// #522: the HUD style's item rows take no clicks, even when it
    /// defines `on_ui_event`, which it never gets.
    #[test]
    fn a_hud_styles_item_rows_take_no_clicks() {
        let mut packs = Packs::default();
        packs.set_style(Some("test.style".into()));
        packs.start(&rows_pack("test.style", 2), 0, reserved());
        set_item_frame(item_column_at(0.0, 100.0, false), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs.place_item_rows();
        assert!(packs.list[0].buttons.is_empty(), "its rows are no buttons");
        assert!(!packs.click(10.0, 305.0).0);
        assert_eq!(peek(&mut packs, 0, "clicked"), "nil");
    }

    #[test]
    fn a_pack_without_on_ui_event_gets_no_clicks_from_its_rows() {
        // A HUD style has no on_ui_event, so its rows' ids are ignored.
        let mut pack = rows_pack("test.style", 1);
        let source = String::from_utf8(pack.files["scripts/main.lua"].clone()).unwrap();
        pack.files.insert(
            "scripts/main.lua".into(),
            source
                .replace("function on_ui_event(ev)", "local function unused(ev)")
                .into_bytes(),
        );
        let mut packs = Packs::default();
        packs.start(&pack, 0, reserved());
        set_item_frame(item_column_at(0.0, 100.0, false), item_art());
        packs.draw_hooks(Layer::Hud, SCREEN);
        packs.place_item_rows();
        assert!(!packs.click(10.0, 280.0).0);
    }
}
