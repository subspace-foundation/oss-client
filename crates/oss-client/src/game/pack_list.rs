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
use oss_session::personal::{self, Candidate, Scope};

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
    /// The player's own, from the personal-packs folder (pack-format
    /// "Personal packs").
    Personal,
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
    /// A personal pack this zone doesn't run, and why (pack-format
    /// "Personal packs").
    NotHere(personal::Off),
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
    /// A personal pack's entry name in the folder (`waypoints.zip`); `None`
    /// for every other pack. Two personal packs can share a pack id, so
    /// their rows and choices go by this.
    pub entry: Option<String>,
}

impl Row {
    /// Whether this row's pack is loaded in the host: on, or stopped by its
    /// own script. The one test of "running" that every lookup of a
    /// personal pack by id uses.
    pub fn is_running(&self) -> bool {
        matches!(self.state, State::On | State::Stopped(_))
    }

    /// Whether the player may turn this pack off (or back on).
    pub fn switchable(&self) -> bool {
        // A personal pack the zone doesn't run may still be turned off (or
        // on again), for wherever it may run; a personal style waits for
        // the HUD menu.
        if self.entry.is_some() {
            return !self.hud_style
                && matches!(
                    self.state,
                    State::On | State::Off | State::Stopped(_) | State::NotHere(_)
                );
        }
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
            State::NotHere(off) => format!("off here: {}", off.word()),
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
            State::NotHere(_) => "off here",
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
            State::Style if self.entry.is_some() => Some(
                "your own HUD style, not running: pick it in the HUD menu (Esc, H); \
                 an arena may keep your own styles off"
                    .into(),
            ),
            State::Style => {
                Some("a HUD style, not picked: pick it in the HUD menu (Esc, H)".into())
            }
            State::NotHere(off) => Some(
                match off {
                    personal::Off::ZoneOff => "off here: this zone keeps personal packs off",
                    personal::Off::NotStyle => {
                        "off here: this zone allows personal HUD styles only"
                    }
                    personal::Off::ZonePack => {
                        "off here: a pack of the zone's (or a --pack) with this id runs"
                    }
                    personal::Off::Duplicate => {
                        "off here: an earlier pack in your folder has the same id"
                    }
                }
                .into(),
            ),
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
            Source::Personal => "yours",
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
    /// "HUD styles": the pick is saved for each zone): a zone pack's id, or
    /// `personal:<entry name>` for one of the player's own styles
    /// ([`PERSONAL_PICK`]), so a personal style never clashes with a pack
    /// sharing its id. A zone with none picked has no entry.
    pub styles: BTreeMap<String, String>,
    /// Personal packs turned off, by entry name in the folder, not by pack
    /// id: two personal packs can share an id. A pack newly put in the
    /// folder isn't here, so it starts on.
    pub personal_off: BTreeSet<String>,
}

impl Prefs {
    /// Reads `packs.txt`: `off = a, b` and `muted = c` lines, and a
    /// `style = <zone> <pick>` line for each zone with a HUD style picked
    /// (a pack id, or `personal:<entry name>`). A missing or unreadable file is no choices; a line it doesn't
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
            // One entry name a line: a name may hold a comma.
            if key == "personal_off" {
                let name = value.trim();
                if !name.is_empty() {
                    p.personal_off.insert(name.into());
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
            text.push_str(
                "; The HUD style picked in each zone: style = <zone> <pack id>, \
                 or personal:<entry name> for your own.\n",
            );
        }
        // A pick naming an entry with a line break couldn't be read back.
        for (zone, id) in self
            .styles
            .iter()
            .filter(|(zone, id)| !zone.contains(['\n', '\r']) && !id.contains(['\n', '\r']))
        {
            text.push_str(&format!("style = {zone} {id}\n"));
        }
        if !self.personal_off.is_empty() {
            text.push_str("; Your own packs turned off, one entry name a line.\n");
        }
        // A name with a line break couldn't be read back, so it isn't kept.
        for name in self
            .personal_off
            .iter()
            .filter(|n| !n.contains(['\n', '\r']))
        {
            text.push_str(&format!("personal_off = {name}\n"));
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

/// Where the Packs menu keeps the player's choices: `packs.txt` beside the
/// settings file, or, in a browser, a blob of that name in the page's
/// storage ([`PackList::use_prefs_store`]).
#[derive(Debug, Clone)]
enum PrefsAt {
    File(PathBuf),
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    Store(std::sync::Arc<dyn oss_session::store::BlobStore>, String),
}

impl PrefsAt {
    fn load(&self) -> Prefs {
        match self {
            PrefsAt::File(path) => Prefs::load(path),
            PrefsAt::Store(store, key) => store
                .read(key)
                .map(|b| Prefs::parse(&String::from_utf8_lossy(&b)))
                .unwrap_or_default(),
        }
    }

    fn save(&self, prefs: &Prefs) {
        let result = match self {
            PrefsAt::File(path) => prefs.save(path),
            PrefsAt::Store(store, key) => store.write(key, prefs.to_text().as_bytes()),
        };
        if let Err(e) = result {
            match self {
                PrefsAt::File(path) => log::warn!("couldn't save {}: {e}", path.display()),
                PrefsAt::Store(_, key) => log::warn!("couldn't keep {key}: {e}"),
            }
        }
    }
}

/// How a pick of one of the player's own HUD styles starts: the rest is its
/// entry name in the folder. No pack id holds a `:`.
pub const PERSONAL_PICK: &str = "personal:";

/// What a key in the menu asks the game to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Stop this pack's script; it stays off on later connections.
    TurnOff { pack_id: String },
    /// Start this pack's script again, on its `DATA` index.
    TurnOn { pack_id: String, pack_idx: u16 },
    /// Start the personal pack with this entry name in the folder. It has
    /// no `DATA` index: nothing it does reaches the zone. A personal pack
    /// stops as any pack does ([`Choice::TurnOff`]).
    PersonalOn { entry: String },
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
    prefs_at: Option<PrefsAt>,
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
    /// In a session with a zone, not offline: personal packs then run only
    /// under the zone's grant.
    in_session: bool,
    /// The `personal_packs` scope this session's zone granted, if any.
    granted: Option<Scope>,
    /// Changes to other packs that a choice in the list set off, for the
    /// game to carry out after the choice itself.
    knock_on: Vec<Choice>,
    /// The pack ids the zone this game is in listed (`CAPS_ACK` and packs it
    /// added since): only these, and `--pack` packs, keep a personal pack
    /// with the same id off. A redirect leaves the last zone's rows behind.
    zone_listed: BTreeSet<String>,
    /// A HUD style picked for this visit only, ahead of the saved pick and
    /// never saved: the pack a browser preview is trying
    /// ([`Self::pick_style_for_visit`]). The player's own pick clears it, as
    /// do a zone change and the pack ceasing to be a style
    /// ([`Self::end_style_visit`]). The preview picks again on every
    /// hand-over, a reload included, so the pack it is trying is the style
    /// again even after the player picked another in the HUD menu.
    visit_style: Option<String>,
    /// The arena's `HUD_POLICY` keeps the player's own HUD styles off. An
    /// arena that sent none allows them, as offline does.
    personal_styles_barred: bool,
}

impl PackList {
    /// Reads the saved choices from `path` and saves there from now on.
    /// Returns the HUD styles to stop or start under the saved picks: a
    /// `--pack` style that arrived before them waits for its pick.
    pub fn use_prefs(&mut self, path: Option<PathBuf>) -> Vec<Choice> {
        self.use_prefs_at(path.map(PrefsAt::File))
    }

    /// [`Self::use_prefs`] where there is no folder (a browser): the choices
    /// are the blob `key` in `store`, read now and written there from now on,
    /// so a pack turned off stays off on the next visit.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn use_prefs_store(
        &mut self,
        store: std::sync::Arc<dyn oss_session::store::BlobStore>,
        key: &str,
    ) -> Vec<Choice> {
        self.use_prefs_at(Some(PrefsAt::Store(store, key.to_owned())))
    }

    fn use_prefs_at(&mut self, at: Option<PrefsAt>) -> Vec<Choice> {
        self.prefs = at.as_ref().map(PrefsAt::load).unwrap_or_default();
        self.prefs_at = at;
        self.settle_all_styles()
    }

    fn save(&self) {
        if let Some(at) = &self.prefs_at {
            at.save(&self.prefs);
        }
    }

    /// The row a running pack id names: the zone's or a `--pack` pack's,
    /// else the personal pack running under it. A personal pack the zone
    /// doesn't run may share the id, and is never the one meant.
    fn row_mut(&mut self, pack_id: &str) -> Option<&mut Row> {
        let i = self.row_index(pack_id)?;
        self.rows.get_mut(i)
    }

    /// The row that answers for a pack id: the one actually running answers;
    /// otherwise the zone row. "Running" is [`Row::is_running`]: on, or
    /// stopped by its own script. This zone's row (or a `--pack`) is looked
    /// at first, then the player's own copy; a row the last zone left before
    /// a redirect never counts as running. With none running, the zone's row
    /// answers ([`Self::zone_row_index`]): this zone's, failed or not, else
    /// the last zone's. Stops, restarts and "is it off" all go by this row.
    fn row_index(&self, pack_id: &str) -> Option<usize> {
        self.current_zone_row_index(pack_id)
            .filter(|&i| self.rows[i].is_running())
            .or_else(|| {
                self.rows
                    .iter()
                    .position(|r| r.pack_id == pack_id && r.entry.is_some() && r.is_running())
            })
            .or_else(|| self.zone_row_index(pack_id))
    }

    /// The row of the zone this game is in (one it listed) or of a `--pack`,
    /// for this pack id.
    fn current_zone_row_index(&self, pack_id: &str) -> Option<usize> {
        self.rows.iter().position(|r| {
            r.pack_id == pack_id
                && r.entry.is_none()
                && (r.source == Source::Local || self.zone_listed.contains(pack_id))
        })
    }

    /// The zone's (or a `--pack`'s) row for this pack id, never a personal
    /// pack's: one this zone listed first, then one the last zone left
    /// before a redirect. Every lookup of a zone pack by id goes through
    /// here: a personal copy under the same id is read from the folder
    /// before the zone lists its packs, so it comes first in the list.
    fn zone_row_index(&self, pack_id: &str) -> Option<usize> {
        self.current_zone_row_index(pack_id).or_else(|| {
            self.rows
                .iter()
                .position(|r| r.pack_id == pack_id && r.entry.is_none())
        })
    }

    /// The zone's (or a `--pack`'s) row for this pack id ([`Self::zone_row_index`]).
    pub fn zone_row(&self, pack_id: &str) -> Option<&Row> {
        self.zone_row_index(pack_id).map(|i| &self.rows[i])
    }

    /// The zone's (or a `--pack` pack's) row for this pack id, never a
    /// personal pack's.
    fn zone_row_mut(&mut self, pack_id: &str) -> Option<&mut Row> {
        let i = self.zone_row_index(pack_id)?;
        self.rows.get_mut(i)
    }

    /// The zone's list (`CAPS_ACK`): a row per pack, required first, each
    /// fetching until it is ready or fails.
    pub fn listed(&mut self, packs: &[AckPack]) {
        let mut sorted: Vec<&AckPack> = packs.iter().collect();
        sorted.sort_by_key(|p| !p.required);
        for p in sorted {
            self.zone_listed.insert(p.pack.id.clone());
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
                entry: None,
            };
            match self.zone_row_mut(&p.pack.id) {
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
        matches!(row.source, Source::Local | Source::Personal)
            || !row.has_script
            || zone_scripts.allows(row.signed)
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
        let unpicked = hud_style && self.style_pick() != Some(id.as_str());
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
            entry: None,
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
        match self.zone_row_mut(id) {
            Some(old) => *old = row,
            None => self.rows.push(row),
        }
        !unpicked && !off && !held && !scripts_held
    }

    /// The HUD styles the HUD menu offers, picked or not: the zone's in
    /// list order, then the player's own in the byte order of their entry
    /// names. Each is its pick (a pack id, or `personal:<entry name>`) and
    /// its name, the player's own marked as theirs. A style still coming,
    /// or one that failed, isn't offered, nor a personal style the
    /// `personal_packs` rules or the player's "off" keep off here.
    pub fn styles(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .rows
            .iter()
            .filter(|r| r.entry.is_none())
            .filter(|r| r.hud_style && !matches!(r.state, State::Fetching | State::Failed(_)))
            .map(|r| (r.pack_id.clone(), r.name.clone()))
            .collect();
        let mut own: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| r.hud_style && Self::personal_style_may_run(r))
            .collect();
        own.sort_by(|a, b| a.entry.as_deref().cmp(&b.entry.as_deref()));
        out.extend(own.into_iter().filter_map(|r| {
            let entry = r.entry.as_deref()?;
            Some((
                format!("{PERSONAL_PICK}{entry}"),
                format!("{} (yours)", r.name),
            ))
        }));
        out
    }

    /// Whether `row` is a personal pack that may run here as far as the
    /// `personal_packs` rules and the player's "off" go: a style not running
    /// (waiting for its pick, or barred by the arena), or running.
    fn personal_style_may_run(row: &Row) -> bool {
        row.entry.is_some() && matches!(row.state, State::Style | State::On | State::Stopped(_))
    }

    /// The row of the HUD style `pick` names (a pack id, or
    /// `personal:<entry name>`), if the list knows it as a style that may be
    /// picked here.
    pub fn style_row(&self, pick: &str) -> Option<&Row> {
        match pick.strip_prefix(PERSONAL_PICK) {
            Some(entry) => self.rows.iter().find(|r| {
                r.entry.as_deref() == Some(entry) && r.hud_style && Self::personal_style_may_run(r)
            }),
            None => self.zone_row(pick).filter(|r| r.hud_style),
        }
    }

    /// The row of the HUD style picked here ([`Self::style_row`] of the pick
    /// in force).
    pub fn picked_row(&self) -> Option<&Row> {
        self.style_row(self.style_pick()?)
    }

    /// The pack id of the HUD style picked here, if any: a preview's pick
    /// for the visit, else the player's for this zone, and a pack the list
    /// knows as a style. A pick whose pack is here but no longer a style, or
    /// isn't here, names none. A personal style's id is unique among the
    /// packs that run: the rules keep one that shares a zone pack's id off.
    pub fn picked_style(&self) -> Option<&str> {
        self.picked_row().map(|r| r.pack_id.as_str())
    }

    /// Whether the arena's `HUD_POLICY` keeps the player's own HUD styles
    /// off here.
    pub fn personal_styles_barred(&self) -> bool {
        self.personal_styles_barred
    }

    /// The arena's `HUD_POLICY` allows the player's own HUD styles, or not
    /// (`allowed` is true where the arena sent none, and offline). Returns
    /// the packs to stop or start: a picked personal style stops in an
    /// arena that disallows them and starts again where they are allowed. A
    /// zone pack's style is never touched.
    pub fn set_personal_styles(&mut self, allowed: bool) -> Vec<Choice> {
        if self.personal_styles_barred == !allowed {
            return Vec::new();
        }
        self.personal_styles_barred = !allowed;
        self.settle_all_styles()
    }

    /// The HUD style pick in force: this visit's, else the one saved for
    /// this zone, whatever that pack is now: a pack id, or
    /// `personal:<entry name>`.
    pub fn style_pick(&self) -> Option<&str> {
        self.visit_style.as_deref().or_else(|| self.saved_style())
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
        let old = self.style_pick().map(String::from);
        // The player's pick replaces a pick for the visit.
        self.visit_style = None;
        if self.saved_style() != pick.as_deref() {
            let zone = self.zone_key().to_string();
            match &pick {
                Some(id) => self.prefs.styles.insert(zone, id.clone()),
                None => self.prefs.styles.remove(&zone),
            };
            self.save();
        }
        if old == pick {
            return Vec::new();
        }
        self.settle_all_styles()
    }

    /// Picks `pick` as the HUD style for this visit, ahead of the saved
    /// pick, without saving it: a browser preview trying a style. Returns
    /// the packs to stop (the style picked before) and start, as
    /// [`Self::pick_style`] does.
    pub fn pick_style_for_visit(&mut self, pick: String) -> Vec<Choice> {
        if self.style_pick() == Some(pick.as_str()) {
            self.visit_style = Some(pick);
            return Vec::new();
        }
        self.visit_style = Some(pick);
        self.settle_all_styles()
    }

    /// The pack picked for the visit is no longer a style: the pick in
    /// force goes back to the saved one. Returns the packs to stop and
    /// start; none if `pack_id` isn't the visit's pick.
    pub fn end_style_visit(&mut self, pack_id: &str) -> Vec<Choice> {
        if self.visit_style.as_deref() != Some(pack_id) {
            return Vec::new();
        }
        self.visit_style = None;
        self.settle_all_styles()
    }

    /// Puts every HUD style in step with this zone's pick, the zone's
    /// ([`Self::settle_styles`]) and the player's own, which start only
    /// under the grant in force ([`Self::settle_personal`]). Returns every
    /// pack to stop, then those to start, so two styles never run at once.
    fn settle_all_styles(&mut self) -> Vec<Choice> {
        let mut out = self.settle_styles();
        out.extend(self.settle_personal());
        let (mut stops, starts): (Vec<Choice>, Vec<Choice>) = out
            .into_iter()
            .partition(|c| matches!(c, Choice::TurnOff { .. }));
        stops.extend(starts);
        stops
    }

    /// Puts every zone HUD style that is here in step with this zone's
    /// pick (the player's own are [`Self::settle_personal`]'s): a
    /// style running that isn't the pick stops, and the pick starts unless
    /// a setting holds it back. Returns the packs to stop, then those to
    /// start.
    fn settle_styles(&mut self) -> Vec<Choice> {
        let pick = self.style_pick().map(String::from);
        let (hidden, zone_scripts) = (self.cosmetics_hidden, self.zone_scripts);
        let (mut stop, mut start) = (Vec::new(), Vec::new());
        for row in &mut self.rows {
            if !row.hud_style || matches!(row.state, State::Fetching | State::Failed(_)) {
                continue;
            }
            // One of the player's own is settled with the personal packs,
            // under the grant in force now ([`Self::settle_personal`]): never
            // here, where a row left waiting by the last zone's grant could
            // start.
            if row.entry.is_some() {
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
            // The player's own packs: neither setting is about them.
            if row.entry.is_some() {
                continue;
            }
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
    /// (`--pack` ones) to stop or start under that pick. Online, the
    /// player's own styles wait until the game follows the policy of the
    /// arena the player is in ([`Self::set_personal_styles`]).
    pub fn new_zone(&mut self, address: Option<&str>) -> Vec<Choice> {
        self.scripts_noticed = false;
        self.zone = address.unwrap_or("offline").to_string();
        self.personal_styles_barred = address.is_some();
        self.zone_listed.clear();
        // A pick for the visit doesn't follow the game to a zone.
        self.visit_style = None;
        self.settle_styles()
    }

    /// The zone this game is in, at `address` (`None` offline), as the
    /// game enters an arena: a zone with no extensions sends no grant, and
    /// a redirect moves the game, so the HUD styles follow the pick here
    /// too. The last zone's grant doesn't hold here: personal packs stop
    /// until this zone's `CAPS_ACK` grants them, and the last zone's packs
    /// no longer keep one off. Returns the packs to stop or start; none if
    /// the zone is the same.
    pub fn in_zone(&mut self, address: Option<&str>) -> Vec<Choice> {
        let zone = address.unwrap_or("offline");
        if self.zone_key() == zone {
            return Vec::new();
        }
        self.zone = zone.to_string();
        self.granted = None;
        self.personal_styles_barred = address.is_some();
        self.zone_listed.clear();
        self.visit_style = None;
        self.settle_all_styles()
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

    /// A personal pack read from the folder, as `name` (its entry name), or
    /// why it failed its checks. Its state is settled by
    /// [`Self::settle_personal`]; one that failed stays failed.
    pub fn personal(&mut self, name: &str, pack: Result<&Pack, String>) {
        let mut row = Row {
            pack_id: String::new(),
            version: String::new(),
            name: name.to_string(),
            authors: String::new(),
            size: 0,
            required: false,
            pack_idx: 0,
            source: Source::Personal,
            state: State::Off,
            muted: false,
            letter_off: false,
            cosmetic: false,
            hud_style: false,
            has_script: false,
            signed: false,
            entry: Some(name.to_string()),
        };
        match pack {
            Ok(pack) => {
                let m = &pack.manifest;
                row.pack_id = m.pack_id.clone();
                row.version = m.version.clone();
                row.name = m.name.clone();
                row.authors = m.authors.join(", ");
                row.size = pack.files.values().map(|f| f.len() as u64).sum();
                row.muted = self.prefs.muted.contains(&m.pack_id);
                row.letter_off = self.prefs.letters_off.contains(&m.pack_id);
                row.cosmetic = m.cosmetic;
                row.hud_style = m.hud_style;
                row.has_script = pack.entry.is_some();
                // Not running yet: the settle starts it if it may run.
                row.state = State::NotHere(personal::Off::ZoneOff);
            }
            Err(why) => row.state = State::Failed(why),
        }
        match self
            .rows
            .iter_mut()
            .find(|r| r.entry.as_deref() == Some(name))
        {
            Some(old) => *old = row,
            None => self.rows.push(row),
        }
    }

    /// The entry name of the personal pack running under `pack_id`, if one
    /// is (on, or stopped by itself).
    pub fn running_personal(&self, pack_id: &str) -> Option<String> {
        self.rows
            .iter()
            .find(|r| r.pack_id == pack_id && r.entry.is_some() && r.is_running())
            .and_then(|r| r.entry.clone())
    }

    /// Takes the personal pack with entry name `name` out of the list, as it
    /// left the folder or is read again. Returns its stop if it was running.
    pub fn forget_personal(&mut self, name: &str) -> Option<Choice> {
        let i = self
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some(name))?;
        let row = self.rows.remove(i);
        if self.selected > i || self.selected >= self.rows.len() {
            self.selected = self.selected.saturating_sub(1);
        }
        row.is_running().then_some(Choice::TurnOff {
            pack_id: row.pack_id,
        })
    }

    /// Whether personal packs may run here, for the menu's heading: offline
    /// they all may; in a zone, as far as its grant goes.
    pub fn personal_grant_text(&self) -> &'static str {
        match (self.in_session, self.granted) {
            (false, _) => "offline, all may run",
            (true, None) => "this zone allows none",
            (true, Some(Scope::HudStyle)) => "this zone allows HUD styles only",
            (true, Some(Scope::All)) => "this zone allows all",
        }
    }

    /// The changes to other packs that the last choice in the list set off
    /// (a personal pack turned off lets a later one with its id run), to
    /// carry out after it.
    pub fn take_knock_on(&mut self) -> Vec<Choice> {
        std::mem::take(&mut self.knock_on)
    }

    /// Offline (`in_session` false) or in a session, under the scope its
    /// zone granted (`None`: none, or no `CAPS_ACK` yet). Returns the
    /// personal packs to stop or start.
    pub fn set_session(&mut self, in_session: bool, granted: Option<Scope>) -> Vec<Choice> {
        self.in_session = in_session;
        self.granted = if in_session { granted } else { None };
        self.settle_personal()
    }

    /// Puts every personal pack in step with the player's choices and the
    /// spec's `personal_packs` rules ([`personal::decide`]), against the
    /// zone's packs listed now. A pack the player turned off is
    /// [`State::Off`]; one the rules leave off is [`State::NotHere`]; a HUD
    /// style that may run runs only as the player's pick, where the arena
    /// allows personal styles, and otherwise waits ([`State::Style`]).
    /// Returns the packs to stop, then those to start.
    pub fn settle_personal(&mut self) -> Vec<Choice> {
        let picked_entry: Option<String> = self
            .style_pick()
            .and_then(|p| p.strip_prefix(PERSONAL_PICK))
            .map(String::from);
        let barred = self.personal_styles_barred;
        let zone_ids: Vec<String> = self
            .rows
            .iter()
            // A `--pack` pack counts too: two packs can't run under one id.
            // A pack that failed isn't one, nor one only the last zone (before
            // a redirect) listed.
            .filter(|r| {
                r.entry.is_none()
                    && !matches!(r.state, State::Failed(_))
                    && (r.source == Source::Local || self.zone_listed.contains(&r.pack_id))
            })
            .map(|r| r.pack_id.clone())
            .collect();
        let candidates: Vec<(String, String, bool)> = self
            .rows
            .iter()
            .filter(|r| r.entry.is_some() && !matches!(r.state, State::Failed(_)))
            // A pack the player turned off isn't in the folder's list for the
            // rules: it can't keep a later pack with its id off as `duplicate`.
            .filter(|r| {
                !r.entry
                    .as_ref()
                    .is_some_and(|e| self.prefs.personal_off.contains(e))
            })
            .map(|r| {
                (
                    r.entry.clone().unwrap_or_default(),
                    r.pack_id.clone(),
                    r.hud_style,
                )
            })
            .collect();
        let zone_refs: Vec<&str> = zone_ids.iter().map(String::as_str).collect();
        let list: Vec<Candidate<'_>> = candidates
            .iter()
            .map(|(name, id, style)| Candidate {
                name,
                pack_id: id,
                hud_style: *style,
            })
            .collect();
        let decision = personal::decide(self.in_session, self.granted, &zone_refs, &list);
        let (mut stop, mut start) = (Vec::new(), Vec::new());
        for row in &mut self.rows {
            let Some(entry) = row.entry.clone() else {
                continue;
            };
            if matches!(row.state, State::Failed(_)) {
                continue;
            }
            let running = row.is_running();
            // The player's own "off" shows first: it holds wherever the
            // pack could run, and turning it on then shows the zone's word.
            let next = if self.prefs.personal_off.contains(&entry) {
                State::Off
            } else if let Some(&off) = decision.off.get(&entry) {
                State::NotHere(off)
            } else if row.hud_style {
                if barred || picked_entry.as_deref() != Some(entry.as_str()) {
                    State::Style
                } else if running {
                    row.state.clone()
                } else {
                    State::On
                }
            } else if running {
                // Running already (or stopped by itself): left as it is.
                row.state.clone()
            } else {
                State::On
            };
            let runs = matches!(next, State::On | State::Stopped(_));
            if running && !runs {
                stop.push(Choice::TurnOff {
                    pack_id: row.pack_id.clone(),
                });
            } else if !running && runs {
                start.push(Choice::PersonalOn { entry });
            }
            row.state = next;
        }
        stop.extend(start);
        stop
    }

    /// A pack the zone listed is inactive, with the reason to show.
    pub fn failed(&mut self, listing: &AckPack, reason: &str) {
        if self.zone_row_mut(&listing.pack.id).is_none() {
            self.listed(std::slice::from_ref(listing));
        }
        if let Some(row) = self.zone_row_mut(&listing.pack.id) {
            row.state = State::Failed(reason.to_string());
        }
    }

    /// The pack that lights the zone for the player (spec page `lighting`):
    /// first the player's personal packs `personal` that run here (offline,
    /// or under the zone's `all` grant) and have a `[lighting]` table, in the
    /// byte order of their entry names, as their stock sheets come ahead of
    /// the zone's; then, of the zone's packs loaded and enabled, the first in
    /// the zone's order with the table. A pack whose script stopped is still
    /// loaded and enabled. A HUD style never lights it: a style reaches the
    /// player's HUD only, so a zone granting `hud_style` alone keeps its own
    /// lighting. A personal pack the zone doesn't run, the player turned off,
    /// or that failed lights nothing.
    pub fn lighting_pack<'a>(
        &self,
        packs: &'a [Pack],
        personal: &'a [(String, Pack)],
    ) -> Option<&'a Pack> {
        let mut own: Vec<(&'a str, &'a Pack)> = self
            .rows
            .iter()
            .filter(|r| r.is_running() && !r.hud_style)
            .filter_map(|r| {
                let entry = r.entry.as_deref()?;
                let (name, pack) = personal.iter().find(|(name, _)| name == entry)?;
                pack.manifest
                    .lighting
                    .is_some()
                    .then_some((name.as_str(), pack))
            })
            .collect();
        own.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        if let Some((_, pack)) = own.first() {
            return Some(pack);
        }
        self.rows
            .iter()
            .filter(|r| matches!(r.state, State::On | State::Stopped(_) | State::ScriptsHeld))
            .filter(|r| !r.hud_style)
            // The zone's packs (and `--pack`s) here: a running personal row
            // mustn't match a zone pack left in `packs` under its id.
            .filter(|r| r.entry.is_none())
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
            // Only the zone's packs (and `--pack`s): personal packs are
            // their own source ([`Self::personal_sheet_packs`]), and a
            // running personal row mustn't match a zone pack left in
            // `packs` under its id.
            .filter(|r| r.entry.is_none())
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

    /// The player's personal packs whose `[stock_sheets]` replace stock
    /// sheets, with their entry names, in the byte order of those names
    /// (pack-format "Stock sheets": they come after the HUD style and ahead
    /// of the zone's packs). Only a pack that runs here counts: offline, or
    /// under the zone's `personal_packs` grant. One the zone doesn't run, the
    /// player turned off, or that failed, gives nothing, and neither does a
    /// personal HUD style, whose sheets are the HUD styles work's.
    pub fn personal_sheet_packs<'a>(
        &self,
        personal: &'a [(String, Pack)],
    ) -> Vec<(&'a str, &'a Pack)> {
        let mut found: Vec<(&'a str, &'a Pack)> = self
            .rows
            .iter()
            .filter(|r| r.is_running() && !r.hud_style)
            .filter_map(|r| {
                let entry = r.entry.as_deref()?;
                let (name, pack) = personal.iter().find(|(name, _)| name == entry)?;
                pack.manifest
                    .stock_sheets
                    .is_present()
                    .then_some((name.as_str(), pack))
            })
            .collect();
        found.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        found
    }

    /// The player's HUD style, if it runs and has `[stock_sheets]`: its HUD
    /// sheets come ahead of every other source (pack-format "Which
    /// replacement is drawn"), whether it is a zone pack or one of the
    /// player's own (`personal`, by entry name). As for a zone pack, a
    /// stopped script or one "Zone scripts" holds back keeps its graphics,
    /// and a cosmetic style held back by "Show cosmetics" has none. A
    /// personal style the arena keeps off has none.
    pub fn style_sheet_pack<'a>(
        &self,
        packs: &'a [Pack],
        personal: &'a [(String, Pack)],
    ) -> Option<&'a Pack> {
        let row = self.picked_row()?;
        if !matches!(
            row.state,
            State::On | State::Stopped(_) | State::ScriptsHeld
        ) {
            return None;
        }
        let pack = match &row.entry {
            Some(entry) => personal
                .iter()
                .find(|(name, _)| name == entry)
                .map(|(_, p)| p),
            None => packs.iter().find(|p| p.manifest.pack_id == row.pack_id),
        }?;
        pack.manifest.stock_sheets.is_present().then_some(pack)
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
        self.row_index(pack_id).is_some_and(|i| {
            matches!(
                self.rows[i].state,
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
    /// list order, then the player's own packs ("Your packs") in byte order
    /// of their entry names. Up and Down walk this order.
    pub fn display_order(&self) -> Vec<usize> {
        let (personal, others): (Vec<usize>, Vec<usize>) =
            (0..self.rows.len()).partition(|&i| self.rows[i].entry.is_some());
        let (mut order, optional): (Vec<usize>, Vec<usize>) =
            others.into_iter().partition(|&i| self.rows[i].required);
        order.extend(optional);
        let mut personal = personal;
        personal.sort_by(|&a, &b| {
            let name = |i: usize| self.rows[i].entry.as_deref().unwrap_or("").as_bytes();
            name(a).cmp(name(b))
        });
        order.extend(personal);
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
        // A personal pack's choice goes by its entry name, and whether it
        // then runs is the zone's grant's to say too.
        if let Some(entry) = row.entry.clone() {
            let pack_id = row.pack_id.clone();
            let turned_off = !self.prefs.personal_off.remove(&entry);
            if turned_off {
                self.prefs.personal_off.insert(entry.clone());
            }
            self.save();
            // This pack's own change is returned; what it sets off for the
            // others waits in `knock_on` ([`Self::take_knock_on`]). Turned on,
            // its own change is its start: a later pack with its id stopping
            // for it is a knock-on, though it stops under the same id.
            let mut all = self.settle_personal();
            let own = all.iter().position(|c| match c {
                Choice::PersonalOn { entry: e } => !turned_off && *e == entry,
                Choice::TurnOff { pack_id: id } => turned_off && *id == pack_id,
                _ => false,
            });
            let own = own.map(|i| all.remove(i));
            self.knock_on.extend(all);
            return own;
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
        let row = self.rows.get(self.selected)?;
        let (pack_id, muted) = (row.pack_id.clone(), !row.muted);
        if muted {
            self.prefs.muted.insert(pack_id.clone());
        } else {
            self.prefs.muted.remove(&pack_id);
        }
        // The choice is the id's: every row with it (a zone pack and a
        // personal copy) shows it.
        for r in self.rows.iter_mut().filter(|r| r.pack_id == pack_id) {
            r.muted = muted;
        }
        self.save();
        Some(Choice::Mute { pack_id, muted })
    }

    /// Whether the zone this game is in requires a pack with this id. A row
    /// the last zone left before a redirect doesn't count: that zone's
    /// requirement went with it.
    fn requires(&self, pack_id: &str) -> bool {
        self.current_zone_row_index(pack_id)
            .is_some_and(|i| self.rows[i].required)
    }

    /// Whether K does nothing on this row. A pack this zone requires keeps
    /// its letter, and so does a personal copy of one, since the choice is
    /// kept by pack id; a row the last zone required before a redirect
    /// doesn't, as [`Self::letter_key_allowed`] says. A personal pack that
    /// failed to load has no id to keep it for.
    pub fn letter_key_fixed(&self, row: &Row) -> bool {
        row.pack_id.is_empty() || self.requires(&row.pack_id)
    }

    /// K: lets the selected pack take a letter (V, say) as its menu key, or
    /// not, and saves the choice. A pack the zone requires never may.
    pub fn letter_key_selected(&mut self) -> Option<Choice> {
        self.clear_armed = false;
        self.clear_data_armed = false;
        let row = self.rows.get(self.selected)?;
        if self.letter_key_fixed(row) {
            return None;
        }
        let (pack_id, pack_idx, off) = (row.pack_id.clone(), row.pack_idx, !row.letter_off);
        if off {
            self.prefs.letters_off.insert(pack_id.clone());
        } else {
            self.prefs.letters_off.remove(&pack_id);
        }
        // The choice is the id's: every row with it (a zone pack and a
        // personal copy) shows it.
        for r in self.rows.iter_mut().filter(|r| r.pack_id == pack_id) {
            r.letter_off = off;
        }
        self.save();
        Some(Choice::LetterKey { pack_id, pack_idx })
    }

    /// Whether the pack may take a letter as its menu key: not one the zone
    /// requires, nor one the player said no for. A pack not in the list
    /// (`--pack`) is the player's own choice, so it may.
    pub fn letter_key_allowed(&self, pack_id: &str) -> bool {
        !self.prefs.letters_off.contains(pack_id) && !self.requires(pack_id)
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
            list.lighting_pack(&packs, &[]).map(|p| &p.manifest.pack_id),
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
                game_hud: None,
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

    /// #673: a pick for the visit doesn't follow the game to a zone. A zone
    /// change, by either path, drops it and stops the style, and nothing
    /// was saved.
    #[test]
    fn a_visit_pick_clears_on_a_zone_change() {
        let mut list = PackList::default();
        assert!(!list.local(&style("example.tried"), 9), "no pick yet");
        let on = || Choice::TurnOn {
            pack_id: "example.tried".into(),
            pack_idx: 9,
        };
        let off = || Choice::TurnOff {
            pack_id: "example.tried".into(),
        };
        assert_eq!(list.pick_style_for_visit("example.tried".into()), [on()]);
        assert_eq!(list.picked_style(), Some("example.tried"));
        assert_eq!(list.in_zone(Some("a.example:5000")), [off()]);
        assert_eq!(list.picked_style(), None);
        assert_eq!(list.rows[0].state, State::Style);

        assert!(list.new_zone(None).is_empty(), "back offline: no pick");
        assert_eq!(list.pick_style_for_visit("example.tried".into()), [on()]);
        assert_eq!(list.new_zone(Some("b.example:5000")), [off()]);
        assert_eq!(list.picked_style(), None);
        assert!(list.prefs.styles.is_empty(), "never saved");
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
            list.style_sheet_pack(&packs, &[])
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

    /// #636 re-check: a personal copy of the zone's HUD style, read from the
    /// folder before the zone lists its packs and off here, doesn't stand in
    /// for the zone's style, and K and M on it show on both rows.
    #[test]
    fn a_personal_copy_read_first_doesnt_hide_the_zones_style_or_its_choices() {
        use oss_session::personal::Off;
        let id = "example.big-hud";
        let mut list = PackList::default();
        // The folder is read before the zone lists its packs, so the copy's
        // row comes first; the zone grants no personal packs.
        list.personal("hud", Ok(&with_sheets(style(id))));
        list.set_session(true, None);
        list.new_zone(Some("zone.example:5000"));
        let zone_style = with_sheets(style(id));
        let l = listing(id, false, 1);
        list.listed(std::slice::from_ref(&l));
        list.ready(&l, &zone_style, false);
        list.pick_style(Some(id.into()));
        assert_eq!(
            personal_row(&list, "hud").state,
            State::NotHere(Off::ZoneOff)
        );
        let zone_row = list.zone_row(id).unwrap();
        assert!(zone_row.entry.is_none());
        assert_eq!(zone_row.state, State::On);
        assert_eq!(list.picked_style(), Some(id));
        assert_eq!(
            list.style_sheet_pack(std::slice::from_ref(&zone_style), &[])
                .map(|p| p.manifest.pack_id.as_str()),
            Some(id),
            "the zone's style gives its sheets"
        );

        // K and M on the copy's row are choices for the id: both rows show them.
        list.selected = list.rows.iter().position(|r| r.entry.is_some()).unwrap();
        list.letter_key_selected();
        list.mute_selected();
        assert!(list.rows.iter().all(|r| r.letter_off && r.muted));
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
        assert!(list.lighting_pack(&packs, &[]).is_none());
        list.local(&packs[1], 5);
        assert_eq!(
            list.lighting_pack(&packs, &[])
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
        assert!(
            list.lighting_pack(&packs, &[]).is_none(),
            "no rows, no lighting"
        );
        list.local(&packs[0], 1);
        list.local(&packs[1], 5);
        assert!(list.local(&packs[2], 3));
        let id = |list: &PackList| {
            list.lighting_pack(&packs, &[])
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
        assert!(list.lighting_pack(&packs, &[]).is_none());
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

    fn personal_row<'a>(list: &'a PackList, entry: &str) -> &'a super::Row {
        list.rows
            .iter()
            .find(|r| r.entry.as_deref() == Some(entry))
            .unwrap()
    }

    fn on(entry: &str) -> Choice {
        Choice::PersonalOn {
            entry: entry.into(),
        }
    }

    fn off(id: &str) -> Choice {
        Choice::TurnOff { pack_id: id.into() }
    }

    /// #580: offline every personal pack the player left on runs; in a
    /// session none runs until the zone grants them, and then the spec's
    /// rules say which.
    #[test]
    fn personal_packs_run_offline_and_in_a_zone_only_under_its_grant() {
        use oss_session::personal::{Off, Scope};
        let mut list = PackList::default();
        list.personal("waypoints.zip", Ok(&pack("example.waypoints")));
        list.personal("b-hud", Ok(&style("example.hud")));
        assert_eq!(list.set_session(false, None), vec![on("waypoints.zip")]);
        assert_eq!(personal_row(&list, "waypoints.zip").state, State::On);
        // A style waits for the HUD menu (#624), and the menu can't switch it.
        assert_eq!(personal_row(&list, "b-hud").state, State::Style);
        assert!(!personal_row(&list, "b-hud").switchable());

        // A zone with no grant: off, with the reason.
        assert_eq!(list.set_session(true, None), vec![off("example.waypoints")]);
        assert_eq!(
            personal_row(&list, "waypoints.zip").state,
            State::NotHere(Off::ZoneOff)
        );
        assert!(
            personal_row(&list, "waypoints.zip")
                .reason()
                .unwrap()
                .contains("keeps personal packs off")
        );

        // Styles only: the plain pack stays off, for its own reason.
        assert!(list.set_session(true, Some(Scope::HudStyle)).is_empty());
        assert_eq!(
            personal_row(&list, "waypoints.zip").state,
            State::NotHere(Off::NotStyle)
        );
        assert_eq!(personal_row(&list, "b-hud").state, State::Style);

        // All: it runs again.
        assert_eq!(
            list.set_session(true, Some(Scope::All)),
            vec![on("waypoints.zip")]
        );
        assert_eq!(personal_row(&list, "waypoints.zip").state, State::On);
    }

    /// #672: a personal HUD style runs only as the player's pick, offline and
    /// under either grant; under `hud_style` the player's other packs stay
    /// off. It is never an ordinary pack: unpicked, it waits.
    #[test]
    fn a_personal_style_runs_only_as_the_pick() {
        use oss_session::personal::{Off, Scope};
        let mut list = PackList::default();
        list.personal("b-hud", Ok(&style("example.hud")));
        list.personal("tools", Ok(&pack("example.tools")));
        assert_eq!(list.set_session(false, None), vec![on("tools")]);
        assert_eq!(personal_row(&list, "b-hud").state, State::Style);
        assert!(!personal_row(&list, "b-hud").switchable());

        // Picked: it starts, as the style.
        assert_eq!(
            list.pick_style(Some("personal:b-hud".into())),
            vec![on("b-hud")]
        );
        assert_eq!(personal_row(&list, "b-hud").state, State::On);
        assert_eq!(list.picked_style(), Some("example.hud"));
        assert_eq!(list.style_pick(), Some("personal:b-hud"));

        // A zone granting HUD styles only: the style still runs, the plain
        // pack doesn't.
        assert_eq!(
            list.set_session(true, Some(Scope::HudStyle)),
            vec![off("example.tools")]
        );
        assert_eq!(personal_row(&list, "b-hud").state, State::On);
        assert_eq!(
            personal_row(&list, "tools").state,
            State::NotHere(Off::NotStyle)
        );
        // Under `all` the plain pack runs too, and the style as the style.
        assert_eq!(list.set_session(true, Some(Scope::All)), vec![on("tools")]);
        assert_eq!(personal_row(&list, "b-hud").state, State::On);
        // With no grant it stops.
        assert_eq!(
            list.set_session(true, None),
            vec![off("example.hud"), off("example.tools")]
        );
        assert_eq!(
            personal_row(&list, "b-hud").state,
            State::NotHere(Off::ZoneOff)
        );
        assert_eq!(list.picked_style(), None, "no style that may run");

        // Unpicked, under a grant: it waits.
        list.set_session(true, Some(Scope::All));
        assert_eq!(list.pick_style(None), vec![off("example.hud")]);
        assert_eq!(personal_row(&list, "b-hud").state, State::Style);
    }

    /// #672 review: a personal style never starts under the last zone's
    /// grant. Zone A grants personal packs and its arena allows personal
    /// styles; the pick saved for zone B is the player's own. Moving to B (a
    /// redirect, or a new connection) starts nothing until B grants it and
    /// the player is in one of its arenas.
    #[test]
    fn a_personal_style_never_starts_under_the_last_zones_grant() {
        use oss_session::personal::Scope;
        let fresh = || {
            let mut list = PackList::default();
            list.personal("mine", Ok(&style("example.mine")));
            list.prefs
                .styles
                .insert("b.example:5000".into(), "personal:mine".into());
            list.new_zone(Some("a.example:5000"));
            list.set_session(true, Some(Scope::All));
            assert!(list.set_personal_styles(true).is_empty(), "not picked in A");
            assert_eq!(personal_row(&list, "mine").state, State::Style);
            list
        };
        let starts = |choices: &[Choice]| {
            choices
                .iter()
                .filter(|c| matches!(c, Choice::PersonalOn { .. }))
                .count()
        };

        // A redirect: the game enters an arena in zone B.
        let mut list = fresh();
        assert_eq!(starts(&list.in_zone(Some("b.example:5000"))), 0);
        assert_eq!(list.style_pick(), Some("personal:mine"));
        assert!(!personal_row(&list, "mine").is_running());
        // B's grant comes: still nothing until its arena's policy is known.
        assert_eq!(starts(&list.set_session(true, Some(Scope::All))), 0);
        assert_eq!(list.set_personal_styles(true), vec![on("mine")]);

        // A new connection to zone B.
        let mut list = fresh();
        assert_eq!(starts(&list.new_zone(Some("b.example:5000"))), 0);
        assert_eq!(starts(&list.set_session(true, None)), 0);
        assert_eq!(starts(&list.set_personal_styles(true)), 0, "no grant in B");
        assert!(!personal_row(&list, "mine").is_running());

        // Settling the zone's styles never starts one of the player's own,
        // even where the arena allows them: only the grant in force does.
        let mut list = fresh();
        list.zone = "b.example:5000".into();
        list.granted = None;
        assert!(!list.personal_styles_barred());
        assert_eq!(starts(&list.settle_styles()), 0);
    }

    /// #672: an arena whose `HUD_POLICY` disallows personal styles stops a
    /// picked one, and one that allows them (or sends none) starts it again.
    /// A zone pack's style is never touched.
    #[test]
    fn the_arenas_policy_stops_and_starts_a_personal_style_only() {
        let mut list = PackList::default();
        list.personal("mine", Ok(&style("example.mine")));
        list.set_session(false, None);
        list.pick_style(Some("personal:mine".into()));
        assert_eq!(personal_row(&list, "mine").state, State::On);
        assert_eq!(list.set_personal_styles(false), vec![off("example.mine")]);
        assert_eq!(personal_row(&list, "mine").state, State::Style);
        assert!(list.personal_styles_barred());
        assert!(list.set_personal_styles(false).is_empty(), "no change");
        // Barred, the pick stays, and a grant change doesn't start it.
        assert!(list.set_session(false, None).is_empty());
        assert_eq!(list.style_pick(), Some("personal:mine"));
        assert_eq!(list.set_personal_styles(true), vec![on("mine")]);
        assert_eq!(personal_row(&list, "mine").state, State::On);

        // The zone's style runs whatever the policy says.
        let zone = style("example.zone-hud");
        list.local(&zone, 4);
        list.pick_style(Some("example.zone-hud".into()));
        assert_eq!(list.zone_row("example.zone-hud").unwrap().state, State::On);
        assert!(list.set_personal_styles(false).is_empty());
        assert_eq!(list.zone_row("example.zone-hud").unwrap().state, State::On);
    }

    /// #672: the pick names one of the player's own styles by entry name, so
    /// it never clashes with a zone pack sharing its pack id; an old pick of
    /// a pack id still names the zone's. The HUD menu offers the zone's
    /// styles, then the player's own, marked as theirs.
    #[test]
    fn a_personal_pick_is_kept_by_entry_name_and_offered_as_yours() {
        use oss_session::personal::{Off, Scope};
        let mut list = PackList::default();
        list.local(&style("example.hud"), 2);
        list.personal("my hud", Ok(&style("example.mine")));
        list.personal("copy", Ok(&style("example.hud")));
        list.set_session(true, Some(Scope::All));
        assert_eq!(
            personal_row(&list, "copy").state,
            State::NotHere(Off::ZonePack)
        );
        assert_eq!(
            list.styles(),
            vec![
                (
                    "example.hud".to_string(),
                    "The example.hud pack".to_string()
                ),
                (
                    "personal:my hud".to_string(),
                    "The example.mine pack (yours)".to_string()
                ),
            ]
        );
        // An old pick of the pack id: the zone's style.
        assert_eq!(list.pick_style(Some("example.hud".into())).len(), 1);
        assert!(list.picked_row().unwrap().entry.is_none());
        // The personal pick, saved with its entry name (a space and all).
        list.pick_style(Some("personal:my hud".into()));
        assert_eq!(list.picked_row().unwrap().entry.as_deref(), Some("my hud"));
        assert_eq!(list.zone_row("example.hud").unwrap().state, State::Style);
        let text = list.prefs.to_text();
        assert!(text.contains("style = offline personal:my hud\n"), "{text}");
        assert_eq!(Prefs::parse(&text), list.prefs);
        // A pick naming a personal style that isn't in the folder names none.
        list.pick_style(Some("personal:gone".into()));
        assert_eq!(list.picked_style(), None);
    }

    /// #672 review: a saved style pick naming an entry with a line break
    /// couldn't be read back, so it isn't written; the others are.
    #[test]
    fn a_style_pick_with_a_line_break_isnt_saved() {
        let mut prefs = Prefs::default();
        prefs
            .styles
            .insert("a.example:5000".into(), "personal:two\nlines".into());
        prefs
            .styles
            .insert("b.example:5000".into(), "personal:odd\rname".into());
        prefs
            .styles
            .insert("c.example:5000".into(), "personal:my hud".into());
        let text = prefs.to_text();
        assert!(!text.contains("two") && !text.contains("odd"), "{text}");
        assert!(
            text.contains("style = c.example:5000 personal:my hud\n"),
            "{text}"
        );
        let back = Prefs::parse(&text);
        assert_eq!(back.styles.len(), 1);
        assert_eq!(back.styles["c.example:5000"], "personal:my hud");
    }

    /// #672: a running personal style's `[stock_sheets]` are the style's
    /// sheets, ahead of every other source; barred by the arena it has none.
    #[test]
    fn a_running_personal_styles_sheets_are_the_styles() {
        let mut list = PackList::default();
        let personal = [("mine".to_string(), with_sheets(style("example.mine")))];
        list.personal("mine", Ok(&personal[0].1));
        list.set_session(false, None);
        assert!(
            list.style_sheet_pack(&[], &personal).is_none(),
            "not picked"
        );
        list.pick_style(Some("personal:mine".into()));
        assert_eq!(
            list.style_sheet_pack(&[], &personal)
                .map(|p| p.manifest.pack_id.as_str()),
            Some("example.mine")
        );
        assert!(
            list.personal_sheet_packs(&personal).is_empty(),
            "not a plain personal pack's"
        );
        list.set_personal_styles(false);
        assert!(list.style_sheet_pack(&[], &personal).is_none(), "barred");
    }

    /// #636 review: a redirect moves the game to a zone that has sent no
    /// grant: the last zone's grant doesn't follow, and the last zone's packs
    /// keep nothing off there.
    #[test]
    fn a_redirect_leaves_the_last_zones_grant_and_packs_behind() {
        use oss_session::personal::{Off, Scope};
        let mut list = PackList::default();
        list.personal("waypoints.zip", Ok(&pack("example.waypoints")));
        list.personal("radar", Ok(&pack("example.radar")));
        assert!(list.new_zone(Some("a.example:5000")).is_empty());
        list.listed(&[listing("example.radar", false, 1)]);
        assert_eq!(
            list.set_session(true, Some(Scope::All)),
            vec![on("waypoints.zip")]
        );
        assert_eq!(
            personal_row(&list, "radar").state,
            State::NotHere(Off::ZonePack)
        );

        // In the same zone (another arena) nothing changes.
        assert!(list.in_zone(Some("a.example:5000")).is_empty());

        // Redirected, with no CAPS_ACK: the pack stops for want of a grant.
        assert_eq!(
            list.in_zone(Some("b.example:5000")),
            vec![off("example.waypoints")]
        );
        assert_eq!(
            personal_row(&list, "waypoints.zip").state,
            State::NotHere(Off::ZoneOff)
        );

        // This zone grants them: zone a's radar, still in the list, isn't
        // this zone's, so the personal radar runs too.
        list.new_zone(Some("b.example:5000"));
        assert_eq!(
            list.set_session(true, Some(Scope::All)),
            vec![on("waypoints.zip"), on("radar")]
        );

        // The running personal radar answers for its id, not zone a's row
        // left behind: its stop shows on it.
        list.stopped("example.radar", "overran".into());
        assert!(matches!(
            personal_row(&list, "radar").state,
            State::Stopped(_)
        ));
        let stale = list
            .rows
            .iter()
            .find(|r| r.entry.is_none() && r.pack_id == "example.radar")
            .unwrap();
        assert!(!matches!(stale.state, State::Stopped(_)));
    }

    /// #636 re-check: which row answers for a pack id, over every state of
    /// the zone's row and of a personal copy with that id. One rule decides
    /// (see `row_index`): the row that is actually running answers;
    /// otherwise the zone row. A row the last zone left never counts as
    /// running, even one still marked on.
    #[test]
    fn the_running_row_answers_for_an_id_otherwise_the_zone_row() {
        use oss_session::personal::Off;
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Zone {
            None,
            On,
            Off,
            Stopped,
            Failed,
            NotHere,
            Style,
            Stale,
        }
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Mine {
            None,
            On,
            Off,
            Stopped,
            Failed,
        }
        let id = "example.radar";
        // The list for one cell, with the zone row's and the copy's index.
        let build = |z: Zone, m: Mine| {
            let mut list = PackList::default();
            list.new_zone(Some("a.example:5000"));
            match m {
                Mine::None => {}
                Mine::Failed => list.personal("mine", Err("no manifest".into())),
                _ => list.personal("mine", Ok(&pack(id))),
            }
            if z != Zone::None {
                let l = listing(id, false, 1);
                list.listed(std::slice::from_ref(&l));
                list.ready(&l, &pack(id), false);
            }
            if z == Zone::Stale {
                list.in_zone(Some("b.example:5000"));
            }
            let zi = list
                .rows
                .iter()
                .position(|r| r.entry.is_none() && r.pack_id == id);
            let mi = list
                .rows
                .iter()
                .position(|r| r.entry.as_deref() == Some("mine"));
            if let Some(i) = zi {
                list.rows[i].state = match z {
                    Zone::On | Zone::Stale => State::On,
                    Zone::Off => State::Off,
                    Zone::Stopped => State::Stopped("own".into()),
                    Zone::Failed => State::Failed("broken".into()),
                    Zone::NotHere => State::NotHere(Off::ZoneOff),
                    Zone::Style => State::Style,
                    Zone::None => unreachable!(),
                };
            }
            if let Some(i) = mi {
                list.rows[i].state = match m {
                    Mine::On => State::On,
                    Mine::Off => State::Off,
                    Mine::Stopped => State::Stopped("own".into()),
                    Mine::Failed => State::Failed("no manifest".into()),
                    Mine::None => unreachable!(),
                };
            }
            (list, zi, mi)
        };
        let states = |list: &PackList| {
            list.rows
                .iter()
                .map(|r| r.state.clone())
                .collect::<Vec<_>>()
        };

        let mut wrong = Vec::new();
        for z in [
            Zone::None,
            Zone::On,
            Zone::Off,
            Zone::Stopped,
            Zone::Failed,
            Zone::NotHere,
            Zone::Style,
            Zone::Stale,
        ] {
            for m in [Mine::None, Mine::On, Mine::Off, Mine::Stopped, Mine::Failed] {
                let (list, zi, mi) = build(z, m);
                // The rule, from the cell alone.
                let zone_runs = matches!(z, Zone::On | Zone::Stopped);
                let mine_runs = matches!(m, Mine::On | Mine::Stopped);
                let want = if zone_runs {
                    zi
                } else if mine_runs {
                    mi
                } else {
                    zi
                };
                let cell = format!("zone {z:?} x mine {m:?}");
                if list.row_index(id) != want {
                    wrong.push(format!(
                        "{cell}: row_index {:?}, want {want:?}",
                        list.row_index(id)
                    ));
                }
                if list.zone_row_index(id) != zi {
                    wrong.push(format!("{cell}: zone_row {:?}", list.zone_row_index(id)));
                }
                let want_off = want.is_some_and(|i| {
                    matches!(
                        list.rows[i].state,
                        State::Off | State::Held | State::ScriptsHeld | State::Style
                    )
                });
                if list.is_off(id) != want_off {
                    wrong.push(format!("{cell}: is_off {}", list.is_off(id)));
                }

                // A stop marks the answering row if it was on, and nothing else.
                let (mut stop, _, _) = build(z, m);
                let mut expect = states(&stop);
                if let Some(i) = want
                    && expect[i] == State::On
                {
                    expect[i] = State::Stopped("why".into());
                }
                stop.stopped(id, "why".into());
                if states(&stop) != expect {
                    wrong.push(format!("{cell}: stopped gave {:?}", states(&stop)));
                }

                // A restart brings the answering row back if it was stopped.
                let (mut again, _, _) = build(z, m);
                let mut expect = states(&again);
                if let Some(i) = want
                    && matches!(expect[i], State::Stopped(_))
                {
                    expect[i] = State::On;
                }
                again.restarted(id);
                if states(&again) != expect {
                    wrong.push(format!("{cell}: restarted gave {:?}", states(&again)));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// #636 re-check: of two personal packs with one id, the one turned off
    /// doesn't answer for the id: a stop reaches the copy that runs, and the
    /// id isn't off while that copy runs.
    #[test]
    fn a_personal_copy_turned_off_leaves_the_running_copy_answering_for_the_id() {
        use oss_session::personal::Scope;
        let mut list = PackList::default();
        list.personal("a", Ok(&pack("example.radar")));
        list.personal("b.zip", Ok(&pack("example.radar")));
        list.set_session(true, Some(Scope::All));
        list.selected = list
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some("a"))
            .unwrap();
        list.toggle_selected();
        list.take_knock_on();
        assert_eq!(personal_row(&list, "a").state, State::Off);
        assert_eq!(personal_row(&list, "b.zip").state, State::On);
        assert!(!list.is_off("example.radar"), "b.zip runs");

        list.stopped("example.radar", "it used too much time".into());
        assert_eq!(
            personal_row(&list, "b.zip").state,
            State::Stopped("it used too much time".into())
        );
        assert_eq!(personal_row(&list, "a").state, State::Off);
        assert!(!list.is_off("example.radar"), "b.zip is still loaded");
        list.restarted("example.radar");
        assert_eq!(personal_row(&list, "b.zip").state, State::On);
    }

    /// #638: a running personal pack with `[lighting]` lights the zone for
    /// the player ahead of the zone's packs, the first by entry name; only
    /// while it runs: offline, or under the zone's `all` grant. A zone with
    /// no grant, or granting HUD styles only, keeps its own lighting, and so
    /// does the player's "off".
    #[test]
    fn a_running_personal_pack_lights_the_zone_ahead_of_the_zones_packs() {
        use oss_session::personal::Scope;
        let mut list = PackList::default();
        let packs = [lit("example.zone")];
        list.local(&packs[0], 1);
        let personal = [
            ("b-lights".to_string(), lit("example.b")),
            ("a-lights".to_string(), lit("example.a")),
            ("plain".to_string(), pack("example.plain")),
        ];
        for (name, p) in &personal {
            list.personal(name, Ok(p));
        }
        let turn_off = |list: &mut PackList, entry: &str| {
            let row = list
                .rows
                .iter_mut()
                .find(|r| r.entry.as_deref() == Some(entry));
            row.unwrap().state = State::Off;
        };
        let id = |list: &PackList| {
            list.lighting_pack(&packs, &personal)
                .map(|p| p.manifest.pack_id.clone())
        };
        list.set_session(false, None);
        assert_eq!(id(&list).as_deref(), Some("example.a"), "offline");
        list.set_session(true, None);
        assert_eq!(id(&list).as_deref(), Some("example.zone"), "no grant");
        list.set_session(true, Some(Scope::HudStyle));
        assert_eq!(id(&list).as_deref(), Some("example.zone"), "styles only");
        list.set_session(true, Some(Scope::All));
        assert_eq!(id(&list).as_deref(), Some("example.a"), "all");
        turn_off(&mut list, "a-lights");
        assert_eq!(id(&list).as_deref(), Some("example.b"), "the next by name");
        turn_off(&mut list, "b-lights");
        assert_eq!(id(&list).as_deref(), Some("example.zone"), "all off");
    }

    /// #636 re-check: a running personal pack lights nothing and gives no
    /// sheets from a zone pack of its id still in the zone's packs.
    #[test]
    fn a_running_personal_pack_takes_no_art_from_a_zone_pack_of_its_id() {
        let mut list = PackList::default();
        list.personal("mine", Ok(&lit("example.lights")));
        list.set_session(false, None);
        assert_eq!(personal_row(&list, "mine").state, State::On);
        let packs = [with_sheets(lit("example.lights"))];
        assert!(list.lighting_pack(&packs, &[]).is_none());
        assert!(list.sheet_packs(&packs).is_empty());
    }

    /// #636 re-check: K does nothing on a personal pack that failed to load
    /// (it has no id), nor on a personal copy of a pack the zone requires.
    #[test]
    fn k_leaves_a_failed_personal_pack_and_a_copy_of_a_required_pack_alone() {
        let mut list = PackList::default();
        list.personal("broken", Err("no manifest".into()));
        list.personal("copy", Ok(&pack("example.fx")));
        let l = listing("example.fx", true, 1);
        list.listed(std::slice::from_ref(&l));
        list.ready(&l, &pack("example.fx"), false);
        for entry in ["broken", "copy"] {
            list.selected = list
                .rows
                .iter()
                .position(|r| r.entry.as_deref() == Some(entry))
                .unwrap();
            assert!(list.letter_key_fixed(&list.rows[list.selected]), "{entry}");
            assert_eq!(list.letter_key_selected(), None, "{entry}");
        }
        assert!(list.prefs.letters_off.is_empty());
        assert!(list.rows.iter().all(|r| !r.letter_off));
        assert!(!list.letter_key_allowed("example.fx"));

        // Redirected to a zone that doesn't list it, the last zone's
        // requirement goes with that zone: K works on the copy again.
        list.in_zone(Some("b.example:5000"));
        assert!(
            list.zone_row("example.fx").is_some_and(|r| r.required),
            "left behind"
        );
        assert!(list.letter_key_allowed("example.fx"));
        list.selected = list
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some("copy"))
            .unwrap();
        assert!(!list.letter_key_fixed(&list.rows[list.selected]));
        assert!(list.letter_key_selected().is_some());
        assert!(!list.letter_key_allowed("example.fx"));

        // #620: and on the row that zone left behind, as letter_key_allowed
        // says: its required mark went with that zone too.
        list.selected = list
            .rows
            .iter()
            .position(|r| r.pack_id == "example.fx" && r.entry.is_none())
            .unwrap();
        assert!(list.rows[list.selected].required, "left behind");
        assert!(!list.letter_key_fixed(&list.rows[list.selected]));
        assert!(list.letter_key_selected().is_some());
        assert!(list.letter_key_allowed("example.fx"));
    }

    /// #580: a pack the zone lists under the same id runs instead, and the
    /// first of two personal packs with one id wins, by entry name.
    #[test]
    fn a_zone_pack_or_an_earlier_entry_with_the_same_id_keeps_a_personal_pack_off() {
        use oss_session::personal::{Off, Scope};
        let mut list = PackList::default();
        list.personal("b.zip", Ok(&pack("example.radar")));
        list.personal("a", Ok(&pack("example.radar")));
        list.personal("c", Ok(&pack("example.lights")));
        let started = list.set_session(true, Some(Scope::All));
        assert_eq!(started, vec![on("a"), on("c")]);
        assert_eq!(
            personal_row(&list, "b.zip").state,
            State::NotHere(Off::Duplicate)
        );

        // Turning a off lets b.zip run: a pack turned off keeps nothing else off.
        list.selected = list
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some("a"))
            .unwrap();
        assert_eq!(list.toggle_selected(), Some(off("example.radar")));
        assert_eq!(list.take_knock_on(), vec![on("b.zip")]);
        assert!(list.take_knock_on().is_empty(), "taken once");
        assert_eq!(personal_row(&list, "a").state, State::Off);
        assert_eq!(personal_row(&list, "b.zip").state, State::On);

        // On again, a's own change is its start; b.zip stopping under the
        // same id is the knock-on, not a's change.
        assert_eq!(list.toggle_selected(), Some(on("a")));
        assert_eq!(list.take_knock_on(), vec![off("example.radar")]);
        assert_eq!(personal_row(&list, "a").state, State::On);
        assert_eq!(
            personal_row(&list, "b.zip").state,
            State::NotHere(Off::Duplicate)
        );

        // A failed zone pack under the id isn't one: it keeps nothing off.
        list.failed(&listing("example.radar", false, 3), "broken");
        assert!(list.settle_personal().is_empty());
        assert_eq!(personal_row(&list, "a").state, State::On);

        // The zone adds a pack under c's id: c stops for it.
        list.listed(&[listing("example.lights", false, 2)]);
        assert_eq!(list.settle_personal(), vec![off("example.lights")]);
        assert_eq!(
            personal_row(&list, "c").state,
            State::NotHere(Off::ZonePack)
        );
        // The zone's row, not c's, answers for the id from now on.
        assert!(list.ready(
            &listing("example.lights", false, 2),
            &pack("example.lights"),
            false
        ));
        let zone_row = list
            .rows
            .iter()
            .find(|r| r.entry.is_none() && r.pack_id == "example.lights")
            .unwrap();
        assert_eq!(zone_row.state, State::On);
        assert_eq!(
            personal_row(&list, "c").state,
            State::NotHere(Off::ZonePack)
        );
        list.stopped("example.lights", "overran".into());
        assert_eq!(
            personal_row(&list, "c").state,
            State::NotHere(Off::ZonePack)
        );

        // "Your packs" comes last in the menu, in entry-name byte order.
        let order: Vec<Option<&str>> = list
            .display_order()
            .into_iter()
            .map(|i| list.rows[i].entry.as_deref())
            .collect();
        assert_eq!(order, vec![None, None, Some("a"), Some("b.zip"), Some("c")]);
    }

    /// #628: in a browser the choices are a blob in the page's storage,
    /// read at the next visit as `packs.txt` is at the next start.
    #[test]
    fn choices_kept_in_a_store_hold_at_the_next_visit() {
        use oss_session::store::{BlobStore, MemoryStore};
        let store: std::sync::Arc<dyn BlobStore> = std::sync::Arc::new(MemoryStore::new());

        let mut first = PackList::default();
        first.use_prefs_store(store.clone(), "packs.txt");
        first.personal("mine.zip", Ok(&pack("example.waypoints")));
        assert_eq!(first.set_session(false, None), vec![on("mine.zip")]);
        first.select_first();
        assert_eq!(first.toggle_selected(), Some(off("example.waypoints")));
        let kept = Prefs::parse(&String::from_utf8(store.read("packs.txt").unwrap()).unwrap());
        assert!(kept.personal_off.contains("mine.zip"));
        assert_eq!(store.list().len(), 1, "one blob, under the name given");

        let mut second = PackList::default();
        second.use_prefs_store(store.clone(), "packs.txt");
        second.personal("mine.zip", Ok(&pack("example.waypoints")));
        assert!(second.set_session(false, None).is_empty());
        assert_eq!(personal_row(&second, "mine.zip").state, State::Off);

        // A store with nothing kept, or something unreadable, is no choices.
        let empty: std::sync::Arc<dyn BlobStore> = std::sync::Arc::new(MemoryStore::new());
        let mut third = PackList::default();
        third.use_prefs_store(empty.clone(), "packs.txt");
        assert!(third.prefs.personal_off.is_empty());
        empty.write("packs.txt", &[0xff, 0xfe, b'\n']).unwrap();
        third.use_prefs_store(empty, "packs.txt");
        assert!(third.prefs.personal_off.is_empty());
    }

    /// #580: turning a personal pack off is saved by entry name, holds
    /// where the zone would allow it, and a pack new to the folder starts on.
    #[test]
    fn a_personal_pack_turned_off_stays_off_by_entry_name() {
        let dir = std::env::temp_dir().join(format!("oss-personal-prefs-{}", std::process::id()));
        let path = dir.join("packs.txt");
        let _ = std::fs::remove_file(&path);

        let mut first = PackList::default();
        first.use_prefs(Some(path.clone()));
        first.personal("my, pack", Ok(&pack("example.waypoints")));
        assert_eq!(first.set_session(false, None), vec![on("my, pack")]);
        first.select_first();
        assert_eq!(first.toggle_selected(), Some(off("example.waypoints")));
        assert_eq!(personal_row(&first, "my, pack").state, State::Off);
        assert!(Prefs::load(&path).personal_off.contains("my, pack"));
        // Not by pack id: a zone pack under that id isn't turned off.
        assert!(Prefs::load(&path).off.is_empty());

        // The next start: still off, while a new entry starts on.
        let mut second = PackList::default();
        second.use_prefs(Some(path.clone()));
        second.personal("my, pack", Ok(&pack("example.waypoints")));
        second.personal("new", Ok(&pack("example.new")));
        assert_eq!(second.set_session(false, None), vec![on("new")]);
        assert_eq!(personal_row(&second, "my, pack").state, State::Off);
        // Off in a zone that grants nothing still shows the player's choice,
        // and turning it on there shows the zone's word instead.
        second.set_session(true, None);
        assert_eq!(personal_row(&second, "my, pack").state, State::Off);
        second.select_first();
        assert_eq!(second.toggle_selected(), None);
        assert!(matches!(
            personal_row(&second, "my, pack").state,
            State::NotHere(_)
        ));
        assert!(Prefs::load(&path).personal_off.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn personal_choices_are_saved_one_entry_name_a_line() {
        let mut prefs = Prefs::default();
        prefs.personal_off.insert("a, b.zip".into());
        prefs.personal_off.insert("hud".into());
        prefs.personal_off.insert("two\nlines".into());
        let text = prefs.to_text();
        assert!(text.contains("personal_off = a, b.zip\n"), "{text}");
        assert!(!text.contains("two"), "{text}");
        prefs.personal_off.remove("two\nlines");
        assert_eq!(Prefs::parse(&text), prefs);
        assert!(!Prefs::default().to_text().contains("personal"));
    }

    /// #580: a personal pack that failed its checks is listed, failed, and
    /// never started; settings switches leave personal packs alone.
    #[test]
    fn a_failed_personal_pack_is_listed_and_switches_leave_personal_packs_alone() {
        let mut list = PackList::default();
        list.personal("broken.zip", Err("pack.toml is missing".into()));
        list.personal(
            "aura",
            Ok(&{
                let mut p = pack("example.aura");
                p.manifest.cosmetic = true;
                p
            }),
        );
        assert_eq!(list.set_session(false, None), vec![on("aura")]);
        let broken = personal_row(&list, "broken.zip");
        assert_eq!(broken.state, State::Failed("pack.toml is missing".into()));
        assert_eq!(broken.source_text(), "yours");
        assert!(list.set_cosmetics_hidden(true).is_empty());
        assert!(list.set_zone_scripts(super::ZoneScripts::Off).is_empty());
        assert_eq!(personal_row(&list, "aura").state, State::On);
    }
}
