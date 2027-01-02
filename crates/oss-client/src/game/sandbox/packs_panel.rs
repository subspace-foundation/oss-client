//! The Packs menu (Esc, then P): the zone's packs and `--pack` packs, what
//! each is doing and why, and the player's switches -- an optional pack on
//! or off, a pack's sounds muted, the pack cache cleared, and each pack's
//! Look page (L), and the Console page (O) with what packs printed. The list
//! and its rules are [`crate::game::pack_list`], the pages'
//! [`crate::game::look_page`] and [`crate::game::pack_console`]; this is the
//! screen and the keys.

use std::path::PathBuf;

use oss_session::pack::Pack;
use winit::keyboard::KeyCode;

use super::Sandbox;
use crate::game::input::Stroke;
use crate::game::look_page::{self, Edit, Key, LookPage};
use crate::game::pack_console::{self, ConsolePage};
use crate::game::pack_list::{
    BRACKET_PAGING, Choice, MARKER_GAP, PackList, PackWindow, Row, State, first_shown, marker_x,
    size_text,
};
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

impl Sandbox {
    /// Where the Packs menu keeps the player's choices (`packs.txt` beside
    /// the settings file), read now. `None` keeps them for this run only.
    pub fn set_pack_prefs(&mut self, path: Option<PathBuf>) {
        // Packs' saved data goes beside it: it is the player's, not cache.
        let data = path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(|d| d.join("pack-data"));
        // In a browser there is no folder: the page's storage keeps them.
        #[cfg(target_arch = "wasm32")]
        if data.is_none() {
            self.pack_host
                .set_data_store(crate::web::storage::pack_data());
        }
        // And the choices themselves, kept between visits there too.
        #[cfg(target_arch = "wasm32")]
        let browser = data.is_none();
        self.pack_host.set_data_root(data);
        // A `--pack` HUD style here before the saved picks follows them.
        #[cfg(target_arch = "wasm32")]
        if browser {
            let (area, key) = crate::web::storage::PACK_PREFS;
            let choices = self
                .pack_list
                .use_prefs_store(crate::web::storage::area(area), key);
            self.apply_switches(choices);
            return;
        }
        let choices = self.pack_list.use_prefs(path);
        self.apply_switches(choices);
    }

    /// The player's client-only effects, from the settings. Turning "Show
    /// cosmetics" off stops every cosmetic pack (they stay held back, and
    /// cosmetic packs that arrive later don't start); turning it on starts
    /// them again, except those the player turned off one by one. "Zone
    /// scripts" stops or starts the zone packs' scripts the same way; their
    /// art stays.
    pub fn set_cosmetics(&mut self, cosmetics: crate::config::Cosmetics) {
        let was_hidden = self.cosmetics.hidden;
        self.cosmetics = cosmetics;
        if cosmetics.hidden != was_hidden {
            // Pack banners (form 2) show only with cosmetics on.
            self.refresh_banners();
        }
        let hidden_changed = cosmetics.hidden != self.pack_list.cosmetics_hidden;
        let zone_scripts = cosmetics.zone_scripts;
        let scripts_changed = zone_scripts != self.pack_list.zone_scripts;
        if !hidden_changed && !scripts_changed {
            return;
        }
        // Both settings first, then one pass: applying them one at a time
        // could start a script the other setting holds back.
        let choices = self.pack_list.set_switches(cosmetics.hidden, zone_scripts);
        // A cosmetic pack started or stopped while "Show cosmetics" changed is
        // told under that setting; the rest under "Zone scripts".
        let (shown, scripts): (Vec<Choice>, Vec<Choice>) = if hidden_changed {
            let rows = &self.pack_list.rows;
            choices.into_iter().partition(|c| match c {
                Choice::TurnOff { pack_id } | Choice::TurnOn { pack_id, .. } => rows
                    .iter()
                    .any(|r| &r.pack_id == pack_id && r.entry.is_none() && r.cosmetic),
                _ => false,
            })
        } else {
            (Vec::new(), choices)
        };
        if self.apply_switches(shown) {
            let text = if cosmetics.hidden {
                "Show cosmetics is off: cosmetic packs are stopped."
            } else {
                "Show cosmetics is on: cosmetic packs are running again."
            };
            self.message(text, color::YELLOW);
        }
        let started = scripts.iter().any(|c| matches!(c, Choice::TurnOn { .. }));
        if self.apply_switches(scripts) && scripts_changed {
            let text = if started {
                format!(
                    "Zone scripts: {}. Packs it allows are running again.",
                    zone_scripts.label()
                )
            } else {
                format!(
                    "Zone scripts: {}. The zone's packs it does not allow are stopped; their art stays.",
                    zone_scripts.label()
                )
            };
            self.message(&text, color::YELLOW);
        }
    }

    /// Stops and starts the packs a settings change asks for. Returns whether
    /// it asked for any.
    pub(super) fn apply_switches(&mut self, choices: Vec<Choice>) -> bool {
        let changed = !choices.is_empty();
        for choice in choices {
            match choice {
                Choice::TurnOff { pack_id } => {
                    let out = self.pack_host.stop(&pack_id);
                    self.pack_requests(out);
                }
                Choice::TurnOn { pack_id, pack_idx } => {
                    let pack = self
                        .packs
                        .iter()
                        .find(|p| p.manifest.pack_id == pack_id)
                        .cloned();
                    if let Some(pack) = pack {
                        self.start_pack(&pack, pack_idx);
                    }
                }
                Choice::PersonalOn { entry } => self.start_personal(&entry),
                _ => {}
            }
        }
        changed
    }

    /// Starts the personal pack with this entry name: with no `DATA`
    /// channel (pack-format "Personal packs": `oss.send` returns false and
    /// `on_ext` is never called), muted from its first call if the player
    /// muted it.
    pub(super) fn start_personal(&mut self, entry: &str) {
        let Some(pack) = self
            .personal_packs
            .iter()
            .find(|(name, _)| name == entry)
            .map(|(_, pack)| pack.clone())
        else {
            return;
        };
        let id = &pack.manifest.pack_id;
        #[cfg(test)]
        self.test_starts.push(id.clone());
        // Its saved data and look overrides are this zone's, as a zone pack's.
        self.sync_pack_zone();
        let letter = self.pack_list.letter_key_allowed(id);
        // A personal HUD style runs only as the player's pick: the HUD part
        // of the API only, ranked as a style.
        self.pack_host
            .set_style(self.pack_list.picked_style().map(String::from));
        let out = self
            .pack_host
            .start_personal(&pack, self.pack_reserved.clone(), letter);
        if self.pack_list.prefs.muted.contains(id) {
            self.pack_host.set_muted(id, true);
        }
        self.pack_requests(out);
    }

    /// Reads the personal-packs folder (pack-format "Personal packs") and
    /// puts each pack in the Packs menu, starting those that may run here:
    /// offline every one the player left on; in a session none until the
    /// zone's `CAPS_ACK` grants them. The folder is made if it's missing.
    pub fn load_personal_packs(&mut self, dir: &std::path::Path) {
        if let Err(e) = std::fs::create_dir_all(dir) {
            log::warn!("couldn't make {}: {e}", dir.display());
        }
        self.personal_dir = Some(dir.to_path_buf());
        let stops = self.read_personal_packs(oss_session::personal::scan(dir));
        self.apply_switches(stops);
        let choices = self.pack_list.set_session(self.net.is_some(), None);
        self.apply_switches(choices);
    }

    /// [`Self::load_personal_packs`] where there is no folder (a browser):
    /// the player's packs are the `.zip` blobs in `store`, read as the folder
    /// is ([`oss_session::personal::scan_store`]), so their order, duplicate
    /// ids, the zone's grant and the Packs menu's "Your packs" work as they
    /// do from a folder.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn load_personal_store(
        &mut self,
        store: std::sync::Arc<dyn oss_session::store::BlobStore>,
    ) {
        let stops = self.read_personal_packs(oss_session::personal::scan_store(store.as_ref()));
        self.personal_store = Some(store);
        self.apply_switches(stops);
        let choices = self.pack_list.set_session(self.net.is_some(), None);
        self.apply_switches(choices);
    }

    /// Reads the personal-packs folder again, as the Packs menu opens: a pack
    /// put in starts if it may run here, one taken out stops, and one changed
    /// starts again as it is now. The zone's grant holds.
    pub(super) fn reread_personal_packs(&mut self) {
        let entries = match (&self.personal_dir, &self.personal_store) {
            (Some(dir), _) => oss_session::personal::scan(dir),
            (None, Some(store)) => oss_session::personal::scan_store(store.as_ref()),
            (None, None) => return,
        };
        let stops = self.read_personal_packs(entries);
        self.apply_switches(stops);
        let choices = self.pack_list.settle_personal();
        self.apply_switches(choices);
    }

    /// Puts the personal packs `entries` (the folder's or the store's, as
    /// scanned) into the menu and [`Self::personal_packs`]. A pack read
    /// before and unchanged is left as it is; one changed or taken out that
    /// was running is returned, to stop before the menu settles again.
    fn read_personal_packs(&mut self, entries: Vec<oss_session::personal::Entry>) -> Vec<Choice> {
        let mut stops = Vec::new();
        let mut seen = Vec::new();
        for entry in entries {
            seen.push(entry.name.clone());
            let before = self
                .pack_list
                .rows
                .iter()
                .find(|r| r.entry.as_deref() == Some(entry.name.as_str()))
                .map(|r| r.state.clone());
            let kept = self
                .personal_packs
                .iter()
                .find(|(name, _)| *name == entry.name)
                .map(|(_, p)| p);
            match entry.pack {
                Ok(pack) => {
                    if before.is_some() && kept == Some(&pack) {
                        continue;
                    }
                    log::info!(
                        "your pack {} {} read from {}",
                        pack.manifest.name,
                        pack.manifest.version,
                        entry.path.display()
                    );
                    stops.extend(self.pack_list.forget_personal(&entry.name));
                    self.pack_list.personal(&entry.name, Ok(&pack));
                    self.personal_packs.retain(|(name, _)| *name != entry.name);
                    self.personal_packs.push((entry.name, pack));
                }
                Err(e) => {
                    let why = e.to_string();
                    if before == Some(State::Failed(why.clone())) {
                        continue;
                    }
                    self.message(
                        format!("Your pack {} is off: {why}", entry.name),
                        color::RED,
                    );
                    stops.extend(self.pack_list.forget_personal(&entry.name));
                    self.personal_packs.retain(|(name, _)| *name != entry.name);
                    self.pack_list.personal(&entry.name, Err(why));
                }
            }
        }
        let gone: Vec<String> = self
            .pack_list
            .rows
            .iter()
            .filter_map(|r| r.entry.clone())
            .filter(|e| !seen.contains(e))
            .collect();
        for name in gone {
            stops.extend(self.pack_list.forget_personal(&name));
            self.personal_packs.retain(|(n, _)| *n != name);
        }
        stops
    }

    /// Starts a pack's script, muted from its first call if the player
    /// muted it.
    pub(super) fn start_pack(&mut self, pack: &Pack, pack_idx: u16) {
        let id = &pack.manifest.pack_id;
        #[cfg(test)]
        self.test_starts.push(id.clone());
        self.pack_host
            .set_muted(id, self.pack_list.prefs.muted.contains(id));
        self.sync_pack_zone();
        let letter_key = self.pack_list.letter_key_allowed(id);
        // The player's HUD style here starts as one: the HUD part of the
        // API only, ranked as a style.
        self.pack_host
            .set_style(self.pack_list.picked_style().map(String::from));
        let started =
            self.pack_host
                .start_as(pack, pack_idx, self.pack_reserved.clone(), letter_key);
        self.pack_requests(started);
        self.preview_sheets(pack);
    }

    /// Points packs' saved data at this game's zone (its address and port,
    /// or offline), before anything reads or changes it.
    fn sync_pack_zone(&mut self) {
        let zone = self.zone_address().map(String::from);
        self.pack_host.set_zone(zone.as_deref());
    }

    /// The HUD menu's S: the next HUD style, the zone's then the player's
    /// own, then none, and round again. The style picked before stops and
    /// the new one starts; the pick is kept for this zone.
    pub(super) fn next_hud_style(&mut self) {
        let styles = self.pack_list.styles();
        if styles.is_empty() {
            self.message(
                "This zone offers no HUD style, and you have none of your own.",
                color::YELLOW,
            );
            return;
        }
        let at = self
            .pack_list
            .style_pick()
            .and_then(|key| styles.iter().position(|(s, _)| s == key));
        let next = match at {
            None => styles.first(),
            Some(i) => styles.get(i + 1),
        };
        let pick = next.map(|(key, _)| key.clone());
        let choices = self.pack_list.pick_style(pick);
        self.pack_host
            .set_style(self.pack_list.picked_style().map(String::from));
        self.apply_switches(choices);
        let text = match next {
            Some((key, name)) => match self.pack_list.style_row(key) {
                Some(row) if row.entry.is_some() && self.pack_list.personal_styles_barred() => {
                    if self.personal_style_waiting {
                        format!("HUD style: {name}, waiting for this arena's rules.")
                    } else {
                        // Said here: the policy check doesn't say it again.
                        self.personal_style_warned = true;
                        format!(
                            "HUD style: {name}, kept off: this arena doesn't allow your own styles."
                        )
                    }
                }
                Some(row) if row.state != State::On => format!(
                    "HUD style: {name}, {}.",
                    row.reason().unwrap_or_else(|| row.state_word().into())
                ),
                _ => format!("HUD style: {name}."),
            },
            None => "HUD style: none.".to_string(),
        };
        self.message(text, color::YELLOW);
    }

    /// The name of the HUD style picked here, for tests; one of the
    /// player's own is marked as theirs (the menu draws it with
    /// `hud_panel::style_label`).
    #[cfg(all(test, feature = "scripts"))]
    pub(super) fn hud_style_name(&self) -> Option<String> {
        let row = self.pack_list.picked_row()?;
        Some(match row.entry {
            Some(_) => format!("{} (yours)", row.name),
            None => row.name.clone(),
        })
    }

    /// How long, in seconds, the player's own HUD style waits for an
    /// arena's `HUD_POLICY` once the player is in it.
    pub(super) const PERSONAL_STYLE_WAIT_S: f32 = 2.0;

    /// Follows the arena's `HUD_POLICY` on the player's own HUD styles, each
    /// frame: a picked personal style stops in an arena that disallows
    /// them, and starts again where they are allowed or the arena sent no
    /// policy (and offline). A zone pack's style is left alone.
    pub(super) fn follow_personal_style_policy(&mut self) {
        // Online, only an arena has a policy: before the first, nothing
        // changes. A zone that granted `hud_layout` sends each arena's after
        // the player is in it, and a new arena's `PlayerId` drops the last
        // one's: until it comes, or [`Self::PERSONAL_STYLE_WAIT_S`] after the
        // player is in the arena (one whose entry brings none has no rule),
        // nothing changes either. Without the grant no policy comes.
        // The wait's clock starts only once the player is in the arena: it
        // is cleared until then, so no earlier wait carries over.
        self.personal_style_waiting = false;
        if let Some(net) = &self.net {
            let session = &net.session;
            let due = self.hud_policy_zone.is_some()
                && self.hud_policy_zone.as_deref() == Some(net.connection().0)
                && session.hud_policy().is_none();
            let in_arena = session.state() == oss_session::State::Playing;
            if session.pid().is_none() || (due && !in_arena) {
                self.personal_style_wait = None;
                self.personal_style_waiting = true;
                return;
            }
            if due {
                let until = *self
                    .personal_style_wait
                    .get_or_insert(self.clock + Self::PERSONAL_STYLE_WAIT_S);
                if self.clock < until {
                    self.personal_style_waiting = true;
                    return;
                }
            }
        }
        let allowed = self
            .net
            .as_ref()
            .and_then(|n| n.session.hud_policy())
            .is_none_or(|p| p.personal_styles);
        let choices = self.pack_list.set_personal_styles(allowed);
        self.apply_switches(choices);
        if allowed {
            self.personal_style_warned = false;
            return;
        }
        // Told once when an arena keeps the player's own pick off, whether it
        // was running or waiting (the first arena, or one entered with it
        // off), and not again until an arena allows it.
        let kept_off = self
            .pack_list
            .picked_row()
            .is_some_and(|row| row.entry.is_some() && row.state == State::Style);
        if kept_off && !self.personal_style_warned {
            self.personal_style_warned = true;
            self.message(
                "This arena doesn't allow your own HUD style: it is off here.",
                color::YELLOW,
            );
        }
    }

    /// The menu's P: puts the list up, with the cache counted afresh.
    pub(super) fn open_packs(&mut self) {
        self.sync_pack_zone();
        self.reread_personal_packs();
        self.pack_list.open = true;
        self.pack_list.select_first();
        self.pack_list.clear_armed = false;
        self.pack_list.clear_data_armed = false;
        self.pack_list.look = None;
        self.pack_list.console = None;
        self.pack_list.cache = crate::game::online::pack_cache().usage();
    }

    /// The picked pack and its `pack_idx`, if it is here: a personal pack's
    /// from the folder, on the control index it runs on.
    fn picked_pack(&self) -> Option<(Pack, u16)> {
        let row = self.pack_list.rows.get(self.pack_list.selected)?;
        if let Some(entry) = &row.entry {
            let (_, pack) = self.personal_packs.iter().find(|(n, _)| n == entry)?;
            return Some((pack.clone(), oss_proto::ext::CONTROL));
        }
        let pack = self
            .packs
            .iter()
            .find(|p| p.manifest.pack_id == row.pack_id)?;
        Some((pack.clone(), row.pack_idx))
    }

    /// The open Look page's settings, with their values in effect.
    fn look_items(&self, page: &LookPage) -> Vec<look_page::Item> {
        match self.picked_pack() {
            Some((pack, idx)) if pack.manifest.pack_id == page.pack_id => {
                self.pack_host.look_items(&pack, idx)
            }
            _ => Vec::new(),
        }
    }

    /// Opens the picked pack's Look page, if it is here.
    fn open_look(&mut self) {
        let Some((pack, _)) = self.picked_pack() else {
            self.message("That pack is not here yet.".to_string(), color::YELLOW);
            return;
        };
        self.sync_pack_zone();
        self.pack_list.clear_armed = false;
        self.pack_list.clear_data_armed = false;
        self.pack_list.look = Some(LookPage::new(&pack.manifest.pack_id, &pack.manifest.name));
    }

    /// Keys while the Console page is up. Up, Down, Page Up and Page Down
    /// repeat as they are held.
    fn console_input(&mut self, strokes: &[Stroke]) {
        use pack_console::Key as K;
        let lines = self.pack_host.console_lines();
        for stroke in strokes {
            let key = match stroke.key {
                Some(KeyCode::ArrowUp) => Some(K::Up),
                Some(KeyCode::ArrowDown) => Some(K::Down),
                Some(KeyCode::PageUp | KeyCode::BracketLeft) => Some(K::PageUp),
                Some(KeyCode::PageDown | KeyCode::BracketRight) => Some(K::PageDown),
                _ => match stroke.first_press() {
                    Some(KeyCode::Home) => Some(K::Oldest),
                    Some(KeyCode::End) => Some(K::Newest),
                    Some(KeyCode::KeyE) => Some(K::Errors),
                    Some(KeyCode::Escape) => Some(K::Back),
                    _ => None,
                },
            };
            let (Some(key), Some(page)) = (key, self.pack_list.console.as_mut()) else {
                continue;
            };
            if page.input(key, &lines) {
                self.pack_list.console = None;
                return;
            }
        }
    }

    /// Keys while a Look page is up.
    fn look_input(&mut self, strokes: &[Stroke]) {
        for stroke in strokes {
            let key = match stroke.key {
                Some(KeyCode::ArrowUp) => Some(Key::Up),
                Some(KeyCode::ArrowDown) => Some(Key::Down),
                Some(KeyCode::ArrowLeft) => Some(Key::Left),
                Some(KeyCode::ArrowRight) => Some(Key::Right),
                _ => match stroke.first_press() {
                    Some(KeyCode::Escape) => Some(Key::Back),
                    Some(KeyCode::Backspace | KeyCode::Delete) => Some(Key::Clear),
                    Some(KeyCode::KeyR) => Some(Key::Reset),
                    Some(KeyCode::Digit1 | KeyCode::Numpad1) => Some(Key::Preset(0)),
                    Some(KeyCode::Digit2 | KeyCode::Numpad2) => Some(Key::Preset(1)),
                    Some(KeyCode::Digit3 | KeyCode::Numpad3) => Some(Key::Preset(2)),
                    Some(KeyCode::Digit4 | KeyCode::Numpad4) => Some(Key::Preset(3)),
                    _ => None,
                },
            };
            let Some(key) = key else { continue };
            let Some(mut page) = self.pack_list.look.take() else {
                return;
            };
            let items = self.look_items(&page);
            let edit = page.input(key, &items);
            let id = page.pack_id.clone();
            let name = page.pack_name.clone();
            self.pack_list.look = Some(page);
            let out = match edit {
                None => continue,
                Some(Edit::Back) => {
                    self.pack_list.look = None;
                    return;
                }
                Some(Edit::Set(k, v)) => self.pack_host.set_look_override(&id, &k, Some(v)),
                Some(Edit::Clear(k)) => self.pack_host.set_look_override(&id, &k, None),
                Some(Edit::ResetAll) => {
                    self.message(format!("{name} has the zone's look again."), color::YELLOW);
                    self.pack_host.reset_look(&id)
                }
            };
            self.pack_requests(out);
        }
    }

    /// M or D on the selected row (`act`), which go by pack id: a pack's
    /// sounds and its saved data are its id's, shared with the zone's pack of
    /// that id. On a personal row that isn't running here they'd reach that
    /// other pack, so they do nothing and the player is told why.
    fn by_id_or_say(
        &mut self,
        act: impl FnOnce(&mut PackList) -> Option<Choice>,
    ) -> Option<Choice> {
        if let Some(row) = self.pack_list.rows.get(self.pack_list.selected)
            && let Some(entry) = &row.entry
            && !row.is_running()
        {
            let text =
                format!("Your pack {entry} isn't running here: M and D work on it while it runs.");
            self.pack_list.clear_armed = false;
            self.pack_list.clear_data_armed = false;
            self.message(text, color::YELLOW);
            return None;
        }
        act(&mut self.pack_list)
    }

    /// Keys while the list is up. Up and Down pick a pack, Enter or Space
    /// turns an optional one on or off, M mutes it, K lets it take a letter
    /// menu key or not, L opens its Look page, O the Console page, C (twice)
    /// clears the cache, and Esc puts the list away.
    pub(super) fn packs_panel_input(&mut self, strokes: &[Stroke]) {
        if self.pack_list.console.is_some() {
            self.console_input(strokes);
            return;
        }
        if self.pack_list.look.is_some() {
            self.look_input(strokes);
            return;
        }
        for (i, stroke) in strokes.iter().enumerate() {
            let page = self.pack_list.page_rows.max(1) as isize;
            let choice = match stroke.key {
                Some(KeyCode::PageUp | KeyCode::BracketLeft) => {
                    self.pack_list.select(-page);
                    None
                }
                Some(KeyCode::PageDown | KeyCode::BracketRight) => {
                    self.pack_list.select(page);
                    None
                }
                Some(KeyCode::ArrowUp) => {
                    self.pack_list.select(-1);
                    None
                }
                Some(KeyCode::ArrowDown) => {
                    self.pack_list.select(1);
                    None
                }
                _ => match stroke.first_press() {
                    Some(KeyCode::Escape) => {
                        self.pack_list.open = false;
                        None
                    }
                    Some(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space) => {
                        self.pack_list.toggle_selected()
                    }
                    Some(KeyCode::KeyM) => self.by_id_or_say(|l| l.mute_selected()),
                    Some(KeyCode::KeyK) => self.pack_list.letter_key_selected(),
                    Some(KeyCode::KeyL) => {
                        self.open_look();
                        // The rest of the keys go to the page.
                        self.look_input(&strokes[i + 1..]);
                        return;
                    }
                    Some(KeyCode::KeyO) => {
                        self.pack_list.clear_armed = false;
                        self.pack_list.clear_data_armed = false;
                        self.pack_list.console = Some(ConsolePage::default());
                        self.console_input(&strokes[i + 1..]);
                        return;
                    }
                    Some(KeyCode::KeyC) => self.pack_list.clear_cache(),
                    Some(KeyCode::KeyD) => self.by_id_or_say(|l| l.clear_data()),
                    _ => None,
                },
            };
            // What the choice set off for other packs (a personal pack turned
            // off lets another with its id run). Their stops go first: turned
            // back on, a personal pack starts under the id a later one stops
            // under, and that stop mustn't come after the start.
            let (stops, starts): (Vec<Choice>, Vec<Choice>) = self
                .pack_list
                .take_knock_on()
                .into_iter()
                .partition(|c| matches!(c, Choice::TurnOff { .. }));
            self.apply_switches(stops);
            if let Some(choice) = choice {
                self.pack_choice(choice);
            }
            self.apply_switches(starts);
        }
    }

    /// Carries out a choice made in the list.
    fn pack_choice(&mut self, choice: Choice) {
        match choice {
            Choice::TurnOff { pack_id } => {
                let out = self.pack_host.stop(&pack_id);
                self.pack_requests(out);
                self.message(
                    format!("Pack {pack_id} is off, and stays off until you turn it back on."),
                    color::YELLOW,
                );
            }
            Choice::TurnOn { pack_id, pack_idx } => {
                let pack = self
                    .packs
                    .iter()
                    .find(|p| p.manifest.pack_id == pack_id)
                    .cloned();
                if let Some(pack) = pack {
                    self.start_pack(&pack, pack_idx);
                }
                self.message(format!("Pack {pack_id} is on."), color::GREEN);
            }
            Choice::PersonalOn { entry } => {
                self.start_personal(&entry);
                self.message(format!("Your pack {entry} is on."), color::GREEN);
            }
            Choice::Mute { pack_id, muted } => self.pack_host.set_muted(&pack_id, muted),
            Choice::LetterKey { pack_id, pack_idx } => {
                let off = self.pack_list.prefs.letters_off.contains(&pack_id);
                let pack = self
                    .packs
                    .iter()
                    .find(|p| p.manifest.pack_id == pack_id)
                    .cloned();
                // A personal pack running under the id starts again from the
                // folder, on the control index. Only one that runs: K on a
                // personal row that is off here mustn't start that copy in
                // place of the zone's pack with its id.
                let personal = self.pack_list.running_personal(&pack_id);
                if self.pack_host.is_running(&pack_id) {
                    if let Some(entry) = personal {
                        let out = self.pack_host.stop(&pack_id);
                        self.pack_requests(out);
                        self.start_personal(&entry);
                    } else if let Some(pack) = pack {
                        // On its own index: K on a personal row with this id
                        // carries that row's, which isn't the zone pack's.
                        let idx = self
                            .pack_list
                            .zone_row(&pack_id)
                            .map_or(pack_idx, |r| r.pack_idx);
                        let out = self.pack_host.stop(&pack_id);
                        self.pack_requests(out);
                        self.start_pack(&pack, idx);
                    }
                }
                let text = if off {
                    format!("Pack {pack_id} may not take a letter key; it opens with another key.")
                } else {
                    format!("Pack {pack_id} may take a letter key again.")
                };
                self.message(text, color::YELLOW);
            }
            Choice::ClearData { pack_id } => {
                self.sync_pack_zone();
                self.pack_host.clear_saved(&pack_id);
                self.message(
                    format!("Cleared pack {pack_id}'s saved data for this zone."),
                    color::YELLOW,
                );
            }
            Choice::ClearCache => {
                let cache = crate::game::online::pack_cache();
                let removed = cache.clear();
                self.pack_list.cache = cache.usage();
                self.message(
                    format!(
                        "Removed {removed} pack(s) from the cache. Packs in use keep running; \
                         a zone's packs are downloaded again when you next connect."
                    ),
                    color::YELLOW,
                );
            }
        }
    }

    /// The list, over the game as the zone news is.
    pub(super) fn draw_packs_panel(&mut self, c: &Canvas, r: &mut Renderer) {
        let lines = menu_lines(&self.pack_list);
        let window = pack_window(c.view_w, c.view_h, lines.len());
        let PackWindow { x, y, w, h } = window;
        c.panel(r, x + 8.0, y + 8.0, w - 16.0, h - 16.0);
        c.separator(r, x + 12.0, y + 30.0, w - 24.0);
        if let Some(page) = self.pack_list.console.as_mut() {
            // The page scrolls by what fits in the view it is drawn in.
            page.view = (w as u32, h as u32);
            let page = page.clone();
            let lines = self.pack_host.console_lines();
            pack_console::draw(c, r, window, &page, &lines);
            return;
        }
        if let Some(page) = self.pack_list.look.clone() {
            let items = self.look_items(&page);
            look_page::draw(c, r, window, &page, &items);
            return;
        }
        let stopped: Vec<(String, String)> = self
            .pack_host
            .stopped()
            .map(|(id, why)| (id.to_string(), why))
            .collect();
        for (id, why) in stopped {
            self.pack_list.stopped(&id, why);
        }

        let width = foot_width(w);
        let left = x + 16.0;
        c.text(r, left, y + 16.0, color::YELLOW, &truncate(TITLE, width));
        let top = y + TOP;
        let bottom = y + h - BELOW_LIST;
        let visible = visible_rows(h);
        self.pack_list.page_rows = visible;
        let list = &self.pack_list;
        if list.rows.is_empty() {
            c.text(r, left, top, color::WHITE, "This zone offers no packs.");
        }
        let picked_line = lines
            .iter()
            .position(|l| *l == Line::Pack(list.selected))
            .unwrap_or(0);
        let first = first_shown(picked_line, visible, lines.len());
        // The rows end four columns before the ^ and v markers.
        let room = row_room(w);
        let name_w = name_width(list, room);
        let mut y = top;
        for line in lines.iter().skip(first).take(visible) {
            match *line {
                Line::Heading(PERSONAL) => {
                    let text = personal_heading(
                        self.personal_dir.as_deref(),
                        list.personal_grant_text(),
                        room,
                    );
                    c.text(r, left, y, color::DARK_RED, &text);
                }
                Line::Heading(text) => c.text(r, left, y, color::DARK_RED, text),
                Line::Gap => {}
                Line::Pack(i) => {
                    let row = &list.rows[i];
                    let chosen = i == list.selected;
                    let head = truncate(&row_line(row, chosen, name_w), room);
                    let colour = if chosen { color::YELLOW } else { color::WHITE };
                    c.text(r, left, y, colour, &head);
                    let used = head.chars().count();
                    let word = truncate(row.state_word(), room.saturating_sub(used));
                    let x = left + used as f32 * 8.0;
                    c.text(r, x, y, state_colour(&row.state), &word);
                }
            }
            y += 12.0;
        }
        if first > 0 {
            c.text(r, x + marker_x(w), top, color::WHITE, "^");
        }
        if first + visible < lines.len() {
            c.text(r, x + marker_x(w), bottom - 12.0, color::WHITE, "v");
        }

        let saved = list
            .rows
            .get(list.selected)
            .map(|row| self.pack_host.saved_size(&row.pack_id) as u64);
        c.separator(r, x + 12.0, bottom + 3.0, w - 24.0);
        let mut y = bottom + 8.0;
        let row = list.rows.get(list.selected);
        let hint = letter_hint(row, row.is_some_and(|r| list.letter_key_fixed(r)));
        c.text(r, left, y, color::WHITE, &truncate(hint, width));
        y += 12.0;
        for (colour, text) in foot_lines(list, saved, width) {
            c.text(r, left, y, colour, &text);
            y += 12.0;
        }
        c.text(
            r,
            left,
            y,
            color::WHITE,
            &truncate(navigation(BRACKET_PAGING), width),
        );
    }
}

const TOP: f32 = 36.0;
// Rule, five lines of details and keys, and the bottom inset.
const BELOW_LIST: f32 = 8.0 + 5.0 * 12.0 + 16.0;

fn pack_window(view_w: f32, view_h: f32, lines: usize) -> PackWindow {
    // Leave room for settings and console output even with one pack.
    let w = view_w.min(32.0 + 88.0 * 8.0);
    let h = view_h.min(TOP + lines.clamp(10, 36) as f32 * 12.0 + BELOW_LIST);
    PackWindow {
        x: ((view_w - w) / 2.0).floor(),
        y: ((view_h - h) / 2.0).floor(),
        w,
        h,
    }
}

fn visible_rows(h: f32) -> usize {
    ((h - TOP - BELOW_LIST) / 12.0).max(1.0) as usize
}

fn letter_hint(row: Option<&Row>, fixed: bool) -> &'static str {
    match row {
        Some(row) if row.pack_id.is_empty() => "This pack didn't load, so K has no effect.",
        Some(row) if fixed && row.required => {
            "Required packs cannot use a letter key. K has no effect."
        }
        Some(_) if fixed => "This zone requires a pack with this id, so K has no effect.",
        Some(row) if row.letter_off => {
            "K: this pack may not open with a letter key; it uses F8-F11"
        }
        Some(_) => "K: allow or block a letter key for this pack's menu",
        None => "",
    }
}

fn navigation(brackets: bool) -> &'static str {
    if brackets {
        "Up/Down select  [ ] page  M mute/unmute  Esc close"
    } else {
        "Up/Down select  PgUp PgDn page  M mute/unmute  Esc close"
    }
}

/// Columns of text across the panel at `view_w` pixels.
fn foot_width(view_w: f32) -> usize {
    ((view_w - 32.0) / 8.0).max(16.0) as usize
}

/// The three lines at the panel's foot, each with its colour and cut to
/// `width` columns: the picked pack's details (empty with none picked; `saved`
/// is its saved data in bytes), its reason or the cache (or a pending clear's
/// question), and the keys.
fn foot_lines(list: &PackList, saved: Option<u64>, width: usize) -> [(u32, String); 3] {
    let selected = list.rows.get(list.selected);
    let detail = selected
        .map(|row| truncate(&detail_line(row, saved.unwrap_or(0)), width))
        .unwrap_or_default();
    let (n, bytes) = list.cache;
    let (colour, text) = if let Some(row) = selected.filter(|_| list.clear_data_armed) {
        (
            color::YELLOW,
            format!(
                "Press D again to delete {}'s saved data for this zone.",
                row.name
            ),
        )
    } else if list.clear_armed {
        (
            color::YELLOW,
            format!(
                "Press C again to remove {n} cached pack(s) ({}). Packs in use keep running.",
                size_text(bytes)
            ),
        )
    } else if let Some(why) = selected.and_then(Row::reason) {
        (color::RED, why)
    } else {
        (
            color::YELLOW,
            format!("Cache: {n} pack(s), {}.", size_text(bytes)),
        )
    };
    [
        (color::WHITE, detail),
        (colour, truncate(&text, width)),
        (color::WHITE, truncate(FOOT_KEYS, width)),
    ]
}

/// One line of the list: a group heading, the gap between groups, or a pack
/// (its index in [`PackList::rows`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Heading(&'static str),
    Gap,
    Pack(usize),
}

/// The list as the menu draws it: "Required by this zone" and its packs,
/// then "Optional" and its packs, then "Your packs" (the personal-packs
/// folder's). A group with no packs has no heading.
fn menu_lines(list: &PackList) -> Vec<Line> {
    let order = list.display_order();
    let (personal, zone): (Vec<usize>, Vec<usize>) = order
        .into_iter()
        .partition(|&i| list.rows[i].entry.is_some());
    let (required, optional): (Vec<usize>, Vec<usize>) =
        zone.into_iter().partition(|&i| list.rows[i].required);
    let mut lines = Vec::new();
    for (heading, group) in [
        ("Required by this zone", required),
        ("Optional", optional),
        (PERSONAL, personal),
    ] {
        if group.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            lines.push(Line::Gap);
        }
        lines.push(Line::Heading(heading));
        lines.extend(group.into_iter().map(Line::Pack));
    }
    lines
}

/// The personal packs' group heading, drawn with the folder and the grant
/// ([`personal_heading`]).
const PERSONAL: &str = "Your packs";

/// The "Your packs" heading in at most `room` characters: the folder they're
/// read from and how far this zone lets them run. A folder too long to fit
/// keeps its end, after `...`.
fn personal_heading(dir: Option<&std::path::Path>, grant: &str, room: usize) -> String {
    let Some(dir) = dir else {
        return truncate(&format!("{PERSONAL}: {grant}"), room);
    };
    let path = dir.display().to_string();
    let whole = format!("{PERSONAL} in {path}: {grant}");
    let len = whole.chars().count();
    if len <= room {
        return whole;
    }
    let keep = path.chars().count().saturating_sub(len - room + 3);
    let tail: String = path.chars().skip(path.chars().count() - keep).collect();
    truncate(&format!("{PERSONAL} in ...{tail}: {grant}"), room)
}

/// The longest version a row shows: a longer one is cut.
const VERSION_W: usize = 9;

/// The menu's key line. Whole at 640 wide (76).
const FOOT_KEYS: &str =
    "Enter pack on/off  K letter key on/off  L look  D clear data  C clear cache";

/// The menu's title, with the keys that are not a pack's: the Console page
/// (the key line has no room left at 640 wide) and closing.
const TITLE: &str = "Packs (O console, Esc closes)";

/// How many characters a pack's row may take in a view this wide: from the
/// rows' left edge (16) to [`MARKER_GAP`] columns before the markers.
fn row_room(view_w: f32) -> usize {
    let to_marker = ((marker_x(view_w) - 16.0) / 8.0).max(0.0) as usize;
    to_marker.saturating_sub(MARKER_GAP)
}
/// The longest state word ("fetching").
const STATE_W: usize = 8;
/// A row's characters besides the name: the marker and its spaces, the gap,
/// the version column and the space before the state word.
const ROW_FIXED: usize = 2 + 1 + 2 + 2 + VERSION_W + 1;

/// The name column's width: the longest name, between 8 and 28 characters,
/// and no more than leaves room for the version and the longest state word
/// in a row `room` characters wide (at least one character, however narrow).
fn name_width(list: &PackList, room: usize) -> usize {
    let longest = list
        .rows
        .iter()
        .map(|r| r.name.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(8, 28);
    longest.min(room.saturating_sub(ROW_FIXED + STATE_W)).max(1)
}

/// A pack's line, up to its state word: the marker, the name in its column
/// (cut to fit) and the version. The state word is drawn after it in its
/// own colour.
fn row_line(row: &Row, chosen: bool, name_w: usize) -> String {
    let mark = if chosen { '>' } else { ' ' };
    let name: String = row.name.chars().take(name_w).collect();
    let version: String = row.version.chars().take(VERSION_W).collect();
    format!("  {mark}  {name:<name_w$}  {version:<VERSION_W$} ")
}

/// The picked pack's details, for the line above the keys: its id, authors,
/// size and source, and the player's switches when they are set.
fn detail_line(row: &Row, saved: u64) -> String {
    let mut parts = vec![row.pack_id.clone()];
    if !row.authors.is_empty() {
        parts.push(format!("by {}", row.authors));
    }
    if row.size > 0 {
        parts.push(size_text(row.size));
    }
    match &row.entry {
        // Which file or folder in the personal-packs folder it is.
        Some(entry) => parts.push(format!("yours: personal-packs/{entry}")),
        None => parts.push(row.source_text().to_string()),
    }
    if row.muted {
        parts.push("muted".into());
    }
    if row.letter_off {
        parts.push("no letter key".into());
    }
    if saved > 0 {
        parts.push(format!("saved data {}", size_text(saved)));
    }
    format!("{}: {}", row.name, parts.join(", "))
}

fn state_colour(state: &State) -> u32 {
    match state {
        State::On => color::GREEN,
        State::Fetching | State::Off | State::Held | State::ScriptsHeld | State::Style => {
            color::WHITE
        }
        State::NotHere(_) => color::WHITE,
        State::Stopped(_) | State::Failed(_) => color::RED,
    }
}

fn truncate(s: &str, width: usize) -> String {
    s.chars().take(width).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        FOOT_KEYS, Line, MARKER_GAP, ROW_FIXED, STATE_W, TITLE, detail_line, first_shown,
        foot_lines, foot_width, marker_x, menu_lines, name_width, row_line, row_room,
    };
    use crate::game::pack_list::{PackList, Row, Source, State};

    fn row(id: &str, name: &str, required: bool, state: State) -> Row {
        Row {
            pack_id: id.into(),
            version: "0.2.1".into(),
            name: name.into(),
            authors: "A. Author".into(),
            size: 40 * 1024,
            required,
            pack_idx: 2,
            source: Source::Downloaded,
            state,
            muted: false,
            letter_off: false,
            cosmetic: false,
            hud_style: false,
            has_script: true,
            signed: false,
            entry: None,
        }
    }

    #[test]
    fn page_keys_and_brackets_move_one_visible_page() {
        use crate::game::input::Stroke;
        use winit::keyboard::KeyCode::*;
        let mut s = super::Sandbox::for_test();
        s.pack_list.rows = vec![row("p", "Pack", false, State::On); 100];
        for (w, h) in [(640.0, 480.0), (1920.0, 1080.0)] {
            let win = super::pack_window(w, h, menu_lines(&s.pack_list).len());
            assert!(win.x >= 0.0 && win.x + win.w <= w);
            assert!(win.y >= 0.0 && win.y + win.h <= h);
            assert_eq!(2.0 * win.x + win.w, w);
            assert_eq!(2.0 * win.y + win.h, h);
            let rows = super::visible_rows(win.h);
            assert!(rows > 1 && rows < s.pack_list.rows.len());
            assert!(super::TOP + rows as f32 * 12.0 + super::BELOW_LIST <= win.h);
            s.pack_list.page_rows = rows;
            for (down, up) in [(BracketRight, BracketLeft), (PageDown, PageUp)] {
                s.packs_panel_input(&[Stroke::press(down)]);
                assert_eq!(s.pack_list.selected, rows);
                s.packs_panel_input(&[Stroke::press(up)]);
                assert_eq!(s.pack_list.selected, 0);
            }
        }
    }

    /// #636 re-check: K's hint says why it does nothing: a required pack, a
    /// personal copy of one, or a personal pack that didn't load.
    #[test]
    fn the_k_hint_says_why_k_does_nothing() {
        let mut required = row("p", "Pack", false, State::On);
        required.required = true;
        assert_eq!(
            super::letter_hint(Some(&required), true),
            "Required packs cannot use a letter key. K has no effect."
        );
        // #620: one the last zone required, left behind by a redirect, takes K.
        assert_eq!(
            super::letter_hint(Some(&required), false),
            "K: allow or block a letter key for this pack's menu"
        );
        let mut copy = row(
            "p",
            "Pack",
            false,
            State::NotHere(oss_session::personal::Off::ZonePack),
        );
        copy.entry = Some("mine".into());
        assert_eq!(
            super::letter_hint(Some(&copy), true),
            "This zone requires a pack with this id, so K has no effect."
        );
        let mut broken = row("", "broken", false, State::Failed("no manifest".into()));
        broken.entry = Some("broken".into());
        assert_eq!(
            super::letter_hint(Some(&broken), true),
            "This pack didn't load, so K has no effect."
        );
        for hint in [
            "Required packs cannot use a letter key. K has no effect.",
            "This zone requires a pack with this id, so K has no effect.",
            "This pack didn't load, so K has no effect.",
        ] {
            assert!(hint.len() <= foot_width(640.0), "{hint}");
        }
    }

    #[test]
    fn a_blocked_letter_explains_the_menu_key_even_with_a_long_name() {
        let mut pack = row("p", &"A".repeat(100), false, State::On);
        pack.letter_off = true;
        let hint = super::letter_hint(Some(&pack), false);
        assert!(hint.contains("may not open with a letter key"));
        assert!(hint.contains("F8-F11"));
        assert!(hint.len() <= foot_width(640.0));
    }

    #[test]
    fn paging_hints_fit_on_both_platforms() {
        for (brackets, keys) in [(true, "[ ] page"), (false, "PgUp PgDn page")] {
            let text = super::navigation(brackets);
            assert!(text.contains(keys));
            assert!(text.len() <= foot_width(640.0));
        }
        assert!(FOOT_KEYS.contains("K letter key on/off"));
    }

    /// #406: a pack is one line: name, version, then its state word.
    #[test]
    fn a_pack_is_one_line_of_name_version_and_state() {
        let r = row("example.lights", "Lights", false, State::Off);
        assert_eq!(row_line(&r, true, 8), "  >  Lights    0.2.1     ");
        assert_eq!(r.state_word(), "off");
        let long = row(
            "x.y",
            "A very long pack name indeed, too long",
            false,
            State::On,
        );
        assert_eq!(row_line(&long, false, 12), "     A very long   0.2.1     ");
        for (state, word) in [
            (State::Fetching, "fetching"),
            (State::On, "on"),
            (State::Off, "off"),
            (State::Held, "held"),
            (State::Style, "style"),
            (State::Stopped("x".into()), "stopped"),
            (State::Failed("x".into()), "failed"),
        ] {
            assert_eq!(row("a", "A", false, state).state_word(), word);
        }
    }

    /// #406: the details move to one line for the picked pack.
    #[test]
    fn the_picked_pack_has_one_detail_line() {
        let mut r = row("example.lights", "Lights", false, State::Off);
        assert_eq!(
            detail_line(&r, 0),
            "Lights: example.lights, by A. Author, 40 KB, downloaded"
        );
        r.muted = true;
        r.letter_off = true;
        r.authors.clear();
        assert_eq!(
            detail_line(&r, 4096),
            "Lights: example.lights, 40 KB, downloaded, muted, no letter key, saved data 4.0 KB"
        );
        assert_eq!(r.reason(), None);
        let failed = row("a", "A", true, State::Failed("hash mismatch".into()));
        assert_eq!(failed.reason().as_deref(), Some("failed: hash mismatch"));
    }

    /// #406: required packs, then optional, under their headings; a group
    /// with no packs has none, and Up/Down walk the drawn order.
    #[test]
    fn packs_are_grouped_and_up_down_follow_the_groups() {
        let mut list = PackList::default();
        list.rows = vec![
            row("opt.a", "Opt A", false, State::On),
            row("req.a", "Req A", true, State::On),
            row("opt.b", "Opt B", false, State::Off),
        ];
        assert_eq!(
            menu_lines(&list),
            vec![
                Line::Heading("Required by this zone"),
                Line::Pack(1),
                Line::Gap,
                Line::Heading("Optional"),
                Line::Pack(0),
                Line::Pack(2),
            ]
        );
        list.select_first();
        assert_eq!(list.selected, 1, "the first drawn row");
        list.select(1);
        assert_eq!(list.selected, 0);
        list.select(1);
        assert_eq!(list.selected, 2);
        list.select(1);
        assert_eq!(list.selected, 2, "stays on the last");
        list.select(-5);
        assert_eq!(list.selected, 1);

        list.rows.retain(|r| !r.required);
        assert_eq!(
            menu_lines(&list),
            vec![Line::Heading("Optional"), Line::Pack(0), Line::Pack(1)]
        );
    }

    /// #406: a list longer than the screen scrolls to keep the pick shown.
    #[test]
    fn a_long_list_scrolls_with_the_pick() {
        assert_eq!(first_shown(3, 10, 30), 0);
        assert_eq!(first_shown(9, 10, 30), 0);
        assert_eq!(first_shown(10, 10, 30), 1);
        assert_eq!(first_shown(29, 10, 30), 20);
        assert_eq!(first_shown(5, 10, 6), 0, "all of it fits");
    }

    /// The chat lines shown now.
    fn shown(s: &super::Sandbox) -> Vec<String> {
        s.chat
            .lines(400, 100)
            .iter()
            .map(|l| l.text.clone())
            .collect()
    }

    #[cfg(feature = "scripts")]
    fn pack_lines(s: &super::Sandbox) -> Vec<String> {
        shown(s)
            .into_iter()
            .filter(|l| l.starts_with("Pack"))
            .collect()
    }

    /// #405: `--pack` packs write one "Packs loaded (N)." line between
    /// them, not a "loaded from <path>" and a "script running" line each.
    #[cfg(feature = "scripts")]
    #[test]
    fn local_packs_say_packs_loaded_once() {
        use crate::game::input::InputState;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut s = super::Sandbox::for_test();
        for p in ["arena-clock", "name-fx", "voice-menu"] {
            s.load_local_pack(&examples.join(p));
        }
        s.load_local_pack(&examples.join("no-such-pack"));
        let mut input = InputState::default();
        s.update(&mut input);
        s.update(&mut input);
        assert_eq!(pack_lines(&s), vec!["Packs loaded (3).".to_string()]);
        assert!(
            shown(&s).iter().any(|l| l.contains("no-such-pack")),
            "a bad path keeps its own line: {:?}",
            shown(&s)
        );
    }

    /// #405: a zone's packs wait until none is still being fetched, then
    /// say one line; one the player left off is counted as off, and a
    /// failed one keeps its own red line and isn't counted.
    #[cfg(feature = "scripts")]
    #[test]
    fn zone_packs_say_packs_loaded_once_they_have_all_arrived() {
        use crate::game::input::InputState;
        use oss_proto::ext::{AckPack, PackEntry};
        use oss_session::SessionEvent;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let load = |p: &str| {
            Box::new(oss_session::pack::load_local(&examples.join(p)).expect("example pack"))
        };
        let listing = |id: &str, idx: u16| AckPack {
            pack_idx: idx,
            required: false,
            signature: None,
            pack: PackEntry {
                id: id.into(),
                version: [1, 0, 0],
                sha256: [7; 32],
            },
        };
        let clock = listing("example.arena-clock", 1);
        let voice = listing("example.voice-menu", 2);
        let fx = listing("foundation.name-fx", 3);
        let bad = listing("example.broken", 4);
        let mut s = super::Sandbox::for_test();
        s.pack_list.prefs.off.insert("foundation.name-fx".into());
        s.pack_list
            .listed(&[clock.clone(), voice.clone(), fx.clone(), bad.clone()]);
        let mut input = InputState::default();
        let mut sim = Vec::new();
        s.session_events(
            vec![SessionEvent::PackReady {
                listing: clock,
                pack: load("arena-clock"),
                cached: false,
            }],
            0,
            0,
            &mut sim,
        );
        s.update(&mut input);
        assert!(pack_lines(&s).is_empty(), "three still fetching");
        s.session_events(
            vec![
                SessionEvent::PackReady {
                    listing: voice,
                    pack: load("voice-menu"),
                    cached: true,
                },
                SessionEvent::PackReady {
                    listing: fx,
                    pack: load("name-fx"),
                    cached: true,
                },
                SessionEvent::PackFailed {
                    listing: bad,
                    reason: "its hash didn't match".into(),
                },
            ],
            0,
            0,
            &mut sim,
        );
        s.update(&mut input);
        assert_eq!(
            pack_lines(&s),
            vec![
                "Pack example.broken is off: its hash didn't match".to_string(),
                "Packs loaded (2, 1 off).".to_string(),
            ]
        );
    }

    /// An example pack, and the zone's listing of it.
    fn zone_pack(
        dir: &str,
        id: &str,
        idx: u16,
    ) -> (oss_proto::ext::AckPack, Box<oss_session::pack::Pack>) {
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let pack = oss_session::pack::load_local(&examples.join(dir)).expect("example pack");
        let listing = oss_proto::ext::AckPack {
            pack_idx: idx,
            required: false,
            signature: None,
            pack: oss_proto::ext::PackEntry {
                id: id.into(),
                version: [1, 0, 0],
                sha256: [idx as u8; 32],
            },
        };
        (listing, Box::new(pack))
    }

    /// #621: a saved pick whose pack the zone now serves as a plain pack
    /// starts that pack as a plain one, with the whole API, and the HUD
    /// menu names no style.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_saved_pick_that_is_no_longer_a_style_starts_as_a_plain_pack() {
        use oss_session::SessionEvent;
        let id = "example.arena-clock";
        let (listing, pack) = zone_pack("arena-clock", id, 1);
        assert!(!pack.manifest.hud_style);
        let mut s = super::Sandbox::for_test();
        s.pack_list
            .prefs
            .styles
            .insert("zone.example:5000".into(), id.into());
        s.pack_list.new_zone(Some("zone.example:5000"));
        s.pack_list.listed(std::slice::from_ref(&listing));
        let mut sim = Vec::new();
        s.session_events(
            vec![SessionEvent::PackReady {
                listing,
                pack,
                cached: true,
            }],
            0,
            0,
            &mut sim,
        );
        assert_eq!(s.test_starts, [id]);
        assert!(s.pack_host.is_running(id));
        assert!(!s.pack_host.runs_as_style(id), "the whole API");
        assert_eq!(s.hud_style_name(), None);
    }

    /// #621: a `--pack` style queued to start on the first frame doesn't
    /// start if the zone connected before then has another pick, and starts
    /// once, not twice, if the pick turns it on again before that frame.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_queued_local_style_follows_the_pick_before_the_first_frame() {
        use crate::game::input::InputState;
        let id = "example.arena-clock";
        let queued = || {
            let (_, mut pack) = zone_pack("arena-clock", id, 1);
            pack.manifest.hud_style = true;
            let mut s = super::Sandbox::for_test();
            s.pack_list.prefs.styles.insert("offline".into(), id.into());
            assert!(s.pack_list.local(&pack, super::super::LOCAL_PACK_IDX));
            s.pack_pending.push((*pack).clone());
            s.packs.push(*pack);
            let choices = s.pack_list.new_zone(Some("zone.example:5000"));
            s.apply_switches(choices);
            assert_eq!(
                s.pack_list.rows[0].state,
                State::Style,
                "not this zone's pick"
            );
            s
        };
        let mut s = queued();
        s.update(&mut InputState::default());
        assert!(s.test_starts.is_empty(), "never started");
        assert!(!s.pack_host.is_running(id));

        let mut s = queued();
        let choices = s.pack_list.new_zone(None);
        s.apply_switches(choices);
        assert_eq!(s.test_starts, [id], "the pick again");
        s.update(&mut InputState::default());
        assert_eq!(s.test_starts, [id], "started once");
        assert!(s.pack_host.runs_as_style(id));
    }

    /// #621: a zone style's ship sheets and banners are never decoded; the
    /// same pack as a plain one has both.
    #[test]
    fn a_styles_ship_sheets_and_banners_are_not_decoded() {
        use oss_session::SessionEvent;
        let mut strip = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut strip, 12, 8);
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_palette((0..=255u8).flat_map(|i| [i, i, i]).collect::<Vec<u8>>());
            enc.write_header()
                .unwrap()
                .write_image_data(&[7u8; 96])
                .unwrap();
        }
        let ready = |hud_style: bool| {
            let (listing, mut pack) = zone_pack("big-ship", "example.big-ship", 1);
            pack.manifest.hud_style = hud_style;
            pack.manifest.cosmetic = true;
            pack.files.insert("assets/star.png".into(), strip.clone());
            pack.manifest.banners = vec![oss_session::banner_pack::BannerDecl {
                id: Some(1),
                key: Some("star".into()),
                name: Some("Star".into()),
                frames: Some("assets/star.png".into()),
                hold: Some(10),
            }];
            let mut s = super::Sandbox::for_test();
            s.pack_list.listed(std::slice::from_ref(&listing));
            let mut sim = Vec::new();
            s.session_events(
                vec![SessionEvent::PackReady {
                    listing,
                    pack,
                    cached: true,
                }],
                0,
                0,
                &mut sim,
            );
            s
        };
        let plain = ready(false);
        assert!(!plain.pack_sheets.is_empty(), "a plain pack's ship sheet");
        assert!(!plain.pack_banners.is_empty(), "a plain pack's banner");
        let style = ready(true);
        assert!(style.pack_sheets.is_empty());
        assert!(style.pack_banners.is_empty());
    }

    /// #522: a zone's HUD style doesn't start until the player picks it
    /// with the HUD menu's S, which starts it as the style and keeps the
    /// pick for the zone; S again steps to none and stops it. A zone with
    /// no style says so.
    #[cfg(feature = "scripts")]
    #[test]
    fn the_hud_menus_s_picks_the_zones_style_and_none() {
        use crate::game::input::Stroke;
        use crate::game::pack_list::State;
        use oss_session::SessionEvent;
        use winit::keyboard::KeyCode;
        let said = |s: &super::Sandbox, text: &str| {
            s.chat.lines(200, 100).iter().any(|l| l.text.contains(text))
        };
        let press_s = |s: &mut super::Sandbox| {
            s.hud_edit_input(&[Stroke::press(KeyCode::KeyS)], false);
        };

        let mut s = super::Sandbox::for_test();
        s.open_hud_menu();
        press_s(&mut s);
        assert!(said(
            &s,
            "This zone offers no HUD style, and you have none of your own."
        ));

        let id = "example.arena-clock";
        let (listing, mut pack) = zone_pack("arena-clock", id, 1);
        pack.manifest.hud_style = true;
        let mut s = super::Sandbox::for_test();
        s.pack_list.new_zone(Some("zone.example:5000"));
        s.pack_list.listed(std::slice::from_ref(&listing));
        let mut sim = Vec::new();
        s.session_events(
            vec![SessionEvent::PackReady {
                listing,
                pack,
                cached: true,
            }],
            0,
            0,
            &mut sim,
        );
        assert_eq!(s.pack_list.rows[0].state, State::Style);
        assert!(s.test_starts.is_empty(), "not picked, not started");
        assert_eq!(s.hud_style_name(), None);

        s.open_hud_menu();
        press_s(&mut s);
        assert_eq!(s.test_starts, [id]);
        assert!(s.pack_host.is_running(id));
        assert_eq!(s.pack_list.picked_style(), Some(id));
        assert_eq!(s.pack_list.prefs.styles["zone.example:5000"], id);
        let name = s.pack_list.rows[0].name.clone();
        assert_eq!(s.hud_style_name().as_deref(), Some(name.as_str()));
        assert!(said(&s, &format!("HUD style: {name}.")));

        assert!(s.pack_host.runs_as_style(id));

        // Back in the zone later, the kept pick starts the style as the
        // style when it arrives.
        let (listing, mut pack) = zone_pack("arena-clock", id, 1);
        pack.manifest.hud_style = true;
        let mut again = super::Sandbox::for_test();
        again.pack_list.prefs = s.pack_list.prefs.clone();
        again.pack_list.new_zone(Some("zone.example:5000"));
        again.pack_list.listed(std::slice::from_ref(&listing));
        again.session_events(
            vec![SessionEvent::PackReady {
                listing,
                pack,
                cached: true,
            }],
            0,
            0,
            &mut sim,
        );
        assert_eq!(again.test_starts, [id]);
        assert!(again.pack_host.runs_as_style(id));

        press_s(&mut s);
        assert!(!s.pack_host.is_running(id));
        assert_eq!(s.pack_list.rows[0].state, State::Style);
        assert_eq!(s.pack_list.picked_style(), None);
        assert!(said(&s, "HUD style: none."));
    }

    /// "Zone scripts" set in the settings while a zone pack runs: Off stops
    /// its script and says so, leaving the pack loaded; All starts it again.
    #[cfg(feature = "scripts")]
    #[test]
    fn the_zone_scripts_setting_stops_and_restarts_zone_scripts() {
        use crate::config::ZoneScripts;
        use crate::game::pack_list::State;
        use oss_session::SessionEvent;
        let id = "example.arena-clock";
        let (clock, clock_pack) = zone_pack("arena-clock", id, 1);
        let mut s = super::Sandbox::for_test();
        s.pack_list.listed(std::slice::from_ref(&clock));
        let mut sim = Vec::new();
        s.session_events(
            vec![SessionEvent::PackReady {
                listing: clock,
                pack: clock_pack,
                cached: false,
            }],
            0,
            0,
            &mut sim,
        );
        assert!(s.pack_host.is_running(id));

        let mut c = s.cosmetics;
        c.zone_scripts = ZoneScripts::Off;
        s.set_cosmetics(c);
        assert!(!s.pack_host.is_running(id));
        assert_eq!(s.pack_list.rows[0].state, State::ScriptsHeld);
        assert!(
            s.packs.iter().any(|p| p.manifest.pack_id == id),
            "still loaded"
        );
        assert!(
            shown(&s)
                .iter()
                .any(|l| l.starts_with("Zone scripts: Off.")),
            "{:?}",
            shown(&s)
        );

        c.zone_scripts = ZoneScripts::All;
        s.set_cosmetics(c);
        assert!(s.pack_host.is_running(id));
        assert_eq!(s.pack_list.rows[0].state, State::On);
    }

    /// One settings save that changes "Show cosmetics" and "Zone scripts"
    /// together never starts a script either of them holds back: turning
    /// cosmetics on while picking Off leaves a cosmetic zone pack's script
    /// held, and turning them off while picking All leaves it held too.
    #[cfg(feature = "scripts")]
    #[test]
    fn one_save_of_both_settings_never_starts_a_held_script() {
        use crate::config::ZoneScripts;
        use crate::game::pack_list::State;
        use oss_session::SessionEvent;
        let id = "foundation.name-fx";
        for (from, to) in [
            ((true, ZoneScripts::All), (false, ZoneScripts::Off)),
            ((true, ZoneScripts::All), (false, ZoneScripts::Signed)),
            ((false, ZoneScripts::Off), (true, ZoneScripts::All)),
        ] {
            let (fx, fx_pack) = zone_pack("name-fx", id, 1);
            assert!(fx_pack.manifest.cosmetic && fx_pack.entry.is_some());
            let mut s = super::Sandbox::for_test();
            let mut c = s.cosmetics;
            (c.hidden, c.zone_scripts) = from;
            s.set_cosmetics(c);
            s.pack_list.listed(std::slice::from_ref(&fx));
            let mut sim = Vec::new();
            s.session_events(
                vec![SessionEvent::PackReady {
                    listing: fx,
                    pack: fx_pack,
                    cached: true,
                }],
                0,
                0,
                &mut sim,
            );
            assert!(s.test_starts.is_empty(), "{from:?}: held from the start");

            (c.hidden, c.zone_scripts) = to;
            s.set_cosmetics(c);
            assert!(
                s.test_starts.is_empty(),
                "{from:?} -> {to:?}: the script never started"
            );
            assert!(!s.pack_host.is_running(id));
            let want = if to.0 {
                State::Held
            } else {
                State::ScriptsHeld
            };
            assert_eq!(s.pack_list.rows[0].state, want, "{from:?} -> {to:?}");

            // And both allowing it again starts it, once.
            (c.hidden, c.zone_scripts) = (false, ZoneScripts::All);
            s.set_cosmetics(c);
            assert_eq!(s.test_starts, vec![id.to_string()]);
            assert!(s.pack_host.is_running(id));
        }
    }

    /// A pack whose script "Zone scripts" holds back can still be turned
    /// off in the Packs menu, which drops its art too, and turned on again,
    /// back to art only; its script does not start.
    #[test]
    fn a_pack_with_its_script_held_can_be_switched_off_and_on() {
        use crate::config::ZoneScripts;
        use crate::game::pack_list::State;
        use oss_session::SessionEvent;
        let id = "example.arena-clock";
        let (clock, clock_pack) = zone_pack("arena-clock", id, 1);
        let mut s = super::Sandbox::for_test();
        let mut c = s.cosmetics;
        c.zone_scripts = ZoneScripts::Off;
        s.set_cosmetics(c);
        s.pack_list.listed(std::slice::from_ref(&clock));
        let mut sim = Vec::new();
        s.session_events(
            vec![SessionEvent::PackReady {
                listing: clock,
                pack: clock_pack,
                cached: true,
            }],
            0,
            0,
            &mut sim,
        );
        assert_eq!(s.pack_list.rows[0].state, State::ScriptsHeld);
        s.pack_list.selected = 0;

        let off = s
            .pack_list
            .toggle_selected()
            .expect("a held pack switches off");
        s.pack_choice(off);
        assert_eq!(s.pack_list.rows[0].state, State::Off);
        assert!(s.pack_list.is_off(id));
        assert!(s.pack_list.prefs.off.contains(id), "saved");

        assert_eq!(s.pack_list.toggle_selected(), None, "nothing to start");
        assert_eq!(s.pack_list.rows[0].state, State::ScriptsHeld);
        assert!(!s.pack_list.prefs.off.contains(id));
        assert!(s.test_starts.is_empty());
    }

    /// "Zone scripts" holding back a zone's scripts says where to turn them
    /// on, once per zone, after the "Packs loaded" line: not again for packs
    /// the zone adds later, but again in the next zone.
    #[test]
    fn the_held_scripts_notice_comes_once_per_zone() {
        use crate::config::ZoneScripts;
        use crate::game::input::InputState;
        use oss_proto::ext::{Capabilities, Grant};
        use oss_session::SessionEvent;
        const NOTICE: &str = "This zone's own scripts are off: settings";
        let grant = || Grant {
            ext_protocol: 1,
            caps: Capabilities::default(),
            max_frame: 1200,
        };
        let notices = |s: &super::Sandbox| shown(s).iter().filter(|l| *l == NOTICE).count();
        let mut s = super::Sandbox::for_test();
        let mut c = s.cosmetics;
        c.zone_scripts = ZoneScripts::Off;
        s.set_cosmetics(c);
        let mut input = InputState::default();
        let mut sim = Vec::new();
        let mut arrive = |s: &mut super::Sandbox, zone: bool, dir: &str, id: &str, idx: u16| {
            let (listing, pack) = zone_pack(dir, id, idx);
            let first = if zone {
                SessionEvent::ExtGranted {
                    grant: grant(),
                    packs: vec![listing.clone()],
                }
            } else {
                SessionEvent::PacksAdded {
                    packs: vec![listing.clone()],
                }
            };
            s.session_events(
                vec![
                    first,
                    SessionEvent::PackReady {
                        listing,
                        pack,
                        cached: true,
                    },
                ],
                0,
                0,
                &mut sim,
            );
            s.update(&mut input);
        };

        arrive(&mut s, true, "arena-clock", "example.arena-clock", 1);
        let lines = shown(&s);
        let loaded = lines.iter().position(|l| l == "Packs loaded (0, 1 off).");
        let notice = lines.iter().position(|l| l == NOTICE);
        assert!(
            loaded.is_some() && notice > loaded,
            "the notice follows the Packs loaded line: {lines:?}"
        );
        assert_eq!(notices(&s), 1);

        arrive(&mut s, false, "voice-menu", "example.voice-menu", 2);
        assert_eq!(
            notices(&s),
            1,
            "not again in the same zone: {:?}",
            shown(&s)
        );

        arrive(&mut s, true, "arena-clock", "example.arena-clock", 1);
        assert_eq!(notices(&s), 2, "again in the next zone: {:?}", shown(&s));
    }

    /// #409 review: a pack the zone never sends doesn't hold the line back
    /// for good. After the wait the line is written for what came, and the
    /// straggler gets its own red line, once.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_pack_that_never_arrives_does_not_hold_the_line_back() {
        use crate::game::input::InputState;
        use oss_session::SessionEvent;
        let (clock, clock_pack) = zone_pack("arena-clock", "example.arena-clock", 1);
        let (stuck, _) = zone_pack("voice-menu", "example.voice-menu", 2);
        let mut s = super::Sandbox::for_test();
        s.pack_list.listed(&[clock.clone(), stuck]);
        s.pack_batch.since = Some(s.clock);
        let mut input = InputState::default();
        let mut sim = Vec::new();
        s.session_events(
            vec![SessionEvent::PackReady {
                listing: clock,
                pack: clock_pack,
                cached: false,
            }],
            0,
            0,
            &mut sim,
        );
        s.update(&mut input);
        assert!(pack_lines(&s).is_empty(), "still waiting for the other");
        s.clock += super::super::PACK_BATCH_WAIT_S + 1.0;
        s.update(&mut input);
        s.update(&mut input);
        assert_eq!(
            pack_lines(&s),
            vec![
                "Pack example.voice-menu is still downloading; it starts when it arrives."
                    .to_string(),
                "Packs loaded (1).".to_string(),
            ]
        );
    }

    /// #409 review: a pack whose script is missing has its red line and
    /// isn't counted as loaded.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_pack_whose_script_is_missing_is_not_counted() {
        use crate::game::input::InputState;
        use oss_session::SessionEvent;
        let (good, good_pack) = zone_pack("arena-clock", "example.arena-clock", 1);
        let (bad, mut bad_pack) = zone_pack("voice-menu", "example.voice-menu", 2);
        let entry = bad_pack.entry.clone().expect("the example has a script");
        bad_pack.files.remove(&entry);
        let mut s = super::Sandbox::for_test();
        s.pack_list.listed(&[good.clone(), bad.clone()]);
        let mut input = InputState::default();
        let mut sim = Vec::new();
        s.session_events(
            vec![
                SessionEvent::PackReady {
                    listing: good,
                    pack: good_pack,
                    cached: false,
                },
                SessionEvent::PackReady {
                    listing: bad,
                    pack: bad_pack,
                    cached: false,
                },
            ],
            0,
            0,
            &mut sim,
        );
        s.update(&mut input);
        let lines = pack_lines(&s);
        assert!(lines.iter().any(|l| l.contains("is missing")), "{lines:?}");
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.starts_with("Packs loaded"))
                .collect::<Vec<_>>(),
            vec!["Packs loaded (1)."]
        );
    }

    /// #580: offline, the personal-packs folder's packs run; one that fails
    /// its checks is listed as failed, other files are left alone, and the
    /// Packs menu turns a personal pack off and on.
    #[cfg(feature = "scripts")]
    #[test]
    fn the_personal_packs_folder_runs_offline_and_the_menu_switches_its_packs() {
        use crate::game::input::InputState;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("arena-clock.zip"), folder.join("clock.zip")).unwrap();
        std::fs::write(folder.join("broken.zip"), b"not a zip").unwrap();
        std::fs::write(folder.join("notes.txt"), b"mine").unwrap();

        let mut s = super::Sandbox::for_test();
        s.load_personal_packs(&folder);
        let mut input = InputState::default();
        s.update(&mut input);
        assert!(s.pack_host.is_running("example.arena-clock"));
        let names: Vec<_> = s
            .pack_list
            .rows
            .iter()
            .map(|r| (r.entry.clone(), r.state_word()))
            .collect();
        assert_eq!(
            names,
            vec![
                (Some("broken.zip".to_string()), "failed"),
                (Some("clock.zip".to_string()), "on"),
            ]
        );
        assert!(super::menu_lines(&s.pack_list).contains(&super::Line::Heading(super::PERSONAL)));

        // The menu turns it off, and on again.
        s.pack_list.selected = 1;
        let choice = s.pack_list.toggle_selected().unwrap();
        s.pack_choice(choice);
        assert!(!s.pack_host.is_running("example.arena-clock"));
        let choice = s.pack_list.toggle_selected().unwrap();
        s.pack_choice(choice);
        assert!(s.pack_host.is_running("example.arena-clock"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #628: in a browser the player's packs are a store, read as the
    /// folder is: byte order of the names, a pack sharing an id with an
    /// earlier one held back, a damaged one listed as failed, other blobs
    /// left alone, the zone's grant followed, and the store read again
    /// when the Packs menu opens.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_store_of_personal_packs_reads_as_the_folder_does() {
        use std::sync::Arc;

        use crate::game::input::InputState;
        use oss_proto::ext::{Capabilities, Grant, personal_scope};
        use oss_session::SessionEvent;
        use oss_session::store::{BlobStore, MemoryStore};
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let clock = std::fs::read(examples.join("arena-clock.zip")).unwrap();
        let id = "example.arena-clock";
        let store = Arc::new(MemoryStore::new());
        // "B-clock.ZIP" comes before "clock.zip" only in byte order, so it
        // is the one of the two that runs.
        store.insert("clock.zip", clock.clone(), 1);
        store.insert("B-clock.ZIP", clock.clone(), 1);
        store.insert("broken.zip", b"not a zip".to_vec(), 1);
        store.insert("notes.txt", b"mine".to_vec(), 1);
        let rows = |s: &super::Sandbox| -> Vec<(Option<String>, &'static str)> {
            s.pack_list
                .rows
                .iter()
                .map(|r| (r.entry.clone(), r.state_word()))
                .collect()
        };

        let mut s = super::Sandbox::for_test();
        s.load_personal_store(store.clone());
        let mut input = InputState::default();
        s.update(&mut input);
        assert!(s.pack_host.is_running(id));
        assert_eq!(
            rows(&s),
            vec![
                (Some("B-clock.ZIP".to_string()), "on"),
                (Some("broken.zip".to_string()), "failed"),
                (Some("clock.zip".to_string()), "off here"),
            ]
        );
        assert!(super::menu_lines(&s.pack_list).contains(&super::Line::Heading(super::PERSONAL)));
        assert_eq!(
            super::personal_heading(
                s.personal_dir.as_deref(),
                s.pack_list.personal_grant_text(),
                200
            ),
            "Your packs: offline, all may run",
            "no folder to name"
        );

        // Opening the menu reads the store again: the first is taken out,
        // so the other runs, and a pack added since starts.
        store.remove("B-clock.ZIP").unwrap();
        store
            .write(
                "fx.zip",
                &std::fs::read(examples.join("name-fx.zip")).unwrap(),
            )
            .unwrap();
        s.open_packs();
        assert_eq!(
            rows(&s),
            vec![
                (Some("broken.zip".to_string()), "failed"),
                (Some("clock.zip".to_string()), "on"),
                (Some("fx.zip".to_string()), "on"),
            ]
        );
        assert!(s.pack_host.is_running(id));
        assert!(s.pack_host.is_running("foundation.name-fx"));

        // In a session they wait for the zone's grant, as the folder's do.
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        let mut net = crate::game::online::Online::detached(session);
        net.set_server("a.example:5000");
        let mut s = super::Sandbox::for_test();
        s.net = Some(net);
        s.load_personal_store(store.clone());
        s.update(&mut input);
        assert!(!s.pack_host.is_running(id), "no CAPS_ACK yet");
        s.session_events(
            vec![SessionEvent::ExtGranted {
                grant: Grant {
                    ext_protocol: 1,
                    caps: Capabilities {
                        personal_packs: vec![personal_scope::ALL],
                        ..Capabilities::default()
                    },
                    max_frame: 1200,
                },
                packs: Vec::new(),
            }],
            0,
            0,
            &mut Vec::new(),
        );
        assert!(s.pack_host.is_running(id), "granted all");
    }

    /// #636 review: the grant wiring in a session. The folder's pack waits
    /// for the zone's CAPS_ACK, runs under its `all` grant with that zone's
    /// saved data, stops for a pack the zone adds under its id, and a
    /// redirect to a zone with no grant stops it.
    #[cfg(feature = "scripts")]
    #[test]
    fn in_a_session_personal_packs_follow_the_grant_and_the_zones_packs() {
        use crate::game::input::InputState;
        use oss_proto::ext::{Capabilities, Grant, personal_scope};
        use oss_session::SessionEvent;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-grant-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("arena-clock.zip"), folder.join("clock.zip")).unwrap();
        let id = "example.arena-clock";
        let grant = |scope: Vec<u8>| Grant {
            ext_protocol: 1,
            caps: Capabilities {
                personal_packs: scope,
                ..Capabilities::default()
            },
            max_frame: 1200,
        };
        let online = |server: &str| {
            let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
            let mut net = crate::game::online::Online::detached(session);
            net.set_server(server);
            net
        };
        let mut sim = Vec::new();
        let mut input = InputState::default();

        let mut s = super::Sandbox::for_test();
        s.net = Some(online("a.example:5000"));
        s.load_personal_packs(&folder);
        s.update(&mut input);
        assert!(!s.pack_host.is_running(id), "no CAPS_ACK yet");
        assert_eq!(s.pack_list.personal_grant_text(), "this zone allows none");

        s.session_events(
            vec![SessionEvent::ExtGranted {
                grant: grant(vec![personal_scope::ALL]),
                packs: Vec::new(),
            }],
            0,
            0,
            &mut sim,
        );
        assert!(s.pack_host.is_running(id), "granted all");
        assert_eq!(
            s.pack_host.zone(),
            "a.example:5000",
            "this zone's saved data"
        );
        assert_eq!(s.pack_list.personal_grant_text(), "this zone allows all");

        let (listing, _) = zone_pack("arena-clock", id, 1);
        s.session_events(
            vec![SessionEvent::PacksAdded {
                packs: vec![listing],
            }],
            0,
            0,
            &mut sim,
        );
        assert!(!s.pack_host.is_running(id), "the zone's pack has the id");

        // Granted again in a fresh session, then redirected to a zone that
        // sends no CAPS_ACK: the pack stops.
        let mut s = super::Sandbox::for_test();
        s.net = Some(online("a.example:5000"));
        s.load_personal_packs(&folder);
        s.session_events(
            vec![SessionEvent::ExtGranted {
                grant: grant(vec![personal_scope::ALL]),
                packs: Vec::new(),
            }],
            0,
            0,
            &mut sim,
        );
        assert!(s.pack_host.is_running(id));
        s.net.as_mut().unwrap().set_server("b.example:5000");
        s.session_events(vec![SessionEvent::EnteredArena { pid: 1 }], 0, 0, &mut sim);
        assert!(!s.pack_host.is_running(id), "no grant in the new zone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Sandbox in a session at `a.example:5000` whose folder holds
    /// `examples/arena-clock.zip` as `clock.zip`, and the folder's path, to
    /// remove after.
    #[cfg(feature = "scripts")]
    fn granted_with_clock(tag: &str) -> (super::Sandbox, std::path::PathBuf) {
        use oss_proto::ext::{Capabilities, Grant, personal_scope};
        use oss_session::SessionEvent;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("arena-clock.zip"), folder.join("clock.zip")).unwrap();
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        let mut net = crate::game::online::Online::detached(session);
        net.set_server("a.example:5000");
        let mut s = super::Sandbox::for_test();
        s.net = Some(net);
        s.load_personal_packs(&folder);
        let (listing, _) = zone_pack("arena-clock", "example.arena-clock", 1);
        s.session_events(
            vec![SessionEvent::ExtGranted {
                grant: Grant {
                    ext_protocol: 1,
                    caps: Capabilities {
                        personal_packs: vec![personal_scope::ALL],
                        ..Capabilities::default()
                    },
                    max_frame: 1200,
                },
                packs: vec![listing],
            }],
            0,
            0,
            &mut Vec::new(),
        );
        (s, dir)
    }

    /// #636 review: K, M and D on a personal row that is off here, while the
    /// zone's pack with its id runs, leave the zone's pack alone: K doesn't
    /// start the personal copy in its place, and M and D (which go by pack
    /// id) do nothing and say why.
    #[cfg(feature = "scripts")]
    #[test]
    fn keys_on_an_off_personal_row_leave_the_zones_pack_of_that_id_alone() {
        use oss_session::SessionEvent;
        use oss_session::personal::Off;
        let id = "example.arena-clock";
        let (mut s, dir) = granted_with_clock("off-keys");
        let (listing, pack) = zone_pack("arena-clock", id, 1);
        s.session_events(
            vec![SessionEvent::PackReady {
                listing,
                pack,
                cached: true,
            }],
            0,
            0,
            &mut Vec::new(),
        );
        assert!(s.pack_host.is_running(id), "the zone's pack runs");
        let row = s
            .pack_list
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some("clock.zip"))
            .unwrap();
        assert_eq!(s.pack_list.rows[row].state, State::NotHere(Off::ZonePack));
        s.test_starts.clear();

        s.pack_list.selected = row;
        let choice = s.pack_list.letter_key_selected().unwrap();
        s.pack_choice(choice);
        assert!(s.pack_host.is_running(id), "the zone's pack runs on");
        assert!(
            s.pack_host.is_running_on(id, 1),
            "as the zone's pack, not the personal copy"
        );
        assert_eq!(s.pack_list.rows[row].state, State::NotHere(Off::ZonePack));

        assert_eq!(s.by_id_or_say(|l| l.mute_selected()), None);
        assert!(!s.pack_list.prefs.muted.contains(id), "not muted");
        assert!(
            shown(&s).iter().any(|l| l
                == "Your pack clock.zip isn't running here: M and D work on it while it runs.")
        );
        assert_eq!(s.by_id_or_say(|l| l.clear_data()), None);
        assert_eq!(s.by_id_or_say(|l| l.clear_data()), None, "never armed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #636 review: a zone pack that fails keeps no personal pack off, at
    /// once, through the session's own event.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_zone_pack_that_fails_lets_the_personal_pack_with_its_id_run() {
        use oss_session::SessionEvent;
        let id = "example.arena-clock";
        let (mut s, dir) = granted_with_clock("failed");
        assert!(
            !s.pack_host.is_running(id),
            "the zone lists a pack with its id"
        );
        let (listing, _) = zone_pack("arena-clock", id, 1);
        s.session_events(
            vec![SessionEvent::PackFailed {
                listing,
                reason: "it didn't download".into(),
            }],
            0,
            0,
            &mut Vec::new(),
        );
        assert!(s.pack_host.is_running(id), "the personal copy runs now");
        assert_eq!(
            s.pack_list.running_personal(id).as_deref(),
            Some("clock.zip")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #636 review: a personal copy of the zone's HUD style, read from the
    /// folder before the zone lists its packs and off here (no grant), doesn't
    /// stand in for the zone's style in the HUD menu.
    #[cfg(feature = "scripts")]
    #[test]
    fn the_hud_menu_reports_the_zones_style_not_a_personal_copy() {
        use crate::game::input::Stroke;
        use oss_proto::ext::{Capabilities, Grant};
        use oss_session::SessionEvent;
        use winit::keyboard::KeyCode;
        let id = "foundation.compact-hud";
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-style-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("compact-hud.zip"), folder.join("hud.zip")).unwrap();
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        let mut net = crate::game::online::Online::detached(session);
        net.set_server("zone.example:5000");
        let mut s = super::Sandbox::for_test();
        s.net = Some(net);
        s.load_personal_packs(&folder);
        let (listing, mut pack) = zone_pack("compact-hud", id, 1);
        pack.manifest.name = "Zone HUD".into();
        s.session_events(
            vec![
                SessionEvent::ExtGranted {
                    grant: Grant {
                        ext_protocol: 1,
                        caps: Capabilities::default(),
                        max_frame: 1200,
                    },
                    packs: vec![listing.clone()],
                },
                SessionEvent::PackReady {
                    listing,
                    pack,
                    cached: true,
                },
            ],
            0,
            0,
            &mut Vec::new(),
        );
        assert!(
            s.pack_list.rows[0].entry.is_some(),
            "the copy's row comes first"
        );

        s.open_hud_menu();
        s.hud_edit_input(&[Stroke::press(KeyCode::KeyS)], false);
        assert!(s.pack_host.is_running_on(id, 1), "the zone's style runs");
        assert!(
            shown(&s).iter().any(|l| l == "HUD style: Zone HUD."),
            "no word of the copy's reason: {:?}",
            shown(&s)
        );
        assert_eq!(s.hud_style_name().as_deref(), Some("Zone HUD"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #636 review: the folder is read again as the Packs menu opens: a pack
    /// put in starts, one taken out stops, an unchanged one isn't started
    /// twice. The heading names the folder and the grant; L opens a
    /// personal pack's Look page.
    #[cfg(feature = "scripts")]
    #[test]
    fn opening_the_packs_menu_reads_the_folder_again() {
        use crate::game::input::InputState;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dir = std::env::temp_dir().join(format!("oss-personal-reread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(examples.join("arena-clock.zip"), folder.join("clock.zip")).unwrap();
        let mut input = InputState::default();

        let mut s = super::Sandbox::for_test();
        s.load_personal_packs(&folder);
        s.update(&mut input);
        assert_eq!(s.test_starts, ["example.arena-clock"]);

        std::fs::copy(examples.join("name-fx.zip"), folder.join("fx.zip")).unwrap();
        s.open_packs();
        assert_eq!(
            s.test_starts,
            ["example.arena-clock", "foundation.name-fx"],
            "the new pack starts; the clock isn't started again"
        );
        assert!(s.pack_host.is_running("foundation.name-fx"));

        let heading = super::personal_heading(
            s.personal_dir.as_deref(),
            s.pack_list.personal_grant_text(),
            200,
        );
        assert_eq!(
            heading,
            format!("Your packs in {}: offline, all may run", folder.display())
        );
        let short = super::personal_heading(Some(&folder), "this zone allows all", 50);
        assert_eq!(short.chars().count(), 50);
        assert!(
            short.starts_with("Your packs in ...")
                && short.ends_with("packs: this zone allows all")
        );

        // L on the clock's row opens its Look page.
        s.pack_list.selected = s
            .pack_list
            .rows
            .iter()
            .position(|r| r.entry.as_deref() == Some("clock.zip"))
            .unwrap();
        s.open_look();
        assert_eq!(
            s.pack_list.look.as_ref().map(|p| p.pack_id.as_str()),
            Some("example.arena-clock")
        );
        s.pack_list.look = None;

        // K starts it again from the folder, under its new letter-key choice.
        let choice = s.pack_list.letter_key_selected().unwrap();
        s.pack_choice(choice);
        assert!(s.pack_host.is_running("example.arena-clock"));
        assert_eq!(
            s.test_starts
                .iter()
                .filter(|id| *id == "example.arena-clock")
                .count(),
            2,
            "started again by K"
        );

        std::fs::remove_file(folder.join("clock.zip")).unwrap();
        s.open_packs();
        assert!(!s.pack_host.is_running("example.arena-clock"), "taken out");
        assert!(
            !s.pack_list
                .rows
                .iter()
                .any(|r| r.entry.as_deref() == Some("clock.zip"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Show cosmetics" off stops a running cosmetic pack (`examples/name-fx`)
    /// and leaves another (`examples/arena-clock`) running; on starts it again.
    #[cfg(feature = "scripts")]
    #[test]
    fn show_cosmetics_stops_and_restarts_cosmetic_packs() {
        use crate::game::input::InputState;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut s = super::Sandbox::for_test();
        s.load_local_pack(&examples.join("name-fx"));
        s.load_local_pack(&examples.join("arena-clock"));
        let mut input = InputState::default();
        s.update(&mut input);
        let running = |s: &super::Sandbox, id: &str| s.pack_host.is_running(id);
        assert!(running(&s, "foundation.name-fx"));
        assert!(running(&s, "example.arena-clock"));

        let mut c = s.cosmetics;
        c.hidden = true;
        s.set_cosmetics(c);
        assert!(!running(&s, "foundation.name-fx"), "held back");
        assert!(running(&s, "example.arena-clock"), "not cosmetic");
        let row = s
            .pack_list
            .rows
            .iter()
            .find(|r| r.pack_id == "foundation.name-fx")
            .unwrap();
        assert_eq!(row.state, State::Held);

        c.hidden = false;
        s.set_cosmetics(c);
        assert!(running(&s, "foundation.name-fx"), "running again");
        assert!(running(&s, "example.arena-clock"));
    }

    /// #381: L opens the picked pack's Look page. Its keys set and clear the
    /// player's overrides, which the pack's script sees, R twice puts the
    /// zone's look back, and Esc goes back to the list.
    #[cfg(feature = "scripts")]
    #[test]
    fn the_look_page_changes_and_resets_a_packs_look() {
        use crate::game::input::{InputState, Stroke};
        use oss_session::look::Toml;
        use winit::keyboard::KeyCode;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut s = super::Sandbox::for_test();
        s.load_local_pack(&examples.join("npc-hud"));
        let mut input = InputState::default();
        s.update(&mut input);
        let id = "foundation.npc-hud";
        assert!(s.pack_host.is_running(id));
        s.open_packs();
        let keys = |s: &mut super::Sandbox, k: &[KeyCode]| {
            let strokes: Vec<Stroke> = k.iter().map(|k| Stroke::press(*k)).collect();
            s.packs_panel_input(&strokes);
        };
        keys(&mut s, &[KeyCode::KeyL]);
        let page = s.pack_list.look.clone().expect("the page is open");
        let items = s.look_items(&page);
        let shown: Vec<&str> = items.iter().map(|i| i.setting.key.as_str()).collect();
        assert_eq!(
            shown[..5],
            ["hostile", "neutral", "friendly", "elite", "numbers"]
        );
        assert!(items.iter().all(|i| i.setting.player && !i.mine));

        // The first colour steps on; Down four times and Left turns the
        // damage numbers off.
        keys(&mut s, &[KeyCode::ArrowRight]);
        keys(&mut s, &[KeyCode::ArrowDown; 4]);
        keys(&mut s, &[KeyCode::ArrowLeft]);
        let o = s.pack_host.look_overrides(id);
        assert!(matches!(o.0.get("hostile"), Some(Toml::Str(_))), "{o:?}");
        assert_eq!(o.0.get("numbers"), Some(&Toml::Bool(false)));
        let items = s.look_items(&s.pack_list.look.clone().unwrap());
        assert!(items[0].mine && items[4].mine && !items[1].mine);
        assert!(s.pack_host.is_running(id), "the pack took the change");

        // Del clears the picked one; R twice clears the rest.
        keys(&mut s, &[KeyCode::Delete]);
        assert_eq!(s.pack_host.look_overrides(id).0.len(), 1);
        keys(&mut s, &[KeyCode::KeyR]);
        assert_eq!(s.pack_host.look_overrides(id).0.len(), 1, "asks first");
        keys(&mut s, &[KeyCode::KeyR]);
        assert!(s.pack_host.look_overrides(id).0.is_empty());

        keys(&mut s, &[KeyCode::Escape]);
        assert!(s.pack_list.look.is_none());
        assert!(s.pack_list.open, "back to the list, not closed");
    }

    /// #441: O on the list opens the Console page with what packs printed
    /// and raised, E keeps the errors only, and Esc goes back to the list.
    #[test]
    fn the_console_page_shows_prints_and_errors() {
        use crate::game::input::Stroke;
        use winit::keyboard::KeyCode;
        let mut s = super::Sandbox::for_test();
        s.pack_host
            .console_error("Race HUD", "its files could not be read");
        s.open_packs();
        let keys = |s: &mut super::Sandbox, k: &[KeyCode]| {
            let strokes: Vec<Stroke> = k.iter().map(|k| Stroke::press(*k)).collect();
            s.packs_panel_input(&strokes);
        };
        keys(&mut s, &[KeyCode::KeyO]);
        let page = s.pack_list.console.clone().expect("the page is open");
        let lines = s.pack_host.console_lines();
        let (shown, ..) = page.shown(&lines, 640.0, 480.0);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].tag, "[Race HUD] ");
        assert_eq!(shown[0].text, "its files could not be read");

        keys(&mut s, &[KeyCode::KeyE]);
        assert!(s.pack_list.console.as_ref().unwrap().errors_only);
        keys(&mut s, &[KeyCode::Escape]);
        assert!(s.pack_list.console.is_none());
        assert!(s.pack_list.open, "back to the list, not closed");
    }

    /// #428: a long version is cut to its column, so the state word after
    /// it stays where the other rows have theirs.
    #[test]
    fn a_long_version_is_cut_to_its_column() {
        let mut long = row("example.long", "Long", false, State::On);
        long.version = "1.2.3-beta.4+build.567".into();
        let short = row("example.short", "Short", false, State::On);
        let a = row_line(&long, false, 8);
        let b = row_line(&short, false, 8);
        assert_eq!(a.chars().count(), b.chars().count(), "{a:?} / {b:?}");
        assert!(a.contains("1.2.3-bet "), "{a:?}");
    }

    /// #428: in a narrow window the name column gives way, so a row and its
    /// longest state word end before the scroll markers.
    #[test]
    fn a_narrow_window_narrows_the_name_column() {
        let mut list = PackList::default();
        list.rows = vec![row(
            "example.long",
            "A pack with a very long name indeed",
            false,
            State::Fetching,
        )];
        // Wide: the name gets its usual 28 at most.
        assert_eq!(name_width(&list, 120), 28);
        // 640 pixels wide: 73 columns before the markers, 69 for a row.
        let room = row_room(640.0);
        assert_eq!(room, 69);
        let w = name_width(&list, room);
        assert!(w + ROW_FIXED + STATE_W <= room, "{w}");
        let line = row_line(&list.rows[0], true, w);
        assert!(line.chars().count() + "fetching".len() <= room);
        // Narrower still: shrinks, but never below one character.
        let w = name_width(&list, 30);
        assert_eq!(w + ROW_FIXED + STATE_W, 30);
        assert_eq!(name_width(&list, 10), 1);
    }

    /// #428: a row, the longest state word included, ends four columns
    /// before the ^ and v markers, at any width.
    #[test]
    fn rows_end_four_columns_before_the_markers() {
        for view_w in [320.0, 480.0, 640.0, 800.0, 1920.0] {
            let end = 16.0 + row_room(view_w) as f32 * 8.0;
            assert_eq!(end + MARKER_GAP as f32 * 8.0, marker_x(view_w), "{view_w}");
        }
    }

    /// #428, #443: the key line the panel draws at 640 wide is whole and
    /// names D and C.
    #[test]
    fn the_key_line_fits_640_wide() {
        let list = PackList::default();
        let [_, _, (_, keys)] = foot_lines(&list, None, foot_width(640.0));
        assert_eq!(keys, FOOT_KEYS, "whole, not cut");
        assert!(
            keys.contains("D clear data")
                && keys.contains("C clear cache")
                && keys.contains("L look"),
            "{keys}"
        );
    }

    /// #441: the title names the Console page's key, whole at 640 wide.
    #[test]
    fn the_title_names_the_console_key() {
        assert!(TITLE.contains("O console"));
        assert!(TITLE.chars().count() <= foot_width(640.0));
    }

    /// `HUD_POLICY` through a real session: the zone grants `hud_layout`
    /// and sends the arena's policy.
    #[cfg(feature = "scripts")]
    mod hud_policy {
        use oss_proto::ext::{self, Capabilities, CapsAck, Frame, HudPolicy, Message, Via};
        use oss_proto::s2c::{EnteringArena, LoginResponse, PlayerId};
        use oss_proto::{C2SPacket, Packet};
        use oss_session::SessionEvent;

        use super::super::Sandbox;
        use super::zone_pack;
        use crate::game::pack_list::State;

        /// A zone that logs the player in and grants `hud_layout`, and the
        /// `personal_packs` scopes in `personal`.
        struct Zone {
            server: oss_net::Server<u8>,
            personal: Vec<u8>,
            /// Grants `hud_layout` (so it sends arena policies); true unless
            /// a test says otherwise.
            hud_layout: bool,
        }

        impl Zone {
            fn new() -> Self {
                let mut server = oss_net::Server::new(oss_net::Config::server());
                server.add_acceptor(Box::new(oss_net::VieAcceptor::default()));
                Zone {
                    server,
                    personal: Vec::new(),
                    hud_layout: true,
                }
            }

            fn send(&mut self, packet: &impl Packet) {
                let mut out = Vec::new();
                packet.encode(&mut out);
                self.server.send(&0, &out, true);
            }

            fn policy(&mut self, pack_slots: u16, personal_styles: bool) {
                let frame = Frame::control(Message::HudPolicy(HudPolicy {
                    version: 0,
                    pack_slots,
                    personal_styles,
                }))
                .encode(Via::DATAGRAM)
                .unwrap();
                self.server.send(&0, &frame, true);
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
                                hud_layout: self.hud_layout,
                                personal_packs: self.personal.clone(),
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

        /// The game's own handling of what the session reports.
        fn events(s: &mut Sandbox) {
            let session = &mut s.net.as_mut().unwrap().session;
            let events: Vec<_> = std::iter::from_fn(|| session.poll_event()).collect();
            let mut sim = Vec::new();
            s.session_events(events, 0, 0, &mut sim);
        }

        /// The arena's `HUD_POLICY` is the zone's rule for the packs' HUD
        /// slots while the player is in that arena; the next arena has none
        /// until its own comes. A style the zone offers runs as the style
        /// whatever the policy says about personal styles.
        #[test]
        fn the_arenas_policy_rules_the_slots_and_never_the_zones_style() {
            let mut zone = Zone::new();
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
            events(&mut s);
            assert_eq!(s.hud_state().pack_slots, None, "no arena yet");
            zone.send(&PlayerId {
                pid: 3,
                arena: None,
            });
            // Packs off the radar, and no personal styles here.
            zone.policy(0x03bf, false);
            pump(&mut s, &mut zone, &mut now, 500);
            events(&mut s);
            assert_eq!(s.hud_state().pack_slots, Some(0x03bf));

            let id = "example.arena-clock";
            // Picked for this zone before, as the HUD menu keeps it.
            assert!(s.pack_list.pick_style(Some(id.into())).is_empty());
            let (listing, mut pack) = zone_pack("arena-clock", id, 1);
            pack.manifest.hud_style = true;
            s.pack_list.listed(std::slice::from_ref(&listing));
            let mut sim = Vec::new();
            s.session_events(
                vec![SessionEvent::PackReady {
                    listing,
                    pack,
                    cached: true,
                }],
                0,
                0,
                &mut sim,
            );
            assert_eq!(s.pack_list.rows[0].state, State::On);
            assert!(s.pack_host.runs_as_style(id), "the zone's style runs");

            zone.send(&PlayerId {
                pid: 3,
                arena: None,
            });
            pump(&mut s, &mut zone, &mut now, 500);
            events(&mut s);
            assert_eq!(s.hud_state().pack_slots, None, "a new arena, no rule yet");
            assert!(s.pack_host.runs_as_style(id), "still the style");
        }

        /// #672: the player's own style, picked for this zone, starts as the
        /// style once the zone grants personal packs and the player is in an
        /// arena that allows it, never in one whose policy disallows personal
        /// styles (the first arena too), and starts again in the next arena,
        /// which sends no policy. The zone sends each arena's policy after
        /// `EnteringArena`, as oss-server does.
        #[test]
        fn a_personal_style_follows_the_arenas_policy() {
            use crate::game::input::InputState;
            let (mut s, mut zone, mut now, dir) = personal_style_zone("policy", true);
            let id = "foundation.compact-hud";
            s.update(&mut InputState::default());
            // S before the first arena: the style waits for its rules.
            s.open_hud_menu();
            s.hud_edit_input(
                &[crate::game::input::Stroke::press(
                    winit::keyboard::KeyCode::KeyS,
                )],
                false,
            );
            assert_eq!(s.pack_list.style_pick(), Some("personal:mine.zip"));
            assert!(!s.pack_host.is_running(id), "not in an arena yet");
            let waiting = "HUD style: Compact HUD (yours), waiting for this arena's rules.";
            assert!(
                s.chat.lines(2000, 100).iter().any(|l| l.text == waiting),
                "S says it waits"
            );

            let mut input = InputState::default();
            let warned = |s: &Sandbox| {
                s.chat
                    .lines(2000, 100)
                    .iter()
                    .filter(|l| l.text.contains("doesn't allow your own HUD style"))
                    .count()
            };
            // An arena, in the server's order: `PlayerId`, `EnteringArena`,
            // then (in a later frame) its policy, or none and the wait runs
            // out. Returns whether the style ran before the policy came.
            let mut arena =
                |s: &mut Sandbox, zone: &mut Zone, now: &mut u64, policy: Option<bool>| {
                    zone.send(&PlayerId {
                        pid: 3,
                        arena: None,
                    });
                    pump(s, zone, now, 200);
                    events(s);
                    s.update(&mut input);
                    let mut early = s.pack_host.is_running(id);
                    zone.send(&EnteringArena {});
                    pump(s, zone, now, 300);
                    events(s);
                    s.update(&mut input);
                    early |= s.pack_host.is_running(id);
                    match policy {
                        Some(allowed) => {
                            zone.policy(0x03bf, allowed);
                            pump(s, zone, now, 200);
                            events(s);
                        }
                        None => s.clock += Sandbox::PERSONAL_STYLE_WAIT_S,
                    }
                    s.update(&mut input);
                    early
                };
            // The first arena disallows personal styles: it never starts, and
            // the player is told.
            let early = arena(&mut s, &mut zone, &mut now, Some(false));
            assert!(!early, "not started before the first arena's policy");
            assert!(!s.pack_host.is_running(id), "the first arena keeps it off");
            assert_eq!(warned(&s), 1, "told of the saved pick kept off");
            // An arena that sends no policy: once the wait runs out, it runs,
            // as the style.
            let early = arena(&mut s, &mut zone, &mut now, None);
            assert!(!early, "it waits for a policy first");
            assert!(s.pack_host.runs_as_style(id), "no policy here: it runs");
            assert_eq!(s.hud_style_name().as_deref(), Some("Compact HUD (yours)"));
            // An arena that disallows personal styles stops it, once.
            arena(&mut s, &mut zone, &mut now, Some(false));
            assert!(!s.pack_host.is_running(id), "this arena keeps it off");
            assert_eq!(warned(&s), 2);
            // On to another that disallows them: never started on the way,
            // and no second warning.
            let early = arena(&mut s, &mut zone, &mut now, Some(false));
            assert!(!early, "not started before the arena's policy");
            assert!(!s.pack_host.is_running(id));
            assert_eq!(warned(&s), 2, "no second warning");
            // The next arena sends no policy: it starts again.
            arena(&mut s, &mut zone, &mut now, None);
            assert!(s.pack_host.runs_as_style(id), "no policy here: it runs");
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// A sandbox online with the `compact-hud` example as the player's
        /// own pack, logged in to a zone that grants personal HUD styles
        /// (and `hud_layout` if `hud_layout`), with no arena yet.
        fn personal_style_zone(
            name: &str,
            hud_layout: bool,
        ) -> (Sandbox, Zone, u64, std::path::PathBuf) {
            let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
            let dir = std::env::temp_dir()
                .join(format!("oss-personal-style-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::copy(examples.join("compact-hud.zip"), dir.join("mine.zip")).unwrap();
            let id = "foundation.compact-hud";
            let mut zone = Zone::new();
            zone.personal = vec![ext::personal_scope::HUD_STYLE];
            zone.hud_layout = hud_layout;
            let mut now = 0;
            let mut s = Sandbox::for_test();
            let cfg = oss_session::SessionConfig {
                name: "tester".into(),
                ..Default::default()
            };
            // The game offers both scopes ([`crate::game::online`]).
            let mut cfg = cfg;
            if let Some(caps) = cfg.extensions.as_mut() {
                caps.personal_packs =
                    vec![ext::personal_scope::ALL, ext::personal_scope::HUD_STYLE];
            }
            let mut net =
                crate::game::online::Online::detached(oss_session::Session::new(cfg, 0, 1));
            net.set_server("a.example:5000");
            s.net = Some(net);
            s.load_personal_packs(&dir);
            assert!(!s.pack_host.is_running(id), "no grant yet");
            pump(&mut s, &mut zone, &mut now, 2_000);
            events(&mut s);
            assert!(!s.pack_host.is_running(id), "granted, not picked");
            (s, zone, now, dir)
        }

        /// #701 review: a wait started in an arena the zone moved the player
        /// to (the session still playing) doesn't carry over a map change.
        /// While the new map comes, the player isn't in the arena, and the
        /// wait starts again once they are, so a style the last arena kept
        /// off doesn't start before this arena's policy however long the map
        /// took.
        #[test]
        fn a_wait_doesnt_carry_over_a_map_change() {
            use crate::game::input::InputState;
            use oss_proto::FixedStr;
            use oss_proto::s2c::MapFilename;
            let (mut s, mut zone, mut now, dir) = personal_style_zone("map-change", true);
            let id = "foundation.compact-hud";
            assert!(
                s.pack_list
                    .pick_style(Some("personal:mine.zip".into()))
                    .is_empty()
            );
            let mut input = InputState::default();
            let mut step = |s: &mut Sandbox, zone: &mut Zone, now: &mut u64| {
                pump(s, zone, now, 200);
                events(s);
                s.update(&mut input);
            };
            let playing = |s: &Sandbox| {
                s.net.as_ref().unwrap().session.state() == oss_session::State::Playing
            };
            // The first arena keeps it off.
            zone.send(&PlayerId {
                pid: 3,
                arena: None,
            });
            zone.send(&EnteringArena {});
            step(&mut s, &mut zone, &mut now);
            zone.policy(0x03bf, false);
            step(&mut s, &mut zone, &mut now);
            assert!(playing(&s));
            assert!(!s.pack_host.is_running(id), "the first arena keeps it off");

            // The zone moves the player: still playing, so the wait starts.
            zone.send(&PlayerId {
                pid: 3,
                arena: None,
            });
            step(&mut s, &mut zone, &mut now);
            assert!(playing(&s), "a move the zone made");
            assert!(s.personal_style_wait.is_some(), "waiting for the policy");
            // A new map takes the session out of playing, for longer than the
            // wait.
            zone.send(&MapFilename::Single {
                name: FixedStr::new(b"arena.lvl"),
                checksum: oss_proto::checksum::crc32(&[]),
            });
            step(&mut s, &mut zone, &mut now);
            assert!(!playing(&s), "waiting for the map");
            s.clock += 2.0 * Sandbox::PERSONAL_STYLE_WAIT_S;
            s.update(&mut InputState::default());
            assert!(!s.pack_host.is_running(id));
            // The map is in: the player is in the arena, and the style waits
            // for its policy afresh.
            assert!(s.net.as_mut().unwrap().session.use_cached_map(&[]));
            zone.send(&EnteringArena {});
            step(&mut s, &mut zone, &mut now);
            assert!(playing(&s), "in the arena");
            assert!(
                !s.pack_host.is_running(id),
                "not started before this arena's policy"
            );
            zone.policy(0x03bf, false);
            step(&mut s, &mut zone, &mut now);
            assert!(!s.pack_host.is_running(id), "this arena keeps it off too");
            assert!(s.personal_style_warned);

            // A new zone (its grant): picks are per zone, so a kept-off pick
            // there is told afresh.
            s.session_events(
                vec![oss_session::SessionEvent::ExtGranted {
                    grant: oss_proto::ext::Grant {
                        ext_protocol: 1,
                        caps: Capabilities::default(),
                        max_frame: 1200,
                    },
                    packs: Vec::new(),
                }],
                0,
                0,
                &mut Vec::new(),
            );
            assert!(!s.personal_style_warned, "told afresh in a new zone");
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// #701: a zone that grants personal packs but not `hud_layout`
        /// sends no policy, so a picked personal style starts as soon as the
        /// player is in an arena, with no wait.
        #[test]
        fn without_hud_layout_a_personal_style_starts_at_once() {
            use crate::game::input::InputState;
            let (mut s, mut zone, mut now, dir) = personal_style_zone("no-layout", false);
            let id = "foundation.compact-hud";
            assert!(
                s.pack_list
                    .pick_style(Some("personal:mine.zip".into()))
                    .is_empty()
            );
            let mut input = InputState::default();
            s.update(&mut input);
            assert!(!s.pack_host.is_running(id), "no arena yet");
            zone.send(&PlayerId {
                pid: 3,
                arena: None,
            });
            pump(&mut s, &mut zone, &mut now, 200);
            events(&mut s);
            s.update(&mut input);
            assert!(s.pack_host.runs_as_style(id), "no policy comes: it runs");
            assert!(!s.personal_style_waiting);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
