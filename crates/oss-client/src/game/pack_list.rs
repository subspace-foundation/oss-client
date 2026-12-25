//! What the Packs menu shows and remembers: every pack the zone offered and
//! every `--pack` loaded, what state each is in and why, and the player's
//! choices (optional packs turned off, packs muted, the HUD style picked in
//! each zone), which are kept across connections in `packs.txt` beside the
//! settings file.
//!
//! Nothing here draws or touches the network, so the rules can be checked
//! without a window: the sandbox feeds it the session's pack events and
//! carries out what a choice asks for.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oss_proto::ext::AckPack;
use oss_session::pack::Pack;
use oss_session::pack_signature;

use crate::config::ZoneScripts;

pub const BRACKET_PAGING: bool = cfg!(any(target_os = "macos", target_arch = "wasm32"));

/// Bounds shared by all three pages, including eight pixels outside
/// the fill for the border and a gap to the view edge.
#[derive(Clone, Copy)]
pub struct PackWindow {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Where a pack row came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Listed by the zone, not here yet (being fetched, or it failed).
    Zone,
    /// The zone's, read from the pack cache.
    Cached,
    /// The zone's, downloaded this connection.
    Downloaded,
    /// Loaded with `--pack`, for development.
    Local,
}

/// What a pack is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Asked for; the zone has not answered yet.
    Fetching,
    /// Loaded, and its script (if it has one) running.
    On,
    /// Turned off by the player in this menu.
    Off,
    /// A cosmetic pack held back: the player turned "Show cosmetics" off.
    Held,
    /// A zone pack whose script "Zone scripts" holds back: its art is drawn,
    /// its script does not run.
    ScriptsHeld,
    /// A HUD style the player hasn't picked in this zone: it doesn't run
    /// (pack-format, "HUD styles"). The HUD menu picks one.
    Style,
    /// Its script stopped by itself; the sentence says why.
    Stopped(String),
    /// Inactive: it never loaded, and the sentence says why (the spec's
    /// message where there is one).
    Failed(String),
}

/// One pack in the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub pack_id: String,
    /// `1.2.3`.
    pub version: String,
    /// The manifest's name, or the pack id until the pack is here.
    pub name: String,
    /// The manifest's authors, joined.
    pub authors: String,
    /// The pack's files, unpacked, in bytes; 0 until the pack is here.
    pub size: u64,
    /// The zone requires it: it cannot be turned off here, since the zone
    /// keeps a player without it out of the arenas that need it.
    pub required: bool,
    /// The `DATA` index the pack's script talks on.
    pub pack_idx: u16,
    pub source: Source,
    pub state: State,
    pub muted: bool,
    /// The player turned off this pack's letter menu key (K).
    pub letter_off: bool,
    /// The manifest says `cosmetic = true`: "Show cosmetics" off holds it
    /// back, and the zone can't require it.
    pub cosmetic: bool,
    /// The manifest says `hud_style = true`: it runs only as the style the
    /// player picks in the HUD menu, and the zone can't require it.
    pub hud_style: bool,
    /// The pack has a script to run (an entry).
    pub has_script: bool,
    /// Signed by a key this client trusts, with every condition the spec
    /// sets (`pack_signature::signed`). Never for a `--pack` pack.
    pub signed: bool,
}

impl Row {
    /// Whether the player may turn this pack off (or back on).
    pub fn switchable(&self) -> bool {
        !self.required
            && !self.hud_style
            && matches!(
                self.state,
                State::On | State::Off | State::Stopped(_) | State::ScriptsHeld
            )
    }

    /// The state in a few words: the state word, then the reason when there
    /// is one. The menu shows the two apart ([`Self::state_word`] in the
    /// row, [`Self::reason`] under the list); the tests read them together.
    #[cfg(test)]
    pub fn state_text(&self) -> String {
        match &self.state {
            State::Held => "off: Show cosmetics is off (Settings)".into(),
            State::ScriptsHeld => "art only: Zone scripts (Settings)".into(),
            State::Style => "style: not picked (HUD menu)".into(),
            State::Stopped(why) => format!("stopped: {why}"),
            State::Failed(why) => format!("failed: {why}"),
            _ => self.state_word().into(),
        }
    }

    /// The state in one word, for the menu's state column.
    pub fn state_word(&self) -> &'static str {
        match self.state {
            State::Fetching => "fetching",
            State::On => "on",
            State::Off => "off",
            State::Held => "held",
            State::ScriptsHeld => "art only",
            State::Style => "style",
            State::Stopped(_) => "stopped",
            State::Failed(_) => "failed",
        }
    }

    /// Why the pack isn't running, when there is more to say than its state
    /// word: a failure or stop reason, or the setting holding it back.
    pub fn reason(&self) -> Option<String> {
        match &self.state {
            State::Held => Some("held back: Show cosmetics is off (Settings)".into()),
            State::ScriptsHeld => Some(if self.signed {
                "script held back: Zone scripts is Off (Settings)".into()
            } else {
                "script held back: not signed by a trusted publisher (Zone scripts, Settings)"
                    .into()
            }),
            State::Style => {
                Some("a HUD style, not picked: pick it in the HUD menu (Esc, H)".into())
            }
            State::Stopped(why) => Some(format!("stopped: {why}")),
            State::Failed(why) => Some(format!("failed: {why}")),
            // A style that runs says so, as the Packs menu can't switch it.
            State::On if self.hud_style => {
                Some("your HUD style here: change it in the HUD menu (Esc, H)".into())
            }
            _ => None,
        }
    }

    /// Where the pack came from, in a word.
    pub fn source_text(&self) -> &'static str {
        match self.source {
            Source::Zone => "zone",
            Source::Cached => "cached",
            Source::Downloaded => "downloaded",
            Source::Local => "local",
        }
    }
}

/// `1.2.3` from the wire's three numbers.
fn version(v: [u16; 3]) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

/// A size for people: bytes, then KB and MB (1024s), one decimal under 10.
pub fn size_text(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    let (n, unit) = if b < KB {
        return format!("{bytes} B");
    } else if b < KB * KB {
        (b / KB, "KB")
    } else {
        (b / (KB * KB), "MB")
    };
    if n < 10.0 {
        format!("{n:.1} {unit}")
    } else {
        format!("{n:.0} {unit}")
    }
}

/// The player's choices, by pack id, so they hold for every version of a pack
/// and on every zone that serves it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prefs {
    /// Optional packs turned off.
    pub off: BTreeSet<String>,
    /// Packs whose sounds are not played.
    pub muted: BTreeSet<String>,
    /// Packs that may not take a letter key (V, say) to open their menu;
    /// they fall back to a key that does not type.
    pub letters_off: BTreeSet<String>,
    /// The HUD style picked in each zone, by the zone's address (pack-format
    /// "HUD styles": the pick is saved for each zone). A zone with none
    /// picked has no entry.
    pub styles: BTreeMap<String, String>,
}

impl Prefs {
    /// Reads `packs.txt`: `off = a, b` and `muted = c` lines, and a
    /// `style = <zone> <pack id>` line for each zone with a HUD style
    /// picked. A missing or unreadable file is no choices; a line it doesn't
    /// know is skipped.
    pub fn parse(text: &str) -> Self {
        let mut p = Prefs::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            if key == "style" {
                if let Some((zone, id)) = value.trim().split_once(' ')
                    && !zone.is_empty()
                    && !id.trim().is_empty()
                {
                    p.styles.insert(zone.into(), id.trim().into());
                }
                continue;
            }
            let set = match key.as_str() {
                "off" => &mut p.off,
                "muted" => &mut p.muted,
                "letters_off" => &mut p.letters_off,
                _ => continue,
            };
            set.extend(
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            );
        }
        p
    }

    pub fn to_text(&self) -> String {
        let list = |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>().join(", ");
        let mut text = format!(
            "; The Packs menu's choices, by pack id. Required packs are never off.\n\
             off = {}\n\
             muted = {}\n\
             letters_off = {}\n",
            list(&self.off),
            list(&self.muted),
            list(&self.letters_off)
        );
        if !self.styles.is_empty() {
            text.push_str("; The HUD style picked in each zone: style = <zone> <pack id>.\n");
        }
        for (zone, id) in &self.styles {
            text.push_str(&format!("style = {zone} {id}\n"));
        }
        text
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_text())
    }
}

/// What a key in the menu asks the game to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Stop this pack's script; it stays off on later connections.
    TurnOff { pack_id: String },
    /// Start this pack's script again, on its `DATA` index.
    TurnOn { pack_id: String, pack_idx: u16 },
    /// Play or silence this pack's sounds.
    Mute { pack_id: String, muted: bool },
    /// Let this pack take a letter as its menu key, or not; a running pack
    /// starts again to pick its key afresh.
    LetterKey { pack_id: String, pack_idx: u16 },
    /// Empty the pack cache (asked twice).
    ClearCache,
    /// Delete this pack's saved data for this zone (asked twice).
    ClearData { pack_id: String },
}

/// The keys this client trusts to sign packs: its own, never the zone's
/// (pack-format, "Where a signature travels"). The Foundation's by default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedKeys(pub Vec<[u8; 32]>);

impl Default for TrustedKeys {
    fn default() -> Self {
        Self(vec![pack_signature::FOUNDATION_KEY])
    }
}

/// The Packs menu: its rows, the selected one, the saved choices.
#[derive(Debug, Default)]
pub struct PackList {
    pub rows: Vec<Row>,
    pub selected: usize,
    /// Lines that fit at the last draw, for paging.
    pub page_rows: usize,
    pub prefs: Prefs,
    /// Where `prefs` are saved; `None` keeps them for this run only.
    prefs_path: Option<PathBuf>,
    /// C was pressed once: the next C clears the cache.
    pub clear_armed: bool,
    /// D was pressed once: the next D clears the selected pack's saved data.
    pub clear_data_armed: bool,
    /// The pack cache's archives and their bytes, counted when the menu opens.
    pub cache: (usize, u64),
    /// The menu is on screen.
    pub open: bool,
    /// "Show cosmetics" is off: cosmetic packs are held back.
    pub cosmetics_hidden: bool,
    /// "Zone scripts": which zone packs may run their scripts.
    pub zone_scripts: ZoneScripts,
    /// The keys a pack signature must verify against for "Signed only".
    pub trusted: TrustedKeys,
    /// The player was told this zone's scripts are held back.
    scripts_noticed: bool,
    /// The picked pack's Look page, shown in place of the list (L).
    pub look: Option<crate::game::look_page::LookPage>,
    /// The zone the HUD style pick is kept for: its address, or `offline`.
    zone: String,
    /// The Console page (O), when it is open.
    pub console: Option<crate::game::pack_console::ConsolePage>,
}

impl PackList {
    /// Reads the saved choices from `path` and saves there from now on.
    /// Returns the HUD styles to stop or start under the saved picks: a
    /// `--pack` style that arrived before them waits for its pick.
    pub fn use_prefs(&mut self, path: Option<PathBuf>) -> Vec<Choice> {
        self.prefs = path.as_deref().map(Prefs::load).unwrap_or_default();
        self.prefs_path = path;
        self.settle_styles()
    }

    fn save(&self) {
        if let Some(path) = &self.prefs_path
            && let Err(e) = self.prefs.save(path)
        {
            log::warn!("couldn't save {}: {e}", path.display());
        }
    }

    fn row_mut(&mut self, pack_id: &str) -> Option<&mut Row> {
        self.rows.iter_mut().find(|r| r.pack_id == pack_id)
    }

    /// The zone's list (`CAPS_ACK`): a row per pack, required first, each
    /// fetching until it is ready or fails.
    pub fn listed(&mut self, packs: &[AckPack]) {
        let mut sorted: Vec<&AckPack> = packs.iter().collect();
        sorted.sort_by_key(|p| !p.required);
        for p in sorted {
            let row = Row {
                pack_id: p.pack.id.clone(),
                version: version(p.pack.version),
                name: p.pack.id.clone(),
                authors: String::new(),
                size: 0,
                required: p.required,
                pack_idx: p.pack_idx,
                source: Source::Zone,
                state: State::Fetching,
                muted: self.prefs.muted.contains(&p.pack.id),
                letter_off: self.prefs.letters_off.contains(&p.pack.id),
                cosmetic: false,
                hud_style: false,
                has_script: false,
                signed: false,
            };
            match self.row_mut(&p.pack.id) {
                // The same version listed again after it failed: the session
                // doesn't fetch a failed archive twice, so the row would sit
                // at "fetching" for good. It stays failed.
                Some(old)
                    if matches!(old.state, State::Failed(_)) && old.version == row.version => {}
                Some(old) => *old = row,
                None => self.rows.push(row),
            }
        }
    }

    /// A pack is here. Returns whether to start it: not when the player
    /// turned it off, which only an optional pack can be.
    pub fn ready(&mut self, listing: &AckPack, pack: &Pack, cached: bool) -> bool {
        let source = if cached {
            Source::Cached
        } else {
            Source::Downloaded
        };
        let signed = pack_signature::signed(listing, pack, &self.trusted.0);
        self.arrived(pack, listing.required, listing.pack_idx, source, signed)
    }

    /// A `--pack` loaded for development. Returns whether to start it.
    pub fn local(&mut self, pack: &Pack, pack_idx: u16) -> bool {
        self.arrived(pack, false, pack_idx, Source::Local, false)
    }

    /// Whether "Zone scripts" lets `row`'s script run. A `--pack` pack is
    /// the player's own, not the zone's, and a pack with no script has
    /// nothing to hold back.
    fn scripts_allowed(zone_scripts: ZoneScripts, row: &Row) -> bool {
        row.source == Source::Local || !row.has_script || zone_scripts.allows(row.signed)
    }

    fn arrived(
        &mut self,
        pack: &Pack,
        required: bool,
        pack_idx: u16,
        source: Source,
        signed: bool,
    ) -> bool {
        let id = &pack.manifest.pack_id;
        let cosmetic = pack.manifest.cosmetic;
        let hud_style = pack.manifest.hud_style;
        // A cosmetic pack and a HUD style are always optional (pack-format,
        // "Cosmetic packs" and "HUD styles").
        let required = required && !cosmetic && !hud_style;
        // A style runs only as the player's pick here; the HUD menu, not
        // the Packs menu, turns it on and off.
        let unpicked = hud_style && self.saved_style() != Some(id.as_str());
        let off = !required && !hud_style && self.prefs.off.contains(id);
        let held = cosmetic && self.cosmetics_hidden;
        let mut row = Row {
            pack_id: id.clone(),
            version: pack.manifest.version.clone(),
            name: pack.manifest.name.clone(),
            authors: pack.manifest.authors.join(", "),
            size: pack.files.values().map(|f| f.len() as u64).sum(),
            required,
            pack_idx,
            source,
            state: State::On,
            muted: self.prefs.muted.contains(id),
            letter_off: self.prefs.letters_off.contains(id),
            cosmetic,
            hud_style,
            has_script: pack.entry.is_some(),
            signed,
        };
        let scripts_held = !Self::scripts_allowed(self.zone_scripts, &row);
        row.state = if unpicked {
            State::Style
        } else if off {
            State::Off
        } else if held {
            State::Held
        } else if scripts_held {
            State::ScriptsHeld
        } else {
            State::On
        };
        match self.row_mut(id) {
            Some(old) => *old = row,
            None => self.rows.push(row),
        }
        !unpicked && !off && !held && !scripts_held
    }

    /// The zone's HUD styles, picked or not, in list order: each one's pack
    /// id and name. A style still coming, or one that failed, isn't offered.
    pub fn styles(&self) -> Vec<(String, String)> {
        self.rows
            .iter()
            .filter(|r| r.hud_style && !matches!(r.state, State::Fetching | State::Failed(_)))
            .map(|r| (r.pack_id.clone(), r.name.clone()))
            .collect()
    }

    /// The HUD style the player picked for this zone, if any: a pack the
    /// list knows as a style. A saved pick whose pack is here but no longer
    /// a style, or isn't here, names none.
    pub fn picked_style(&self) -> Option<&str> {
        self.saved_style()
            .filter(|id| self.rows.iter().any(|r| r.hud_style && r.pack_id == *id))
    }

    /// The pack id saved as this zone's HUD style pick, whatever that pack
    /// is now.
    fn saved_style(&self) -> Option<&str> {
        self.prefs.styles.get(self.zone_key()).map(String::as_str)
    }

    /// The zone the style pick is kept for: `offline` before any zone.
    fn zone_key(&self) -> &str {
        if self.zone.is_empty() {
            "offline"
        } else {
            &self.zone
        }
    }

    /// The player picks `pick` as this zone's HUD style, or none, and the
    /// pick is saved. Returns the packs to stop (the style picked before)
    /// and start (the new one, unless a setting holds it back).
    pub fn pick_style(&mut self, pick: Option<String>) -> Vec<Choice> {
        let mut out = Vec::new();
        let old = self.saved_style().map(String::from);
        if old == pick {
            return out;
        }
        let zone = self.zone_key().to_string();
        match &pick {
            Some(id) => self.prefs.styles.insert(zone, id.clone()),
            None => self.prefs.styles.remove(&zone),
        };
        self.save();
        out.extend(self.settle_styles());
        out
    }

    /// Puts every HUD style that is here in step with this zone's pick: a
    /// style running that isn't the pick stops, and the pick starts unless
    /// a setting holds it back. Returns the packs to stop, then those to
    /// start.
    fn settle_styles(&mut self) -> Vec<Choice> {
        let pick = self.picked_style().map(String::from);
        let (hidden, zone_scripts) = (self.cosmetics_hidden, self.zone_scripts);
        let (mut stop, mut start) = (Vec::new(), Vec::new());
        for row in &mut self.rows {
            if !row.hud_style || matches!(row.state, State::Fetching | State::Failed(_)) {
                continue;
            }
            let picked = pick.as_deref() == Some(row.pack_id.as_str());
            if !picked {
                if matches!(row.state, State::On | State::Stopped(_)) {
                    stop.push(Choice::TurnOff {
                        pack_id: row.pack_id.clone(),
                    });
                }
                row.state = State::Style;
            } else if row.state == State::Style {
                row.state = if row.cosmetic && hidden {
                    State::Held
                } else if !Self::scripts_allowed(zone_scripts, row) {
                    State::ScriptsHeld
                } else {
                    start.push(Choice::TurnOn {
                        pack_id: row.pack_id.clone(),
                        pack_idx: row.pack_idx,
                    });
                    State::On
                };
            }
        }
        stop.extend(start);
        stop
    }

    /// "Zone scripts" changed. Holds back the script of every zone pack
    /// running (or stopped) that it no longer allows, and starts again each
    /// one it held back that it now allows. Returns the packs to stop or
    /// start; a pack the player turned off, or a cosmetic one "Show
    /// cosmetics" holds back, stays as it is. Tests only: the game sets
    /// both settings at once ([`Self::set_switches`]).
    #[cfg(test)]
    pub fn set_zone_scripts(&mut self, zone_scripts: ZoneScripts) -> Vec<Choice> {
        self.set_switches(self.cosmetics_hidden, zone_scripts)
    }

    /// "Show cosmetics" (`hidden` when off) and "Zone scripts" together, as
    /// one settings save sets them: both are taken first, then each pack is
    /// settled once, so no script starts that either setting holds back.
    /// Returns the packs to stop or start. A pack the player turned off, and
    /// one that failed or is still coming, stays as it is.
    pub fn set_switches(&mut self, hidden: bool, zone_scripts: ZoneScripts) -> Vec<Choice> {
        self.cosmetics_hidden = hidden;
        self.zone_scripts = zone_scripts;
        let mut out = Vec::new();
        for row in &mut self.rows {
            let running = matches!(row.state, State::On | State::Stopped(_));
            if !running && !matches!(row.state, State::Held | State::ScriptsHeld) {
                continue;
            }
            let held = if row.cosmetic && hidden {
                Some(State::Held)
            } else if !Self::scripts_allowed(zone_scripts, row) {
                Some(State::ScriptsHeld)
            } else {
                None
            };
            match (held, running) {
                (Some(state), true) => {
                    row.state = state;
                    out.push(Choice::TurnOff {
                        pack_id: row.pack_id.clone(),
                    });
                }
                (Some(state), false) => row.state = state,
                (None, false) => {
                    row.state = State::On;
                    out.push(Choice::TurnOn {
                        pack_id: row.pack_id.clone(),
                        pack_idx: row.pack_idx,
                    });
                }
                (None, true) => {}
            }
        }
        out
    }

    /// A new connection to a zone, at `address` (`None` offline): its
    /// scripts may be held back afresh, and the player is told again. Its
    /// HUD style is the one picked for it: returns the styles already here
    /// (`--pack` ones) to stop or start under that pick.
    pub fn new_zone(&mut self, address: Option<&str>) -> Vec<Choice> {
        self.scripts_noticed = false;
        self.zone = address.unwrap_or("offline").to_string();
        self.settle_styles()
    }

    /// The zone this game is in, at `address` (`None` offline), as the
    /// game enters an arena: a zone with no extensions sends no grant, and
    /// a redirect moves the game, so the HUD styles follow the pick here
    /// too. Returns the styles to stop or start; none if the zone is the
    /// same.
    pub fn in_zone(&mut self, address: Option<&str>) -> Vec<Choice> {
        let zone = address.unwrap_or("offline");
        if self.zone_key() == zone {
            return Vec::new();
        }
        self.zone = zone.to_string();
        self.settle_styles()
    }

    /// The line to show the player, once per zone, when "Zone scripts" holds
    /// back at least one of the zone's packs; `None` otherwise, or when it was
    /// shown already.
    pub fn scripts_notice(&mut self) -> Option<&'static str> {
        if self.scripts_noticed || !self.rows.iter().any(|r| r.state == State::ScriptsHeld) {
            return None;
        }
        self.scripts_noticed = true;
        Some("This zone's own scripts are off: settings")
    }

    /// "Show cosmetics" turned off (`hidden`) or on. Off holds back every
    /// cosmetic pack that is running (or stopped); on starts again each one
    /// it held back, unless the player turned that pack off. Returns the
    /// packs to stop or start. Tests only: the game sets both settings at
    /// once ([`Self::set_switches`]).
    #[cfg(test)]
    pub fn set_cosmetics_hidden(&mut self, hidden: bool) -> Vec<Choice> {
        self.set_switches(hidden, self.zone_scripts)
    }

    /// A pack the zone listed is inactive, with the reason to show.
    pub fn failed(&mut self, listing: &AckPack, reason: &str) {
        if self.row_mut(&listing.pack.id).is_none() {
            self.listed(std::slice::from_ref(listing));
        }
        if let Some(row) = self.row_mut(&listing.pack.id) {
            row.state = State::Failed(reason.to_string());
        }
    }

    /// The pack that lights the zone (spec page `lighting`): of the packs
    /// loaded and enabled, the first in the zone's order with a `[lighting]`
    /// table. A pack whose script stopped is still loaded and enabled. A HUD
    /// style never lights it: a style reaches the player's HUD only.
    pub fn lighting_pack<'a>(&self, packs: &'a [Pack]) -> Option<&'a Pack> {
        self.rows
            .iter()
            .filter(|r| matches!(r.state, State::On | State::Stopped(_) | State::ScriptsHeld))
            .filter(|r| !r.hud_style)
            .filter_map(|r| {
                let pack = packs
                    .iter()
                    .find(|p| p.manifest.pack_id == r.pack_id && p.manifest.lighting.is_some())?;
                Some((r.pack_idx, pack))
            })
            .min_by_key(|(idx, _)| *idx)
            .map(|(_, pack)| pack)
    }

    /// The packs whose `[stock_sheets]` replace stock sheets (pack-format
    /// "Stock sheets"): of the packs loaded and enabled, those with the
    /// table, in the zone's order. A cosmetic pack held back by "Show
    /// cosmetics" is not enabled, so its replacements aren't drawn. A HUD
    /// style isn't one of them: it has its own step, ahead of them
    /// ([`Self::style_sheet_pack`]), for HUD sheets only.
    pub fn sheet_packs<'a>(&self, packs: &'a [Pack]) -> Vec<&'a Pack> {
        let mut found: Vec<(u16, &'a Pack)> = self
            .rows
            .iter()
            .filter(|r| matches!(r.state, State::On | State::Stopped(_) | State::ScriptsHeld))
            .filter(|r| !r.hud_style)
            .filter_map(|r| {
                let pack = packs.iter().find(|p| {
                    p.manifest.pack_id == r.pack_id && p.manifest.stock_sheets.is_present()
                })?;
                Some((r.pack_idx, pack))
            })
            .collect();
        found.sort_by_key(|(idx, _)| *idx);
        found.into_iter().map(|(_, pack)| pack).collect()
    }

    /// The player's HUD style, if it runs and has `[stock_sheets]`: its HUD
    /// sheets come ahead of every other source (pack-format "Which
    /// replacement is drawn"). As for a zone pack, a stopped script or one
    /// "Zone scripts" holds back keeps its graphics, and a cosmetic style
    /// held back by "Show cosmetics" has none.
    pub fn style_sheet_pack<'a>(&self, packs: &'a [Pack]) -> Option<&'a Pack> {
        let id = self.picked_style()?;
        let row = self.rows.iter().find(|r| r.pack_id == id)?;
        if !matches!(
            row.state,
            State::On | State::Stopped(_) | State::ScriptsHeld
        ) {
            return None;
        }
        packs
            .iter()
            .find(|p| p.manifest.pack_id == id && p.manifest.stock_sheets.is_present())
    }

    /// A running pack's script stopped by itself (it overran, or failed).
    pub fn stopped(&mut self, pack_id: &str, why: String) {
        if let Some(row) = self.row_mut(pack_id)
            && row.state == State::On
        {
            row.state = State::Stopped(why);
        }
    }

    /// A stopped pack's script runs again (a `--pack-watch` reload).
    pub fn restarted(&mut self, pack_id: &str) {
        if let Some(row) = self.row_mut(pack_id)
            && matches!(row.state, State::Stopped(_))
        {
            row.state = State::On;
        }
    }

    /// Whether the player turned this pack off, "Show cosmetics" or "Zone
    /// scripts" holds it (its script) back, or it is a HUD style not picked.
    pub fn is_off(&self, pack_id: &str) -> bool {
        self.rows.iter().any(|r| {
            r.pack_id == pack_id
                && matches!(
                    r.state,
                    State::Off | State::Held | State::ScriptsHeld | State::Style
                )
        })
    }

    /// Up or down the list, staying on it.
    pub fn select(&mut self, step: isize) {
        let order = self.display_order();
        let at = order.iter().position(|&i| i == self.selected).unwrap_or(0) as isize;
        let last = order.len().saturating_sub(1) as isize;
        self.selected = order
            .get((at + step).clamp(0, last) as usize)
            .copied()
            .unwrap_or(0);
        self.clear_armed = false;
        self.clear_data_armed = false;
    }

    /// The rows in the order the Packs menu draws them: the packs the zone
    /// requires, then the optional ones (`--pack` packs among them), each in
    /// list order. Up and Down walk this order.
    pub fn display_order(&self) -> Vec<usize> {
        let (mut order, optional): (Vec<usize>, Vec<usize>) =
            (0..self.rows.len()).partition(|&i| self.rows[i].required);
        order.extend(optional);
        order
    }

    /// Puts the selection on the first row the menu draws.
    pub fn select_first(&mut self) {
        self.selected = self.display_order().first().copied().unwrap_or(0);
    }

    /// On or off for the selected pack, if it may be switched. The choice
    /// is saved, so it holds after a reconnect.
    pub fn toggle_selected(&mut self) -> Option<Choice> {
        self.clear_armed = false;
        self.clear_data_armed = false;
        let row = self.rows.get_mut(self.selected)?;
        if !row.switchable() {
            return None;
        }
        let choice = if row.state == State::Off {
            self.prefs.off.remove(&row.pack_id);
            if row.cosmetic && self.cosmetics_hidden {
                // On, but held back until "Show cosmetics" is on again.
                row.state = State::Held;
                self.save();
                return None;
            }
            if !Self::scripts_allowed(self.zone_scripts, row) {
                // On, but its script held back by "Zone scripts".
                row.state = State::ScriptsHeld;
                self.save();
                return None;
            }
            row.state = State::On;
            Choice::TurnOn {
                pack_id: row.pack_id.clone(),
                pack_idx: row.pack_idx,
            }
        } else {
            row.state = State::Off;
            self.prefs.off.insert(row.pack_id.clone());
            Choice::TurnOff {
                pack_id: row.pack_id.clone(),
            }
        };
        self.save();
        Some(choice)
    }

    /// Mutes or unmutes the selected pack's sounds, and saves the choice.
    pub fn mute_selected(&mut self) -> Option<Choice> {
        self.clear_armed = false;
        self.clear_data_armed = false;
        let row = self.rows.get_mut(self.selected)?;
        row.muted = !row.muted;
        if row.muted {
            self.prefs.muted.insert(row.pack_id.clone());
        } else {
            self.prefs.muted.remove(&row.pack_id);
        }
        let choice = Choice::Mute {
            pack_id: row.pack_id.clone(),
            muted: row.muted,
        };
        self.save();
        Some(choice)
    }

    /// K: lets the selected pack take a letter (V, say) as its menu key, or
    /// not, and saves the choice. A pack the zone requires never may.
    pub fn letter_key_selected(&mut self) -> Option<Choice> {
        self.clear_armed = false;
        self.clear_data_armed = false;
        let row = self.rows.get_mut(self.selected)?;
        if row.required {
            return None;
        }
        row.letter_off = !row.letter_off;
        if row.letter_off {
            self.prefs.letters_off.insert(row.pack_id.clone());
        } else {
            self.prefs.letters_off.remove(&row.pack_id);
        }
        let choice = Choice::LetterKey {
            pack_id: row.pack_id.clone(),
            pack_idx: row.pack_idx,
        };
        self.save();
        Some(choice)
    }

    /// Whether the pack may take a letter as its menu key: not one the zone
    /// requires, nor one the player said no for. A pack not in the list
    /// (`--pack`) is the player's own choice, so it may.
    pub fn letter_key_allowed(&self, pack_id: &str) -> bool {
        !self.prefs.letters_off.contains(pack_id)
            && !self.rows.iter().any(|r| r.pack_id == pack_id && r.required)
    }

    /// D: the first press asks, the second clears the selected pack's saved
    /// data.
    pub fn clear_data(&mut self) -> Option<Choice> {
        self.clear_armed = false;
        let pack_id = self.rows.get(self.selected)?.pack_id.clone();
        if std::mem::take(&mut self.clear_data_armed) {
            Some(Choice::ClearData { pack_id })
        } else {
            self.clear_data_armed = true;
            None
        }
    }

    /// C: the first press asks, the second clears.
    pub fn clear_cache(&mut self) -> Option<Choice> {
        self.clear_data_armed = false;
        if self.clear_armed {
            self.clear_armed = false;
            Some(Choice::ClearCache)
        } else {
            self.clear_armed = true;
            None
        }
    }
}

/// The first line to draw so that line `picked` shows in a window of
/// `visible` lines out of `total`: the top, until the pick would fall off
/// the bottom; then the pick on the last line shown. The Packs list and a
/// pack's Look page scroll alike.
pub fn first_shown(picked: usize, visible: usize, total: usize) -> usize {
    let visible = visible.max(1);
    if total <= visible || picked < visible {
        0
    } else {
        (picked + 1 - visible).min(total - visible)
    }
}

/// Where the ^ and v scroll markers are drawn across a view this wide, on
/// the Packs list and on a Look page.
pub fn marker_x(view_w: f32) -> f32 {
    view_w - 40.0
}

/// Columns between a line's end and the scroll markers.
pub const MARKER_GAP: usize = 4;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use oss_proto::ext::{AckPack, PackEntry};
    use oss_session::pack::{Manifest, Pack};

    use super::{Choice, PackList, Prefs, Source, State, size_text};

    fn listing(id: &str, required: bool, pack_idx: u16) -> AckPack {
        AckPack {
            pack_idx,
            required,
            signature: None,
            pack: PackEntry {
                id: id.into(),
                version: [1, 2, 0],
                sha256: [7; 32],
            },
        }
    }

    /// The spec's signed pack: the `explicit-entry.zip` fixture (a script
    /// and three sounds), its listing, and the signature file of the spec's
    /// `valid` case, made with a key for the vectors only.
    fn signed_pack() -> (Pack, AckPack, [u8; 32]) {
        use oss_proto::ext::PackSignature;
        use oss_session::{pack, pack_signature};
        let zip: &[u8] = include_bytes!(
            "../../../oss-session/tests/vectors/pack-format/fixtures/explicit-entry.zip"
        );
        let pack = pack::validate_archive(zip, pack::API_VERSION, oss_proto::ext::PROTO).unwrap();
        let file = "pack-signature 1\n\
            key 8df0e938e841f2a0b5b05a96acaef9ebba44dcd5d33e78f394f24a6a5b33ed0b\n\
            sig 7b9c09d415f729c35ce1ec04d6796b5fde297f3ed29daa4f623aa9f81d3ff9d8\
            dd08d34f9353172f0fa9ed74683cd3c0fe12bf419be318d3fde143e320cb8a0b\n";
        let (key, sig) = pack_signature::parse_file(file.as_bytes()).unwrap();
        let listing = AckPack {
            pack: PackEntry {
                id: "example.voice-menu".into(),
                version: [1, 0, 0],
                sha256: pack::sha256(zip),
            },
            required: false,
            pack_idx: 3,
            signature: Some(PackSignature { key, sig }),
        };
        (pack, listing, key)
    }

    /// "Zone scripts" for each mode, on the spec's signed pack and on the
    /// same pack unsigned, with its signature tampered with, and signed by a
    /// key this client does not trust. Only All runs them all; Signed only
    /// runs just the verified one; Off runs none. A pack held back keeps
    /// its row, as art only.
    #[test]
    fn zone_scripts_run_per_mode() {
        use crate::config::ZoneScripts;
        let (pack, signed, key) = signed_pack();
        let mut unsigned = signed.clone();
        unsigned.signature = None;
        let mut tampered = signed.clone();
        tampered.signature.as_mut().unwrap().sig[10] ^= 0x40;
        let cases = [
            ("signed", &signed, vec![key], [true, true, false]),
            ("unsigned", &unsigned, vec![key], [true, false, false]),
            ("tampered", &tampered, vec![key], [true, false, false]),
            ("unknown key", &signed, Vec::new(), [true, false, false]),
            // The default trusts only the Foundation's key.
            (
                "default keys",
                &signed,
                super::TrustedKeys::default().0,
                [true, false, false],
            ),
        ];
        for (name, listing, trusted, runs) in cases {
            for (mode, want) in [ZoneScripts::All, ZoneScripts::Signed, ZoneScripts::Off]
                .into_iter()
                .zip(runs)
            {
                let mut list = PackList {
                    zone_scripts: mode,
                    trusted: super::TrustedKeys(trusted.clone()),
                    ..PackList::default()
                };
                list.listed(std::slice::from_ref(listing));
                assert_eq!(
                    list.ready(listing, &pack, false),
                    want,
                    "{name} under {mode:?}"
                );
                let state = if want { State::On } else { State::ScriptsHeld };
                assert_eq!(list.rows[0].state, state, "{name} under {mode:?}");
                assert_eq!(
                    list.is_off(&listing.pack.id),
                    !want,
                    "{name} under {mode:?}"
                );
            }
        }
    }

    /// A pack under another pack's name, or another version, is not signed,
    /// whatever its signature says: the signature covers the bytes, not the
    /// zone's label.
    #[test]
    fn a_signed_pack_under_another_label_is_not_signed() {
        use crate::config::ZoneScripts;
        let (pack, signed, key) = signed_pack();
        let mut renamed = signed.clone();
        renamed.pack.id = "example.other".into();
        let mut bumped = signed.clone();
        bumped.pack.version = [1, 0, 1];
        for listing in [renamed, bumped] {
            let mut list = PackList {
                zone_scripts: ZoneScripts::Signed,
                trusted: super::TrustedKeys(vec![key]),
                ..PackList::default()
            };
            assert!(!list.ready(&listing, &pack, false), "{:?}", listing.pack);
        }
    }

    /// Off holds back the zone's scripts only: a `--pack` pack is the
    /// player's own and runs, and a zone pack with no script has nothing to
    /// hold back. A held pack's art is still drawn.
    #[test]
    fn off_spares_local_packs_and_packs_without_scripts() {
        use crate::config::ZoneScripts;
        let mut list = PackList {
            zone_scripts: ZoneScripts::Off,
            ..PackList::default()
        };
        assert!(list.local(&pack("example.mine"), 1));
        let mut art = lit("example.art");
        art.entry = None;
        let l = listing("example.art", false, 2);
        assert!(list.ready(&l, &art, false), "no script to hold");
        let scripted = lit("example.lit");
        let l = listing("example.lit", false, 0);
        assert!(!list.ready(&l, &scripted, false));
        assert_eq!(list.rows[2].state, State::ScriptsHeld);
        let packs = [scripted.clone()];
        assert_eq!(
            list.lighting_pack(&packs).map(|p| &p.manifest.pack_id),
            Some(&scripted.manifest.pack_id),
            "its lighting still applies"
        );
    }

    /// Changing "Zone scripts" stops the scripts it no longer allows and
    /// starts those it held back, leaving packs the player turned off, and
    /// cosmetic packs "Show cosmetics" holds back, as they are.
    #[test]
    fn changing_zone_scripts_stops_and_starts_scripts() {
        use crate::config::ZoneScripts;
        let (signed_p, signed_l, key) = signed_pack();
        let mut list = PackList {
            trusted: super::TrustedKeys(vec![key]),
            ..PackList::default()
        };
        assert!(list.ready(&signed_l, &signed_p, false));
        assert!(list.ready(
            &listing("example.plain", false, 1),
            &pack("example.plain"),
            false
        ));
        let mut glow = pack("example.glow");
        glow.manifest.cosmetic = true;
        assert!(list.ready(&listing("example.glow", false, 2), &glow, false));
        list.prefs.off.insert("example.off".into());
        assert!(!list.ready(
            &listing("example.off", false, 4),
            &pack("example.off"),
            false
        ));

        let off = |id: &str| Choice::TurnOff { pack_id: id.into() };
        let on = |id: &str, pack_idx| Choice::TurnOn {
            pack_id: id.into(),
            pack_idx,
        };
        assert_eq!(
            list.set_zone_scripts(ZoneScripts::Signed),
            [off("example.plain"), off("example.glow")]
        );
        assert_eq!(list.rows[0].state, State::On, "the signed pack runs on");
        assert_eq!(list.rows[3].state, State::Off, "the player's choice stands");
        assert_eq!(
            list.set_zone_scripts(ZoneScripts::Off),
            [off("example.voice-menu")]
        );

        // Show cosmetics off then on: the cosmetic pack's script stays held.
        assert!(list.set_cosmetics_hidden(true).is_empty());
        assert_eq!(list.rows[2].state, State::Held);
        assert!(list.set_cosmetics_hidden(false).is_empty());
        assert_eq!(list.rows[2].state, State::ScriptsHeld);

        assert_eq!(
            list.set_zone_scripts(ZoneScripts::All),
            [
                on("example.voice-menu", 3),
                on("example.plain", 1),
                on("example.glow", 2)
            ]
        );
        assert_eq!(list.rows[3].state, State::Off);
        // Turning a pack back on while its script is held keeps it held.
        list.set_zone_scripts(ZoneScripts::Off);
        list.selected = 3;
        assert_eq!(list.toggle_selected(), None);
        assert_eq!(list.rows[3].state, State::ScriptsHeld);
    }

    /// The HUD is told once per zone that its scripts are held back, and
    /// only when one is.
    #[test]
    fn the_held_scripts_notice_comes_once_per_zone() {
        use crate::config::ZoneScripts;
        let mut list = PackList::default();
        list.ready(&listing("example.a", false, 1), &pack("example.a"), false);
        assert_eq!(list.scripts_notice(), None, "nothing held");
        list.set_zone_scripts(ZoneScripts::Off);
        assert_eq!(
            list.scripts_notice(),
            Some("This zone's own scripts are off: settings")
        );
        list.ready(&listing("example.b", false, 2), &pack("example.b"), false);
        assert_eq!(list.scripts_notice(), None, "once");
        list.new_zone(None);
        assert!(list.scripts_notice().is_some(), "again in the next zone");
        assert_eq!(
            list.rows[0].reason().unwrap(),
            "script held back: not signed by a trusted publisher (Zone scripts, Settings)"
        );
    }

    /// #409 review: the same version listed again after it failed stays
    /// failed. The session won't fetch it again, so "fetching" would never end.
    #[test]
    fn a_failed_pack_listed_again_stays_failed() {
        let mut list = PackList::default();
        let l = listing("example.a", false, 1);
        list.listed(std::slice::from_ref(&l));
        list.failed(&l, "its hash didn't match");
        list.listed(std::slice::from_ref(&l));
        assert!(matches!(list.rows[0].state, State::Failed(_)));
        // A new version is a new download.
        let mut newer = l.clone();
        newer.pack.version = [1, 3, 0];
        list.listed(&[newer]);
        assert_eq!(list.rows[0].state, State::Fetching);
    }

    fn pack(id: &str) -> Pack {
        let mut files = BTreeMap::new();
        files.insert("scripts/main.lua".to_string(), vec![0; 1500]);
        files.insert("sounds/hi.wav".to_string(), vec![0; 548]);
        Pack {
            archive_sha256: Some([7; 32]),
            content_hash: [0; 32],
            manifest: Manifest {
                pack_id: id.into(),
                version: "1.2.0".into(),
                api_version: 1,
                name: format!("The {id} pack"),
                description: String::new(),
                authors: vec!["A. Author".into(), "B. Author".into()],
                license: None,
                homepage: None,
                entry: None,
                min_ext_protocol: 1,
                requires: Vec::new(),
                conflicts: Vec::new(),
                cosmetic: false,
                hud_style: false,
                files: None,
                ship_sheets: Vec::new(),
                lighting: None,
                layouts: Vec::new(),
                layout_problem: None,
                banners: Vec::new(),
                look: Default::default(),
                stock_sheets: Default::default(),
                hud: Default::default(),
            },
            entry: Some("scripts/main.lua".into()),
            files,
        }
    }

    fn style(id: &str) -> Pack {
        let mut p = pack(id);
        p.manifest.hud_style = true;
        p
    }

    /// #522: a HUD style is never required, runs only as the style the
    /// player picks in this zone, and the Packs menu can't switch it.
    #[test]
    fn a_style_runs_only_as_the_zones_pick_and_is_never_required() {
        let mut list = PackList::default();
        list.new_zone(Some("zone.example:5000"));
        let l = listing("example.big-hud", true, 2);
        list.listed(std::slice::from_ref(&l));
        assert!(!list.ready(&l, &style("example.big-hud"), false));
        let row = &list.rows[0];
        assert_eq!(row.state, State::Style);
        assert!(!row.required, "a required style is optional");
        assert!(!row.switchable());
        assert!(list.is_off("example.big-hud"));
        assert_eq!(
            row.reason().unwrap(),
            "a HUD style, not picked: pick it in the HUD menu (Esc, H)"
        );
        assert_eq!(
            list.styles(),
            [(
                "example.big-hud".to_string(),
                "The example.big-hud pack".to_string()
            )]
        );
        // Picked: it runs, and still isn't the Packs menu's to switch.
        assert_eq!(
            list.pick_style(Some("example.big-hud".into())),
            [Choice::TurnOn {
                pack_id: "example.big-hud".into(),
                pack_idx: 2
            }]
        );
        assert_eq!(list.rows[0].state, State::On);
        assert!(!list.rows[0].switchable());
        assert!(!list.is_off("example.big-hud"));
        list.selected = 0;
        assert_eq!(list.toggle_selected(), None);
        assert_eq!(list.picked_style(), Some("example.big-hud"));
        // Picked again, nothing changes.
        assert!(list.pick_style(Some("example.big-hud".into())).is_empty());
        // None picked: it stops.
        assert_eq!(
            list.pick_style(None),
            [Choice::TurnOff {
                pack_id: "example.big-hud".into()
            }]
        );
        assert_eq!(list.rows[0].state, State::Style);
        assert_eq!(list.picked_style(), None);
    }

    /// #522: the pick is the zone's. Another zone has none until the player
    /// picks one there, and a pack that is not a style is never picked.
    #[test]
    fn the_style_pick_is_kept_for_each_zone() {
        let mut list = PackList::default();
        list.new_zone(Some("a.example:5000"));
        let l = listing("example.big-hud", false, 2);
        list.listed(std::slice::from_ref(&l));
        list.ready(&l, &style("example.big-hud"), false);
        list.pick_style(Some("example.big-hud".into()));
        list.new_zone(Some("b.example:5000"));
        assert_eq!(list.picked_style(), None);
        // Arriving in a zone with no pick, the style doesn't start.
        assert!(!list.ready(&l, &style("example.big-hud"), true));
        list.new_zone(Some("a.example:5000"));
        // Back in the first zone, the pick holds and the style starts.
        assert_eq!(list.picked_style(), Some("example.big-hud"));
        assert!(list.ready(&l, &style("example.big-hud"), true));
        assert_eq!(list.rows[0].state, State::On);
        // A pack that is not a style is never started by a pick.
        let p = listing("example.plain", false, 3);
        list.listed(std::slice::from_ref(&p));
        list.ready(&p, &pack("example.plain"), false);
        let out = list.pick_style(Some("example.plain".into()));
        assert_eq!(
            out,
            [Choice::TurnOff {
                pack_id: "example.big-hud".into()
            }]
        );
        assert_eq!(list.rows[1].state, State::On, "the plain pack is as it was");
        // Offline, before any zone, the pick is kept as offline's.
        let mut offline = PackList::default();
        offline.local(&style("example.mine"), 9);
        offline.pick_style(Some("example.mine".into()));
        assert_eq!(offline.prefs.styles["offline"], "example.mine");
    }

    /// #522: from one style to another, the old one stops and the new one
    /// starts; "Zone scripts" still holds back a picked style's script.
    #[test]
    fn picking_another_style_stops_the_first_and_zone_scripts_still_hold() {
        let mut list = PackList::default();
        list.new_zone(Some("zone.example:5000"));
        for (id, idx) in [("example.one", 2), ("example.two", 3)] {
            let l = listing(id, false, idx);
            list.listed(std::slice::from_ref(&l));
            list.ready(&l, &style(id), false);
        }
        list.pick_style(Some("example.one".into()));
        assert_eq!(
            list.pick_style(Some("example.two".into())),
            [
                Choice::TurnOff {
                    pack_id: "example.one".into()
                },
                Choice::TurnOn {
                    pack_id: "example.two".into(),
                    pack_idx: 3
                }
            ]
        );
        assert_eq!(list.rows[0].state, State::Style);
        assert_eq!(list.rows[1].state, State::On);
        // Zone scripts off: picking the first holds its script back.
        list.set_zone_scripts(crate::config::ZoneScripts::Off);
        assert_eq!(list.rows[1].state, State::ScriptsHeld);
        let out = list.pick_style(Some("example.one".into()));
        assert!(out.is_empty(), "nothing runs: {out:?}");
        assert_eq!(list.rows[0].state, State::ScriptsHeld);
        assert_eq!(list.rows[1].state, State::Style);
    }

    /// #623 review: a `--pack` style that arrived offline follows each
    /// zone's pick as the zone changes, and the saved picks once they are
    /// read: it stops where it isn't picked and starts where it is.
    #[test]
    fn a_local_style_follows_the_pick_as_the_zone_changes() {
        let mut list = PackList::default();
        assert!(!list.local(&style("example.mine"), 9), "no pick yet");
        // The saved picks, read after it arrived: offline's is this style.
        let path = std::env::temp_dir().join(format!("oss-styles-{}.txt", std::process::id()));
        std::fs::write(&path, "style = offline example.mine\n").unwrap();
        let on = Choice::TurnOn {
            pack_id: "example.mine".into(),
            pack_idx: 9,
        };
        let off = Choice::TurnOff {
            pack_id: "example.mine".into(),
        };
        assert_eq!(
            list.use_prefs(Some(path.clone())),
            std::slice::from_ref(&on)
        );
        assert_eq!(list.rows[0].state, State::On);
        // A zone where it isn't picked stops it; one where it is starts it.
        assert_eq!(list.new_zone(Some("a.example:5000")), [off]);
        assert_eq!(list.rows[0].state, State::Style);
        list.pick_style(Some("example.mine".into()));
        list.new_zone(Some("b.example:5000"));
        assert_eq!(list.new_zone(Some("a.example:5000")), [on]);
        assert!(
            list.new_zone(Some("a.example:5000")).is_empty(),
            "no change"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// #627: the picked style gives its stock sheets while it runs, its
    /// script stopped or held back by "Zone scripts" included; no pick, and
    /// a cosmetic style "Show cosmetics" holds back, give none.
    #[test]
    fn the_picked_style_gives_its_stock_sheets_while_it_runs() {
        let mut list = PackList::default();
        let mut shy = with_sheets(style("example.shy"));
        shy.manifest.cosmetic = true;
        let packs = [
            with_sheets(style("example.big-hud")),
            with_sheets(style("example.other")),
            shy,
        ];
        let ls = [
            listing("example.big-hud", false, 1),
            listing("example.other", false, 2),
            listing("example.shy", false, 3),
        ];
        list.listed(&ls);
        for (l, p) in ls.iter().zip(&packs) {
            list.ready(l, p, false);
        }
        let id = |list: &PackList| {
            list.style_sheet_pack(&packs)
                .map(|p| p.manifest.pack_id.clone())
        };
        assert_eq!(id(&list), None, "no pick");
        list.pick_style(Some("example.big-hud".into()));
        assert_eq!(id(&list).as_deref(), Some("example.big-hud"));
        list.stopped("example.big-hud", "it used too much time".into());
        assert_eq!(id(&list).as_deref(), Some("example.big-hud"), "stopped");
        list.pick_style(Some("example.other".into()));
        assert_eq!(id(&list).as_deref(), Some("example.other"));
        list.pick_style(Some("example.shy".into()));
        assert_eq!(id(&list).as_deref(), Some("example.shy"));
        list.set_cosmetics_hidden(true);
        assert_eq!(id(&list), None, "held back by Show cosmetics");
        list.set_cosmetics_hidden(false);
        list.pick_style(Some("example.other".into()));
        list.set_zone_scripts(crate::config::ZoneScripts::Off);
        assert_eq!(list.rows[1].state, State::ScriptsHeld);
        assert_eq!(id(&list).as_deref(), Some("example.other"), "scripts held");
        list.pick_style(None);
        assert_eq!(id(&list), None, "none picked");
    }

    /// #623 re-check: a picked style's `[stock_sheets]` replace nothing
    /// among the zone packs' sheets, running, stopped or held back by "Zone
    /// scripts". It has its own step, for HUD sheets only (#627).
    #[test]
    fn a_styles_stock_sheets_are_not_a_zone_packs() {
        let mut list = PackList::default();
        let mut sheet_style = with_sheets(style("example.big-hud"));
        sheet_style.manifest.stock_sheets = oss_session::stock_sheets::StockSheetsDecl::Table(
            [
                ("ships".to_string(), Some("assets/s.png".to_string())),
                ("bombs".to_string(), Some("assets/b.png".to_string())),
            ]
            .into(),
        );
        let packs = [sheet_style, with_sheets(pack("example.zone"))];
        let l = listing("example.big-hud", false, 1);
        list.listed(std::slice::from_ref(&l));
        list.ready(&l, &packs[0], false);
        list.pick_style(Some("example.big-hud".into()));
        assert_eq!(list.rows[0].state, State::On);
        list.local(&packs[1], 5);
        let ids = |list: &PackList| -> Vec<String> {
            list.sheet_packs(&packs)
                .iter()
                .map(|p| p.manifest.pack_id.clone())
                .collect()
        };
        assert_eq!(ids(&list), ["example.zone"]);
        list.stopped("example.big-hud", "it used too much time".into());
        assert_eq!(ids(&list), ["example.zone"]);
        list.restarted("example.big-hud");
        list.set_zone_scripts(crate::config::ZoneScripts::Off);
        assert_eq!(list.rows[0].state, State::ScriptsHeld);
        assert_eq!(ids(&list), ["example.zone"]);
    }

    /// #621: a saved pick names a style only while its pack is one. A pack
    /// that is no longer a style runs as a plain pack, and the pick comes
    /// back when it is a style again; picking none clears the stale pick.
    #[test]
    fn a_saved_pick_that_is_no_longer_a_style_names_none() {
        let mut list = PackList::default();
        list.prefs
            .styles
            .insert("offline".into(), "example.mine".into());
        assert_eq!(list.picked_style(), None, "not here");
        list.local(&pack("example.mine"), 9);
        assert_eq!(list.rows[0].state, State::On, "a plain pack, on");
        assert_eq!(list.picked_style(), None, "not a style");
        list.local(&style("example.mine"), 9);
        assert_eq!(list.rows[0].state, State::On, "the pick, on");
        assert_eq!(list.picked_style(), Some("example.mine"));

        let mut stale = PackList::default();
        stale
            .prefs
            .styles
            .insert("offline".into(), "example.mine".into());
        stale.local(&pack("example.mine"), 9);
        assert!(stale.pick_style(None).is_empty(), "nothing to stop");
        assert!(stale.prefs.styles.is_empty(), "the stale pick is gone");
    }

    /// #623 re-check: entering an arena in a zone that sent no extension
    /// grant (or after a redirect) puts the styles in step with that zone's
    /// pick; entering again in the same zone changes nothing.
    #[test]
    fn entering_a_zone_without_extensions_follows_its_pick() {
        let mut list = PackList::default();
        list.local(&style("example.mine"), 9);
        list.pick_style(Some("example.mine".into()));
        assert_eq!(list.rows[0].state, State::On, "picked offline");
        assert_eq!(
            list.in_zone(Some("plain.example:5000")),
            [Choice::TurnOff {
                pack_id: "example.mine".into()
            }]
        );
        assert!(list.in_zone(Some("plain.example:5000")).is_empty());
        assert_eq!(list.rows[0].state, State::Style);
        assert_eq!(
            list.in_zone(None),
            [Choice::TurnOn {
                pack_id: "example.mine".into(),
                pack_idx: 9
            }]
        );
    }

    /// #623 review: a picked style with `[lighting]` never lights the zone.
    #[test]
    fn a_style_never_lights_the_zone() {
        let mut list = PackList::default();
        let mut lit_style = lit("example.big-hud");
        lit_style.manifest.hud_style = true;
        let packs = [lit_style, lit("example.zone")];
        list.local(&packs[0], 1);
        list.pick_style(Some("example.big-hud".into()));
        assert_eq!(list.rows[0].state, State::On);
        assert!(list.lighting_pack(&packs).is_none());
        list.local(&packs[1], 5);
        assert_eq!(
            list.lighting_pack(&packs)
                .map(|p| p.manifest.pack_id.as_str()),
            Some("example.zone")
        );
    }

    /// #522: `packs.txt` keeps a `style = <zone> <pack id>` line for each
    /// zone with a pick, and skips a broken one.
    #[test]
    fn the_style_picks_are_saved_in_packs_txt() {
        let mut prefs = Prefs::default();
        prefs
            .styles
            .insert("a.example:5000".into(), "example.one".into());
        prefs.styles.insert("offline".into(), "example.two".into());
        let text = prefs.to_text();
        assert!(
            text.contains("style = a.example:5000 example.one\n"),
            "{text}"
        );
        assert_eq!(Prefs::parse(&text), prefs);
        let broken =
            Prefs::parse("style = only-a-zone\nstyle =\nstyle = b.example:5000 example.three\n");
        assert_eq!(
            broken.styles,
            BTreeMap::from([("b.example:5000".to_string(), "example.three".to_string())])
        );
        assert!(!Prefs::default().to_text().contains("style"));
    }

    fn lit(id: &str) -> Pack {
        let mut p = pack(id);
        p.manifest.lighting = Some(oss_session::lighting::LightingDecl::default());
        p
    }

    #[test]
    fn the_first_enabled_lighting_pack_in_the_zones_order_lights_it() {
        let mut list = PackList::default();
        let packs = [
            pack("example.plain"),
            lit("example.late"),
            lit("example.early"),
        ];
        assert!(list.lighting_pack(&packs).is_none(), "no rows, no lighting");
        list.local(&packs[0], 1);
        list.local(&packs[1], 5);
        assert!(list.local(&packs[2], 3));
        let id = |list: &PackList| {
            list.lighting_pack(&packs)
                .map(|p| p.manifest.pack_id.clone())
        };
        assert_eq!(id(&list).as_deref(), Some("example.early"));
        // A stopped script leaves the pack loaded and enabled.
        list.stopped("example.early", "it used too much time".into());
        assert_eq!(id(&list).as_deref(), Some("example.early"));
        // Turned off by the player: the next one lights the zone.
        list.row_mut("example.early").unwrap().state = State::Off;
        assert_eq!(id(&list).as_deref(), Some("example.late"));
        list.row_mut("example.late").unwrap().state = State::Off;
        assert!(list.lighting_pack(&packs).is_none());
    }

    #[test]
    fn the_zones_packs_are_listed_required_first_and_filled_in_as_they_arrive() {
        let mut list = PackList::default();
        list.listed(&[
            listing("example.lights", false, 2),
            listing("example.voice", true, 1),
        ]);
        let ids: Vec<_> = list.rows.iter().map(|r| r.pack_id.as_str()).collect();
        assert_eq!(ids, ["example.voice", "example.lights"]);
        assert!(list.rows.iter().all(|r| r.state == State::Fetching));
        assert_eq!(list.rows[0].version, "1.2.0");

        assert!(list.ready(
            &listing("example.voice", true, 1),
            &pack("example.voice"),
            true
        ));
        let row = &list.rows[0];
        assert_eq!(row.name, "The example.voice pack");
        assert_eq!(row.authors, "A. Author, B. Author");
        assert_eq!(row.size, 2048);
        assert_eq!(row.source, Source::Cached);
        assert_eq!(row.source_text(), "cached");
        assert_eq!(row.state, State::On);

        list.failed(
            &listing("example.lights", false, 2),
            "The zone could not send this pack (it is busy).",
        );
        assert_eq!(
            list.rows[1].state_text(),
            "failed: The zone could not send this pack (it is busy)."
        );
        assert!(
            !list.rows[1].switchable(),
            "a failed pack has nothing to switch"
        );
    }

    #[test]
    fn an_optional_pack_turned_off_stays_off_after_a_reconnect() {
        let dir = std::env::temp_dir().join(format!("oss-pack-prefs-{}", std::process::id()));
        let path = dir.join("packs.txt");
        let _ = std::fs::remove_file(&path);

        let mut first = PackList::default();
        first.use_prefs(Some(path.clone()));
        first.listed(&[listing("example.lights", false, 2)]);
        assert!(first.ready(
            &listing("example.lights", false, 2),
            &pack("example.lights"),
            false
        ));
        assert_eq!(
            first.toggle_selected(),
            Some(Choice::TurnOff {
                pack_id: "example.lights".into()
            })
        );
        assert_eq!(first.rows[0].state, State::Off);

        // The next connection: a new list reads the same file.
        let mut second = PackList::default();
        second.use_prefs(Some(path.clone()));
        second.listed(&[listing("example.lights", false, 2)]);
        assert!(
            !second.ready(
                &listing("example.lights", false, 2),
                &pack("example.lights"),
                true
            ),
            "not started"
        );
        assert_eq!(second.rows[0].state, State::Off);

        // And back on, which is saved too.
        assert_eq!(
            second.toggle_selected(),
            Some(Choice::TurnOn {
                pack_id: "example.lights".into(),
                pack_idx: 2
            })
        );
        assert!(Prefs::load(&path).off.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_required_pack_cannot_be_turned_off_even_by_an_old_choice() {
        let mut list = PackList::default();
        list.prefs.off.insert("example.voice".into());
        list.listed(&[listing("example.voice", true, 1)]);
        assert!(list.ready(
            &listing("example.voice", true, 1),
            &pack("example.voice"),
            true
        ));
        assert_eq!(list.rows[0].state, State::On);
        assert_eq!(list.toggle_selected(), None);
        assert_eq!(list.rows[0].state, State::On);
        // Muting is the player's alone, required or not.
        assert_eq!(
            list.mute_selected(),
            Some(Choice::Mute {
                pack_id: "example.voice".into(),
                muted: true
            })
        );
        assert!(list.prefs.muted.contains("example.voice"));
    }

    /// K takes a pack's letter key away and gives it back, and the choice
    /// is saved; a required pack never gets one.
    #[test]
    fn the_player_decides_which_packs_may_take_a_letter_key() {
        let mut list = PackList::default();
        list.listed(&[
            listing("example.required", true, 1),
            listing("example.voice", false, 2),
        ]);
        assert!(!list.letter_key_allowed("example.required"));
        assert!(list.letter_key_allowed("example.voice"));
        assert!(
            list.letter_key_allowed("local.pack"),
            "a --pack is the player's own"
        );
        list.selected = list
            .rows
            .iter()
            .position(|r| r.pack_id == "example.voice")
            .unwrap();
        assert_eq!(
            list.letter_key_selected(),
            Some(Choice::LetterKey {
                pack_id: "example.voice".into(),
                pack_idx: 2
            })
        );
        assert!(!list.letter_key_allowed("example.voice"));
        let saved = Prefs::parse(&list.prefs.to_text());
        assert!(saved.letters_off.contains("example.voice"));
        list.letter_key_selected();
        assert!(list.letter_key_allowed("example.voice"));
        list.selected = 0;
        assert_eq!(list.rows[0].pack_id, "example.required");
        assert_eq!(list.letter_key_selected(), None);
    }

    #[test]
    fn a_stopped_pack_can_be_turned_off_and_back_on() {
        let mut list = PackList::default();
        assert!(list.local(&pack("example.dev"), 0xFFFF));
        assert_eq!(list.rows[0].source_text(), "local");
        list.stopped("example.dev", "it used too much time".into());
        assert_eq!(list.rows[0].state_text(), "stopped: it used too much time");
        assert!(matches!(
            list.toggle_selected(),
            Some(Choice::TurnOff { .. })
        ));
        assert!(matches!(
            list.toggle_selected(),
            Some(Choice::TurnOn {
                pack_idx: 0xFFFF,
                ..
            })
        ));
        // `stopped` only moves a running pack: one turned off stays off.
        list.toggle_selected();
        list.stopped("example.dev", "late".into());
        assert_eq!(list.rows[0].state, State::Off);
        assert!(list.is_off("example.dev"));
        // A reload that runs again puts a stopped row back on, and only that.
        list.restarted("example.dev");
        assert_eq!(list.rows[0].state, State::Off);
        list.toggle_selected();
        list.stopped("example.dev", "late".into());
        list.restarted("example.dev");
        assert_eq!(list.rows[0].state, State::On);
    }

    #[test]
    fn clearing_the_cache_asks_first() {
        let mut list = PackList::default();
        list.listed(&[listing("a.b", false, 1), listing("c.d", false, 2)]);
        assert_eq!(list.clear_cache(), None);
        assert!(list.clear_armed);
        assert_eq!(list.clear_cache(), Some(Choice::ClearCache));
        assert!(!list.clear_armed);
        // Anything else in between takes the question back.
        assert_eq!(list.clear_cache(), None);
        list.select(1);
        assert_eq!(list.clear_cache(), None);
        // Selection stays on the list.
        list.select(5);
        assert_eq!(list.selected, 1);
        list.select(-9);
        assert_eq!(list.selected, 0);
    }

    #[test]
    fn clearing_saved_data_asks_first_for_the_selected_pack() {
        let mut list = PackList::default();
        assert_eq!(list.clear_data(), None, "no pack, nothing to clear");
        list.listed(&[
            listing("example.a", false, 1),
            listing("example.b", false, 2),
        ]);
        list.select(1);
        assert_eq!(list.clear_data(), None);
        assert!(list.clear_data_armed);
        assert_eq!(
            list.clear_data(),
            Some(Choice::ClearData {
                pack_id: list.rows[1].pack_id.clone()
            })
        );
        assert_eq!(list.clear_data(), None);
        list.select(-1);
        assert!(!list.clear_data_armed, "moving disarms");
        assert_eq!(list.clear_data(), None);
        assert_eq!(list.clear_cache(), None);
        assert!(!list.clear_data_armed, "another key disarms");
    }

    #[test]
    fn choices_are_read_back_as_written() {
        let mut p = Prefs::default();
        p.off.insert("example.lights".into());
        p.off.insert("example.hud".into());
        p.muted.insert("example.voice".into());
        assert_eq!(Prefs::parse(&p.to_text()), p);
        // Hand-edited files: case, spaces, comments and strangers.
        let p = Prefs::parse("; mine\nOFF = a.b ,, c.d\nvolume = 3\nnonsense\n# x\n");
        assert_eq!(p.off.into_iter().collect::<Vec<_>>(), ["a.b", "c.d"]);
        assert!(p.muted.is_empty());
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size_text(0), "0 B");
        assert_eq!(size_text(1023), "1023 B");
        assert_eq!(size_text(2048), "2.0 KB");
        assert_eq!(size_text(40 * 1024), "40 KB");
        assert_eq!(size_text(3 * 1024 * 1024 / 2), "1.5 MB");
    }

    fn with_sheets(mut p: Pack) -> Pack {
        p.manifest.stock_sheets = oss_session::stock_sheets::StockSheetsDecl::Table(
            [("bombs".to_string(), Some("assets/b.png".to_string()))].into(),
        );
        p
    }

    /// Stock sheets come from the packs that run, in the zone's order; a
    /// pack turned off, or a cosmetic one "Show cosmetics" holds back,
    /// replaces nothing until it runs again.
    #[test]
    fn sheet_packs_are_the_running_ones_in_zone_order() {
        let mut list = PackList::default();
        let late = listing("example.late", false, 3);
        let fx = listing("example.fx", false, 1);
        let plain = listing("example.plain", false, 2);
        let early = listing("example.early", false, 0);
        list.listed(&[late.clone(), fx.clone(), plain.clone(), early.clone()]);
        let packs = [
            with_sheets(pack("example.late")),
            with_sheets(cosmetic("example.fx")),
            pack("example.plain"),
            with_sheets(pack("example.early")),
        ];
        assert!(list.ready(&late, &packs[0], false));
        assert!(list.ready(&fx, &packs[1], false));
        assert!(list.ready(&plain, &packs[2], false));
        assert!(list.ready(&early, &packs[3], false));
        let ids = |list: &PackList| -> Vec<String> {
            list.sheet_packs(&packs)
                .iter()
                .map(|p| p.manifest.pack_id.clone())
                .collect()
        };
        assert_eq!(ids(&list), ["example.early", "example.fx", "example.late"]);
        list.set_cosmetics_hidden(true);
        assert_eq!(ids(&list), ["example.early", "example.late"]);
        list.set_cosmetics_hidden(false);
        assert_eq!(ids(&list), ["example.early", "example.fx", "example.late"]);
        // "Zone scripts" holds back their scripts, not their art.
        assert!(
            !list
                .set_zone_scripts(crate::config::ZoneScripts::Off)
                .is_empty()
        );
        assert_eq!(ids(&list), ["example.early", "example.fx", "example.late"]);
    }

    fn cosmetic(id: &str) -> Pack {
        let mut p = pack(id);
        p.manifest.cosmetic = true;
        p
    }

    /// A required pack whose download fails, with "Show cosmetics" on or
    /// off, says why in the Packs menu. Its manifest never came, so the
    /// client can't know whether it is cosmetic, and the row keeps the
    /// zone's "required"; entry is the zone's decision either way, and the
    /// session asks for the arena regardless (oss-session,
    /// `a_failed_required_pack_does_not_hold_the_arena_request`).
    #[test]
    fn a_required_pack_that_fails_to_download_says_why() {
        for hidden in [false, true] {
            let mut list = PackList::default();
            list.set_cosmetics_hidden(hidden);
            let fx = listing("example.fx", true, 1);
            list.listed(std::slice::from_ref(&fx));
            list.failed(&fx, "The zone could not send this pack (it was not found).");
            let row = &list.rows[0];
            assert_eq!(
                row.state_text(),
                "failed: The zone could not send this pack (it was not found).",
                "cosmetics hidden: {hidden}"
            );
            assert!(!row.switchable(), "nothing to turn on");
        }
    }

    /// A cosmetic pack the zone requires that fails on load, with "Show
    /// cosmetics" on or off: optional, and stopped with the reason, never
    /// a required pack that failed.
    #[test]
    fn a_required_cosmetic_pack_that_fails_on_load_is_optional_and_says_why() {
        let why = "its script failed (syntax: main.lua:1: expected 'end')";
        let row = |list: &PackList| list.rows[0].clone();
        // Show cosmetics on: it starts, and stops at once.
        let mut list = PackList::default();
        let fx = listing("example.fx", true, 1);
        list.listed(std::slice::from_ref(&fx));
        assert!(list.ready(&fx, &cosmetic("example.fx"), false));
        list.stopped("example.fx", why.into());
        assert!(!row(&list).required, "a cosmetic pack is never required");
        assert_eq!(row(&list).state_text(), format!("stopped: {why}"));
        assert!(row(&list).switchable(), "the player can turn it off");
        // Show cosmetics off: held, never started; on again, it starts and
        // stops the same way.
        let mut list = PackList::default();
        list.set_cosmetics_hidden(true);
        list.listed(std::slice::from_ref(&fx));
        assert!(!list.ready(&fx, &cosmetic("example.fx"), false));
        assert!(!row(&list).required);
        assert_eq!(row(&list).state, State::Held);
        assert_eq!(
            list.set_cosmetics_hidden(false),
            [Choice::TurnOn {
                pack_id: "example.fx".into(),
                pack_idx: 1
            }]
        );
        list.stopped("example.fx", why.into());
        assert_eq!(row(&list).state_text(), format!("stopped: {why}"));
        assert!(!row(&list).required);
        // Not cosmetic: required as before, and not the player's to switch.
        let mut list = PackList::default();
        list.listed(std::slice::from_ref(&fx));
        assert!(list.ready(&fx, &pack("example.fx"), false));
        list.stopped("example.fx", why.into());
        assert!(row(&list).required);
        assert_eq!(row(&list).state_text(), format!("stopped: {why}"));
        assert!(!row(&list).switchable());
    }

    /// "Show cosmetics" off holds back every cosmetic pack, running or
    /// arriving later, and leaves the others alone; on starts again those
    /// it held back, but not one the player turned off on its own. A
    /// cosmetic pack is optional even if the zone requires it.
    #[test]
    fn show_cosmetics_holds_back_cosmetic_packs() {
        let mut list = PackList::default();
        let fx = listing("example.fx", true, 1);
        let hud = listing("example.hud", false, 2);
        list.listed(&[fx.clone(), hud.clone()]);
        assert!(list.ready(&fx, &cosmetic("example.fx"), false));
        assert!(list.ready(&hud, &pack("example.hud"), false));
        let fx_row = |list: &PackList| {
            list.rows
                .iter()
                .find(|r| r.pack_id == "example.fx")
                .unwrap()
                .clone()
        };
        assert!(!fx_row(&list).required, "a cosmetic pack is never required");
        assert!(fx_row(&list).switchable());

        // Off: the cosmetic pack stops, the other runs on.
        assert_eq!(
            list.set_cosmetics_hidden(true),
            [Choice::TurnOff {
                pack_id: "example.fx".into()
            }]
        );
        assert_eq!(fx_row(&list).state, State::Held);
        assert!(list.is_off("example.fx"));
        assert!(!list.is_off("example.hud"));
        assert!(fx_row(&list).state_text().contains("Show cosmetics"));
        assert!(
            !fx_row(&list).switchable(),
            "Show cosmetics turns it back on"
        );

        // One that arrives while it is off doesn't start.
        let late = listing("example.aura", false, 3);
        list.listed(std::slice::from_ref(&late));
        assert!(!list.ready(&late, &cosmetic("example.aura"), true));
        assert!(
            list.ready(&late, &pack("example.aura"), true),
            "not cosmetic: starts"
        );
        assert!(!list.ready(&late, &cosmetic("example.aura"), true));

        // The player turns the aura off on its own, while held back: it
        // stays off when Show cosmetics comes back on.
        list.selected = list
            .rows
            .iter()
            .position(|r| r.pack_id == "example.aura")
            .unwrap();
        assert_eq!(list.rows[list.selected].state, State::Held);
        assert_eq!(list.toggle_selected(), None, "held: not switchable");
        list.rows[list.selected].state = State::Off;
        list.prefs.off.insert("example.aura".into());

        // On: the one it held back starts again.
        assert_eq!(
            list.set_cosmetics_hidden(false),
            [Choice::TurnOn {
                pack_id: "example.fx".into(),
                pack_idx: 1
            }]
        );
        assert_eq!(fx_row(&list).state, State::On);
        assert!(list.is_off("example.aura"));

        // Turned on in the menu while Show cosmetics is off, a cosmetic pack
        // is held back rather than started.
        list.set_cosmetics_hidden(true);
        assert_eq!(list.toggle_selected(), None);
        assert_eq!(list.rows[list.selected].state, State::Held);
        assert!(!list.prefs.off.contains("example.aura"));
    }
}
