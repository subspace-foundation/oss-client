//! The client pack API (`lua-client-api`, API 1): the hooks a client calls,
//! the `oss` table, drawing and input.
//!
//! The script is a view and a request. The host stamps every send with the
//! pack's own index, game state is limited to what the client already draws,
//! and keys bound to flying, firing or chat are refused.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

#[cfg(feature = "lua")]
use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue};

use crate::Script;
use crate::graphics;
#[cfg(feature = "lua")]
use crate::graphics::{Blend, Burst, Motion, Paint, Pulse, Style, Takes};
#[cfg(feature = "lua")]
use crate::store::Saved;
use crate::store::Store;
#[cfg(feature = "lua")]
use crate::widgets::Kind;
use crate::widgets::{self, Widget};
#[cfg(feature = "lua")]
use crate::{
    Align, Api, Color, DrawOp, Effect, Host, Layer, Outcome, Release, Value, limit, sound,
};

/// The largest `oss.send` payload: the default frame limit minus the header.
pub const MAX_SEND: usize = 472;
/// Sends per pack per second of host time.
pub const SENDS_PER_SECOND: u32 = 20;
/// The extension protocol's control index (`0xFFFF`), never a pack's `DATA`
/// channel. A pack started on it (one of the player's personal packs) has
/// no channel: its `oss.send` returns false.
pub const CONTROL_PACK_IDX: u16 = 0xFFFF;
/// Sounds per pack per second of host time.
pub const SOUNDS_PER_SECOND: u32 = 8;
/// Drawing calls per hook call.
pub const MAX_DRAWS: u32 = 1000;
/// The longest text, label, title, id or asset path a drawing call keeps,
/// in bytes; longer ones are cut.
pub const MAX_DRAW_TEXT: usize = 256;
/// The longest text `oss.chat_input` puts in the chat line, in bytes.
pub const MAX_CHAT_INPUT: usize = 250;

/// The longest pack settings key, in bytes
/// ([pack settings](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/pack-settings.md)).
pub const MAX_SETTINGS_KEY: usize = 32;
/// The longest pack settings value, in bytes.
pub const MAX_SETTINGS_VALUE: usize = 8192;
/// The most keys a pack's settings hold.
pub const MAX_SETTINGS_KEYS: usize = 64;
/// The most bytes of keys and values a pack's settings hold.
pub const MAX_SETTINGS_BYTES: usize = 16384;
/// How long the host waits for the zone's answer to `oss.configure`, in
/// milliseconds of host time, before it answers `"timeout"`.
pub const CONFIGURE_TIMEOUT_MS: u64 = 10_000;

/// The zone's settings for the pack in this arena, as the client holds them
/// (`oss.settings()`, `oss.can_configure()`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackSettings {
    /// The zone's revision of them.
    pub revision: u32,
    /// Key to value. Values are bytes; the zone never reads them.
    pub entries: BTreeMap<String, Vec<u8>>,
    /// Whether the zone lets this player change them.
    pub can_configure: bool,
}

/// A pack's look as the host resolves it (lua-client-api "Look"): what
/// `oss.look()` returns and what `oss.variant_path` picks from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    /// Each look setting's value in Lua's shape, in the manifest's order.
    pub values: Vec<(String, crate::Value)>,
    /// The pack's variant sets, in the manifest's order.
    pub sets: Vec<LookSet>,
}

/// One variant set of a pack's look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookSet {
    pub set: String,
    /// The folder of the variant chosen for the set.
    pub chosen: String,
    /// The folder of the set's default variant, its first.
    pub default: String,
}

/// Resolves a pack's look from the zone's settings held (or none). The
/// host keeps the player's overrides; it changes them with
/// [`Script::change_look`] so the pack is told.
pub type LookFn = Rc<dyn Fn(Option<&PackSettings>) -> Look>;

/// The host's [`LookFn`], if the pack has a look.
#[derive(Clone, Default)]
pub struct LookSource(pub Option<LookFn>);

impl LookSource {
    /// The look with these settings held; empty for a pack without one.
    pub fn get(&self, settings: Option<&PackSettings>) -> Look {
        self.0.as_ref().map(|f| f(settings)).unwrap_or_default()
    }
}

impl std::fmt::Debug for LookSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "LookSource(..)"
        } else {
            "LookSource(None)"
        })
    }
}

/// The keys of `after` whose values differ from `before`'s, in `after`'s
/// order.
pub fn look_changes(before: &Look, after: &Look) -> Vec<String> {
    after
        .values
        .iter()
        .filter(|(k, v)| before.values.iter().find(|(b, _)| b == k).map(|(_, b)| b) != Some(v))
        .map(|(k, _)| k.clone())
        .collect()
}

/// Whether `key` is a pack settings key: 1 to 32 bytes of `a`-`z`, `0`-`9`,
/// `.`, `_` and `-`.
pub fn valid_settings_key(key: &[u8]) -> bool {
    (1..=MAX_SETTINGS_KEY).contains(&key.len())
        && key
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(b))
}

/// Why `oss.configure` sends nothing, in the order the reasons are checked;
/// `None` when the change can be sent. `changes` maps a key to its new value,
/// or `None` to delete it.
pub fn configure_refusal(
    held: Option<&PackSettings>,
    waiting: bool,
    changes: &BTreeMap<Vec<u8>, Option<Vec<u8>>>,
) -> Option<&'static str> {
    let Some(held) = held else {
        return Some("unavailable");
    };
    if !held.can_configure {
        return Some("denied");
    }
    if waiting {
        return Some("busy");
    }
    if changes.is_empty() || !changes.keys().all(|k| valid_settings_key(k)) {
        return Some("invalid");
    }
    if changes
        .values()
        .any(|v| v.as_ref().is_some_and(|v| v.len() > MAX_SETTINGS_VALUE))
    {
        return Some("too_large");
    }
    let mut after: BTreeMap<&[u8], &[u8]> = held
        .entries
        .iter()
        .map(|(k, v)| (k.as_bytes(), v.as_slice()))
        .collect();
    for (k, v) in changes {
        match v {
            Some(v) => after.insert(k, v),
            None => after.remove(k.as_slice()),
        };
    }
    let bytes: usize = after.iter().map(|(k, v)| k.len() + v.len()).sum();
    if after.len() > MAX_SETTINGS_KEYS || bytes > MAX_SETTINGS_BYTES {
        return Some("too_large");
    }
    None
}

/// What `oss.me()` and `oss.visible_players()` return for one player. A field
/// is `None` when the client does not know it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    /// Player id.
    pub pid: Option<i64>,
    /// Player name.
    pub name: Option<String>,
    /// Ship, 0-7, or 8 for spectator.
    pub ship: Option<i64>,
    /// Frequency (team).
    pub freq: Option<i64>,
    /// Position in world pixels.
    pub x: Option<f64>,
    /// Position in world pixels.
    pub y: Option<f64>,
    /// Velocity in world pixels per second. `oss.me()` only.
    pub vx: Option<f64>,
    /// Velocity in world pixels per second. `oss.me()` only.
    pub vy: Option<f64>,
    /// 0-39: 0 points up, each step 9 degrees clockwise. `oss.me()` only.
    pub rotation: Option<i64>,
    /// Energy as the HUD shows it. `oss.me()` only.
    pub energy: Option<i64>,
    /// Bounty as the HUD shows it. `oss.me()` only.
    pub bounty: Option<i64>,
    /// `false` from the player's death until they respawn. `oss.me()` only.
    pub alive: Option<bool>,
    /// API 2, `oss.visible_players()`: whether the ship is drawn on screen
    /// (`false`: only on the radar).
    pub on_screen: Option<bool>,
    /// API 2, `oss.visible_players()`: the box of the name label drawn under
    /// the ship, `[x, y, w, h]` in HUD units. Given only when `on_screen`.
    pub label: Option<[f64; 4]>,
    /// API 2, `oss.me()`: the carried-flags count the HUD shows.
    pub flags: Option<i64>,
}

/// API 2: the most entries any game-state list holds.
pub const MAX_STATE_LIST: usize = 255;

/// API 2, `oss.players()`: a player as the stat box lists them in its
/// current view. No ship and no position: those are shown only where the
/// client draws the ship. A number is `None` when the view does not draw it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    /// Player id.
    pub pid: i64,
    /// Player name.
    pub name: String,
    /// Frequency (team).
    pub freq: i64,
    /// Kills (wins), when the stat box's view shows them.
    pub kills: Option<i64>,
    /// Deaths (losses), when the stat box's view shows them.
    pub deaths: Option<i64>,
    /// Points (kill and flag points), when the stat box's view shows them.
    pub points: Option<i64>,
}

/// API 2, `oss.flags()`: a flag the client draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlagSeen {
    /// Flag id.
    pub id: i64,
    /// Position in world pixels.
    pub x: f64,
    /// Position in world pixels.
    pub y: f64,
    /// The owner's frequency; `None` for a neutral flag.
    pub freq: Option<i64>,
}

/// API 2, `oss.balls()`: a ball the client draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BallSeen {
    /// Ball id.
    pub id: i64,
    /// Position in world pixels, as drawn.
    pub x: f64,
    /// Position in world pixels, as drawn.
    pub y: f64,
    /// The pid of the ship drawn carrying it, if that ship is visible.
    pub carrier: Option<i64>,
}

/// API 2, `oss.scores()`: the scoreboard and timer the client shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scores {
    /// Team scores by frequency; empty when the client shows none.
    pub teams: BTreeMap<i64, i64>,
    /// The arena timer's remaining seconds, when the client shows one.
    pub timer: Option<f64>,
}

/// Tiles across and down the arena's map.
pub const MAP_TILES: i64 = 1024;

/// What `oss.is_wall` reads: which of the map's tiles stop a ship now, as
/// the client's own collision sees them.
#[derive(Clone, Debug, Default)]
pub struct Walls {
    /// One bit per tile, row by row: the map's tiles as they were when it
    /// was built (see [`Walls::from_fn`]).
    base: Arc<Vec<u64>>,
    /// Tiles whose state changes during play (doors, bricks), as they are
    /// now; these win over `base`.
    now: BTreeMap<(u16, u16), bool>,
}

impl Walls {
    /// Walls from `solid(tx, ty)`, asked once for every tile of the map.
    pub fn from_fn(mut solid: impl FnMut(u16, u16) -> bool) -> Self {
        let n = (MAP_TILES * MAP_TILES) as usize;
        let mut bits = vec![0u64; n.div_ceil(64)];
        for ty in 0..MAP_TILES as u16 {
            for tx in 0..MAP_TILES as u16 {
                if solid(tx, ty) {
                    let i = ty as usize * MAP_TILES as usize + tx as usize;
                    bits[i / 64] |= 1 << (i % 64);
                }
            }
        }
        Self {
            base: Arc::new(bits),
            now: BTreeMap::new(),
        }
    }

    /// The same map with the changing tiles set to how they are now.
    pub fn with_changes(&self, now: BTreeMap<(u16, u16), bool>) -> Self {
        Self {
            base: self.base.clone(),
            now,
        }
    }

    /// Whether tile (`tx`, `ty`) stops a ship. Outside the map is a wall.
    pub fn tile(&self, tx: i64, ty: i64) -> bool {
        if !(0..MAP_TILES).contains(&tx) || !(0..MAP_TILES).contains(&ty) {
            return true;
        }
        if let Some(&w) = self.now.get(&(tx as u16, ty as u16)) {
            return w;
        }
        let i = (ty * MAP_TILES + tx) as usize;
        self.base
            .get(i / 64)
            .is_some_and(|b| b & (1 << (i % 64)) != 0)
    }

    /// Whether world pixel (`x`, `y`) is on a tile that stops a ship. A
    /// coordinate that is not finite is a wall.
    pub fn at(&self, x: f64, y: f64) -> bool {
        if !x.is_finite() || !y.is_finite() {
            return true;
        }
        let tile = |v: f64| (v / 16.0).floor().clamp(-1.0, MAP_TILES as f64) as i64;
        self.tile(tile(x), tile(y))
    }
}

/// What `oss.commands()` returns for one of the zone's commands
/// ([command discovery](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/commands.md)).
/// The text is the zone's, as plain text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command {
    /// The name, as typed after `?` or `*`, in lower case.
    pub name: String,
    /// The arguments: `<name>` required, `[queue]` optional.
    pub args: String,
    /// One line saying what it does.
    pub summary: String,
    /// A label to group it by, or empty.
    pub category: String,
    /// The full help, lines separated by `\n`, or empty.
    pub help: String,
    /// How it may be sent: `"none"` (public), `"player"`, `"team"`,
    /// `"arena"`, in that order.
    pub targets: Vec<String>,
}

type HudRefs = ([(f32, f32); 12], f32);

// The renderer and the pack hooks run on the same thread, in that order.
thread_local! {
    static HUD_REFS: std::cell::Cell<Option<HudRefs>> = const { std::cell::Cell::new(None) };
    static HUD_REFS_CHANGES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Publish this frame's points in LVZ order and the drawn energy bar's half-width.
///
/// The points move with the screen and with the HUD itself (the energy bar
/// is hidden while spectating, for one), so a change counts in
/// [`hud_refs_changes`]: the client runs HUD hooks again when it moves, the
/// way it does after a screen change, instead of on every tick.
pub fn publish_hud_refs(points: [(f32, f32); 12], half_width: f32) {
    let refs = Some((points, half_width));
    if HUD_REFS.get() != refs {
        HUD_REFS.set(refs);
        HUD_REFS_CHANGES.set(HUD_REFS_CHANGES.get().wrapping_add(1));
    }
}

/// How many times the published HUD points have changed on this thread.
pub fn hud_refs_changes() -> u64 {
    HUD_REFS_CHANGES.get()
}

thread_local! {
    static ITEM_COLUMN: std::cell::Cell<Option<(crate::item_rows::Column, usize)>> =
        const { std::cell::Cell::new(None) };
}

/// Publish the item column the next HUD hook's `ui.item_row` calls place
/// their rows in, and how many rows earlier packs drew in it this frame.
/// The client publishes it before each pack's HUD hook; unpublished, every
/// `ui.item_row` returns `nil`.
pub fn publish_item_column(column: crate::item_rows::Column, rows_before: usize) {
    ITEM_COLUMN.set(Some((column, rows_before)));
}

/// `ui.ref`'s names, in LVZ order: an index into the published points.
#[cfg(feature = "lua")]
fn hud_ref_index(name: &LuaValue) -> mlua::Result<usize> {
    const NAMES: [&str; 12] = [
        "top_left",
        "center",
        "bottom_right",
        "stat_box",
        "specials_top",
        "specials_bottom",
        "energy_below",
        "chat_top",
        "radar",
        "radar_text",
        "weapons_top",
        "weapons_bottom",
    ];
    let LuaValue::String(name) = name else {
        return Err(mlua::Error::runtime("ui.ref: expected a string"));
    };
    NAMES
        .iter()
        .position(|n| n.as_bytes() == &*name.as_bytes())
        .ok_or_else(|| mlua::Error::runtime("ui.ref: unknown name"))
}

/// The point `ui.ref` gives for `index` on `screen`, and the energy bar's
/// half-width: the published points, or the classic ones before any.
#[cfg(feature = "lua")]
fn hud_ref_point(screen: Screen, index: usize) -> (f64, f64, f64) {
    if let Some((points, half)) = HUD_REFS.get() {
        let (x, y) = points[index];
        (x as f64, y as f64, half as f64)
    } else {
        let center = (screen.width / 2.0).floor();
        match index {
            1 => (center, (screen.height / 2.0).floor(), 0.0),
            2 => (screen.width, screen.height, 0.0),
            6 => (center, 28.0, 240.0),
            _ => (0.0, 0.0, 0.0),
        }
    }
}

/// `ui.ref(name)`: the point's `x, y`, and for `energy_below` the bar's
/// half-width too.
#[cfg(feature = "lua")]
fn hud_ref(index: usize, (x, y, half): (f64, f64, f64)) -> MultiValue {
    let mut values = MultiValue::with_capacity(3);
    values.push_back(LuaValue::Number(x));
    values.push_back(LuaValue::Number(y));
    if index == 6 {
        values.push_back(LuaValue::Number(half));
    }
    values
}

/// Something a window may be placed against, read in an `on_draw_hud`
/// call: a `ui.ref` point by its index, or a slot by its `ui.slot` name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(not(feature = "lua"), allow(dead_code))]
enum Looked {
    Ref(usize),
    Slot(String),
}

/// The most reads an `on_draw_hud` call records: every `ui.ref` point, every
/// classic slot and a full set of the pack's own panels.
#[cfg(feature = "lua")]
const MAX_LOOKED: usize = 12 + crate::hud_slots::Slot::ALL.len() + crate::hud_slots::MAX_PANELS;

/// What a [`Looked`] gave: a point's `x, y` and half-width, or a slot's
/// `x, y, w, h`; `None` for a slot that was `nil`.
type LookedAt = Option<[f64; 4]>;

/// What `ui.ref` gave for `index`, as a [`LookedAt`]: the half-width
/// counts only for `energy_below`, the one point that gives it.
#[cfg(feature = "lua")]
fn ref_looked(index: usize, (x, y, half): (f64, f64, f64)) -> LookedAt {
    Some([x, y, if index == 6 { half } else { 0.0 }, 0.0])
}

/// The rect `ui.slot(name)` gives the pack now, as a [`LookedAt`].
#[cfg(feature = "lua")]
fn slot_rect(slots: &Option<(crate::hud_slots::Board, String)>, name: &str) -> LookedAt {
    let (board, pack) = slots.as_ref()?;
    let r = board.slot(pack, name)?.rect;
    Some([r.x, r.y, r.w, r.h].map(f64::from))
}

/// The screen a drawing context covers: the HUD's size in HUD units (window
/// pixels over the UI scale), the font, and the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Width in HUD units.
    pub width: f64,
    /// Height in HUD units.
    pub height: f64,
    /// The player's UI scale.
    pub scale: f64,
    /// How wide each character of the client's font is, in HUD units, for
    /// `text_width`.
    pub glyph_width: f64,
    /// The world pixel at the centre of the screen.
    pub camera_x: f64,
    /// The world pixel at the centre of the screen.
    pub camera_y: f64,
    /// HUD units per world pixel.
    pub zoom: f64,
}

impl Screen {
    /// A screen of this size in HUD units, with an 8-unit font and the
    /// camera at the world's origin at a zoom of 1.
    pub const fn new(width: f64, height: f64, scale: f64) -> Self {
        Self {
            width,
            height,
            scale,
            glyph_width: 8.0,
            camera_x: 0.0,
            camera_y: 0.0,
            zoom: 1.0,
        }
    }
}

/// The key names `oss.bind_key` accepts (the page's table), case-sensitive.
pub fn is_key_name(name: &str) -> bool {
    const OTHERS: [&str; 23] = [
        "Insert",
        "Delete",
        "Home",
        "End",
        "PgUp",
        "PgDn",
        "Up",
        "Down",
        "Left",
        "Right",
        "Numpad +",
        "Numpad -",
        "Numpad *",
        "Numpad /",
        "Numpad Enter",
        "Space",
        "Enter",
        "Tab",
        "Backspace",
        "Esc",
        "Shift",
        "Ctrl",
        "Alt",
    ];
    if name.is_empty() {
        return false;
    }
    if OTHERS.contains(&name) {
        return true;
    }
    let one = |s: &str, lo: u8, hi: u8| s.len() == 1 && (lo..=hi).contains(&s.as_bytes()[0]);
    if one(name, b'A', b'Z') || one(name, b'0', b'9') {
        return true;
    }
    if let Some(d) = name.strip_prefix("Numpad ") {
        return one(d, b'0', b'9');
    }
    if let Some(n) = name.strip_prefix('F') {
        return matches!(
            n,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12"
        );
    }
    false
}

/// An input event for a pack.
#[derive(Clone, Debug, PartialEq)]
pub enum UiEvent {
    /// A key the pack bound went down or up.
    Key { key: String, down: bool },
    /// One of the pack's buttons was clicked.
    Click { id: String },
}

/// The kind of a chat message, as the client received or sent it. Only
/// [`Public`](Self::Public), [`Team`](Self::Team), [`Freq`](Self::Freq) and
/// [`Arena`](Self::Arena) ever reach a pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatKind {
    /// Public chat in the arena, macros included.
    Public,
    /// A message to the player's own frequency.
    Team,
    /// A message from another frequency to the player's.
    Freq,
    /// A message from the zone to the whole arena.
    Arena,
    /// A private message, to or from the player.
    Private,
    /// A message to or from another zone.
    Remote,
    /// A chat channel message.
    Channel,
    /// A moderator's message to the player.
    Moderator,
}

impl ChatKind {
    /// The name a pack sees, for the kinds a pack is told of.
    fn pack_name(self) -> Option<&'static str> {
        match self {
            Self::Public => Some("public"),
            Self::Team => Some("team"),
            Self::Freq => Some("freq"),
            Self::Arena => Some("arena"),
            Self::Private | Self::Remote | Self::Channel | Self::Moderator => None,
        }
    }
}

/// Something that happened in the arena, as the game received it. The host
/// hands every one to [`Pack::game`], which decides whether the pack hears of
/// it (`lua-client-api` "Game events").
// A kill carries two players; events are few, so they are not boxed.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum GameEvent {
    /// A player was killed.
    Kill {
        /// Who made the kill.
        killer: Player,
        /// Who died; may be the killer.
        killed: Player,
        /// What the kill was worth.
        bounty: i64,
        /// Flags that passed to the killer.
        flags: i64,
    },
    /// A chat message.
    Chat {
        /// Its kind.
        kind: ChatKind,
        /// The sender, if known; the player for their own messages.
        from: Option<Player>,
        /// The text as the client shows it.
        text: String,
    },
    /// API 2: a goal the client announces.
    Goal {
        /// The scoring frequency.
        freq: i64,
        /// The scorer, when the announcement names one.
        pid: Option<i64>,
    },
    /// API 2: a flag game won, as announced.
    FlagVictory {
        /// The winning frequency.
        freq: i64,
        /// The points awarded.
        points: i64,
    },
}

impl GameEvent {
    /// Whether a pack is told of this event, for a player whose id is `me`.
    /// Kills always are. Chat is only what everyone it was sent to reads,
    /// and never a command the player typed (`?` or `*`).
    pub fn reaches_packs(&self, me: Option<i64>) -> bool {
        match self {
            Self::Kill { .. } | Self::Goal { .. } | Self::FlagVictory { .. } => true,
            Self::Chat { kind, from, text } => {
                let own = me.is_some() && from.as_ref().and_then(|f| f.pid) == me;
                kind.pack_name().is_some()
                    && !(own && (text.starts_with('?') || text.starts_with('*')))
            }
        }
    }
}

/// The game state a pack may see, which the host keeps current.
#[derive(Clone, Debug, Default)]
pub struct ClientState {
    /// The pack index the host stamps on sends.
    pub pack_idx: u16,
    /// The player's own state, once known.
    pub me: Option<Player>,
    /// The players the client would draw without any pack.
    pub visible_players: Vec<Player>,
    /// The arena name, inside an arena.
    pub arena_name: Option<String>,
    /// The arena's map, once the client has it.
    pub walls: Option<Walls>,
    /// The zone's commands this player may use, sorted by name.
    pub commands: Vec<Command>,
    /// The pack's sound paths.
    pub sounds: BTreeSet<String>,
    /// Keys `oss.bind_key` refuses: firing, steering, thrust, chat, menus.
    pub reserved_keys: BTreeSet<String>,
    /// The pack's saved data (`oss.save`, `oss.load`), for this zone.
    pub store: Store,
    /// The player the client has selected, by pid. `oss.selected()` gives it
    /// only while the player is in `visible_players`.
    pub selected: Option<i64>,
    /// The pack's data files `oss.read` returns: `assets/` files ending in
    /// `.txt` or `.json`, by pack path. [`readable_asset`] says which.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Letters other packs hold as their menu key: `oss.bind_menu_key`
    /// refuses them.
    pub menu_keys_taken: BTreeSet<String>,
    /// `oss.bind_menu_key` refuses every letter: the pack is one the zone
    /// requires, or the player turned its letter key off.
    pub no_letter_menu_key: bool,
    /// The zone's settings for the pack in this arena, once they arrived.
    /// The host changes them with [`Script::settings_arrived`] so the pack
    /// is told.
    pub settings: Option<PackSettings>,
    /// The pack's look, resolved by the host (`oss.look()`).
    pub look: LookSource,
    /// Every file path of the pack: where `oss.variant_path` looks.
    pub pack_paths: BTreeSet<String>,
    /// The manifest's `api_version`: 2 or more gives the pack the
    /// graphics of API 2 ([`crate::graphics`]). 0 is taken as 1.
    pub api_version: u8,
    /// The pack's images and their sizes in pixels, by pack path: what
    /// `ui.image_size`, grid fonts and `oss.burst` know of them.
    pub images: BTreeMap<String, (u32, u32)>,
    /// API 2: the arena's players as the stat box lists them, in its order.
    pub players: Vec<Listed>,
    /// API 2: the flags the client draws.
    pub flags: Vec<FlagSeen>,
    /// API 2: the balls the client draws.
    pub balls: Vec<BallSeen>,
    /// API 2: the scoreboard and timer the client shows.
    pub scores: Scores,
    /// API 2 (0.24.0): the game clock and arena timers the host holds from
    /// its game HUD packs' messages, for `oss.game_clock()` and
    /// `oss.arena_timers()`. Empty until the host fills it.
    pub game_clock: crate::game_hud::GameClock,
    /// API 2: the window places the client remembers for this pack
    /// ([`widgets::Places`]). A drop changes them; the host takes them with
    /// [`ClientApi::take_window_places`] to store.
    pub windows: widgets::Places,
    /// The chat line is open, with text on it: `focus = true` gives no
    /// field focus, and `oss.capture_keys` returns false to a pack that
    /// doesn't hold the capture already.
    pub chat_open: bool,
    /// Another pack's text field has focus: `oss.capture_keys` returns
    /// false.
    pub focus_elsewhere: bool,
    /// Another pack holds the key capture: `oss.capture_keys` returns false
    /// and changes nothing. The host sets it before each input it delivers.
    pub capture_elsewhere: bool,
    /// Keys no action of this pack may be bound to (lua-client-api 0.19.0):
    /// those other packs hold with `oss.bind_key`, as menu keys or for their
    /// actions. The game's own keys are the `reserved_keys`.
    pub keys_taken: BTreeSet<String>,
    /// Keys other packs' actions hold: `oss.bind_key` and
    /// `oss.bind_menu_key` refuse them, as they refuse this pack's.
    pub actions_elsewhere: BTreeSet<String>,
    /// The player's saved action bindings for this pack in this zone. The
    /// host keeps them when they change ([`ClientApi::take_bindings`]).
    pub bindings: crate::actions::Bindings,
    /// The pack runs as the player's HUD style (lua-client-api "HUD
    /// styles"): the HUD part of the API only. The functions in
    /// [`HUD_STYLE_NIL`] and the widgets are `nil`, `oss.burst` draws on
    /// the HUD only, and only the hooks in [`HUD_STYLE_HOOKS`] are called.
    pub hud_style: bool,
}

/// The `oss` functions that are `nil` in a HUD style (lua-client-api "HUD
/// styles"): those that reach the zone (`oss.send`, `oss.configure`), the
/// chat line, key binding (bind keys, and actions, which bind keys too),
/// key capture and menu keys. The widgets go from the HUD's drawing
/// context.
pub const HUD_STYLE_NIL: [&str; 10] = [
    "send",
    "configure",
    "chat_input",
    "bind_key",
    "bind_menu_key",
    "capture_keys",
    "release_keys",
    "action",
    "remove_action",
    "action_key",
];

/// The only hooks a HUD style gets (lua-client-api "HUD styles"). Every
/// other one, such as `on_chat`, `on_kill`, `on_ext` or `on_ui_event`, is
/// never called, whatever the style defines.
pub const HUD_STYLE_HOOKS: [&str; 9] = [
    "on_load",
    "on_unload",
    "on_arena_enter",
    "on_arena_leave",
    "on_tick",
    "on_draw_hud",
    "on_hud_slot",
    "on_look",
    "on_settings",
];

impl ClientState {
    /// Whether the pack has API 2's graphics.
    pub fn graphics(&self) -> bool {
        self.api_version >= graphics::API_GRAPHICS
    }

    /// Whether the pack has API 2's game state ("Game state (API 2)"): the
    /// same version as its graphics.
    pub fn game_state(&self) -> bool {
        self.graphics()
    }
}

/// Whether `oss.read` may return the pack file at `path`: a file under
/// `assets/` ending in `.txt` or `.json`.
pub fn readable_asset(path: &str) -> bool {
    path.starts_with("assets/") && (path.ends_with(".txt") || path.ends_with(".json"))
}

/// Whether `name` is a letter key, `"A"` to `"Z"`: a menu key may be one.
pub fn is_letter_key(name: &str) -> bool {
    name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase()
}

/// The keys a [key capture](ClientApi::has_capture) gives the pack: letters,
/// digits, `Backspace` and `Esc`.
pub fn is_captured_key(name: &str) -> bool {
    is_letter_key(name)
        || (name.len() == 1 && name.as_bytes()[0].is_ascii_digit())
        || name == "Backspace"
        || name == "Esc"
}

/// The keys an editing capture ([`ClientApi::has_edit_capture`],
/// `oss.capture_keys{ edit = true }`, lua-client-api 0.17.0) gives the pack
/// on top of [`is_captured_key`]'s: `Enter` (the host delivers `Numpad
/// Enter` as `Enter`), `Delete` and the four arrows.
pub fn is_edit_key(name: &str) -> bool {
    matches!(name, "Enter" | "Delete" | "Up" | "Down" | "Left" | "Right")
}

#[cfg_attr(not(feature = "lua"), allow(dead_code))]
impl Inner {
    /// Whether an action, of this pack or another, holds `key`: `oss.bind_key`
    /// and `oss.bind_menu_key` refuse it.
    fn action_holds(&self, key: &str) -> bool {
        self.actions.holding(key).is_some()
            || self.state.actions_elsewhere.contains(key)
            || self
                .keys_board
                .as_ref()
                .is_some_and(|(b, pack)| b.action_elsewhere(pack, key))
    }

    /// Whether the client allows `key` for an action of this pack that no
    /// holder other than an action has: a key `oss.bind_key` would take,
    /// other packs' keys and the pack's own `bind_key` and menu keys aside.
    fn allowed_for_action(&self, key: &str) -> bool {
        is_key_name(key)
            && !FOCUS_KEYS.contains(&key)
            && !self.state.reserved_keys.contains(key)
            && !self.state.keys_taken.contains(key)
            && !self.bound_keys.contains(key)
            && !self.menu_keys.contains(key)
            && !self
                .keys_board
                .as_ref()
                .is_some_and(|(b, pack)| b.held_elsewhere(pack, key))
    }

    /// Puts what the pack holds on the keys board, if it is on one.
    fn publish_keys(&self) {
        let Some((board, pack)) = &self.keys_board else {
            return;
        };
        let held = crate::actions::Held {
            keys: self.bound_keys.union(&self.menu_keys).cloned().collect(),
            actions: self
                .actions
                .iter()
                .filter_map(|(id, a)| a.key.clone().map(|k| (k, id.clone())))
                .collect(),
        };
        board.set(pack, held);
    }

    /// Whether an action being declared may take `key`: one the client
    /// allows that no other action of the pack holds either.
    fn free_for_action(&self, key: &str) -> bool {
        self.allowed_for_action(key) && self.actions.holding(key).is_none()
    }

    /// Saves the declared action `id`'s key as the player's binding.
    fn save_binding(&mut self, id: &str) {
        let Inner { state, actions, .. } = self;
        let Some(a) = actions.get(id) else {
            return;
        };
        let (key, at) = (a.key.clone(), a.declared_at);
        state.bindings.save(id, key, at, |x| actions.declared(x));
    }

    /// Binds the declared action `id` to `key`, or unbinds it, as the
    /// player's binding.
    fn set_action_key(&mut self, id: &str, key: Option<String>) {
        if let Some(a) = self.actions.get_mut(id) {
            a.key = key;
            self.save_binding(id);
            self.publish_keys();
        }
    }
}

impl ClientState {
    /// The selection as a pack sees it: only a player the client shows.
    pub fn shown_selection(&self) -> Option<i64> {
        self.selected
            .filter(|pid| self.visible_players.iter().any(|p| p.pid == Some(*pid)))
    }
}

#[derive(Default)]
// Without the engine only the state and the store are used.
#[cfg_attr(not(feature = "lua"), allow(dead_code))]
struct Inner {
    state: ClientState,
    /// The slot board the pack's `oss.hud_*` calls and `ui.slot` use, and
    /// the pack's id on it ([`ClientApi::join_hud`]).
    slots: Option<(crate::hud_slots::Board, String)>,
    /// The pack's requests and panels while a reload runs the new version's
    /// main chunk, put back if it fails.
    slots_saved: Option<crate::hud_slots::Saved>,
    /// What the new version's main chunk asked for, set aside while the old
    /// version's unload hook runs.
    slots_new: Option<crate::hud_slots::Saved>,
    /// The requests the pack's manifest makes before its script runs
    /// ([`ClientApi::set_hud_requests`]).
    hud_requests: crate::hud_slots::Requests,
    bound_keys: BTreeSet<String>,
    /// The actions the pack has declared now (lua-client-api 0.19.0).
    actions: crate::actions::Actions,
    /// The board of every running pack's keys, and the pack's id on it
    /// ([`ClientApi::join_keys`]).
    keys_board: Option<(crate::actions::Board, String)>,
    sends: (u64, u32),
    sounds: (u64, u32),
    /// Music changes in the current second (API 2).
    music: (u64, u32),
    bursts: (u64, u32),
    draw: Option<(u64, u32)>,
    /// The keys drawn in this hook call (API 2).
    keys: BTreeSet<String>,
    /// The `ui.item_row` calls in this hook call.
    item_rows: usize,
    /// The screen of the draw hook running now.
    screen: Option<Screen>,
    generation: u64,
    /// The script has called `oss.commands()`.
    commands_read: bool,
    /// `oss.save` changed the store since the host last took it.
    saved: bool,
    /// The host is delivering the player's own key or click to
    /// `on_ui_event`: `oss.chat_input` and `oss.capture_keys` are allowed.
    input_call: bool,
    /// Keys bound with `oss.bind_menu_key`.
    menu_keys: BTreeSet<String>,
    /// The pack holds the key capture.
    capture: bool,
    /// The capture held is an editing one (only meaningful while `capture`).
    capture_edit: bool,
    /// An `oss.configure` request has no answer yet.
    configure_waiting: bool,
    /// The widgets of the `on_draw_hud` call running now (API 2).
    drawing: Option<Drawing>,
    /// The script read state the client may change without calling the
    /// pack (`oss.me()`, `oss.visible_players()`, the game-state lists,
    /// `oss.selected()`, `oss.arena_name()`, `ui.from_world`) since the last
    /// draw hook began: see [`ClientApi::read_live`].
    live_read: bool,
    /// The widgets the last `on_draw_hud` call drew: what the player can
    /// use.
    shown: Vec<Widget>,
    /// Where each window the last `on_draw_hud` call drew is, by `id`.
    places: BTreeMap<String, Place>,
    /// The HUD's size at the last `on_draw_hud` call.
    hud: (f64, f64),
    /// The `ui.ref` points and `ui.slot` rects the last `on_draw_hud`
    /// call read, and what each gave: one of them giving something else
    /// now means the HUD moved under the pack.
    looked: BTreeMap<Looked, LookedAt>,
    /// `on_draw_hud` calls left in which a window asked somewhere new keeps
    /// the player's drop: the one where the HUD moved under the pack (its
    /// size changed with a window resize, fullscreen or a UI-scale change,
    /// or a `ui.ref` point or a slot moved), and the one after it.
    hud_moved: u8,
    /// A drop changed `state.windows`.
    places_changed: bool,
    /// The text field that has focus, by `id`.
    focus: Option<String>,
    /// A fresh press of a bound key or menu key: the next `on_draw_hud`
    /// call may give a field focus with `focus = true`.
    grant: bool,
    /// The keys the host delivered down and not yet up.
    keys_down: BTreeSet<String>,
}

/// `on_draw_hud` calls, from the one where the HUD moved under the pack
/// (its size, a `ui.ref` point or a slot), in which a window the pack asks
/// somewhere new keeps the player's drop: a pack anchored to an edge, a
/// point or a slot asks anew in the call that sees it move, and one that
/// lays out from what it read in the last call asks in the call after.
#[cfg_attr(not(feature = "lua"), allow(dead_code))]
const HUD_MOVED_GRACE: u8 = 2;

/// A window's place: where the pack drew it, and where it is.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(feature = "lua"), allow(dead_code))]
struct Place {
    asked: (f64, f64),
    at: (f64, f64),
}

/// The widgets of one `on_draw_hud` call so far.
#[derive(Default)]
#[cfg_attr(not(feature = "lua"), allow(dead_code))]
struct Drawing {
    list: Vec<Widget>,
    windows: usize,
    ids: BTreeSet<String>,
    /// The area of the widgets so far, toward [`widgets::CLICK_SHARE`].
    area: f64,
    /// The area passed it: this widget and every later one take no clicks.
    past: bool,
    /// The call may give a field focus with `focus = true`.
    grant: bool,
    places: BTreeMap<String, Place>,
    /// The points and slots this call read ([`Inner::looked`]).
    looked: BTreeMap<Looked, LookedAt>,
}

/// Keys no pack may ever bind, with `oss.bind_key` or `oss.bind_menu_key`:
/// the ones that leave a text field, and the modifiers.
pub const FOCUS_KEYS: [&str; 6] = ["Esc", "Enter", "Tab", "Shift", "Ctrl", "Alt"];

/// Takes one of `limit` uses a second from `counter` (the second it counts,
/// and its uses so far) at host time `now_ms`: `false` when they are used up.
pub fn per_second(counter: &mut (u64, u32), now_ms: u64, limit: u32) -> bool {
    let second = now_ms / 1000;
    if counter.0 != second {
        *counter = (second, 0);
    }
    if counter.1 >= limit {
        return false;
    }
    counter.1 += 1;
    true
}

/// The client profile. Cloning shares the state, so a host can keep a handle
/// to update the game state each frame.
#[derive(Clone, Default)]
pub struct ClientApi(Rc<RefCell<Inner>>);

impl ClientApi {
    /// A profile with this initial state.
    pub fn new(state: ClientState) -> Self {
        Self(Rc::new(RefCell::new(Inner {
            state,
            ..Default::default()
        })))
    }

    /// Whether the last draw hook read state the client may change without
    /// calling the pack (`oss.me()`, `oss.visible_players()`, `oss.players()`,
    /// `oss.flags()`, `oss.balls()`, `oss.scores()`, `oss.selected()`,
    /// `oss.arena_name()` or `ui.from_world`): if so it runs again on every
    /// tick ("When draw hooks run").
    pub fn read_live(&self) -> bool {
        self.0.borrow().live_read
    }

    /// Puts the pack on `board` as `pack_id`, at `order` in the order packs
    /// start and with `rank`: its `oss.hud_take`, `oss.hud_release`,
    /// `oss.hud_panel` and `ui.slot` work on it from now on. A pack on no
    /// board takes no slot and reads only `nil` slots.
    pub fn join_hud(
        &self,
        board: &crate::hud_slots::Board,
        pack_id: &str,
        order: u16,
        rank: crate::hud_slots::Rank,
    ) {
        board.join(pack_id, order, rank);
        let mut i = self.0.borrow_mut();
        board.apply(pack_id, &i.hud_requests);
        i.slots = Some((board.clone(), pack_id.to_string()));
    }

    /// The requests the pack's manifest makes (its `[[hud_slot]]` and
    /// `[[hud_panel]]`): made on the board when the pack joins it
    /// ([`ClientApi::join_hud`]), and again when its script reloads, before
    /// the new version's main chunk, so its scripts find them there.
    pub fn set_hud_requests(&self, requests: crate::hud_slots::Requests) {
        self.0.borrow_mut().hud_requests = requests;
    }

    /// Replaces the game state the pack sees.
    pub fn set_state(&self, state: ClientState) {
        self.0.borrow_mut().state = state;
    }

    /// Changes the game state the pack sees.
    pub fn update(&self, f: impl FnOnce(&mut ClientState)) {
        f(&mut self.0.borrow_mut().state);
    }

    /// The pack index sends are stamped with.
    pub fn pack_idx(&self) -> u16 {
        self.0.borrow().state.pack_idx
    }

    /// Takes one of the pack's [`SOUNDS_PER_SECOND`] sound starts at host
    /// time `now_ms`, as `oss.sound` does: `false` when this second's are
    /// used up. The zone's cues for the pack (pack-cues) count with its own
    /// calls.
    pub fn take_sound_start(&self, now_ms: u64) -> bool {
        per_second(&mut self.0.borrow_mut().sounds, now_ms, SOUNDS_PER_SECOND)
    }

    /// Takes one of the pack's [`crate::sound::MUSIC_PER_SECOND`] music changes at
    /// host time `now_ms`, as `oss.music` does; see
    /// [`ClientApi::take_sound_start`].
    pub fn take_music_change(&self, now_ms: u64) -> bool {
        per_second(
            &mut self.0.borrow_mut().music,
            now_ms,
            crate::sound::MUSIC_PER_SECOND,
        )
    }

    /// Whether the pack has bound `key`.
    pub fn is_bound(&self, key: &str) -> bool {
        self.0.borrow().bound_keys.contains(key)
    }

    /// Whether the script has read the command list (`oss.commands()`), so
    /// the host should keep it current.
    pub fn commands_read(&self) -> bool {
        self.0.borrow().commands_read
    }

    /// Whether an `oss.configure` request is waiting for the zone's answer.
    pub fn configure_waiting(&self) -> bool {
        self.0.borrow().configure_waiting
    }

    /// The pack settings the pack sees.
    pub fn settings(&self) -> Option<PackSettings> {
        self.0.borrow().state.settings.clone()
    }

    /// How many bytes the pack's saved data counts toward the cap.
    pub fn store_size(&self) -> usize {
        self.0.borrow().state.store.size()
    }

    /// The pack's saved data as it is now.
    pub fn store(&self) -> Store {
        self.0.borrow().state.store.clone()
    }

    /// The pack's saved data, if `oss.save` changed it since the last call:
    /// the host writes it to disk.
    pub fn take_saved(&self) -> Option<Store> {
        let mut i = self.0.borrow_mut();
        std::mem::take(&mut i.saved).then(|| i.state.store.clone())
    }

    /// The keys the pack has bound.
    pub fn bound_keys(&self) -> Vec<String> {
        self.0.borrow().bound_keys.iter().cloned().collect()
    }

    /// The actions the pack has declared now (lua-client-api 0.19.0).
    pub fn actions(&self) -> crate::actions::Actions {
        self.0.borrow().actions.clone()
    }

    /// Puts the pack on the keys `board` as `pack_id` (lua-client-api
    /// 0.19.0): its actions then take no key another pack on it holds, and
    /// its `oss.bind_key` and `oss.bind_menu_key` no key another pack's
    /// action holds. The host takes it off with [`crate::actions::Board::leave`]
    /// when it stops.
    pub fn join_keys(&self, board: &crate::actions::Board, pack_id: &str) {
        let mut i = self.0.borrow_mut();
        i.keys_board = Some((board.clone(), pack_id.to_string()));
        i.publish_keys();
    }

    /// The player's saved action bindings, if they changed since the host
    /// last took them: the host keeps them on the player's machine.
    pub fn take_bindings(&self) -> Option<crate::actions::Bindings> {
        let mut i = self.0.borrow_mut();
        i.state
            .bindings
            .take_changed()
            .then(|| i.state.bindings.clone())
    }

    /// The keys the pack bound as menu keys (`oss.bind_menu_key`).
    pub fn menu_keys(&self) -> Vec<String> {
        self.0.borrow().menu_keys.iter().cloned().collect()
    }

    /// Whether the pack holds the key capture: letters, digits, `Backspace`
    /// and `Esc` go to it alone ([`is_captured_key`]).
    pub fn has_capture(&self) -> bool {
        self.0.borrow().capture
    }

    /// Whether the pack holds an editing capture: [`is_edit_key`]'s keys go
    /// to it alone too, and act as no game key.
    pub fn has_edit_capture(&self) -> bool {
        let i = self.0.borrow();
        i.capture && i.capture_edit
    }

    /// The text field of this pack that has focus, by `id`: the host sends
    /// it the chat line's keys ([`Script::widget`]).
    pub fn focused(&self) -> Option<String> {
        self.0.borrow().focus.clone()
    }

    /// Takes focus from the pack's field without telling the pack (its
    /// widgets were hidden, or another pack's field took focus).
    pub fn drop_focus(&self) {
        self.0.borrow_mut().focus = None;
    }

    /// The host saw `key` go up without delivering it (a host that
    /// delivers only presses): its next press is fresh.
    pub fn key_released(&self, key: &str) {
        self.0.borrow_mut().keys_down.remove(key);
    }

    /// Whether the pack's next `on_draw_hud` call may give a field focus
    /// with `focus = true`.
    pub fn focus_allowed(&self) -> bool {
        self.0.borrow().grant
    }

    /// Sets [`ClientApi::focus_allowed`]: the host takes it back after a key
    /// that must never allow it (a digit for a pack panel).
    pub fn set_focus_allowed(&self, allowed: bool) {
        self.0.borrow_mut().grant = allowed;
    }

    /// The widgets the last `on_draw_hud` call drew, as placed.
    pub fn widgets(&self) -> Vec<Widget> {
        self.0.borrow().shown.clone()
    }

    /// The window places, if a drop changed them since the last call: the
    /// host stores them for the pack.
    pub fn take_window_places(&self) -> Option<widgets::Places> {
        let mut i = self.0.borrow_mut();
        std::mem::take(&mut i.places_changed).then(|| i.state.windows.clone())
    }

    /// Ends the capture without telling the pack (the pack stopped). The
    /// host uses [`Script::release_keys`] instead when the pack should hear
    /// of it.
    pub fn drop_capture(&self) {
        self.0.borrow_mut().capture = false;
    }
}

#[cfg(feature = "lua")]
fn number(v: &LuaValue, what: &str) -> mlua::Result<f64> {
    match v {
        LuaValue::Integer(i) => Ok(*i as f64),
        LuaValue::Number(n) => Ok(*n),
        _ => Err(mlua::Error::runtime(format!("{what} must be a number"))),
    }
}

#[cfg(feature = "lua")]
fn opt_number(v: &LuaValue, what: &str) -> mlua::Result<Option<f64>> {
    if v.is_nil() {
        Ok(None)
    } else {
        number(v, what).map(Some)
    }
}

#[cfg(feature = "lua")]
/// A text argument (a string, or a number as text), cut to
/// [`MAX_DRAW_TEXT`] bytes: the host keeps it outside the script's memory.
fn text(v: &LuaValue, what: &str) -> mlua::Result<String> {
    let s = match v {
        LuaValue::String(s) => {
            let b = s.as_bytes();
            String::from_utf8_lossy(&b[..b.len().min(MAX_DRAW_TEXT + 4)]).into_owned()
        }
        LuaValue::Integer(i) => i.to_string(),
        LuaValue::Number(n) => n.to_string(),
        _ => return Err(mlua::Error::runtime(format!("{what} must be a string"))),
    };
    Ok(crate::truncate(s, MAX_DRAW_TEXT))
}

#[cfg(feature = "lua")]
/// A call's options: `opts` as given (a table or nil), or [`Gathered`].
trait Options {
    /// One option, or nil. Options the page does not define are never
    /// read, so they are ignored.
    fn get(&self, key: &str) -> mlua::Result<LuaValue>;
}

#[cfg(feature = "lua")]
impl Options for LuaValue {
    fn get(&self, key: &str) -> mlua::Result<LuaValue> {
        match self {
            LuaValue::Nil => Ok(LuaValue::Nil),
            LuaValue::Table(t) => t.raw_get::<LuaValue>(key),
            _ => Err(mlua::Error::runtime("opts must be a table")),
        }
    }
}

#[cfg(feature = "lua")]
/// The longest option name.
const MAX_OPTION_NAME: usize = 16;

#[cfg(feature = "lua")]
/// The most entries [`Gathered`] reads up front; a bigger table is read one
/// option at a time.
const MAX_GATHERED: usize = 16;

#[cfg(feature = "lua")]
/// A drawing call's options, read in one pass over the table. A call looks
/// up about 15 options, most of them absent; each lookup by name would make
/// a Lua string, so this keeps the few that are there and answers from
/// them. It gives the same values as reading the table, so the checks, and
/// their errors, are unchanged.
enum Gathered {
    /// The entries with a string key short enough to be an option.
    Few(Vec<(Box<[u8]>, LuaValue)>),
    /// A table too big to gather.
    Table(Table),
    /// `opts` as given, read one option at a time. API 1 reads at most two
    /// options a call, so gathering would cost more. A value that is not a
    /// table or nil is kept too: its first lookup fails, as it did before.
    Given(LuaValue),
}

#[cfg(feature = "lua")]
impl Gathered {
    /// Gathers `opts` for an API 2 call; keeps it as given for API 1.
    fn new(opts: LuaValue, api2: bool) -> mlua::Result<Gathered> {
        let t = match opts {
            LuaValue::Nil => return Ok(Gathered::Few(Vec::new())),
            LuaValue::Table(t) if api2 => t,
            other => return Ok(Gathered::Given(other)),
        };
        let mut few = Vec::new();
        for (n, pair) in t.pairs::<LuaValue, LuaValue>().enumerate() {
            if n == MAX_GATHERED {
                return Ok(Gathered::Table(t));
            }
            if let (LuaValue::String(k), v) = pair? {
                let k = k.as_bytes();
                if k.len() <= MAX_OPTION_NAME {
                    few.push((Box::from(&*k), v));
                }
            }
        }
        Ok(Gathered::Few(few))
    }
}

#[cfg(feature = "lua")]
impl Options for Gathered {
    fn get(&self, key: &str) -> mlua::Result<LuaValue> {
        match self {
            Gathered::Few(few) => Ok(few
                .iter()
                .find(|(k, _)| **k == *key.as_bytes())
                .map(|(_, v)| v.clone())
                .unwrap_or(LuaValue::Nil)),
            Gathered::Table(t) => t.raw_get::<LuaValue>(key),
            Gathered::Given(v) => v.get(key),
        }
    }
}

#[cfg(feature = "lua")]
/// One option from `opts`, or nil.
fn option(opts: &(impl Options + ?Sized), key: &str) -> mlua::Result<LuaValue> {
    opts.get(key)
}

#[cfg(feature = "lua")]
/// A string option.
fn opt_field(opts: &(impl Options + ?Sized), key: &str) -> mlua::Result<Option<String>> {
    match option(opts, key)? {
        LuaValue::Nil => Ok(None),
        v @ LuaValue::String(_) => text(&v, key).map(Some),
        _ => Err(mlua::Error::runtime(format!("opts.{key} must be a string"))),
    }
}

#[cfg(feature = "lua")]
/// A colour option: one of the colour names.
fn opt_color(opts: &(impl Options + ?Sized), api2: bool) -> mlua::Result<Option<Color>> {
    let Some(name) = opt_field(opts, "color")? else {
        return Ok(None);
    };
    if api2 {
        return match Paint::parse(&name) {
            Some(Paint::Name(c)) => Ok(Some(c)),
            Some(Paint::Hex(_)) => Ok(None),
            None => Err(mlua::Error::runtime(
                "opts.color must be a colour name or #rrggbb or #rrggbbaa",
            )),
        };
    }
    Color::NAMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, c)| Some(*c))
        .ok_or_else(|| mlua::Error::runtime("opts.color must be white, yellow, green, blue or red"))
}

#[cfg(feature = "lua")]
fn bad(what: &str, rule: &str) -> mlua::Error {
    mlua::Error::runtime(format!("{what} must be {rule}"))
}

#[cfg(feature = "lua")]
/// A finite number from `lo` to `hi`, or nil.
fn ranged(v: &LuaValue, what: &str, lo: f64, hi: f64) -> mlua::Result<Option<f64>> {
    if v.is_nil() {
        return Ok(None);
    }
    let n = number(v, what)?;
    if !n.is_finite() || n < lo || n > hi {
        return Err(bad(what, &format!("from {lo} to {hi}")));
    }
    Ok(Some(n))
}

#[cfg(feature = "lua")]
/// A list of exactly `n` numbers, each finite, or nil.
fn numbers(v: &LuaValue, what: &str, n: usize) -> mlua::Result<Option<Vec<f64>>> {
    let t = match v {
        LuaValue::Nil => return Ok(None),
        LuaValue::Table(t) => t,
        _ => return Err(bad(what, &format!("a list of {n} numbers"))),
    };
    if t.raw_len() != n {
        return Err(bad(what, &format!("a list of {n} numbers")));
    }
    let mut out = Vec::with_capacity(n);
    for i in 1..=n {
        let x = number(&t.raw_get::<LuaValue>(i)?, what)?;
        if !x.is_finite() {
            return Err(bad(what, "finite numbers"));
        }
        out.push(x);
    }
    Ok(Some(out))
}

#[cfg(feature = "lua")]
/// A hex colour, or nil.
fn hex(v: &LuaValue, what: &str) -> mlua::Result<Option<graphics::Rgba>> {
    match v {
        LuaValue::Nil => Ok(None),
        LuaValue::String(s) => graphics::parse_hex(&s.to_string_lossy())
            .map(Some)
            .ok_or_else(|| bad(what, "#rrggbb or #rrggbbaa")),
        _ => Err(bad(what, "#rrggbb or #rrggbbaa")),
    }
}

#[cfg(feature = "lua")]
fn opt_blend(v: &LuaValue, what: &str) -> mlua::Result<Option<Blend>> {
    match v {
        LuaValue::Nil => Ok(None),
        LuaValue::String(s) => match &*s.to_string_lossy() {
            "normal" => Ok(Some(Blend::Normal)),
            "add" => Ok(Some(Blend::Add)),
            _ => Err(bad(what, "normal or add")),
        },
        _ => Err(bad(what, "normal or add")),
    }
}

#[cfg(feature = "lua")]
/// The `from` table: some of `x`, `y`, `alpha`, `scale` and `rotate`.
fn opt_from(v: &LuaValue) -> mlua::Result<Option<Motion>> {
    let t = match v {
        LuaValue::Nil => return Ok(None),
        LuaValue::Table(t) => t,
        _ => return Err(bad("opts.from", "a table")),
    };
    let get = |k: &str| t.raw_get::<LuaValue>(k);
    Ok(Some(Motion {
        x: ranged(&get("x")?, "opts.from.x", -f64::MAX, f64::MAX)?,
        y: ranged(&get("y")?, "opts.from.y", -f64::MAX, f64::MAX)?,
        alpha: ranged(&get("alpha")?, "opts.from.alpha", 0.0, 1.0)?,
        scale: ranged(&get("scale")?, "opts.from.scale", 0.0, graphics::MAX_SCALE)?,
        rotate: ranged(&get("rotate")?, "opts.from.rotate", -f64::MAX, f64::MAX)?,
    }))
}

#[cfg(feature = "lua")]
fn opt_pulse(v: &LuaValue) -> mlua::Result<Option<Pulse>> {
    let t = match v {
        LuaValue::Nil => return Ok(None),
        LuaValue::Table(t) => t,
        _ => return Err(bad("opts.pulse", "a table")),
    };
    let get = |k: &str| t.raw_get::<LuaValue>(k);
    let rate = ranged(&get("rate")?, "opts.pulse.rate", 0.05, 20.0)?
        .ok_or_else(|| bad("opts.pulse", "a table with a rate"))?;
    let alpha = ranged(&get("alpha")?, "opts.pulse.alpha", 0.0, 1.0)?;
    let scale = ranged(&get("scale")?, "opts.pulse.scale", 0.0, graphics::MAX_SCALE)?;
    if alpha.is_none() && scale.is_none() {
        return Err(bad("opts.pulse", "a table with alpha or scale"));
    }
    Ok(Some(Pulse { rate, alpha, scale }))
}

#[cfg(feature = "lua")]
/// An API 2 pack's options for a call to `function`: only the ones it takes.
/// `images` are the pack's images, for `font`.
fn style(
    opts: &(impl Options + ?Sized),
    function: &str,
    images: &BTreeMap<String, (u32, u32)>,
) -> mlua::Result<Style> {
    let takes = Takes::of(function);
    let get = |k: &str| option(opts, k);
    let any = -f64::MAX;
    let mut s = Style {
        alpha: ranged(&get("alpha")?, "opts.alpha", 0.0, 1.0)?,
        blend: opt_blend(&get("blend")?, "opts.blend")?,
        key: match get("key")? {
            LuaValue::Nil => None,
            LuaValue::String(k) => {
                let b = k.as_bytes();
                if b.is_empty() || b.len() > graphics::MAX_KEY_BYTES {
                    return Err(bad("opts.key", "1 to 64 bytes"));
                }
                Some(String::from_utf8_lossy(&b).into_owned())
            }
            _ => return Err(bad("opts.key", "a string")),
        },
        ease: ranged(&get("ease")?, "opts.ease", 0.0, 2.0)?,
        from: opt_from(&get("from")?)?,
        spin: ranged(&get("spin")?, "opts.spin", -50.0, 50.0)?,
        pulse: opt_pulse(&get("pulse")?)?,
        ..Style::default()
    };
    if takes.color
        && let LuaValue::String(c) = get("color")?
        && let Some(Paint::Hex(rgba)) = Paint::parse(&c.to_string_lossy())
    {
        s.color = Some(rgba);
    }
    if takes.transform {
        s.rotate = ranged(&get("rotate")?, "opts.rotate", any, f64::MAX)?;
        s.scale = ranged(&get("scale")?, "opts.scale", 0.0, graphics::MAX_SCALE)?;
        s.pivot = numbers(&get("pivot")?, "opts.pivot", 2)?.map(|p| (p[0], p[1]));
    }
    if takes.image {
        s.tint = hex(&get("tint")?, "opts.tint")?;
        if let Some(r) = numbers(&get("src")?, "opts.src", 4)? {
            if r[0] < 0.0 || r[1] < 0.0 || r[2] <= 0.0 || r[3] <= 0.0 {
                return Err(bad(
                    "opts.src",
                    "{x, y, w, h} with x, y at least 0 and w, h above 0",
                ));
            }
            s.src = Some([r[0], r[1], r[2], r[3]]);
        }
    }
    if takes.font {
        let (font, advance) = font_options(opts, images)?;
        s.font = font;
        s.font_advance = advance;
    }
    if takes.width {
        s.width = ranged(&get("width")?, "opts.width", 1.0, 8.0)?;
    }
    Ok(s)
}

#[cfg(feature = "lua")]
/// `follow`: a pid, 0 to 65535, on the world and under layers only.
fn follow(opts: &(impl Options + ?Sized), layer: Layer) -> mlua::Result<Option<u16>> {
    let n = match option(opts, "follow")? {
        LuaValue::Nil => return Ok(None),
        LuaValue::Integer(n) => n as f64,
        LuaValue::Number(n) => n,
        _ => return Err(bad("opts.follow", "a pid")),
    };
    if layer == Layer::Hud {
        return Err(bad(
            "opts.follow",
            "on the world or under layer, not the HUD",
        ));
    }
    if n.fract() != 0.0 || !(0.0..=65535.0).contains(&n) {
        return Err(bad("opts.follow", "a pid, an integer from 0 to 65535"));
    }
    Ok(Some(n as u16))
}

#[cfg(feature = "lua")]
/// `font` (one of the pack's images) and `font_advance`.
fn font_options(
    opts: &(impl Options + ?Sized),
    images: &BTreeMap<String, (u32, u32)>,
) -> mlua::Result<(Option<String>, Option<f64>)> {
    let font = opt_field(opts, "font")?;
    if let Some(f) = &font
        && !images.contains_key(f)
    {
        return Err(mlua::Error::runtime(format!(
            "opts.font: {f} is not one of the pack's images"
        )));
    }
    let advance = ranged(
        &option(opts, "font_advance")?,
        "opts.font_advance",
        1.0,
        256.0,
    )?;
    Ok((font, advance))
}

#[cfg(feature = "lua")]
/// A `{min, max}` or `{start, end}` member of a burst: two numbers, or one
/// meaning both, each from `lo` to `hi`.
fn pair(v: &LuaValue, what: &str, lo: f64, hi: f64) -> mlua::Result<Option<(f64, f64)>> {
    let (a, b) = match v {
        LuaValue::Nil => return Ok(None),
        LuaValue::Table(_) => {
            let p = numbers(v, what, 2)?.unwrap_or_default();
            (p[0], p[1])
        }
        v => {
            let n = number(v, what)?;
            (n, n)
        }
    };
    for n in [a, b] {
        if !n.is_finite() || n < lo || n > hi {
            return Err(bad(what, &format!("from {lo} to {hi}")));
        }
    }
    Ok(Some((a, b)))
}

#[cfg(feature = "lua")]
/// `oss.burst`'s table, checked, with defaults filled in. `None` for an
/// `image` the pack does not have.
fn burst(spec: &LuaValue, images: &BTreeMap<String, (u32, u32)>) -> mlua::Result<Option<Burst>> {
    let LuaValue::Table(t) = spec else {
        return Err(bad("oss.burst", "given a table"));
    };
    let get = |k: &str| t.raw_get::<LuaValue>(k);
    let layer = match get("layer")? {
        LuaValue::Nil => Layer::Hud,
        LuaValue::String(l) if &*l.to_string_lossy() == "hud" => Layer::Hud,
        LuaValue::String(l) if &*l.to_string_lossy() == "world" => Layer::World,
        LuaValue::String(l) if &*l.to_string_lossy() == "under" => Layer::Under,
        _ => return Err(bad("oss.burst: layer", "hud, world or under")),
    };
    let any = f64::MAX;
    let x = ranged(&get("x")?, "oss.burst: x", -any, any)?
        .ok_or_else(|| bad("oss.burst: x", "a number"))?;
    let y = ranged(&get("y")?, "oss.burst: y", -any, any)?
        .ok_or_else(|| bad("oss.burst: y", "a number"))?;
    let mut b = Burst::at(layer, x, y);
    if let Some(n) = ranged(
        &get("count")?,
        "oss.burst: count",
        1.0,
        graphics::MAX_BURST as f64,
    )? {
        b.count = n.floor() as u32;
    }
    if let Some(p) = pair(&get("speed")?, "oss.burst: speed", 0.0, 2000.0)? {
        b.speed = p;
    }
    if let Some(p) = pair(&get("angle")?, "oss.burst: angle", -any, any)? {
        b.angle = p;
    }
    if let Some(p) = pair(&get("life")?, "oss.burst: life", 0.05, 5.0)? {
        b.life = p;
    }
    if let Some(p) = pair(&get("scale")?, "oss.burst: scale", 0.0, graphics::MAX_SCALE)? {
        b.scale = p;
    }
    if let Some(p) = pair(&get("alpha")?, "oss.burst: alpha", 0.0, 1.0)? {
        b.alpha = p;
    }
    match get("color")? {
        LuaValue::Nil => {}
        LuaValue::String(c) => {
            b.color = Paint::parse(&c.to_string_lossy())
                .ok_or_else(|| bad("oss.burst: color", "a colour name or a hex colour"))?;
        }
        _ => return Err(bad("oss.burst: color", "a colour name or a hex colour")),
    }
    if let Some(bl) = opt_blend(&get("blend")?, "oss.burst: blend")? {
        b.blend = bl;
    }
    if let Some(d) = ranged(&get("drag")?, "oss.burst: drag", 0.0, 20.0)? {
        b.drag = d;
    }
    if let Some(g) = ranged(&get("gravity")?, "oss.burst: gravity", -2000.0, 2000.0)? {
        b.gravity = g;
    }
    match get("image")? {
        LuaValue::Nil => {}
        LuaValue::String(i) => {
            let i = i.to_string_lossy();
            if !images.contains_key(&*i) {
                return Ok(None);
            }
            b.image = Some(i.to_string());
        }
        _ => return Err(bad("oss.burst: image", "a pack path")),
    }
    Ok(Some(b))
}

#[cfg(feature = "lua")]
fn opt_align(opts: &(impl Options + ?Sized)) -> mlua::Result<Option<Align>> {
    match opt_field(opts, "align")?.as_deref() {
        None => Ok(None),
        Some("left") => Ok(Some(Align::Left)),
        Some("center") => Ok(Some(Align::Center)),
        Some("right") => Ok(Some(Align::Right)),
        Some(_) => Err(mlua::Error::runtime(
            "opts.align must be left, center or right",
        )),
    }
}

#[cfg(feature = "lua")]
fn opt_bool(opts: &(impl Options + ?Sized), key: &str) -> mlua::Result<Option<bool>> {
    match option(opts, key)? {
        LuaValue::Nil => Ok(None),
        LuaValue::Boolean(b) => Ok(Some(b)),
        _ => Err(mlua::Error::runtime(format!(
            "opts.{key} must be true or false"
        ))),
    }
}

#[cfg(feature = "lua")]
/// A sound key: a string of 1 to 64 bytes.
fn sound_key(v: &LuaValue, what: &str) -> mlua::Result<String> {
    match v {
        LuaValue::String(s) if sound::valid_key(&s.as_bytes()) => Ok(s.to_string_lossy()),
        _ => Err(bad(what, "a string of 1 to 64 bytes")),
    }
}

#[cfg(feature = "lua")]
/// What `oss.sound` plays at: its volume, its place, and an API 2 pack's
/// pitch and key.
type SoundCall = (f64, Option<(f64, f64)>, sound::Options);

#[cfg(feature = "lua")]
/// The options table of `oss.sound(asset, opts)` (API 2): its volume, its
/// place and its pitch and key.
fn sound_options(opts: &LuaValue) -> mlua::Result<SoundCall> {
    let volume = ranged(&option(opts, "volume")?, "opts.volume", 0.0, 1.0)?.unwrap_or(1.0);
    let place = |k: &str| -> mlua::Result<Option<f64>> {
        match option(opts, k)? {
            LuaValue::Nil => Ok(None),
            v => finite(&v, &format!("opts.{k}")).map(Some),
        }
    };
    let pos = match (place("x")?, place("y")?) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err(mlua::Error::runtime("opts.x and opts.y go together")),
    };
    let pitch = ranged(
        &option(opts, "pitch")?,
        "opts.pitch",
        sound::PITCH.0,
        sound::PITCH.1,
    )?
    .unwrap_or(1.0);
    let key = match option(opts, "key")? {
        LuaValue::Nil => None,
        v => Some(sound_key(&v, "opts.key")?),
    };
    Ok((volume, pos, sound::Options { pitch, key }))
}

#[cfg(feature = "lua")]
/// `oss.music(asset, opts)`: the change it asks for. A stop reads only
/// `fade`.
fn music_options(asset: Option<String>, opts: &LuaValue) -> mlua::Result<sound::Music> {
    let fade = |k: &str| -> mlua::Result<f64> {
        Ok(ranged(
            &option(opts, k)?,
            &format!("opts.{k}"),
            0.0,
            sound::MAX_FADE,
        )?
        .unwrap_or(0.0))
    };
    if asset.is_none() {
        if !matches!(opts, LuaValue::Nil | LuaValue::Table(_)) {
            return Err(mlua::Error::runtime("opts must be a table"));
        }
        return Ok(sound::Music {
            asset,
            volume: 1.0,
            looped: true,
            fade: fade("fade")?,
            crossfade: 0.0,
        });
    }
    Ok(sound::Music {
        asset,
        volume: ranged(&option(opts, "volume")?, "opts.volume", 0.0, 1.0)?.unwrap_or(1.0),
        looped: opt_bool(opts, "loop")?.unwrap_or(true),
        fade: fade("fade")?,
        crossfade: fade("crossfade")?,
    })
}

#[cfg(feature = "lua")]
fn arg(args: &MultiValue, i: usize) -> LuaValue {
    args.get(i).cloned().unwrap_or(LuaValue::Nil)
}

#[cfg(feature = "lua")]
/// A player in a game event: who, never where.
fn event_player(lua: &Lua, p: &Player) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set("pid", p.pid)?;
    t.raw_set("name", p.name.as_deref())?;
    t.raw_set("ship", p.ship)?;
    t.raw_set("freq", p.freq)?;
    Ok(t)
}

#[cfg(feature = "lua")]
/// A player as `oss.visible_players()` gives them: who and where, never
/// their velocity, energy or bounty.
fn player_table(lua: &Lua, p: &Player) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set("pid", p.pid)?;
    t.raw_set("name", p.name.as_deref())?;
    t.raw_set("ship", p.ship)?;
    t.raw_set("freq", p.freq)?;
    t.raw_set("x", p.x)?;
    t.raw_set("y", p.y)?;
    Ok(t)
}

#[cfg(feature = "lua")]
/// API 2's `oss.visible_players()` entry: API 1's, with `on_screen`, and
/// `rotation` and `label` only for a ship drawn on screen. A radar dot shows
/// no ship type, so it has no `ship`.
fn visible_table(lua: &Lua, p: &Player) -> mlua::Result<Table> {
    let t = player_table(lua, p)?;
    let on_screen = p.on_screen.unwrap_or(false);
    t.raw_set("on_screen", on_screen)?;
    if !on_screen {
        t.raw_set("ship", LuaValue::Nil)?;
    }
    if on_screen {
        t.raw_set("rotation", p.rotation)?;
        if let Some([x, y, w, h]) = p.label {
            let l = lua.create_table()?;
            l.raw_set("x", x)?;
            l.raw_set("y", y)?;
            l.raw_set("w", w)?;
            l.raw_set("h", h)?;
            t.raw_set("label", l)?;
        }
    }
    Ok(t)
}

#[cfg(feature = "lua")]
/// A list of at most [`MAX_STATE_LIST`] tables, one per item.
fn state_list<T>(
    lua: &Lua,
    items: &[T],
    row: impl Fn(&Table, &T) -> mlua::Result<()>,
) -> mlua::Result<Table> {
    let n = items.len().min(MAX_STATE_LIST);
    let t = lua.create_table_with_capacity(n, 0)?;
    for (i, item) in items.iter().take(n).enumerate() {
        let e = lua.create_table()?;
        row(&e, item)?;
        t.raw_set(i + 1, e)?;
    }
    Ok(t)
}

#[cfg(feature = "lua")]
/// The player's own state, as `oss.me()` gives it.
fn me_table(lua: &Lua, p: &Player) -> mlua::Result<Table> {
    let t = player_table(lua, p)?;
    t.raw_set("vx", p.vx)?;
    t.raw_set("vy", p.vy)?;
    t.raw_set("rotation", p.rotation)?;
    t.raw_set("energy", p.energy)?;
    t.raw_set("bounty", p.bounty)?;
    t.raw_set("alive", p.alive)?;
    Ok(t)
}

#[cfg(feature = "lua")]
impl Api for ClientApi {
    fn install(&self, lua: &Lua, env: &Table, host: &Host) -> mlua::Result<()> {
        let oss = lua.create_table()?;

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "send",
            lua.create_function(move |_, payload: LuaValue| {
                let LuaValue::String(payload) = payload else {
                    return Err(mlua::Error::runtime(
                        "oss.send: the payload must be a string",
                    ));
                };
                let payload = payload.as_bytes().to_vec();
                if payload.len() > MAX_SEND {
                    return Err(limit(format!("oss.send: payload over {MAX_SEND} bytes")));
                }
                let mut i = inner.borrow_mut();
                let second = h.now_ms() / 1000;
                if i.sends.0 != second {
                    i.sends = (second, 0);
                }
                if i.sends.1 >= SENDS_PER_SECOND {
                    return Ok(false);
                }
                i.sends.1 += 1;
                let pack_idx = i.state.pack_idx;
                // The control index is never a pack's channel: a personal
                // pack runs there, and nothing it sends reaches the zone
                // (pack-format "Personal packs").
                if pack_idx == CONTROL_PACK_IDX {
                    return Ok(false);
                }
                drop(i);
                h.effect(Effect::Send { pack_idx, payload });
                Ok(true)
            })?,
        )?;

        if self.0.borrow().state.game_state() {
            // "Game state (API 2)": copies of what the client shows.
            let inner = self.0.clone();
            oss.raw_set(
                "players",
                lua.create_function(move |lua, ()| {
                    inner.borrow_mut().live_read = true;
                    let list = inner.borrow().state.players.clone();
                    state_list(lua, &list, |e, p| {
                        e.raw_set("pid", p.pid)?;
                        e.raw_set("name", p.name.as_str())?;
                        e.raw_set("freq", p.freq)?;
                        e.raw_set("kills", p.kills)?;
                        e.raw_set("deaths", p.deaths)?;
                        e.raw_set("points", p.points)
                    })
                })?,
            )?;
            let inner = self.0.clone();
            oss.raw_set(
                "flags",
                lua.create_function(move |lua, ()| {
                    inner.borrow_mut().live_read = true;
                    let list = inner.borrow().state.flags.clone();
                    state_list(lua, &list, |e, f| {
                        e.raw_set("id", f.id)?;
                        e.raw_set("x", f.x)?;
                        e.raw_set("y", f.y)?;
                        e.raw_set("freq", f.freq)
                    })
                })?,
            )?;
            let inner = self.0.clone();
            oss.raw_set(
                "balls",
                lua.create_function(move |lua, ()| {
                    inner.borrow_mut().live_read = true;
                    let list = inner.borrow().state.balls.clone();
                    state_list(lua, &list, |e, b| {
                        e.raw_set("id", b.id)?;
                        e.raw_set("x", b.x)?;
                        e.raw_set("y", b.y)?;
                        e.raw_set("carrier", b.carrier)
                    })
                })?,
            )?;
            let inner = self.0.clone();
            oss.raw_set(
                "scores",
                lua.create_function(move |lua, ()| {
                    inner.borrow_mut().live_read = true;
                    let scores = inner.borrow().state.scores.clone();
                    let teams = lua.create_table()?;
                    for (freq, score) in scores.teams.iter().take(MAX_STATE_LIST) {
                        teams.raw_set(*freq, *score)?;
                    }
                    let t = lua.create_table()?;
                    t.raw_set("teams", teams)?;
                    t.raw_set("timer", scores.timer)?;
                    Ok(t)
                })?,
            )?;
            // "The game clock" (0.24.0): what the host holds from its game
            // HUD packs' HUD_STATE and HUD_TIMER, at host time.
            let (inner, h) = (self.0.clone(), host.clone());
            oss.raw_set(
                "game_clock",
                lua.create_function(move |lua, ()| {
                    inner.borrow_mut().live_read = true;
                    let Some(c) = inner.borrow().state.game_clock.clock(h.now_ms()) else {
                        return Ok(LuaValue::Nil);
                    };
                    let t = lua.create_table()?;
                    t.raw_set("seconds", c.seconds)?;
                    t.raw_set("up", c.up)?;
                    t.raw_set("running", c.running)?;
                    Ok(LuaValue::Table(t))
                })?,
            )?;
            let (inner, h) = (self.0.clone(), host.clone());
            oss.raw_set(
                "arena_timers",
                lua.create_function(move |lua, ()| {
                    inner.borrow_mut().live_read = true;
                    let timers = inner.borrow().state.game_clock.timers(h.now_ms());
                    state_list(lua, &timers, |e, t| {
                        e.raw_set("id", t.id.as_str())?;
                        e.raw_set("label", t.label.as_str())?;
                        e.raw_set("seconds", t.seconds)?;
                        e.raw_set("total", t.total)?;
                        e.raw_set("running", t.running)?;
                        e.raw_set("freq", t.freq)
                    })
                })?,
            )?;
        }

        if self.0.borrow().state.graphics() {
            let (inner, h) = (self.0.clone(), host.clone());
            oss.raw_set(
                "burst",
                lua.create_function(move |_, spec: LuaValue| {
                    let mut i = inner.borrow_mut();
                    let Some(b) = burst(&spec, &i.state.images)? else {
                        return Ok(false);
                    };
                    // A HUD style draws on the HUD only: no world or under
                    // burst, which would draw over the arena.
                    if i.state.hud_style && b.layer != Layer::Hud {
                        return Ok(false);
                    }
                    let second = h.now_ms() / 1000;
                    if i.bursts.0 != second {
                        i.bursts = (second, 0);
                    }
                    if i.bursts.1 >= graphics::BURSTS_PER_SECOND {
                        return Ok(false);
                    }
                    i.bursts.1 += 1;
                    drop(i);
                    h.effect(Effect::Burst(Box::new(b)));
                    Ok(true)
                })?,
            )?;
        }

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "sound",
            lua.create_function(move |_, args: MultiValue| {
                let asset = match arg(&args, 0) {
                    LuaValue::String(s) => s.to_string_lossy(),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "oss.sound: the asset must be a string",
                        ));
                    }
                };
                let api2 = inner.borrow().state.graphics();
                let (volume, pos, opts) = match arg(&args, 1) {
                    // API 2: oss.sound(asset, opts)
                    o @ LuaValue::Table(_) if api2 => {
                        let (volume, pos, opts) = sound_options(&o)?;
                        (volume, pos, Some(Box::new(opts)))
                    }
                    v => {
                        let volume = opt_number(&v, "oss.sound: volume")?.unwrap_or(1.0);
                        let volume = if volume.is_nan() {
                            0.0
                        } else {
                            volume.clamp(0.0, 1.0)
                        };
                        let x = opt_number(&arg(&args, 2), "oss.sound: x")?;
                        let y = opt_number(&arg(&args, 3), "oss.sound: y")?;
                        let pos = match (x, y) {
                            (Some(x), Some(y)) => Some((x, y)),
                            _ => None,
                        };
                        (volume, pos, api2.then(Box::default))
                    }
                };
                let mut i = inner.borrow_mut();
                if !i.state.sounds.contains(&asset) {
                    return Ok(false);
                }
                if !per_second(&mut i.sounds, h.now_ms(), SOUNDS_PER_SECOND) {
                    return Ok(false);
                }
                drop(i);
                h.effect(Effect::Sound {
                    asset,
                    volume,
                    pos,
                    opts,
                });
                Ok(true)
            })?,
        )?;

        if self.0.borrow().state.graphics() {
            let h = host.clone();
            oss.raw_set(
                "stop_sound",
                lua.create_function(move |_, key: LuaValue| {
                    let key = sound_key(&key, "oss.stop_sound: key")?;
                    h.effect(Effect::StopSound(key));
                    Ok(())
                })?,
            )?;

            let (inner, h) = (self.0.clone(), host.clone());
            oss.raw_set(
                "music",
                lua.create_function(move |_, args: MultiValue| {
                    let asset = match arg(&args, 0) {
                        LuaValue::Nil => None,
                        LuaValue::String(s) => Some(s.to_string_lossy()),
                        _ => {
                            return Err(mlua::Error::runtime(
                                "oss.music: the asset must be a string or nil",
                            ));
                        }
                    };
                    let music = music_options(asset, &arg(&args, 1))?;
                    let mut i = inner.borrow_mut();
                    if let Some(a) = &music.asset
                        && !i.state.sounds.contains(a)
                    {
                        return Ok(false);
                    }
                    if !per_second(&mut i.music, h.now_ms(), sound::MUSIC_PER_SECOND) {
                        return Ok(false);
                    }
                    drop(i);
                    h.effect(Effect::Music(Box::new(music)));
                    Ok(true)
                })?,
            )?;
        }

        let inner = self.0.clone();
        oss.raw_set(
            "me",
            lua.create_function(move |lua, ()| {
                inner.borrow_mut().live_read = true;
                let (me, api2) = {
                    let i = inner.borrow();
                    (i.state.me.clone(), i.state.game_state())
                };
                me.map(|p| {
                    let t = me_table(lua, &p)?;
                    if api2 {
                        t.raw_set("flags", p.flags)?;
                    }
                    Ok(t)
                })
                .transpose()
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "is_wall",
            lua.create_function(move |_, (x, y): (LuaValue, LuaValue)| {
                let coord = |v: &LuaValue| match v {
                    LuaValue::Integer(n) => Ok(*n as f64),
                    LuaValue::Number(n) => Ok(*n),
                    _ => Err(mlua::Error::runtime("oss.is_wall: x and y must be numbers")),
                };
                let (x, y) = (coord(&x)?, coord(&y)?);
                Ok(inner.borrow().state.walls.as_ref().map(|w| w.at(x, y)))
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "visible_players",
            lua.create_function(move |lua, ()| {
                inner.borrow_mut().live_read = true;
                let (players, api2) = {
                    let i = inner.borrow();
                    (i.state.visible_players.clone(), i.state.game_state())
                };
                let n = if api2 {
                    players.len().min(MAX_STATE_LIST)
                } else {
                    players.len()
                };
                let t = lua.create_table_with_capacity(n, 0)?;
                for (k, p) in players.iter().take(n).enumerate() {
                    let e = if api2 {
                        visible_table(lua, p)?
                    } else {
                        player_table(lua, p)?
                    };
                    t.raw_set(k + 1, e)?;
                }
                Ok(t)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "commands",
            lua.create_function(move |lua, ()| {
                let commands = {
                    let mut i = inner.borrow_mut();
                    i.commands_read = true;
                    i.state.commands.clone()
                };
                let t = lua.create_table_with_capacity(commands.len(), 0)?;
                for (n, c) in commands.iter().enumerate() {
                    let e = lua.create_table()?;
                    e.raw_set("name", c.name.as_str())?;
                    e.raw_set("args", c.args.as_str())?;
                    e.raw_set("summary", c.summary.as_str())?;
                    e.raw_set("category", c.category.as_str())?;
                    e.raw_set("help", c.help.as_str())?;
                    let targets = lua.create_table_with_capacity(c.targets.len(), 0)?;
                    for (i, w) in c.targets.iter().enumerate() {
                        targets.raw_set(i + 1, w.as_str())?;
                    }
                    e.raw_set("targets", targets)?;
                    t.raw_set(n + 1, e)?;
                }
                Ok(t)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "save",
            lua.create_function(move |_, (key, value): (LuaValue, LuaValue)| {
                let key = match &key {
                    LuaValue::String(k) if Store::valid_key(&k.as_bytes()) => k.as_bytes().to_vec(),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "oss.save: the key must be a string of 1 to 64 bytes",
                        ));
                    }
                };
                let value = match value {
                    LuaValue::Nil => None,
                    LuaValue::String(s) => Some(Saved::Text(s.as_bytes().to_vec())),
                    LuaValue::Integer(n) => Some(Saved::Number(n as f64)),
                    LuaValue::Number(n) => Some(Saved::Number(n)),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "oss.save: the value must be a string, a number or nil",
                        ));
                    }
                };
                let mut i = inner.borrow_mut();
                let had = i.state.store.get(&key).cloned();
                let ok = i.state.store.set(&key, value);
                if ok && i.state.store.get(&key) != had.as_ref() {
                    i.saved = true;
                }
                Ok(ok)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "load",
            lua.create_function(move |lua, key: LuaValue| {
                let LuaValue::String(key) = key else {
                    return Err(mlua::Error::runtime("oss.load: the key must be a string"));
                };
                Ok(match inner.borrow().state.store.get(&key.as_bytes()) {
                    None => LuaValue::Nil,
                    Some(Saved::Text(t)) => LuaValue::String(lua.create_string(t)?),
                    Some(Saved::Number(n)) => LuaValue::Number(*n),
                })
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "selected",
            lua.create_function(move |_, ()| {
                inner.borrow_mut().live_read = true;
                Ok(inner.borrow().state.shown_selection())
            })?,
        )?;

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "chat_input",
            lua.create_function(move |_, text: LuaValue| {
                let LuaValue::String(text) = text else {
                    return Err(mlua::Error::runtime(
                        "oss.chat_input: the text must be a string",
                    ));
                };
                if !inner.borrow().input_call {
                    return Err(mlua::Error::runtime(
                        "oss.chat_input: only while the pack handles the player's own key or click",
                    ));
                }
                let bytes = text.as_bytes();
                if bytes.len() > MAX_CHAT_INPUT {
                    return Err(limit(format!(
                        "oss.chat_input: text over {MAX_CHAT_INPUT} bytes"
                    )));
                }
                if bytes.iter().any(|&b| b < 0x20 || b == 0x7f) {
                    return Err(mlua::Error::runtime(
                        "oss.chat_input: the text has a control character",
                    ));
                }
                h.effect(Effect::ChatInput(
                    String::from_utf8_lossy(&bytes).into_owned(),
                ));
                // The chat line takes the keys back, from a capture or a
                // text field.
                let mut i = inner.borrow_mut();
                i.focus = None;
                i.state.chat_open = true;
                if std::mem::take(&mut i.capture) {
                    h.effect(Effect::ReleaseKeys);
                }
                Ok(true)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "settings",
            lua.create_function(move |lua, ()| {
                let Some(held) = inner.borrow().state.settings.clone() else {
                    return Ok(None);
                };
                let t = lua.create_table_with_capacity(0, held.entries.len())?;
                for (k, v) in &held.entries {
                    t.raw_set(k.as_str(), lua.create_string(v)?)?;
                }
                Ok(Some(t))
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "look",
            lua.create_function(move |lua, ()| {
                let look = {
                    let i = inner.borrow();
                    i.state.look.get(i.state.settings.as_ref())
                };
                let t = lua.create_table_with_capacity(0, look.values.len())?;
                for (k, v) in &look.values {
                    t.raw_set(k.as_str(), v.to_lua(lua)?)?;
                }
                Ok(t)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "variant_path",
            lua.create_function(move |_, (set, file): (LuaValue, LuaValue)| {
                let (LuaValue::String(set), LuaValue::String(file)) = (set, file) else {
                    return Err(mlua::Error::runtime(
                        "oss.variant_path: set and file must be strings",
                    ));
                };
                let (set, file) = (set.to_string_lossy(), file.to_string_lossy());
                if file.is_empty() {
                    return Err(mlua::Error::runtime(
                        "oss.variant_path: file must not be empty",
                    ));
                }
                let i = inner.borrow();
                let look = i.state.look.get(i.state.settings.as_ref());
                let Some(s) = look.sets.iter().find(|s| s.set == set) else {
                    return Err(mlua::Error::runtime(format!(
                        "oss.variant_path: the pack has no variant set \"{set}\""
                    )));
                };
                // A `file` that is not a pack path never names a file of
                // the pack, whichever folder it is joined to.
                Ok([&s.chosen, &s.default]
                    .into_iter()
                    .map(|dir| format!("{dir}/{file}"))
                    .find(|p| i.state.pack_paths.contains(p)))
            })?,
        )?;

        if self.0.borrow().state.graphics() {
            install_hud_slots(lua, &oss, &self.0)?;
        }

        let inner = self.0.clone();
        oss.raw_set(
            "can_configure",
            lua.create_function(move |_, ()| {
                Ok(inner
                    .borrow()
                    .state
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.can_configure))
            })?,
        )?;

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "configure",
            lua.create_function(move |lua, changes: LuaValue| {
                let LuaValue::Table(t) = changes else {
                    return Err(mlua::Error::runtime(
                        "oss.configure: changes must be a table",
                    ));
                };
                let mut list = BTreeMap::new();
                for pair in t.pairs::<LuaValue, LuaValue>() {
                    let (k, v) = pair?;
                    let LuaValue::String(k) = k else {
                        return Err(mlua::Error::runtime(
                            "oss.configure: a key must be a string",
                        ));
                    };
                    let v = match v {
                        LuaValue::String(v) if v.as_bytes().is_empty() => None,
                        LuaValue::String(v) => Some(v.as_bytes().to_vec()),
                        LuaValue::Boolean(false) => None,
                        _ => {
                            return Err(mlua::Error::runtime(
                                "oss.configure: a value must be a string or false",
                            ));
                        }
                    };
                    list.insert(k.as_bytes().to_vec(), v);
                }
                let mut i = inner.borrow_mut();
                if let Some(reason) =
                    configure_refusal(i.state.settings.as_ref(), i.configure_waiting, &list)
                {
                    return Ok(MultiValue::from_vec(vec![
                        LuaValue::Boolean(false),
                        LuaValue::String(lua.create_string(reason)?),
                    ]));
                }
                let base = i.state.settings.as_ref().map_or(0, |s| s.revision);
                i.configure_waiting = true;
                drop(i);
                // Every key passed the key rule, so it is ASCII.
                let changes = list
                    .into_iter()
                    .map(|(k, v)| (String::from_utf8_lossy(&k).into_owned(), v))
                    .collect();
                h.effect(Effect::Configure { base, changes });
                Ok(MultiValue::from_vec(vec![LuaValue::Boolean(true)]))
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "arena_name",
            lua.create_function(move |_, ()| {
                inner.borrow_mut().live_read = true;
                Ok(inner.borrow().state.arena_name.clone())
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "bind_key",
            lua.create_function(move |_, key: LuaValue| {
                let LuaValue::String(key) = key else {
                    return Err(mlua::Error::runtime(
                        "oss.bind_key: the key must be a string",
                    ));
                };
                let key = key.to_string_lossy();
                let mut i = inner.borrow_mut();
                if !is_key_name(&key)
                    || i.state.reserved_keys.contains(&key)
                    || FOCUS_KEYS.contains(&&*key)
                    || i.action_holds(&key)
                {
                    return Ok(false);
                }
                i.bound_keys.insert(key);
                i.publish_keys();
                Ok(true)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "bind_menu_key",
            lua.create_function(move |_, key: LuaValue| {
                let LuaValue::String(key) = key else {
                    return Err(mlua::Error::runtime(
                        "oss.bind_menu_key: the key must be a string",
                    ));
                };
                let key = key.to_string_lossy();
                let mut i = inner.borrow_mut();
                let ok = if FOCUS_KEYS.contains(&&*key) || i.action_holds(&key) {
                    false
                } else if is_letter_key(&key) {
                    // One letter per pack, never one another pack holds, and
                    // none where the player (or a required pack) says no.
                    !i.state.no_letter_menu_key
                        && !i.state.menu_keys_taken.contains(&key)
                        && !i.menu_keys.iter().any(|k| is_letter_key(k) && *k != key)
                } else {
                    is_key_name(&key) && !i.state.reserved_keys.contains(&key)
                };
                if ok {
                    i.menu_keys.insert(key);
                    i.publish_keys();
                }
                Ok(ok)
            })?,
        )?;

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "action",
            lua.create_function(move |_, (id, opts): (LuaValue, LuaValue)| {
                use crate::actions::{MAX_ACTIONS, valid_id, valid_text};
                let LuaValue::String(id) = id else {
                    return Err(mlua::Error::runtime("oss.action: the id must be a string"));
                };
                let LuaValue::Table(opts) = opts else {
                    return Err(mlua::Error::runtime("oss.action: opts must be a table"));
                };
                let field = |name: &str| -> mlua::Result<Option<Vec<u8>>> {
                    match opts.get::<LuaValue>(name)? {
                        LuaValue::Nil => Ok(None),
                        LuaValue::String(s) => Ok(Some(s.as_bytes().to_vec())),
                        _ => Err(mlua::Error::runtime(format!(
                            "oss.action: opts.{name} must be a string"
                        ))),
                    }
                };
                let (label, group, key) = (field("label")?, field("group")?, field("key")?);
                let id = id.as_bytes().to_vec();
                // Out of range: false, and nothing declared.
                let key = match key {
                    None => None,
                    Some(k) => match String::from_utf8(k) {
                        Ok(k) if is_key_name(&k) => Some(k),
                        _ => return Ok(false),
                    },
                };
                let Some(label) = label.filter(|l| valid_text(l, 40)) else {
                    return Ok(false);
                };
                if !valid_id(&id) || group.as_ref().is_some_and(|g| !valid_text(g, 24)) {
                    return Ok(false);
                }
                let text = |b: Vec<u8>| String::from_utf8(b).unwrap_or_default();
                let (id, label, group) = (text(id), text(label), group.map(text));
                let mut i = inner.borrow_mut();
                if !i.actions.declared(&id) && i.actions.len() >= MAX_ACTIONS {
                    return Ok(false);
                }
                let at = i.state.bindings.declare(&id);
                let bound = if let Some(a) = i.actions.get_mut(&id) {
                    // An update keeps the binding, bound or not.
                    a.label.clone_from(&label);
                    a.group.clone_from(&group);
                    a.suggested.clone_from(&key);
                    a.key.clone()
                } else {
                    // The player's saved binding, else the suggestion, else
                    // none; never a key another holder has.
                    let saved = i.state.bindings.get(&id).map(|k| k.map(String::from));
                    let bound = match &saved {
                        Some(k) => k.clone().filter(|k| i.free_for_action(k)),
                        None => key.clone().filter(|k| i.free_for_action(k)),
                    };
                    i.actions.insert(
                        id.clone(),
                        crate::actions::Action {
                            label: label.clone(),
                            group: group.clone(),
                            suggested: key,
                            key: bound.clone(),
                            declared_at: at,
                        },
                    );
                    if saved.is_none() && bound.is_some() {
                        i.save_binding(&id);
                    }
                    i.publish_keys();
                    bound
                };
                h.effect(Effect::Action {
                    id,
                    label,
                    group,
                    key: bound,
                });
                Ok(true)
            })?,
        )?;

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "remove_action",
            lua.create_function(move |_, id: LuaValue| {
                let LuaValue::String(id) = id else {
                    return Err(mlua::Error::runtime(
                        "oss.remove_action: the id must be a string",
                    ));
                };
                let id = id.to_string_lossy();
                let mut i = inner.borrow_mut();
                if !i.actions.remove(&id) {
                    return Ok(false);
                }
                i.publish_keys();
                h.effect(Effect::RemoveAction(id));
                Ok(true)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "action_key",
            lua.create_function(move |_, id: LuaValue| {
                let LuaValue::String(id) = id else {
                    return Err(mlua::Error::runtime(
                        "oss.action_key: the id must be a string",
                    ));
                };
                let i = inner.borrow();
                Ok(i.actions
                    .get(&id.to_string_lossy())
                    .and_then(|a| a.key.clone()))
            })?,
        )?;

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "capture_keys",
            lua.create_function(move |_, opts: Option<mlua::Table>| {
                // 0.17.0: `{ edit = true }` asks for an editing capture.
                let edit = match opts.map(|t| t.get::<mlua::Value>("edit")).transpose()? {
                    None | Some(mlua::Value::Nil) => false,
                    Some(mlua::Value::Boolean(b)) => b,
                    Some(_) => {
                        return Err(mlua::Error::runtime(
                            "oss.capture_keys: opts.edit must be a boolean",
                        ));
                    }
                };
                let mut i = inner.borrow_mut();
                if !i.input_call {
                    return Err(mlua::Error::runtime(
                        "oss.capture_keys: only while the pack handles the player's own key or click",
                    ));
                }
                // A text field, or another pack's capture, has the keys; or
                // the player is writing a message, whose letters these are.
                // A pack already holding the capture keeps it: calling again
                // returns true.
                if i.focus.is_some()
                    || i.state.focus_elsewhere
                    || i.state.capture_elsewhere
                    || (i.state.chat_open && !i.capture)
                {
                    return Ok(false);
                }
                // Taken, widened or narrowed: each says which kind it is now.
                if !i.capture || i.capture_edit != edit {
                    i.capture = true;
                    i.capture_edit = edit;
                    h.effect(Effect::CaptureKeys { edit });
                }
                Ok(true)
            })?,
        )?;

        let (inner, h) = (self.0.clone(), host.clone());
        oss.raw_set(
            "release_keys",
            lua.create_function(move |_, ()| {
                let held = std::mem::take(&mut inner.borrow_mut().capture);
                if held {
                    h.effect(Effect::ReleaseKeys);
                }
                Ok(held)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "read",
            lua.create_function(move |lua, path: LuaValue| {
                let LuaValue::String(path) = path else {
                    return Err(mlua::Error::runtime("oss.read: the path must be a string"));
                };
                let path = path.to_string_lossy();
                if !readable_asset(&path) {
                    return Ok(LuaValue::Nil);
                }
                match inner.borrow().state.files.get(&path) {
                    Some(b) => Ok(LuaValue::String(lua.create_string(b)?)),
                    None => Ok(LuaValue::Nil),
                }
            })?,
        )?;

        if self.0.borrow().state.hud_style {
            for name in HUD_STYLE_NIL {
                oss.raw_set(name, LuaValue::Nil)?;
            }
        }
        env.raw_set("oss", oss)?;
        Ok(())
    }

    fn load_hook(&self) -> Option<&'static str> {
        Some("on_load")
    }

    fn unload_hook(&self) -> Option<&'static str> {
        Some("on_unload")
    }

    // A reload keeps each version's HUD slot requests to itself. The old
    // version's go before the new main chunk runs, so that what it asks for
    // at the top level stays; if it fails, they come back and what it asked
    // for before failing goes. If it runs, its requests are set aside and
    // the old ones are back while the old unload hook runs; then the new
    // ones replace whatever that hook left.
    fn reloading(&self) {
        let mut i = self.0.borrow_mut();
        let saved = i.slots.as_ref().map(|(board, pack)| {
            let saved = board.forget(pack);
            // The new version starts as the pack does: with its manifest's
            // requests made.
            board.apply(pack, &i.hud_requests);
            saved
        });
        i.slots_saved = saved;
    }

    fn reload_failed(&self) {
        let mut i = self.0.borrow_mut();
        let saved = i.slots_saved.take();
        if let (Some((board, pack)), Some(saved)) = (&i.slots, saved) {
            board.restore(pack, saved);
        }
    }

    fn reload_started(&self) {
        let mut i = self.0.borrow_mut();
        let Some((board, pack)) = i.slots.clone() else {
            return;
        };
        i.slots_new = Some(board.forget(&pack));
        if let Some(old) = i.slots_saved.take() {
            board.restore(&pack, old);
        }
    }

    fn reloaded(&self) {
        let mut i = self.0.borrow_mut();
        i.slots_saved = None;
        if let (Some((board, pack)), Some(new)) = (i.slots.clone(), i.slots_new.take()) {
            board.forget(&pack);
            board.restore(&pack, new);
        }
        i.bound_keys.clear();
        i.actions.clear();
        i.publish_keys();
        i.focus = None;
        i.shown.clear();
        i.grant = false;
        // A reload is no move of the HUD: the new version's first call
        // compares nothing, and no grace carries over from the old one.
        i.looked.clear();
        i.hud_moved = 0;
    }

    /// A pack that starts or reloads inside an arena is told it entered.
    fn after_load(&self) -> Option<(&'static str, Vec<Value>)> {
        let arena = self.0.borrow().state.arena_name.clone()?;
        Some(("on_arena_enter", vec![Value::str(&arena)]))
    }
}

#[cfg(feature = "lua")]
/// Builds a drawing context valid until [`end_draw`] runs for its generation.
///
/// Each run gets a fresh table, so a context saved from one run stays
/// invalid in every later one. Its functions are small Lua closures that
/// pass the run's generation on to Rust functions made once per script and
/// layer ([`context_maker`]): making a Rust function costs far more, and a
/// hook may run 100 times a second. The maker is kept in the Lua registry,
/// and the closures are made by a chunk with an environment of its own, so
/// the pack's globals play no part and the pack never holds the shared
/// functions' list.
fn draw_context(
    lua: &Lua,
    inner: &Rc<RefCell<Inner>>,
    host: Host,
    layer: Layer,
    screen: Screen,
) -> mlua::Result<Table> {
    let (generation, api2) = {
        let mut i = inner.borrow_mut();
        i.generation += 1;
        i.draw = Some((i.generation, 0));
        i.screen = Some(screen);
        i.keys.clear();
        i.item_rows = 0;
        (i.generation, i.state.graphics())
    };
    let key = match layer {
        Layer::Hud => "oss.draw_context.hud",
        Layer::World => "oss.draw_context.world",
        Layer::Under => "oss.draw_context.under",
    };
    let make = match lua.named_registry_value::<Option<Function>>(key)? {
        Some(make) => make,
        None => {
            let make = context_maker(lua, inner, host, layer, api2)?;
            lua.set_named_registry_value(key, &make)?;
            make
        }
    };
    make.call((generation, screen.width, screen.height, screen.scale))
}

#[cfg(feature = "lua")]
/// The generation a context function was called for: its first argument,
/// put there by the context's own closure. 0 is never a run's.
fn generation_of(args: &mut MultiValue) -> u64 {
    match args.pop_front() {
        Some(LuaValue::Integer(g)) if g > 0 => g as u64,
        _ => 0,
    }
}

#[cfg(feature = "lua")]
/// The screen of the hook running now (set by [`draw_context`]).
fn screen_now(inner: &Rc<RefCell<Inner>>) -> Screen {
    inner.borrow().screen.unwrap_or(Screen::new(0.0, 0.0, 1.0))
}

#[cfg(feature = "lua")]
/// Makes a layer's context functions, once per script: a Lua function that
/// takes a run's generation and screen size and returns that run's `ui`
/// table.
fn context_maker(
    lua: &Lua,
    inner: &Rc<RefCell<Inner>>,
    host: Host,
    layer: Layer,
    api2: bool,
) -> mlua::Result<Function> {
    let ctx = lua.create_table()?;
    type Build = fn(&MultiValue, &Gathered, bool) -> mlua::Result<DrawOp>;
    // Each function, how it builds its draw, and which argument holds its
    // options.
    let ops: [(&str, Build, usize); 6] = [
        (
            "panel",
            |a, o, _| {
                Ok(DrawOp::Panel {
                    x: number(&arg(a, 0), "ui.panel: x")?,
                    y: number(&arg(a, 1), "ui.panel: y")?,
                    w: number(&arg(a, 2), "ui.panel: w")?,
                    h: number(&arg(a, 3), "ui.panel: h")?,
                    title: opt_field(o, "title")?,
                })
            },
            4,
        ),
        (
            "text",
            |a, o, api2| {
                Ok(DrawOp::Text {
                    x: number(&arg(a, 0), "ui.text: x")?,
                    y: number(&arg(a, 1), "ui.text: y")?,
                    text: text(&arg(a, 2), "ui.text: text")?,
                    color: opt_color(o, api2)?,
                    align: opt_align(o)?,
                })
            },
            3,
        ),
        (
            "button",
            |a, o, _| {
                Ok(DrawOp::Button {
                    x: number(&arg(a, 0), "ui.button: x")?,
                    y: number(&arg(a, 1), "ui.button: y")?,
                    w: number(&arg(a, 2), "ui.button: w")?,
                    h: number(&arg(a, 3), "ui.button: h")?,
                    label: text(&arg(a, 4), "ui.button: label")?,
                    id: opt_field(o, "id")?,
                })
            },
            5,
        ),
        (
            "image",
            |a, _o, _| {
                Ok(DrawOp::Image {
                    asset: text(&arg(a, 0), "ui.image: asset")?,
                    x: number(&arg(a, 1), "ui.image: x")?,
                    y: number(&arg(a, 2), "ui.image: y")?,
                    w: opt_number(&arg(a, 3), "ui.image: w")?,
                    h: opt_number(&arg(a, 4), "ui.image: h")?,
                })
            },
            5,
        ),
        (
            "rect",
            |a, o, api2| {
                Ok(DrawOp::Rect {
                    x: number(&arg(a, 0), "ui.rect: x")?,
                    y: number(&arg(a, 1), "ui.rect: y")?,
                    w: number(&arg(a, 2), "ui.rect: w")?,
                    h: number(&arg(a, 3), "ui.rect: h")?,
                    color: opt_color(o, api2)?,
                    fill: opt_bool(o, "fill")?,
                })
            },
            4,
        ),
        (
            "line",
            |a, o, api2| {
                Ok(DrawOp::Line {
                    x1: number(&arg(a, 0), "ui.line: x1")?,
                    y1: number(&arg(a, 1), "ui.line: y1")?,
                    x2: number(&arg(a, 2), "ui.line: x2")?,
                    y2: number(&arg(a, 3), "ui.line: y2")?,
                    color: opt_color(o, api2)?,
                })
            },
            4,
        ),
    ];
    for (name, build, opts_at) in ops {
        let (inner, host) = (inner.clone(), host.clone());
        ctx.raw_set(
            name,
            lua.create_function(move |_, mut args: MultiValue| {
                count_draw(&inner, generation_of(&mut args))?;
                let opts = Gathered::new(arg(&args, opts_at), api2)?;
                let op = build(&args, &opts, api2)?;
                let style = if api2 {
                    let mut i = inner.borrow_mut();
                    let mut st = style(&opts, name, &i.state.images)?;
                    st.follow = follow(&opts, layer)?;
                    if let Some(k) = &st.key {
                        if i.keys.contains(k) {
                            return Err(mlua::Error::runtime(format!(
                                "the key {k} is drawn twice in one hook"
                            )));
                        }
                        if i.keys.len() >= graphics::MAX_KEYS {
                            return Err(limit(format!(
                                "more than {} keyed shapes in one hook",
                                graphics::MAX_KEYS
                            )));
                        }
                        i.keys.insert(k.clone());
                    }
                    Some(Box::new(st))
                } else {
                    None
                };
                host.effect(Effect::Draw { layer, op, style });
                Ok(())
            })?,
        )?;
    }
    // API 2's widgets, on the HUD only, and never in a HUD style.
    if api2 && layer == Layer::Hud && !inner.borrow().state.hud_style {
        for name in ["window", "toggle", "slider", "input", "list"] {
            let (inner, host) = (inner.clone(), host.clone());
            ctx.raw_set(
                name,
                lua.create_function(move |_, mut args: MultiValue| {
                    count_draw(&inner, generation_of(&mut args))?;
                    let screen = screen_now(&inner);
                    let (widget, style, ret) =
                        build_widget(name, &args, &mut inner.borrow_mut(), &host, &screen)?;
                    let mut i = inner.borrow_mut();
                    let d = i.drawing.as_mut().ok_or_else(|| {
                        mlua::Error::runtime("a drawing context is valid only during its hook")
                    })?;
                    d.list.push(widget.clone());
                    drop(i);
                    host.effect(Effect::Draw {
                        layer,
                        op: DrawOp::Widget(Box::new(widget)),
                        style: Some(Box::new(style)),
                    });
                    Ok(ret)
                })?,
            )?;
        }
    }
    // Measures: they draw nothing and are not counted, but are valid only
    // during the hook too.
    // Checks the context is its hook's, and gives that hook's screen.
    let live = {
        let inner = inner.clone();
        move |generation: u64| -> mlua::Result<Screen> {
            match inner.borrow().draw {
                Some((g, _)) if g == generation => Ok(screen_now(&inner)),
                _ => Err(mlua::Error::runtime(
                    "a drawing context is valid only during its hook",
                )),
            }
        }
    };
    // World pixels per HUD unit, on the world context.
    let per_unit = move |screen: &Screen| match layer {
        Layer::Hud => 1.0,
        Layer::World | Layer::Under if screen.zoom > 0.0 => 1.0 / screen.zoom,
        Layer::World | Layer::Under => 1.0,
    };
    let check = live.clone();
    ctx.raw_set("text_width", {
        let inner = inner.clone();
        lua.create_function(move |_, (g, s, opts): (u64, LuaValue, LuaValue)| {
            let screen = check(g)?;
            let per_unit = per_unit(&screen);
            let LuaValue::String(s) = s else {
                return Err(mlua::Error::runtime("ui.text_width: text must be a string"));
            };
            let chars = String::from_utf8_lossy(&s.as_bytes()).chars().count() as f64;
            if !api2 {
                return Ok(chars * screen.glyph_width * per_unit);
            }
            // API 2: a grid font's advance, and the scale.
            let i = inner.borrow();
            let (font, advance) = font_options(&opts, &i.state.images)?;
            let scale = ranged(
                &option(&opts, "scale")?,
                "opts.scale",
                0.0,
                graphics::MAX_SCALE,
            )?
            .unwrap_or(1.0);
            let advance = match (advance, font) {
                (Some(a), _) => a,
                (None, Some(f)) => graphics::font_cell(i.state.images[&f]).0 as f64,
                (None, None) => screen.glyph_width,
            };
            Ok(chars * advance * scale * per_unit)
        })?
    })?;
    if api2 {
        let inner = inner.clone();
        let check = live.clone();
        ctx.raw_set(
            "image_size",
            lua.create_function(move |_, (g, asset): (u64, LuaValue)| {
                check(g)?;
                let LuaValue::String(a) = asset else {
                    return Err(mlua::Error::runtime(
                        "ui.image_size: the asset must be a string",
                    ));
                };
                Ok(
                    match inner.borrow().state.images.get(&*a.to_string_lossy()) {
                        Some(&(w, h)) => MultiValue::from_vec(vec![
                            LuaValue::Integer(w as mlua::Integer),
                            LuaValue::Integer(h as mlua::Integer),
                        ]),
                        None => MultiValue::from_vec(vec![LuaValue::Nil]),
                    },
                )
            })?,
        )?;
    }
    if api2 && layer == Layer::Hud {
        let (inner, check) = (inner.clone(), live.clone());
        ctx.raw_set(
            "slot",
            lua.create_function(move |lua, (g, name): (u64, LuaValue)| {
                check(g)?;
                let LuaValue::String(name) = name else {
                    return Err(mlua::Error::runtime("ui.slot: the name must be a string"));
                };
                let name = name.to_string_lossy();
                let view = match &inner.borrow().slots {
                    Some((board, pack)) => board.slot(pack, &name),
                    None => None,
                };
                // Only a name that can resolve is kept: a classic slot, or
                // one the board gives this pack (its own panels, which
                // `MAX_PANELS` bounds at any one time). Any other string is
                // not. A pack adding and releasing panels within one call
                // could still name more, so the record stops at
                // `MAX_LOOKED`: past it, a read is not compared.
                let known = view.is_some() || crate::hud_slots::Slot::from_name(&name).is_some();
                let mut i = inner.borrow_mut();
                let room = |d: &Drawing, what: &Looked| {
                    d.looked.len() < MAX_LOOKED || d.looked.contains_key(what)
                };
                let what = Looked::Slot(name.to_string());
                if let Some(d) = i.drawing.as_mut().filter(|d| known && room(d, &what)) {
                    let r = view.as_ref().map(|v| v.rect);
                    let at = r.map(|r| [r.x, r.y, r.w, r.h].map(f64::from));
                    d.looked.insert(what, at);
                }
                drop(i);
                let Some(v) = view else {
                    return Ok(LuaValue::Nil);
                };
                let t = lua.create_table()?;
                t.raw_set("x", v.rect.x)?;
                t.raw_set("y", v.rect.y)?;
                t.raw_set("w", v.rect.w)?;
                t.raw_set("h", v.rect.h)?;
                t.raw_set("shown", v.shown)?;
                t.raw_set("by", v.by.name())?;
                if let Some(boxed) = v.boxed {
                    t.raw_set("frame", if boxed { "box" } else { "none" })?;
                }
                Ok(LuaValue::Table(t))
            })?,
        )?;
    }
    if api2 && layer == Layer::Hud {
        let (inner, host) = (inner.clone(), host.clone());
        ctx.raw_set(
            "item_row",
            lua.create_function(move |_, mut args: MultiValue| {
                count_draw(&inner, generation_of(&mut args))?;
                let row = item_row(&args, &inner.borrow().state.images)?;
                let n = {
                    let mut i = inner.borrow_mut();
                    i.item_rows += 1;
                    i.item_rows - 1
                };
                let at = ITEM_COLUMN
                    .get()
                    .and_then(|(column, before)| column.place(before + n));
                host.effect(Effect::ItemRow(Box::new(crate::item_rows::Row {
                    returned: at,
                    ..row
                })));
                Ok(match at {
                    Some(r) => MultiValue::from_vec(vec![
                        lua_number(r.x),
                        lua_number(r.y),
                        lua_number(r.w),
                        lua_number(r.h),
                    ]),
                    None => MultiValue::from_vec(vec![LuaValue::Nil]),
                })
            })?,
        )?;
    }
    if layer == Layer::Hud {
        let (inner, check) = (inner.clone(), live.clone());
        ctx.raw_set(
            "ref",
            lua.create_function(move |_, (g, name): (u64, LuaValue)| {
                // Not a live read: the client runs the hook again when the
                // published points change ([`hud_refs_changes`]).
                let screen = check(g)?;
                let index = hud_ref_index(&name)?;
                let point = hud_ref_point(screen, index);
                if let Some(d) = inner.borrow_mut().drawing.as_mut() {
                    d.looked
                        .insert(Looked::Ref(index), ref_looked(index, point));
                }
                Ok(hud_ref(index, point))
            })?,
        )?;
    }
    let from_world_read = inner.clone();
    ctx.raw_set(
        "from_world",
        lua.create_function(move |_, (g, x, y): (u64, LuaValue, LuaValue)| {
            let screen = live(g)?;
            from_world_read.borrow_mut().live_read = true;
            let x = number(&x, "ui.from_world: x")?;
            let y = number(&y, "ui.from_world: y")?;
            Ok(match layer {
                Layer::World | Layer::Under => (x, y),
                Layer::Hud => (
                    (x - screen.camera_x) * screen.zoom + screen.width / 2.0,
                    (y - screen.camera_y) * screen.zoom + screen.height / 2.0,
                ),
            })
        })?,
    )?;
    // Each run's table: the size, and a closure per function that passes
    // the run's generation on. The names and functions go in as lists, and
    // the chunk runs in an empty environment of its own: it looks nothing
    // up in the pack's globals (a pack may replace `next` or `pairs`), and
    // the pack never gets these lists.
    let (names, fns) = (lua.create_table()?, lua.create_table()?);
    for pair in ctx.pairs::<LuaValue, Function>() {
        let (name, f) = pair?;
        names.raw_push(name)?;
        fns.raw_push(f)?;
    }
    lua.load(
        "local names, fns = ...\n\
         local n = #names\n\
         return function(generation, width, height, scale)\n\
           local ui = { width = width, height = height, scale = scale }\n\
           for i = 1, n do\n\
             local f = fns[i]\n\
             ui[names[i]] = function(...) return f(generation, ...) end\n\
           end\n\
           return ui\n\
         end",
    )
    .set_name("=drawing context")
    .set_environment(lua.create_table()?)
    .call((names, fns))
}

#[cfg(feature = "lua")]
/// `ui.item_row(icon, opts?)`'s arguments, checked whether or not a row
/// would be drawn: the row asked for, not yet placed.
fn item_row(
    args: &MultiValue,
    images: &BTreeMap<String, (u32, u32)>,
) -> mlua::Result<crate::item_rows::Row> {
    let LuaValue::String(icon) = arg(args, 0) else {
        return Err(mlua::Error::runtime(
            "ui.item_row: the icon must be a string",
        ));
    };
    let icon = icon.to_string_lossy().to_string();
    if !images.contains_key(&icon) {
        return Err(mlua::Error::runtime(format!(
            "ui.item_row: {icon} is not one of the pack's images"
        )));
    }
    let t = match arg(args, 1) {
        LuaValue::Nil => None,
        LuaValue::Table(t) => Some(t),
        _ => return Err(mlua::Error::runtime("ui.item_row: opts must be a table")),
    };
    let (mut count, mut cooldown, mut id) = (None, None, None);
    if let Some(t) = t {
        count = opt_whole(
            &t,
            "count",
            "ui.item_row: opts.count",
            0,
            crate::item_rows::MAX_COUNT as i32,
        )?
        .map(|n| n as u32);
        cooldown = match t.raw_get::<LuaValue>("cooldown")? {
            LuaValue::Nil => None,
            v @ (LuaValue::Integer(_) | LuaValue::Number(_)) => {
                let n = number(&v, "ui.item_row: opts.cooldown")?;
                if !(n.is_finite() && n > 0.0) {
                    return Err(bad("ui.item_row: opts.cooldown", "a number greater than 0"));
                }
                Some(n)
            }
            _ => return Err(bad("ui.item_row: opts.cooldown", "a number greater than 0")),
        };
        id = match t.raw_get::<LuaValue>("id")? {
            LuaValue::Nil => None,
            LuaValue::String(s) if (1..=64).contains(&s.as_bytes().len()) => {
                Some(s.to_string_lossy().to_string())
            }
            _ => return Err(bad("ui.item_row: opts.id", "a string of 1 to 64 bytes")),
        };
    }
    Ok(crate::item_rows::Row {
        icon,
        count,
        cooldown,
        id,
        returned: None,
    })
}

#[cfg(feature = "lua")]
/// Counts one drawing call of the hook `generation` toward [`MAX_DRAWS`].
fn count_draw(inner: &Rc<RefCell<Inner>>, generation: u64) -> mlua::Result<()> {
    let mut i = inner.borrow_mut();
    match &mut i.draw {
        Some((g, count)) if *g == generation => {
            if *count >= MAX_DRAWS {
                return Err(limit(format!(
                    "more than {MAX_DRAWS} drawing calls in one hook"
                )));
            }
            *count += 1;
            Ok(())
        }
        _ => Err(mlua::Error::runtime(
            "a drawing context is valid only during its hook",
        )),
    }
}

#[cfg(feature = "lua")]
/// A Lua number, as an integer when it is one.
fn lua_number(v: f64) -> LuaValue {
    if v.fract() == 0.0 && v.abs() < 9.0e15 {
        LuaValue::Integer(v as mlua::Integer)
    } else {
        LuaValue::Number(v)
    }
}

#[cfg(feature = "lua")]
fn finite(v: &LuaValue, what: &str) -> mlua::Result<f64> {
    let n = number(v, what)?;
    if !n.is_finite() {
        return Err(bad(what, "a finite number"));
    }
    Ok(n)
}

#[cfg(feature = "lua")]
/// A widget's text: a string (or a number, as text) of at most `max`
/// characters, or a limit error.
fn capped(v: &LuaValue, what: &str, max: usize, numbers: bool) -> mlua::Result<String> {
    let s = match v {
        LuaValue::String(s) => {
            let b = s.as_bytes();
            // Each character is at most 4 bytes, and each bad byte one.
            if b.len() > max * 4 {
                return Err(limit(format!("{what} over {max} characters")));
            }
            String::from_utf8_lossy(&b).into_owned()
        }
        LuaValue::Integer(i) if numbers => i.to_string(),
        LuaValue::Number(n) if numbers => n.to_string(),
        _ => return Err(bad(what, "a string")),
    };
    if s.chars().count() > max {
        return Err(limit(format!("{what} over {max} characters")));
    }
    Ok(s)
}

#[cfg(feature = "lua")]
fn opt_capped(opts: &LuaValue, key: &str, max: usize) -> mlua::Result<Option<String>> {
    match option(opts, key)? {
        LuaValue::Nil => Ok(None),
        v => capped(&v, &format!("opts.{key}"), max, false).map(Some),
    }
}

#[cfg(feature = "lua")]
fn paint(v: &LuaValue, what: &str) -> mlua::Result<Option<Paint>> {
    match v {
        LuaValue::Nil => Ok(None),
        LuaValue::String(c) => Paint::parse(&c.to_string_lossy())
            .map(Some)
            .ok_or_else(|| bad(what, "a colour name or #rrggbb or #rrggbbaa")),
        _ => Err(bad(what, "a colour name or #rrggbb or #rrggbbaa")),
    }
}

#[cfg(feature = "lua")]
/// One widget call: checks it, places it, and works out what it returns.
/// Every widget takes `color` (its accent), `alpha`, `font` and
/// `font_advance`; nothing else is read.
fn build_widget(
    name: &'static str,
    a: &MultiValue,
    i: &mut Inner,
    host: &Host,
    screen: &Screen,
) -> mlua::Result<(Widget, Style, MultiValue)> {
    let f = |k: &str| format!("ui.{name}: {k}");
    let id = match arg(a, 0) {
        LuaValue::String(s)
            if !s.as_bytes().is_empty() && s.as_bytes().len() <= widgets::MAX_ID =>
        {
            String::from_utf8_lossy(&s.as_bytes()).into_owned()
        }
        _ => {
            return Err(bad(
                &f("id"),
                &format!("a string of 1 to {} bytes", widgets::MAX_ID),
            ));
        }
    };
    {
        let d = i.drawing.as_mut().ok_or_else(|| {
            mlua::Error::runtime("a drawing context is valid only during its hook")
        })?;
        if d.ids.contains(&id) {
            return Err(mlua::Error::runtime(format!(
                "ui.{name}: the id {id} is used twice in one hook"
            )));
        }
        if d.ids.len() >= widgets::MAX_WIDGETS {
            return Err(limit(format!(
                "more than {} widgets in one hook",
                widgets::MAX_WIDGETS
            )));
        }
        if name == "window" {
            if d.windows >= widgets::MAX_WINDOWS {
                return Err(limit(format!(
                    "more than {} windows in one hook",
                    widgets::MAX_WINDOWS
                )));
            }
            d.windows += 1;
        }
        d.ids.insert(id.clone());
    }
    let x = finite(&arg(a, 1), &f("x"))?;
    let y = finite(&arg(a, 2), &f("y"))?;
    let opts = arg(
        a,
        match name {
            "list" => 6,
            _ => 5,
        },
    );
    let accent = paint(&option(&opts, "color")?, "opts.color")?;
    let (font, font_advance) = font_options(&opts, &i.state.images)?;
    let style = Style {
        alpha: ranged(&option(&opts, "alpha")?, "opts.alpha", 0.0, 1.0)?,
        font,
        font_advance,
        ..Style::default()
    };
    let flag = |k: &str| opt_bool(&opts, k).map(|b| b.unwrap_or(false));
    let pair = |w: f64, h: f64| MultiValue::from_vec(vec![lua_number(w), lua_number(h)]);
    let hud = (screen.width, screen.height);
    let mut want_focus = false;
    let (mut kind, ret) = match name {
        "window" => {
            let w = finite(&arg(a, 3), &f("w"))?;
            let h = finite(&arg(a, 4), &f("h"))?;
            let title = opt_capped(&opts, "title", widgets::MAX_LABEL)?;
            let collapsed = flag("collapsed")?;
            // The player's place for it: kept while the pack draws the same
            // x, y, or asks somewhere new only because the HUD just moved
            // under it (its size, or a `ui.ref` point or slot the pack read);
            // the one the client remembers when it first draws the
            // window. It is drawn held on screen, and kept as it was, so the
            // window goes back to it when the screen grows again. A window
            // the player never moved is drawn where the pack asks, as it was.
            let dropped = i.state.windows.get(&id).is_some();
            let kept = match i.places.get(&id) {
                Some(p) if p.asked == (x, y) => dropped.then_some(p.at),
                Some(p) if i.hud_moved > 0 && dropped => Some(p.at),
                Some(_) => {
                    if i.state.windows.forget(&id) {
                        i.places_changed = true;
                    }
                    None
                }
                None => i.state.windows.get(&id),
            };
            let (keep, at) = match kept {
                Some(p) => (p, widgets::hold_place(p, w, hud)),
                None => ((x, y), (x, y)),
            };
            if let Some(d) = i.drawing.as_mut() {
                d.places.insert(
                    id.clone(),
                    Place {
                        asked: (x, y),
                        at: keep,
                    },
                );
            }
            let ret = match widgets::content_box(at.0, at.1, w, h, collapsed) {
                Some(b) => MultiValue::from_vec(b.iter().map(|v| lua_number(*v)).collect()),
                None => MultiValue::from_vec(vec![LuaValue::Nil]),
            };
            (
                Kind::Window {
                    x: at.0,
                    y: at.1,
                    w,
                    h,
                    title,
                    draggable: flag("draggable")?,
                    closable: flag("closable")?,
                    collapsible: flag("collapsible")?,
                    collapsed,
                },
                ret,
            )
        }
        "toggle" => {
            let label = capped(&arg(a, 3), &f("label"), widgets::MAX_LABEL, true)?;
            let on = match arg(a, 4) {
                LuaValue::Boolean(b) => b,
                _ => return Err(bad(&f("on"), "true or false")),
            };
            let advance = match (style.font_advance, &style.font) {
                (Some(v), _) => v,
                (None, Some(font)) => graphics::font_cell(i.state.images[font]).0 as f64,
                (None, None) => screen.glyph_width,
            };
            let w = widgets::SWITCH + label.chars().count() as f64 * advance;
            (Kind::Toggle { x, y, w, label, on }, pair(w, widgets::ROW))
        }
        "slider" => {
            let w = finite(&arg(a, 3), &f("w"))?;
            let value = finite(&arg(a, 4), &f("value"))?;
            let num = |k: &str, d: f64| match option(&opts, k)? {
                LuaValue::Nil => Ok(d),
                v => finite(&v, &format!("opts.{k}")),
            };
            let (min, max, step) = (num("min", 0.0)?, num("max", 1.0)?, num("step", 0.0)?);
            if max <= min {
                return Err(bad("opts.max", "above opts.min"));
            }
            if step < 0.0 {
                return Err(bad("opts.step", "0 or more"));
            }
            (
                Kind::Slider {
                    x,
                    y,
                    w,
                    value: widgets::hold(value, min, max, step),
                    min,
                    max,
                    step,
                },
                pair(w, widgets::ROW),
            )
        }
        "input" => {
            let w = finite(&arg(a, 3), &f("w"))?;
            let text = capped(&arg(a, 4), &f("text"), widgets::MAX_TEXT, true)?;
            let max = match option(&opts, "max")? {
                LuaValue::Nil => widgets::MAX_TEXT,
                v => {
                    let n = number(&v, "opts.max")?;
                    if n.fract() != 0.0 || !(1.0..=widgets::MAX_TEXT as f64).contains(&n) {
                        return Err(bad(
                            "opts.max",
                            &format!("a whole number from 1 to {}", widgets::MAX_TEXT),
                        ));
                    }
                    n as usize
                }
            };
            want_focus = opt_bool(&opts, "focus")?.unwrap_or(false);
            (
                Kind::Input {
                    x,
                    y,
                    w,
                    text: text.chars().take(max).collect(),
                    max,
                    placeholder: opt_capped(&opts, "placeholder", widgets::MAX_TEXT)?,
                    focused: false,
                },
                pair(w, widgets::FIELD),
            )
        }
        _ => {
            let w = finite(&arg(a, 3), &f("w"))?;
            let h = finite(&arg(a, 4), &f("h"))?;
            let LuaValue::Table(items) = arg(a, 5) else {
                return Err(bad(&f("items"), "a list"));
            };
            let n = items.raw_len();
            if n > widgets::MAX_ROWS {
                return Err(limit(format!(
                    "ui.list: more than {} rows",
                    widgets::MAX_ROWS
                )));
            }
            let mut rows = Vec::with_capacity(n);
            for k in 1..=n {
                let row = match items.raw_get::<LuaValue>(k)? {
                    v @ LuaValue::String(_) => widgets::Row {
                        text: capped(&v, "ui.list: a row", widgets::MAX_TEXT, false)?,
                        color: Paint::Name(Color::White),
                        icon: None,
                    },
                    LuaValue::Table(t) => {
                        let text = match t.raw_get::<LuaValue>("text")? {
                            v @ LuaValue::String(_) => {
                                capped(&v, "ui.list: a row's text", widgets::MAX_TEXT, false)?
                            }
                            _ => return Err(bad("ui.list: a row's text", "a string")),
                        };
                        let icon = match t.raw_get::<LuaValue>("icon")? {
                            LuaValue::Nil => None,
                            LuaValue::String(s)
                                if i.state.images.contains_key(&*s.to_string_lossy()) =>
                            {
                                Some(s.to_string_lossy().to_string())
                            }
                            _ => {
                                return Err(bad(
                                    "ui.list: a row's icon",
                                    "one of the pack's images",
                                ));
                            }
                        };
                        widgets::Row {
                            text,
                            color: paint(
                                &t.raw_get::<LuaValue>("color")?,
                                "ui.list: a row's color",
                            )?
                            .unwrap_or(Paint::Name(Color::White)),
                            icon,
                        }
                    }
                    _ => return Err(bad("ui.list: a row", "a string or a table with text")),
                };
                rows.push(row);
            }
            let selected = match option(&opts, "selected")? {
                LuaValue::Nil => None,
                v => {
                    let s = number(&v, "opts.selected")?;
                    if s.fract() != 0.0 || s < 1.0 || s > n as f64 {
                        return Err(bad("opts.selected", "the index of a row"));
                    }
                    Some(s as usize)
                }
            };
            (
                Kind::List {
                    x,
                    y,
                    w,
                    h,
                    rows,
                    selected,
                },
                MultiValue::new(),
            )
        }
    };
    // Clicks: not on a nearly clear widget, and over at most half the HUD.
    let clickable = {
        let d = i.drawing.as_mut().expect("checked above");
        d.area += kind.area();
        if d.area > widgets::CLICK_SHARE * hud.0.max(0.0) * hud.1.max(0.0) {
            d.past = true;
        }
        !d.past && style.alpha.unwrap_or(1.0) >= widgets::CLICK_ALPHA
    };
    if let Kind::Input { focused, .. } = &mut kind {
        let d = i.drawing.as_mut().expect("checked above");
        // `focus = true` works once after the player's own fresh press of a
        // bound key, and never while the chat line is open.
        if want_focus && d.grant && clickable && !i.state.chat_open {
            d.grant = false;
            i.focus = Some(id.clone());
            if std::mem::take(&mut i.capture) {
                host.effect(Effect::ReleaseKeys);
            }
        }
        *focused = i.focus.as_deref() == Some(&*id);
    }
    Ok((
        Widget {
            id,
            kind,
            accent,
            clickable,
        },
        style,
        ret,
    ))
}

#[cfg(feature = "lua")]
/// A whole number from `lo` to `hi`, or a runtime error naming `what`.
fn whole(v: &LuaValue, what: &str, lo: i32, hi: i32) -> mlua::Result<i32> {
    let n = match v {
        LuaValue::Integer(n) => *n as f64,
        LuaValue::Number(n) => *n,
        _ => return Err(bad(what, "must be a whole number")),
    };
    if n.fract() != 0.0 || n < lo as f64 || n > hi as f64 {
        return Err(bad(
            what,
            &format!("must be a whole number from {lo} to {hi}"),
        ));
    }
    Ok(n as i32)
}

#[cfg(feature = "lua")]
/// [`whole`] for a field that may be absent.
fn opt_whole(t: &Table, key: &str, what: &str, lo: i32, hi: i32) -> mlua::Result<Option<i32>> {
    match t.raw_get::<LuaValue>(key)? {
        LuaValue::Nil => Ok(None),
        v => whole(&v, what, lo, hi).map(Some),
    }
}

#[cfg(feature = "lua")]
/// A look anchor `{ anchor, dx, dy }` (`oss.hud_take`'s and
/// `oss.hud_panel`'s `place`).
fn look_place(v: &LuaValue, what: &str) -> mlua::Result<crate::hud_slots::Place> {
    let LuaValue::Table(t) = v else {
        return Err(bad(what, "must be a table"));
    };
    let anchor = match t.raw_get::<LuaValue>("anchor")? {
        LuaValue::String(a) => crate::hud_slots::Anchor::from_name(&a.to_string_lossy()),
        _ => None,
    }
    .ok_or_else(|| {
        bad(
            &format!("{what}.anchor"),
            "must be one of tl, tc, tr, ml, mc, mr, bl, bc, br",
        )
    })?;
    Ok(crate::hud_slots::Place {
        anchor,
        dx: opt_whole(t, "dx", &format!("{what}.dx"), -1000, 1000)?.unwrap_or(0),
        dy: opt_whole(t, "dy", &format!("{what}.dy"), -1000, 1000)?.unwrap_or(0),
    })
}

#[cfg(feature = "lua")]
/// `oss.hud_take`'s `how`.
fn take_how(v: &LuaValue, slot: crate::hud_slots::Slot) -> mlua::Result<crate::hud_slots::How> {
    use crate::hud_slots::{Draw, How, Size, Slot};
    const WHAT: &str = "oss.hud_take: how";
    let t = match v {
        LuaValue::Nil => return Ok(How::default()),
        LuaValue::Table(t) => t,
        _ => return Err(bad(WHAT, "must be a table")),
    };
    let draw = match t.raw_get::<LuaValue>("draw")? {
        LuaValue::Nil => Draw::Classic,
        LuaValue::String(d) => match &*d.as_bytes() {
            b"classic" => Draw::Classic,
            b"own" => Draw::Own,
            b"hidden" => Draw::Hidden,
            _ => {
                return Err(bad(
                    "oss.hud_take: how.draw",
                    "must be classic, own or hidden",
                ));
            }
        },
        _ => {
            return Err(bad(
                "oss.hud_take: how.draw",
                "must be classic, own or hidden",
            ));
        }
    };
    let place = match t.raw_get::<LuaValue>("place")? {
        LuaValue::Nil => None,
        p => Some(look_place(&p, "oss.hud_take: how.place")?),
    };
    let size = match t.raw_get::<LuaValue>("size")? {
        LuaValue::Nil => Size::default(),
        LuaValue::Table(z) => {
            // Any whole number: the resolver keeps it within the slot's range.
            let field = |k: &str| {
                opt_whole(
                    &z,
                    k,
                    &format!("oss.hud_take: how.size.{k}"),
                    i32::MIN,
                    i32::MAX,
                )
            };
            Size {
                half: field("half")?,
                side: field("side")?,
                lines: field("lines")?,
                width: field("width")?,
                w: None,
                h: None,
                scale: field("scale")?,
            }
        }
        _ => return Err(bad("oss.hud_take: how.size", "must be a table")),
    };
    let row = match t.raw_get::<LuaValue>("row")? {
        LuaValue::Nil => false,
        LuaValue::Boolean(b) => b && matches!(slot, Slot::Items | Slot::Weapons),
        _ => return Err(bad("oss.hud_take: how.row", "must be a boolean")),
    };
    Ok(How {
        draw,
        place,
        size,
        row,
    })
}

#[cfg(feature = "lua")]
/// `oss.hud_panel`'s name: 1 to 32 of `a`-`z`, `0`-`9` and `_`, and not a
/// slot's name.
fn panel_name(v: &LuaValue) -> mlua::Result<String> {
    const RULE: &str = "must be 1 to 32 of a-z, 0-9 and _, and not a slot's name";
    let LuaValue::String(n) = v else {
        return Err(bad("oss.hud_panel: the name", RULE));
    };
    let n = n.as_bytes();
    let fine = (1..=32).contains(&n.len())
        && n.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_');
    let n = String::from_utf8_lossy(&n).into_owned();
    if !fine || crate::hud_slots::Slot::from_name(&n).is_some() {
        return Err(bad("oss.hud_panel: the name", RULE));
    }
    Ok(n)
}

#[cfg(feature = "lua")]
/// `oss.hud_panel(name, spec)` for the pack `pack`.
fn panel_spec(pack: &str, name: String, v: &LuaValue) -> mlua::Result<crate::hud_slots::Panel> {
    const SIZE: (i32, i32) = (8, 1000);
    let LuaValue::Table(t) = v else {
        return Err(bad("oss.hud_panel: spec", "must be a table"));
    };
    let need = |k: &str| -> mlua::Result<i32> {
        opt_whole(t, k, &format!("oss.hud_panel: spec.{k}"), SIZE.0, SIZE.1)?
            .ok_or_else(|| bad(&format!("oss.hud_panel: spec.{k}"), "is required"))
    };
    let (w, h) = (need("w")?, need("h")?);
    let bound = |k: &str, size: i32, min: bool| -> mlua::Result<i32> {
        let what = format!("oss.hud_panel: spec.{k}");
        let (lo, hi) = if min { (SIZE.0, size) } else { (size, SIZE.1) };
        Ok(opt_whole(t, k, &what, lo, hi)?.unwrap_or(size))
    };
    let min = (bound("min_w", w, true)?, bound("min_h", h, true)?);
    let max = (bound("max_w", w, false)?, bound("max_h", h, false)?);
    let place = match t.raw_get::<LuaValue>("place")? {
        LuaValue::Nil => return Err(bad("oss.hud_panel: spec.place", "is required")),
        p => look_place(&p, "oss.hud_panel: spec.place")?,
    };
    let boxed = match t.raw_get::<LuaValue>("frame")? {
        LuaValue::Nil => false,
        LuaValue::String(f) if &*f.as_bytes() == b"none" => false,
        LuaValue::String(f) if &*f.as_bytes() == b"box" => true,
        _ => return Err(bad("oss.hud_panel: spec.frame", "must be none or box")),
    };
    Ok(crate::hud_slots::Panel {
        pack: pack.to_string(),
        name,
        w,
        h,
        min,
        max,
        place,
        boxed,
    })
}

#[cfg(feature = "lua")]
/// API 2's HUD slots: `oss.hud_take`, `oss.hud_release` and `oss.hud_panel`
/// (lua-client-api, "HUD slots"), on the board the host joined the pack to.
fn install_hud_slots(lua: &Lua, oss: &Table, inner: &Rc<RefCell<Inner>>) -> mlua::Result<()> {
    let board = |inner: &Rc<RefCell<Inner>>| inner.borrow().slots.clone();

    let i = inner.clone();
    oss.raw_set(
        "hud_take",
        lua.create_function(move |lua, (name, how): (LuaValue, LuaValue)| {
            let LuaValue::String(name) = name else {
                return Err(mlua::Error::runtime(
                    "oss.hud_take: the name must be a string",
                ));
            };
            let no = |why: &str| -> mlua::Result<MultiValue> {
                Ok(MultiValue::from_vec(vec![
                    LuaValue::Boolean(false),
                    LuaValue::String(lua.create_string(why)?),
                ]))
            };
            // A panel's name, the pack's own or another's, is not in the
            // table either.
            let Some(slot) = crate::hud_slots::Slot::from_name(&name.to_string_lossy()) else {
                how_checked(&how)?;
                return no("unknown_slot");
            };
            let how = take_how(&how, slot)?;
            let Some((board, pack)) = board(&i) else {
                return Ok(MultiValue::from_vec(vec![LuaValue::Boolean(false)]));
            };
            let o = board.take(&pack, slot, how);
            match (o.got, o.why) {
                (true, _) => Ok(MultiValue::from_vec(vec![LuaValue::Boolean(true)])),
                (false, Some(why)) => no(why.name()),
                (false, None) => Ok(MultiValue::from_vec(vec![LuaValue::Boolean(false)])),
            }
        })?,
    )?;

    let i = inner.clone();
    oss.raw_set(
        "hud_release",
        lua.create_function(move |_, name: LuaValue| {
            let LuaValue::String(name) = name else {
                return Err(mlua::Error::runtime(
                    "oss.hud_release: the name must be a string",
                ));
            };
            Ok(board(&i).is_some_and(|(b, pack)| b.release(&pack, &name.to_string_lossy())))
        })?,
    )?;

    let i = inner.clone();
    oss.raw_set(
        "hud_panel",
        lua.create_function(move |lua, (name, spec): (LuaValue, LuaValue)| {
            let name = panel_name(&name)?;
            let Some((board, pack)) = board(&i) else {
                // Checked all the same, so an error shows on any client.
                panel_spec("", name, &spec)?;
                return Ok(MultiValue::from_vec(vec![LuaValue::Boolean(false)]));
            };
            let panel = panel_spec(&pack, name, &spec)?;
            if board.panel(panel) {
                Ok(MultiValue::from_vec(vec![LuaValue::Boolean(true)]))
            } else {
                Ok(MultiValue::from_vec(vec![
                    LuaValue::Boolean(false),
                    LuaValue::String(lua.create_string("too_many")?),
                ]))
            }
        })?,
    )?;
    Ok(())
}

#[cfg(feature = "lua")]
/// `how` for a name not in the table: still a table or nothing, so a pack
/// asking for a slot a later version adds makes no error here that it
/// would not make there.
fn how_checked(how: &LuaValue) -> mlua::Result<()> {
    match how {
        LuaValue::Nil | LuaValue::Table(_) => Ok(()),
        _ => Err(bad("oss.hud_take: how", "must be a table")),
    }
}

#[cfg(feature = "lua")]
fn end_draw(inner: &Rc<RefCell<Inner>>) {
    inner.borrow_mut().draw = None;
}

/// A client pack's script.
pub type Pack = Script<ClientApi>;

#[cfg(feature = "lua")]
impl Script<ClientApi> {
    fn host(&self) -> Option<Host> {
        self.state.as_ref().map(|s| Host(s.shared.clone()))
    }

    /// Whether the script gets `hook`: a HUD style gets only the hooks in
    /// [`HUD_STYLE_HOOKS`], whatever else it defines.
    fn gets(&self, hook: &str) -> bool {
        !self.api().0.borrow().state.hud_style || HUD_STYLE_HOOKS.contains(&hook)
    }

    /// Whether the script takes `on_ui_event`: it defines it, and isn't a
    /// HUD style. The host gives its buttons and item rows clicks only then.
    pub fn takes_ui_events(&self) -> bool {
        self.gets("on_ui_event") && self.has_function("on_ui_event")
    }

    /// [`Script::call_with`] for a hook the script may not get: empty
    /// values, and nothing runs, when it doesn't ([`Self::gets`]).
    fn hook_with(
        &mut self,
        hook: &str,
        now_ms: u64,
        args: impl FnOnce(&Lua) -> mlua::Result<MultiValue>,
    ) -> Outcome {
        if !self.gets(hook) {
            return Outcome::values(Vec::new());
        }
        self.call_with(hook, now_ms, args)
    }

    /// Calls `on_draw_hud(ui)`, `on_draw_world(g)` or, in API 2,
    /// `on_draw_under(g)` with a fresh drawing context. The draws are the
    /// outcome's effects. An API 1 pack has no under layer: empty values.
    pub fn draw(&mut self, layer: Layer, screen: Screen, now_ms: u64) -> Outcome {
        let hook = match layer {
            Layer::Hud => "on_draw_hud",
            Layer::World => "on_draw_world",
            Layer::Under => "on_draw_under",
        };
        if (layer == Layer::Under && !self.api().0.borrow().state.game_state()) || !self.gets(hook)
        {
            return Outcome::values(Vec::new());
        }
        let inner = self.api().0.clone();
        inner.borrow_mut().live_read = false;
        let widgets = layer == Layer::Hud && inner.borrow().state.graphics();
        if widgets {
            // The press that allowed `focus = true` is used up by this call.
            let mut i = inner.borrow_mut();
            let grant = std::mem::take(&mut i.grant);
            let hud = (screen.width, screen.height);
            // Only what this pack read counts: a point or a slot it
            // didn't read moving is nothing to its windows.
            let moved = i.looked.iter().any(|(what, was)| {
                let now = match what {
                    Looked::Ref(index) => ref_looked(*index, hud_ref_point(screen, *index)),
                    Looked::Slot(name) => slot_rect(&i.slots, name),
                };
                now != *was
            });
            i.hud_moved = if i.hud != hud || moved {
                HUD_MOVED_GRACE
            } else {
                i.hud_moved.saturating_sub(1)
            };
            i.hud = hud;
            i.drawing = Some(Drawing {
                grant,
                ..Drawing::default()
            });
        }
        let out = match self.host() {
            None => self.call(hook, &[], now_ms),
            Some(host) => self.call_with(hook, now_ms, |lua| {
                Ok(MultiValue::from_vec(vec![LuaValue::Table(draw_context(
                    lua, &inner, host, layer, screen,
                )?)]))
            }),
        };
        end_draw(&inner);
        if widgets {
            let mut i = inner.borrow_mut();
            let d = i.drawing.take().unwrap_or_default();
            if out.result.is_ok() {
                i.shown = d.list;
                i.places = d.places;
                i.looked = d.looked;
            } else {
                i.shown.clear();
            }
            // A field the pack no longer draws loses focus, silently.
            let drawn = i.focus.as_ref().is_some_and(|f| {
                i.shown
                    .iter()
                    .any(|w| w.id == *f && matches!(w.kind, Kind::Input { .. }))
            });
            if !drawn {
                i.focus = None;
            }
        }
        out
    }

    /// Calls `on_ui_event(ev)` with the player's own key or click: during
    /// it, `oss.chat_input` is allowed.
    ///
    /// A fresh key-down of a bound key or menu key, while the pack holds no
    /// capture and no field has focus, lets the next `on_draw_hud` call give
    /// a field focus with `focus = true`. A held key's repeats count once.
    pub fn ui_event(&mut self, ev: &UiEvent, now_ms: u64) -> Outcome {
        let ev = ev.clone();
        let inner = self.api().0.clone();
        {
            let mut i = inner.borrow_mut();
            if let UiEvent::Key { key, down } = &ev {
                if *down {
                    let fresh = i.keys_down.insert(key.clone());
                    let bound = i.bound_keys.contains(key) || i.menu_keys.contains(key);
                    if fresh && bound && !i.capture && i.focus.is_none() {
                        i.grant = true;
                    }
                } else {
                    i.keys_down.remove(key);
                }
            }
            i.input_call = true;
        }
        let out = self.hook_with("on_ui_event", now_ms, move |lua| {
            let t = lua.create_table()?;
            match ev {
                UiEvent::Key { key, down } => {
                    t.raw_set("kind", "key")?;
                    t.raw_set("key", key)?;
                    t.raw_set("down", down)?;
                }
                UiEvent::Click { id } => {
                    t.raw_set("kind", "click")?;
                    t.raw_set("id", id)?;
                }
            }
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        });
        inner.borrow_mut().input_call = false;
        out
    }

    /// The player pressed `key` (lua-client-api 0.19.0). If one of the
    /// pack's actions is bound to it, and the chat line is closed and no
    /// field has focus, calls `on_ui_event` with `{ kind = "action", id }`
    /// as the player's own input: `oss.chat_input` and `oss.capture_keys`
    /// are allowed during it, and the next `on_draw_hud` may give a field
    /// focus. Otherwise nothing (empty values). The host delivers a press
    /// only, never its repeats or its release.
    pub fn press(&mut self, key: &str, now_ms: u64) -> Outcome {
        let inner = self.api().0.clone();
        let id = {
            let mut i = inner.borrow_mut();
            if i.state.chat_open || i.state.focus_elsewhere || i.focus.is_some() {
                return Outcome::values(Vec::new());
            }
            let Some(id) = i.actions.holding(key).map(String::from) else {
                return Outcome::values(Vec::new());
            };
            i.grant = true;
            i.input_call = true;
            id
        };
        let out = self.hook_with("on_ui_event", now_ms, move |lua| {
            let t = lua.create_table()?;
            t.raw_set("kind", "action")?;
            t.raw_set("id", id)?;
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        });
        inner.borrow_mut().input_call = false;
        out
    }

    /// The player bound the declared action `id` to `key`, or unbound it
    /// (`None`), in the client's key map (lua-client-api 0.19.0).
    ///
    /// Nothing happens (empty values) for an action not declared, one
    /// already bound to `key`, or a key the client refuses for an action or
    /// that a holder other than an action has. Otherwise the player wins:
    /// another of the pack's actions on `key` becomes unbound and is told
    /// first, with `{ kind = "rebind", id }`, then the action is bound and
    /// told with `{ kind = "rebind", id, key }`. Both are saved as the
    /// player's bindings. For another pack's action on `key`, the host
    /// calls [`Script::key_taken`] on that pack first.
    pub fn rebind(&mut self, id: &str, key: Option<&str>, now_ms: u64) -> Outcome {
        let inner = self.api().0.clone();
        let lost = {
            let mut i = inner.borrow_mut();
            let Some(a) = i.actions.get(id) else {
                return Outcome::values(Vec::new());
            };
            if a.key.as_deref() == key || key.is_some_and(|k| !i.allowed_for_action(k)) {
                return Outcome::values(Vec::new());
            }
            let lost = key.and_then(|k| i.actions.holding(k)).map(String::from);
            if let Some(l) = &lost {
                i.set_action_key(l, None);
            }
            i.set_action_key(id, key.map(String::from));
            lost
        };
        let mut effects = Vec::new();
        if let Some(l) = lost {
            effects = self.rebind_event(&l, None, now_ms).effects;
        }
        let mut out = self.rebind_event(id, key, now_ms);
        effects.append(&mut out.effects);
        out.effects = effects;
        out
    }

    /// The player bound a game key, or another pack's key or action, to
    /// `key` (lua-client-api 0.19.0). If one of the pack's actions held it,
    /// that action becomes unbound, saved so, and is told with `{ kind =
    /// "rebind", id }`; otherwise nothing (empty values). The host keeps
    /// the key in `reserved_keys` or `keys_taken` from then on.
    pub fn key_taken(&mut self, key: &str, now_ms: u64) -> Outcome {
        let lost = {
            let mut i = self.api().0.borrow_mut();
            let lost = i.actions.holding(key).map(String::from);
            if let Some(l) = &lost {
                i.set_action_key(l, None);
            }
            lost
        };
        match lost {
            Some(l) => self.rebind_event(&l, None, now_ms),
            None => Outcome::values(Vec::new()),
        }
    }

    /// Tells the pack its action `id` is now bound to `key`, or unbound.
    fn rebind_event(&mut self, id: &str, key: Option<&str>, now_ms: u64) -> Outcome {
        let (id, key) = (id.to_string(), key.map(String::from));
        self.hook_with("on_ui_event", now_ms, move |lua| {
            let t = lua.create_table()?;
            t.raw_set("kind", "rebind")?;
            t.raw_set("id", id)?;
            t.raw_set("key", key)?;
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        })
    }

    /// The player used one of the widgets the last `on_draw_hud` call drew:
    /// delivers the widget event, if the action fits the widget and the
    /// widget takes clicks; otherwise nothing (empty values). `oss.chat_input`
    /// is allowed during it. Typing and Enter reach only the field with
    /// focus; Enter then takes focus from it.
    pub fn widget(&mut self, id: &str, action: &widgets::Action, now_ms: u64) -> Outcome {
        let inner = self.api().0.clone();
        let ev = {
            let mut i = inner.borrow_mut();
            let Some(w) = i.shown.iter().find(|w| w.id == id && w.clickable).cloned() else {
                return Outcome::values(Vec::new());
            };
            let action = match (&w.kind, action) {
                (Kind::Window { w, .. }, widgets::Action::Drop(x, y)) => {
                    let (x, y) = widgets::hold_place((*x, *y), *w, i.hud);
                    widgets::Action::Drop(x, y)
                }
                _ => action.clone(),
            };
            let focused = i.focus.as_deref() == Some(id);
            let Some(ev) = widgets::event(&w, &action, focused) else {
                return Outcome::values(Vec::new());
            };
            match &ev {
                widgets::Event::Move(id, x, y) => {
                    if let Some(p) = i.places.get_mut(id) {
                        p.at = (*x, *y);
                    }
                    i.state.windows.remember(id, (*x, *y));
                    i.places_changed = true;
                }
                widgets::Event::Submit(..) => i.focus = None,
                _ => {}
            }
            ev
        };
        self.widget_event(ev, now_ms)
    }

    /// The player gave focus to the field `id` (a click on it), or took it
    /// away (`None`: Esc, or a click elsewhere). Taking focus closes the
    /// chat line and ends the pack's key capture with no release event.
    /// Delivers `focus` events; a field that cannot take focus, or no
    /// change, delivers nothing (empty values).
    pub fn focus(&mut self, id: Option<&str>, now_ms: u64) -> Outcome {
        let inner = self.api().0.clone();
        let Some(id) = id else {
            let Some(old) = inner.borrow_mut().focus.take() else {
                return Outcome::values(Vec::new());
            };
            return self.widget_event(widgets::Event::Focus(old, false), now_ms);
        };
        let (old, released) = {
            let mut i = inner.borrow_mut();
            let field = i
                .shown
                .iter()
                .any(|w| w.id == id && w.clickable && matches!(w.kind, Kind::Input { .. }));
            if !field || i.focus.as_deref() == Some(id) {
                return Outcome::values(Vec::new());
            }
            i.state.chat_open = false;
            (
                i.focus.replace(id.to_string()),
                std::mem::take(&mut i.capture),
            )
        };
        let mut effects = Vec::new();
        if released {
            effects.push(Effect::ReleaseKeys);
        }
        if let Some(old) = old {
            let out = self.widget_event(widgets::Event::Focus(old, false), now_ms);
            effects.extend(out.effects);
        }
        let mut out = self.widget_event(widgets::Event::Focus(id.to_string(), true), now_ms);
        effects.append(&mut out.effects);
        out.effects = effects;
        out
    }

    /// Calls `on_ui_event` with a widget event: the player's own input.
    fn widget_event(&mut self, ev: widgets::Event, now_ms: u64) -> Outcome {
        use widgets::{Event, Value as V};
        let inner = self.api().0.clone();
        inner.borrow_mut().input_call = true;
        let out = self.hook_with("on_ui_event", now_ms, move |lua| {
            let t = lua.create_table()?;
            let (kind, id) = match &ev {
                Event::Change(id, _) => ("change", id),
                Event::Submit(id, _) => ("submit", id),
                Event::Pick(id, _) => ("pick", id),
                Event::Move(id, ..) => ("move", id),
                Event::Close(id) => ("close", id),
                Event::Collapse(id, _) => ("collapse", id),
                Event::Focus(id, _) => ("focus", id),
            };
            t.raw_set("kind", kind)?;
            t.raw_set("id", id.as_str())?;
            match &ev {
                Event::Change(_, V::Bool(b)) | Event::Collapse(_, b) | Event::Focus(_, b) => {
                    t.raw_set("value", *b)?
                }
                Event::Change(_, V::Number(n)) => t.raw_set("value", lua_number(*n))?,
                Event::Change(_, V::Text(s)) | Event::Submit(_, s) => {
                    t.raw_set("value", s.as_str())?
                }
                Event::Pick(_, n) => t.raw_set("index", *n)?,
                Event::Move(_, x, y) => {
                    t.raw_set("x", lua_number(*x))?;
                    t.raw_set("y", lua_number(*y))?;
                }
                Event::Close(_) => {}
            }
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        });
        inner.borrow_mut().input_call = false;
        out
    }

    /// The client ended the pack's key capture (Esc, four idle seconds, the
    /// player left the arena, a client menu opened, a key that types and is
    /// not captured). If the pack held it, the capture ends and
    /// `on_ui_event({ kind = "release", reason })` is called;
    /// otherwise nothing is delivered (empty values).
    pub fn release_keys(&mut self, reason: Release, now_ms: u64) -> Outcome {
        let inner = self.api().0.clone();
        if !std::mem::take(&mut inner.borrow_mut().capture) {
            return Outcome::values(Vec::new());
        }
        // Esc and typing are the player's own keys: the pack may hand what
        // it held back to the chat line.
        let own = matches!(reason, Release::Esc | Release::Typing);
        inner.borrow_mut().input_call = own;
        let mut out = self.hook_with("on_ui_event", now_ms, move |lua| {
            let t = lua.create_table()?;
            t.raw_set("kind", "release")?;
            t.raw_set("reason", reason.as_str())?;
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        });
        inner.borrow_mut().input_call = false;
        out.effects.retain(|e| *e != Effect::ReleaseKeys);
        out.effects.insert(0, Effect::ReleaseKeys);
        out
    }

    /// The client's selection is now `pid` (`None`: cleared). A pid the
    /// client does not show clears it. If what `oss.selected()` returns
    /// changed, calls `on_ui_event({ kind = "select", pid })`; otherwise
    /// nothing is delivered (empty values).
    pub fn select(&mut self, pid: Option<i64>, now_ms: u64) -> Outcome {
        let inner = self.api().0.clone();
        let (before, after) = {
            let mut i = inner.borrow_mut();
            let before = i.state.shown_selection();
            i.state.selected = pid;
            let after = i.state.shown_selection();
            i.state.selected = after;
            (before, after)
        };
        if before == after {
            return Outcome::values(Vec::new());
        }
        self.hook_with("on_ui_event", now_ms, move |lua| {
            let t = lua.create_table()?;
            t.raw_set("kind", "select")?;
            t.raw_set("pid", after)?;
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        })
    }

    /// Calls `on_ext(payload)` with a `DATA` payload on the pack's own index.
    pub fn ext(&mut self, payload: &[u8], now_ms: u64) -> Outcome {
        if !self.gets("on_ext") {
            return Outcome::values(Vec::new());
        }
        self.call("on_ext", &[crate::Value::String(payload.to_vec())], now_ms)
    }

    /// Tells the pack of a game event: calls `on_kill(ev)` or `on_chat(ev)`
    /// if the event [reaches packs](GameEvent::reaches_packs). An event that
    /// does not, or a hook the pack lacks, is empty values.
    pub fn game(&mut self, ev: &GameEvent, now_ms: u64) -> Outcome {
        let (me, api2) = {
            let i = self.api().0.borrow();
            (
                i.state.me.as_ref().and_then(|m| m.pid),
                i.state.game_state(),
            )
        };
        let announcement = matches!(ev, GameEvent::Goal { .. } | GameEvent::FlagVictory { .. });
        if !ev.reaches_packs(me) || (announcement && !api2) {
            return Outcome::values(Vec::new());
        }
        let ev = ev.clone();
        let hook = match ev {
            GameEvent::Kill { .. } => "on_kill",
            GameEvent::Chat { .. } => "on_chat",
            GameEvent::Goal { .. } => "on_goal",
            GameEvent::FlagVictory { .. } => "on_flag_victory",
        };
        self.hook_with(hook, now_ms, move |lua| {
            let t = lua.create_table()?;
            match ev {
                GameEvent::Kill {
                    killer,
                    killed,
                    bounty,
                    flags,
                } => {
                    t.raw_set("killer", event_player(lua, &killer)?)?;
                    t.raw_set("killed", event_player(lua, &killed)?)?;
                    t.raw_set("bounty", bounty)?;
                    t.raw_set("flags", flags)?;
                }
                GameEvent::Chat { kind, from, text } => {
                    t.raw_set("kind", kind.pack_name())?;
                    if let Some(from) = from {
                        t.raw_set("from", event_player(lua, &from)?)?;
                    }
                    t.raw_set("text", text)?;
                }
                GameEvent::Goal { freq, pid } => {
                    t.raw_set("freq", freq)?;
                    t.raw_set("pid", pid)?;
                }
                GameEvent::FlagVictory { freq, points } => {
                    t.raw_set("freq", freq)?;
                    t.raw_set("points", points)?;
                }
            }
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        })
    }

    /// Settings from the zone arrived (`Some`), or the client dropped them
    /// on leaving the arena (`None`). The pack sees them from now on. New
    /// settings that differ from those held (revision, entries or
    /// `can_configure`) call `on_settings()`. Dropping them while an
    /// `oss.configure` request waits ends the wait with
    /// `on_configured(false, "unavailable")`. Otherwise nothing is delivered
    /// (empty values).
    pub fn settings_arrived(&mut self, settings: Option<PackSettings>, now_ms: u64) -> Outcome {
        let before = self.look_now();
        let first = self.settings_changed(settings, now_ms);
        self.after_look(before, first, now_ms)
    }

    /// The pack's look as `oss.look()` returns it now.
    fn look_now(&self) -> Look {
        let i = self.api().0.borrow();
        i.state.look.get(i.state.settings.as_ref())
    }

    /// Calls `on_look(changed)` after `first` if the look changed since
    /// `before`.
    fn after_look(&mut self, before: Look, first: Outcome, now_ms: u64) -> Outcome {
        let changed = look_changes(&before, &self.look_now());
        if changed.is_empty() {
            return first;
        }
        let keys = Value::Array(changed.iter().map(|k| Value::str(k)).collect());
        crate::merge(first, self.call("on_look", &[keys], now_ms))
    }

    /// The host changes the player's look overrides with `change`; calls
    /// `on_look(changed)` if what `oss.look()` returns changed. Otherwise
    /// nothing is delivered (empty values).
    pub fn change_look(&mut self, change: impl FnOnce(), now_ms: u64) -> Outcome {
        let before = self.look_now();
        change();
        self.after_look(before, Outcome::values(Vec::new()), now_ms)
    }

    fn settings_changed(&mut self, settings: Option<PackSettings>, now_ms: u64) -> Outcome {
        let inner = self.api().0.clone();
        let mut i = inner.borrow_mut();
        let changed = settings.is_some() && i.state.settings != settings;
        let dropped = settings.is_none();
        i.state.settings = settings;
        let ended = dropped && std::mem::take(&mut i.configure_waiting);
        drop(i);
        if changed {
            self.call("on_settings", &[], now_ms)
        } else if ended && self.gets("on_configured") {
            self.call(
                "on_configured",
                &[Value::Bool(false), Value::str("unavailable")],
                now_ms,
            )
        } else {
            Outcome::values(Vec::new())
        }
    }

    /// The zone answered the waiting `oss.configure` request: `status` is
    /// `"ok"` or a reason, or `"timeout"` when the host gave up waiting
    /// ([`CONFIGURE_TIMEOUT_MS`]). Calls `on_configured(true)` or
    /// `on_configured(false, status)` and allows a new request. With no
    /// request waiting, nothing is delivered (empty values).
    pub fn configured(&mut self, status: &str, now_ms: u64) -> Outcome {
        if !std::mem::take(&mut self.api().0.borrow_mut().configure_waiting) {
            return Outcome::values(Vec::new());
        }
        let args = if status == "ok" {
            vec![Value::Bool(true)]
        } else {
            vec![Value::Bool(false), Value::str(status)]
        };
        if !self.gets("on_configured") {
            return Outcome::values(Vec::new());
        }
        self.call("on_configured", &args, now_ms)
    }

    /// Calls `on_commands()`: what `oss.commands()` returns has changed.
    /// The host changes the state first.
    pub fn commands_changed(&mut self, now_ms: u64) -> Outcome {
        if !self.gets("on_commands") {
            return Outcome::values(Vec::new());
        }
        self.call("on_commands", &[], now_ms)
    }

    /// Calls `on_hud_slot(name, ev)`: the pack's request for the slot `name`
    /// got it (`why` `None`) or lost it, and why.
    pub fn hud_slot(&mut self, name: &str, why: Option<&str>, now_ms: u64) -> Outcome {
        let (name, why) = (name.to_string(), why.map(String::from));
        self.call_with("on_hud_slot", now_ms, move |lua| {
            let ev = lua.create_table()?;
            match why {
                None => ev.raw_set("kind", "got")?,
                Some(why) => {
                    ev.raw_set("kind", "lost")?;
                    ev.raw_set("why", why)?;
                }
            }
            Ok(MultiValue::from_vec(vec![
                LuaValue::String(lua.create_string(&name)?),
                LuaValue::Table(ev),
            ]))
        })
    }

    /// Calls `on_tick(dt)`, `dt` in seconds.
    pub fn tick(&mut self, dt: f64, now_ms: u64) -> Outcome {
        self.call("on_tick", &[crate::Value::Number(dt)], now_ms)
    }
}

#[cfg(test)]
mod key_tests {
    use super::is_key_name;

    #[test]
    fn key_names_are_exactly_the_table() {
        for k in [
            "F1",
            "F12",
            "A",
            "Z",
            "0",
            "9",
            "Numpad 0",
            "Numpad 9",
            "Numpad +",
            "Numpad Enter",
            "PgDn",
            "Space",
            "Esc",
            "Alt",
        ] {
            assert!(is_key_name(k), "{k}");
        }
        for k in [
            "",
            "F0",
            "F13",
            "F05",
            "F+5",
            "F 1",
            "f1",
            "a",
            "AB",
            "10",
            "Numpad 10",
            "Numpad +5",
            "space",
            "Escape",
            "Numpad",
            "Numpad ",
        ] {
            assert!(!is_key_name(k), "{k}");
        }
    }
}

#[cfg(test)]
mod wall_tests {
    use std::collections::BTreeMap;

    use super::Walls;

    /// The changing tiles win over the map they were built from, and the map
    /// is shared, not copied.
    #[test]
    fn changes_override_the_map() {
        let base = Walls::from_fn(|x, y| (x, y) == (3, 4));
        assert!(base.at(3.0 * 16.0, 4.0 * 16.0 + 15.9));
        assert!(!base.at(5.0 * 16.0, 4.0 * 16.0));
        let open = base.with_changes(BTreeMap::from([((3, 4), false), ((5, 4), true)]));
        assert!(!open.at(48.0, 64.0));
        assert!(open.at(80.0, 64.0));
        assert!(std::sync::Arc::ptr_eq(&base.base, &open.base));
        for (x, y) in [
            (-0.1, 0.0),
            (0.0, 16384.0),
            (f64::NAN, 0.0),
            (0.0, f64::INFINITY),
        ] {
            assert!(open.at(x, y), "({x}, {y})");
        }
    }
}

#[cfg(all(test, feature = "lua"))]
mod looked_tests {
    use std::collections::BTreeMap;

    use super::{ClientApi, ClientState, Looked, Screen, publish_hud_refs};
    use crate::hud_slots::{Board, Rank};
    use crate::{Layer, Limits, Script};

    /// `ui.slot` keeps only names that can resolve: a pack asking for any
    /// number of made-up names keeps nothing for them, while its reads of
    /// a classic slot and of the `ui.ref` points are kept, the half-width
    /// only for `energy_below`.
    #[test]
    fn only_names_that_can_resolve_are_kept() {
        const SOURCE: &str = "function on_draw_hud(ui)
  for i = 1, 500 do ui.slot(string.rep('x', 100) .. i) end
  ui.slot('radar')
  ui.ref('radar')
  ui.ref('energy_below')
end";
        let api = ClientApi::new(ClientState {
            api_version: 2,
            ..ClientState::default()
        });
        publish_hud_refs([(500.0, 400.0); 12], 120.0);
        let board = Board::default();
        api.join_hud(&board, "test.looked", 1, Rank::Pack);
        let files = BTreeMap::from([("scripts/main.lua".to_string(), SOURCE.as_bytes().to_vec())]);
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (mut script, load) = Script::load(api, SOURCE.as_bytes(), files, limits, 0);
        assert!(load.result.is_ok(), "{load:?}");
        let o = script.draw(Layer::Hud, Screen::new(1024.0, 768.0, 1.0), 10);
        assert!(o.result.is_ok(), "{o:?}");
        let inner = script.api().0.borrow();
        let kept: Vec<&Looked> = inner.looked.keys().collect();
        assert_eq!(
            kept,
            [
                &Looked::Ref(6),
                &Looked::Ref(8),
                &Looked::Slot("radar".into())
            ]
        );
        assert_eq!(inner.looked[&Looked::Ref(6)].map(|v| v[2]), Some(120.0));
        assert_eq!(inner.looked[&Looked::Ref(8)].map(|v| v[2]), Some(0.0));
    }

    /// A pack adding, reading and releasing panels within one call names
    /// more than `MAX_PANELS` of its own slots: the record stops at
    /// `MAX_LOOKED`, and a read it already holds is still updated.
    #[test]
    fn panels_come_and_go_within_a_call_and_the_record_stays_bounded() {
        const SOURCE: &str = "function on_draw_hud(ui)
  oss.hud_panel('keep', { w = 10, h = 10, place = { anchor = 'br' } })
  ui.slot('test.looked:keep')
  for i = 1, 200 do
    local name = 'p' .. i
    assert(oss.hud_panel(name, { w = 10, h = 10, place = { anchor = 'tl' } }))
    assert(ui.slot('test.looked:' .. name))
    oss.hud_release(name)
  end
  oss.hud_panel('keep', { w = 20, h = 10, place = { anchor = 'br' } })
  ui.slot('test.looked:keep')
end";
        let api = ClientApi::new(ClientState {
            api_version: 2,
            ..ClientState::default()
        });
        let board = Board::default();
        // A screen for the panels to be laid out on.
        let classic = crate::hud_slots::Classic {
            screen: (1024, 768),
            rects: [crate::hud_slots::Rect::default(); 10],
            radar_text: (0, 0),
            chat_line: 16,
        };
        board.set_view(classic, &crate::hud_slots::State::default());
        api.join_hud(&board, "test.looked", 1, Rank::Pack);
        let files = BTreeMap::from([("scripts/main.lua".to_string(), SOURCE.as_bytes().to_vec())]);
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let (mut script, load) = Script::load(api, SOURCE.as_bytes(), files, limits, 0);
        assert!(load.result.is_ok(), "{load:?}");
        let o = script.draw(Layer::Hud, Screen::new(1024.0, 768.0, 1.0), 10);
        assert!(o.result.is_ok(), "{o:?}");
        let inner = script.api().0.borrow();
        assert_eq!(inner.looked.len(), super::MAX_LOOKED);
        let keep = inner.looked[&Looked::Slot("test.looked:keep".into())];
        assert_eq!(keep.map(|v| v[2]), Some(20.0), "the last read");
    }
}
