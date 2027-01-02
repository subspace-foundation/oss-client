//! Window/event loop glue: owns the window, renderer, input devices and the current
//! screen (connecting to a zone, or in the game).

use std::path::PathBuf;
use std::sync::Arc;

use oss_assets::{AssetDirs, AssetSearch};
use winit::application::ApplicationHandler;
#[cfg(not(target_arch = "wasm32"))]
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::audio::Audio;
use crate::game::account::{Answer, Prompt};
use crate::game::art::{self, Art};
use crate::game::input::{InputState, Stroke, char_for, shifted_char};
use crate::game::login::{Choice, Login};
use crate::game::online::{Online, ServerOptions, Supplied};
use crate::game::remember;
use crate::game::sandbox::Sandbox;
use crate::game::settings_ui::{SettingsUi, UiAction};
use crate::game::start_spots::{Spot, Spots};
use crate::game::view::{self, Canvas, color};
use crate::gfx::{FrameError, Renderer, TextureId};

/// An in-game screen `--screen` can put up at start, so that a screenshot can
/// catch one without a key being pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartScreen {
    Menu,
    /// A help page, counted from zero.
    Help(usize),
}

/// What to play.
pub enum Mode {
    /// Offline, on a local map (or the built-in one).
    Sandbox { map: Option<PathBuf>, ship: u8 },
    /// Online, in a zone.
    Zone(Box<ServerOptions>),
    /// The start-up screen, carrying everything the command line asked for so that
    /// going in through the form reaches the zone with the same options as going in
    /// straight from the command line.
    Login(Box<ServerOptions>),
    /// Playing a replay file back.
    Replay(PathBuf),
}

/// One scheduled keyboard event in a scripted run.
///
/// `--press` is a tap: the key goes down and comes up in the same frame, which
/// is all an edge-triggered screen looks at. `--hold` keeps it down, and repeats
/// it the way a real keyboard does, because a harness that holds a key without
/// repeating it is not holding a key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScriptedKey {
    /// Seconds after the window opened.
    pub at: f32,
    pub key: winit::keyboard::KeyCode,
    pub what: ScriptedEdge,
}

/// What a [`ScriptedKey`] does to the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptedEdge {
    Down,
    /// The OS repeating a key that is being held.
    Repeat,
    Up,
}

/// A held key does nothing for half a second, then about thirty a second.
///
/// Windows' own defaults, and the rate itself matters to nothing: what reads
/// repeats only asks whether one arrived. Expanded at parse time so the frame
/// loop stays a walk down one sorted list.
pub const REPEAT_DELAY: f32 = 0.5;
/// Repeats a second once they start. See [`REPEAT_DELAY`].
pub const REPEAT_RATE: u32 = 30;

/// One scripted pointer event, in UI pixels.
///
/// `--click` is a press and a release at the same instant, which is all a
/// click-sensed thing looks at. `--drag` puts a move between them and spreads
/// the three over separate frames, so a press in one place leaves the pointer
/// in another. Nothing the client draws is dragged today; the flag stays so
/// that a screen that grows something to drag can be tested without one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScriptedPoint {
    /// Seconds after the window opened.
    pub at: f32,
    pub x: f32,
    pub y: f32,
    pub what: PointerEdge,
}

/// What a [`ScriptedPoint`] does to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerEdge {
    Press,
    /// The pointer moving with the button down, which is what makes a drag one.
    Move,
    Release,
}

/// How far apart a scripted drag's press, move and release are put.
///
/// Anything over one frame will do; this is a handful of them, so a drag still
/// reads as one gesture where a run is being watched. Expanded at parse time so
/// the frame loop stays a walk down one sorted list.
pub const DRAG_STEP: f32 = 0.05;

/// How many lines of the settings window's lists one notch of the wheel moves.
const WHEEL_LINES: i32 = 3;

/// In a browser the page is drawn only when the browser asks for a frame: at
/// the display's refresh rate, and at 30 Hz or less under some power settings.
/// Run only then, the game would read input, send and take in packets up to a
/// whole frame late. So between draws it also runs on its own, this often,
/// updating without drawing. Natively the loop polls and runs flat out.
const STEP_BETWEEN_DRAWS: Option<std::time::Duration> = if cfg!(target_arch = "wasm32") {
    Some(std::time::Duration::from_millis(4))
} else {
    None
};

/// When the game should next run between draws, having last run at `last`:
/// `None` when it is due now (at `now`), else the moment it will be.
fn next_step_between_draws(
    last: web_time::Instant,
    now: web_time::Instant,
    every: std::time::Duration,
) -> Option<web_time::Instant> {
    let due = last + every;
    (due > now).then_some(due)
}

/// The events `--hold <at>:<key>:<secs>` arrives as: down, then repeats, then up.
///
/// The repeats are counted rather than stepped up to, so how many there are does
/// not turn on where a float lands.
pub fn hold_events(at: f32, key: winit::keyboard::KeyCode, secs: f32) -> Vec<ScriptedKey> {
    let mut v = vec![ScriptedKey {
        at,
        key,
        what: ScriptedEdge::Down,
    }];
    let repeats = ((secs - REPEAT_DELAY).max(0.0) * REPEAT_RATE as f32) as u32;
    for n in 0..repeats {
        v.push(ScriptedKey {
            at: at + REPEAT_DELAY + n as f32 / REPEAT_RATE as f32,
            key,
            what: ScriptedEdge::Repeat,
        });
    }
    v.push(ScriptedKey {
        at: at + secs,
        key,
        what: ScriptedEdge::Up,
    });
    v
}

pub struct Options {
    pub mode: Mode,
    /// Asset folder overriding the bundled assets (`--assets-dir`).
    pub assets_dir: Option<PathBuf>,
    /// A Continuum install to take assets from (`--continuum-dir`).
    pub continuum_dir: Option<PathBuf>,
    /// Integer pixel scale; `None` picks one from the display's DPI.
    pub scale: Option<u32>,
    pub vsync: bool,
    pub fullscreen: bool,
    /// The window's size in screen pixels (`--window`); `None` is 1280x800
    /// at the display's scale.
    pub window: Option<(u32, u32)>,
    /// Save a frame to this file after a short warm-up, then exit.
    pub screenshot: Option<PathBuf>,
    /// Seconds after start to take the screenshot.
    pub screenshot_at: f32,
    /// `--quit-at`: leave after this many seconds, so a timed measurement run
    /// ends by itself and the frame-time summary is printed.
    pub quit_at: Option<f32>,
    /// Drive the ship automatically (for screenshots and smoke tests).
    pub autopilot: bool,
    /// `--press` and `--hold`: scripted keyboard events, soonest first (testing).
    ///
    /// The start-up screen is the one screen no scripted run could reach past,
    /// because `--server` goes straight round it and `--send` only types in game.
    /// This presses its keys, so the path from the form to an arena can be driven
    /// and photographed rather than described.
    ///
    /// The settings window reads the same input, so these drive it too: its
    /// sections, its lines, a rebind and a save can all be pressed.
    pub press: Vec<ScriptedKey>,
    /// `--click` and `--drag`, expanded into pointer edges at the given times
    /// and places, soonest first (testing).
    ///
    /// The start-up screen is mouse-driven, so without this nothing could check
    /// that it is -- the same hole `--press` was, one screen along. Positions
    /// are in UI pixels (game pixels from the top-left), which is what every
    /// position in the drawing code is in, so a click can be aimed at what a
    /// screenshot shows. The settings window is drawn at the interface scale
    /// but is clicked in these same units, converted when it reads them; at
    /// the default interface size the two are the same.
    pub pointer: Vec<ScriptedPoint>,
    /// `--send`: lines to type in game at the given times, for scripted smoke tests
    /// (a live `?go`, say). Sorted soonest-last, so the game screen pops them off the
    /// end as its clock passes them.
    pub send: Vec<(f32, String)>,
    pub mute: bool,
    /// `--intro` / `--no-intro`: whether the opening title plays before the
    /// start-up screen. `None` plays it unless the run is scripted (a
    /// screenshot, `--quit-at`, `--press`, `--click`) or goes straight in.
    pub intro: Option<bool>,
    /// `--no-music`: no music on the front end (the game's sounds are unaffected).
    pub no_music: bool,
    /// Master volume 0-100.
    pub volume: u32,
    /// `--config`: the settings file, if not the default one. It has to exist
    /// already; only the default one is written when it is missing.
    pub config: Option<PathBuf>,
    pub bindings: crate::game::input::Bindings,
    /// Where the settings file lives (for the settings window's Save).
    pub settings_path: Option<PathBuf>,
    /// `--settings`: open the settings window at start.
    pub open_settings: bool,
    /// An in-game screen to open as soon as the game starts (testing).
    pub open_screen: Option<StartScreen>,
    /// Macro keys from the settings file.
    pub macros: Vec<(crate::game::input::Binding, String)>,
    /// Directory servers for the zone browser.
    pub directories: Vec<String>,
    /// Connection encryption: the automatic order, or one mechanism by name.
    pub security: oss_session::security::SecurityMode,
    /// The mechanisms the client can speak, and the client the session presents
    /// itself as. The default is this repository's own: the built-in mechanisms,
    /// and [`oss_session::VieClient`].
    ///
    /// A build outside this repository registers its mechanisms in a
    /// [`Supplied`] and hands it to [`crate::options_with`], so that
    /// `--security` and the settings file know them; see the crate
    /// documentation.
    pub supplied: Supplied,
    /// `--security` was given (it wins over the settings file).
    pub security_from_cli: bool,
    /// Offer zones an OpenSec identity key.
    pub identity: bool,
    /// `--zones`: start on the zone browser.
    pub open_zones: bool,
    /// Accessibility settings.
    pub palette: crate::game::palette::PaletteKind,
    pub ui_scale: u32,
    /// The player's own view cap (game pixels, 0 = none), for zones that set none.
    pub view_cap: (u16, u16),
    /// Client-only effects (trails, engine pitch, radar view box).
    pub cosmetics: crate::config::Cosmetics,
    pub lighting: crate::config::LightingCaps,
    /// The Esc menu's display switches (Esc+F3, F4, F5, F8).
    pub display: crate::config::Display,
    /// `[profile] banner`: your banner's file, a relative path read from
    /// beside the settings file.
    pub banner: Option<PathBuf>,
    /// `[profile] banner_hold`: each frame of an animated banner, in 10 ms
    /// units.
    pub banner_hold: u8,
    /// Gamepad buttons per action.
    pub pad: crate::game::input::PadBindings,
    /// `--lvz`: LVZ files to show in the sandbox.
    pub lvz: Vec<PathBuf>,
    /// `--pack`: loose packs (a directory or a zip) to load, for development.
    pub packs: Vec<PathBuf>,
    /// `--pack-watch`: reload `--pack` packs when their files change.
    pub pack_watch: bool,
    /// The browser's offline pack preview (`start_preview`): the sandbox
    /// takes packs and events from the page. Not a command-line option.
    pub preview: bool,
    /// Player name from the settings file (the login screen's default).
    pub player_name: Option<String>,
    /// Where the login screen remembers the last zone and name.
    pub login_file: Option<PathBuf>,
    /// The settings file as it was read, before anything on the command line
    /// was laid over it.
    ///
    /// The settings screen starts from this, so its Save writes back what the
    /// file said plus what the player changed on the screen -- never what the
    /// command line asked for this once. It started from the merged options
    /// instead, and a test run's `--directory 127.0.0.1:4991` was saved into
    /// the lead's own settings, twice over, leaving the next ordinary start
    /// with a local directory and no zone list.
    pub saved: crate::config::Config,
    /// `--server` with no `--password`: the start-up screen opens filled in and
    /// plays by itself once the password store has looked up the password saved
    /// for that name and zone, or waits for one to be typed when there is none.
    pub form_plays_itself: bool,
}

impl Options {
    /// A run driven by a script -- a screenshot, `--quit-at`, `--press`,
    /// `--click`, or a form that plays itself -- which the opening title and
    /// the music would only get in the way of.
    pub(crate) fn scripted(&self) -> bool {
        self.screenshot.is_some()
            || self.quit_at.is_some()
            || !self.press.is_empty()
            || !self.pointer.is_empty()
            || self.form_plays_itself
    }

    /// Whether the opening title plays: only on a start-up screen the player
    /// came to of their own accord -- not when `--server` named a zone (the
    /// screen then only asks for what is missing, or goes in by itself), nor
    /// on the way straight into the sandbox or a replay -- and there as
    /// `--intro`/`--no-intro` say, and otherwise on every run that is not
    /// scripted.
    pub(crate) fn wants_intro(&self) -> bool {
        matches!(&self.mode, Mode::Login(z) if z.server.is_empty())
            && self.intro.unwrap_or_else(|| !self.scripted())
    }

    /// Whether the front end plays music: not when muted or `--no-music`, and
    /// not in a scripted run unless `--intro` asks for the title there.
    pub(crate) fn wants_music(&self) -> bool {
        !self.mute && !self.no_music && (self.intro == Some(true) || !self.scripted())
    }
}

/// Waiting for the zone: shows progress until the arena is ready.
struct Connecting {
    net: Online,
    art: Art,
    atlas: TextureId,
    /// The form to go back to if the connection fails.
    login: Option<Login>,
    /// A question the zone has asked, drawn over the warp while it waits for
    /// an answer.
    prompt: Option<Prompt>,
    /// What the browser page was last told about the way in.
    told: Told,
    /// When the screen opened, which its animation runs from.
    since: web_time::Instant,
    /// The warp through the stars the screen shows
    /// ([`crate::game::connect_screen`]).
    warp: crate::game::connect_screen::Warp,
}

/// Where the way into the arena has got, as the browser page is told it
/// ([`crate::web::loading_stage`]): the stage's name (`prompt` while the zone
/// waits on a question), the status line, and the downloads' progress as 0 to
/// 100, or -1 when there is none to give.
type LoadingNote = (&'static str, String, i32);

fn loading_note(net: &Online, prompt_up: bool) -> LoadingNote {
    let stage = if prompt_up { "prompt" } else { net.stage.key() };
    let percent = net
        .progress
        .map_or(-1, |p| (p.clamp(0.0, 1.0) * 100.0).round() as i32);
    (stage, net.status.clone(), percent)
}

/// The last [`LoadingNote`] the page was given, so each change is told once.
#[derive(Default)]
struct Told(Option<LoadingNote>);

impl Told {
    /// Tells the page `note` unless it is what the page was last told; whether
    /// it was new. A native build has no page, and only keeps it.
    fn tell(&mut self, note: LoadingNote) -> bool {
        if self.0.as_ref() == Some(&note) {
            return false;
        }
        #[cfg(target_arch = "wasm32")]
        crate::web::loading_stage(note.0, &note.1, note.2);
        self.0 = Some(note);
        true
    }
}

struct LoginScreen {
    login: Login,
    art: Art,
    atlas: TextureId,
    /// The zone list, which is part of this screen rather than a screen of its own.
    browser: crate::game::zones::ZoneBrowser,
    /// Where everything was drawn last frame, so the pointer can find it.
    /// Filled by [`crate::game::lobby::Lobby::draw`] as it draws; see
    /// [`crate::game::start_spots`].
    spots: Spots,
    /// Fills in a saved password when the name and zone have one.
    recall: crate::game::remember::Recall,
    /// A Play waiting for the store to look up the saved password.
    hold: Option<crate::game::remember::Hold>,
    /// The held Play was the command line's rather than the player's: the
    /// form is not saved as the player's last choice when it goes through.
    held_for_command_line: bool,
}

enum Screen {
    Login(Box<LoginScreen>),
    Connecting(Box<Connecting>),
    Game(Box<Sandbox>),
    /// Placeholder while switching screens.
    Empty,
}

struct Running {
    window: Arc<Window>,
    renderer: Renderer,
    screen: Screen,
    scale: u32,
    started: web_time::Instant,
    captured: bool,
    /// The window can't be seen (minimised/covered, or a hidden browser tab);
    /// redraws then stop, so the game is driven from `about_to_wait` without
    /// drawing.
    occluded: bool,
    /// When the game last ran, drawn or not.
    last_run: web_time::Instant,
    /// The login form to come back to when the player leaves the game, as it was
    /// when they went in. `None` when the run never passed through it.
    front_end: Option<Login>,
    /// The opening title and when it began, while it plays over the start-up
    /// screen (see [`crate::game::intro`]).
    intro: Option<(crate::game::intro::Intro, web_time::Instant)>,
    /// The lobby's pictures, made for this window's size and kept between
    /// visits to the start-up screen (see [`crate::game::lobby`]).
    lobby: crate::game::lobby::Lobby,
    /// The connecting screen's type, kept between ways in and freed in the
    /// arena.
    lettering: crate::game::connect_screen::Lettering,
}

struct App {
    /// Wakes the loop with the browser's renderer once it is made.
    #[cfg(target_arch = "wasm32")]
    proxy: winit::event_loop::EventLoopProxy<AppEvent>,
    /// The browser's renderer is being made; the window is not ready yet.
    #[cfg(target_arch = "wasm32")]
    initializing_graphics: bool,
    options: Options,
    dir: AssetDirs,
    level: Vec<u8>,
    running: Option<Running>,
    input: InputState,
    gilrs: Option<gilrs::Gilrs>,
    /// The settings window, while it is open over whichever screen opened it.
    settings: Option<SettingsUi>,
    /// The banner editor, while it is open over the start-up screen.
    front_banner: Option<crate::game::banner_front::FrontBanner>,
    /// Your banner while it is newer than its file (none could be written):
    /// each game started from here sends it (see
    /// [`crate::game::banner_front::hand_banner`]).
    banner_held: Option<crate::game::banner_seq::Sequence>,
    error: Option<String>,
    /// How far through [`Options::press`] the clock has got.
    pressed: usize,
    /// How far through [`Options::pointer`] the clock has got.
    pointed: usize,
    /// Where the pointer is, in UI pixels, while it is over the window.
    cursor: Option<(f32, f32)>,
    /// A left click arrived and the screen has not answered it yet. Held here
    /// rather than acted on in the event, so a click is read against the same
    /// regions, in the same place in the frame, as a key is.
    clicked: bool,
    /// The left button went up and the game has not been told: a pack's
    /// dragged window drops.
    released: bool,
    /// The right button went down, or up, and the game has not been told:
    /// the banner editor's eraser.
    right_clicked: bool,
    right_released: bool,
    /// This machine's password store, if it has one, for "Remember password".
    vault: crate::game::remember::Vault,
    /// The zone list as it stood when the player last pressed Play, as
    /// (address, name): where the window title finds a zone's name, for the
    /// zone played and for any zone a redirect sends the connection on to.
    zone_names: Vec<(String, String)>,
    /// The zone address the window title names now, so the title changes only
    /// when the connection moves to another zone.
    titled: Option<String>,
    /// The front end's music, while it plays (see [`crate::music`]).
    music: Option<crate::music::Music>,
    /// Which loop the front end plays: the music or the shipyard ambience.
    /// The player switches between them on the start-up screen (F4).
    music_track: crate::music::Track,
    /// Each track's samples, made the first time it plays and kept, so coming
    /// back to it does not make them again.
    music_loops: [Option<Arc<[f32]>>; 2],
    /// The playing track's loop while it is being made.
    music_making: Option<crate::music::Making>,
    /// The track switched away from, fading out, and when it began to.
    music_parting: Option<(crate::music::Music, web_time::Instant)>,
    /// The player asked to switch tracks this frame ([`Self::switch_track`]
    /// runs from [`Self::tend_music`], outside the screen's borrow).
    music_switch: bool,
    /// When the music began fading on the way into a zone.
    music_leaving: Option<web_time::Instant>,
    /// No music this run: not wanted, or there was nothing to play it on.
    music_off: bool,
}

/// The window's title while connected: the zone's name from the zone list when
/// its address is listed there, then the address.
///
/// An address typed by hand or given with `--server` has no name unless it is
/// one the list holds, and after a redirect the new address is looked up afresh:
/// the name of the zone that did the redirecting is never carried over to
/// another address.
fn window_title(server: &str, names: &[(String, String)]) -> String {
    match names
        .iter()
        .find(|(address, name)| address == server && !name.trim().is_empty())
    {
        Some((_, name)) => format!("Open SubSpace — {} — {server}", name.trim()),
        None => format!("Open SubSpace — {server}"),
    }
}

pub fn run(options: Options) -> Result<(), String> {
    let search = AssetSearch {
        assets_dir: options.assets_dir.clone(),
        continuum_dir: options.continuum_dir.clone(),
        // A binary built from the checkout also finds the repository's bundled
        // folder, in every profile. This used to be gated on `debug_assertions`,
        // which made `cargo run --release -p oss-client` -- the command the README
        // gives first -- fail on any machine without a Continuum install, because
        // nothing copies `assets/classic` next to the executable. It is still
        // ordered after the folder beside the executable, so a packaged build that
        // ships its own assets wins.
        //
        // The folder is found at run time, by walking up from the running
        // executable. It used to be `env!("CARGO_MANIFEST_DIR")`, which resolves
        // when the client is compiled and therefore wrote the building machine's
        // absolute path -- its user name included -- into every binary built from
        // it, shipped ones included. An installed copy finds nothing above itself
        // and the search simply moves on, as it did with a baked path that did not
        // exist on the player's machine.
        dev_dir: oss_assets::checkout_assets_dir(),
        discover_install: true,
    };
    let dir = AssetDirs::locate(&search).map_err(|e| {
        format!(
            "{e}
Put the game graphics in assets/classic beside the program, or point --assets-dir ({}) or --continuum-dir at a folder that has them.",
            oss_assets::ASSETS_ENV_VAR
        )
    })?;
    let shown: Vec<String> = dir
        .roots()
        .iter()
        .map(|r| r.display().to_string())
        .collect();
    log::info!("assets: {}", shown.join(", "));
    for line in startup_lines(&options) {
        log::info!("{line}");
    }
    let level = match &options.mode {
        Mode::Sandbox { map: Some(map), .. } => {
            oss_assets::locate::read_file(map).map_err(|e| e.to_string())?
        }
        Mode::Sandbox { map: None, .. } => crate::game::default_map::default_map(),
        Mode::Zone(_) | Mode::Login(_) | Mode::Replay(_) => Vec::new(),
    };

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    // Natively the loop polls. A browser's loop waits instead: polling there
    // queues a task straight after every task and keeps the page busy, while
    // the game is woken by the browser's frames and by its own timer (see
    // `about_to_wait`).
    event_loop.set_control_flow(if STEP_BETWEEN_DRAWS.is_some() {
        ControlFlow::Wait
    } else {
        ControlFlow::Poll
    });
    let gilrs = match gilrs::Gilrs::new() {
        Ok(g) => Some(g),
        Err(e) => {
            log::warn!("gamepads unavailable: {e}");
            None
        }
    };
    let mut input = InputState::new(options.bindings.clone());
    input.set_pad_bindings(options.pad.clone());
    let app = App {
        #[cfg(target_arch = "wasm32")]
        proxy: event_loop.create_proxy(),
        #[cfg(target_arch = "wasm32")]
        initializing_graphics: false,
        options,
        dir,
        level,
        running: None,
        input,
        gilrs,
        settings: None,
        front_banner: None,
        banner_held: None,
        error: None,
        pressed: 0,
        pointed: 0,
        clicked: false,
        released: false,
        right_clicked: false,
        right_released: false,
        cursor: None,
        // A browser has no password store (and no thread to ask one on), so
        // there it is None.
        vault: crate::game::remember::Vault::probe(),
        zone_names: Vec::new(),
        titled: None,
        music: None,
        music_track: crate::music::Track::default(),
        music_loops: [None, None],
        music_making: None,
        music_parting: None,
        music_switch: false,
        music_leaving: None,
        music_off: false,
    };
    // In a browser the loop runs from the page's own event loop: this
    // returns at once, and an error is told to the page when the loop ends.
    #[cfg(target_arch = "wasm32")]
    {
        use winit::platform::web::EventLoopExtWebSys;
        event_loop.spawn_app(app);
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut app = app;
        event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
        match app.error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

/// What the event loop is woken with from outside a frame.
enum AppEvent {
    /// The browser's renderer is ready (or failed), for its window.
    #[cfg(target_arch = "wasm32")]
    GraphicsReady(Arc<Window>, Result<Renderer, String>),
}

/// Leaves the zone before the process ends.
///
/// `event_loop.exit()` only stops the loop, and nothing in the transport sends a
/// disconnect on drop, so every quit -- the Esc menu, the window close button, a
/// finished `--screenshot` run -- reached the server as a timeout and left it
/// holding the slot. Called on each exit that might have a live session.
fn leave_zone(screen: &mut Screen) {
    match screen {
        Screen::Game(game) => game.disconnect(),
        Screen::Connecting(conn) => conn.net.disconnect(),
        _ => {}
    }
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, msg: String) {
        log::error!("{msg}");
        self.error = Some(msg);
        event_loop.exit();
    }

    /// Leaves the game for the front end, which is where SubSpace and Continuum
    /// put you when you pick Quit on the menu: the program only ends when you quit
    /// the front end itself.
    ///
    /// The form comes back as it was on the way in. A run that started straight in
    /// a zone (`--server`) or in the sandbox never saw one, so one is made from the
    /// settings and from what that run was playing -- the originals always have a
    /// front end to come back to, and vanishing is the thing being fixed.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn back_to_front_end(&mut self) -> Result<(), String> {
        let Some(run) = self.running.as_mut() else {
            return Ok(());
        };
        let mut login = match run.front_end.take() {
            Some(login) => login,
            // This run never passed through the form, so one is made from the
            // settings and from what the run was playing -- which `Login::load`
            // lays over the file for us, the same way it does at start-up.
            None => {
                let base = match &self.options.mode {
                    Mode::Zone(z) | Mode::Login(z) => z.clone(),
                    _ => Box::new(Login::default().into_base()),
                };
                let mut l = Login::load(
                    self.options.login_file.as_deref(),
                    self.options.player_name.as_deref(),
                    base,
                );
                if let Mode::Zone(opts) = &self.options.mode {
                    l.ship = opts.ship;
                }
                l
            }
        };
        login.error = None;
        let (art, atlas) = load_art(&self.dir, &mut run.renderer)?;
        run.screen = Screen::Login(Box::new(LoginScreen {
            login,
            art,
            atlas,
            browser: crate::game::zones::ZoneBrowser::open(&self.options.directories),
            spots: Spots::default(),
            recall: Default::default(),
            hold: None,
            held_for_command_line: false,
        }));
        run.window.set_title("Open SubSpace");
        self.titled = None;
        self.settings = None;
        self.input.clear();
        run.window.request_redraw();
        Ok(())
    }

    /// Starts the front end's music, unless it is not wanted or there is no
    /// output to play it on (then it is not tried again this run). The output
    /// opens at once and stays silent while the loop is made away from the
    /// frame loop ([`crate::music::Making`]); each call after that hands the
    /// loop over as soon as it is ready.
    fn start_music(&mut self) {
        let wanted = self.options.wants_music();
        if !wanted || self.music_off {
            self.music_off = true;
            return;
        }
        if self.music.is_none() {
            self.music = crate::music::Music::start();
            self.music_leaving = None;
            if self.music.is_none() {
                log::info!("music: no output to play it on");
                self.music_off = true;
                return;
            }
        }
        if self.music.as_ref().is_some_and(|m| m.given()) {
            return;
        }
        let slot = self.music_track.index();
        if self.music_loops[slot].is_none() {
            let Some(making) = self.music_making.as_mut() else {
                self.music_making = crate::music::Making::begin(self.music_track);
                if self.music_making.is_none() {
                    self.music = None;
                    self.music_off = true;
                }
                return;
            };
            self.music_loops[slot] = making.poll();
            if self.music_loops[slot].is_some() {
                self.music_making = None;
            }
        }
        if let (Some(m), Some(samples)) = (self.music.as_mut(), self.music_loops[slot].as_ref()) {
            m.give(samples.clone());
            log::info!("music: playing {}", self.music_track.title());
        }
    }

    /// Switches the front end between the music and the shipyard ambience:
    /// the one playing fades out while the other fades in.
    fn switch_track(&mut self) {
        if self.music_off {
            return;
        }
        self.music_track = self.music_track.other();
        self.music_making = None;
        if let Some(m) = self.music.take() {
            m.fade_out(0.8);
            self.music_parting = Some((m, web_time::Instant::now()));
        }
        self.start_music();
    }

    /// Keeps the music to the front end: it fades on the way into a zone (or
    /// the sandbox) and comes back with the start-up screen.
    fn tend_music(&mut self) {
        if std::mem::take(&mut self.music_switch) {
            self.switch_track();
        }
        if self
            .music_parting
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed().as_secs_f32() > 1.0)
        {
            self.music_parting = None;
        }
        let on_front_end = self
            .running
            .as_ref()
            .is_some_and(|r| matches!(r.screen, Screen::Login(_)));
        if on_front_end {
            if self.music_leaving.take().is_some() {
                self.music = None;
            }
            self.start_music();
            return;
        }
        match (&self.music, self.music_leaving) {
            (Some(m), None) => {
                m.fade_out(1.5);
                self.music_leaving = Some(web_time::Instant::now());
            }
            (Some(_), Some(at)) if at.elapsed().as_secs_f32() > 2.0 => {
                self.music = None;
                self.music_leaving = None;
            }
            _ => {}
        }
    }

    fn audio(&self) -> Option<Audio> {
        if self.options.mute {
            None
        } else {
            Audio::new(&self.dir, self.options.volume)
        }
    }
}

impl App {
    /// The rest of [`ApplicationHandler::resumed`], once the renderer is made.
    fn finish_resume(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: Arc<Window>,
        renderer: Result<Renderer, String>,
    ) {
        let mut renderer = match renderer {
            Ok(r) => r,
            Err(e) => return self.fail(event_loop, format!("graphics: {e}")),
        };
        let scale = wanted_scale(self.options.scale, window.scale_factor(), renderer.size());
        let screen = match &self.options.mode {
            Mode::Sandbox { ship, .. } => {
                match Sandbox::new(
                    &mut renderer,
                    &self.dir,
                    &self.level,
                    *ship,
                    scale,
                    self.audio(),
                ) {
                    Ok(mut s) => {
                        s.aim_bot = self.options.autopilot;
                        s.scripted = self.options.send.clone();
                        s.open_settings = self.options.open_settings;
                        s.open_screen(self.options.open_screen);
                        for path in &self.options.lvz {
                            match oss_assets::locate::read_file(path) {
                                Ok(data) => s.load_lvz(&path.display().to_string(), &data),
                                Err(e) => log::warn!("{e}"),
                            }
                        }
                        s.set_pack_prefs(pack_prefs_path(&self.options));
                        if self.options.pack_watch {
                            s.watch_packs();
                        }
                        if self.options.preview {
                            s.preview();
                        }
                        for path in &self.options.packs {
                            s.load_local_pack(path);
                        }
                        load_personal(&self.options, &mut s);
                        set_up_game(&self.options, self.banner_held.as_ref(), &mut s);
                        Screen::Game(Box::new(s))
                    }
                    Err(e) => return self.fail(event_loop, e),
                }
            }
            Mode::Zone(z) => {
                let mut z = (**z).clone();
                apply_settings(&self.options, &mut z);
                let z = &z;
                let res = connect_resolution(&window, &renderer, scale, self.options.view_cap);
                let net = match Online::connect(z, res, &self.options.supplied) {
                    Ok(n) => n,
                    Err(e) => return self.fail(event_loop, e),
                };
                let (art, atlas) = match load_art(&self.dir, &mut renderer) {
                    Ok(a) => a,
                    Err(e) => return self.fail(event_loop, e),
                };
                Screen::Connecting(Box::new(Connecting {
                    net,
                    art,
                    atlas,
                    login: None,
                    prompt: None,
                    told: Told::default(),
                    since: web_time::Instant::now(),
                    warp: Default::default(),
                }))
            }
            Mode::Replay(path) => {
                let net = match Online::open_replay(path) {
                    Ok(n) => n,
                    Err(e) => return self.fail(event_loop, e),
                };
                let (art, atlas) = match load_art(&self.dir, &mut renderer) {
                    Ok(a) => a,
                    Err(e) => return self.fail(event_loop, e),
                };
                Screen::Connecting(Box::new(Connecting {
                    net,
                    art,
                    atlas,
                    login: None,
                    prompt: None,
                    told: Told::default(),
                    since: web_time::Instant::now(),
                    warp: Default::default(),
                }))
            }
            Mode::Login(z) => {
                let (art, atlas) = match load_art(&self.dir, &mut renderer) {
                    Ok(a) => a,
                    Err(e) => return self.fail(event_loop, e),
                };
                let mut login = Login::load(
                    self.options.login_file.as_deref(),
                    self.options.player_name.as_deref(),
                    z.clone(),
                );
                if self.options.open_zones {
                    login.focus_zones();
                }
                // A zone named on the command line with no password: play as
                // soon as the saved one is found, and wait for one to be typed
                // when there is none. The form carries what the command line
                // sent, as straight in, and nothing left over from the last
                // time the form was used.
                let hold = self.options.form_plays_itself.then(|| {
                    login.as_command_line(z);
                    crate::game::remember::Hold::new(
                        web_time::Instant::now(),
                        crate::game::remember::IfNone::Stay,
                    )
                });
                Screen::Login(Box::new(LoginScreen {
                    login,
                    art,
                    atlas,
                    browser: crate::game::zones::ZoneBrowser::open(&self.options.directories),
                    spots: Spots::default(),
                    recall: Default::default(),
                    hold,
                    held_for_command_line: hold.is_some(),
                }))
            }
        };
        window.request_redraw();
        let on_front_end = matches!(screen, Screen::Login(_));
        let intro = (on_front_end && self.options.wants_intro())
            .then(|| (crate::game::intro::Intro::new(), web_time::Instant::now()));
        self.running = Some(Running {
            window,
            renderer,
            screen,
            front_end: None,
            scale,
            started: web_time::Instant::now(),
            captured: false,
            occluded: false,
            last_run: web_time::Instant::now(),
            intro,
            lobby: crate::game::lobby::Lobby::new(),
            lettering: Default::default(),
        });
        if on_front_end {
            self.start_music();
        }
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if self.initializing_graphics {
            return;
        }
        let title = match &self.options.mode {
            Mode::Sandbox { .. } => "Open SubSpace — sandbox".to_string(),
            Mode::Zone(z) => window_title(&z.server, &[]),
            Mode::Login(_) => "Open SubSpace".to_string(),
            Mode::Replay(p) => format!("Open SubSpace — replay {}", p.display()),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let mut attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(1280.0, 800.0));
        // In a browser the page owns the tab's title and the canvas's size:
        // the canvas is sized by the page's CSS and the game follows it.
        #[cfg(target_arch = "wasm32")]
        let mut attrs = {
            use winit::platform::web::WindowAttributesExtWebSys;
            let _ = title;
            // focused by crate::web::focus_canvas, without scrolling the page
            // (oss-client#665)
            Window::default_attributes()
                .with_append(true)
                .with_prevent_default(true)
                .with_active(false)
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((w, h)) = self.options.window {
            attrs = attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h));
        }
        if self.options.fullscreen {
            attrs = attrs.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => return self.fail(event_loop, format!("window: {e}")),
        };
        #[cfg(target_arch = "wasm32")]
        crate::web::focus_canvas(&window);
        // A browser cannot wait for the GPU: the renderer is made in the
        // background and handed back as an event.
        #[cfg(target_arch = "wasm32")]
        {
            self.initializing_graphics = true;
            let proxy = self.proxy.clone();
            let vsync = self.options.vsync;
            wasm_bindgen_futures::spawn_local(async move {
                let renderer = Renderer::new_async(window.clone(), vsync).await;
                let _ = proxy.send_event(AppEvent::GraphicsReady(window, renderer));
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let renderer = Renderer::new(window.clone(), self.options.vsync);
            self.finish_resume(event_loop, window, renderer);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        let AppEvent::GraphicsReady(window, renderer) = event;
        self.initializing_graphics = false;
        self.finish_resume(event_loop, window, renderer);
    }

    #[cfg(target_arch = "wasm32")]
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        crate::web::game_ended(self.error.as_deref());
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // A browser lets a page make sound only once it has been pressed or
        // clicked, and only from inside that event: the music's output is
        // started here, on each key press, click or touch, while it plays.
        let gesture = match &event {
            WindowEvent::KeyboardInput { event, .. } => event.state == ElementState::Pressed,
            WindowEvent::MouseInput { state, .. } => *state == ElementState::Pressed,
            WindowEvent::Touch(t) => t.phase == winit::event::TouchPhase::Started,
            _ => false,
        };
        if gesture && let Some(m) = &self.music {
            m.wake();
        }
        if self.running.is_none() {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                if let Some(run) = self.running.as_mut() {
                    leave_zone(&mut run.screen);
                }
                event_loop.exit()
            }
            WindowEvent::Resized(size) => {
                log::debug!("resized to {}x{}", size.width, size.height);
                if let Some(run) = self.running.as_mut() {
                    run.renderer.resize(size.width, size.height);
                    // With no scale chosen, the right one depends on the
                    // window's size.
                    let factor = run.window.scale_factor();
                    let game = match &mut run.screen {
                        Screen::Game(game) => Some(&mut game.scale),
                        _ => None,
                    };
                    refit_scale(
                        self.options.scale,
                        factor,
                        run.renderer.size(),
                        &mut run.scale,
                        game,
                    );
                }
            }
            // And on the display's: a move to another one, or a change of its
            // scaling, which some platforms report with no `Resized` when the
            // window keeps its size in pixels (a maximised window on Windows,
            // a canvas on the web).
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(run) = self.running.as_mut() {
                    let game = match &mut run.screen {
                        Screen::Game(game) => Some(&mut game.scale),
                        _ => None,
                    };
                    refit_scale(
                        self.options.scale,
                        scale_factor,
                        run.renderer.size(),
                        &mut run.scale,
                        game,
                    );
                }
            }
            WindowEvent::Focused(false) => self.input.clear(),
            WindowEvent::Focused(true) => {
                if let Some(Running {
                    screen: Screen::Game(game),
                    ..
                }) = self.running.as_mut()
                {
                    game.refocused();
                }
            }
            WindowEvent::Occluded(hidden) => {
                // A hidden browser tab gets no key-ups: what was held when it
                // went is let go, and the game flies on with no keys
                // (oss-client#272).
                if hidden {
                    self.input.clear();
                }
                if let Some(run) = self.running.as_mut() {
                    run.occluded = hidden;
                    if !hidden {
                        run.window.request_redraw();
                    }
                }
            }
            // Every key goes into the client's own input, the settings window's
            // included: it reads the keystrokes from there in `frame`, which is
            // what lets a scripted `--press` reach it as it reaches every other
            // screen.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                let code = match event.physical_key {
                    PhysicalKey::Code(code) => Some(code),
                    _ => None,
                };
                self.input.window_key(
                    code,
                    event.text.as_deref().unwrap_or(""),
                    event.state == ElementState::Pressed,
                    event.repeat,
                    is_synthetic,
                );
            }
            // The pointer, which the start-up screen is built around: Continuum's
            // own is a set of named hot spots, so a keyboard-only version of it
            // is a gap rather than a shortfall. Kept to that screen for now --
            // the game underneath has no pointer of its own yet.
            WindowEvent::CursorMoved { position, .. } => {
                let Some(run) = self.running.as_mut() else {
                    return;
                };
                let scale = run.scale.max(1) as f64;
                // in the surface's pixels, which may be fewer than the
                // window's (oss-client#659); in a browser before the first
                // resize the window reads 0x0 and the canvas's size is used
                let window =
                    crate::gfx::pointer_window(run.window.inner_size().into(), &run.window);
                let (x, y) = crate::gfx::window_to_surface(
                    (position.x, position.y),
                    window,
                    run.renderer.size(),
                );
                let at = ((x / scale) as f32, (y / scale) as f32);
                self.cursor = Some(at);
                if matches!(run.screen, Screen::Login(_)) || self.settings.is_some() {
                    run.window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => self.cursor = None,
            // A click is held for `frame`, which hands it to the settings window
            // when that is open and to the screen underneath when it is not.
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.clicked = true,
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => self.released = true,
            // The right button is the banner editor's eraser.
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => match state {
                ElementState::Pressed => self.right_clicked = true,
                ElementState::Released => self.right_released = true,
            },
            WindowEvent::MouseWheel { delta, .. } => {
                // `zoneup`/`zonedown` in the skin format are buttons beside the
                // list. The wheel over the list is where a pointer looks for
                // them now.
                let lines = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y,
                    winit::event::MouseScrollDelta::PixelDelta(p) => (p.y / 20.0) as f32,
                };
                // Not `signum`, which calls zero positive and would scroll on a
                // wheel that has not turned.
                let rows = if lines > 0.0 {
                    -1
                } else if lines < 0.0 {
                    1
                } else {
                    0
                };
                // The settings window's long lists (a line for every action)
                // scroll under the wheel wherever the pointer is.
                if let Some(ui) = self.settings.as_mut() {
                    ui.scroll(rows * WHEEL_LINES);
                    return;
                }
                let Some(run) = self.running.as_mut() else {
                    return;
                };
                let cursor = self.cursor;
                // A pack's list under the pointer scrolls.
                if let Screen::Game(game) = &mut run.screen
                    && let Some((mx, my)) = cursor
                    && game.wheel(mx, my, lines)
                {
                    return;
                }
                let blocked = lobby_blocked(self.settings.as_ref(), self.front_banner.as_ref());
                if let Screen::Login(ls) = &mut run.screen
                    && let Some((mx, my)) = cursor
                    && lobby_wheel(
                        &mut ls.login,
                        &mut ls.browser,
                        ls.spots.over_list(mx, my),
                        rows,
                        blocked,
                    )
                {
                    run.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.frame(event_loop, true),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(run) = self.running.as_ref() else {
            return;
        };
        if run.occluded {
            // Keep the simulation and connection alive, at a modest rate.
            self.frame(event_loop, false);
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                web_time::Instant::now() + std::time::Duration::from_millis(5),
            ));
            return;
        }
        let Some(every) = STEP_BETWEEN_DRAWS else {
            event_loop.set_control_flow(ControlFlow::Poll);
            return;
        };
        // Between the browser's frames: run the game when it is due, then
        // sleep until it next is. A frame drawn meanwhile runs it as well,
        // and pushes the next run back.
        let now = web_time::Instant::now();
        if next_step_between_draws(run.last_run, now, every).is_none() {
            self.frame(event_loop, false);
        }
        if let Some(run) = self.running.as_ref() {
            let wake = next_step_between_draws(run.last_run, now, every)
                .unwrap_or_else(|| web_time::Instant::now() + every);
            event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
        }
    }
}

impl App {
    /// One frame: input, network, simulation and (when `draw`) rendering.
    fn frame(&mut self, event_loop: &ActiveEventLoop, draw: bool) {
        let frame_at = web_time::Instant::now();
        if let Some(g) = self.gilrs.as_mut() {
            while let Some(ev) = g.next_event() {
                let pressed = self.input.gamepad(ev.event);
                if let (Some(b), Some(ui)) = (pressed, self.settings.as_mut()) {
                    ui.capture_pad(b);
                }
            }
        }
        self.tend_music();
        let audio_wanted = !self.options.mute;
        let Some(since_start) = self.running.as_ref().map(|r| r.started.elapsed()) else {
            return;
        };
        let elapsed = since_start.as_secs_f32();
        // Scripted pointer events: put the pointer there, then press, which is
        // the order a real pointer does it in and the order the hover highlight
        // needs. Every screen, the settings window included, keeps the same
        // pointer in the same units, which has a place and a click and nothing
        // else yet: a release is theirs to ignore, and a drag is a press in one
        // place and a pointer that ends up in another.
        while let Some(p) = self.options.pointer.get(self.pointed).copied() {
            if p.at > elapsed {
                break;
            }
            log::info!("pointer: {:?} at {},{}", p.what, p.x, p.y);
            self.cursor = Some((p.x, p.y));
            self.clicked |= p.what == PointerEdge::Press;
            self.released |= p.what == PointerEdge::Release;
            self.pointed += 1;
        }
        // Taken before the run is borrowed, because the screens underneath want
        // it and it lives on the app rather than on any one of them.
        let cursor = self.cursor;
        // Scripted keys, before anything reads the input. A key carries the
        // character it types, the way a window keyboard event does, or it drives
        // nothing that reads text -- which is the menu, the chat line, every
        // form field and a macro's line in the settings.
        while let Some(k) = self.options.press.get(self.pressed).copied() {
            if k.at > elapsed {
                break;
            }
            match k.what {
                ScriptedEdge::Down | ScriptedEdge::Repeat => {
                    // Shift is read from what is held, so `--hold` on a Shift
                    // key makes the keys under it type their capitals -- which
                    // is the only way a scripted run can type the colon in a
                    // zone address.
                    let typed = if self.input.shift() {
                        shifted_char(k.key)
                    } else {
                        char_for(k.key)
                    };
                    let repeat = k.what == ScriptedEdge::Repeat;
                    if !repeat {
                        log::info!("--press: {:?}", k.key);
                    }
                    let mut s = Stroke::press(k.key).repeated(repeat);
                    if let Some(c) = typed {
                        s = s.typing(c);
                    }
                    self.input.press(s);
                }
                ScriptedEdge::Up => self.input.release(k.key),
            }
            self.pressed += 1;
        }
        // The settings window, while it is open, has the keyboard and the
        // pointer: it takes this frame's keystrokes and click before the screen
        // underneath can, and the key table's actions are dropped so nothing
        // fires in the game when the window closes.
        if let Some(ui) = self.settings.as_mut() {
            // In the window's units as the last frame drew it, before a key
            // below can change the interface size.
            let at = match (cursor, self.running.as_ref()) {
                (Some(p), Some(run)) => Some(ui.pointer(run.renderer.size(), run.scale, p)),
                _ => None,
            };
            let strokes = self.input.take_strokes();
            self.input.take_edges();
            let mut action = ui.input(&strokes, self.input.shift(), self.input.ctrl());
            if std::mem::take(&mut self.clicked)
                && action == UiAction::None
                && let Some((mx, my)) = at
            {
                action = ui.click(mx, my);
            }
            match action {
                UiAction::None => {}
                UiAction::Close => self.settings = None,
                UiAction::Save => self.save_settings(),
            }
        }
        let Some(run) = self.running.as_mut() else {
            return;
        };
        run.last_run = frame_at;
        if self.options.autopilot {
            self.input.autopilot(run.started.elapsed().as_secs_f32());
        }

        // The opening title has the keyboard and the pointer while it runs:
        // a key or a click ends it, and goes no further.
        if let Some((intro, since)) = run.intro.as_mut() {
            let pressed = !self.input.take_strokes().is_empty();
            self.input.take_edges();
            if pressed | std::mem::take(&mut self.clicked) {
                intro.skip();
            }
            if intro.finished(since.elapsed().as_secs_f32()) {
                intro.release(&mut run.renderer);
                run.intro = None;
            }
        }

        // Login: wait for a choice.
        if let Screen::Login(ls) = &mut run.screen {
            ls.browser.pump();
            ls.browser.lead(&mut ls.login);
            // The Remember line appears once the store has said it is there.
            self.vault.poll();
            ls.login.set_vault(self.vault.store().is_some());
            if let Some(store) = self.vault.store() {
                ls.recall
                    .tick(&mut ls.login, &store, web_time::Instant::now());
                if let Some(who) = ls.login.take_forget() {
                    crate::game::remember::forget(&store, who);
                }
            }
            // The banner editor, while it is open, has the keyboard and the
            // pointer, as the settings window does: nothing reaches the form.
            let released = std::mem::take(&mut self.released);
            let right = (
                std::mem::take(&mut self.right_clicked),
                std::mem::take(&mut self.right_released),
            );
            if self.settings.is_none()
                && let Some(front) = self.front_banner.as_mut()
            {
                let buttons = crate::game::banner_front::Buttons {
                    left_pressed: std::mem::take(&mut self.clicked),
                    left_released: released,
                    right_pressed: right.0,
                    right_released: right.1,
                };
                if front.take_input(
                    &mut self.input,
                    cursor,
                    buttons,
                    &mut self.options,
                    &mut self.banner_held,
                ) {
                    self.front_banner = None;
                }
            }
            // While the options or the banner editor are up they have the
            // keyboard, the clicks and the wheel; the screen underneath would
            // otherwise take every character into whichever field has focus.
            let blocked = lobby_blocked(self.settings.as_ref(), self.front_banner.as_ref());
            let strokes = if blocked {
                self.input.drop_strokes();
                Vec::new()
            } else {
                self.input.take_strokes()
            };
            self.input.take_edges();
            // The list owns Up/Down and the rest of its keys while it has the focus.
            // Whichever row they walk to fills in the Zone field; a key that only
            // passes through the list, Tab above all, leaves the field alone. Enter
            // and Esc belong to the screen, and the form below answers them.
            if ls.login.focused() == crate::game::login::Field::Zones {
                ls.browser.form_keys(&mut ls.login, &strokes);
            }
            // A click, against the regions the last frame drew. The keyboard is
            // untouched by this: clicking a field focuses it exactly as tabbing
            // to it does, so everything that worked before still does.
            let clicked = std::mem::take(&mut self.clicked);
            let mut pointed = None;
            if clicked && !blocked {
                pointed = cursor.and_then(|(mx, my)| ls.spots.at(mx, my));
                match pointed {
                    Some(Spot::Field(field)) => {
                        ls.login.focus_on(field);
                        if field == crate::game::login::Field::Remember {
                            ls.login.toggle_remember();
                        }
                    }
                    // Picking a ship takes the focus with it, so that choosing
                    // the one you already have still shows something: the
                    // heading's name turns yellow and its line lights up.
                    // Without that, clicking Spectator while already
                    // spectating set spectator to spectator and the screen
                    // said nothing at all -- which is indistinguishable from a
                    // click that missed.
                    Some(Spot::Ship(kind)) => {
                        ls.login.ship = kind;
                        ls.login.focus_on(crate::game::login::Field::Ship);
                    }
                    Some(Spot::Spectate) => {
                        ls.login.ship = oss_session::SPECTATOR;
                        ls.login.focus_on(crate::game::login::Field::Ship);
                    }
                    Some(Spot::Zone(row)) => {
                        ls.browser.select(row);
                        ls.login.focus_zones();
                        if let Some(z) = ls.browser.zones.get(row) {
                            ls.login.server.clone_from(&z.address);
                            ls.login.follow_list = false;
                            ls.login.error = None;
                        }
                    }
                    // A tab over the list: order it that way. The zone picked
                    // stays picked, wherever it moves to.
                    Some(Spot::Order(order)) => ls.browser.set_order(order),
                    Some(Spot::RefreshZones)
                    | Some(Spot::Track)
                    | Some(Spot::Play)
                    | Some(Spot::Quit)
                    | Some(Spot::Options)
                    | Some(Spot::Sandbox)
                    | Some(Spot::Banner)
                    | None => {}
                }
            }
            // The spots that are choices rather than changes go through the
            // same door the keys do, so neither can do something the other
            // cannot.
            let mut choice = match clicked_choice(pointed, &mut ls.login) {
                Some(choice) => choice,
                None => ls.login.input(&strokes, self.input.shift()),
            };
            // A waiting Play gives way to the player's next key or click: the
            // form is theirs from then on. Without this, a character typed while
            // it waited filled the box, and the Play went off with that one
            // character as the password. The OS repeating a key still held is
            // not a next key, or a held Enter would cancel its own Play.
            if ls.hold.is_some() && remember::Hold::interrupted(clicked, &strokes) {
                ls.hold = None;
                ls.held_for_command_line = false;
                ls.login.error = None;
            }
            // A password filled in for one zone never goes to another: the zone
            // may have changed in this very frame, after the store's last look.
            // Play is then made again from the form as it now stands.
            if matches!(choice, Some(Choice::Connect(_))) && ls.recall.follow(&mut ls.login) {
                choice = ls.login.play();
            }
            // Play with the password box empty while the store may still be
            // looking up a saved password for this name and zone: wait for it.
            let now = web_time::Instant::now();
            if matches!(choice, Some(Choice::Connect(_)))
                && remember::Hold::needed(&ls.login, &ls.recall, &self.vault)
            {
                log::info!("Play waits for the password store to look up a saved password");
                ls.hold = Some(remember::Hold::new(now, remember::IfNone::Play));
                ls.held_for_command_line = false;
                ls.login.error = Some("Looking for a saved password...".into());
                choice = None;
            }
            let mut from_command_line = false;
            if choice.is_none()
                && let Some(hold) = ls.hold
            {
                match hold.verdict(&ls.login, &ls.recall, &self.vault, now) {
                    remember::Verdict::Wait => {}
                    remember::Verdict::Play => {
                        ls.hold = None;
                        from_command_line = std::mem::take(&mut ls.held_for_command_line);
                        choice = ls.login.play();
                    }
                    remember::Verdict::Stay => {
                        ls.hold = None;
                        ls.held_for_command_line = false;
                        // A missing name or a zone with no port says so, as
                        // Play would; otherwise the password box is waiting.
                        if ls.login.play().is_some() {
                            log::info!(
                                "no password saved for this name and zone: waiting for one \
                                 to be typed"
                            );
                            ls.login.focus_on(crate::game::login::Field::Password);
                            ls.login.error =
                                Some("Type the zone's password, then press Enter".into());
                        }
                    }
                }
            }
            match choice {
                Some(Choice::Options) => {
                    self.settings = Some(SettingsUi::new(current_config(&self.options)));
                }
                Some(Choice::Banner) => match crate::game::banner_front::FrontBanner::open_on(
                    ls.art.banner_palette.as_deref(),
                    &self.options,
                    self.banner_held.as_ref(),
                ) {
                    Ok(front) => self.front_banner = Some(front),
                    Err(e) => ls.login.error = Some(e.into()),
                },
                Some(Choice::SwitchTrack) => self.music_switch = true,
                Some(Choice::RefreshZones) => {
                    // Keeps the zones on screen while the directories are asked
                    // again; the line under the list says a refresh is running.
                    ls.browser.refresh(&self.options.directories);
                    // Whatever went wrong last time is not what is happening now,
                    // and an error on that line hides the refresh behind it.
                    ls.login.error = None;
                }
                None => {}
                Some(Choice::Quit) => {
                    event_loop.exit();
                    return;
                }
                Some(Choice::Sandbox) => {
                    let level = crate::game::default_map::default_map();
                    let audio = audio_wanted
                        .then(|| Audio::new(&self.dir, self.options.volume))
                        .flatten();
                    match Sandbox::new(&mut run.renderer, &self.dir, &level, 0, run.scale, audio) {
                        Ok(mut s) => {
                            set_up_game(&self.options, self.banner_held.as_ref(), &mut s);
                            run.screen = Screen::Game(Box::new(s));
                        }
                        Err(e) => return self.fail(event_loop, e),
                    }
                }
                Some(Choice::Connect(mut opts)) => {
                    apply_settings(&self.options, &mut opts);
                    // The command line is for this run: what it named is not
                    // kept as the player's last zone and name.
                    if let Some(path) = &self.options.login_file
                        && !from_command_line
                    {
                        ls.login.save(path);
                    }
                    let res = connect_resolution(
                        &run.window,
                        &run.renderer,
                        run.scale,
                        self.options.view_cap,
                    );
                    match Online::connect(&opts, res, &self.options.supplied) {
                        Ok(net) => {
                            self.zone_names = ls
                                .browser
                                .zones
                                .iter()
                                .map(|z| (z.address.clone(), z.name.clone()))
                                .collect();
                            let Screen::Login(ls) =
                                std::mem::replace(&mut run.screen, Screen::Empty)
                            else {
                                unreachable!()
                            };
                            let LoginScreen {
                                login, art, atlas, ..
                            } = *ls;
                            run.screen = Screen::Connecting(Box::new(Connecting {
                                net,
                                art,
                                atlas,
                                login: Some(login),
                                prompt: None,
                                told: Told::default(),
                                since: web_time::Instant::now(),
                                warp: Default::default(),
                            }));
                        }
                        Err(e) => ls.login.error = Some(e),
                    }
                }
            }
        }

        // Connecting: pump until the arena is ready, then switch to the game.
        if let Screen::Connecting(conn) = &mut run.screen {
            conn.net.pump();
            // The zone offered to create the name: ask the player, over this
            // screen, with the connection held open behind the box.
            if conn.prompt.is_none()
                && let Some((_, said)) = &conn.net.new_account
            {
                conn.prompt = Some(Prompt::new_account(said.as_deref()));
            }
            // The zone let us in and asks for its registration form: the same
            // box, and the arena waits behind it.
            if conn.prompt.is_none() && conn.net.registration {
                conn.prompt = Some(Prompt::registration());
            }
            // The browser page's loading screen follows the way in.
            conn.told
                .tell(loading_note(&conn.net, conn.prompt.is_some()));
            let strokes = self.input.take_strokes();
            self.input.take_edges();
            let clicked = std::mem::take(&mut self.clicked);
            // Why the player is going back, when they are.
            let mut give_up = None;
            if let Some(prompt) = conn.prompt.as_mut() {
                let mut answer = prompt.input(&strokes, self.input.shift());
                if answer.is_none()
                    && clicked
                    && let Some((mx, my)) = cursor
                {
                    answer = prompt.click(mx, my);
                }
                match answer {
                    Some(Answer::Create) => {
                        conn.prompt = None;
                        conn.net.create_account();
                    }
                    Some(Answer::Cancel) => give_up = Some("No account was created.".to_string()),
                    Some(Answer::Send(form)) => {
                        conn.prompt = None;
                        conn.net.send_registration(&form);
                    }
                    // Continuum's other way out of its form: leave the zone.
                    Some(Answer::Disconnect) => {
                        give_up = Some("Disconnected from the zone.".to_string());
                    }
                    None => {}
                }
            } else if strokes
                .iter()
                .any(|s| s.first_press() == Some(KeyCode::Escape))
            {
                give_up = Some("Cancelled".to_string());
            }
            let failed = conn.net.error.clone();
            if give_up.is_some() || failed.is_some() {
                // Say so to the zone. Dropping the session sends nothing, and a
                // zone holding a login open for an answer would otherwise wait
                // out the timeout for one that is not coming.
                if failed.is_none() {
                    conn.net.disconnect();
                }
                // Back to the form if there was one; otherwise this was the whole run.
                let Screen::Connecting(conn) = std::mem::replace(&mut run.screen, Screen::Empty)
                else {
                    unreachable!()
                };
                let Connecting {
                    art, atlas, login, ..
                } = *conn;
                match (login, failed) {
                    (Some(mut login), err) => {
                        login.error = err.or(give_up);
                        run.screen = Screen::Login(Box::new(LoginScreen {
                            login,
                            art,
                            atlas,
                            browser: crate::game::zones::ZoneBrowser::open(
                                &self.options.directories,
                            ),
                            spots: Spots::default(),
                            recall: Default::default(),
                            hold: None,
                            held_for_command_line: false,
                        }));
                    }
                    (None, Some(err)) => return self.fail(event_loop, err),
                    (None, None) => {
                        if let Some(why) = give_up {
                            log::info!("{why}");
                        }
                        event_loop.exit();
                        return;
                    }
                }
            }
        }
        if let Screen::Connecting(conn) = &mut run.screen
            && conn.net.ready()
        {
            let Screen::Connecting(conn) = std::mem::replace(&mut run.screen, Screen::Empty) else {
                unreachable!()
            };
            // Kept for the way back: leaving the game returns to this form.
            let conn = *conn;
            // The zone has let us in, so the password was right: now, and only
            // now, it is remembered (or a remembered one forgotten).
            if let Some(login) = &conn.login
                && let Some(store) = self.vault.store()
            {
                crate::game::remember::settle(&store, login);
            }
            run.front_end = conn.login;
            let audio = if audio_wanted {
                Audio::new(&self.dir, self.options.volume)
            } else {
                None
            };
            match Sandbox::new_online(&mut run.renderer, &self.dir, conn.net, run.scale, audio) {
                Ok(mut s) => {
                    s.aim_bot = self.options.autopilot;
                    s.scripted = self.options.send.clone();
                    s.open_screen(self.options.open_screen);
                    // `--lvz` applies online too, so a zone's own file can be tried
                    // against a real arena (and so an arena change has something to
                    // tear down on a zone that serves none).
                    for path in &self.options.lvz {
                        match oss_assets::locate::read_file(path) {
                            Ok(data) => s.load_lvz(&path.display().to_string(), &data),
                            Err(e) => log::warn!("{e}"),
                        }
                    }
                    s.set_pack_prefs(pack_prefs_path(&self.options));
                    if self.options.pack_watch {
                        s.watch_packs();
                    }
                    for path in &self.options.packs {
                        s.load_local_pack(path);
                    }
                    load_personal(&self.options, &mut s);
                    set_up_game(&self.options, self.banner_held.as_ref(), &mut s);
                    run.screen = Screen::Game(Box::new(s));
                    run.lettering.release(&mut run.renderer);
                    // In: the page can take its loading screen down.
                    #[cfg(target_arch = "wasm32")]
                    crate::web::loading_stage("playing", "", 100);
                }
                Err(e) => return self.fail(event_loop, e),
            }
        }

        // The title follows the connection: set when it starts, again whenever
        // a redirect moves it to another zone, and back to the bare name when a
        // failed connection returns to the form.
        let zone = match &run.screen {
            Screen::Connecting(conn) => Some(conn.net.connection().0),
            Screen::Game(game) => game.zone_address(),
            _ => None,
        };
        if !matches!(self.options.mode, Mode::Replay(_)) {
            match zone {
                Some(zone) if self.titled.as_deref() != Some(zone) => {
                    run.window.set_title(&window_title(zone, &self.zone_names));
                    self.titled = Some(zone.to_owned());
                }
                None if self.titled.is_some() && matches!(run.screen, Screen::Login(_)) => {
                    run.window.set_title("Open SubSpace");
                    self.titled = None;
                }
                _ => {}
            }
        }

        let stars = match &mut run.screen {
            Screen::Game(game) => {
                // Also for a game that began while hidden, which had no
                // `Occluded` event of its own.
                game.set_hidden(run.occluded);
                if self.settings.is_none() {
                    // A click on the Esc menu becomes the keystroke that row
                    // answers to, put on the queue in front of everything the
                    // keyboard sent, so the menu reads it as a key and never
                    // learns a pointer was involved.
                    if std::mem::take(&mut self.clicked)
                        && let Some((mx, my)) = cursor
                        && let Some(stroke) = game.click(mx, my)
                    {
                        self.input.press(stroke);
                        // A click is a press and a release. Without the release
                        // the key stays held as far as the key table knows, and
                        // the real key does nothing until the window loses focus.
                        if let Some(key) = stroke.key {
                            self.input.release(key);
                        }
                    }
                    game.pointer(cursor, std::mem::take(&mut self.released));
                    game.right_button(
                        cursor,
                        std::mem::take(&mut self.right_clicked),
                        std::mem::take(&mut self.right_released),
                    );
                    game.update(&mut self.input);
                } else {
                    // The world keeps running; your ship idles while the screen is open.
                    let mut idle = idle_input(&self.input);
                    game.update(&mut idle);
                }
                if settle_game(&mut self.options, &mut self.banner_held, game) {
                    game.disconnect();
                    // In a browser the page around the game is its front end:
                    // the run ends and the page takes over (`ossGameEnded`).
                    // The client's own front end there would be a dead end, a
                    // zone list the browser cannot fetch and no way back.
                    #[cfg(target_arch = "wasm32")]
                    event_loop.exit();
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Err(e) = self.back_to_front_end() {
                        return self.fail(event_loop, e);
                    }
                    return;
                }
                // A lost connection ends a browser run at once, with why, so the
                // page can say so plainly. The desktop client stays in the arena
                // with the reason in chat, as the originals do.
                #[cfg(target_arch = "wasm32")]
                if let Some(why) = game.lost() {
                    let why = format!("The connection to the zone was lost: {why}.");
                    return self.fail(event_loop, why);
                }
                if std::mem::take(&mut game.open_settings) {
                    self.settings = Some(SettingsUi::new(current_config(&self.options)));
                }
                if std::mem::take(&mut game.screenshot_request) {
                    match screenshot_path(self.options.settings_path.as_deref()) {
                        Ok(path) => {
                            game.message(format!("Screenshot: {}", path.display()), color::GREEN);
                            run.renderer.capture = Some(path);
                        }
                        Err(e) => game.message(format!("Can't save a screenshot: {e}"), color::RED),
                    }
                }
                draw.then(|| {
                    let at = web_time::Instant::now();
                    let stars = game.draw(&mut run.renderer);
                    let took = at.elapsed();
                    run.renderer.perf().record(crate::gfx::Stage::Draw, took);
                    stars
                })
            }
            Screen::Connecting(_) | Screen::Login(_) if !draw => None,
            Screen::Login(ls) => {
                let c = Canvas::new(
                    &ls.art,
                    ls.atlas,
                    run.renderer.size(),
                    run.scale,
                    (0.0, 0.0),
                );
                let view = crate::game::lobby::View {
                    login: &ls.login,
                    browser: &ls.browser,
                    cursor,
                    scale: run.scale,
                    form_kept: self.options.login_file.is_some(),
                    music: self.music.is_some().then_some(self.music_track),
                    art: &ls.art,
                    canvas: &c,
                };
                run.lobby.draw(&mut run.renderer, &view, &mut ls.spots);
                if let Some(front) = self.front_banner.as_mut() {
                    let t_ms = run.started.elapsed().as_millis() as u64;
                    let animate =
                        crate::game::banner_seq::PlayerOptions::from_display(&self.options.display)
                            .animate;
                    front
                        .editor
                        .draw(&c, &mut run.renderer, cursor, t_ms, animate);
                }
                if let Some((intro, since)) = run.intro.as_mut() {
                    intro.draw(&mut run.renderer, &c, since.elapsed().as_secs_f32());
                }
                None
            }
            Screen::Connecting(conn) => {
                let c = Canvas::new(
                    &conn.art,
                    conn.atlas,
                    run.renderer.size(),
                    run.scale,
                    (0.0, 0.0),
                );
                let t = conn.since.elapsed().as_secs_f32();
                conn.warp
                    .draw(&c, &mut run.renderer, &mut run.lettering, &conn.net, t);
                if let Some(prompt) = conn.prompt.as_mut() {
                    prompt.draw(&c, &mut run.renderer, cursor);
                }
                None
            }
            Screen::Empty => None,
        };

        if !draw {
            return;
        }
        let screenshot_due = self.options.screenshot.is_some()
            && run.started.elapsed().as_secs_f32() >= self.options.screenshot_at;
        if screenshot_due && !run.captured && run.renderer.capture.is_none() {
            run.renderer.capture = self.options.screenshot.clone();
            run.captured = true;
        }
        if let Some(ui) = self.settings.as_mut() {
            draw_settings(ui, &run.screen, &mut run.renderer, run.scale, cursor);
        }
        match run.renderer.render(stars, 0.0) {
            Ok(()) | Err(FrameError::Skip) => {}
            Err(FrameError::Fatal(e)) => return self.fail(event_loop, e),
        }
        run.renderer.perf().frame_done(frame_at.elapsed());
        if let Some(at) = self.options.quit_at
            && run.started.elapsed().as_secs_f32() >= at
        {
            log::info!("--quit-at {at}: leaving");
            leave_zone(&mut run.screen);
            event_loop.exit();
            return;
        }
        // A skipped frame (e.g. occluded window) keeps the capture pending.
        if run.captured && run.renderer.capture.is_none() {
            leave_zone(&mut run.screen);
            event_loop.exit();
            return;
        }
        run.window.request_redraw();
    }
}

fn load_art(dir: &AssetDirs, renderer: &mut Renderer) -> Result<(Art, TextureId), String> {
    let (art, size, pixels) = art::load(dir, None)?;
    let atlas = renderer.create_texture(size, size, &pixels);
    Ok((art, atlas))
}

/// Draws the settings window over whichever screen opened it, with that
/// screen's artwork, at the interface scale ([`SettingsUi::scale`]). The
/// pointer arrives in the pixel scale's units and is converted here.
fn draw_settings(
    ui: &mut SettingsUi,
    screen: &Screen,
    r: &mut Renderer,
    scale: u32,
    cursor: Option<(f32, f32)>,
) {
    let (art, atlas) = match screen {
        Screen::Login(ls) => (&ls.art, ls.atlas),
        Screen::Connecting(conn) => (&conn.art, conn.atlas),
        Screen::Game(game) => game.artwork(),
        Screen::Empty => return,
    };
    let cursor = cursor.map(|p| ui.pointer(r.size(), scale, p));
    let mut c = Canvas::new(art, atlas, r.size(), ui.scale(r.size(), scale), (0.0, 0.0));
    // In the palette being chosen, so a player picking one for their eyes sees
    // it before saving it rather than after.
    c.tints = ui.cfg.palette.text_tints();
    ui.draw(&c, r, cursor);
}

/// The lines the client logs at start about its security: the mechanisms it
/// supports, weakest first, and the order `auto` tries them in. Both are read
/// from [`Options::supplied`]'s mechanisms.
pub fn startup_lines(options: &Options) -> [String; 2] {
    oss_session::security::startup_lines(&options.supplied.mechanisms)
}

/// Saving with no settings file: a browser keeps the settings itself; a
/// desktop without a settings folder applies them for this run only.
fn saved_without_folder(ui: &mut SettingsUi, text: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        use oss_session::store::BlobStore;
        let (area, key) = crate::web::storage::SETTINGS;
        match crate::web::storage::area(area).write(key, text.as_bytes()) {
            Ok(()) => {
                ui.mark_saved();
                "Saved in this browser".into()
            }
            Err(e) => format!("Applied for this visit only: {e}"),
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = text;
        ui.mark_saved();
        "No settings folder; applied for this session only".into()
    }
}

/// What the settings window opens on: the settings file's own values, never the
/// command line's (see [`Options::saved`]).
fn current_config(o: &Options) -> crate::config::Config {
    o.saved.clone()
}

/// An Esc-menu display switch was flipped in game: kept in the settings
/// file (or the browser's store) at once, with the rest of the file as it
/// was saved, so the next run starts the same way. The error says why the
/// file couldn't be written.
fn save_display(options: &mut Options, display: crate::config::Display) -> Result<(), String> {
    options.display = display;
    options.saved.display = display;
    write_settings(options, "the display switches")
}

/// Writes the settings file (or the browser's store) from
/// [`Options::saved`], to keep `what` ("the display switches", say,
/// for the log). The error says why it couldn't be.
pub(crate) fn write_settings(options: &Options, what: &str) -> Result<(), String> {
    let text = options.saved.to_text(&options.supplied.mechanisms);
    if let Some(path) = &options.settings_path {
        return std::fs::write(path, text).map_err(|e| {
            log::warn!("couldn't save {what} in the settings: {e}");
            e.to_string()
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        use oss_session::store::BlobStore;
        let (area, key) = crate::web::storage::SETTINGS;
        if let Err(e) = crate::web::storage::area(area).write(key, text.as_bytes()) {
            log::warn!("couldn't save {what} in the settings: {e}");
            return Err(e.to_string());
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = text;
    Ok(())
}

/// What every game takes from the options, however it was entered: the
/// player's macros, palette, scales, switches, HUD layout and banner (the
/// file, and a banner held because it isn't in one,
/// [`crate::game::banner_front::hand_banner`]).
fn set_up_game(
    options: &Options,
    held: Option<&crate::game::banner_seq::Sequence>,
    s: &mut Sandbox,
) {
    s.macros = options.macros.clone();
    s.palette = options.palette;
    s.ui_scale_extra = options.ui_scale;
    s.view_cap_local = options.view_cap;
    s.set_cosmetics(options.cosmetics);
    s.lighting_caps = options.lighting;
    s.display = options.display;
    s.hud = options.saved.hud.clone();
    crate::game::banner_front::hand_banner(options, held, s);
}

/// [`settle_display`], then keeps the game's banner if it is newer than its
/// file (none could be written), for the start-up screen and the next game;
/// one in its file is dropped. Whether the game is being left.
pub(crate) fn settle_game(
    options: &mut Options,
    held: &mut Option<crate::game::banner_seq::Sequence>,
    game: &mut Sandbox,
) -> bool {
    let leaving = settle_display(options, game);
    *held = game.unsaved_banner();
    leaving
}

/// Whether the start-up screen's own keys, clicks and wheel are held back
/// this frame: a window over it, the settings or the banner editor, has
/// them, and the form and the zone list under it must not change.
fn lobby_blocked(
    settings: Option<&SettingsUi>,
    front: Option<&crate::game::banner_front::FrontBanner>,
) -> bool {
    settings.is_some() || front.is_some()
}

/// The wheel over the zone list scrolls it and picks the zone it lands on,
/// unless the lobby is blocked ([`lobby_blocked`]). Whether it scrolled.
fn lobby_wheel(
    login: &mut Login,
    browser: &mut crate::game::zones::ZoneBrowser,
    over_list: bool,
    rows: i32,
    blocked: bool,
) -> bool {
    if blocked || !over_list {
        return false;
    }
    browser.scroll_by(rows);
    login.focus_zones();
    if let Some(z) = browser.zones.get(browser.selected) {
        login.server.clone_from(&z.address);
        login.follow_list = false;
        login.error = None;
    }
    true
}

/// What a click on `spot` chooses, through the same door the keys use:
/// `Some` for the spots that are choices rather than changes (with the
/// choice, which Play may still refuse), `None` for the rest.
fn clicked_choice(spot: Option<Spot>, login: &mut Login) -> Option<Option<Choice>> {
    Some(match spot? {
        Spot::Play => login.play(),
        Spot::Quit => Some(Choice::Quit),
        Spot::Options => Some(Choice::Options),
        Spot::Sandbox => Some(Choice::Sandbox),
        Spot::Banner => Some(Choice::Banner),
        Spot::RefreshZones => Some(Choice::RefreshZones),
        Spot::Track => Some(Choice::SwitchTrack),
        Spot::Field(_) | Spot::Ship(_) | Spot::Spectate | Spot::Zone(_) | Spot::Order(_) => {
            return None;
        }
    })
}

/// After the game's update: saves a display switch the player flipped, the
/// HUD layout they changed, or the banner they made, and says whether the
/// game is being left. The save comes first, so a switch flipped on the way
/// out is kept.
pub(crate) fn settle_display(options: &mut Options, game: &mut Sandbox) -> bool {
    let hud = std::mem::take(&mut game.hud_changed);
    if hud {
        options.saved.hud = game.hud.clone();
    }
    let banner = game.banner_to_save.take();
    let mut wrote_banner = false;
    if let Some(seq) = &banner {
        wrote_banner = keep_banner(options, game, seq);
    }
    if std::mem::take(&mut game.display_changed) || hud || banner.is_some() {
        let written = save_display(options, game.display);
        if let Err(e) = written
            && wrote_banner
        {
            game.settings_not_written(&e);
        }
    }
    game.leave
}

/// `[profile] banner`'s file: a relative path is read from beside the
/// settings file.
pub(crate) fn banner_path(file: &str, settings: Option<&std::path::Path>) -> PathBuf {
    let file = std::path::Path::new(file);
    match settings.and_then(std::path::Path::parent) {
        Some(dir) if file.is_relative() => dir.join(file),
        _ => file.to_path_buf(),
    }
}

/// The banner editor saved `seq`: its file goes in the settings folder, and
/// `[profile] banner` and `banner_hold` name it, so the next run sends it.
/// Whether the file was written. With no settings folder, or when the
/// write fails, the settings and this run's options keep the old file and
/// its hold, so a new game plays the old file as it was (this game holds
/// the new banner until it closes).
fn keep_banner(
    options: &mut Options,
    game: &mut Sandbox,
    seq: &crate::game::banner_seq::Sequence,
) -> bool {
    let dir = options
        .settings_path
        .as_deref()
        .and_then(std::path::Path::parent);
    let Some(path) = game.write_own_banner(seq, dir) else {
        return false;
    };
    options.banner = Some(path);
    options.banner_hold = seq.hold;
    options.saved.banner = Some(crate::game::sandbox::OWN_BANNER_FILE.into());
    options.saved.banner_hold = seq.hold;
    true
}

impl App {
    fn save_settings(&mut self) {
        let Some(ui) = self.settings.as_mut() else {
            return;
        };
        // The settings window doesn't edit the HUD layout, and its copy may
        // be older than a pin set with `?hud` while it was open.
        ui.cfg.hud = self.options.saved.hud.clone();
        let cfg = ui.cfg.clone();
        self.options.saved = cfg.clone();
        let path = self.options.settings_path.clone();
        ui.status = Some(match &path {
            Some(p) => match std::fs::write(p, cfg.to_text(&self.options.supplied.mechanisms)) {
                Ok(()) => {
                    ui.mark_saved();
                    format!("Saved to {}", p.display())
                }
                Err(e) => format!("Couldn't save: {e}"),
            },
            None => saved_without_folder(ui, &cfg.to_text(&self.options.supplied.mechanisms)),
        });
        // Apply what can change now.
        let o = &mut self.options;
        o.scale = cfg.scale;
        o.vsync = cfg.vsync;
        o.mute = cfg.mute;
        o.volume = cfg.volume;
        o.player_name = cfg.name.clone();
        o.bindings = cfg.bindings.clone();
        o.macros = cfg.macros.clone();
        o.palette = cfg.palette;
        o.ui_scale = cfg.ui_scale;
        o.view_cap = cfg.view_cap;
        o.cosmetics = cfg.cosmetics;
        o.lighting = cfg.lighting;
        o.display = cfg.display;
        o.banner = cfg
            .banner
            .as_deref()
            .map(|file| banner_path(file, o.settings_path.as_deref()));
        o.banner_hold = cfg.banner_hold;
        o.pad = cfg.pad.clone();
        self.input.set_bindings(cfg.bindings.clone());
        self.input.set_pad_bindings(cfg.pad.clone());
        if let Some(run) = self.running.as_mut() {
            // The present mode is a swapchain setting, which wgpu lets a
            // surface change between any two frames: vsync applies now.
            run.renderer.set_vsync(cfg.vsync);
            if cfg.fullscreen != o.fullscreen {
                run.window.set_fullscreen(
                    cfg.fullscreen
                        .then_some(winit::window::Fullscreen::Borderless(None)),
                );
            }
            // "From display" means take it from the display, which is a value
            // to work out now, not a setting to skip. Skipping it is what made
            // choosing 0 look as though it did nothing: the old scale stayed
            // until the next start. The same function the first frame used, so
            // the two cannot answer differently.
            let wanted = wanted_scale(cfg.scale, run.window.scale_factor(), run.renderer.size());
            run.scale = wanted;
            if let Screen::Game(game) = &mut run.screen {
                game.apply_settings(
                    Some(wanted),
                    cfg.volume,
                    cfg.macros.clone(),
                    cfg.palette,
                    cfg.ui_scale,
                );
                game.view_cap_local = cfg.view_cap;
                game.set_cosmetics(cfg.cosmetics);
                game.lighting_caps = cfg.lighting;
                game.display = cfg.display;
                game.hud = cfg.hud.clone();
                game.banner_file = self.options.banner.clone();
                game.banner_hold = self.options.banner_hold;
            }
        }
        self.options.fullscreen = cfg.fullscreen;
    }
}

/// The pixel scale to run at: the one that was chosen, or the display's own
/// where nothing was -- lowered, one step at a time and never below 1, until
/// a surface `size` pixels large gives the HUD at least [`MIN_HUD`] units.
/// A chosen scale is used as chosen, whatever the HUD comes to.
///
/// `None` is the settings window's "from display" (0 in the file). It is a
/// value to resolve, not a setting to leave alone -- treating it as the latter
/// is what made choosing 0 appear to do nothing, because the old scale simply
/// stayed.
/// Used both for the first frame and when the settings are saved, so the two
/// cannot disagree.
fn wanted_scale(chosen: Option<u32>, display_factor: f64, size: (u32, u32)) -> u32 {
    if let Some(s) = chosen {
        return s.clamp(1, 8);
    }
    let mut s = (display_factor.round().max(1.0) as u32).clamp(1, 8);
    while s > 1 && (size.0 / s < MIN_HUD.0 || size.1 / s < MIN_HUD.1) {
        s -= 1;
    }
    s
}

/// Works the automatic scale out again for a window now `size` pixels on a
/// display of `display_factor`, where no scale is `chosen`: `scale` is the
/// one last worked out, and `game` the game's, if one is running. The game
/// follows the new scale unless the player has zoomed it (with Ctrl +/-) away
/// from the last one, in which case the zoom is theirs and kept. A chosen
/// scale changes nothing here. Known limit: a zoom equal to the last scale
/// can't be told from no zoom, so it follows the next refit.
fn refit_scale(
    chosen: Option<u32>,
    display_factor: f64,
    size: (u32, u32),
    scale: &mut u32,
    game: Option<&mut u32>,
) {
    if chosen.is_some() {
        return;
    }
    let wanted = wanted_scale(None, display_factor, size);
    if wanted == *scale {
        return;
    }
    if let Some(g) = game.filter(|g| **g == *scale) {
        *g = wanted;
    }
    *scale = wanted;
}

/// The smallest HUD, in units, that the automatic scale leaves: Continuum's
/// smallest mode, for which the client's HUD and the windows that packs draw
/// are laid out. On a display with a scale factor of 2, an
/// 800x600 window would otherwise give the HUD only 400x300 (oss-client#707).
const MIN_HUD: (u32, u32) = (640, 480);

/// A new screenshot file: `screenshots/oss-YYYY-MM-DD-HHMMSS.png` beside the
/// settings file (or in the current folder).
fn screenshot_path(settings: Option<&std::path::Path>) -> std::io::Result<PathBuf> {
    let dir = settings
        .and_then(std::path::Path::parent)
        .map_or_else(|| PathBuf::from("screenshots"), |d| d.join("screenshots"));
    std::fs::create_dir_all(&dir)?;
    let secs = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let stamp = utc_stamp(secs);
    for n in 0..100 {
        let name = if n == 0 {
            format!("oss-{stamp}.png")
        } else {
            format!("oss-{stamp}-{n}.png")
        };
        let path = dir.join(name);
        if !path.exists() {
            return Ok(path);
        }
    }
    Err(std::io::Error::other("too many screenshots this second"))
}

/// `YYYY-MM-DD-HHMMSS` (UTC) for seconds since 1970.
fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Days to civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// The parts of a connection that come from the settings file rather than from the
/// command line or the form. Both ways into a zone go through here, so neither can
/// be given a different set by accident.
fn apply_settings(o: &Options, opts: &mut ServerOptions) {
    opts.security = o.security.clone();
    opts.known_servers = known_servers_path(o);
    opts.identities = identities_path(o);
    opts.machine_id_file = o
        .settings_path
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(|d| d.join(oss_session::machine::MACHINE_ID_FILE));
}

/// `identities.txt` beside the settings file for your OpenSec identity keys, unless
/// identities are off.
fn identities_path(o: &Options) -> Option<PathBuf> {
    let dir = o.settings_path.as_deref()?.parent()?;
    o.identity.then(|| dir.join("identities.txt"))
}

/// `packs.txt` beside the settings file, for the Packs menu's choices.
fn pack_prefs_path(o: &Options) -> Option<PathBuf> {
    o.settings_path
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(|d| d.join("packs.txt"))
}

/// The player's personal-packs folder in the settings folder (pack-format
/// "Personal packs"), never the cache: no zone can fill or empty it. None
/// where settings aren't kept in a folder (the browser).
fn personal_packs_dir(o: &Options) -> Option<PathBuf> {
    o.settings_path
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(|d| d.join(oss_session::personal::FOLDER))
}

/// Puts the player's personal packs in `s`: the folder in the settings
/// folder ([`personal_packs_dir`]), or, in a browser, the page's
/// `personal-packs` area in its place (oss-client#628).
fn load_personal(o: &Options, s: &mut crate::game::sandbox::Sandbox) {
    match personal_packs_dir(o) {
        Some(dir) => s.load_personal_packs(&dir),
        None => load_browser_personal(s),
    }
}

#[cfg(target_arch = "wasm32")]
fn load_browser_personal(s: &mut crate::game::sandbox::Sandbox) {
    s.load_personal_store(crate::web::storage::personal_packs());
}

/// No folder and no browser (settings not kept): no personal packs.
#[cfg(not(target_arch = "wasm32"))]
fn load_browser_personal(_: &mut crate::game::sandbox::Sandbox) {}

/// `known_servers.txt` beside the settings file, for OpenSec keys.
/// The input the game runs on while one of the client's screens (Settings,
/// the zone list) is open: nothing held, so the ship idles, but the player's
/// own bindings. The keys packs may not bind are worked out from them, so an
/// action on a key the player freed of its game control keeps it.
pub(crate) fn idle_input(input: &InputState) -> InputState {
    InputState::new(input.bindings.clone())
}

fn known_servers_path(o: &Options) -> Option<PathBuf> {
    o.settings_path
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(|d| d.join("known_servers.txt"))
}

/// The resolution a zone is sent on connecting, for both ways in: the
/// window's size as the surface is configured for it (kept within the GPU's
/// largest texture, [`Renderer::within_limit`]), or the surface's drawn size
/// while the window reads 0 x 0 ([`zone_resolution`]).
fn connect_resolution(
    window: &Window,
    renderer: &Renderer,
    scale: u32,
    cap: (u16, u16),
) -> (u16, u16) {
    zone_resolution(
        renderer.within_limit(window.inner_size().into()),
        renderer.drawn_size(),
        scale,
        cap,
    )
}

/// The resolution a zone is sent on connecting: the view worked out from the
/// window's `inner` size or, while that is 0 across (a browser before winit's
/// first resize, about a second after start), from the `surface`'s drawn
/// size ([`Renderer::drawn_size`]), which starts at the canvas as drawn
/// ([`crate::gfx`]'s first size). Never from 0x0 while the surface knows
/// better (oss-client#646); still 0x0, as before, while neither has a size.
fn zone_resolution(
    inner: (u32, u32),
    surface: (u32, u32),
    scale: u32,
    cap: (u16, u16),
) -> (u16, u16) {
    let drawn = if inner.0 > 0 && inner.1 > 0 {
        inner
    } else {
        surface
    };
    view::world_rect(drawn, scale, cap).resolution()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// oss-client#646: before a browser's first resize the window reads 0x0,
    /// and the zone is sent the resolution of the canvas as drawn, the
    /// surface's size; once the window has a size, it is the window's.
    #[test]
    fn a_connect_before_the_first_resize_sends_the_canvas_resolution() {
        let cap = (1920, 1080);
        let drawn = view::world_rect((1810, 1016), 1, cap).resolution();
        assert_ne!(drawn, view::world_rect((0, 0), 1, cap).resolution());
        assert_eq!(zone_resolution((0, 0), (1810, 1016), 1, cap), drawn);
        assert_eq!(zone_resolution((0, 600), (1810, 1016), 1, cap), drawn);
        assert_eq!(
            zone_resolution((1280, 800), (1810, 1016), 1, cap),
            view::world_rect((1280, 800), 1, cap).resolution()
        );
        // No size anywhere yet: 0x0's resolution, as before #646.
        assert_eq!(
            zone_resolution((0, 0), (0, 0), 1, cap),
            view::world_rect((0, 0), 1, cap).resolution()
        );
    }

    /// The browser build's window is made inactive, so winit doesn't focus
    /// its canvas with a plain `focus()`, which scrolled the page to its end,
    /// and is focused at once with `preventScroll` instead (oss-client#665).
    /// The browser can't run here, so this reads the source.
    #[test]
    fn the_browser_canvas_is_focused_without_scrolling() {
        let source = include_str!("app.rs");
        let code = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let web = code.split("let mut attrs = {").nth(1).unwrap();
        let web = web.split("};").next().unwrap();
        assert!(
            web.contains(".with_active(false)"),
            "the web window is inactive"
        );
        let made = code
            .split("event_loop.create_window(attrs)")
            .nth(1)
            .unwrap();
        let made = made.split("spawn_local").next().unwrap();
        assert!(
            made.contains("crate::web::focus_canvas(&window);"),
            "the canvas is focused once the window is made"
        );
        let focus = include_str!("web/mod.rs");
        let focus = focus.split("pub(crate) fn focus_canvas").nth(1).unwrap();
        let focus = focus.split("\n}\n").next().unwrap();
        for part in [
            "window.canvas()",
            "\"preventScroll\"",
            "JsValue::TRUE",
            "\"focus\"",
            "call1(canvas, &options)",
        ] {
            assert!(focus.contains(part), "focus_canvas: {part}");
        }
        // and the pages that focus the canvas themselves do so too
        for (name, page) in [
            ("play.mjs", include_str!("../../../web/play.mjs")),
            ("preview.mjs", include_str!("../../../web/preview.mjs")),
        ] {
            assert!(
                !page.contains(".focus()"),
                "{name} focuses without preventScroll"
            );
            assert!(page.contains(".focus({ preventScroll: true })"), "{name}");
        }
    }

    /// Both ways into a zone (one named at start, and the login screen's
    /// connect) work out its resolution with [`connect_resolution`], which
    /// alone reads the window's size for it, kept within the largest texture
    /// as the surface is (oss-client#659): neither reads
    /// `window.inner_size()` on its own (oss-client#646).
    #[test]
    fn every_connect_takes_the_drawn_resolution() {
        let source = include_str!("app.rs");
        let code = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let connects: Vec<&str> = code.split("Online::connect(").skip(1).collect();
        assert_eq!(connects.len(), 2, "the ways into a zone");
        for (i, before) in code.split("Online::connect(").take(2).enumerate() {
            let last = before.rsplit("let res = ").next().unwrap();
            assert!(
                last.trim_start().starts_with("connect_resolution("),
                "connect {i} works out res with connect_resolution"
            );
        }
        // read twice: in connect_resolution, and to scale the pointer to the
        // surface (oss-client#659)
        assert_eq!(code.matches("inner_size()").count(), 2);
        let helper = code.split("fn connect_resolution(").nth(1).unwrap();
        let body = helper.split("\n}\n").next().unwrap();
        assert!(
            body.contains("renderer.within_limit(window.inner_size().into())")
                && body.contains("renderer.drawn_size()")
        );
        let pointer = code.split("WindowEvent::CursorMoved").nth(1).unwrap();
        let pointer = pointer.split("WindowEvent::CursorLeft").next().unwrap();
        for part in [
            "crate::gfx::pointer_window(run.window.inner_size().into(), &run.window)",
            "crate::gfx::window_to_surface(",
            "run.renderer.size()",
            "let at = ((x / scale) as f32, (y / scale) as f32);",
        ] {
            assert!(pointer.contains(part), "the pointer: {part}");
        }
    }

    /// The page is told the stage, the status line and the download's percent,
    /// `prompt` while the zone waits on a question, and each change once.
    #[test]
    fn the_page_hears_each_change_of_the_way_in_once() {
        use crate::game::online::Stage;
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        let mut net = Online::detached(session);
        let mut told = Told::default();
        net.status = "Connecting...".into();
        assert!(told.tell(loading_note(&net, false)));
        assert_eq!(told.0, Some(("connect", "Connecting...".to_string(), -1)));
        assert!(!told.tell(loading_note(&net, false)), "no repeats");

        net.stage = Stage::SignIn;
        assert!(told.tell(loading_note(&net, false)));
        assert_eq!(told.0.as_ref().map(|n| n.0), Some("signin"));

        // The zone offers to create the name: the box is up.
        assert!(told.tell(loading_note(&net, true)));
        assert_eq!(told.0.as_ref().map(|n| n.0), Some("prompt"));

        net.stage = Stage::Download;
        for (progress, percent) in [(0.0, 0), (0.416, 42), (1.0, 100)] {
            net.progress = Some(progress);
            assert!(told.tell(loading_note(&net, false)));
            assert_eq!(
                told.0.as_ref().map(|n| (n.0, n.2)),
                Some(("download", percent))
            );
        }
        assert!(!told.tell(loading_note(&net, false)), "no repeats");
    }

    /// Between a browser's frames the game runs again once 4 ms have passed
    /// since it last ran, drawn or not, and sleeps until then otherwise.
    #[test]
    fn the_game_runs_between_draws_every_few_ms() {
        let every = std::time::Duration::from_millis(4);
        let ran = web_time::Instant::now();
        let ms = |n| ran + std::time::Duration::from_millis(n);
        assert_eq!(next_step_between_draws(ran, ms(0), every), Some(ms(4)));
        assert_eq!(next_step_between_draws(ran, ms(3), every), Some(ms(4)));
        assert_eq!(next_step_between_draws(ran, ms(4), every), None);
        assert_eq!(next_step_between_draws(ran, ms(40), every), None);
        // Natively the loop polls instead, as it always has.
        assert_eq!(STEP_BETWEEN_DRAWS.is_some(), cfg!(target_arch = "wasm32"));
    }

    /// A HUD pin the player set (`?hud pin`) is written to the settings
    /// file with the rest of it, and read back from there.
    #[test]
    fn a_hud_pin_is_saved() {
        let dir = std::env::temp_dir().join(format!("oss-client-hud-pin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let file = dir.join("settings.ini");
        std::fs::write(&file, "[video]\nscale = 2\n").expect("written");
        let args = ["--config", file.to_str().expect("a path")];
        let mut o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .expect("parsed")
            .expect("not --help");
        let mut game = Sandbox::for_test();
        let pin = crate::config::parse_pin("at=bl,0,-40 side=96").expect("a pin");
        game.hud.pins.insert("radar".into(), pin);
        game.hud_changed = true;
        assert!(!settle_display(&mut o, &mut game), "not leaving");
        let text = std::fs::read_to_string(&file).expect("read back");
        std::fs::remove_dir_all(&dir).ok();
        assert!(text.contains("pin.radar = at=bl,0,-40 side=96"), "{text}");
        assert!(text.contains("scale = 2"), "the rest kept: {text}");
        let (back, _) = crate::config::Config::parse(&text);
        assert_eq!(back.hud.pins.get("radar"), Some(&pin));
        assert!(!game.hud_changed);
    }

    /// A display switch flipped in the same frame as leaving the game is
    /// still written to the settings file.
    #[test]
    fn a_switch_flipped_while_leaving_is_saved() {
        let dir = std::env::temp_dir().join(format!("oss-client-b250-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let file = dir.join("settings.ini");
        std::fs::write(&file, "[video]\nscale = 2\n").expect("written");
        let args = ["--config", file.to_str().expect("a path")];
        let mut o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .expect("parsed")
            .expect("not --help");
        let mut game = Sandbox::for_test();
        game.display.radar = false;
        game.display_changed = true;
        game.leave = true;
        assert!(settle_display(&mut o, &mut game), "leaving");
        let text = std::fs::read_to_string(&file).expect("read back");
        std::fs::remove_dir_all(&dir).ok();
        assert!(text.contains("radar = false"), "{text}");
        assert!(
            text.contains("scale = 2"),
            "the rest of the file kept: {text}"
        );
        assert!(!game.display_changed);
    }

    /// A test run's `--directory 127.0.0.1:4991` reached the lead's own
    /// settings file, twice, and the next ordinary start showed a local
    /// directory and no zones. The command line is for this run; the settings
    /// screen, and so its Save, starts from what the file said.
    ///
    /// This fails on the version before the fix, which built the screen's
    /// starting values from the merged options.
    #[test]
    fn the_command_line_is_never_saved_into_the_settings_file() {
        let dir = std::env::temp_dir().join(format!("oss-client-b108-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let file = dir.join("settings.ini");
        std::fs::write(
            &file,
            "[directory]
servers = dir.example:4990
[video]
scale = 3
",
        )
        .expect("written");
        let args = [
            "--config",
            file.to_str().expect("a path"),
            "--directory",
            "127.0.0.1:4991",
            "--scale",
            "1",
            "--mute",
        ];
        let o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .expect("parsed")
            .expect("not --help");
        std::fs::remove_dir_all(&dir).ok();

        // This run does what the command line asked.
        assert!(o.directories.iter().any(|d| d == "127.0.0.1:4991"));
        assert_eq!(o.scale, Some(1));
        assert!(o.mute);
        // What a Save would write is the file's own, untouched.
        let saved = current_config(&o).to_text(&o.supplied.mechanisms);
        assert!(!saved.contains("127.0.0.1"), "{saved}");
        assert!(saved.contains("servers = dir.example:4990"), "{saved}");
        assert!(saved.contains("scale = 3"), "{saved}");
        assert!(saved.contains("mute = false"), "{saved}");
    }

    /// A settings file naming a mechanism this build does not have keeps the
    /// word across a Save. It used to be read against a fixed list, dropped as
    /// unknown, and written back as `auto`, so saving any setting -- the
    /// volume, say -- quietly undid the player's choice. A build that does have
    /// the mechanism reads the same file and uses it.
    #[test]
    fn a_mechanism_named_in_the_settings_file_survives_a_save() {
        use oss_session::security::{Era, SecurityMode};

        let dir = std::env::temp_dir().join(format!("oss-client-keepword-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let file = dir.join("settings.ini");
        std::fs::write(
            &file,
            "[network]\nsecurity = dummy@example.org\n[audio]\nvolume = 40\n",
        )
        .expect("written");
        let args = || ["--config", file.to_str().expect("a path")].map(String::from);

        // A build without it: auto for this run, and the word kept.
        let o = crate::cli::options(args().into_iter())
            .expect("parsed")
            .expect("not --help");
        assert_eq!(o.security, SecurityMode::Auto);
        let mut cfg = current_config(&o);
        cfg.volume = 70;
        let saved = cfg.to_text(&o.supplied.mechanisms);
        assert!(saved.contains("security = dummy@example.org"), "{saved}");
        assert!(saved.contains("volume = 70"), "{saved}");
        std::fs::write(&file, &saved).expect("saved");

        // A build that registers it, reading the saved file: it is used.
        let mut supplied = Supplied::default();
        supplied
            .mechanisms
            .register(oss_session::test_zone::dummy_mechanism(
                "dummy@example.org",
                "Dummy",
                Era::Modern,
                2000,
            ))
            .unwrap();
        let o = crate::cli::options_with(args().into_iter(), supplied)
            .expect("parsed")
            .expect("not --help");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(o.security.name(), "dummy@example.org");
        let saved = current_config(&o).to_text(&o.supplied.mechanisms);
        assert!(saved.contains("security = dummy@example.org"), "{saved}");
        assert!(
            saved.contains("; Or name one to use it alone: none, vie, dummy@example.org, opensec."),
            "{saved}"
        );
    }

    /// The client's start-up lines, exactly, for this repository's own build,
    /// and for one that registers a mechanism of middle strength.
    #[test]
    fn the_start_up_lines_are_exact() {
        let o = crate::cli::options(["--sandbox"].map(String::from).into_iter())
            .expect("parsed")
            .expect("not --help");
        assert_eq!(
            startup_lines(&o),
            [
                "Mechanisms supported: None, Subspace, OpenSecurity",
                "Automatic order: OpenSecurity, then Subspace",
            ]
        );

        let mut supplied = Supplied::default();
        supplied
            .mechanisms
            .register(oss_session::test_zone::dummy_mechanism(
                "dummy@example.org",
                "Dummy",
                oss_session::security::Era::Modern,
                2000,
            ))
            .unwrap();
        let o = crate::cli::options_with(["--sandbox"].map(String::from).into_iter(), supplied)
            .expect("parsed")
            .expect("not --help");
        assert_eq!(
            startup_lines(&o),
            [
                "Mechanisms supported: None, Subspace, Dummy, OpenSecurity",
                "Automatic order: OpenSecurity, then Dummy, then Subspace",
            ]
        );
    }

    /// "The scale number doesn't seem to stick or even take effect" -- the
    /// second half of that was choosing 0, which resolved to nothing at all.
    #[test]
    fn zero_means_the_display_rather_than_no_change() {
        // "From display" reaches here as `None`, and must come back as a real
        // scale. Returning the old one is what made the setting look dead.
        let big = (3840, 2160);
        assert_eq!(wanted_scale(None, 1.0, big), 1, "an ordinary display");
        assert_eq!(wanted_scale(None, 2.0, big), 2, "a high-DPI one");
        assert_eq!(wanted_scale(None, 1.5, big), 2, "rounded, not truncated");
        assert_eq!(
            wanted_scale(None, 0.0, big),
            1,
            "never zero, whatever is asked"
        );
        // A chosen scale is kept, and kept inside what the renderer accepts.
        assert_eq!(wanted_scale(Some(3), 1.0, big), 3);
        assert_eq!(wanted_scale(Some(99), 1.0, big), 8);
        assert_eq!(
            wanted_scale(Some(0), 2.0, big),
            1,
            "0 as a value, not as None"
        );
    }

    /// oss-client#707: the display's scale leaves the HUD at least 640x480
    /// units, lowered a step at a time; a chosen scale is used as chosen.
    #[test]
    fn the_display_scale_leaves_the_hud_at_least_640_by_480() {
        assert_eq!(
            wanted_scale(None, 2.0, (800, 600)),
            1,
            "400x300 is too small"
        );
        assert_eq!(wanted_scale(None, 2.0, (1280, 960)), 2, "exactly 640x480");
        assert_eq!(
            wanted_scale(None, 2.0, (1279, 960)),
            1,
            "a pixel short across"
        );
        assert_eq!(
            wanted_scale(None, 2.0, (1280, 959)),
            1,
            "a pixel short down"
        );
        assert_eq!(wanted_scale(None, 3.0, (1920, 1080)), 2, "a step at a time");
        assert_eq!(wanted_scale(None, 1.0, (640, 480)), 1);
        assert_eq!(wanted_scale(None, 1.0, (320, 240)), 1, "never below 1");
        assert_eq!(
            wanted_scale(None, 2.0, (0, 0)),
            1,
            "a browser before its first resize"
        );
        assert_eq!(wanted_scale(Some(2), 1.0, (800, 600)), 2, "chosen, so kept");
    }

    /// oss-client#707 review: a resize or a change of display works the
    /// automatic scale out again. The game follows it unless the player has
    /// zoomed away from the last one; a chosen scale is left alone.
    #[test]
    fn a_resize_or_display_change_refits_the_automatic_scale() {
        let refit = |chosen, factor, size, scale: u32, game: Option<u32>| {
            let (mut scale, mut game) = (scale, game);
            refit_scale(chosen, factor, size, &mut scale, game.as_mut());
            (scale, game)
        };
        // Growing the window on a factor-2 display: 1 to 2, and the game too.
        assert_eq!(refit(None, 2.0, (1280, 960), 1, Some(1)), (2, Some(2)));
        // Outside the game.
        assert_eq!(refit(None, 2.0, (1280, 960), 1, None), (2, None));
        // A zoom the player made (3, not the last scale 1) is kept.
        assert_eq!(refit(None, 2.0, (1280, 960), 1, Some(3)), (2, Some(3)));
        // Moved to a factor-1 display at the same size, which some platforms
        // report with no resize: down to 1.
        assert_eq!(refit(None, 1.0, (1280, 960), 2, Some(2)), (1, Some(1)));
        // Nothing changes when the scale is already right.
        assert_eq!(refit(None, 2.0, (1280, 960), 2, Some(5)), (2, Some(5)));
        // A chosen scale is never refitted, however small the window.
        assert_eq!(refit(Some(3), 2.0, (800, 600), 3, Some(3)), (3, Some(3)));
    }

    /// The zone's name between "Open SubSpace" and the address when the zone
    /// list has it; the address alone when it does not; and after a redirect,
    /// the new address looked up afresh.
    #[test]
    fn the_title_names_the_zone_when_the_list_does() {
        let names = vec![
            ("127.0.0.1:5000".to_string(), "Home Zone".to_string()),
            ("127.0.0.1:6000".to_string(), " ".to_string()),
        ];
        assert_eq!(
            window_title("127.0.0.1:5000", &names),
            "Open SubSpace — Home Zone — 127.0.0.1:5000"
        );
        assert_eq!(
            window_title("10.0.0.9:5000", &names),
            "Open SubSpace — 10.0.0.9:5000",
            "typed by hand, or a redirect to an address the list does not hold"
        );
        assert_eq!(
            window_title("127.0.0.1:6000", &names),
            "Open SubSpace — 127.0.0.1:6000",
            "a blank name is no name"
        );
        assert_eq!(
            window_title("127.0.0.1:5000", &[]),
            "Open SubSpace — 127.0.0.1:5000",
            "straight in with --server: no list"
        );
    }

    #[test]
    fn utc_stamps() {
        assert_eq!(utc_stamp(0), "1970-01-01-000000");
        assert_eq!(utc_stamp(951_782_400), "2000-02-29-000000");
        assert_eq!(utc_stamp(1_798_765_432), "2027-01-01-010352");
    }
}

/// The start-up screen's banner editor as the app wires it: what holds the
/// lobby's input back, the rail's click, and the banner every game takes.
#[cfg(test)]
mod front_banner_tests {
    use super::*;
    use crate::game::banner_front::FrontBanner;
    use crate::game::banner_seq::{DEFAULT_HOLD, Sequence};
    use crate::game::zones::ZoneBrowser;

    fn palette() -> crate::game::banner::Palette {
        let mut p = [[0u8; 3]; 256];
        p[5] = [200, 10, 10];
        p
    }

    fn options(tag: &str) -> (PathBuf, Options) {
        let dir = std::env::temp_dir().join(format!(
            "oss-front-wiring-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.ini");
        std::fs::write(&settings, "[video]\nscale = 2\n").unwrap();
        let args = ["--config", settings.to_str().unwrap()];
        let o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .unwrap()
            .unwrap();
        (dir, o)
    }

    fn held() -> Sequence {
        let mut f = [0u8; 96];
        f[0] = 5;
        Sequence {
            hold: DEFAULT_HOLD,
            frames: vec![f],
        }
    }

    /// The settings window or the editor holds the lobby back; with
    /// neither, it has its input.
    #[test]
    fn a_window_over_the_lobby_blocks_it() {
        let (dir, o) = options("blocked");
        let front = FrontBanner::open(&palette(), &o, None);
        let ui = SettingsUi::new(o.saved.clone());
        assert!(!lobby_blocked(None, None));
        assert!(lobby_blocked(None, Some(&front)));
        assert!(lobby_blocked(Some(&ui), None));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The wheel over the zone list, while the editor is up, leaves the
    /// list and the zone picked as they were: Enter afterwards plays the
    /// zone the player chose, not one the wheel landed on.
    #[test]
    fn the_wheel_under_the_editor_changes_nothing() {
        let zone = |name: &str, address: &str| oss_session::directory::ZoneInfo {
            name: name.into(),
            description: String::new(),
            address: address.into(),
            players: 1,
            ping_ms: None,
        };
        let mut browser = ZoneBrowser::open(&[]);
        browser.zones = vec![
            zone("Mine", "127.0.0.1:5000"),
            zone("Other", "127.0.0.1:5001"),
        ];
        let mut login = Login::default();
        login.server = "127.0.0.1:5000".into();
        login.follow_list = false;
        login.error = Some("kept".into());
        let before = login.clone();
        assert!(!lobby_wheel(&mut login, &mut browser, true, 1, true));
        assert_eq!(login, before);
        assert_eq!(browser.selected, 0);

        // Unblocked, the same wheel picks the next zone.
        assert!(lobby_wheel(&mut login, &mut browser, true, 1, false));
        assert_eq!(login.server, "127.0.0.1:5001");
        assert_eq!(login.error, None);
    }

    /// The rail's Banner entry chooses the editor, as F6 does; a click on
    /// a field is a change, not a choice.
    #[test]
    fn the_rail_click_opens_the_editor() {
        let mut login = Login::default();
        assert_eq!(
            clicked_choice(Some(Spot::Banner), &mut login),
            Some(Some(Choice::Banner))
        );
        assert_eq!(
            clicked_choice(
                Some(Spot::Field(crate::game::login::Field::Name)),
                &mut login
            ),
            None
        );
        assert_eq!(clicked_choice(None, &mut login), None);
        let (dir, o) = options("open");
        assert!(FrontBanner::open_on(Some(&palette()), &o, None).is_ok());
        assert_eq!(
            FrontBanner::open_on(None, &o, None).err(),
            Some(crate::game::banner_front::NO_PALETTE)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Every game the app makes is set up by [`set_up_game`], so each one
    /// gets the banner file and a held banner.
    #[test]
    fn every_game_takes_the_banner() {
        let source = include_str!("app.rs");
        let code = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let made =
            code.matches("Sandbox::new(").count() + code.matches("Sandbox::new_online(").count();
        let set_up = code
            .matches("set_up_game(&self.options, self.banner_held.as_ref(), &mut s);")
            .count();
        assert_eq!(made, 3, "the games the app makes");
        assert_eq!(set_up, made, "each is set up with the banner");

        let (dir, mut o) = options("setup");
        o.banner = Some(dir.join("oss-banner.png"));
        let mut s = Sandbox::for_test();
        set_up_game(&o, Some(&held()), &mut s);
        assert_eq!(s.banner_file, o.banner);
        assert_eq!(s.unsaved_banner(), Some(held()));
        let mut s = Sandbox::for_test();
        set_up_game(&o, None, &mut s);
        assert_eq!(s.unsaved_banner(), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// After each update the app keeps a game's unsaved banner, and drops
    /// one once the game has it in a file.
    #[test]
    fn the_app_keeps_what_the_game_could_not_write() {
        let (dir, mut o) = options("settle");
        let mut kept = None;
        let mut s = Sandbox::for_test();
        s.hold_unsaved_banner(held());
        assert!(!settle_game(&mut o, &mut kept, &mut s));
        assert_eq!(kept, Some(held()));
        let mut s = Sandbox::for_test();
        settle_game(&mut o, &mut kept, &mut s);
        assert_eq!(kept, None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
