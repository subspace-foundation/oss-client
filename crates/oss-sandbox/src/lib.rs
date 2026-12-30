//! The Lua sandbox client packs and server modules run in.
//!
//! This implements the `lua-sandbox` page of the Open SubSpace extension specs:
//! the language subset, the globals a script gets, the instruction budget,
//! memory cap and string and pattern guards that stop a runaway or hostile
//! script, timers, `require` inside the pack's `scripts/`, and what happens when
//! a limit is hit. [`client`] adds the client pack API on top.
//!
//! The engine is Luau, through mlua. Each [`Script`] has its own Lua state, so
//! its globals, its copies of the libraries and its memory are its own.
//!
//! ```
//! use oss_sandbox::{Common, Limits, Script, Value};
//!
//! let (mut script, load) = Script::load(Common, b"function add(a, b) return a + b end", Default::default(), Limits::default(), 0);
//! assert!(load.result.is_ok());
//! let out = script.call("add", &[Value::Number(2.0), Value::Number(3.0)], 0);
//! assert_eq!(out.result.unwrap(), vec![Value::Number(5.0)]);
//! ```

pub mod actions;
pub mod client;
pub mod game_hud;
pub mod graphics;
#[cfg(feature = "lua")]
mod guards;
pub mod hud_slots;
pub mod item_rows;
pub mod sound;
pub mod store;
mod value;
pub mod widgets;

#[cfg(feature = "lua")]
use std::cell::{Cell, RefCell};
#[cfg(feature = "lua")]
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
#[cfg(feature = "lua")]
use std::rc::Rc;
use std::time::Duration;

#[cfg(feature = "lua")]
use web_time::Instant;

#[cfg(feature = "lua")]
use mlua::chunk::ChunkMode;
#[cfg(feature = "lua")]
use mlua::{Function, Lua, MultiValue, Table, VmState};

/// The Lua engine binding, for profiles built outside this crate.
#[cfg(feature = "lua")]
pub use mlua;
pub use value::Value;
#[cfg(not(feature = "lua"))]
mod off;
#[cfg(not(feature = "lua"))]
pub use off::{Api, Common, Script};

/// The largest chunk (main script or module), in bytes.
pub const MAX_SOURCE: usize = 262_144;
/// The largest string the guarded functions build, in bytes.
pub const MAX_STRING: usize = 1_048_576;
/// The longest pattern, in bytes.
pub const MAX_PATTERN: usize = 32;
/// The longest subject a pattern may run on, in bytes.
pub const MAX_SUBJECT: usize = 2048;
/// The highest pattern cost allowed.
pub const MAX_PATTERN_COST: f64 = 10_000_000.0;
/// The most timers a script may have active at once.
pub const MAX_TIMERS: usize = 8;
/// The shortest timer interval, in milliseconds.
pub const MIN_TIMER_MS: f64 = 10.0;
/// The longest `print` line a host keeps, in bytes; longer ones are cut.
pub const MAX_PRINT_LINE: usize = 1024;
/// `print` lines a script may record per second of host time; more are dropped.
pub const MAX_PRINTS_PER_SECOND: u32 = 100;
/// Timer firings one [`Script::advance_to`] runs; the rest wait for the next.
pub const MAX_FIRINGS_PER_ADVANCE: usize = 1000;
/// The window overruns are counted in, in milliseconds of host time.
pub const OVERRUN_WINDOW_MS: u64 = 60_000;
/// How many overruns within the window disable a script.
pub const OVERRUNS_TO_DISABLE: usize = 3;

/// The approximate limits. The spec's margins: a call must be able to run
/// 5 000 loop iterations and must stop before 10 000 000; a script must be
/// able to run 50 000 a second and is over its second before 100 000 000;
/// a script must be able to hold 1 MiB and must stop before 16 MiB.
///
/// The budgets count work (instructions), so a script gets the same room on
/// a busy or slow machine as on a quiet one. Wall-clock time is only a
/// backstop against a script that holds its thread far longer than any
/// healthy one does: work inside library functions is not fully counted.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Instruction budget per call, in Luau interrupts (one per loop
    /// iteration and function call).
    pub instructions: u64,
    /// Instructions a script may run per second of host time, across all
    /// its calls; more is an overrun. `None` turns the check off.
    pub instructions_per_second: Option<u64>,
    /// Memory cap for the whole script state, in bytes.
    pub memory: usize,
    /// The backstop: wall-clock time a script's calls may take per second of
    /// host time; more is an overrun. A load's calls don't count toward it:
    /// `load_time` bounds them. `None` turns it off (the conformance vectors
    /// run on host time only, so they leave it off).
    pub wall_per_second: Option<Duration>,
    /// The backstop: wall-clock time one call may take before it ends as
    /// `budget`, checked inside the call. `None` turns it off (the vectors
    /// run on host time only).
    pub call_time: Option<Duration>,
    /// The backstop for a load's calls in place of `call_time`: the main
    /// chunk, the load hook and the after-load call, when the script is
    /// loaded or reloaded. Each of the three has it separately. A load does
    /// more one-off work than a call, so a host may give it longer; its
    /// calls' time doesn't count toward `wall_per_second` either. A call
    /// past it ends as `budget`, as one past `call_time` does: a main chunk
    /// that does fails the load, and a hook that does is an overrun.
    /// `None`: the same as `call_time`.
    pub load_time: Option<Duration>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            instructions: 100_000,
            instructions_per_second: Some(1_000_000),
            memory: 8 << 20,
            wall_per_second: Some(Duration::from_millis(200)),
            call_time: Some(Duration::from_millis(50)),
            load_time: None,
        }
    }
}

/// How a call failed, as the spec names the outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorClass {
    /// The source did not compile.
    Syntax,
    /// The main chunk is over [`MAX_SOURCE`].
    SourceTooLarge,
    /// An error the script raised or caused and did not catch.
    Runtime,
    /// A string, pattern, timer or API limit was hit and not caught.
    Limit,
    /// The instruction budget ran out (or the CPU time, when measured).
    Budget,
    /// The memory cap was hit.
    Memory,
    /// The script is not running, so nothing was called.
    Disabled,
}

impl ErrorClass {
    /// The spec's name for the outcome.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Syntax => "syntax",
            Self::SourceTooLarge => "source_too_large",
            Self::Runtime => "runtime",
            Self::Limit => "limit",
            Self::Budget => "budget",
            Self::Memory => "memory",
            Self::Disabled => "disabled",
        }
    }

    /// Whether this outcome counts towards disabling the script.
    pub fn is_overrun(self) -> bool {
        matches!(self, Self::Budget | Self::Memory)
    }
}

impl fmt::Display for ErrorClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A failed call: its class and a message for the script log.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The outcome.
    pub class: ErrorClass,
    /// What went wrong, for the author.
    pub message: String,
}

/// Which drawing context a draw came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// `on_draw_hud`, in screen pixels.
    Hud,
    /// `on_draw_world`, in world pixels.
    World,
    /// `on_draw_under` (API 2), in world pixels like [`Layer::World`], drawn
    /// after the map and before ships, shots, items and name labels.
    Under,
}

impl Layer {
    /// Whether the layer is in world pixels: [`Layer::World`] and
    /// [`Layer::Under`].
    pub fn is_world(self) -> bool {
        matches!(self, Layer::World | Layer::Under)
    }

    /// The layer's name, as `oss.burst` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Layer::Hud => "hud",
            Layer::World => "world",
            Layer::Under => "under",
        }
    }
}

/// A colour a pack names: one of the game's text colours, drawn in the
/// client's own palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// Ordinary text.
    White,
    /// Your team.
    Yellow,
    /// Good news, arena messages.
    Green,
    /// Other teams.
    Blue,
    /// Warnings.
    Red,
}

impl Color {
    /// Every colour, by its name.
    pub const NAMES: [(&'static str, Color); 5] = [
        ("white", Color::White),
        ("yellow", Color::Yellow),
        ("green", Color::Green),
        ("blue", Color::Blue),
        ("red", Color::Red),
    ];

    /// The colour's name in the API.
    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(_, c)| *c == self)
            .map_or("white", |(n, _)| n)
    }
}

/// Where `x` is on a line of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// `x` is the left edge.
    Left,
    /// `x` is the centre.
    Center,
    /// `x` is the right edge.
    Right,
}

impl Align {
    /// The alignment's name in the API.
    pub fn name(self) -> &'static str {
        match self {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        }
    }
}

/// One drawing call. Options a pack did not give are `None`; the host
/// applies the defaults (white, left, an outline).
#[derive(Clone, Debug, PartialEq)]
pub enum DrawOp {
    /// `ui.panel`.
    Panel {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        title: Option<String>,
    },
    /// `ui.text`.
    Text {
        x: f64,
        y: f64,
        text: String,
        color: Option<Color>,
        align: Option<Align>,
    },
    /// `ui.button`.
    Button {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        label: String,
        id: Option<String>,
    },
    /// `ui.image`.
    Image {
        asset: String,
        x: f64,
        y: f64,
        w: Option<f64>,
        h: Option<f64>,
    },
    /// `ui.rect`: an outline one unit wide inside it, or filled.
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        color: Option<Color>,
        fill: Option<bool>,
    },
    /// `ui.line`: one unit wide.
    Line {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        color: Option<Color>,
    },
    /// API 2: one of `ui.window`, `ui.toggle`, `ui.slider`, `ui.input` and
    /// `ui.list` ([`widgets`]), on the HUD.
    Widget(Box<widgets::Widget>),
}

/// Something a call asked the host to do, in order.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Effect {
    /// `print`: a line for the script log.
    Print(String),
    /// `oss.send`: a `DATA` payload, stamped with the pack's own index.
    Send { pack_idx: u16, payload: Vec<u8> },
    /// `oss.sound`: play one of the pack's sounds. `opts` holds an API 2
    /// pack's pitch and key (the defaults when it gave none); an API 1
    /// pack's sounds have none.
    Sound {
        asset: String,
        volume: f64,
        pos: Option<(f64, f64)>,
        opts: Option<Box<sound::Options>>,
    },
    /// `oss.stop_sound` (API 2): stop the pack's sound with this key, if it
    /// is still playing.
    StopSound(String),
    /// `oss.music` (API 2): the pack's music track changes.
    Music(Box<sound::Music>),
    /// A drawing call. `style` holds an API 2 pack's options for it (empty
    /// when it gave none); an API 1 pack's draws have none.
    Draw {
        layer: Layer,
        op: DrawOp,
        style: Option<Box<graphics::Style>>,
    },
    /// `ui.item_row` (API 2, the HUD, lua-client-api 0.20.0): a row for the
    /// client's item column, with what the call returned. A call that
    /// returned `nil` is here too: it draws nothing, but the client places
    /// it again in every frame ([`item_rows::item_rows`]).
    ItemRow(Box<item_rows::Row>),
    /// `oss.burst` (API 2): particles for the client to run.
    Burst(Box<graphics::Burst>),
    /// `oss.chat_input`: put this text in the player's chat line, unsent.
    ChatInput(String),
    /// `oss.action` (lua-client-api 0.19.0) declared or updated an action;
    /// `key` is the key it is bound to after the call.
    Action {
        id: String,
        label: String,
        group: Option<String>,
        key: Option<String>,
    },
    /// `oss.remove_action` removed a declared action.
    RemoveAction(String),
    /// `oss.capture_keys`: the pack now holds the keys that type, and with
    /// `edit` Enter, Delete and the arrows too (lua-client-api 0.17.0): taken,
    /// widened or narrowed.
    CaptureKeys {
        /// An editing capture.
        edit: bool,
    },
    /// The pack's key capture ended (`oss.release_keys`, `oss.chat_input`, or
    /// the client ended it).
    ReleaseKeys,
    /// `oss.configure`: ask the zone to change the pack's settings in this
    /// arena, against the settings held at revision `base`. A key maps to its
    /// new value, or `None` to delete it. The host sends the request and
    /// later answers it with `Script::configured`.
    Configure {
        base: u32,
        changes: std::collections::BTreeMap<String, Option<Vec<u8>>>,
    },
    /// An effect of the profile's own, pushed through [`Host::effect`]: an
    /// index into a list the profile keeps. It keeps the profile's effects in
    /// order with `print` and the other effects of the call. Client packs
    /// never produce it.
    Host(u64),
}

/// Why the client ended a pack's key capture: the `reason` of the
/// `release` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// The player pressed Esc.
    Esc,
    /// Four seconds passed with no captured key.
    Idle,
    /// The client took the keys back: the player left the arena, a client
    /// menu opened, the pack is stopping.
    Client,
    /// The player pressed a key that types and is not captured (Space, a
    /// punctuation mark): it goes on to the chat line.
    Typing,
}

impl Release {
    /// The name the event carries.
    pub fn as_str(self) -> &'static str {
        match self {
            Release::Esc => "esc",
            Release::Idle => "idle",
            Release::Client => "client",
            Release::Typing => "typing",
        }
    }

    /// The reason by name (the conformance vectors' `release` step).
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Release::Esc,
            Release::Idle,
            Release::Client,
            Release::Typing,
        ]
        .into_iter()
        .find(|r| r.as_str() == name)
    }
}

/// What one step did.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    /// The call's return values, or how it failed.
    pub result: Result<Vec<Value>, Failure>,
    /// What the code asked the host to do, in order. Kept even when the call
    /// failed, for the script log; a host decides what to act on.
    pub effects: Vec<Effect>,
}

impl Outcome {
    pub(crate) fn values(values: Vec<Value>) -> Self {
        Self {
            result: Ok(values),
            effects: Vec::new(),
        }
    }

    fn failed(class: ErrorClass, message: impl Into<String>) -> Self {
        Self {
            result: Err(Failure {
                class,
                message: message.into(),
            }),
            effects: Vec::new(),
        }
    }

    /// The failure's class, if the call failed.
    pub fn error(&self) -> Option<ErrorClass> {
        self.result.as_ref().err().map(|f| f.class)
    }
}

/// A limit error: an ordinary, catchable Lua error with the `limit` outcome.
#[derive(Debug)]
pub struct LimitError(pub String);

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "limit: {}", self.0)
    }
}

impl std::error::Error for LimitError {}

#[cfg(feature = "lua")]
/// A `limit` error to return from an API function.
pub fn limit(message: impl Into<String>) -> mlua::Error {
    mlua::Error::external(LimitError(message.into()))
}

#[cfg(feature = "lua")]
/// The two uncatchable outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Abort {
    /// The call ran its instruction budget.
    Budget,
    /// The call ran past its wall-clock time (the backstop), in ms.
    Late(u64),
    Memory,
}

#[cfg(feature = "lua")]
impl fmt::Display for Abort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Budget => f.write_str("instruction budget exceeded"),
            Self::Late(ms) => write!(f, "call took over {ms} ms of wall-clock time"),
            Self::Memory => f.write_str("memory cap exceeded"),
        }
    }
}

#[cfg(feature = "lua")]
impl std::error::Error for Abort {}

#[cfg(feature = "lua")]
impl Abort {
    fn error(self) -> mlua::Error {
        mlua::Error::external(self)
    }

    fn class(self) -> ErrorClass {
        match self {
            Self::Budget | Self::Late(_) => ErrorClass::Budget,
            Self::Memory => ErrorClass::Memory,
        }
    }
}

#[cfg(feature = "lua")]
fn classify(e: &mlua::Error) -> ErrorClass {
    match e {
        mlua::Error::SyntaxError { .. } => ErrorClass::Syntax,
        mlua::Error::MemoryError(_) => ErrorClass::Memory,
        mlua::Error::CallbackError { cause, .. } => classify(cause),
        mlua::Error::WithContext { cause, .. } => classify(cause),
        mlua::Error::ExternalError(x) => {
            if x.downcast_ref::<LimitError>().is_some() {
                ErrorClass::Limit
            } else if let Some(a) = x.downcast_ref::<Abort>() {
                a.class()
            } else {
                ErrorClass::Runtime
            }
        }
        _ => ErrorClass::Runtime,
    }
}

#[cfg(feature = "lua")]
/// Counts a call's instructions and remembers an uncatchable outcome until the
/// call ends.
struct Meter {
    used: Cell<u64>,
    limit: u64,
    abort: Cell<Option<Abort>>,
    started: Cell<Option<Instant>>,
    call_time: Option<Duration>,
    /// [`Limits::load_time`], or `call_time` where that is `None`.
    load_time: Option<Duration>,
    /// Whether the calls are a load's (main chunk, load hook, after-load),
    /// which have `load_time` in place of `call_time`.
    loading: Cell<bool>,
}

#[cfg(feature = "lua")]
impl Meter {
    fn start(&self) {
        self.used.set(0);
        self.abort.set(None);
        self.started.set(Some(Instant::now()));
    }

    /// The call's wall-clock limit in ms, if it has run past it. Checked
    /// every 256 interrupts, so the clock is read rarely.
    fn late(&self, used: u64) -> Option<u64> {
        if !used.is_multiple_of(256) {
            return None;
        }
        let max = if self.loading.get() {
            self.load_time
        } else {
            self.call_time
        };
        match (max, self.started.get()) {
            (Some(max), Some(t)) if t.elapsed() > max => {
                Some(u64::try_from(max.as_millis()).unwrap_or(u64::MAX))
            }
            _ => None,
        }
    }

    fn mark(&self, a: Abort) -> mlua::Error {
        if self.abort.get().is_none() {
            self.abort.set(Some(a));
        }
        a.error()
    }
}

#[cfg(feature = "lua")]
/// What one call cost.
#[derive(Clone, Copy)]
struct Cost {
    wall: Duration,
    instructions: u64,
}

#[cfg(feature = "lua")]
/// One second of host time's cost, for the per-second budget and backstop.
#[derive(Default)]
struct Second {
    second: u64,
    wall: Duration,
    instructions: u64,
    /// Whether this second already counted as an overrun.
    over: bool,
}

#[cfg(feature = "lua")]
struct Timer {
    id: u64,
    due: u64,
    interval: Option<u64>,
    seq: u64,
}

#[cfg(feature = "lua")]
#[derive(Default)]
struct Timers {
    list: Vec<Timer>,
    next_id: u64,
    next_seq: u64,
}

#[cfg(feature = "lua")]
/// State a script's state shares with the functions it calls back into.
struct Shared {
    now: Cell<u64>,
    effects: RefCell<Vec<Effect>>,
    meter: Meter,
    timers: RefCell<Timers>,
    loading: RefCell<Vec<String>>,
    files: Rc<BTreeMap<String, Vec<u8>>>,
    memory_limit: usize,
    /// Host second and lines printed in it, for the print cap.
    prints: Cell<(u64, u32)>,
}

#[cfg(feature = "lua")]
/// What an API function may use of its host: the time and the effect list.
#[derive(Clone)]
pub struct Host(Rc<Shared>);

#[cfg(feature = "lua")]
impl Host {
    /// Host time, in milliseconds.
    pub fn now_ms(&self) -> u64 {
        self.0.now.get()
    }

    /// Records an effect of the current call.
    pub fn effect(&self, e: Effect) {
        self.0.effects.borrow_mut().push(e);
    }

    /// Whether the pack has a file at `path`.
    pub fn has_file(&self, path: &str) -> bool {
        self.0.files.contains_key(path)
    }
}

#[cfg(feature = "lua")]
/// The functions a kind of script gets on top of the sandbox: a profile.
pub trait Api: 'static {
    /// Adds the API's globals to a fresh script's environment.
    fn install(&self, lua: &Lua, env: &Table, host: &Host) -> mlua::Result<()>;

    /// The hook called after the main chunk, if any.
    fn load_hook(&self) -> Option<&'static str> {
        None
    }

    /// The hook called before the script stops or is replaced, if any.
    fn unload_hook(&self) -> Option<&'static str> {
        None
    }

    /// Called when a reload is about to run the new version's main chunk.
    fn reloading(&self) {}

    /// Called when the new version's main chunk failed: the old version
    /// keeps running.
    fn reload_failed(&self) {}

    /// Called when the new version's main chunk ran, before the old
    /// version's unload hook.
    fn reload_started(&self) {}

    /// Called when a reload has replaced the running version.
    fn reloaded(&self) {}

    /// A hook called with these arguments after the load hook, on load and
    /// on reload, if any: the client's `on_arena_enter` for a pack that
    /// starts inside an arena.
    fn after_load(&self) -> Option<(&'static str, Vec<Value>)> {
        None
    }
}

#[cfg(feature = "lua")]
/// The `common` profile: the sandbox and nothing else.
#[derive(Clone, Copy, Debug, Default)]
pub struct Common;

#[cfg(feature = "lua")]
impl Api for Common {
    fn install(&self, _: &Lua, _: &Table, _: &Host) -> mlua::Result<()> {
        Ok(())
    }
}

#[cfg(feature = "lua")]
/// One Lua state: a version of a script.
struct State {
    lua: Lua,
    shared: Rc<Shared>,
    timer_fns: Table,
}

#[cfg(feature = "lua")]
impl State {
    fn new(
        api: &dyn Api,
        files: Rc<BTreeMap<String, Vec<u8>>>,
        limits: &Limits,
        now: u64,
    ) -> mlua::Result<Self> {
        let lua = Lua::new();
        let shared = Rc::new(Shared {
            now: Cell::new(now),
            effects: RefCell::new(Vec::new()),
            meter: Meter {
                used: Cell::new(0),
                limit: limits.instructions,
                abort: Cell::new(None),
                started: Cell::new(None),
                call_time: limits.call_time,
                load_time: limits.load_time.or(limits.call_time),
                loading: Cell::new(false),
            },
            timers: RefCell::new(Timers {
                next_id: 1,
                ..Default::default()
            }),
            loading: RefCell::new(Vec::new()),
            files,
            memory_limit: limits.memory,
            prints: Cell::new((u64::MAX, 0)),
        });
        let s = shared.clone();
        lua.set_interrupt(move |_| {
            let m = &s.meter;
            if let Some(a) = m.abort.get() {
                return Err(a.error());
            }
            let used = m.used.get() + 1;
            m.used.set(used);
            if used > m.limit {
                return Err(m.mark(Abort::Budget));
            }
            if let Some(max) = m.late(used) {
                return Err(m.mark(Abort::Late(max)));
            }
            Ok(VmState::Continue)
        });
        let env = lua.create_table()?;
        let timer_fns = lua.create_table()?;
        build_env(&lua, &env, &shared, &timer_fns)?;
        api.install(&lua, &env, &Host(shared.clone()))?;
        lua.set_globals(env)?;
        lua.gc_collect()?;
        lua.set_memory_limit(limits.memory)?;
        Ok(Self {
            lua,
            shared,
            timer_fns,
        })
    }

    fn compile(&self, source: &[u8], name: &str) -> mlua::Result<Function> {
        if source.first() == Some(&0x1B) {
            return Err(mlua::Error::SyntaxError {
                message: format!("{name}: precompiled chunks are not accepted"),
                incomplete_input: false,
            });
        }
        self.lua
            .load(source)
            .set_name(format!("={name}"))
            .set_mode(ChunkMode::Text)
            .into_function()
    }

    fn function(&self, name: &str) -> Option<Function> {
        self.lua.globals().raw_get::<Function>(name).ok()
    }

    /// Runs one call: resets the meter, runs `f`, and classifies the result.
    /// Also returns the call's wall-clock time and the instructions it ran.
    fn run(&self, f: impl FnOnce(&Lua) -> mlua::Result<MultiValue>) -> (Outcome, Cost) {
        self.shared.meter.start();
        self.shared.effects.borrow_mut().clear();
        let started = Instant::now();
        let res = f(&self.lua);
        let cost = Cost {
            wall: started.elapsed(),
            instructions: self.shared.meter.used.get(),
        };
        let abort = self.shared.meter.abort.get();
        self.shared.meter.abort.set(None);
        let result = match (res, abort) {
            (_, Some(a)) => Err(Failure {
                class: a.class(),
                message: a.to_string(),
            }),
            (Ok(v), None) => Ok(Value::from_multi(&v)),
            (Err(e), None) => Err(Failure {
                class: classify(&e),
                message: e.to_string(),
            }),
        };
        if matches!(&result, Err(f) if f.class == ErrorClass::Memory) {
            let _ = self.lua.gc_collect();
        }
        let effects = std::mem::take(&mut *self.shared.effects.borrow_mut());
        (Outcome { result, effects }, cost)
    }
}

#[cfg(feature = "lua")]
/// Fills a script's environment with the sandbox globals.
fn build_env(lua: &Lua, env: &Table, shared: &Rc<Shared>, timer_fns: &Table) -> mlua::Result<()> {
    let g = lua.globals();
    for name in [
        "assert", "error", "ipairs", "next", "pairs", "select", "tonumber", "tostring", "type",
    ] {
        env.raw_set(name, g.raw_get::<mlua::Value>(name)?)?;
    }

    // pcall, xpcall and setmetatable are wrapped in Lua, so error values pass
    // through unchanged; `check` re-raises an uncatchable outcome.
    let s = shared.clone();
    let check = lua.create_function(move |lua, e: mlua::Value| {
        let m = &s.meter;
        if let Some(a) = m.abort.get() {
            return Err(a.error());
        }
        let class = match &e {
            // Luau's own message for a failed allocation; a script raising the
            // same text while far from the cap is an ordinary error.
            mlua::Value::String(e)
                if e.as_bytes() == b"not enough memory"
                    && lua.used_memory() >= s.memory_limit / 2 =>
            {
                Some(Abort::Memory)
            }
            mlua::Value::Error(err) => match classify(err) {
                ErrorClass::Memory => Some(Abort::Memory),
                ErrorClass::Budget => Some(Abort::Budget),
                _ => None,
            },
            _ => None,
        };
        match class {
            Some(a) => Err(m.mark(a)),
            None => Ok(()),
        }
    })?;
    let wrappers: (Function, Function, Function) = lua
        .load(
            r#"
local rpcall, rxpcall, rsetmetatable, rawget, rtype, rerror, check = ...
local function pass(ok, ...)
  if not ok then check((...)) end
  return ok, ...
end
local function pcall_(f, ...)
  return pass(rpcall(f, ...))
end
local function xpcall_(f, h, ...)
  if rtype(h) ~= 'function' then rerror("bad argument #2 to 'xpcall' (function expected)", 2) end
  return pass(rxpcall(f, function(e) check(e) return h(e) end, ...))
end
local function setmetatable_(t, mt)
  if rtype(mt) == 'table' and (rawget(mt, '__gc') ~= nil or rawget(mt, '__mode') ~= nil) then
    rerror('setmetatable: __gc and __mode are not allowed', 2)
  end
  return rsetmetatable(t, mt)
end
return pcall_, xpcall_, setmetatable_
"#,
        )
        .set_name("=sandbox")
        .call((
            g.raw_get::<Function>("pcall")?,
            g.raw_get::<Function>("xpcall")?,
            g.raw_get::<Function>("setmetatable")?,
            g.raw_get::<Function>("rawget")?,
            g.raw_get::<Function>("type")?,
            g.raw_get::<Function>("error")?,
            check,
        ))?;
    env.raw_set("pcall", wrappers.0)?;
    env.raw_set("xpcall", wrappers.1)?;
    env.raw_set("setmetatable", wrappers.2)?;

    // print records a line instead of writing anywhere.
    let s = shared.clone();
    let tostring: Function = g.raw_get("tostring")?;
    env.raw_set(
        "print",
        lua.create_function(move |_, args: MultiValue| {
            // A host keeps these lines, outside the script's memory cap, so
            // they are capped here: lines per second of host time, and bytes
            // per line. Lines over the cap are dropped.
            let second = s.now.get() / 1000;
            let (at, count) = s.prints.get();
            let count = if at == second { count } else { 0 };
            if count >= MAX_PRINTS_PER_SECOND {
                return Ok(());
            }
            s.prints.set((second, count + 1));
            let mut line = String::new();
            for (i, a) in args.into_iter().enumerate() {
                if i > 0 {
                    line.push('\t');
                }
                let part: mlua::LuaString = tostring.call(a)?;
                line.push_str(&part.to_string_lossy());
                if line.len() > MAX_PRINT_LINE {
                    break;
                }
            }
            s.effects
                .borrow_mut()
                .push(Effect::Print(truncate(line, MAX_PRINT_LINE)));
            Ok(())
        })?,
    )?;

    // string: the script's own copy of the guarded functions, and a second
    // copy behind the string metatable that only the host holds.
    let orig_string: Table = g.raw_get("string")?;
    let functions = guards::string_functions(lua, &orig_string)?;
    let string = lua.create_table()?;
    let methods = lua.create_table()?;
    for (name, f) in &functions {
        string.raw_set(*name, f.clone())?;
        methods.raw_set(*name, f.clone())?;
    }
    env.raw_set("string", string)?;
    let getmetatable: Function = g.raw_get("getmetatable")?;
    let string_mt: Table = getmetatable.call("")?;
    string_mt.raw_set("__index", methods)?;

    let orig_table: Table = g.raw_get("table")?;
    let table = lua.create_table()?;
    for name in ["insert", "remove", "sort", "unpack"] {
        table.raw_set(name, orig_table.raw_get::<Function>(name)?)?;
    }
    table.raw_set(
        "concat",
        guards::concat(lua, orig_table.raw_get("concat")?)?,
    )?;
    env.raw_set("table", table)?;

    let orig_math: Table = g.raw_get("math")?;
    let seed = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
        .unwrap_or(0);
    orig_math
        .raw_get::<Function>("randomseed")?
        .call::<()>(seed)?;
    let math = lua.create_table()?;
    for name in [
        "abs", "acos", "asin", "atan", "ceil", "cos", "exp", "floor", "fmod", "huge", "log", "max",
        "min", "pi", "random", "sin", "sqrt", "tan",
    ] {
        math.raw_set(name, orig_math.raw_get::<mlua::Value>(name)?)?;
    }
    env.raw_set("math", math)?;

    env.raw_set("timer", timer_table(lua, shared, timer_fns)?)?;
    env.raw_set("require", require_fn(lua, shared)?)?;
    env.raw_set("_G", env.clone())?;
    Ok(())
}

#[cfg(feature = "lua")]
fn timer_table(lua: &Lua, shared: &Rc<Shared>, timer_fns: &Table) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    let schedule = |repeat: bool| {
        let s = shared.clone();
        let fns = timer_fns.clone();
        lua.create_function(move |_, (ms, f): (mlua::Value, mlua::Value)| {
            let ms = match ms {
                mlua::Value::Integer(i) => i as f64,
                mlua::Value::Number(n) => n,
                _ => return Err(mlua::Error::runtime("timer: ms must be a number")),
            };
            let mlua::Value::Function(f) = f else {
                return Err(mlua::Error::runtime("timer: a function is needed"));
            };
            if ms.is_nan() || ms < MIN_TIMER_MS {
                return Err(limit(format!("timer: interval under {MIN_TIMER_MS} ms")));
            }
            let mut timers = s.timers.borrow_mut();
            if timers.list.len() >= MAX_TIMERS {
                return Err(limit(format!("timer: more than {MAX_TIMERS} active")));
            }
            let ms = ms.min(u32::MAX as f64) as u64;
            let id = timers.next_id;
            timers.next_id += 1;
            let seq = timers.next_seq;
            timers.next_seq += 1;
            timers.list.push(Timer {
                id,
                due: s.now.get() + ms,
                interval: repeat.then_some(ms),
                seq,
            });
            drop(timers);
            fns.raw_set(id, f)?;
            Ok(id)
        })
    };
    t.raw_set("after", schedule(false)?)?;
    t.raw_set("every", schedule(true)?)?;
    let s = shared.clone();
    let fns = timer_fns.clone();
    t.raw_set(
        "cancel",
        lua.create_function(move |_, id: mlua::Value| {
            let id = match id {
                mlua::Value::Integer(i) => i as f64,
                mlua::Value::Number(n) => n,
                _ => return Ok(false),
            };
            let mut timers = s.timers.borrow_mut();
            let Some(pos) = timers.list.iter().position(|t| t.id as f64 == id) else {
                return Ok(false);
            };
            let t = timers.list.remove(pos);
            drop(timers);
            fns.raw_set(t.id, mlua::Value::Nil)?;
            Ok(true)
        })?,
    )?;
    Ok(t)
}

#[cfg(feature = "lua")]
/// Whether `name` is a module name: lower-case letters, digits and `_`,
/// separated by single dots.
fn module_name_ok(name: &[u8]) -> bool {
    !name.is_empty()
        && name.split(|&c| c == b'.').all(|part| {
            !part.is_empty()
                && part
                    .iter()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
        })
}

#[cfg(feature = "lua")]
fn require_fn(lua: &Lua, shared: &Rc<Shared>) -> mlua::Result<Function> {
    let loaded = lua.create_table()?;
    let s = shared.clone();
    lua.create_function(move |lua, name: mlua::Value| {
        let mlua::Value::String(name) = name else {
            return Err(mlua::Error::runtime("require: the name must be a string"));
        };
        let name = name.as_bytes().to_vec();
        if !module_name_ok(&name) {
            return Err(mlua::Error::runtime(format!(
                "require: bad module name '{}'",
                String::from_utf8_lossy(&name)
            )));
        }
        let name = String::from_utf8(name)
            .map_err(|_| mlua::Error::runtime("require: bad module name"))?;
        let cached: mlua::Value = loaded.raw_get(name.as_str())?;
        if !cached.is_nil() {
            return Ok(cached);
        }
        if s.loading.borrow().contains(&name) {
            return Err(mlua::Error::runtime(format!(
                "require: '{name}' requires itself while loading"
            )));
        }
        let path = format!("scripts/{}.lua", name.replace('.', "/"));
        let Some(source) = s.files.get(&path) else {
            return Err(mlua::Error::runtime(format!("require: no module '{name}'")));
        };
        if source.len() > MAX_SOURCE {
            return Err(limit(format!(
                "require: '{name}' is over {MAX_SOURCE} bytes"
            )));
        }
        if source.first() == Some(&0x1B) {
            return Err(mlua::Error::runtime(format!(
                "require: '{name}' is precompiled"
            )));
        }
        let f = match lua
            .load(source.as_slice())
            .set_name(format!("={path}"))
            .set_mode(ChunkMode::Text)
            .into_function()
        {
            Ok(f) => f,
            Err(mlua::Error::SyntaxError { message, .. }) => {
                return Err(mlua::Error::runtime(format!("require: {message}")));
            }
            Err(e) => return Err(e),
        };
        s.loading.borrow_mut().push(name.clone());
        let result = f.call::<MultiValue>(());
        s.loading.borrow_mut().retain(|n| *n != name);
        let value = result?.into_iter().next().unwrap_or(mlua::Value::Nil);
        let value = if value.is_nil() {
            mlua::Value::Boolean(true)
        } else {
            value
        };
        loaded.raw_set(name.as_str(), value.clone())?;
        Ok(value)
    })
}

#[cfg(feature = "lua")]
/// A script: its running version, its overrun record, and whether it is
/// disabled.
pub struct Script<A: Api> {
    api: A,
    limits: Limits,
    files: Rc<BTreeMap<String, Vec<u8>>>,
    state: Option<State>,
    disabled: Option<Failure>,
    overruns: VecDeque<u64>,
    second: Second,
    /// All the wall-clock time the script's calls took, for
    /// [`Script::cpu_time`].
    cpu_total: Duration,
    /// All the instructions the script's calls ran, for
    /// [`Script::instructions`].
    instructions_total: u64,
}

#[cfg(feature = "lua")]
impl<A: Api> Script<A> {
    /// Loads a script: compiles and runs its main chunk, then the profile's
    /// load hook. `files` are the other files of the pack (path → bytes), for
    /// `require`. A script whose main chunk fails never runs: every later call
    /// is `disabled` until a successful [`reload`](Self::reload).
    pub fn load(
        api: A,
        source: &[u8],
        files: BTreeMap<String, Vec<u8>>,
        limits: Limits,
        now_ms: u64,
    ) -> (Self, Outcome) {
        let mut script = Self {
            api,
            limits,
            files: Rc::new(files),
            state: None,
            disabled: None,
            overruns: VecDeque::new(),
            second: Second::default(),
            cpu_total: Duration::ZERO,
            instructions_total: 0,
        };
        let outcome = match script.start(source, now_ms) {
            Ok((state, outcome)) => {
                script.state = Some(state);
                let load = script.run_hook(script.api.load_hook(), now_ms);
                let after = script.run_after_load(now_ms);
                script.loaded();
                merge(merge(outcome, load), after)
            }
            Err(outcome) => {
                script.disabled = outcome.result.clone().err();
                outcome
            }
        };
        (script, outcome)
    }

    /// Builds a new state and runs a main chunk in it.
    fn start(&mut self, source: &[u8], now: u64) -> Result<(State, Outcome), Outcome> {
        if source.len() > MAX_SOURCE {
            return Err(Outcome::failed(
                ErrorClass::SourceTooLarge,
                format!("the script is over {MAX_SOURCE} bytes"),
            ));
        }
        let state = State::new(&self.api, self.files.clone(), &self.limits, now)
            .map_err(|e| Outcome::failed(classify(&e), e.to_string()))?;
        let main = state
            .compile(source, "main")
            .map_err(|e| Outcome::failed(classify(&e), e.to_string()))?;
        // the load's calls (this, then the load hook and the after-load call,
        // until `loaded`) have the load's backstop
        state.shared.meter.loading.set(true);
        let (outcome, _) = state.run(|_| main.call::<MultiValue>(()));
        match outcome.result {
            Ok(_) => Ok((state, outcome)),
            Err(_) => Err(outcome),
        }
    }

    /// The profile.
    pub fn api(&self) -> &A {
        &self.api
    }

    /// Whether the script is running (loaded and not disabled).
    pub fn is_running(&self) -> bool {
        self.state.is_some() && self.disabled.is_none()
    }

    /// Why the script is not running, if it is not.
    pub fn disabled(&self) -> Option<&Failure> {
        self.disabled.as_ref()
    }

    /// All the wall-clock time the script's calls have taken since it was
    /// loaded: the time the backstop counts. For a host's tests and
    /// statistics; it changes nothing.
    pub fn cpu_time(&self) -> Duration {
        self.cpu_total
    }

    /// All the instructions the script's calls have run since it was
    /// loaded: what the per-second budget counts. For a host's tests and
    /// statistics; it changes nothing.
    pub fn instructions(&self) -> u64 {
        self.instructions_total
    }

    /// Whether the running script defines a global function `name`.
    pub fn has_function(&self, name: &str) -> bool {
        self.is_running()
            && self
                .state
                .as_ref()
                .is_some_and(|s| s.function(name).is_some())
    }

    /// Calls the global function `name` with plain arguments. A missing
    /// function whose name starts with `on_` is skipped (empty values).
    pub fn call(&mut self, name: &str, args: &[Value], now_ms: u64) -> Outcome {
        self.call_with(name, now_ms, |lua| {
            args.iter()
                .map(|a| a.to_lua(lua))
                .collect::<mlua::Result<Vec<_>>>()
                .map(MultiValue::from_vec)
        })
    }

    /// Calls the global function `name` with arguments built in the script's
    /// state (for API values such as a drawing context).
    pub fn call_with(
        &mut self,
        name: &str,
        now_ms: u64,
        args: impl FnOnce(&Lua) -> mlua::Result<MultiValue>,
    ) -> Outcome {
        let Some(state) = self.running() else {
            return self.not_running();
        };
        state.shared.now.set(now_ms);
        let Some(f) = state.function(name) else {
            if name.starts_with("on_") {
                return Outcome::values(Vec::new());
            }
            return Outcome::failed(ErrorClass::Runtime, format!("no function '{name}'"));
        };
        let (outcome, cost) = state.run(|lua| f.call::<MultiValue>(args(lua)?));
        self.account(&outcome, cost, now_ms);
        outcome
    }

    /// Whether a timer is due by `now_ms`, so that [`Script::advance_to`]
    /// would run one.
    pub fn timer_due(&self, now_ms: u64) -> bool {
        self.running().is_some_and(|s| {
            s.shared
                .timers
                .borrow()
                .list
                .iter()
                .any(|t| t.due <= now_ms)
        })
    }

    /// Calls a function that `pick` takes out of the script's state, such
    /// as a handler a profile stored when the script registered it, with the
    /// arguments `pick` builds. It is one call, like [`call_with`](Self::call_with):
    /// its own budget, overrun accounting, and `disabled` when the script is
    /// not running.
    pub fn call_function(
        &mut self,
        now_ms: u64,
        pick: impl FnOnce(&Lua) -> mlua::Result<(Function, MultiValue)>,
    ) -> Outcome {
        let Some(state) = self.running() else {
            return self.not_running();
        };
        state.shared.now.set(now_ms);
        let (outcome, cost) = state.run(|lua| {
            let (f, args) = pick(lua)?;
            f.call::<MultiValue>(args)
        });
        self.account(&outcome, cost, now_ms);
        outcome
    }

    fn running(&self) -> Option<&State> {
        if self.disabled.is_some() {
            None
        } else {
            self.state.as_ref()
        }
    }

    fn not_running(&self) -> Outcome {
        let why = self
            .disabled
            .as_ref()
            .map(|f| format!("disabled after {}: {}", f.class, f.message))
            .unwrap_or_else(|| "not loaded".into());
        Outcome::failed(ErrorClass::Disabled, why)
    }

    /// Ends the load: the state's later calls have `call_time` again.
    fn loaded(&self) {
        if let Some(state) = &self.state {
            state.shared.meter.loading.set(false);
        }
    }

    fn run_after_load(&mut self, now: u64) -> Outcome {
        match self.api.after_load() {
            Some((name, args)) if self.is_running() => self.call(name, &args, now),
            _ => Outcome::values(Vec::new()),
        }
    }

    fn run_hook(&mut self, hook: Option<&'static str>, now: u64) -> Outcome {
        match hook {
            Some(name) => self.call(name, &[], now),
            None => Outcome::values(Vec::new()),
        }
    }

    /// Records an overrun or CPU time, and disables the script on the third
    /// overrun in the window.
    fn account(&mut self, outcome: &Outcome, cost: Cost, now: u64) {
        // a load's calls have `load_time` in place of the per-second backstop
        let loading = self
            .state
            .as_ref()
            .is_some_and(|s| s.shared.meter.loading.get());
        self.cpu_total += cost.wall;
        self.instructions_total += cost.instructions;
        if let Some(class) = outcome.error()
            && class.is_overrun()
        {
            self.overrun(
                now,
                Failure {
                    class,
                    message: outcome
                        .result
                        .clone()
                        .err()
                        .map(|f| f.message)
                        .unwrap_or_default(),
                },
            );
        }
        // A new second starts the count again. A call reported at an
        // earlier time (a timer firing at its due time, behind a hook that
        // already ran later) counts toward the current second, so a
        // backlog cannot reset the count over and over.
        let second = now / 1000;
        if second > self.second.second {
            self.second = Second {
                second,
                ..Second::default()
            };
        }
        if !loading {
            self.second.wall += cost.wall;
        }
        self.second.instructions += cost.instructions;
        if self.second.over {
            return;
        }
        let why = match (
            self.limits.instructions_per_second,
            self.limits.wall_per_second,
        ) {
            (Some(cap), _) if self.second.instructions > cap => {
                format!("over {cap} instructions in one second")
            }
            (_, Some(cap)) if self.second.wall > cap => format!(
                "over {} ms of wall-clock time in one second",
                cap.as_millis()
            ),
            _ => return,
        };
        self.second.over = true;
        self.overrun(
            now,
            Failure {
                class: ErrorClass::Budget,
                message: why,
            },
        );
    }

    fn overrun(&mut self, now: u64, why: Failure) {
        while self
            .overruns
            .front()
            .is_some_and(|&t| now.saturating_sub(t) >= OVERRUN_WINDOW_MS)
        {
            self.overruns.pop_front();
        }
        self.overruns.push_back(now);
        if self.overruns.len() >= OVERRUNS_TO_DISABLE && self.disabled.is_none() {
            self.disabled = Some(why);
            if let Some(state) = &self.state {
                state.shared.timers.borrow_mut().list.clear();
                let _ = state.timer_fns.clear();
            }
        }
    }

    /// Moves host time to `now_ms`, firing due timers in order of due time,
    /// then of scheduling. Each firing is its own call; the outcome is the
    /// first error among them, or empty values. At most
    /// [`MAX_FIRINGS_PER_ADVANCE`] firings run; the rest stay due.
    pub fn advance_to(&mut self, now_ms: u64) -> Outcome {
        let mut effects = Vec::new();
        let mut first_error = None;
        let mut fired = 0;
        while let Some(state) = self.running() {
            if fired >= MAX_FIRINGS_PER_ADVANCE {
                break;
            }
            fired += 1;
            let next = {
                let mut timers = state.shared.timers.borrow_mut();
                let pick = timers
                    .list
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.due <= now_ms)
                    .min_by_key(|(_, t)| (t.due, t.seq))
                    .map(|(i, _)| i);
                pick.map(|i| {
                    let (id, due, interval) = (
                        timers.list[i].id,
                        timers.list[i].due,
                        timers.list[i].interval,
                    );
                    match interval {
                        Some(every) => {
                            let seq = timers.next_seq;
                            timers.next_seq += 1;
                            timers.list[i].due = due + every;
                            timers.list[i].seq = seq;
                        }
                        None => {
                            timers.list.remove(i);
                        }
                    }
                    (id, due, interval.is_none())
                })
            };
            let Some((id, due, once)) = next else { break };
            let f: Option<Function> = state.timer_fns.raw_get(id).ok();
            if once {
                let _ = state.timer_fns.raw_set(id, mlua::Value::Nil);
            }
            let Some(f) = f else { continue };
            state.shared.now.set(due);
            let (outcome, cost) = state.run(|_| f.call::<MultiValue>(()));
            self.account(&outcome, cost, due);
            effects.extend(outcome.effects);
            if first_error.is_none()
                && let Err(e) = outcome.result
            {
                first_error = Some(e);
            }
        }
        if let Some(state) = &self.state {
            state.shared.now.set(now_ms);
        }
        Outcome {
            result: first_error.map_or(Ok(Vec::new()), Err),
            effects,
        }
    }

    /// Reloads the script with new source. If the new main chunk fails, the
    /// old version keeps running. Otherwise the old version's unload hook
    /// runs, its timers go, the new version takes over with a clean overrun
    /// count, and its load hook runs. A reload of a disabled script starts it
    /// again.
    pub fn reload(&mut self, source: &[u8], now_ms: u64) -> Outcome {
        self.try_reload(source, None, now_ms)
            .unwrap_or_else(|failed| failed)
    }

    /// Like [`reload`](Self::reload), and with new pack files for `require`
    /// when `files` is given. Returns `Ok` when the new version took over
    /// (its load hook may still have failed) and `Err` when its main chunk
    /// failed and the old version, with its old files, keeps running.
    pub fn try_reload(
        &mut self,
        source: &[u8],
        files: Option<BTreeMap<String, Vec<u8>>>,
        now_ms: u64,
    ) -> Result<Outcome, Outcome> {
        let old_files = files.map(|f| std::mem::replace(&mut self.files, Rc::new(f)));
        self.api.reloading();
        let (state, outcome) = match self.start(source, now_ms) {
            Ok(started) => started,
            Err(outcome) => {
                if let Some(old) = old_files {
                    self.files = old;
                }
                self.api.reload_failed();
                return Err(outcome);
            }
        };
        self.api.reload_started();
        let unload = if self.is_running() {
            self.run_hook(self.api.unload_hook(), now_ms)
        } else {
            Outcome::values(Vec::new())
        };
        self.state = Some(state);
        self.disabled = None;
        self.overruns.clear();
        self.second = Second::default();
        self.api.reloaded();
        let load = self.run_hook(self.api.load_hook(), now_ms);
        let after = self.run_after_load(now_ms);
        self.loaded();
        Ok(merge(merge(merge(outcome, unload), load), after))
    }

    /// Stops the script: runs its unload hook and disables it.
    pub fn unload(&mut self, now_ms: u64) -> Outcome {
        let out = if self.is_running() {
            self.run_hook(self.api.unload_hook(), now_ms)
        } else {
            Outcome::values(Vec::new())
        };
        if self.disabled.is_none() {
            self.disabled = Some(Failure {
                class: ErrorClass::Disabled,
                message: "unloaded".into(),
            });
        }
        out
    }
}

/// Cuts `s` to at most `max` bytes, on a character boundary.
pub fn truncate(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

#[cfg(feature = "lua")]
/// Joins two outcomes: the first one's values, the first error, all effects.
pub(crate) fn merge(a: Outcome, b: Outcome) -> Outcome {
    let mut effects = a.effects;
    effects.extend(b.effects);
    let result = match (a.result, b.result) {
        (Err(e), _) => Err(e),
        (Ok(_), Err(e)) => Err(e),
        (Ok(v), Ok(_)) => Ok(v),
    };
    Outcome { result, effects }
}

#[cfg(feature = "lua")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_names() {
        assert!(module_name_ok(b"util"));
        assert!(module_name_ok(b"ui.menu_2"));
        for bad in [
            &b""[..],
            b"..util",
            b"ui/menu",
            b"Util",
            b"a..b",
            b"a.",
            b"a-b",
        ] {
            assert!(!module_name_ok(bad), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn wall_clock_overruns_disable_a_script() {
        let limits = Limits {
            wall_per_second: Some(Duration::ZERO),
            ..Limits::default()
        };
        let (mut s, load) = Script::load(
            Common,
            b"function f() local s = 0 for i = 1, 1000 do s = s + i end return s end",
            BTreeMap::new(),
            limits,
            0,
        );
        assert!(load.result.is_ok());
        // Each call is in a new second, and each second's time is over a zero cap.
        for t in [1000, 2000, 3000] {
            assert!(s.call("f", &[], t).result.is_ok());
        }
        assert_eq!(s.call("f", &[], 4000).error(), Some(ErrorClass::Disabled));
        assert_eq!(s.disabled().map(|f| f.class), Some(ErrorClass::Budget));
    }

    /// A main chunk that runs well past 256 interrupts, where the wall-clock
    /// backstop is first checked, and defines `f(n)`, a loop of `n`.
    const HEAVY_LOAD: &[u8] = b"local s = 0 for i = 1, 5000 do s = s + i end\n\
        function f(n) local t = 0 for i = 1, n do t = t + 1 end return t end";

    /// A backstop no call can stay under (passed at the first check) and
    /// one no call in a test reaches, so these tests don't depend on how
    /// fast the machine is.
    const NONE_STAYS_UNDER: Duration = Duration::ZERO;
    const NONE_REACHES: Duration = Duration::from_secs(60);

    #[test]
    fn a_load_has_its_own_backstop_and_later_calls_have_call_time() {
        let (mut s, load) = Script::load(
            Common,
            HEAVY_LOAD,
            BTreeMap::new(),
            Limits {
                wall_per_second: None,
                call_time: Some(NONE_STAYS_UNDER),
                load_time: Some(NONE_REACHES),
                ..Limits::default()
            },
            0,
        );
        assert!(load.result.is_ok(), "{load:?}");
        assert!(s.is_running());
        // a short call stays under 256 interrupts, so it is never checked
        assert!(s.call("f", &n(10.0), 1).result.is_ok());
        // a long one is, against call_time
        assert_eq!(s.call("f", &n(5000.0), 2).error(), Some(ErrorClass::Budget));
    }

    #[test]
    fn a_load_past_its_backstop_fails_and_disables_the_script() {
        let (s, load) = Script::load(
            Common,
            HEAVY_LOAD,
            BTreeMap::new(),
            Limits {
                wall_per_second: None,
                call_time: Some(NONE_REACHES),
                load_time: Some(NONE_STAYS_UNDER),
                ..Limits::default()
            },
            0,
        );
        assert_eq!(load.error(), Some(ErrorClass::Budget));
        assert!(!s.is_running());
        assert_eq!(s.disabled().map(|f| f.class), Some(ErrorClass::Budget));
    }

    /// Unset, a load's backstop is `call_time`, as before `load_time`.
    #[test]
    fn without_load_time_a_load_has_call_time() {
        let limits = |call_time| Limits {
            wall_per_second: None,
            call_time,
            ..Limits::default()
        };
        let (_, load) = Script::load(
            Common,
            HEAVY_LOAD,
            BTreeMap::new(),
            limits(Some(NONE_STAYS_UNDER)),
            0,
        );
        assert_eq!(load.error(), Some(ErrorClass::Budget));
        // and with no call_time, no backstop at all
        let (_, load) = Script::load(Common, HEAVY_LOAD, BTreeMap::new(), limits(None), 0);
        assert!(load.result.is_ok(), "{load:?}");
        assert_eq!(Limits::default().load_time, None);
    }

    /// The instruction budget is the real limit, for a load as for a call.
    #[test]
    fn a_load_is_held_to_the_instruction_budget() {
        let (_, load) = Script::load(
            Common,
            HEAVY_LOAD,
            BTreeMap::new(),
            Limits {
                instructions: 1000,
                wall_per_second: None,
                call_time: None,
                load_time: Some(NONE_REACHES),
                ..Limits::default()
            },
            0,
        );
        assert_eq!(load.error(), Some(ErrorClass::Budget));
    }

    #[test]
    fn a_reload_has_the_load_backstop_too() {
        let (mut s, load) = Script::load(
            Common,
            b"function f(n) return n end",
            BTreeMap::new(),
            Limits {
                wall_per_second: None,
                call_time: Some(NONE_STAYS_UNDER),
                load_time: Some(NONE_REACHES),
                ..Limits::default()
            },
            0,
        );
        assert!(load.result.is_ok(), "{load:?}");
        let reload = s.try_reload(HEAVY_LOAD, None, 1);
        assert!(reload.is_ok_and(|o| o.result.is_ok()));
        assert!(s.is_running());
        // after the reload, calls have call_time again
        assert_eq!(s.call("f", &n(5000.0), 2).error(), Some(ErrorClass::Budget));
    }

    /// A profile with a load hook and an after-load call, as a server's.
    struct Hooked;

    impl Api for Hooked {
        fn install(&self, _: &Lua, _: &Table, _: &Host) -> mlua::Result<()> {
            Ok(())
        }

        fn load_hook(&self) -> Option<&'static str> {
            Some("on_load")
        }

        fn after_load(&self) -> Option<(&'static str, Vec<Value>)> {
            Some(("on_after", Vec::new()))
        }
    }

    /// A light main chunk whose load hook and after-load call each run well
    /// past 256 interrupts, and `f(n)`, a loop of `n`.
    const HEAVY_HOOKS: &[u8] =
        b"function on_load() local s = 0 for i = 1, 5000 do s = s + i end end\n\
        function on_after() local s = 0 for i = 1, 5000 do s = s + i end end\n\
        function f(n) local t = 0 for i = 1, n do t = t + 1 end return t end";

    #[test]
    fn a_loads_hooks_have_the_load_backstop() {
        let limits = Limits {
            wall_per_second: None,
            call_time: Some(NONE_STAYS_UNDER),
            load_time: Some(NONE_REACHES),
            ..Limits::default()
        };
        let (mut s, load) = Script::load(Hooked, HEAVY_HOOKS, BTreeMap::new(), limits, 0);
        assert!(load.result.is_ok(), "{load:?}");
        assert!(s.overruns.is_empty(), "neither hook overran");
        let reload = s.try_reload(HEAVY_HOOKS, None, 1);
        assert!(
            reload.as_ref().is_ok_and(|o| o.result.is_ok()),
            "{reload:?}"
        );
        assert!(s.overruns.is_empty(), "neither hook overran on the reload");
        // later calls have call_time
        assert_eq!(s.call("f", &n(5000.0), 2).error(), Some(ErrorClass::Budget));
    }

    #[test]
    fn a_loads_calls_dont_count_toward_the_per_second_backstop() {
        let limits = Limits {
            wall_per_second: Some(NONE_STAYS_UNDER),
            call_time: None,
            load_time: Some(NONE_REACHES),
            ..Limits::default()
        };
        let (mut s, load) = Script::load(Hooked, HEAVY_HOOKS, BTreeMap::new(), limits, 0);
        assert!(load.result.is_ok(), "{load:?}");
        assert!(
            s.overruns.is_empty(),
            "the load's hooks counted toward second 0"
        );
        assert!(s.try_reload(HEAVY_HOOKS, None, 1).is_ok());
        assert!(
            s.overruns.is_empty(),
            "the reload's hooks counted toward second 0"
        );
        // a call after the load counts, in the same second
        assert!(s.call("f", &n(10.0), 2).result.is_ok());
        assert_eq!(s.overruns.len(), 1, "the call's time counted");
    }

    /// A script that loops `n` times a call.
    fn looper(limits: Limits) -> Script<Common> {
        let (s, load) = Script::load(
            Common,
            b"function f(n) local s = 0 for i = 1, n do s = s + 1 end return s end",
            BTreeMap::new(),
            limits,
            0,
        );
        assert!(load.result.is_ok());
        s
    }

    fn n(v: f64) -> [Value; 1] {
        [Value::Number(v)]
    }

    #[test]
    fn instruction_overruns_disable_a_script() {
        let mut s = looper(Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        });
        // 12 calls of 90 000 in each second: over 1 000 000, one overrun a
        // second however many calls go over it
        for second in 0..3 {
            for k in 0..12 {
                let r = s.call("f", &n(90_000.0), second * 1000 + k * 50);
                assert!(r.result.is_ok(), "second {second}, call {k}: {r:?}");
            }
        }
        assert_eq!(
            s.call("f", &n(1.0), 3000).error(),
            Some(ErrorClass::Disabled)
        );
        let why = s.disabled().unwrap();
        assert_eq!(why.class, ErrorClass::Budget);
        assert_eq!(why.message, "over 1000000 instructions in one second");
    }

    #[test]
    fn work_under_the_budget_is_never_an_overrun() {
        let mut s = looper(Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        });
        // 10 calls of 90 000 (900 000 a second) for a minute
        for second in 0..60 {
            for k in 0..10 {
                assert!(
                    s.call("f", &n(90_000.0), second * 1000 + k * 100)
                        .result
                        .is_ok()
                );
            }
        }
        assert!(s.is_running());
        assert!(s.instructions() >= 60 * 900_000);
    }

    /// Runs `f` while twice as many threads as the machine has cores spin.
    fn on_a_busy_machine<T>(f: impl FnOnce() -> T) -> T {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = Arc::new(AtomicBool::new(false));
        let busy = std::thread::available_parallelism().map_or(4, |n| n.get()) * 2;
        let hogs: Vec<_> = (0..busy)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut x = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
                    }
                })
            })
            .collect();
        let out = f();
        stop.store(true, Ordering::Relaxed);
        for h in hogs {
            h.join().unwrap();
        }
        out
    }

    /// The per-second budget counts work, so a busy machine changes nothing
    /// about it: the same calls are charged the same instructions with the
    /// CPU oversubscribed as on a quiet machine, and 400 000 a second is
    /// never an overrun.
    ///
    /// Only the budget is on here. The wall-clock backstops (50 ms a call,
    /// 200 ms a second) can stop a script on a badly oversubscribed machine
    /// by design: they measure time, and a call waiting for a CPU takes
    /// longer. They are tested on their own (`a_call_past_its_wall_clock_*`,
    /// `wall_clock_overruns_*`, `native_heavy_work_*`).
    #[test]
    fn a_busy_machine_does_not_change_the_budget() {
        let limits = Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        };
        let run = || {
            let mut s = looper(limits.clone());
            for second in 0..10 {
                for k in 0..10 {
                    let r = s.call("f", &n(40_000.0), second * 1000 + k * 100);
                    assert!(r.result.is_ok(), "second {second}, call {k}: {r:?}");
                }
            }
            assert!(s.is_running());
            assert!(s.overruns.is_empty());
            s.instructions()
        };
        let quiet = run();
        let busy = on_a_busy_machine(run);
        assert_eq!(busy, quiet, "the same work is charged the same");
    }

    /// The two ways a call ends as `budget` say which limit it hit.
    #[test]
    fn a_stopped_call_says_which_limit_it_hit() {
        let mut s = looper(Limits {
            call_time: None,
            ..Limits::default()
        });
        let r = s.call("f", &n(1e12), 0);
        assert_eq!(r.error(), Some(ErrorClass::Budget));
        assert_eq!(r.result.unwrap_err().message, "instruction budget exceeded");

        let mut s = looper(Limits {
            instructions: u64::MAX,
            call_time: Some(Duration::from_millis(5)),
            wall_per_second: None,
            ..Limits::default()
        });
        let r = s.call("f", &n(1e12), 0);
        assert_eq!(r.error(), Some(ErrorClass::Budget));
        assert_eq!(
            r.result.unwrap_err().message,
            "call took over 5 ms of wall-clock time"
        );
        // still an overrun, and pcall still cannot catch it
        assert_eq!(s.overruns.len(), 1);
        let (mut s, _) = Script::load(
            Common,
            b"function f() return pcall(function() while true do end end) end",
            BTreeMap::new(),
            Limits {
                instructions: u64::MAX,
                call_time: Some(Duration::from_millis(5)),
                wall_per_second: None,
                ..Limits::default()
            },
            0,
        );
        let r = s.call("f", &[], 0);
        assert_eq!(
            r.result.unwrap_err().message,
            "call took over 5 ms of wall-clock time"
        );
    }

    #[test]
    fn a_runaway_call_is_still_stopped() {
        let mut s = looper(Limits::default());
        assert_eq!(s.call("f", &n(1e12), 0).error(), Some(ErrorClass::Budget));
        let (mut s, _) = Script::load(
            Common,
            b"function spin() while true do end end",
            BTreeMap::new(),
            Limits::default(),
            0,
        );
        for t in [0, 1000, 2000] {
            assert_eq!(s.call("spin", &[], t).error(), Some(ErrorClass::Budget));
        }
        assert_eq!(
            s.call("spin", &[], 3000).error(),
            Some(ErrorClass::Disabled)
        );
    }

    /// A call reported at an earlier time than the last one counts toward
    /// the current second rather than starting the count again.
    #[test]
    fn an_earlier_time_does_not_reset_the_second() {
        let mut s = looper(Limits {
            wall_per_second: None,
            call_time: None,
            ..Limits::default()
        });
        for (t, k) in [(1500, 90_000.0), (900, 90_000.0)].repeat(6) {
            assert!(s.call("f", &n(k), t).result.is_ok());
        }
        // 12 calls of 90 000, all in second 1
        assert_eq!(s.overruns.len(), 1, "one overrun for second 1");
    }

    /// Work done inside library functions is hardly counted as instructions,
    /// so the wall-clock backstop is what bounds it: a script that spends
    /// over 200 ms a second in `string.rep`, `upper`, `reverse` and a plain
    /// `find` is stopped, while staying far under the instruction budget.
    #[test]
    fn native_heavy_work_is_bounded_by_the_wall_clock_backstop() {
        native_heavy_work([1, 1, 1]);
    }

    /// The same when each round does 16 times the work from the second
    /// second on, as on a machine that slows down 16 times while the script
    /// runs (#507): the calls sized in the first second are 16 times longer
    /// in the next, and are sized down again from there.
    #[test]
    fn native_heavy_work_is_bounded_when_each_round_is_slower() {
        native_heavy_work([1, 16, 16]);
    }

    /// How long a round of the work takes depends on the machine, the build
    /// and the load on it, so it is never assumed. The first call does one
    /// round, and every call after it is sized from how long the one before
    /// it took, for about 10 ms: a machine that is slow, or slows down as
    /// the test runs, still makes several calls in each second. Calls stay
    /// under 256 interrupts, so the per-call backstop is never consulted.
    /// `slow[s]` does each round's native work that many times over in
    /// second `s`.
    ///
    /// A second's first call is sized from the second before, so where the
    /// work slows down it takes `slow` times the target, which on a slow
    /// runner can be over 250 ms by itself (#585). So a second's calls go
    /// on until 250 ms after its first call ends, not after the second
    /// starts: every second has calls sized for it, however long the
    /// first one took.
    fn native_heavy_work(slow: [u32; 3]) {
        const TARGET: Duration = Duration::from_millis(10);
        let source = b"function f(rounds, slow)\n\
              local n = 0\n\
              for i = 1, rounds do\n\
                local big = string.rep('ab', 131072)\n\
                for j = 1, slow do\n\
                  n = n + #big:upper():reverse() + (big:find('zz', 1, true) or 0)\n\
                end\n\
              end\n\
              return n\n\
            end";
        let args = |rounds: u32, slow: u32| {
            [
                Value::Number(f64::from(rounds)),
                Value::Number(f64::from(slow)),
            ]
        };
        // the most rounds a call can do under 256 interrupts at the most
        // work a round does, measured on a copy of the script with the
        // backstop off
        let slowest = slow.into_iter().max().unwrap_or(1);
        let (mut probe, load) = Script::load(
            Common,
            source,
            BTreeMap::new(),
            Limits {
                wall_per_second: None,
                call_time: None,
                ..Limits::default()
            },
            0,
        );
        assert!(load.result.is_ok(), "{load:?}");
        let mut interrupts = |rounds: u32| {
            let before = probe.instructions();
            assert!(probe.call("f", &args(rounds, slowest), 0).result.is_ok());
            probe.instructions() - before
        };
        let one = interrupts(1);
        let per_round = interrupts(2).saturating_sub(one).max(1);
        let most = u32::try_from((255 - one.min(255)) / per_round + 1).unwrap_or(u32::MAX);

        let (mut s, load) = Script::load(Common, source, BTreeMap::new(), Limits::default(), 0);
        assert!(load.result.is_ok(), "{load:?}");
        let mut rounds = 1;
        for second in 0..3u64 {
            let instructions = s.instructions();
            let mut k = 0;
            // the wall-clock time this second's first call ended at
            let mut wall = None;
            // call within this second until its calls after the first took
            // over 250 ms (the third second's overrun disables it on the way)
            while s.is_running()
                && wall.is_none_or(|w| s.cpu_time() - w <= Duration::from_millis(250))
            {
                let before = s.cpu_time();
                let r = s.call(
                    "f",
                    &args(rounds, slow[second as usize]),
                    second * 1000 + (k % 1000),
                );
                assert!(r.result.is_ok(), "second {second}, call {k}: {r:?}");
                let per_round = ((s.cpu_time() - before) / rounds).max(Duration::from_micros(1));
                rounds = u32::try_from(TARGET.as_nanos() / per_round.as_nanos())
                    .unwrap_or(u32::MAX)
                    .clamp(1, most);
                k += 1;
                wall.get_or_insert(s.cpu_time());
            }
            // only the backstop ends a second after one call: its first call
            // alone took the second over 200 ms and was its third overrun
            assert!(
                k > 1 || s.disabled().is_some_and(|f| f.class == ErrorClass::Budget),
                "second {second}: more than one call"
            );
            assert!(
                s.instructions() - instructions < 1_000_000 / 10,
                "far under the instruction budget: {}",
                s.instructions() - instructions
            );
        }
        let why = s.disabled().expect("stopped by the backstop");
        assert_eq!(why.class, ErrorClass::Budget);
        assert_eq!(why.message, "over 200 ms of wall-clock time in one second");
    }
}
