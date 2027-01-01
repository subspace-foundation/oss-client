//! The settings file: video, audio, accessibility, networking, the player's name,
//! key and gamepad bindings, macro keys and directory servers.
//!
//! A small INI file (`oss-client.ini` in the user's config folder, or `--config`).
//! Missing entries keep their defaults, unknown or bad lines are reported and skipped,
//! and the file is created with every default written out (as a reference) the first
//! time the game runs. Command-line flags override it for that run, and are never
//! written into it.
//!
//! ```ini
//! [video]
//! scale = 0          ; 0 = from the display's DPI
//! [accessibility]
//! palette = standard ; or deuteranopia, protanopia, tritanopia, high_contrast
//! [keys]
//! gun = NoShift+ControlLeft, NoShift+ControlRight
//! mine = Shift+Tab
//! [macros]
//! Ctrl+F1 = 'on my way to %coord
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::hud_slots::{Anchor, Pin, Place, Slot};

use oss_session::security::{MechanismPolicy, MechanismRegistry};
use winit::keyboard::KeyCode;

use crate::audio::Category;
use crate::game::input::{Action, Binding, Bindings, Mods, PadBindings, PadButton};

pub const FILE_NAME: &str = "oss-client.ini";

/// The directory servers a fresh install asks for zones.
///
/// Measured on 2026-11-18, four rounds of queries through this client's own
/// directory code, and checked against the community's live status page and
/// the directories a current open-source zone server tells zones to register
/// with -- the same four in all three:
///
/// - `sscentral.trenchwars.org`: answered every time, with all 22 zones. One of
///   the two directories real Continuum has built in. First, for the full list.
/// - `sscentral.sscuservers.net`: answered every time, the fastest of the
///   reliable ones, and the other one built into Continuum -- but it listed 17
///   zones, missing five, among them the busiest zone in the game that day.
/// - `directory.poid.be`: all 22 and the fastest of all, but on and off: it
///   answered twice, then turned everyone away.
/// - `subspace.gamespec.org`: answered every time with 6 zones the others also
///   list. Kept as a fourth independent operator, for the day the first two
///   are both down.
///
/// **Directories do not all hold the same list**, which is why the client asks
/// every one of them at once and merges what comes back, rather than settling
/// on whichever answered. One that is down costs nothing but a note.
///
/// `ssdir.playsubspace.com` and `zones.sscentral.com`, shipped before, are gone:
/// neither answered a single query. The second's domain does not resolve, and
/// looking it up takes several seconds to fail.
///
/// Port 4990 is the client-facing one; zones register on 4991.
pub const DEFAULT_DIRECTORIES: [&str; 4] = [
    "sscentral.trenchwars.org:4990",
    "sscentral.sscuservers.net:4990",
    "directory.poid.be:4990",
    "subspace.gamespec.org:4990",
];

/// Looks and sounds that only this client sees or hears. None of them changes
/// what is sent to the zone or what anyone else sees, so a player in the same
/// arena on any other client is unaffected, and none of them changes how much
/// of the map is shown (the zone's view cap still holds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cosmetics {
    /// Bombs, mines and thors in flight leave a fading trail (`trail.bm2`).
    pub trails: bool,
    /// The engine sound rises in pitch with the ship's speed.
    pub engine_pitch: bool,
    /// The radar outlines the part of the map on screen.
    pub radar_view: bool,
    /// "Show cosmetics" is off (pack-format, "Cosmetic packs"): every
    /// player's ship skin is drawn as the stock ship (spec page
    /// `ship-visual`, "Skins"; other visuals, such as a larger hull, stay),
    /// and no `cosmetic = true` pack runs. Saved as `show_cosmetics`, the
    /// other way round; the old `stock_ships = true` still reads as hidden.
    pub hidden: bool,
    /// "Zone scripts": which of the zone's packs may run their scripts.
    /// Saved as `zone_scripts`. The zone is told nothing.
    pub zone_scripts: ZoneScripts,
}

/// "Zone scripts": whether the packs a zone sends may run their scripts
/// (pack-format, "Where a signature travels"). A pack whose scripts are held
/// back still loads its art; only its code does not run. The player's own
/// `--pack` packs are not the zone's and always run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZoneScripts {
    /// Every zone pack's scripts run.
    #[default]
    All,
    /// Only the scripts of packs signed by a key this client trusts (the
    /// Foundation's by default): see `oss_session::pack_signature::signed`.
    Signed,
    /// No zone pack's scripts run.
    Off,
}

impl ZoneScripts {
    /// The next choice in the settings menu.
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Signed,
            Self::Signed => Self::Off,
            Self::Off => Self::All,
        }
    }

    /// The previous choice in the settings menu.
    pub fn prev(self) -> Self {
        self.next().next()
    }

    /// Its word in the settings file.
    pub fn word(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Signed => "signed",
            Self::Off => "off",
        }
    }

    /// How the settings menu shows it.
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Signed => "Signed only",
            Self::Off => "Off",
        }
    }

    fn from_word(w: &str) -> Result<Self, String> {
        match w.to_ascii_lowercase().as_str() {
            "all" => Ok(Self::All),
            "signed" | "signed_only" => Ok(Self::Signed),
            "off" => Ok(Self::Off),
            _ => Err(format!("expected all, signed or off, got `{w}`")),
        }
    }

    /// Whether a zone pack may run its scripts, `signed` saying whether it is
    /// signed by a trusted key.
    pub fn allows(self, signed: bool) -> bool {
        match self {
            Self::All => true,
            Self::Signed => signed,
            Self::Off => false,
        }
    }
}

/// `[hud]`: the player's own HUD layout (lua-client-api, "The player's
/// side"). Kept on this machine and never sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hud {
    /// "Let packs change my HUD": on by default.
    pub packs_on: bool,
    /// Boxed HUD: the game's HUD parts drawn in boxes, placed clear of each
    /// other. Off by default.
    pub boxed: bool,
    /// The player's pins, by slot name, or `<pack id>:<panel>` for a pack's
    /// panel. Pins on the game's own slots hold in every zone; a panel's are
    /// keyed by its pack and name, so they hold in every zone too.
    pub pins: BTreeMap<String, Pin>,
}

impl Default for Hud {
    fn default() -> Self {
        Self {
            packs_on: true,
            boxed: false,
            pins: BTreeMap::new(),
        }
    }
}

impl Hud {
    /// `on` or `off` (or any word [`flag`] reads) for "Let packs change my
    /// HUD".
    pub fn packs_word(word: &str) -> Option<bool> {
        flag(word).ok()
    }

    /// The `[hud]` section, with comments; parsing it gives back `self`.
    fn to_text(&self) -> String {
        let mut s = format!(
            "[hud]\n\
             ; Packs may move, resize, hide or draw the HUD's parts themselves.\n\
             packs_change_hud = {}\n\
             ; Draw the game's HUD parts in boxes, placed clear of each other.\n\
             boxed = {}\n\
             ; Your own places for HUD parts, which beat every pack: `?hud` sets them.\n\
             ; pin.<part> = at=<anchor>,<dx>,<dy> and any of half=, side=, lines=,\n\
             ; width=, w=, h=, scale=, row, hidden. Anchors: tl tc tr ml mc mr bl bc br.\n\
             ; Parts: {}, or <pack id>:<panel> for a pack's panel.\n",
            self.packs_on,
            self.boxed,
            Slot::ALL.map(Slot::name).join(" ")
        );
        for (slot, pin) in &self.pins {
            s += &format!("pin.{slot} = {}\n", pin_text(pin));
        }
        s + "\n"
    }
}

/// Whether `slot` names a HUD slot a pin can be on: one in the slot table,
/// or a pack's panel, `<pack id>:<name>`.
pub fn pin_slot(slot: &str) -> Result<(), String> {
    if Slot::from_name(slot).is_some() {
        return Ok(());
    }
    // A pack id as the key can carry it: lower-case letters, digits and
    // `-`, `_` or `.` (the key is read in lower case, and `=`, `;` or `#`
    // would end it).
    let panel = slot.split_once(':').filter(|(pack, name)| {
        !pack.is_empty()
            && pack.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
            })
            && (1..=32).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    });
    panel
        .map(drop)
        .ok_or_else(|| format!("unknown HUD part `{slot}`"))
}

/// Whether `pin` changes something on `part` (a name [`pin_slot`] took):
/// each field is one the part has, so a pin never takes a part from the
/// client only to leave it as it was. `half` is the energy bar's, `side`
/// the radar's, `lines` and `width` the chat's, `scale` every other slot's,
/// `row` the item and weapon columns', `w` and `h` a panel's; a place and
/// `hidden` go on any part.
pub fn pin_fits(part: &str, pin: &Pin) -> Result<(), String> {
    let slot = Slot::from_name(part);
    let z = &pin.size;
    let fields = [
        ("half", z.half.is_some(), slot == Some(Slot::EnergyBar)),
        ("side", z.side.is_some(), slot == Some(Slot::Radar)),
        ("lines", z.lines.is_some(), slot == Some(Slot::Chat)),
        ("width", z.width.is_some(), slot == Some(Slot::Chat)),
        ("scale", z.scale.is_some(), slot.is_some_and(Slot::scales)),
        (
            "row",
            pin.row,
            matches!(slot, Some(Slot::Items | Slot::Weapons)),
        ),
        ("w", z.w.is_some(), slot.is_none()),
        ("h", z.h.is_some(), slot.is_none()),
    ];
    match fields.iter().find(|(_, set, fits)| *set && !fits) {
        Some((field, ..)) => Err(format!("{part} has no `{field}`")),
        None => Ok(()),
    }
}

/// A pin's text: `at=tc,0,40 half=120 row hidden`.
pub fn pin_text(pin: &Pin) -> String {
    let mut parts = Vec::new();
    if let Some(p) = pin.place {
        parts.push(format!("at={},{},{}", anchor_name(p.anchor), p.dx, p.dy));
    }
    let z = &pin.size;
    for (key, v) in [
        ("half", z.half),
        ("side", z.side),
        ("lines", z.lines),
        ("width", z.width),
        ("w", z.w),
        ("h", z.h),
        ("scale", z.scale),
    ] {
        if let Some(v) = v {
            parts.push(format!("{key}={v}"));
        }
    }
    if pin.row {
        parts.push("row".into());
    }
    if pin.hidden {
        parts.push("hidden".into());
    }
    parts.join(" ")
}

/// The anchor's name in a look anchor.
pub fn anchor_name(a: Anchor) -> &'static str {
    ["tl", "tc", "tr", "ml", "mc", "mr", "bl", "bc", "br"][a as usize]
}

/// Reads [`pin_text`]'s form back. A pin says something: an empty one is
/// refused, since a part counts as the player's only once they placed,
/// resized, turned or hid it.
pub fn parse_pin(v: &str) -> Result<Pin, String> {
    if v.trim().is_empty() {
        return Err("a pin needs at=, a size, row or hidden".into());
    }
    let mut pin = Pin::default();
    let size = |v: &str| {
        v.parse::<i32>()
            .ok()
            .filter(|n| (1..=10_000).contains(n))
            .ok_or_else(|| format!("expected a size 1-10000, got `{v}`"))
    };
    for word in v.split_whitespace() {
        let word = word.to_ascii_lowercase();
        match word.split_once('=') {
            None if word == "row" => pin.row = true,
            None if word == "hidden" => pin.hidden = true,
            Some(("at", place)) => {
                let mut it = place.split(',');
                let anchor = it.next().and_then(Anchor::from_name);
                let mut offset = || {
                    it.next().map_or(Some(0), |n| {
                        n.trim().parse::<i32>().ok().filter(|n| n.abs() <= 10_000)
                    })
                };
                let (dx, dy) = (offset(), offset());
                match (anchor, dx, dy, it.next()) {
                    (Some(anchor), Some(dx), Some(dy), None) => {
                        pin.place = Some(Place { anchor, dx, dy });
                    }
                    _ => return Err(format!("expected at=<anchor>,<dx>,<dy>, got `{word}`")),
                }
            }
            Some(("half", n)) => pin.size.half = Some(size(n)?),
            Some(("side", n)) => pin.size.side = Some(size(n)?),
            Some(("lines", n)) => pin.size.lines = Some(size(n)?),
            Some(("width", n)) => pin.size.width = Some(size(n)?),
            Some(("w", n)) => pin.size.w = Some(size(n)?),
            Some(("h", n)) => pin.size.h = Some(size(n)?),
            Some(("scale", n)) => {
                pin.size.scale = Some(
                    n.parse::<i32>()
                        .ok()
                        .filter(|n| (1..=4).contains(n))
                        .ok_or_else(|| format!("expected a scale 1-4, got `{n}`"))?,
                );
            }
            _ => return Err(format!("unknown pin field `{word}`")),
        }
    }
    Ok(pin)
}

/// The display switches on the Esc menu (Esc+F3, F4, F5 and F8, as in the
/// original client), saved as `[display]`. All on by default; each only
/// hides something from this player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    /// Names and bounties beside ships (Esc+F3).
    pub name_tags: bool,
    /// The radar (Esc+F4). Alt's whole-map radar still shows while held.
    pub radar: bool,
    /// The message log (Esc+F5); it still shows while the menu is up.
    pub messages: bool,
    /// The engine sound (Esc+F8).
    pub engine_sounds: bool,
    /// The stat box's rows (Esc+PgUp/PgDn), 1 to 100; a view too short for
    /// them shows as many as fit.
    pub statbox_rows: u32,
    /// Other players' macro messages are hidden (Esc+I).
    pub ignore_macros: bool,
    /// The help ticker of tips above the log (Esc+F6); off by default.
    pub help_ticker: bool,
    /// Where "killed by" lines go (`?kill` steps through them).
    pub kill_messages: KillMessages,
    /// "Animate banners": `None` follows the system's reduced-motion
    /// setting (on unless it asks for less motion); off shows every
    /// banner's first frame.
    pub animate_banners: Option<bool>,
    /// "Banners in chat", within what the arena allows.
    pub chat_banners: bool,
    /// "Banners over ships", within what the arena allows.
    pub ship_banners: bool,
    /// "Staff markers": the zone's staff tagged M, S or Z in the player
    /// list, as the zone sends them (`STAFF_LEVELS`).
    pub staff_markers: bool,
}

/// Where kill notices are shown: `?kill` steps from the chat area to the
/// middle of the screen to nowhere, and round again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KillMessages {
    #[default]
    Chat,
    Center,
    Off,
}

impl KillMessages {
    /// The next place `?kill` moves them to.
    pub fn next(self) -> Self {
        match self {
            Self::Chat => Self::Center,
            Self::Center => Self::Off,
            Self::Off => Self::Chat,
        }
    }

    /// Its word in the settings file.
    pub fn word(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Center => "center",
            Self::Off => "off",
        }
    }

    fn from_word(w: &str) -> Result<Self, String> {
        match w.to_ascii_lowercase().as_str() {
            "chat" => Ok(Self::Chat),
            "center" | "centre" => Ok(Self::Center),
            "off" => Ok(Self::Off),
            _ => Err(format!("expected chat, center or off, got `{w}`")),
        }
    }
}

impl Default for Display {
    fn default() -> Self {
        Self {
            name_tags: true,
            radar: true,
            messages: true,
            engine_sounds: true,
            statbox_rows: crate::game::statbox::DEFAULT_ROWS as u32,
            ignore_macros: false,
            help_ticker: false,
            kill_messages: KillMessages::Chat,
            animate_banners: None,
            chat_banners: true,
            ship_banners: true,
            staff_markers: true,
        }
    }
}

/// The player's caps on a zone's lighting (spec page `lighting`), each a
/// percentage of what the zone's lighting pack asks for: 100 takes the look as
/// asked, 0 none of it. They only ever lower the look. Lighting is drawn only
/// in a zone whose pack turns it on; all three at 0 turn it off everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightingCaps {
    /// The light on walls and map objects.
    pub light: u32,
    /// The glow of a zone's emissive masks.
    pub bloom: u32,
    /// The light of explosions, warps and repels, on top of `light`.
    pub flash: u32,
}

impl Default for LightingCaps {
    fn default() -> Self {
        Self {
            light: 100,
            bloom: 100,
            flash: 100,
        }
    }
}

impl LightingCaps {
    /// Whether the player has lighting on at all.
    pub fn any(&self) -> bool {
        self.light > 0 || self.bloom > 0
    }

    /// As the renderer's shares, 0 to 1.
    pub fn shares(&self) -> crate::gfx::LightCaps {
        let f = |v: u32| v.min(100) as f32 / 100.0;
        crate::gfx::LightCaps {
            light: f(self.light),
            bloom: f(self.bloom),
            flash: f(self.flash),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Integer pixel scale; `None` picks one from the display.
    pub scale: Option<u32>,
    pub vsync: bool,
    pub fullscreen: bool,
    /// The most of the map to show, in game pixels (width, height), when the
    /// zone sets no cap of its own; the rest of the window is a black bar. 0 on
    /// an axis is no cap, the default.
    pub view_cap: (u16, u16),
    pub mute: bool,
    /// Master volume, 0-100.
    pub volume: u32,
    /// Volume per sound category, 0-100 each, on top of `volume`.
    pub mix: crate::audio::Mix,
    /// Default player name online.
    pub name: Option<String>,
    pub bindings: Bindings,
    /// Macro keys: binding and the chat line they send.
    pub macros: Vec<(Binding, String)>,
    /// Accessibility: colour palette, and extra integer scale for the interface.
    pub palette: crate::game::palette::PaletteKind,
    pub ui_scale: u32,
    /// Gamepad buttons per action (the left stick always steers).
    pub pad: PadBindings,
    /// Directory servers for the zone browser ("host:port").
    /// [`DEFAULT_DIRECTORIES`] unless the settings file says otherwise.
    pub directories: Vec<String>,
    /// Connection encryption, as the file says it: `auto`, or the name of one
    /// mechanism. Kept as the word, and read against this build's mechanisms
    /// only when it is applied, so a word this build does not know is still in
    /// the file after a Save.
    pub security: String,
    /// Offer zones an OpenSec identity key (one per zone) they can use for bans.
    pub identity: bool,
    /// The jitter buffer for other players' positions (see
    /// [`crate::game::playout`]).
    pub jitter_buffer: crate::game::playout::Buffer,
    /// Its least and most delay, in milliseconds, when it is automatic.
    pub jitter_buffer_min: u32,
    pub jitter_buffer_max: u32,
    /// Client-only effects, all off by default.
    pub cosmetics: Cosmetics,
    /// `[lighting]`: the player's caps on a zone's lighting.
    pub lighting: LightingCaps,
    /// `[display]`: the Esc menu's display switches.
    pub display: Display,
    /// `[hud]`: the player's own HUD layout.
    pub hud: Hud,
    /// `[profile] banner`: the file holding your banner, a 12x8 picture
    /// sent to each arena while you are a spectator there (the only time a
    /// zone takes one) and again with L in the banner editor (Esc+B), whose
    /// save sets it. `None` for none.
    pub banner: Option<String>,
    /// `[profile] banner_hold`: how long each frame of an animated banner
    /// shows, 10-255 in hundredths of a second.
    pub banner_hold: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scale: None,
            vsync: false,
            fullscreen: false,
            view_cap: (0, 0),
            mute: false,
            volume: 60,
            mix: crate::audio::Mix::default(),
            name: None,
            bindings: Bindings::default(),
            macros: Vec::new(),
            palette: Default::default(),
            ui_scale: 0,
            pad: PadBindings::default(),
            directories: DEFAULT_DIRECTORIES.iter().map(|&s| s.to_owned()).collect(),
            security: oss_session::security::AUTO.to_owned(),
            identity: true,
            jitter_buffer: crate::game::playout::Buffer::Auto,
            jitter_buffer_min: 0,
            jitter_buffer_max: 150,
            cosmetics: Cosmetics::default(),
            lighting: LightingCaps::default(),
            display: Display::default(),
            hud: Hud::default(),
            banner: None,
            banner_hold: crate::game::banner_seq::DEFAULT_HOLD,
        }
    }
}

/// The settings folder: `%APPDATA%\OpenSubSpace` on Windows, else
/// `$XDG_CONFIG_HOME/open-subspace` or `~/.config/open-subspace`.
pub fn default_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("OpenSubSpace"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("open-subspace"))
    }
}

impl Config {
    /// Loads `path`. A missing file at the default location is created with the
    /// defaults; a missing file given explicitly is an error, because a mistyped
    /// `--config` should not quietly mint a second profile somewhere else. Returns
    /// the settings and a warning per line that couldn't be used.
    ///
    /// `mechanisms` are this build's, for the comment a new file is written with.
    pub fn load(
        path: &Path,
        explicit: bool,
        mechanisms: &MechanismRegistry,
    ) -> Result<(Config, Vec<String>), String> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Config::parse(&String::from_utf8_lossy(&bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !explicit => {
                let config = Config::default();
                let written = path
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|_| std::fs::write(path, config.to_text(mechanisms)));
                match written {
                    Ok(()) => log::info!("wrote default settings to {}", path.display()),
                    Err(e) => log::warn!("couldn't write {}: {e}", path.display()),
                }
                Ok((config, Vec::new()))
            }
            // Only an explicit path reaches this, since the arm above takes the
            // default one. Saying the rule here is the point: whoever meets it has
            // just typed a path and been handed `os error 2` -- or `os error 3`,
            // which is the folder missing rather than the file.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
                "{}: {e}. --config names a settings file to read; only the \
                 default one is written when it is missing. Create it first -- \
                 an empty file is enough.",
                path.display()
            )),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut warnings = Vec::new();
        let mut section = String::new();
        // Whether the file binds `spectate` itself; see [`settle_spectate`].
        let mut spectate_listed = false;
        // And `hide_pack_widgets`; see [`settle_hide_widgets`].
        let mut hide_listed = false;
        // `show_cosmetics`, and the old `stock_ships` it replaced.
        let (mut show_cosmetics, mut stock_ships) = (None, None);
        for (n, raw) in text.lines().enumerate() {
            let whole = raw.trim();
            if whole.is_empty() || whole.starts_with(';') || whole.starts_with('#') {
                continue;
            }
            // Macro lines are chat text, where ';' and '#' mean channels and squads.
            let line = if section == "macros" && !whole.starts_with('[') {
                whole
            } else {
                strip_comment(raw).trim()
            };
            if line.is_empty() {
                continue;
            }
            let mut warn = |msg: String| warnings.push(format!("line {}: {msg}", n + 1));
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_ascii_lowercase();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                warn(format!("expected `name = value`, got `{line}`"));
                continue;
            };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            let result = match (section.as_str(), key.as_str()) {
                ("video", "scale") => number(value, 0, 8).map(|n| c.scale = (n > 0).then_some(n)),
                ("video", "vsync") => flag(value).map(|b| c.vsync = b),
                ("video", "fullscreen") => flag(value).map(|b| c.fullscreen = b),
                ("video", "max_view_width") => {
                    number(value, 0, u16::MAX.into()).map(|n| c.view_cap.0 = n as u16)
                }
                ("video", "max_view_height") => {
                    number(value, 0, u16::MAX.into()).map(|n| c.view_cap.1 = n as u16)
                }
                ("effects", "trails") => flag(value).map(|b| c.cosmetics.trails = b),
                ("effects", "engine_pitch") => flag(value).map(|b| c.cosmetics.engine_pitch = b),
                ("effects", "radar_view") => flag(value).map(|b| c.cosmetics.radar_view = b),
                ("effects", "show_cosmetics") => flag(value).map(|b| show_cosmetics = Some(b)),
                ("effects", "stock_ships") => flag(value).map(|b| stock_ships = Some(b)),
                ("effects", "zone_scripts") => {
                    ZoneScripts::from_word(value).map(|z| c.cosmetics.zone_scripts = z)
                }
                ("display", "name_tags") => flag(value).map(|b| c.display.name_tags = b),
                ("display", "radar") => flag(value).map(|b| c.display.radar = b),
                ("display", "messages") => flag(value).map(|b| c.display.messages = b),
                ("display", "engine_sounds") => flag(value).map(|b| c.display.engine_sounds = b),
                ("display", "ignore_macros") => flag(value).map(|b| c.display.ignore_macros = b),
                ("display", "help_ticker") => flag(value).map(|b| c.display.help_ticker = b),
                ("display", "animate_banners") => {
                    if value.eq_ignore_ascii_case("system") || value.is_empty() {
                        c.display.animate_banners = None;
                        Ok(())
                    } else {
                        flag(value).map(|b| c.display.animate_banners = Some(b))
                    }
                }
                ("display", "chat_banners") => flag(value).map(|b| c.display.chat_banners = b),
                ("display", "ship_banners") => flag(value).map(|b| c.display.ship_banners = b),
                ("display", "staff_markers") => flag(value).map(|b| c.display.staff_markers = b),
                ("hud", "packs_change_hud") => flag(value).map(|b| c.hud.packs_on = b),
                ("hud", "boxed") => flag(value).map(|b| c.hud.boxed = b),
                ("hud", pin) if pin.starts_with("pin.") => {
                    let slot = &pin["pin.".len()..];
                    pin_slot(slot)
                        .and_then(|()| parse_pin(value))
                        .and_then(|p| pin_fits(slot, &p).map(|()| p))
                        .map(|p| {
                            c.hud.pins.insert(slot.to_owned(), p);
                        })
                }
                ("profile", "banner") => {
                    c.banner = (!value.is_empty()).then(|| value.to_string());
                    Ok(())
                }
                ("profile", "banner_hold") => {
                    number(value, 10, 255).map(|n| c.banner_hold = n as u8)
                }
                ("display", "kill_messages") => {
                    KillMessages::from_word(value).map(|k| c.display.kill_messages = k)
                }
                ("display", "statbox_rows") => {
                    number(value, 1, crate::game::statbox::MAX_ROWS as u32)
                        .map(|n| c.display.statbox_rows = n)
                }
                ("lighting", "light") => number(value, 0, 100).map(|n| c.lighting.light = n),
                ("lighting", "bloom") => number(value, 0, 100).map(|n| c.lighting.bloom = n),
                ("lighting", "flash") => number(value, 0, 100).map(|n| c.lighting.flash = n),
                ("audio", "mute") => flag(value).map(|b| c.mute = b),
                ("audio", "volume") => number(value, 0, 100).map(|n| c.volume = n),
                ("audio", "pack_music_allowed") => {
                    flag(value).map(|b| c.mix.pack_music_allowed = b)
                }
                ("audio", k) if Category::from_key(k).is_some() => {
                    let cat = Category::from_key(k).unwrap_or(Category::Weapons);
                    number(value, 0, 100).map(|n| *c.mix.get_mut(cat) = n)
                }
                ("accessibility", "palette") => crate::game::palette::PaletteKind::from_name(value)
                    .map(|p| c.palette = p)
                    .ok_or_else(|| format!("unknown palette `{value}`")),
                ("accessibility", "ui_scale") => number(value, 0, 4).map(|n| c.ui_scale = n),
                ("network", "identity") => flag(value).map(|b| c.identity = b),
                ("network", "jitter_buffer") => {
                    crate::game::playout::Buffer::from_word(value).map(|b| c.jitter_buffer = b)
                }
                ("network", "jitter_buffer_min") => {
                    number(value, 0, 500).map(|n| c.jitter_buffer_min = n)
                }
                ("network", "jitter_buffer_max") => {
                    number(value, 0, 500).map(|n| c.jitter_buffer_max = n)
                }
                // Kept as written: which words are good depends on the mechanisms
                // the build has, and a word this build does not know is not this
                // build's to throw away.
                ("network", "security") => {
                    c.security = value.trim().to_owned();
                    Ok(())
                }
                ("directory", "servers") => {
                    // Every settings file written before this key had defaults
                    // carries `servers =` with nothing after it, because
                    // nothing was the default. Reading that as "no directory
                    // servers" would leave precisely the players who have run
                    // the client before -- the only ones who have a settings
                    // file at all -- still staring at the empty zone browser
                    // these defaults exist to fill. So an empty value means
                    // the built-in list, and a player who genuinely wants no
                    // zone browser says so in a word.
                    let listed: Vec<String> = value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    c.directories = match listed.as_slice() {
                        [] => DEFAULT_DIRECTORIES.iter().map(|&s| s.to_owned()).collect(),
                        [one] if one.eq_ignore_ascii_case("none") => Vec::new(),
                        _ => listed,
                    };
                    Ok(())
                }
                ("player", "name") => {
                    c.name = (!value.is_empty()).then(|| value.to_string());
                    // The name is the start-up screen's, remembered in
                    // `login.ini`. This key is only the seed for a run that has
                    // never been through that screen, so a reader who sets it
                    // and sees nothing change is told why rather than left to
                    // work it out. It used to have a box in the options as well,
                    // which made two places setting one thing and only one of
                    // them winning.
                    warn(
                        "player name is set on the start-up screen and remembered \
                         there; this key only seeds the first run"
                            .to_string(),
                    );
                    Ok(())
                }
                ("macros", _) => {
                    // The key keeps its case-insensitive name; the text keeps its case.
                    let key_text = line.split_once('=').map_or("", |(k, _)| k.trim());
                    parse_binding(key_text).map(|b| {
                        if !value.is_empty() {
                            c.macros.push((b, value.to_string()));
                        }
                    })
                }
                ("gamepad", action) => match Action::from_name(action) {
                    Some(a) => value
                        .split(',')
                        .map(str::trim)
                        .filter(|b| !b.is_empty())
                        .map(|b| {
                            PadButton::from_name(b).ok_or_else(|| format!("unknown button `{b}`"))
                        })
                        .collect::<Result<Vec<_>, _>>()
                        .map(|buttons| c.pad.set(a, buttons)),
                    None => Err(format!("unknown action `{action}`")),
                },
                ("keys", action) => match Action::from_name(action) {
                    Some(a) => {
                        spectate_listed |= a == Action::Spectate;
                        hide_listed |= a == Action::HidePackWidgets;
                        parse_bindings(value).map(|b| c.bindings.set(a, b))
                    }
                    None => Err(format!("unknown action `{action}`")),
                },
                _ => Err(format!("unknown setting `{key}` in [{section}]")),
            };
            if let Err(e) = result {
                warn(e);
            }
        }
        if !spectate_listed {
            settle_spectate(&mut c.bindings);
        }
        // `show_cosmetics` wins; without it, an old file's `stock_ships`.
        c.cosmetics.hidden = show_cosmetics.map_or(stock_ships.unwrap_or(false), |show| !show);
        if !hide_listed {
            let macros: Vec<Binding> = c.macros.iter().map(|(b, _)| *b).collect();
            if let Some(w) = settle_hide_widgets(&mut c.bindings, &macros) {
                warnings.push(w);
            }
        }
        (c, warnings)
    }

    /// The whole file, with comments; parsing it gives back `self`. The comment
    /// on `security` lists the words `mechanisms` accept.
    pub fn to_text(&self, mechanisms: &MechanismRegistry) -> String {
        let mut s = String::from(
            "; oss-client settings. Delete a line to get its default back.\n\
             ; Command-line flags override these for one run, and are never saved here.\n\n[video]\n",
        );
        s += &format!(
            "scale = {}          ; integer pixel scale 1-8, 0 = from the display\n",
            self.scale.unwrap_or(0)
        );
        s += &format!("vsync = {}\nfullscreen = {}\n", self.vsync, self.fullscreen);
        s += &format!(
            "; Show at most this much of the map, in game pixels, with black bars\n\
             ; around it, when the zone sets no limit of its own. 0 = no limit.\n\
             max_view_width = {}\nmax_view_height = {}\n\n",
            self.view_cap.0, self.view_cap.1
        );
        s += &format!(
            "[audio]\nmute = {}\nvolume = {}         ; 0-100\n\
             ; Each kind of sound, 0-100, on top of the volume: weapons and other\n\
             ; game effects, interface sounds, voice (Voice Menu clips), the engine,\n\
             ; packs (the sounds of a zone's other packs, a share of weapons) and\n\
             ; pack_music (packs' music tracks).\n",
            self.mute, self.volume
        );
        for cat in Category::ALL {
            s += &format!("{} = {}\n", cat.key(), self.mix.get(cat));
        }
        s += &format!(
            "pack_music_allowed = {}  ; off: no pack plays music\n",
            self.mix.pack_music_allowed
        );
        s += "\n";
        s += &format!(
            "[effects]\n\
             ; Seen and heard by you only: nothing is sent to the zone.\n\
             trails = {}        ; bombs, mines and thors leave a trail\n\
             engine_pitch = {}  ; the engine sound rises with speed\n\
             radar_view = {}    ; outline the part of the map on screen on the radar\n\
             show_cosmetics = {} ; off: ships drawn stock, and no cosmetic pack runs\n\
             zone_scripts = {}   ; all, signed or off: which zone packs may run scripts\n\n",
            self.cosmetics.trails,
            self.cosmetics.engine_pitch,
            self.cosmetics.radar_view,
            !self.cosmetics.hidden,
            self.cosmetics.zone_scripts.word()
        );
        s += &format!(
            "[display]\n\
             ; The Esc menu's switches: Esc+F3, F4, F5 and F8 flip them in game.\n\
             name_tags = {}      ; names and bounties beside ships\n\
             radar = {}          ; the radar (Alt's whole-map radar still shows)\n\
             messages = {}       ; the message log (shown anyway while the menu is up)\n\
             engine_sounds = {}  ; the engine sound\n\
             statbox_rows = {}   ; 1-100, the stat box's rows (Esc+PgUp/PgDn)\n\
             ignore_macros = {}  ; hide other players' macro messages (Esc+I)\n\
             help_ticker = {}    ; a line of tips above the messages (Esc+F6)\n\
             kill_messages = {}  ; chat, center or off: where kill notices go (?kill)\n\
             animate_banners = {} ; true, false, or system: follow the system's reduced motion\n\
             chat_banners = {}   ; players' banners before their names in chat\n\
             ship_banners = {}   ; players' banners after their name tags\n\
             staff_markers = {}  ; the zone's staff tagged M, S or Z in the player list\n\n",
            self.display.name_tags,
            self.display.radar,
            self.display.messages,
            self.display.engine_sounds,
            self.display.statbox_rows,
            self.display.ignore_macros,
            self.display.help_ticker,
            self.display.kill_messages.word(),
            self.display
                .animate_banners
                .map_or("system".to_string(), |b| b.to_string()),
            self.display.chat_banners,
            self.display.ship_banners,
            self.display.staff_markers
        );
        s += &self.hud.to_text();
        s += &format!(
            "[profile]\n\
             ; Your banner: a 12x8 PNG or BMP, matched to the game's colours, sent to\n\
             ; each arena you enter. Empty for none. A strip of up to 16 of them, side\n\
             ; by side, is an animated banner. Esc then B opens the banner editor,\n\
             ; whose save keeps it here as oss-banner.png.\n\
             banner = {}\n\
             ; How long each frame of an animated banner shows, 10-255 hundredths\n\
             ; of a second (this, not any hold kept in the file).\n\
             banner_hold = {}\n\n",
            self.banner.as_deref().unwrap_or(""),
            self.banner_hold
        );
        s += &format!(
            "[lighting]\n\
             ; Only in a zone whose pack adds lighting. Each is 0-100, a share of\n\
             ; what the zone asks for: 0 turns that part off, all three at 0 all of it.\n\
             light = {}   ; light from shots and explosions on walls\n\
             bloom = {}   ; the zone's glowing tiles and objects\n\
             flash = {}   ; the light of explosions and warps\n\n",
            self.lighting.light, self.lighting.bloom, self.lighting.flash
        );
        s += &format!(
            "[accessibility]\n\
             palette = {}  ; standard, deuteranopia, protanopia, tritanopia, high_contrast\n\
             ui_scale = {}        ; 0-4: draw the interface (text, HUD) this much larger\n\n",
            self.palette.name(),
            self.ui_scale
        );
        let order = MechanismPolicy::automatic(mechanisms).automatic_line(mechanisms);
        let names: Vec<&str> = mechanisms.ids().map(|id| id.as_str()).collect();
        s += &format!(
            "[network]\n\
             ; auto tries each mechanism in turn, strongest first, stepping down for a\n\
             ; server that does not answer (never once a server's key is on record).\n\
             ; {order}.\n\
             ; Or name one to use it alone: {}.\n\
             security = {}\n\
             ; Offer each zone an OpenSec identity key of its own (kept in\n\
             ; identities.txt), which zones may use for bans.\n\
             identity = {}\n\
             ; Other players' positions are held back a little so that late ones\n\
             ; play out evenly: auto follows the jitter (F12 three times shows it),\n\
             ; off shows each as it arrives, a number holds that many ms.\n\
             jitter_buffer = {}\n\
             jitter_buffer_min = {}   ; ms, the least auto holds back\n\
             jitter_buffer_max = {}   ; ms, the most auto holds back\n\n",
            names.join(", "),
            self.security,
            self.identity,
            self.jitter_buffer.word(),
            self.jitter_buffer_min,
            self.jitter_buffer_max
        );
        s += &format!(
            "[directory]\n\
             ; Directory servers for the zone browser (F3 on the login screen), as\n\
             ; host:port, comma separated. These are the game's own, and the zones\n\
             ; list themselves on them. One that is unreachable is skipped and the\n\
             ; rest are merged, so a directory having a bad day costs you nothing.\n\
             ; Empty brings this list back; `none` turns the zone browser off.\n\
             servers = {}\n\n",
            if self.directories.is_empty() {
                "none".to_owned()
            } else {
                self.directories.join(", ")
            }
        );
        // No `[player] name`. The name is the start-up screen's and is
        // remembered in `login.ini`; a file that still carries the key is read
        // (and warned about) but it is never written again, because writing a
        // key while telling the reader not to set it is the two-sources fault
        // in another coat.
        s += "[keys]\n\
                ; action = key, key... Keys use their US-layout names (ArrowUp, ControlLeft,\n\
                ; KeyA, Digit1, F3, Tab, Backquote...). Prefixes: Shift+ and Ctrl+ need that\n\
                ; modifier, NoShift+ works only without Shift, and no prefix works either way.\n\
                ; Leave the value empty to unbind an action.\n";
        for a in Action::ALL {
            let keys: Vec<String> = self.bindings.get(a).iter().map(binding_name).collect();
            s += &format!("{} = {}\n", a.name(), keys.join(", "));
        }
        s += "\n[gamepad]\n\
              ; action = buttons: south east west north l1 r1 l2 r2 l3 r3 select start\n\
              ; dpad_up dpad_down dpad_left dpad_right. The left stick always steers.\n";
        for a in Action::ALL {
            let buttons: Vec<&str> = self.pad.get(a).iter().map(|b| b.name()).collect();
            if !buttons.is_empty() {
                s += &format!("{} = {}\n", a.name(), buttons.join(", "));
            }
        }
        s += "\n[macros]\n\
              ; key = chat line, sent when the key is pressed (not while typing). Same keys\n\
              ; and prefixes as [keys], e.g. `Ctrl+F1 = 'need help at base` or\n\
              ; `F9 = ;2;hello channel 2`. Comments here must be on their own line.\n";
        for (b, text) in &self.macros {
            s += &format!("{} = {text}\n", binding_name(b));
        }
        s
    }
}

fn strip_comment(line: &str) -> &str {
    match line.find([';', '#']) {
        Some(i) => &line[..i],
        None => line,
    }
}

fn flag(v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(format!("expected true or false, got `{v}`")),
    }
}

fn number(v: &str, min: u32, max: u32) -> Result<u32, String> {
    v.parse::<u32>()
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("expected a number {min}-{max}, got `{v}`"))
}

/// F11 moved from a second screenshot key to spectator mode, which is what it
/// is in Continuum. Every settings file written before that lists every action
/// with its keys, so it says `screenshot = PrintScreen, F11` and has no
/// `spectate` line: read as it stands, F11 would both take a screenshot and
/// spectate.
///
/// So for a file with no `spectate` line: a screenshot binding that is exactly
/// the old default loses F11, and if F11 is still bound to anything after that
/// -- the player put it there on purpose -- spectate starts unbound rather than
/// taking the key away from them.
fn settle_spectate(bindings: &mut Bindings) {
    let old_default = [
        Binding {
            key: KeyCode::PrintScreen,
            mods: Mods::Any,
        },
        Binding {
            key: KeyCode::F11,
            mods: Mods::Any,
        },
    ];
    if bindings.get(Action::Screenshot) == old_default {
        bindings.set(Action::Screenshot, old_default[..1].to_vec());
    }
    let f11_taken = Action::ALL
        .into_iter()
        .filter(|&a| a != Action::Spectate)
        .any(|a| bindings.get(a).iter().any(|b| b.key == KeyCode::F11));
    if f11_taken {
        bindings.set(Action::Spectate, Vec::new());
    }
}

/// The keys `hide_pack_widgets` may take when the file does not bind it,
/// in order: its default first.
const HIDE_WIDGETS_KEYS: [KeyCode; 5] = [
    KeyCode::KeyH,
    KeyCode::KeyJ,
    KeyCode::KeyK,
    KeyCode::KeyU,
    KeyCode::KeyY,
];

/// `hide_pack_widgets` came after players had settings files of their own,
/// and one of them may already use Ctrl+H, for another action or a macro.
/// Taken as it stands, one press would then do both.
///
/// So for a file with no `hide_pack_widgets` line: the action takes the first
/// of [`HIDE_WIDGETS_KEYS`] with Ctrl that fires nothing else, and if that is
/// not Ctrl+H the player is told which key it took. With every one of them
/// in use it starts unbound, and the player is told that too. A file that
/// binds the action itself is the player's choice and is left as it is.
fn settle_hide_widgets(bindings: &mut Bindings, macros: &[Binding]) -> Option<String> {
    let fires = |b: &Binding, key: KeyCode| b.key == key && b.mods.matches(false, true, key);
    let free = |key: KeyCode| {
        !macros.iter().any(|b| fires(b, key))
            && !Action::ALL
                .into_iter()
                .filter(|&a| a != Action::HidePackWidgets)
                .any(|a| bindings.get(a).iter().any(|b| fires(b, key)))
    };
    let pick = HIDE_WIDGETS_KEYS.into_iter().find(|&k| free(k));
    let hide = |key| Binding {
        key,
        mods: Mods::Ctrl,
    };
    match pick {
        Some(KeyCode::KeyH) => None,
        Some(key) => {
            bindings.set(Action::HidePackWidgets, vec![hide(key)]);
            Some(format!(
                "Ctrl+H is already in use, so hide_pack_widgets is on {}",
                binding_name(&hide(key))
            ))
        }
        None => {
            bindings.set(Action::HidePackWidgets, Vec::new());
            Some(
                "Ctrl+H and the keys after it are already in use, so hide_pack_widgets \
                 is unbound: give it a key under [keys]"
                    .to_string(),
            )
        }
    }
}

fn parse_bindings(v: &str) -> Result<Vec<Binding>, String> {
    v.split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(parse_binding)
        .collect()
}

fn parse_binding(s: &str) -> Result<Binding, String> {
    let (mods, key) = match s.split_once('+') {
        Some((m, k)) => {
            let mods = match m.trim().to_ascii_lowercase().as_str() {
                "shift" => Mods::Shift,
                "ctrl" => Mods::Ctrl,
                "noshift" => Mods::None,
                _ => return Err(format!("unknown modifier `{m}` in `{s}`")),
            };
            (mods, k.trim())
        }
        None => (Mods::Any, s),
    };
    let key = key_from_name(key).ok_or_else(|| format!("unknown key `{key}`"))?;
    Ok(Binding { key, mods })
}

fn binding_name(b: &Binding) -> String {
    let prefix = match b.mods {
        Mods::Any => "",
        Mods::None => "NoShift+",
        Mods::Shift => "Shift+",
        Mods::Ctrl => "Ctrl+",
    };
    format!("{prefix}{:?}", b.key)
}

pub(crate) fn key_from_name(name: &str) -> Option<KeyCode> {
    KEYS.iter()
        .copied()
        .find(|k| format!("{k:?}").eq_ignore_ascii_case(name))
}

/// Keys that can be bound, by their winit names.
const KEYS: &[KeyCode] = {
    use KeyCode::*;
    &[
        KeyA,
        KeyB,
        KeyC,
        KeyD,
        KeyE,
        KeyF,
        KeyG,
        KeyH,
        KeyI,
        KeyJ,
        KeyK,
        KeyL,
        KeyM,
        KeyN,
        KeyO,
        KeyP,
        KeyQ,
        KeyR,
        KeyS,
        KeyT,
        KeyU,
        KeyV,
        KeyW,
        KeyX,
        KeyY,
        KeyZ,
        Digit0,
        Digit1,
        Digit2,
        Digit3,
        Digit4,
        Digit5,
        Digit6,
        Digit7,
        Digit8,
        Digit9,
        F1,
        F2,
        F3,
        F4,
        F5,
        F6,
        F7,
        F8,
        F9,
        F10,
        F11,
        F12,
        ArrowUp,
        ArrowDown,
        ArrowLeft,
        ArrowRight,
        ShiftLeft,
        ShiftRight,
        ControlLeft,
        ControlRight,
        AltLeft,
        AltRight,
        SuperLeft,
        SuperRight,
        Space,
        Enter,
        Tab,
        Escape,
        Backspace,
        Insert,
        Delete,
        Home,
        End,
        PageUp,
        PageDown,
        CapsLock,
        Backquote,
        Minus,
        Equal,
        BracketLeft,
        BracketRight,
        Backslash,
        Semicolon,
        Quote,
        Comma,
        Period,
        Slash,
        Numpad0,
        Numpad1,
        Numpad2,
        Numpad3,
        Numpad4,
        Numpad5,
        Numpad6,
        Numpad7,
        Numpad8,
        Numpad9,
        NumpadAdd,
        NumpadSubtract,
        NumpadMultiply,
        NumpadDivide,
        NumpadDecimal,
        NumpadEnter,
        NumLock,
        ScrollLock,
        Pause,
        PrintScreen,
        ContextMenu,
    ]
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_round_trips() {
        let c = Config::default();
        let (back, warnings) = Config::parse(&c.to_text(&MechanismRegistry::builtin()));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, c);
        let custom = Config {
            scale: Some(3),
            vsync: true,
            mute: true,
            volume: 25,
            mix: crate::audio::Mix {
                weapons: 40,
                ui: 0,
                voice: 100,
                engine: 75,
                packs: 20,
                pack_music: 10,
                pack_music_allowed: false,
            },
            palette: crate::game::palette::PaletteKind::Tritanopia,
            ui_scale: 2,
            view_cap: (1280, 0),
            pad: {
                let mut p = PadBindings::default();
                p.set(Action::Gun, vec![PadButton::R2, PadButton::South]);
                p
            },
            directories: vec!["127.0.0.1:4990".into(), "localhost:4991".into()],
            security: "opensec".into(),
            identity: false,
            jitter_buffer: crate::game::playout::Buffer::Fixed(40),
            jitter_buffer_min: 10,
            jitter_buffer_max: 90,
            cosmetics: Cosmetics {
                trails: true,
                engine_pitch: false,
                radar_view: true,
                hidden: true,
                zone_scripts: ZoneScripts::Signed,
            },
            display: Display {
                name_tags: false,
                radar: true,
                messages: false,
                engine_sounds: false,
                statbox_rows: 7,
                ignore_macros: true,
                help_ticker: true,
                kill_messages: KillMessages::Center,
                animate_banners: Some(false),
                chat_banners: false,
                ship_banners: true,
                staff_markers: false,
            },
            lighting: LightingCaps {
                light: 70,
                bloom: 0,
                flash: 35,
            },
            banner: Some("banners/mine.png".into()),
            banner_hold: 25,
            hud: Hud {
                packs_on: false,
                boxed: true,
                pins: [
                    (
                        "energy_bar".to_string(),
                        Pin {
                            place: Some(Place {
                                anchor: Anchor::BC,
                                dx: -12,
                                dy: -40,
                            }),
                            size: oss_sandbox::hud_slots::Size {
                                half: Some(120),
                                ..Default::default()
                            },
                            ..Pin::default()
                        },
                    ),
                    (
                        "items".to_string(),
                        Pin {
                            row: true,
                            ..Pin::default()
                        },
                    ),
                    (
                        "example-pack:score".to_string(),
                        Pin {
                            hidden: true,
                            ..Pin::default()
                        },
                    ),
                ]
                .into(),
            },
            ..Config::default()
        };
        assert_eq!(
            Config::parse(&custom.to_text(&MechanismRegistry::builtin())).0,
            custom
        );
        assert_eq!(Config::default().banner, None, "no banner unless set");
    }

    /// `[hud]`: "Let packs change my HUD" is on and nothing is pinned by
    /// default; a pin's text reads back, and a bad part or field is skipped
    /// with a warning rather than read as something else.
    #[test]
    fn hud_pins() {
        let d = Config::default();
        assert!(d.hud.packs_on && !d.hud.boxed && d.hud.pins.is_empty());
        let pin = parse_pin("at=tr,-8,60 side=96 hidden").expect("read");
        assert_eq!(
            pin.place,
            Some(Place {
                anchor: Anchor::TR,
                dx: -8,
                dy: 60
            })
        );
        assert_eq!(pin.size.side, Some(96));
        assert!(pin.hidden && !pin.row);
        assert_eq!(pin_text(&pin), "at=tr,-8,60 side=96 hidden");
        for bad in [
            "",
            "  ",
            "at=xx,0,0",
            "at=tl,0,0,0",
            "half=0",
            "half=x",
            "sideways",
            "scale=0",
            "scale=5",
        ] {
            assert!(parse_pin(bad).is_err(), "{bad}");
        }
        // a whole scale, 1 to 4, on the parts with no size of their own
        let scaled = parse_pin("at=tr,0,26 scale=2").expect("read");
        assert_eq!(scaled.size.scale, Some(2));
        assert_eq!(pin_text(&scaled), "at=tr,0,26 scale=2");
        assert!(pin_fits("status", &scaled).is_ok());
        assert!(pin_fits("radar", &scaled).is_err(), "the radar has `side`");
        assert!(
            pin_fits("pack:ok_1", &scaled).is_err(),
            "a panel has w and h"
        );
        let (c, warnings) = Config::parse(
            "[hud]\npin.radar = at=bl,0,0\npin.nonsense = hidden\n\
             pin.pack:bad-name = hidden\npin.pack:ok_1 = w=40\npin.chat = \n\
             pin.radar = row\npin.items = w=10\npin.stat_box = scale=3\n\
             pin.chat = scale=2\n",
        );
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        assert_eq!(
            c.hud.pins.keys().collect::<Vec<_>>(),
            ["pack:ok_1", "radar", "stat_box"]
        );
        assert_eq!(c.hud.pins["stat_box"].size.scale, Some(3));
    }

    /// The Esc menu's display switches are on by default, and a file with
    /// them off reads back off.
    #[test]
    fn display_switches_default_on_and_round_trip() {
        let reg = MechanismRegistry::builtin();
        assert_eq!(Config::default().display, Display::default());
        assert!(Config::default().display.name_tags);
        let text = Config::default().to_text(&reg);
        for key in ["name_tags", "radar", "messages", "engine_sounds"] {
            assert!(text.contains(&format!("{key} = true")), "{text}");
        }
        assert!(text.contains("kill_messages = chat"), "{text}");
        assert!(text.contains("ignore_macros = false"), "{text}");
        assert!(
            text.contains("help_ticker = false"),
            "off by default: {text}"
        );
        let (c, warnings) = Config::parse("[display]\nradar = false\nengine_sounds = no\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!c.display.radar && !c.display.engine_sounds);
        assert!(c.display.name_tags && c.display.messages);
    }

    /// "Show cosmetics" is on by default and saved as `show_cosmetics`. An
    /// old file's `stock_ships = true` reads as cosmetics off, and
    /// `show_cosmetics` wins when a file has both.
    #[test]
    fn show_cosmetics_replaces_stock_ships() {
        let reg = MechanismRegistry::builtin();
        assert!(!Config::default().cosmetics.hidden);
        let text = Config::default().to_text(&reg);
        assert!(text.contains("show_cosmetics = true"), "{text}");
        assert!(!text.contains("stock_ships"), "{text}");

        let (old, warnings) = Config::parse("[effects]\nstock_ships = true\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(old.cosmetics.hidden);
        let saved = old.to_text(&reg);
        assert!(saved.contains("show_cosmetics = false"), "{saved}");
        assert!(!saved.contains("stock_ships"), "{saved}");
        assert!(Config::parse(&saved).0.cosmetics.hidden);

        assert!(
            !Config::parse("[effects]\nstock_ships = false\n")
                .0
                .cosmetics
                .hidden
        );
        for both in [
            "[effects]\nstock_ships = true\nshow_cosmetics = true\n",
            "[effects]\nshow_cosmetics = true\nstock_ships = true\n",
        ] {
            assert!(!Config::parse(both).0.cosmetics.hidden, "{both}");
        }
        assert!(
            Config::parse("[effects]\nshow_cosmetics = off\n")
                .0
                .cosmetics
                .hidden
        );
    }

    /// "Zone scripts" is All by default, saved as `zone_scripts`, and reads
    /// back each of its words; a word it does not know is a warning and leaves
    /// the default.
    #[test]
    fn zone_scripts_round_trips() {
        let reg = MechanismRegistry::builtin();
        assert_eq!(Config::default().cosmetics.zone_scripts, ZoneScripts::All);
        let text = Config::default().to_text(&reg);
        assert!(text.contains("zone_scripts = all"), "{text}");
        for (word, want) in [
            ("all", ZoneScripts::All),
            ("signed", ZoneScripts::Signed),
            ("Signed_Only", ZoneScripts::Signed),
            ("off", ZoneScripts::Off),
        ] {
            let (c, warnings) = Config::parse(&format!("[effects]\nzone_scripts = {word}\n"));
            assert!(warnings.is_empty(), "{word}: {warnings:?}");
            assert_eq!(c.cosmetics.zone_scripts, want, "{word}");
            let again = Config::parse(&c.to_text(&reg)).0;
            assert_eq!(again.cosmetics.zone_scripts, want, "{word} saved");
        }
        let (c, warnings) = Config::parse("[effects]\nzone_scripts = some\n");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(c.cosmetics.zone_scripts, ZoneScripts::All);
        let mut z = ZoneScripts::All;
        for _ in 0..3 {
            assert_eq!(z.next().prev(), z);
            z = z.next();
        }
        assert_eq!(z, ZoneScripts::All);
    }

    /// A player who has just installed the client must have somewhere to play
    /// without editing a file first. The browser had nothing to ask, so it
    /// told them to go and add a directory server by hand before they could
    /// see a single zone.
    #[test]
    fn a_fresh_install_has_directory_servers() {
        let c = Config::default();
        assert_eq!(c.directories, DEFAULT_DIRECTORIES, "out of the box");
        for dir in DEFAULT_DIRECTORIES {
            assert!(
                c.to_text(&MechanismRegistry::builtin()).contains(dir),
                "and the file written on the first run names {dir}"
            );
        }
        // The two that answered nothing on 2026-11-18 are not shipped.
        for gone in ["ssdir.playsubspace.com", "zones.sscentral.com"] {
            assert!(
                !c.to_text(&MechanismRegistry::builtin()).contains(gone),
                "{gone} is still listed"
            );
        }
    }

    /// Every settings file written before this key had defaults carries
    /// `servers =` with nothing after it. Those players -- the only ones with
    /// a settings file at all -- are exactly the ones stuck with an empty zone
    /// browser, so an empty value has to mean the built-in list rather than
    /// "the player chose none".
    #[test]
    fn an_old_empty_list_picks_the_defaults_up_and_none_opts_out() {
        let (old, warnings) = Config::parse("[directory]\nservers =\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            old.directories, DEFAULT_DIRECTORIES,
            "an old file catches up"
        );

        let (off, warnings) = Config::parse("[directory]\nservers = none\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(off.directories.is_empty(), "and `none` is how you opt out");

        // ... which has to survive being written back out, or the opt-out
        // would last exactly until the next save.
        assert!(
            off.to_text(&MechanismRegistry::builtin())
                .contains("servers = none")
        );
        assert!(
            Config::parse(&off.to_text(&MechanismRegistry::builtin()))
                .0
                .directories
                .is_empty()
        );

        let (mine, _) = Config::parse("[directory]\nservers = dir.example:4990\n");
        assert_eq!(mine.directories, ["dir.example:4990"], "a choice is kept");
    }

    /// The player name is read for an old file and never written back: its home
    /// is the start-up screen, which remembers it in `login.ini`. Two places
    /// setting one thing is the fault this removed, and a file that is still
    /// written with the key would be that fault in another coat.
    #[test]
    fn the_player_name_is_read_once_and_never_written() {
        let (c, warnings) = Config::parse("[player]\nname = Pilot One\n");
        assert_eq!(
            c.name.as_deref(),
            Some("Pilot One"),
            "an old file still loads"
        );
        assert_eq!(warnings.len(), 1, "and is told where the name really lives");
        assert!(
            !c.to_text(&MechanismRegistry::builtin())
                .contains("[player]"),
            "but the key is not written again"
        );
        let (back, warnings) = Config::parse(&c.to_text(&MechanismRegistry::builtin()));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back.name, None, "so the seed is spent, not kept in sync");
    }

    #[test]
    fn rebinds_unbinds_and_reports_bad_lines() {
        let text = "\
[video]
scale = 2
fullscreen = maybe
[keys]
gun = Space, ctrl+KeyF   ; two keys
mine =
thor = Hyper+F6
warpdrive = F9
[sound]
loud = yes
";
        let (c, warnings) = Config::parse(text);
        assert_eq!(c.scale, Some(2));
        assert!(!c.fullscreen);
        assert_eq!(
            c.bindings.get(Action::Gun),
            &[
                Binding {
                    key: KeyCode::Space,
                    mods: Mods::Any
                },
                Binding {
                    key: KeyCode::KeyF,
                    mods: Mods::Ctrl
                }
            ]
        );
        assert!(c.bindings.get(Action::Mine).is_empty());
        // The bad thor line leaves its default alone.
        assert_eq!(
            c.bindings.get(Action::Thor),
            Bindings::default().get(Action::Thor)
        );
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(warnings[0].starts_with("line 3:"));
    }

    /// A settings file from before F11 became spectator mode keeps working:
    /// F11 spectates and no longer also takes a screenshot. And a player who
    /// bound F11 to something themselves keeps it.
    #[test]
    fn an_old_settings_file_hands_f11_to_spectator_mode() {
        let f11 = |mods| Binding {
            key: KeyCode::F11,
            mods,
        };
        let print = Binding {
            key: KeyCode::PrintScreen,
            mods: Mods::Any,
        };
        let (c, _) = Config::parse(
            "[keys]
screenshot = PrintScreen, F11
",
        );
        assert_eq!(c.bindings.get(Action::Screenshot), &[print]);
        assert_eq!(c.bindings.get(Action::Spectate), &[f11(Mods::Any)]);

        // Their own use of F11 wins, and spectate waits to be given a key.
        let (c, _) = Config::parse(
            "[keys]
thor = F11
",
        );
        assert_eq!(c.bindings.get(Action::Thor), &[f11(Mods::Any)]);
        assert!(c.bindings.get(Action::Spectate).is_empty());

        // A file that names spectate is taken at its word.
        let (c, _) = Config::parse(
            "[keys]
screenshot = PrintScreen, F11
spectate = F10
",
        );
        assert_eq!(c.bindings.get(Action::Screenshot), &[print, f11(Mods::Any)]);

        // And a fresh file round-trips with spectate on F11 alone.
        let (back, w) = Config::parse(&Config::default().to_text(&MechanismRegistry::builtin()));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(back.bindings.get(Action::Spectate), &[f11(Mods::Any)]);
        assert_eq!(back.bindings.get(Action::Screenshot), &[print]);
    }

    /// A settings file whose player already uses Ctrl+H, for an action or
    /// a macro, keeps it: hiding pack widgets falls back to a free key and
    /// says so, and with none free waits to be given one. One press never
    /// does two things.
    #[test]
    fn hiding_pack_widgets_never_shares_ctrl_h() {
        let ctrl = |key| Binding {
            key,
            mods: Mods::Ctrl,
        };
        let hide = |c: &Config| c.bindings.get(Action::HidePackWidgets).to_vec();
        let (c, w) = Config::parse("[keys]\nthor = F6\n");
        assert_eq!(hide(&c), [ctrl(KeyCode::KeyH)], "the default");
        assert!(w.is_empty(), "{w:?}");

        let (c, w) = Config::parse("[keys]\nthor = Ctrl+KeyH\n");
        assert_eq!(hide(&c), [ctrl(KeyCode::KeyJ)]);
        assert!(w.iter().any(|w| w.contains("Ctrl+KeyJ")), "{w:?}");

        // A plain H fires with Ctrl held too, and so does a macro.
        let (c, _) = Config::parse("[keys]\nthor = KeyH\n[macros]\nCtrl+KeyJ = hello\n");
        assert_eq!(hide(&c), [ctrl(KeyCode::KeyK)]);

        let (c, w) = Config::parse(
            "[keys]\nthor = Ctrl+KeyH, Ctrl+KeyJ, Ctrl+KeyK\nburst = Ctrl+KeyU, Ctrl+KeyY\n",
        );
        assert!(hide(&c).is_empty(), "every key in use");
        assert!(w.iter().any(|w| w.contains("unbound")), "{w:?}");

        // A file that names the action is taken at its word, clash or not.
        let (c, w) = Config::parse("[keys]\nthor = Ctrl+KeyH\nhide_pack_widgets = Ctrl+KeyH\n");
        assert_eq!(hide(&c), [ctrl(KeyCode::KeyH)]);
        assert!(w.is_empty(), "{w:?}");
    }

    #[test]
    fn macros_keep_semicolons_and_round_trip() {
        let text = "[macros]\n; a comment line\nCtrl+F1 = 'need help ; now\nF9 = ;2;hi #squad\nbadkey = x\n";
        let (c, warnings) = Config::parse(text);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            c.macros,
            vec![
                (
                    Binding {
                        key: KeyCode::F1,
                        mods: Mods::Ctrl
                    },
                    "'need help ; now".to_string()
                ),
                (
                    Binding {
                        key: KeyCode::F9,
                        mods: Mods::Any
                    },
                    ";2;hi #squad".to_string()
                ),
            ]
        );
        assert_eq!(
            Config::parse(&c.to_text(&MechanismRegistry::builtin()))
                .0
                .macros,
            c.macros
        );
    }

    /// The category volumes are `[audio]` keys beside `volume`. A file from
    /// before they existed reads as every category at full.
    #[test]
    fn audio_category_keys() {
        let (c, warnings) =
            Config::parse("[audio]\nvolume = 50\nweapons = 30\nui = 80\nvoice = 0\npacks = 60\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(c.volume, 50);
        assert_eq!(
            c.mix,
            crate::audio::Mix {
                weapons: 30,
                ui: 80,
                voice: 0,
                engine: 100,
                packs: 60,
                ..crate::audio::Mix::default()
            }
        );
        let (old, _) = Config::parse("[audio]\nvolume = 50\n");
        assert_eq!(old.mix, crate::audio::Mix::default());
        let (bad, warnings) = Config::parse("[audio]\nengine = 300\n");
        assert_eq!(bad.mix.engine, 100, "out of range keeps the default");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let text = Config::default().to_text(&MechanismRegistry::builtin());
        for key in ["weapons = 100", "ui = 100", "voice = 100", "engine = 100"] {
            assert!(text.contains(key), "{text}");
        }
    }

    #[test]
    fn creates_the_default_file_once() {
        let dir = std::env::temp_dir().join(format!("oss-config-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(Config::load(&path, true, &MechanismRegistry::builtin()).is_err());
        let (c, _) = Config::load(&path, false, &MechanismRegistry::builtin()).unwrap();
        assert_eq!(c, Config::default());
        std::fs::write(&path, "[audio]\nmute = yes\n").unwrap();
        assert!(
            Config::load(&path, false, &MechanismRegistry::builtin())
                .unwrap()
                .0
                .mute
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rule itself is pinned by the test above. This pins the *explanation*:
    /// the OS reports a missing explicit file as `os error 2` (or `os error 3`
    /// when the folder is what is missing), which states no rule at all, and
    /// having to rediscover the rule from that is why this came back as an item.
    #[test]
    fn a_missing_explicit_file_says_what_to_do_about_it() {
        let dir = std::env::temp_dir().join(format!("oss-config-say-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let _ = std::fs::remove_dir_all(&dir);
        let e = Config::load(&path, true, &MechanismRegistry::builtin()).unwrap_err();
        assert!(e.contains("--config"), "{e}");
        assert!(e.contains("empty file"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
