//! The client pack API (`lua-client-api`, API 1): the hooks a client calls,
//! the `oss` table, drawing and input.
//!
//! The script is a view and a request. The host stamps every send with the
//! pack's own index, game state is limited to what the client already draws,
//! and keys bound to flying, firing or chat are refused.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use mlua::{Lua, MultiValue, Table, Value as LuaValue};

use crate::{Api, DrawOp, Effect, Host, Layer, Outcome, Script, limit};

/// The largest `oss.send` payload: the default frame limit minus the header.
pub const MAX_SEND: usize = 472;
/// Sends per pack per second of host time.
pub const SENDS_PER_SECOND: u32 = 20;
/// Sounds per pack per second of host time.
pub const SOUNDS_PER_SECOND: u32 = 8;
/// Drawing calls per hook call.
pub const MAX_DRAWS: u32 = 1000;
/// The longest text, label, title, id or asset path a drawing call keeps,
/// in bytes; longer ones are cut.
pub const MAX_DRAW_TEXT: usize = 256;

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

/// The size of the screen a drawing context covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Width in pixels.
    pub width: f64,
    /// Height in pixels.
    pub height: f64,
    /// The player's UI scale.
    pub scale: f64,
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
}

impl GameEvent {
    /// Whether a pack is told of this event, for a player whose id is `me`.
    /// Kills always are. Chat is only what everyone it was sent to reads,
    /// and never a command the player typed (`?` or `*`).
    pub fn reaches_packs(&self, me: Option<i64>) -> bool {
        match self {
            Self::Kill { .. } => true,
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
    /// The zone's commands this player may use, sorted by name.
    pub commands: Vec<Command>,
    /// The pack's sound paths.
    pub sounds: BTreeSet<String>,
    /// Keys `oss.bind_key` refuses: firing, steering, thrust, chat, menus.
    pub reserved_keys: BTreeSet<String>,
}

#[derive(Default)]
struct Inner {
    state: ClientState,
    bound_keys: BTreeSet<String>,
    sends: (u64, u32),
    sounds: (u64, u32),
    draw: Option<(u64, u32)>,
    generation: u64,
    /// The script has called `oss.commands()`.
    commands_read: bool,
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

    /// Whether the pack has bound `key`.
    pub fn is_bound(&self, key: &str) -> bool {
        self.0.borrow().bound_keys.contains(key)
    }

    /// Whether the script has read the command list (`oss.commands()`), so
    /// the host should keep it current.
    pub fn commands_read(&self) -> bool {
        self.0.borrow().commands_read
    }

    /// The keys the pack has bound.
    pub fn bound_keys(&self) -> Vec<String> {
        self.0.borrow().bound_keys.iter().cloned().collect()
    }
}

fn number(v: &LuaValue, what: &str) -> mlua::Result<f64> {
    match v {
        LuaValue::Integer(i) => Ok(*i as f64),
        LuaValue::Number(n) => Ok(*n),
        _ => Err(mlua::Error::runtime(format!("{what} must be a number"))),
    }
}

fn opt_number(v: &LuaValue, what: &str) -> mlua::Result<Option<f64>> {
    if v.is_nil() {
        Ok(None)
    } else {
        number(v, what).map(Some)
    }
}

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

fn opt_field(opts: &LuaValue, key: &str) -> mlua::Result<Option<String>> {
    match opts {
        LuaValue::Nil => Ok(None),
        LuaValue::Table(t) => match t.get::<LuaValue>(key)? {
            LuaValue::Nil => Ok(None),
            v => text(&v, key).map(Some),
        },
        _ => Err(mlua::Error::runtime("opts must be a table")),
    }
}

fn arg(args: &MultiValue, i: usize) -> LuaValue {
    args.get(i).cloned().unwrap_or(LuaValue::Nil)
}

/// A player in a game event: who, never where.
fn event_player(lua: &Lua, p: &Player) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set("pid", p.pid)?;
    t.raw_set("name", p.name.as_deref())?;
    t.raw_set("ship", p.ship)?;
    t.raw_set("freq", p.freq)?;
    Ok(t)
}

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
                drop(i);
                h.effect(Effect::Send { pack_idx, payload });
                Ok(true)
            })?,
        )?;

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
                let volume = opt_number(&arg(&args, 1), "oss.sound: volume")?.unwrap_or(1.0);
                let volume = if volume.is_nan() {
                    0.0
                } else {
                    volume.clamp(0.0, 1.0)
                };
                let x = opt_number(&arg(&args, 2), "oss.sound: x")?;
                let y = opt_number(&arg(&args, 3), "oss.sound: y")?;
                let mut i = inner.borrow_mut();
                if !i.state.sounds.contains(&asset) {
                    return Ok(false);
                }
                let second = h.now_ms() / 1000;
                if i.sounds.0 != second {
                    i.sounds = (second, 0);
                }
                if i.sounds.1 >= SOUNDS_PER_SECOND {
                    return Ok(false);
                }
                i.sounds.1 += 1;
                drop(i);
                let pos = match (x, y) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                };
                h.effect(Effect::Sound { asset, volume, pos });
                Ok(true)
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "me",
            lua.create_function(move |lua, ()| {
                let me = inner.borrow().state.me.clone();
                me.map(|p| player_table(lua, &p)).transpose()
            })?,
        )?;

        let inner = self.0.clone();
        oss.raw_set(
            "visible_players",
            lua.create_function(move |lua, ()| {
                let players = inner.borrow().state.visible_players.clone();
                let t = lua.create_table_with_capacity(players.len(), 0)?;
                for (n, p) in players.iter().enumerate() {
                    t.raw_set(n + 1, player_table(lua, p)?)?;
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
            "arena_name",
            lua.create_function(move |_, ()| Ok(inner.borrow().state.arena_name.clone()))?,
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
                if key.is_empty() || i.state.reserved_keys.contains(&key) {
                    return Ok(false);
                }
                i.bound_keys.insert(key);
                Ok(true)
            })?,
        )?;

        env.raw_set("oss", oss)?;
        Ok(())
    }

    fn load_hook(&self) -> Option<&'static str> {
        Some("on_load")
    }

    fn unload_hook(&self) -> Option<&'static str> {
        Some("on_unload")
    }

    fn reloaded(&self) {
        self.0.borrow_mut().bound_keys.clear();
    }
}

/// Builds a drawing context valid until [`end_draw`] runs for its generation.
fn draw_context(
    lua: &Lua,
    inner: &Rc<RefCell<Inner>>,
    host: Host,
    layer: Layer,
    screen: Screen,
) -> mlua::Result<Table> {
    let generation = {
        let mut i = inner.borrow_mut();
        i.generation += 1;
        i.draw = Some((i.generation, 0));
        i.generation
    };
    let ctx = lua.create_table()?;
    ctx.raw_set("width", screen.width)?;
    ctx.raw_set("height", screen.height)?;
    ctx.raw_set("scale", screen.scale)?;
    type Build = fn(&MultiValue) -> mlua::Result<DrawOp>;
    let ops: [(&str, Build); 4] = [
        ("panel", |a| {
            Ok(DrawOp::Panel {
                x: number(&arg(a, 0), "ui.panel: x")?,
                y: number(&arg(a, 1), "ui.panel: y")?,
                w: number(&arg(a, 2), "ui.panel: w")?,
                h: number(&arg(a, 3), "ui.panel: h")?,
                title: opt_field(&arg(a, 4), "title")?,
            })
        }),
        ("text", |a| {
            Ok(DrawOp::Text {
                x: number(&arg(a, 0), "ui.text: x")?,
                y: number(&arg(a, 1), "ui.text: y")?,
                text: text(&arg(a, 2), "ui.text: text")?,
            })
        }),
        ("button", |a| {
            Ok(DrawOp::Button {
                x: number(&arg(a, 0), "ui.button: x")?,
                y: number(&arg(a, 1), "ui.button: y")?,
                w: number(&arg(a, 2), "ui.button: w")?,
                h: number(&arg(a, 3), "ui.button: h")?,
                label: text(&arg(a, 4), "ui.button: label")?,
                id: opt_field(&arg(a, 5), "id")?,
            })
        }),
        ("image", |a| {
            Ok(DrawOp::Image {
                asset: text(&arg(a, 0), "ui.image: asset")?,
                x: number(&arg(a, 1), "ui.image: x")?,
                y: number(&arg(a, 2), "ui.image: y")?,
                w: opt_number(&arg(a, 3), "ui.image: w")?,
                h: opt_number(&arg(a, 4), "ui.image: h")?,
            })
        }),
    ];
    for (name, build) in ops {
        let (inner, host) = (inner.clone(), host.clone());
        ctx.raw_set(
            name,
            lua.create_function(move |_, args: MultiValue| {
                {
                    let mut i = inner.borrow_mut();
                    match &mut i.draw {
                        Some((g, count)) if *g == generation => {
                            if *count >= MAX_DRAWS {
                                return Err(limit(format!(
                                    "more than {MAX_DRAWS} drawing calls in one hook"
                                )));
                            }
                            *count += 1;
                        }
                        _ => {
                            return Err(mlua::Error::runtime(
                                "a drawing context is valid only during its hook",
                            ));
                        }
                    }
                }
                host.effect(Effect::Draw {
                    layer,
                    op: build(&args)?,
                });
                Ok(())
            })?,
        )?;
    }
    Ok(ctx)
}

fn end_draw(inner: &Rc<RefCell<Inner>>) {
    inner.borrow_mut().draw = None;
}

/// A client pack's script.
pub type Pack = Script<ClientApi>;

impl Script<ClientApi> {
    fn host(&self) -> Option<Host> {
        self.state.as_ref().map(|s| Host(s.shared.clone()))
    }

    /// Calls `on_draw_hud(ui)` or `on_draw_world(g)` with a fresh drawing
    /// context. The draws are the outcome's effects.
    pub fn draw(&mut self, layer: Layer, screen: Screen, now_ms: u64) -> Outcome {
        let hook = match layer {
            Layer::Hud => "on_draw_hud",
            Layer::World => "on_draw_world",
        };
        let Some(host) = self.host() else {
            return self.call(hook, &[], now_ms);
        };
        let inner = self.api().0.clone();
        let out = self.call_with(hook, now_ms, |lua| {
            Ok(MultiValue::from_vec(vec![LuaValue::Table(draw_context(
                lua, &inner, host, layer, screen,
            )?)]))
        });
        end_draw(&inner);
        out
    }

    /// Calls `on_ui_event(ev)`.
    pub fn ui_event(&mut self, ev: &UiEvent, now_ms: u64) -> Outcome {
        let ev = ev.clone();
        self.call_with("on_ui_event", now_ms, move |lua| {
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
        })
    }

    /// Calls `on_ext(payload)` with a `DATA` payload on the pack's own index.
    pub fn ext(&mut self, payload: &[u8], now_ms: u64) -> Outcome {
        self.call("on_ext", &[crate::Value::String(payload.to_vec())], now_ms)
    }

    /// Tells the pack of a game event: calls `on_kill(ev)` or `on_chat(ev)`
    /// if the event [reaches packs](GameEvent::reaches_packs). An event that
    /// does not, or a hook the pack lacks, is empty values.
    pub fn game(&mut self, ev: &GameEvent, now_ms: u64) -> Outcome {
        let me = self.api().0.borrow().state.me.as_ref().and_then(|m| m.pid);
        if !ev.reaches_packs(me) {
            return Outcome::values(Vec::new());
        }
        let ev = ev.clone();
        let hook = match ev {
            GameEvent::Kill { .. } => "on_kill",
            GameEvent::Chat { .. } => "on_chat",
        };
        self.call_with(hook, now_ms, move |lua| {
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
            }
            Ok(MultiValue::from_vec(vec![LuaValue::Table(t)]))
        })
    }

    /// Calls `on_commands()`: what `oss.commands()` returns has changed.
    /// The host changes the state first.
    pub fn commands_changed(&mut self, now_ms: u64) -> Outcome {
        self.call("on_commands", &[], now_ms)
    }

    /// Calls `on_tick(dt)`, `dt` in seconds.
    pub fn tick(&mut self, dt: f64, now_ms: u64) -> Outcome {
        self.call("on_tick", &[crate::Value::Number(dt)], now_ms)
    }
}
