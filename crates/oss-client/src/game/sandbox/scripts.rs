//! What the game gives pack scripts: what they may see, their keys and
//! clicks, their drawing, and carrying out what they ask for.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use web_time::Instant;

use oss_sandbox::Layer;
use oss_sandbox::client::{
    BallSeen, ChatKind, Command, FlagSeen, GameEvent, Listed, Player, Scores, Screen,
};
use oss_session::chat_type;
use oss_sim::fixed::{ENERGY_SCALE, VEL_SCALE};
use oss_sim::toggle;

use super::{HEARING_RANGE, Sandbox};
use crate::game::balls::BallState;
use crate::game::flags::NEUTRAL;
use crate::game::input::{Action, InputState, Stroke, binding_name, key_name};
use crate::game::packs::{self, Request, View};
use crate::game::preview;
use crate::game::view::Canvas;
use crate::game::{hud, statbox};
use crate::gfx::Renderer;

/// The `pack_idx` a pack loaded with `--pack` sends on. The zone never lists
/// a pack on it, so its sends go nowhere; it is for trying a pack out.
pub(super) const LOCAL_PACK_IDX: u16 = 0xFFFE;

/// How often `--pack-watch` looks at the packs' files.
const WATCH_EVERY: Duration = Duration::from_millis(500);

/// Ticks (of 10 ms) the `"pair"` scene's second ship faces each of its 40
/// directions: a quarter second, a full turn in 10.
const PAIR_TICKS_PER_STEP: u32 = 25;

/// What a pack path looks like on disk without reading it: how many files,
/// their total size and the newest change. A change to any file changes it.
type Stamp = (u64, u64, Option<SystemTime>);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_dir() {
        return Some((1, meta.len(), meta.modified().ok()));
    }
    let (mut files, mut bytes, mut newest) = (0u64, 0u64, None);
    let mut dirs = vec![path.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                dirs.push(entry.path());
                continue;
            }
            files += 1;
            bytes += meta.len();
            newest = newest.max(meta.modified().ok());
        }
    }
    Some((files, bytes, newest))
}

/// One `--pack` path under `--pack-watch`.
struct Watched {
    path: PathBuf,
    stamp: Option<Stamp>,
    /// A change seen at the last look, waiting for the files to settle (an
    /// editor may write a file in several steps).
    pending: Option<Option<Stamp>>,
    /// The content hash of the version running, to skip a save that changed
    /// nothing.
    hash: Option<[u8; 32]>,
}

/// `--pack-watch`: reloads `--pack` packs when their files change, without
/// reconnecting.
pub(in crate::game) struct PackWatch {
    paths: Vec<Watched>,
    next: Instant,
}

impl Default for PackWatch {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            next: Instant::now() + WATCH_EVERY,
        }
    }
}

impl PackWatch {
    /// Watches `path`, whose current version is `loaded` (`None` if it did
    /// not load).
    pub(super) fn add(&mut self, path: &Path, loaded: Option<&oss_session::pack::Pack>) {
        self.paths.push(Watched {
            path: path.to_path_buf(),
            stamp: stamp(path),
            pending: None,
            hash: loaded.map(|p| p.content_hash),
        });
    }

    /// The paths whose files changed and have settled since the last look.
    fn changed(&mut self, now: Instant) -> Vec<PathBuf> {
        if now < self.next {
            return Vec::new();
        }
        self.next = now + WATCH_EVERY;
        let mut changed = Vec::new();
        for w in &mut self.paths {
            let s = stamp(&w.path);
            if s == w.stamp {
                w.pending = None;
            } else if w.pending != Some(s) {
                w.pending = Some(s);
            } else {
                w.stamp = s;
                w.pending = None;
                changed.push(w.path.clone());
            }
        }
        changed
    }
}

impl Sandbox {
    /// `--pack-watch`: from now on, `--pack` packs reload when their files
    /// change. Call before loading them.
    pub fn watch_packs(&mut self) {
        self.pack_watch.get_or_insert_with(PackWatch::default);
        // The pack's author is at work: what scripts print is drawn at the
        // top as it comes, as errors are (#441).
        self.pack_host.show_prints(true);
    }

    /// Reloads watched packs whose files changed.
    pub(super) fn poll_pack_watch(&mut self) {
        let Some(w) = self.pack_watch.as_mut() else {
            return;
        };
        for path in w.changed(Instant::now()) {
            self.reload_local_pack(&path);
        }
    }

    /// Loads `path` again and swaps it in for the running version. If it does
    /// not load, or its script fails, the running version stays and the
    /// error goes to the console.
    fn reload_local_pack(&mut self, path: &Path) {
        let pack = match oss_session::pack::load_local(path) {
            Ok(pack) => pack,
            Err(e) => {
                let text = format!("{e} The previous version keeps running.");
                self.pack_host
                    .console_error(&path.display().to_string(), &text);
                return;
            }
        };
        let Some(w) = self
            .pack_watch
            .as_mut()
            .and_then(|w| w.paths.iter_mut().find(|w| w.path == path))
        else {
            return;
        };
        if w.hash == Some(pack.content_hash) {
            return;
        }
        w.hash = Some(pack.content_hash);
        self.swap_in_pack(pack, false);
    }

    /// Swaps `pack` in for the running version of the same pack id, or
    /// starts it if there is none. A `quiet` reload that succeeds tells the
    /// packs' console nothing.
    fn swap_in_pack(&mut self, pack: oss_session::pack::Pack, quiet: bool) {
        let id = pack.manifest.pack_id.clone();
        match self.packs.iter_mut().find(|p| p.manifest.pack_id == id) {
            Some(old) => *old = pack.clone(),
            None => {
                self.packs.push(pack.clone());
                // New here (a previewed pack, or a watched one that failed to
                // load until now): it gets its `--pack` row, and in a zone a
                // personal pack running under its id stops, both as for a
                // `--pack` loaded at start-up.
                self.pack_list.local(&pack, LOCAL_PACK_IDX);
                let stops = self.pack_list.settle_personal();
                self.apply_switches(stops);
            }
        }
        // A pack that becomes, or stops being, a HUD style isn't reloaded:
        // it starts afresh with the API it now gets, or waits for the
        // player's pick (lua-client-api "HUD styles").
        let was_style = self.pack_list.zone_row(&id).map(|r| r.hud_style);
        if was_style.is_some_and(|was| was != pack.manifest.hud_style) {
            let out = self.pack_host.stop(&id);
            self.pack_requests(out);
            if self.pack_list.local(&pack, LOCAL_PACK_IDX) {
                self.start_pack(&pack, LOCAL_PACK_IDX);
            }
            return;
        }
        if self.pack_list.is_off(&id) {
            // Turned off in the Packs menu: the new files wait until it is on.
            return;
        }
        // The entry under this id is reloaded in place, on the index it runs
        // on: this `--pack`'s own, or the zone's when the zone serves a pack
        // with this id (its `PackReady` replaced the `--pack` entry, and the
        // zone answers on its own index). Only with no entry, or a personal
        // pack with its id on the control index, does this one start afresh,
        // as a `--pack` loaded at start-up replaces a personal copy.
        if let Some(pack_idx) = self.pack_host.quiet_on(&id)
            && pack_idx != oss_proto::ext::CONTROL
        {
            // One with no script starts again on its index, the zone's
            // included, with a script now or still without.
            self.start_pack(&pack, pack_idx);
        } else if self.pack_host.has(&id) && !self.pack_host.has_on(&id, oss_proto::ext::CONTROL) {
            let before = self.pack_host.generation(&id);
            let out = if quiet {
                self.pack_host.reload_quiet(&pack)
            } else {
                self.pack_host.reload(&pack)
            };
            self.pack_requests(out);
            // A new script that failed leaves the old version running, and
            // its sheets with it.
            if self.pack_host.generation(&id) != before {
                self.preview_sheets(&pack);
            }
            if self.pack_host.any_running(&id) {
                self.pack_list.restarted(&id);
            }
        } else {
            self.start_pack(&pack, LOCAL_PACK_IDX);
        }
    }

    /// Makes this game a browser preview (`start_preview`): it takes packs
    /// and events from [`preview`] every frame and reports what its packs
    /// cost once a second.
    pub fn preview(&mut self) {
        self.preview = Some(Instant::now());
    }

    /// Runs what the preview's page queued, and reports stats when due.
    pub(super) fn poll_preview(&mut self) {
        let Some(last) = self.preview else { return };
        self.run_preview(preview::take());
        self.keep_pair();
        if last.elapsed() >= Duration::from_secs(1) {
            self.preview = Some(Instant::now());
            let stats = self.pack_host.take_stats();
            preview::report(&preview::json(&stats));
        }
    }

    /// Carries out what the preview's page asked for, in order.
    fn run_preview(&mut self, commands: Vec<preview::Command>) {
        for command in commands {
            match command {
                preview::Command::Pack(bytes) => self.preview_pack(&bytes, false),
                preview::Command::QuietPack(bytes) => self.preview_pack(&bytes, true),
                preview::Command::Fire(fired) => {
                    let me = self
                        .world
                        .ship_index(self.me_id)
                        .map(|i| self.pack_player(i))
                        .unwrap_or_else(|| Player {
                            pid: Some(self.me_id as i64),
                            name: self.own_name(),
                            ..Player::default()
                        });
                    self.pack_game(preview::event(&fired, me));
                }
                preview::Command::Look(values) => {
                    let report = self.preview_look(&values);
                    preview::report_look(&report);
                }
                preview::Command::Skins(skins) => self.try_skins(skins),
                preview::Command::Pair => self.preview_pair = true,
            }
        }
    }

    /// Skins the preview's page tries (`try_skin`), in place of the last
    /// ones tried: each is a `SHIP_VISUAL` for that player, with the
    /// previewed pack's sheet on the `--pack` index, so it is drawn as a
    /// zone's would be (spec page `ship-visual`, "Drawing a skin"): a sheet
    /// that is not a skin for the ship, or not loaded, is drawn stock. The
    /// player changes to the ship theirs is tried on, and the `"pair"`
    /// scene's second ship to the ship its own is. A reloaded pack keeps
    /// them; they resolve to its new sheets.
    fn try_skins(&mut self, skins: preview::TriedSkins) {
        let visual = |pid: u16, skin: preview::TriedSkin| oss_proto::ext::ShipVisual {
            pid,
            radius_px: 0,
            ship_kind: skin.ship,
            sprite: Some(oss_proto::ext::ShipSprite {
                sprite_id: skin.sheet,
                sheet_pack_idx: LOCAL_PACK_IDX,
            }),
        };
        self.tried_visuals.clear();
        if let Some(skin) = skins.me {
            let me = self.me_id;
            self.tried_visuals.insert(me, visual(me, skin));
            let flying = self.world.ship_index(me).map(|i| self.world.ships[i].kind);
            if self.spectating || flying != Some(skin.ship) {
                // The new ship spawns where the arena puts it: the second
                // ship parks beside it again.
                self.request_ship(skin.ship);
                self.world.remove_ship(preview::PAIR_PID as u16);
            }
        }
        if let Some(skin) = skins.other {
            let pid = preview::PAIR_PID as u16;
            self.tried_visuals.insert(pid, visual(pid, skin));
        }
    }

    /// The `"pair"` scene's second ship: parked in view of the player's
    /// once they fly (and again when a tried skin changes their ship), as
    /// the ship its tried skin is for (a Warbird with
    /// none), on its own freq, and turned a step every quarter second so
    /// each of its frames shows. It has a pid clear of the sandbox's own, as
    /// the preview events' rivals do, but unlike them it is a ship in the
    /// world, so packs see it among the visible players.
    fn keep_pair(&mut self) {
        if !self.preview_pair {
            return;
        }
        let pid = preview::PAIR_PID as u16;
        let kind = self.tried_visuals.get(&pid).map_or(0, |v| v.ship_kind);
        let i = match self.world.ship_index(pid) {
            Some(i) if self.world.ships[i].kind == kind => i,
            found => {
                let at = match found {
                    Some(i) => Some(self.world.ships[i].pos.to_f32()),
                    None => self.pair_spot(),
                };
                let Some((x, y)) = at else { return };
                let i = self.world.add_remote_ship(pid, kind, 1);
                let st = oss_sim::RemoteState {
                    x: x as i32,
                    y: y as i32,
                    x_speed: 0,
                    y_speed: 0,
                    direction: 0,
                    toggles: 0,
                    bounty: 0,
                    energy: None,
                };
                self.world.set_remote_state(i, &st, 0);
                i
            }
        };
        let direction = self.world.tick / PAIR_TICKS_PER_STEP % 40;
        self.world.ships[i].rotation = direction * 1000;
    }

    /// Where the `"pair"` scene's second ship parks: a few ship lengths from
    /// the player's, clear of walls. `None` until the player flies, or with
    /// no clear spot near.
    fn pair_spot(&self) -> Option<(f32, f32)> {
        let me = &self.world.ships[self.world.ship_index(self.me_id)?];
        if self.spectating || !me.is_alive() {
            return None;
        }
        let (x, y) = me.pos.to_f32();
        let clear = |(x, y): (f32, f32)| {
            let (tx, ty) = ((x / 16.0).floor() as i32, (y / 16.0).floor() as i32);
            (-2..=2).all(|dx| (-2..=2).all(|dy| !self.world.map.is_solid(tx + dx, ty + dy)))
        };
        [
            (96.0, 0.0),
            (-96.0, 0.0),
            (0.0, 96.0),
            (0.0, -96.0),
            (64.0, 64.0),
            (-64.0, -64.0),
        ]
        .into_iter()
        .map(|(dx, dy)| (x + dx, y + dy))
        .find(|&at| clear(at))
    }

    /// Look values the preview's page tries (`set_look`): the previewed
    /// packs get them as an arena's `look.` keys, in place of the last ones
    /// tried, so they resolve as the zone's do and `on_look` hears what
    /// changed. A reloaded pack keeps them. Returns the page's report: what
    /// each pack dropped.
    fn preview_look(&mut self, values: &preview::LookValues) -> String {
        let reports: Vec<(String, Vec<String>)> = self
            .packs
            .iter()
            .map(|p| {
                (
                    p.manifest.pack_id.clone(),
                    preview::dropped(&p.look(), values),
                )
            })
            .collect();
        let settings = oss_sandbox::client::PackSettings {
            revision: preview::next_revision(),
            entries: preview::look_entries(values),
            can_configure: false,
        };
        let out = self
            .pack_host
            .settings(Some(LOCAL_PACK_IDX), Some(settings));
        self.pack_requests(out);
        preview::look_json(&reports)
    }

    /// A pack's zip from the preview's page, checked like a downloaded one.
    /// A pack that fails its checks leaves the running version alone. A
    /// `quiet` reload that succeeds tells the packs' console nothing.
    fn preview_pack(&mut self, bytes: &[u8], quiet: bool) {
        use oss_session::pack::{API_VERSION, validate_archive};
        let pack = match validate_archive(bytes, API_VERSION, oss_proto::ext::PROTO) {
            Ok(pack) => pack,
            Err(e) => {
                let text = format!("{e} The previous version keeps running.");
                self.pack_host.console_error("preview", &text);
                return;
            }
        };
        // Skins are tried from the first pack handed over, in whichever
        // version of it runs: its sheets change as it starts or reloads.
        self.preview_sheets_of
            .get_or_insert_with(|| pack.manifest.pack_id.clone());
        let (id, hud_style) = (pack.manifest.pack_id.clone(), pack.manifest.hud_style);
        self.swap_in_pack(pack, quiet);
        // A HUD style is tried as the style, picked for the visit (not
        // saved), so it runs as it would as the player's pick: the HUD part
        // of the API only, its HUD sheets ahead of every other source. The
        // pick comes after the swap, so a style that isn't running yet
        // starts from the files just handed over. One that stops being a
        // style gives the pick back.
        let choices = if hud_style {
            self.pack_list.pick_style_for_visit(id)
        } else {
            self.pack_list.end_style_visit(&id)
        };
        self.apply_switches(choices);
    }

    /// The ship sheets skins are tried from (`try_skin`), called whenever
    /// a version of a pack starts running: the first pack the preview's page
    /// handed over, on the `--pack` index in place of the version that ran
    /// before. Every start counts (a first one, a HUD style switching,
    /// turning it back on in the Packs menu), and so does a reload that
    /// took. A sheet gone from the new version is drawn stock; packs run
    /// beside it bring none, and nothing changes outside a preview. A HUD
    /// style's sheets are never decoded, as a zone's are not.
    pub(super) fn preview_sheets(&mut self, pack: &oss_session::pack::Pack) {
        if self.preview_sheets_of.as_deref() != Some(pack.manifest.pack_id.as_str()) {
            return;
        }
        self.pack_sheets
            .retain(|&(idx, _), _| idx != LOCAL_PACK_IDX);
        self.pack_sheets_changed = true;
        if !pack.manifest.hud_style {
            self.add_pack_sheets(pack, LOCAL_PACK_IDX);
        }
    }

    /// The player is in an arena whose map is in: packs hear
    /// `on_arena_enter`, and `oss.arena_name()` gives its name. Called for
    /// the connection's first arena and after each arena change.
    pub(super) fn packs_enter_arena(&mut self) {
        let out = self
            .pack_host
            .arena(Some(&self.pack_arena_name().unwrap_or_default()));
        self.pack_requests(out);
    }

    /// The arena name packs see: the one the client asked for, `""` for a
    /// public arena (the classic protocol never names it), and `None` offline.
    pub(super) fn pack_arena_name(&self) -> Option<String> {
        let net = self.net.as_ref()?;
        Some(net.session.config().arena.clone().unwrap_or_default())
    }

    /// Carries out what packs asked for.
    pub(super) fn pack_requests(&mut self, requests: Vec<Request>) {
        for r in requests {
            match r {
                Request::Send { pack_idx, payload } => match self.net.as_mut() {
                    Some(n) => {
                        if n.session.send_ext_data(pack_idx, &payload) {
                            n.flush();
                        } else {
                            log::debug!(
                                "pack DATA on {pack_idx}: the zone did not grant that pack"
                            );
                        }
                    }
                    None => log::debug!("pack DATA on {pack_idx}: offline, not sent"),
                },
                Request::Sound {
                    pack,
                    key,
                    data,
                    volume,
                    at,
                    pitch,
                    name,
                    ogg,
                    looped,
                } => {
                    let (mut gain, mut pan) = (volume, 0.0);
                    // Heard only from where the player can see: a pack
                    // cannot place a sound behind them, out of view. With no
                    // screen drawn yet, it plays unplaced.
                    let view = self.pack_host.view();
                    if let (Some(at), Some(view)) = (at, view) {
                        let (x, y) = hold_to_screen(at, view);
                        let (mx, my) = self.camera(0.0);
                        let (dx, dy) = (x - mx, y - my);
                        gain *= (1.0 - (dx * dx + dy * dy).sqrt() / HEARING_RANGE).max(0.0);
                        pan = (dx / 600.0).clamp(-0.8, 0.8);
                    }
                    if let Some(a) = self.audio.as_mut() {
                        a.play_pack(&crate::audio::PackSound {
                            pack: &pack,
                            cache_key: &key,
                            data: &data,
                            gain,
                            pan,
                            pitch,
                            key: name.as_deref(),
                            ogg,
                            looped,
                        });
                    }
                }
                Request::StopSound { pack, name } => {
                    if let Some(a) = self.audio.as_mut() {
                        a.stop_sound(&pack, &name);
                    }
                }
                Request::Music { pack, track, fade } => {
                    if let Some(a) = self.audio.as_mut() {
                        let start = track.map(|t| crate::audio::MusicStart {
                            data: t.data.into(),
                            ogg: t.ogg,
                            volume: t.volume,
                            looped: t.looped,
                            fade: t.fade,
                            crossfade: t.crossfade,
                        });
                        a.music(&pack, start, fade);
                    }
                }
                Request::StopAudio { pack } => {
                    #[cfg(test)]
                    self.test_audio_stops.push(pack.clone());
                    if let Some(a) = self.audio.as_mut() {
                        a.stop_pack(&pack);
                    }
                }
                Request::Message { text, color } => self.message(text, color),
                Request::ChatInput(text) => {
                    // A pack's own `chat_input` ends its capture, so a capture
                    // still held is another pack's. The chat line wins: that
                    // capture ends first (reason `client`, during which the
                    // holder can't call `chat_input`), and this text then
                    // takes the line as any `chat_input` does. The holder
                    // can no longer hand back over it.
                    if self.pack_host.capture_held() {
                        let out = self.pack_host.release_capture();
                        self.pack_requests(out);
                    }
                    self.chat.fill(&text);
                }
                Request::Configure { pack_idx, changes } => {
                    let sent = match self.net.as_mut() {
                        Some(n) => {
                            let r = n.session.configure_pack(pack_idx, &changes);
                            if r.is_ok() {
                                n.flush();
                            }
                            r.map_err(|e| e.name())
                        }
                        None => Err("unavailable"),
                    };
                    if let Err(reason) = sent {
                        log::debug!("pack settings change on {pack_idx} not sent: {reason}");
                        let out = self.pack_host.configured(pack_idx, reason);
                        self.pack_requests(out);
                    }
                }
            }
        }
    }

    /// Keys packs may not bind: every key the player has bound to something
    /// (flying, weapons, chat, menus), macro keys, and every key that types.
    pub(super) fn update_pack_reserved(&mut self, input: &InputState) {
        let mut keys: BTreeSet<String> = packs::always_reserved();
        for action in Action::ALL {
            for b in input.bindings.get(action) {
                keys.insert(key_name(b.key));
            }
        }
        for (b, _) in &self.macros {
            keys.insert(key_name(b.key));
        }
        self.pack_reserved = keys;
        self.hud_edit.reset_key = input
            .bindings
            .get(Action::HudReset)
            .first()
            .map_or_else(String::new, |&b| binding_name(b));
    }

    /// Gives packs the keys that are theirs and returns the rest. While a pack
    /// holds the key capture, the keys that type are its alone. A letter that
    /// is a pack's menu key, with the chat line empty, goes to that pack. A
    /// key a pack bound goes to it; with a pack panel on screen, the menu
    /// closed and the chat line empty, a digit goes to that pack instead of
    /// starting a line.
    pub(super) fn route_pack_keys(&mut self, strokes: Vec<Stroke>) -> Vec<Stroke> {
        // No pack gets a key while the HUD menu or editor is up.
        if !self.pack_host.any() || self.hud_edit.open() {
            return strokes;
        }
        let strokes = self.route_field_keys(strokes);
        let mut kept = Vec::with_capacity(strokes.len());
        // A character kept earlier in this frame reaches the chat line only
        // after this, but the player is writing a message already.
        let mut typed = false;
        for stroke in strokes {
            // A pack holding the key capture takes the keys that type, held
            // repeats included, so none of them reaches the chat line; an
            // editing capture takes Enter, Delete and the arrows too, so they
            // neither send the chat line nor steer (lua-client-api 0.17.0).
            if self.pack_host.capture_held()
                && let Some(key) = stroke.key
                && let name = capture_name(key)
                && self.pack_host.captures(&name)
            {
                if !stroke.repeat {
                    let (_, out) = self.pack_host.captured_key(&name);
                    self.pack_requests(out);
                }
                continue;
            }
            // A key that types and is not captured (Space, a punctuation mark,
            // a character from an IME) means the player is writing a message:
            // the capture ends, the pack may hand what it held to the chat
            // line, and this key goes on after it.
            if self.pack_host.capture_held() && ends_capture_by_typing(&stroke) {
                let out = self.pack_host.release_capture_typing();
                self.pack_requests(out);
                typed = true;
                kept.push(stroke);
                continue;
            }
            let Some(key) = stroke.first_press() else {
                typed |= types(&stroke);
                kept.push(stroke);
                continue;
            };
            let name = key_name(key);
            // Whether the player is writing a message, for each pack that
            // may take the capture in answer to this key.
            self.pack_host
                .set_chat_open(typed || !self.chat.input.is_empty());
            // A letter a pack holds as its menu key, with the chat line empty,
            // opens that pack's menu instead of starting a line.
            if oss_sandbox::client::is_letter_key(&name) && !self.menu && self.chat.input.is_empty()
            {
                let (taken, out) = self.pack_host.menu_key(&name);
                self.pack_requests(out);
                if taken {
                    continue;
                }
            }
            if !self.pack_reserved.contains(&name) {
                let (taken, out) = self.pack_host.key(&name, true);
                self.pack_requests(out);
                if taken {
                    continue;
                }
                // A pack action's key; none fires while one of the client's
                // menus, pages or prompts has the keys (lua-client-api 0.19.0),
                // the arena list among them (its Page Up and Page Down).
                if !self.client_menu_open()
                    && self.link_prompt.is_none()
                    && self.arena_list.is_none()
                {
                    let (taken, out) = self.pack_host.press(&name);
                    self.pack_requests(out);
                    if taken {
                        continue;
                    }
                }
            }
            let digit = name.len() == 1 && name.as_bytes()[0].is_ascii_digit();
            if digit && !self.menu && self.chat.input.is_empty() {
                let (taken, out) = self.pack_host.digit(name.as_bytes()[0] as char);
                self.pack_requests(out);
                if taken {
                    continue;
                }
            }
            typed |= types(&stroke);
            kept.push(stroke);
        }
        kept
    }

    /// While a pack's text field has focus it takes the keys the chat line
    /// takes: what types, Backspace, Enter (submit) and Esc (focus back).
    /// The rest, flying and firing among them, are returned. What is typed
    /// in one frame reaches the pack as one change.
    fn route_field_keys(&mut self, strokes: Vec<Stroke>) -> Vec<Stroke> {
        let (kept, out) = self.pack_host.field_keys(strokes);
        self.pack_requests(out);
        kept
    }

    /// A press at UI `(x, y)` on a pack's widget. Returns whether one took
    /// it; a press elsewhere takes focus from a pack's text field.
    pub(super) fn press_widget(&mut self, x: f32, y: f32) -> bool {
        let (taken, out) = self.pack_host.widget_press(x, y);
        self.pack_requests(out);
        taken
    }

    /// The pointer, each frame: a held window or slider follows it, and a
    /// release drops or folds a window.
    pub fn pointer(&mut self, at: Option<(f32, f32)>, released: bool) {
        self.pointer_at = at;
        // The HUD editor has the pointer while it is up: a part follows it.
        if self.hud_edit.open() {
            self.hud_edit_pointer(at, released);
            return;
        }
        // The banner editor paints as the pointer drags, until let go.
        if let Some(editor) = self.banner_editor.as_mut() {
            if let Some((x, y)) = at {
                editor.pointer_move(x, y);
            }
            if released {
                editor.pointer_up();
            }
        }
        let Some((x, y)) = at else {
            return;
        };
        let out = if released {
            self.pack_host.widget_release(x, y)
        } else {
            self.pack_host.widget_motion(x, y)
        };
        self.pack_requests(out);
    }

    /// The wheel over a pack's list scrolls it. Returns whether one took it.
    /// While a client menu or help page is up the wheel is never a pack's.
    pub fn wheel(&mut self, x: f32, y: f32, lines: f32) -> bool {
        if self.arena_settings.is_some() {
            self.arena_settings_wheel(lines);
            return true;
        }
        if self.banner_editor.is_some() || self.hud_edit.open() {
            // The HUD menu's part rows scroll, a row a notch.
            if lines != 0.0 {
                self.hud_menu_scroll(if lines > 0.0 { -1 } else { 1 });
            }
            return true;
        }
        // With the menu up, the wheel over the log scrolls it, as
        // Ctrl+PgUp/PgDn do (ours; Continuum cannot scroll).
        if self.menu && lines != 0.0 && self.log_spot.is_some_and(|spot| spot.holds(x, y)) {
            self.chat.scroll_by(if lines > 0.0 { 1 } else { -1 });
            return true;
        }
        !self.client_menu_open() && self.pack_host.widget_wheel(x, y, lines)
    }

    /// Whether one of the client's own menus or pages is up: the menu, help,
    /// the pack list, the news, the arena settings, the banner editor, or the
    /// HUD menu or editor. They take the keyboard and the wheel back from packs.
    pub(super) fn client_menu_open(&self) -> bool {
        self.menu
            || self.help_open
            || self.pack_list.open
            || self.news_open
            || self.arena_settings.is_some()
            || self.banner_editor.is_some()
            || self.hud_edit.open()
    }

    /// A click the client took for itself (the arena list, a link) ends a
    /// pack's field's focus, as a click anywhere else does.
    pub(super) fn unfocus_fields(&mut self) {
        let out = self.pack_host.field_escape();
        self.pack_requests(out);
    }

    /// What decides what packs see, from the game as it is now.
    fn pack_scene(&self, me_index: Option<usize>) -> Scene<'_> {
        let view = self.pack_host.view();
        Scene {
            ships: &self.world.ships,
            me_index,
            xradar: self.xradar(),
            spectating: self.spectating,
            view,
            radar: view.and_then(|v| hud::radar_area(self, v.cam, v.hud)),
            flags: &self.flags.flags,
            clock: self.clock,
            flags_hidden: flags_hidden(self.spectating, self.hide_flags(), self.flags_visible()),
            balls: &self.balls,
            tick: self.world.tick,
            ball_rules: &self.ball_rules,
            free_balls_on_radar: self.world.settings.soccer.ball_location,
        }
    }

    /// The players the game shows now, on screen or on the radar (see
    /// [`Scene::ships`]). Each carries API 2's `on_screen`, and for a ship
    /// drawn on screen its facing and the box of the name label drawn under
    /// it.
    fn pack_visible(&self, me_index: Option<usize>) -> Vec<Player> {
        let scene = self.pack_scene(me_index);
        scene
            .ships()
            .into_iter()
            .map(|(i, on_screen)| {
                let s = &self.world.ships[i];
                let mut p = self.pack_player(i);
                p.on_screen = Some(on_screen);
                if on_screen {
                    p.rotation = Some(s.direction() as i64);
                    if let Some(v) = scene.view
                        && let Some(text) = self.player_label(s.id)
                    {
                        let frame =
                            self.ship_frame(s.id, s.kind, s.direction(), self.ship_roll(s.id));
                        let (x, y) = s.pos.to_f32();
                        let anchor = crate::game::view::ship_label_anchor(frame, x, y);
                        p.label = Some(label_box(anchor, text.chars().count(), v));
                    }
                }
                p
            })
            .collect()
    }

    /// API 2's game state: what the client shows of the arena beyond the
    /// ships. `visible` is [`Sandbox::pack_visible`]'s list.
    fn pack_shown(&self, visible: &[Player]) -> packs::Shown {
        let entries = self.statbox_entries();
        let scene = self.pack_scene(self.world.ship_index(self.me_id));
        packs::Shown {
            players: players_listed(self.statbox.view, self.me_id as i16, &entries),
            flags: scene.flags(),
            balls: scene.balls(&|id, kind| self.ship_radius(id, kind), visible),
            // This client draws no scoreboard and no arena timer, so it
            // gives none ("a client that does not show a value gives none").
            scores: Scores::default(),
        }
    }

    /// Gives the packs the map's walls as the player's own collision sees
    /// them now (none while changing arenas: [`packs::Packs::map_loaded`]).
    fn pack_walls(&mut self) {
        let freq = self
            .world
            .ship_index(self.me_id)
            .map_or(0, |i| self.world.ships[i].freq);
        self.pack_host.set_walls_from(&self.world, freq);
    }

    /// What packs may see of a ship: what the game draws of it anyway.
    /// Offline the player's own ship has the name the stat box shows.
    fn pack_player(&self, i: usize) -> Player {
        let ship = &self.world.ships[i];
        let (x, y) = ship.pos.to_f32();
        let name = match self.net.as_ref() {
            Some(n) => n.session.player(ship.id as i16).map(|p| p.name.clone()),
            None if ship.id == self.me_id => self.own_name(),
            None => None,
        };
        Player {
            pid: Some(ship.id as i64),
            name,
            ship: Some(ship.kind as i64),
            freq: Some(ship.freq as i64),
            x: Some(x as f64),
            y: Some(y as f64),
            ..Player::default()
        }
    }

    /// The player's own name as packs see it: the session's, or offline
    /// the one the stat box shows ([`Sandbox::statbox_entries`]), so a
    /// pack's kill feed names the player as the stat box does.
    fn own_name(&self) -> Option<String> {
        match self.net.as_ref() {
            Some(n) => n.session.player(self.me_id as i16).map(|p| p.name.clone()),
            None => self
                .statbox_entries()
                .into_iter()
                .find(|e| e.pid == self.me_id as i16)
                .map(|e| e.name),
        }
    }

    /// A player as a game event names them: who, from the session's list.
    /// The sandbox leaves out the position.
    fn event_player(&self, pid: i16) -> Option<Player> {
        let p = self.net.as_ref()?.session.player(pid)?;
        Some(Player {
            pid: Some(p.pid as i64),
            name: Some(p.name.clone()),
            ship: Some(p.ship as i64),
            freq: Some(p.freq as i64),
            ..Player::default()
        })
    }

    /// A goal the client announced, for API 2 packs' `on_goal`. The
    /// announcement names no scorer.
    pub(super) fn pack_goal(&mut self, freq: i16) {
        self.pack_game(GameEvent::Goal {
            freq: freq as i64,
            pid: None,
        });
    }

    /// A flag game won, as the client announced it, for API 2 packs'
    /// `on_flag_victory`.
    pub(super) fn pack_flag_victory(&mut self, freq: i16, points: i32) {
        self.pack_game(GameEvent::FlagVictory {
            freq: freq as i64,
            points: points as i64,
        });
    }

    fn pack_game(&mut self, ev: GameEvent) {
        if self.pack_host.any() {
            let out = self.pack_host.game(&ev);
            self.pack_requests(out);
        }
    }

    /// A kill the zone told us of, for the packs' `on_kill`.
    pub(super) fn pack_kill(&mut self, killer: i16, killed: i16, bounty: i16, flags: i16) {
        let unknown = |pid: i16| Player {
            pid: Some(pid as i64),
            ..Player::default()
        };
        let killer = self.event_player(killer).unwrap_or_else(|| unknown(killer));
        let killed = self.event_player(killed).unwrap_or_else(|| unknown(killed));
        self.pack_game(GameEvent::Kill {
            killer,
            killed,
            bounty: bounty as i64,
            flags: flags as i64,
        });
    }

    /// A chat message received or sent (`pid` the sender), for the packs'
    /// `on_chat`. The sandbox keeps from them everything but the arena's
    /// open chat.
    pub(super) fn pack_chat(&mut self, kind: u8, pid: i16, text: &str) {
        let kind = chat_kind(kind);
        let from = if kind == ChatKind::Arena {
            None
        } else {
            self.event_player(pid)
        };
        self.pack_game(GameEvent::Chat {
            kind,
            from,
            text: text.to_string(),
        });
    }

    /// The zone's settings for the pack at `pack_idx` arrived: the pack sees
    /// them, and `on_settings` runs.
    pub(super) fn pack_settings(&mut self, pack_idx: u16) {
        let Some(net) = self.net.as_ref() else { return };
        let Some(held) = net.session.pack_settings(pack_idx) else {
            return;
        };
        // The zone's own keys (`feature.layout`) with their values, so a run
        // can tell what reached the pack (the owner walkthrough's `hud` step);
        // a pack's own keys are named only.
        let keys: Vec<String> = held
            .entries
            .iter()
            .map(|(k, v)| {
                if k.starts_with("feature.") {
                    format!("{k}={}", String::from_utf8_lossy(v))
                } else {
                    k.clone()
                }
            })
            .collect();
        log::info!(
            "pack settings for pack_idx {pack_idx}: revision {}, {} key(s): {}",
            held.revision,
            keys.len(),
            keys.join(", ")
        );
        let settings = oss_sandbox::client::PackSettings {
            revision: held.revision,
            entries: held.entries.clone(),
            can_configure: held.can_write,
        };
        let out = self.pack_host.settings(Some(pack_idx), Some(settings));
        self.pack_requests(out);
    }

    /// The zone's command list changed (or arrived from the cache): the
    /// packs see the new one, and `on_commands` runs.
    pub(super) fn pack_commands(&mut self) {
        let Some(net) = self.net.as_ref() else { return };
        let list = net.session.commands().iter().map(pack_command).collect();
        let out = self.pack_host.set_commands(list);
        self.pack_requests(out);
    }

    /// Feeds the packs this frame's state, then runs their ticks and timers.
    pub(super) fn tick_packs(&mut self, dt: f32) {
        // What the zone requires ranks first on the HUD slot board, for a
        // pack with no script too (#606), so this comes before the early
        // return.
        let required = self
            .pack_list
            .rows
            .iter()
            .filter(|r| r.required)
            .map(|r| r.pack_id.clone())
            .collect();
        self.pack_host.set_required(required);
        if !self.pack_host.any() {
            // No tick, but a muted pack with no script still stops playing.
            let out = self.pack_host.take_silenced();
            self.pack_requests(out);
            return;
        }
        let me_index = self.world.ship_index(self.me_id);
        let me = me_index.map(|i| {
            let mut p = self.pack_player(i);
            if self.spectating {
                p.ship = Some(oss_session::SPECTATOR as i64);
            } else {
                // What the player's own screen shows of their ship.
                let ship = &self.world.ships[i];
                let per_second = |v: i32| v as f64 / VEL_SCALE as f64 / 10.0;
                p.vx = Some(per_second(ship.vel.x));
                p.vy = Some(per_second(ship.vel.y));
                p.rotation = Some(ship.direction() as i64);
                p.energy = Some((ship.energy.max(0) / ENERGY_SCALE) as i64);
                p.bounty = Some(ship.bounty as i64);
                p.alive = Some(ship.is_alive());
            }
            // The carried-flags count the HUD shows.
            p.flags = Some(self.carried_flags() as i64);
            p
        });
        let visible = self.pack_visible(me_index);
        let shown = self.pack_shown(&visible);
        // The statbox's selection, when the player moved it, is the packs'
        // too; a selected player no longer shown is no longer selected.
        if let Some(pick) = self.statbox_pick.take() {
            self.select_for_packs(pick.map(i64::from), &visible);
        }
        if let Some(sel) = self.pack_host.selected()
            && !visible.iter().any(|p| p.pid == Some(sel))
        {
            self.select_for_packs(None, &visible);
        }
        self.pack_walls();
        // A pack that reads the command list keeps it current.
        if self.pack_host.wants_commands()
            && let Some(net) = self.net.as_mut()
            && net.session.want_commands()
        {
            net.flush();
        }
        // The client's own menus and dialogs take the keyboard back.
        let client_menu = self.client_menu_open();
        if client_menu && self.pack_host.capture_held() {
            let out = self.pack_host.release_capture();
            self.pack_requests(out);
        }
        if client_menu {
            self.pack_host.drop_focus();
        }
        self.pack_host.set_chat_open(!self.chat.input.is_empty());
        let arena = self.pack_arena_name();
        let out = self.pack_host.tick(
            dt as f64,
            me,
            &visible,
            shown,
            arena.as_deref(),
            &self.pack_reserved,
        );
        self.pack_requests(out);
    }

    /// Runs the packs' draw hooks for `layer` and draws what they drew. On
    /// the HUD layer the console overlay goes on top while it is up. `world`
    /// places the world layer (see [`packs::Packs::render`]).
    pub(super) fn draw_packs(
        &mut self,
        layer: Layer,
        world: &Canvas,
        ui: &Canvas,
        r: &mut Renderer,
    ) {
        if self.pack_host.any() {
            self.pack_host.set_view(View {
                cam: world.cam,
                world: (world.view_w, world.view_h),
                hud: (ui.view_w, ui.view_h),
                zoom: world.scale / ui.scale,
            });
            // The world canvas's camera, and HUD units per world pixel,
            // for `ui.from_world`; the same placing as `world_to`.
            let screen = Screen {
                glyph_width: packs::GLYPH_WIDTH as f64,
                camera_x: world.cam.0 as f64,
                camera_y: world.cam.1 as f64,
                zoom: (world.scale / ui.scale) as f64,
                ..Screen::new(ui.view_w as f64, ui.view_h as f64, ui.scale as f64)
            };
            let out = self.pack_host.draw_hooks(layer, screen);
            self.pack_requests(out);
            self.pack_host.render(layer, world, ui, r);
        }
        if layer == Layer::Hud {
            self.pack_host.render_console(ui, r);
        }
    }

    /// A click on a pack's button. Returns whether one took it.
    pub(super) fn click_pack(&mut self, x: f32, y: f32) -> bool {
        let (taken, out) = self.pack_host.click(x, y);
        self.pack_requests(out);
        taken
    }

    /// A click no button took: it selects the ship drawn there, on screen
    /// or on the radar, or clears the selection (`lua-client-api`
    /// "Selecting a ship"). Only ships packs may see can be picked.
    pub(super) fn click_ship(&mut self, x: f32, y: f32) {
        if !self.pack_host.any() {
            return;
        }
        let Some(view) = self.pack_host.view() else {
            return;
        };
        let me_index = self.world.ship_index(self.me_id);
        let visible = self.pack_visible(me_index);
        let radar = hud::radar_spot(self, view.cam, view.hud);
        let pid = ship_at((x, y), view, radar, &visible);
        self.select_for_packs(pid, &visible);
    }

    /// Gives the packs the client's selection, if it changed. `visible` is
    /// what the game shows now.
    pub(super) fn select_for_packs(&mut self, pid: Option<i64>, visible: &[Player]) {
        if pid == self.pack_host.selected() {
            return;
        }
        let out = self.pack_host.select(pid, visible);
        self.pack_requests(out);
    }
}

/// How close a click must land to a ship's centre on screen, in world
/// pixels: about a ship's half-width.
const PICK_WORLD: f32 = 16.0;
/// How close a click must land to a radar dot, in HUD units.
const PICK_RADAR: f32 = 4.0;

/// The ship a click at HUD position `at` lands on: on the radar while the
/// click is inside it, else on screen; the nearest within reach of its
/// centre. `players` are the ships packs may see, so nothing hidden can be
/// picked.
fn ship_at(
    at: (f32, f32),
    view: View,
    radar: Option<hud::RadarSpot>,
    players: &[Player],
) -> Option<i64> {
    let inside_radar =
        radar.filter(|r| at.0 >= r.x && at.0 < r.x + r.dim && at.1 >= r.y && at.1 < r.y + r.dim);
    let place = |x: f32, y: f32| -> Option<(f32, f32)> {
        match inside_radar {
            Some(r) => {
                let (x0, y0, x1, y1) = r.area;
                if x < x0 || x >= x1 || y < y0 || y >= y1 {
                    return None;
                }
                let per = (x1 - x0) / (r.dim - 1.0).max(1.0);
                Some((r.x + (x - x0) / per, r.y + (y - y0) / per))
            }
            None => Some((
                (x - view.cam.0) * view.zoom + view.hud.0 / 2.0,
                (y - view.cam.1) * view.zoom + view.hud.1 / 2.0,
            )),
        }
    };
    let reach = if inside_radar.is_some() {
        PICK_RADAR
    } else {
        (PICK_WORLD * view.zoom).max(PICK_RADAR)
    };
    players
        .iter()
        .filter_map(|p| {
            let (pid, x, y) = (p.pid?, p.x? as f32, p.y? as f32);
            let (hx, hy) = place(x, y)?;
            let d = (hx - at.0).hypot(hy - at.1);
            (d <= reach).then_some((d, pid))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, pid)| pid)
}

/// Whether a ship at world pixel `pos` is shown: on the screen `view` unless
/// `hidden.0` (cloaked), or inside `radar` unless `hidden.1` (stealthy).
/// What the game knows of a ship, for deciding what packs see of it.
/// `cloaked` and `stealthy` are already false when X-radar shows the ship.
#[derive(Clone, Copy, Debug)]
struct Known {
    /// Centre in world pixels.
    pos: (f32, f32),
    alive: bool,
    /// The player's own ship.
    me: bool,
    /// Hidden on screen.
    cloaked: bool,
    /// Hidden on the radar.
    stealthy: bool,
}

/// Whether the game shows a ship to this player, and where: `Some(true)`
/// drawn on screen, `Some(false)` only as a radar dot, `None` not at all.
/// The player's own ship is on screen unless they spectate. Before the
/// first frame (no `view`) a ship counts as on screen unless cloaked.
fn sighting(
    k: Known,
    view: Option<View>,
    radar: Option<(f32, f32, f32, f32)>,
    spectating: bool,
) -> Option<bool> {
    if !k.alive {
        return None;
    }
    if k.me {
        return (!spectating).then_some(true);
    }
    let Some(view) = view else {
        return (!k.cloaked).then_some(true);
    };
    if !k.cloaked && on_screen(k.pos, view) {
        Some(true)
    } else if !k.stealthy && radar.is_some_and(|r| inside(k.pos, r)) {
        Some(false)
    } else {
        None
    }
}

fn inside(pos: (f32, f32), (x0, y0, x1, y1): (f32, f32, f32, f32)) -> bool {
    pos.0 >= x0 && pos.0 < x1 && pos.1 >= y0 && pos.1 < y1
}

/// Whether world pixel `pos` is on the screen `view` shows.
/// A pack's placed sound, held to the part of the world the screen shows:
/// one off screen is heard at the nearest edge.
fn hold_to_screen(pos: (f32, f32), view: View) -> (f32, f32) {
    let (hw, hh) = (view.world.0 / 2.0, view.world.1 / 2.0);
    (
        pos.0.clamp(view.cam.0 - hw, view.cam.0 + hw),
        pos.1.clamp(view.cam.1 - hh, view.cam.1 + hh),
    )
}

fn on_screen(pos: (f32, f32), view: View) -> bool {
    let (hw, hh) = (view.world.0 / 2.0, view.world.1 / 2.0);
    inside(
        pos,
        (
            view.cam.0 - hw,
            view.cam.1 - hh,
            view.cam.0 + hw,
            view.cam.1 + hh,
        ),
    )
}

/// The box, in HUD units, of a name label of `chars` characters that the
/// world canvas draws from world pixel `anchor` (its 8 × 12 font, at the
/// world's scale).
fn label_box(anchor: (f32, f32), chars: usize, view: View) -> [f64; 4] {
    let x = (anchor.0 - view.cam.0) * view.zoom + view.hud.0 / 2.0;
    let y = (anchor.1 - view.cam.1) * view.zoom + view.hud.1 / 2.0;
    let w = chars as f32 * packs::GLYPH_WIDTH * view.zoom;
    let h = 12.0 * view.zoom;
    [x as f64, y as f64, w as f64, h as f64]
}

/// Whether the client draws no flags now: a spectator in an arena that
/// hides flags from spectators, or flags not shown yet after entering.
/// The world view and packs both go by it.
pub(crate) fn flags_hidden(spectating: bool, hide_from_spectators: bool, shown: bool) -> bool {
    (spectating && hide_from_spectators) || !shown
}

/// `oss.players()`: the stat box's list in its current `view` and order,
/// with only the numbers that view draws; none while the box is hidden.
fn players_listed(view: statbox::View, me: i16, entries: &[statbox::Entry]) -> Vec<Listed> {
    let (kills, deaths, points) = statbox::columns(view);
    statbox::listing(view, me, entries)
        .into_iter()
        .map(|e| Listed {
            pid: e.pid as i64,
            name: e.name.clone(),
            freq: e.freq as i64,
            kills: kills.then_some(e.wins as i64),
            deaths: deaths.then_some(e.losses as i64),
            points: points.then_some(e.points()),
        })
        .collect()
}

/// The game as it is now, for deciding what packs see: the same state the
/// client draws from.
struct Scene<'a> {
    ships: &'a [oss_sim::Ship],
    me_index: Option<usize>,
    xradar: bool,
    spectating: bool,
    view: Option<View>,
    radar: Option<(f32, f32, f32, f32)>,
    flags: &'a [crate::game::flags::Flag],
    clock: f32,
    flags_hidden: bool,
    balls: &'a crate::game::balls::Balls,
    tick: u32,
    ball_rules: &'a crate::game::balls::BallRules,
    free_balls_on_radar: bool,
}

impl Scene<'_> {
    /// The ships the game shows, by index, and whether each is drawn on
    /// screen (`false`: only a radar dot). Cloak hides a ship on screen and
    /// stealth on the radar, unless X-radar shows it.
    fn ships(&self) -> Vec<(usize, bool)> {
        self.ships
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let known = Known {
                    pos: s.pos.to_f32(),
                    alive: s.is_alive(),
                    me: Some(i) == self.me_index,
                    cloaked: !self.xradar && s.is_on(toggle::CLOAK),
                    stealthy: !self.xradar && s.is_on(toggle::STEALTH),
                };
                sighting(known, self.view, self.radar, self.spectating).map(|on| (i, on))
            })
            .collect()
    }

    /// The flags packs see ([`flags_seen`]).
    fn flags(&self) -> Vec<FlagSeen> {
        let flags = self
            .flags
            .iter()
            .enumerate()
            .map(|(id, f)| MapFlag {
                id: id as i64,
                tile: (f.x, f.y),
                owner: f.owner,
                drawn: !self.flags_hidden && f.visible(self.clock),
            })
            .collect::<Vec<_>>();
        flags_seen(&flags, self.view)
    }

    /// The balls packs see ([`balls_seen`]): where the world view draws them,
    /// a carried one in front of its carrier, whoever that is.
    fn balls(&self, radius: &dyn Fn(u16, u8) -> i32, visible: &[Player]) -> Vec<BallSeen> {
        let ship_at = |pid: i16| {
            self.ships
                .iter()
                .find(|sh| sh.id == pid as u16 && sh.is_alive())
                .map(|sh| {
                    let (x, y) = sh.pos.to_f32();
                    (x, y, sh.direction(), radius(sh.id, sh.kind))
                })
        };
        let drawn = self
            .balls
            .visible(self.tick, self.ball_rules, ship_at)
            .into_iter()
            .map(|(id, pos, _)| DrawnBall {
                id: id as i64,
                pos,
                carrier: self
                    .balls
                    .balls
                    .iter()
                    .flatten()
                    .find(|b| b.id == id && b.state == BallState::Carried)
                    .and_then(|b| b.carrier)
                    .map(i64::from),
            })
            .collect::<Vec<_>>();
        balls_seen(
            &drawn,
            self.view,
            self.radar,
            self.free_balls_on_radar,
            visible,
        )
    }
}

/// A flag as the game knows it: `drawn` when it lies on the map and the
/// client draws flags now.
#[derive(Clone, Copy, Debug)]
struct MapFlag {
    id: i64,
    tile: (i32, i32),
    owner: u16,
    drawn: bool,
}

/// The flags packs see: those drawn on screen. (The radar draws no flags,
/// and a carried flag is not on the map.) Before the first frame, none.
fn flags_seen(flags: &[MapFlag], view: Option<View>) -> Vec<FlagSeen> {
    let Some(view) = view else {
        return Vec::new();
    };
    flags
        .iter()
        .filter(|f| f.drawn)
        .map(|f| {
            let (x, y) = (f.tile.0 * 16 + 8, f.tile.1 * 16 + 8);
            (f, (x as f32, y as f32))
        })
        .filter(|(_, pos)| on_screen(*pos, view))
        .map(|(f, (x, y))| FlagSeen {
            id: f.id,
            x: x as f64,
            y: y as f64,
            freq: (f.owner != NEUTRAL).then_some(f.owner as i64),
        })
        .collect()
}

/// A ball as the game draws it: where, and who carries it.
#[derive(Clone, Copy, Debug)]
struct DrawnBall {
    id: i64,
    pos: (f32, f32),
    carrier: Option<i64>,
}

/// The balls packs see. A free ball drawn on screen, or on the radar where
/// the arena shows ball locations. A carried ball only with its carrier in
/// `visible` and on screen (the radar draws no carried balls): its place is
/// the carrier's, so a ball carried by a ship the pack cannot see is not
/// listed at all. Before the first frame, none.
fn balls_seen(
    drawn: &[DrawnBall],
    view: Option<View>,
    radar: Option<(f32, f32, f32, f32)>,
    free_on_radar: bool,
    visible: &[Player],
) -> Vec<BallSeen> {
    let Some(view) = view else {
        return Vec::new();
    };
    drawn
        .iter()
        .filter(|b| match b.carrier {
            Some(pid) => {
                on_screen(b.pos, view)
                    && visible
                        .iter()
                        .any(|p| p.pid == Some(pid) && p.on_screen == Some(true))
            }
            None => {
                on_screen(b.pos, view) || (free_on_radar && radar.is_some_and(|r| inside(b.pos, r)))
            }
        })
        .map(|b| BallSeen {
            id: b.id,
            x: b.pos.0 as f64,
            y: b.pos.1 as f64,
            carrier: b.carrier,
        })
        .collect()
}

/// A chat type as a pack's chat kind. A type the client does not know is
/// treated as private, so it never reaches a pack.
fn chat_kind(kind: u8) -> ChatKind {
    match kind {
        chat_type::ARENA => ChatKind::Arena,
        chat_type::PUBLIC | chat_type::PUBLIC_MACRO => ChatKind::Public,
        chat_type::FREQ => ChatKind::Team,
        chat_type::ENEMY_FREQ => ChatKind::Freq,
        chat_type::REMOTE_PRIVATE => ChatKind::Remote,
        chat_type::CHANNEL => ChatKind::Channel,
        chat_type::WARNING | chat_type::SERVER_ERROR => ChatKind::Moderator,
        _ => ChatKind::Private,
    }
}

/// A zone command as `oss.commands()` gives it.
fn pack_command(c: &oss_session::commands::CommandEntry) -> Command {
    use oss_session::commands::targets;
    Command {
        name: c.name.clone(),
        args: c.args.clone(),
        summary: c.summary.clone(),
        category: c.category.clone(),
        help: c.help.clone(),
        targets: [
            (targets::NONE, "none"),
            (targets::PLAYER, "player"),
            (targets::TEAM, "team"),
            (targets::ARENA, "arena"),
        ]
        .into_iter()
        .filter(|(bit, _)| c.targets & bit != 0)
        .map(|(_, w)| w.to_string())
        .collect(),
    }
}

/// A key's name as a capture delivers it: `Numpad Enter` is `Enter`, as an
/// editing capture says, and the numpad's digits are the digits (`Numpad 3`
/// is `3`), so a pack taking numbers gets them from either; every other key
/// keeps its own name.
fn capture_name(key: winit::keyboard::KeyCode) -> String {
    use winit::keyboard::KeyCode as K;
    let digit = match key {
        K::Numpad0 => '0',
        K::Numpad1 => '1',
        K::Numpad2 => '2',
        K::Numpad3 => '3',
        K::Numpad4 => '4',
        K::Numpad5 => '5',
        K::Numpad6 => '6',
        K::Numpad7 => '7',
        K::Numpad8 => '8',
        K::Numpad9 => '9',
        K::NumpadEnter => return "Enter".into(),
        k => return key_name(k),
    };
    digit.to_string()
}

/// A stroke that puts a character on the chat line.
fn types(stroke: &Stroke) -> bool {
    !stroke.repeat && stroke.text.is_some_and(|c| !c.is_control())
}

/// Whether a key, while a pack holds the key capture, means the player is
/// writing a message: it types a character and the capture does not take it
/// (Space, a punctuation mark, a character from an IME). Held repeats do not
/// count; the key that started them did.
fn ends_capture_by_typing(stroke: &Stroke) -> bool {
    let captured = stroke
        .key
        .is_some_and(|k| oss_sandbox::client::is_captured_key(&capture_name(k)));
    !captured && !stroke.repeat && stroke.text.is_some_and(|c| !c.is_control())
}

#[cfg(test)]
mod typing_tests {
    use winit::keyboard::KeyCode;

    use super::ends_capture_by_typing;
    use crate::game::input::Stroke;

    /// Space and punctuation end a capture; the captured keys, keys that
    /// type nothing and held repeats do not.
    #[test]
    fn keys_that_type_and_are_not_captured_end_a_capture() {
        assert!(ends_capture_by_typing(
            &Stroke::press(KeyCode::Space).typing(' ')
        ));
        assert!(ends_capture_by_typing(
            &Stroke::press(KeyCode::Comma).typing(',')
        ));
        assert!(ends_capture_by_typing(&Stroke::text('é')));
        assert!(!ends_capture_by_typing(
            &Stroke::press(KeyCode::KeyS).typing('s')
        ));
        assert!(!ends_capture_by_typing(
            &Stroke::press(KeyCode::Digit2).typing('2')
        ));
        assert!(!ends_capture_by_typing(
            &Stroke::press(KeyCode::Backspace).typing('\u{8}')
        ));
        assert!(!ends_capture_by_typing(&Stroke::press(KeyCode::ArrowUp)));
        let mut held = Stroke::press(KeyCode::Space).typing(' ');
        held.repeat = true;
        assert!(!ends_capture_by_typing(&held));
    }
}

// These run pack scripts, so they need the engine.
#[cfg(all(test, feature = "scripts"))]
mod tests {
    use std::time::Duration;

    use web_time::Instant;

    use oss_sandbox::client::Player;

    use super::{
        DrawnBall, Known, MapFlag, PackWatch, Scene, WATCH_EVERY, balls_seen, flags_hidden,
        flags_seen, hold_to_screen, label_box, players_listed, ship_at, sighting,
    };
    use crate::game::hud::RadarSpot;
    use crate::game::packs::View;

    fn at(pid: i64, x: f64, y: f64) -> Player {
        Player {
            pid: Some(pid),
            x: Some(x),
            y: Some(y),
            ..Default::default()
        }
    }

    /// A placed pack sound is held to the screen: off screen, it is heard at
    /// the nearest edge; on screen, where it is.
    #[test]
    fn placed_pack_sounds_stay_on_screen() {
        let view = View {
            cam: (1000.0, 1000.0),
            world: (800.0, 600.0),
            hud: (800.0, 600.0),
            zoom: 1.0,
        };
        assert_eq!(hold_to_screen((1100.0, 900.0), view), (1100.0, 900.0));
        assert_eq!(hold_to_screen((5000.0, 1000.0), view), (1400.0, 1000.0));
        assert_eq!(hold_to_screen((0.0, 0.0), view), (600.0, 700.0));
    }

    /// A click picks the nearest shown ship within reach, on screen or on
    /// the radar, and a miss picks nothing.
    #[test]
    fn a_click_picks_the_ship_drawn_there() {
        // Twice as many HUD units as world pixels, camera at the centre.
        let view = View {
            cam: (8192.0, 8192.0),
            world: (320.0, 200.0),
            hud: (640.0, 400.0),
            zoom: 2.0,
        };
        let players = [
            at(5, 8192.0, 8192.0),
            at(7, 8242.0, 8192.0),
            at(9, 8800.0, 8800.0),
        ];
        // Screen centre is (320, 200); pid 7 is 50 world px right: 100 units.
        assert_eq!(ship_at((320.0, 200.0), view, None, &players), Some(5));
        assert_eq!(ship_at((415.0, 205.0), view, None, &players), Some(7));
        assert_eq!(
            ship_at((380.0, 200.0), view, None, &players),
            None,
            "between them"
        );
        assert_eq!(ship_at((10.0, 10.0), view, None, &[]), None);
        // A radar 101 units across at (500, 260) showing world 8000..8400.
        let radar = RadarSpot {
            x: 500.0,
            y: 260.0,
            dim: 101.0,
            area: (8000.0, 8000.0, 8400.0, 8400.0),
        };
        // pid 5 at 8192: (8192 - 8000) / 4 = 48 units in.
        assert_eq!(
            ship_at((548.0, 308.0), view, Some(radar), &players),
            Some(5)
        );
        // pid 9 is outside what the radar shows, so a click there is a miss.
        assert_eq!(ship_at((599.0, 359.0), view, Some(radar), &players), None);
        // A click outside the radar square goes to the screen.
        assert_eq!(
            ship_at((320.0, 200.0), view, Some(radar), &players),
            Some(5)
        );
    }

    const VIEW: View = View {
        cam: (8192.0, 8192.0),
        world: (640.0, 400.0),
        hud: (640.0, 400.0),
        zoom: 1.0,
    };
    const RADAR: Option<(f32, f32, f32, f32)> = Some((7000.0, 7000.0, 9400.0, 9400.0));
    const NEAR: (f32, f32) = (8300.0, 8100.0);
    const RADAR_ONLY: (f32, f32) = (9000.0, 9000.0);
    const FAR: (f32, f32) = (12000.0, 12000.0);

    fn ship(pos: (f32, f32), cloaked: bool, stealthy: bool) -> Known {
        Known {
            pos,
            alive: true,
            me: false,
            cloaked,
            stealthy,
        }
    }

    /// A ship shows to packs where the game draws it: on screen unless
    /// cloaked, on the radar unless stealthy, nowhere else; and the result
    /// says which. A cloaked ship off the radar is absent, not marked.
    #[test]
    fn players_are_shown_on_screen_or_radar() {
        let seen = |k: Known, radar| sighting(k, Some(VIEW), radar, false);
        assert_eq!(seen(ship(NEAR, false, false), RADAR), Some(true));
        assert_eq!(
            seen(ship(NEAR, true, false), RADAR),
            Some(false),
            "cloaked but on the radar: a dot, not a ship on screen"
        );
        assert_eq!(
            seen(ship(NEAR, false, true), RADAR),
            Some(true),
            "stealthy but on screen"
        );
        assert_eq!(
            seen(ship(NEAR, true, true), RADAR),
            None,
            "cloaked and stealthy"
        );
        assert_eq!(seen(ship(RADAR_ONLY, true, false), RADAR), Some(false));
        assert_eq!(seen(ship(RADAR_ONLY, false, true), RADAR), None);
        assert_eq!(seen(ship(RADAR_ONLY, false, false), None), None, "no radar");
        assert_eq!(seen(ship(FAR, false, false), RADAR), None);
        let dead = Known {
            alive: false,
            ..ship(NEAR, false, false)
        };
        assert_eq!(seen(dead, RADAR), None);
        // The player's own ship: on screen, unless spectating.
        let me = Known {
            me: true,
            cloaked: true,
            ..ship(FAR, false, false)
        };
        assert_eq!(sighting(me, Some(VIEW), RADAR, false), Some(true));
        assert_eq!(sighting(me, Some(VIEW), RADAR, true), None);
        // Before the first frame: anything not cloaked.
        assert_eq!(
            sighting(ship(FAR, false, false), None, None, false),
            Some(true)
        );
        assert_eq!(sighting(ship(FAR, true, false), None, None, false), None);
    }

    /// The name label's box is where the world canvas draws it, in HUD
    /// units: scaled by the zoom, 8 × 12 a character.
    #[test]
    fn the_label_box_is_in_hud_units() {
        assert_eq!(
            label_box((8192.0, 8192.0), 5, VIEW),
            [320.0, 200.0, 40.0, 12.0]
        );
        let zoomed = View {
            zoom: 2.0,
            hud: (1280.0, 800.0),
            ..VIEW
        };
        assert_eq!(
            label_box((8202.0, 8197.0), 3, zoomed),
            [660.0, 410.0, 48.0, 24.0]
        );
    }

    /// Flags: only those drawn, and on screen (the radar draws none); a
    /// neutral flag has no freq; before the first frame, none.
    #[test]
    fn flags_are_those_drawn_on_screen() {
        let flag = |id, tile, owner, drawn| MapFlag {
            id,
            tile,
            owner,
            drawn,
        };
        let flags = [
            flag(0, (512, 512), 0, true),
            flag(1, (513, 511), crate::game::flags::NEUTRAL, true),
            flag(2, (512, 513), 1, false),
            flag(3, (560, 560), 1, true),
        ];
        let seen = flags_seen(&flags, Some(VIEW));
        assert_eq!(seen.len(), 2);
        assert_eq!(
            (seen[0].id, seen[0].x, seen[0].y, seen[0].freq),
            (0, 8200.0, 8200.0, Some(0))
        );
        assert_eq!((seen[1].id, seen[1].freq), (1, None));
        assert!(flags_seen(&flags, None).is_empty());
    }

    /// Balls: free ones on screen, or on the radar where the arena shows
    /// ball locations; a carried one only with its carrier visible on
    /// screen. A ball carried by a hidden ship is not listed at all: no
    /// carrier, no position.
    #[test]
    fn balls_never_give_away_a_hidden_carrier() {
        let ball = |id, pos, carrier| DrawnBall { id, pos, carrier };
        let carrier_seen = Player {
            pid: Some(2),
            on_screen: Some(true),
            ..Player::default()
        };
        let carrier_dot = Player {
            pid: Some(3),
            on_screen: Some(false),
            ..Player::default()
        };
        let visible = [carrier_seen, carrier_dot];
        let drawn = [
            ball(0, NEAR, None),
            ball(1, RADAR_ONLY, None),
            ball(2, FAR, None),
            ball(3, NEAR, Some(2)),
            ball(4, NEAR, Some(7)),
            ball(5, NEAR, Some(3)),
        ];
        let ids = |free_on_radar| {
            balls_seen(&drawn, Some(VIEW), RADAR, free_on_radar, &visible)
                .iter()
                .map(|b| (b.id, b.carrier))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(false), [(0, None), (3, Some(2))]);
        assert_eq!(ids(true), [(0, None), (1, None), (3, Some(2))]);
        assert!(balls_seen(&drawn, None, RADAR, true, &visible).is_empty());
    }

    fn entries() -> Vec<crate::game::statbox::Entry> {
        let entry = |pid, name: &str, freq, spectator, kill_points, wins, losses| {
            crate::game::statbox::Entry {
                pid,
                name: name.into(),
                freq,
                spectator,
                kill_points,
                wins,
                losses,
                ..Default::default()
            }
        };
        vec![
            entry(4, "delta", 1, false, 300, 3, 1),
            entry(1, "Me", 0, false, 100, 1, 2),
            entry(3, "charlie", 8025, true, 0, 0, 0),
            entry(2, "bravo", 0, false, 50, 0, 1),
            entry(5, "alpha", 1, false, 900, 9, 0),
        ]
    }

    /// The names the stat box draws, top to bottom, in `view`.
    fn rows(
        view: crate::game::statbox::View,
        players: &[crate::game::statbox::Entry],
    ) -> Vec<String> {
        let mut b = crate::game::statbox::StatBox::default();
        b.view = view;
        let Some(layout) = b.layout(1, players) else {
            return Vec::new();
        };
        let mut names: Vec<(f32, String)> = layout
            .texts
            .iter()
            .filter(|t| players.iter().any(|p| t.text == p.name))
            .map(|t| (t.y, t.text.clone()))
            .collect();
        names.sort_by(|a, b| a.0.total_cmp(&b.0));
        names.into_iter().map(|(_, n)| n).collect()
    }

    /// The stat box lists every player in the arena, spectators included,
    /// and its header counts them all. `oss.players()` is that list in the
    /// box's current view: the same players in the order its rows are drawn,
    /// with only the numbers that view draws, and none while it is hidden or
    /// shows team totals (Frequency).
    #[test]
    fn players_follow_the_stat_box_view() {
        use crate::game::statbox::View;
        let players = entries();
        let mut b = crate::game::statbox::StatBox::default();
        let layout = b.layout(1, &players).expect("the Names view is shown");
        assert_eq!(layout.texts[0].text, "5", "the header counts every player");
        let numbers = |l: &oss_sandbox::client::Listed| (l.kills, l.deaths, l.points);
        for view in [
            View::Names,
            View::Points,
            View::PointSort,
            View::TeamSort,
            View::Full,
        ] {
            let listed = players_listed(view, 1, &players);
            let names: Vec<String> = listed.iter().map(|l| l.name.clone()).collect();
            assert_eq!(names, rows(view, &players), "{view:?}: the box's row order");
            assert_eq!(names.len(), 5, "{view:?}: spectators included");
            let me = listed.iter().find(|l| l.pid == 1).unwrap();
            let want = match view {
                View::Names => (None, None, None),
                View::Points | View::PointSort | View::TeamSort => (None, None, Some(100)),
                View::Full => (Some(1), Some(2), None),
                View::Frequency | View::Hidden => unreachable!(),
            };
            assert_eq!(numbers(me), want, "{view:?}: only what the view draws");
        }
        let point_sort: Vec<i64> = players_listed(View::PointSort, 1, &players)
            .iter()
            .map(|l| l.pid)
            .collect();
        assert_eq!(point_sort, [5, 4, 1, 2, 3], "Point Sort: by points");
        let names: Vec<i64> = players_listed(View::Names, 1, &players)
            .iter()
            .map(|l| l.pid)
            .collect();
        assert_eq!(
            names,
            [1, 2, 5, 3, 4],
            "you, your team, then everyone by name"
        );
        assert!(
            players_listed(View::Hidden, 1, &players).is_empty(),
            "the box is hidden"
        );
        assert!(rows(View::Hidden, &players).is_empty());
        assert!(
            players_listed(View::Frequency, 1, &players).is_empty(),
            "the Frequency view draws teams, not players"
        );
        assert!(rows(View::Frequency, &players).is_empty());
    }

    /// The world view and packs hide flags by one rule.
    #[test]
    fn flags_are_hidden_from_spectators_where_the_arena_says() {
        assert!(!flags_hidden(false, true, true), "a player sees them");
        assert!(flags_hidden(true, true, true), "hidden from spectators");
        assert!(!flags_hidden(true, false, true));
        assert!(flags_hidden(false, false, false), "not shown yet");
    }

    /// The live wiring, from a real world: an enemy ship, cloaked and
    /// stealthy, carries a ball near the player. Without X-radar the pack
    /// sees neither the ship nor the ball; with it, both, the ball naming
    /// its carrier. A flag lying on screen shows either way, and not to a
    /// spectator where the arena hides flags.
    #[test]
    fn the_live_scene_hides_a_cloaked_stealthy_carrier() {
        use oss_session::BallPosition;
        use oss_sim::fixed::Pos;
        use oss_sim::{ArenaSettings, TileMap, World};

        use crate::game::balls::{BallPlayer, BallRules, Balls};
        use crate::game::flags::Flags;

        let (map, _) = TileMap::from_entries(std::iter::empty());
        let mut world = World::new(map, ArenaSettings::sandbox(), 1);
        let me = world.add_ship(1, 0, 0);
        world.ships[me].pos = Pos::from_pixels(8192, 8192);
        let enemy = world.add_ship(2, 3, 1);
        world.ships[enemy].pos = Pos::from_pixels(8300, 8100);
        world.ships[enemy].toggles |= oss_sim::toggle::CLOAK | oss_sim::toggle::STEALTH;
        assert!(world.ships[enemy].is_alive());

        let rules = BallRules::from_arena(&world.settings);
        let mut balls = Balls::default();
        let player = BallPlayer {
            pid: 1,
            ship: 0,
            freq: 0,
            x: 8192,
            y: 8192,
            vx: 0,
            vy: 0,
            direction: 0,
            can_play: true,
        };
        let carrier = |pid: i16| (pid == 2).then_some((1u16, 3u8));
        let at = |time| BallPosition {
            ball_id: 0,
            x: 8300,
            y: 8100,
            x_speed: 0,
            y_speed: 0,
            pid: 2,
            time,
        };
        balls.report(&at(5), 10, &player, &rules, carrier, &|_, _, _| false);
        balls.report(&at(0), 11, &player, &rules, carrier, &|_, _, _| false);
        assert_eq!(balls.balls[0].as_ref().unwrap().carrier, Some(2), "carried");
        let mut flags = Flags::new(Vec::new());
        flags.location(0, 512, 510, 0);

        let scene = |xradar, spectating| Scene {
            ships: &world.ships,
            me_index: Some(me),
            xradar,
            spectating,
            view: Some(VIEW),
            radar: RADAR,
            flags: &flags.flags,
            clock: 100.0,
            flags_hidden: flags_hidden(spectating, true, true),
            balls: &balls,
            tick: 20,
            ball_rules: &rules,
            free_balls_on_radar: true,
        };
        let radius = |_: u16, _: u8| 14;
        let seen = |s: &Scene| {
            let ships = s.ships();
            let visible: Vec<Player> = ships
                .iter()
                .map(|&(i, on)| Player {
                    pid: Some(world.ships[i].id as i64),
                    on_screen: Some(on),
                    ..Player::default()
                })
                .collect();
            let balls: Vec<(i64, Option<i64>)> = s
                .balls(&radius, &visible)
                .iter()
                .map(|b| (b.id, b.carrier))
                .collect();
            let flags: Vec<i64> = s.flags().iter().map(|f| f.id).collect();
            (ships, balls, flags)
        };

        let (ships, balls_seen, flags_seen) = seen(&scene(false, false));
        assert_eq!(ships, [(me, true)], "the cloaked, stealthy enemy is absent");
        assert!(balls_seen.is_empty(), "and so is the ball it carries");
        assert_eq!(flags_seen, [0]);

        let (ships, balls_seen, _) = seen(&scene(true, false));
        assert_eq!(ships, [(me, true), (enemy, true)], "X-radar shows it");
        assert_eq!(balls_seen, [(0, Some(2))], "and the ball, carried by pid 2");

        let (_, _, flags_seen) = seen(&scene(false, true));
        assert!(flags_seen.is_empty(), "hidden from a spectator here");
    }
    use crate::game::packs::Packs;

    const MANIFEST: &str = "pack_id = \"test.watch\"\nname = \"Watch\"\ndescription = \"A test pack.\"\nversion = \"1.0.0\"\napi_version = 1\nlicense = \"MIT\"\nauthors = [\"Test\"]\n";

    fn write(dir: &std::path::Path, title: &str) {
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("manifest.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("scripts/main.lua"),
            format!("function on_draw_hud(ui) ui.panel(0, 0, 50, 20, {{ title = '{title}' }}) end -- {}", title.len()),
        )
        .unwrap();
    }

    /// An edit is picked up once the files have settled for one look, and a
    /// look with no change picks up nothing.
    #[test]
    fn an_edit_is_seen_once_it_settles() {
        let dir = std::env::temp_dir().join(format!("oss-pack-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir, "One");
        let first = oss_session::pack::load_local(&dir).expect("the test pack loads");
        let mut w = PackWatch::default();
        w.add(&dir, Some(&first));
        let mut t = Instant::now() + WATCH_EVERY;
        let mut look = |w: &mut PackWatch| {
            t += WATCH_EVERY + Duration::from_millis(1);
            w.changed(t)
        };
        assert!(look(&mut w).is_empty());

        write(&dir, "Twenty");
        assert!(look(&mut w).is_empty(), "waits for the files to settle");
        assert_eq!(look(&mut w), std::slice::from_ref(&dir));
        assert!(look(&mut w).is_empty());

        // What the sandbox then does with it: the new version replaces the old.
        let mut packs = Packs::default();
        packs.start(&first, 1, Default::default());
        let second = oss_session::pack::load_local(&dir).unwrap();
        assert_ne!(second.content_hash, first.content_hash);
        packs.reload(&second);
        assert!(packs.any());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every chat type maps to a kind, and only the arena's open chat is a
    /// kind a pack hears: never private, other-zone, channel or moderator
    /// messages, nor a type this client does not know.
    #[test]
    fn chat_types_map_to_pack_kinds() {
        use oss_sandbox::client::{ChatKind, GameEvent};
        use oss_session::chat_type;

        use super::chat_kind;
        let reaches = |t: u8| {
            GameEvent::Chat {
                kind: chat_kind(t),
                from: None,
                text: "hi".into(),
            }
            .reaches_packs(Some(1))
        };
        assert_eq!(chat_kind(chat_type::ARENA), ChatKind::Arena);
        assert_eq!(chat_kind(chat_type::PUBLIC), ChatKind::Public);
        assert_eq!(chat_kind(chat_type::PUBLIC_MACRO), ChatKind::Public);
        assert_eq!(chat_kind(chat_type::FREQ), ChatKind::Team);
        assert_eq!(chat_kind(chat_type::ENEMY_FREQ), ChatKind::Freq);
        for t in [
            chat_type::ARENA,
            chat_type::PUBLIC,
            chat_type::PUBLIC_MACRO,
            chat_type::FREQ,
            chat_type::ENEMY_FREQ,
        ] {
            assert!(reaches(t), "type {t}");
        }
        for t in [
            chat_type::PRIVATE,
            chat_type::WARNING,
            chat_type::REMOTE_PRIVATE,
            chat_type::SERVER_ERROR,
            chat_type::CHANNEL,
            42,
        ] {
            assert!(!reaches(t), "type {t}");
        }
    }
}

// The browser preview's commands, run as its page sends them. These run
// pack scripts, so they need the engine.
#[cfg(all(test, feature = "scripts"))]
mod preview_tests {
    use super::Sandbox;
    use crate::game::preview::{Command, parse_look};

    /// A pack that prints, at load and on each `on_look`, the keys that
    /// changed, the team colours, the arrows and its banner's two files.
    const LOOK_SCRIPT: &str = "local function say(what, changed)
  local l = oss.look()
  print(what .. ' ' .. table.concat(changed, ',') .. ' ' .. table.concat(l.team_colors, ',')
    .. ' ' .. tostring(l.arrows) .. ' ' .. tostring(oss.variant_path('banner', 'flag.png'))
    .. ' ' .. tostring(oss.variant_path('banner', 'capture.png')))
end
function on_load() say('load', {}) end
function on_look(changed) say('look', changed) end";

    /// #670: offline, the player in a preview kill event has the name the
    /// stat box shows, flying or spectating, and `oss.me()` and the
    /// visible players agree with it. The rival keeps its own name.
    #[test]
    fn offline_the_preview_names_the_player_as_the_stat_box_does() {
        use crate::game::input::InputState;
        use crate::game::preview::Fired;
        const SCRIPT: &str = "function on_kill(ev)
  print('kill ' .. tostring(ev.killer.name) .. ' > ' .. tostring(ev.killed.name))
  local me = oss.me()
  local seen = {}
  for _, p in ipairs(oss.visible_players()) do seen[#seen + 1] = tostring(p.name) end
  print('me ' .. tostring(me and me.name) .. ' seen ' .. table.concat(seen, ','))
end";
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        pack.manifest.pack_id = "test.feed".into();
        pack.manifest.name = "Feed".into();
        pack.manifest.api_version = 2;
        pack.files = std::collections::BTreeMap::from([(
            "scripts/main.lua".to_string(),
            SCRIPT.as_bytes().to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        let mut s = Sandbox::for_test();
        // Not in preview mode: its updates would take the global queue's
        // commands, which the queue's own test pushes.
        s.pack_pending.push(pack);
        let mut input = InputState::default();
        // The update loads the pack; a tick hands it the player.
        s.update(&mut input);
        s.tick_packs(0.2);
        let shown = s.statbox_entries()[0].name.clone();
        assert_eq!(shown, "You");

        s.run_preview(vec![
            Command::Fire(Fired::KillMine),
            Command::Fire(Fired::Death),
        ]);
        s.update(&mut input);
        let lines = s.pack_host.console_text();
        let has = |t: &str| lines.iter().any(|l| l.contains(t));
        assert!(has("kill You > Rival"), "{lines:?}");
        assert!(has("kill Rival > You"), "{lines:?}");
        assert!(has("me You seen You"), "{lines:?}");

        // Spectating, as the player does it.
        s.request_ship(oss_session::SPECTATOR);
        assert!(s.spectating);
        s.run_preview(vec![Command::Fire(Fired::Death)]);
        s.update(&mut input);
        let lines = s.pack_host.console_text();
        assert!(
            lines
                .iter()
                .filter(|l| l.contains("kill Rival > You"))
                .count()
                >= 2,
            "{lines:?}"
        );

        // Online the name is the session's: here the player isn't in its
        // list, so none, never the offline one.
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        s.net = Some(crate::game::online::Online::detached(session));
        assert_eq!(s.own_name(), None);
    }

    /// #620: a watched `--pack` that failed to load, fixed while a personal
    /// pack with its id runs, gets its own row and runs on the `--pack`
    /// index, as a `--pack` loaded at start-up does, instead of the personal
    /// copy's entry being reloaded with the `--pack` files. In a zone the
    /// personal copy is then off, since the zone's rules count a `--pack`.
    #[test]
    fn a_fixed_watched_pack_takes_over_from_a_personal_copy_of_its_id() {
        use crate::game::input::InputState;
        use crate::game::pack_list::{Source, State};
        use oss_proto::ext::{CONTROL, Capabilities, Grant, personal_scope};
        use oss_session::{SessionEvent, personal::Off};
        let clock =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/arena-clock.zip");
        let id = "example.arena-clock";
        for in_zone in [false, true] {
            let dir = std::env::temp_dir()
                .join(format!("oss-watch-fixed-{in_zone}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let folder = dir.join("personal-packs");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::copy(&clock, folder.join("clock.zip")).unwrap();
            let watched = dir.join("watched.zip");
            std::fs::write(&watched, b"not a zip yet").unwrap();

            let mut s = Sandbox::for_test();
            if in_zone {
                let session =
                    oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
                let mut net = crate::game::online::Online::detached(session);
                net.set_server("a.example:5000");
                s.net = Some(net);
            }
            s.load_personal_packs(&folder);
            if in_zone {
                let grant = Grant {
                    ext_protocol: 1,
                    caps: Capabilities {
                        personal_packs: vec![personal_scope::ALL],
                        ..Capabilities::default()
                    },
                    max_frame: 1200,
                };
                let granted = SessionEvent::ExtGranted {
                    grant,
                    packs: Vec::new(),
                };
                s.session_events(vec![granted], 0, 0, &mut Vec::new());
            }
            s.watch_packs();
            s.load_local_pack(&watched);
            let mut input = InputState::default();
            s.update(&mut input);
            assert!(s.pack_host.is_running_on(id, CONTROL), "{in_zone}");
            assert!(s.pack_list.rows.iter().all(|r| r.source != Source::Local));

            std::fs::copy(&clock, &watched).unwrap();
            s.reload_local_pack(&watched);
            let local = s.pack_list.rows.iter().find(|r| r.source == Source::Local);
            assert!(
                local.is_some_and(|r| r.pack_id == id && r.state == State::On),
                "a --pack row ({in_zone})"
            );
            assert!(
                s.pack_host.is_running_on(id, super::super::LOCAL_PACK_IDX),
                "{in_zone}"
            );
            assert!(!s.pack_host.is_running_on(id, CONTROL), "{in_zone}");
            if in_zone {
                let copy = s.pack_list.rows.iter().find(|r| r.entry.is_some());
                assert_eq!(copy.unwrap().state, State::NotHere(Off::ZonePack));
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// #620 review: a watched `--pack` whose id the zone serves runs as the
    /// zone's pack, on the zone's index, once that pack arrives. A save then
    /// reloads it there; it doesn't start again on the `--pack` index, where
    /// the zone would hear nothing from it.
    #[test]
    fn a_watched_pack_the_zone_serves_reloads_on_the_zones_index() {
        use crate::game::input::InputState;
        use oss_proto::ext::{AckPack, Capabilities, Grant, PackEntry};
        use oss_session::SessionEvent;
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let id = "example.arena-clock";
        let dir = std::env::temp_dir().join(format!("oss-watch-zone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let watched = dir.join("arena-clock");
        std::fs::create_dir_all(watched.join("scripts")).unwrap();
        for f in ["manifest.toml", "scripts/main.lua"] {
            std::fs::copy(examples.join("arena-clock").join(f), watched.join(f)).unwrap();
        }
        let listing = AckPack {
            pack_idx: 1,
            required: false,
            signature: None,
            pack: PackEntry {
                id: id.into(),
                version: [1, 0, 1],
                sha256: [1; 32],
            },
        };

        let mut s = Sandbox::for_test();
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        let mut net = crate::game::online::Online::detached(session);
        net.set_server("a.example:5000");
        s.net = Some(net);
        s.watch_packs();
        s.load_local_pack(&watched);
        let mut input = InputState::default();
        s.update(&mut input);
        assert!(s.pack_host.is_running_on(id, super::super::LOCAL_PACK_IDX));
        let granted = SessionEvent::ExtGranted {
            grant: Grant {
                ext_protocol: 1,
                caps: Capabilities::default(),
                max_frame: 1200,
            },
            packs: vec![listing.clone()],
        };
        let ready = SessionEvent::PackReady {
            listing,
            pack: Box::new(oss_session::pack::load_local(&watched).unwrap()),
            cached: false,
        };
        s.session_events(vec![granted, ready], 0, 0, &mut Vec::new());
        s.update(&mut input);
        assert!(s.pack_host.is_running_on(id, 1), "the zone's pack");

        // A save: the script changes, and the manifest lists its new hash.
        let script = watched.join("scripts/main.lua");
        let old = std::fs::read(&script).unwrap();
        let mut new = old.clone();
        new.extend_from_slice(b"\n-- saved again\n");
        std::fs::write(&script, &new).unwrap();
        let manifest = watched.join("manifest.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        let (old_hash, new_hash) = (
            oss_session::pack::hex(&oss_session::pack::sha256(&old)),
            oss_session::pack::hex(&oss_session::pack::sha256(&new)),
        );
        assert!(text.contains(&old_hash));
        std::fs::write(&manifest, text.replace(&old_hash, &new_hash)).unwrap();
        s.reload_local_pack(&watched);
        assert_eq!(s.test_starts.len(), 2, "reloaded, not started again");
        s.update(&mut input);
        assert!(s.pack_host.is_running_on(id, 1), "reloaded where it runs");
        assert!(!s.pack_host.is_running_on(id, super::super::LOCAL_PACK_IDX));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #623 review: a watched `--pack` that becomes a HUD style isn't
    /// reloaded with the whole API: it stops until the player picks it.
    /// When it stops being a style it starts again as a plain pack.
    #[test]
    fn a_watched_pack_that_becomes_a_style_waits_for_the_pick() {
        let mut s = crate::game::sandbox::Sandbox::for_test();
        let plain = look_pack();
        // Loaded with `--pack` first, as the watch does, then watched.
        s.pack_list.local(&plain, super::super::LOCAL_PACK_IDX);
        s.swap_in_pack(plain.clone(), true);
        assert!(s.pack_host.is_running("test.look"));
        let mut styled = plain.clone();
        styled.manifest.hud_style = true;
        s.swap_in_pack(styled.clone(), true);
        assert!(
            !s.pack_host.is_running("test.look"),
            "reloaded with the whole API"
        );
        assert_eq!(
            s.pack_list.rows[0].state,
            crate::game::pack_list::State::Style
        );
        // Picked, it runs as the style; watched again as a style, it stays one.
        let choices = s.pack_list.pick_style(Some("test.look".into()));
        s.apply_switches(choices);
        assert!(s.pack_host.runs_as_style("test.look"));
        s.swap_in_pack(styled, true);
        assert!(s.pack_host.runs_as_style("test.look"));
        // No longer a style: it runs again as a plain pack.
        s.swap_in_pack(plain, true);
        assert!(s.pack_host.is_running("test.look"));
        assert!(!s.pack_list.rows[0].hud_style);
    }

    /// A pack of sounds alone, with no script, that the zone may cue.
    fn sound_pack() -> oss_session::pack::Pack {
        let mut pack = look_pack();
        pack.manifest.pack_id = "test.sounds".into();
        pack.files =
            std::collections::BTreeMap::from([("sounds/hum.wav".to_string(), vec![1; 64])]);
        pack.entry = None;
        pack
    }

    /// #674 review: muting a pack with no script stops the loop a cue
    /// started, though no script runs and the packs' tick is skipped.
    #[test]
    fn muting_a_pack_with_no_script_stops_its_cues_with_no_script_running() {
        use oss_proto::ext::cues::{Cue, CueKind, CueOp};
        let mut s = crate::game::sandbox::Sandbox::for_test();
        s.start_pack(&sound_pack(), 5);
        let hum = Cue {
            version: 0,
            op: CueOp::Loop,
            kind: CueKind::Sound,
            name: "hum".into(),
        };
        let out = s.pack_host.cue(5, &hum, true);
        assert_eq!(out.len(), 1, "the loop starts: {out:?}");
        s.pack_requests(out);
        assert!(!s.pack_host.any(), "no script runs");
        s.pack_host.set_muted("test.sounds", true);
        s.tick_packs(0.016);
        assert_eq!(s.test_audio_stops, ["test.sounds"]);
        assert!(
            s.pack_host.cue(5, &hum, true).is_empty(),
            "muted: none start"
        );
    }

    /// #674 review: a preview of a pack with no script that the zone
    /// serves starts it again on the zone's index, not the `--pack` one.
    #[test]
    fn a_previewed_pack_with_no_script_keeps_the_zone_s_index() {
        let mut s = crate::game::sandbox::Sandbox::for_test();
        s.start_pack(&sound_pack(), 5);
        s.packs.push(sound_pack());
        s.swap_in_pack(sound_pack(), true);
        assert_eq!(s.pack_host.quiet_on("test.sounds"), Some(5));
        assert_eq!(s.test_audio_stops, ["test.sounds"], "its old audio stopped");
    }

    fn look_pack() -> oss_session::pack::Pack {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        pack.manifest.pack_id = "test.look".into();
        pack.manifest.name = "Test".into();
        pack.files = std::collections::BTreeMap::from([(
            "scripts/main.lua".to_string(),
            LOOK_SCRIPT.as_bytes().to_vec(),
        )]);
        for f in [
            "assets/banners/classic/flag.png",
            "assets/banners/classic/capture.png",
            "assets/banners/neon/capture.png",
        ] {
            pack.files.insert(f.to_string(), Vec::new());
        }
        pack.entry = Some("scripts/main.lua".into());
        pack.manifest.look = oss_session::look::LookDecl::parse(
            "[[variant]]\nset = \"banner\"\nid = \"classic\"\nname = \"Classic\"\ndir = \"assets/banners/classic\"\n\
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

    /// A preview game running the look pack, as the sandbox loads one.
    fn previewing() -> Sandbox {
        let mut s = Sandbox::for_test();
        let pack = look_pack();
        s.packs.push(pack.clone());
        s.start_pack(&pack, super::LOCAL_PACK_IDX);
        s
    }

    fn said(s: &Sandbox, what: &str) -> Vec<String> {
        s.pack_host
            .console_text()
            .into_iter()
            .filter_map(|l| l.strip_prefix("[Test] ").map(str::to_string))
            .filter(|l| l.starts_with(what))
            .collect()
    }

    fn tried(json: &str) -> Command {
        Command::Look(parse_look(json).unwrap())
    }

    const CLASSIC: &str = "assets/banners/classic/flag.png assets/banners/classic/capture.png";

    /// oss-client#602: tried values reach `on_look` and `oss.look()`
    /// through the zone's own path: the keys that changed, a variant
    /// switching `oss.variant_path`, a bad value falling back to the
    /// default. Each set replaces the last; `{}` goes back to the defaults.
    #[test]
    fn a_tried_look_reaches_on_look_and_switches_variants() {
        let mut s = previewing();
        assert_eq!(
            said(&s, "load"),
            [format!("load  #F5D04A,#4AA8F5 true {CLASSIC}")]
        );

        s.run_preview(vec![tried(
            r##"{"team_colors": "#000000;#111111", "arrows": false}"##,
        )]);
        assert_eq!(
            said(&s, "look"),
            [format!(
                "look team_colors,arrows #000000,#111111 false {CLASSIC}"
            )]
        );

        // The neon banner has a capture but no flag: the flag falls back
        // to the default variant's. A bad colour falls back as well, and
        // the arrows, no longer tried, go back to their default.
        s.run_preview(vec![tried(
            r#"{"team_colors": "red;#111111", "banner": "neon"}"#,
        )]);
        assert_eq!(
            said(&s, "look")[1],
            "look team_colors,arrows,banner #F5D04A,#4AA8F5 true \
             assets/banners/classic/flag.png assets/banners/neon/capture.png"
        );

        s.run_preview(vec![tried("{}")]);
        assert_eq!(
            said(&s, "look")[2],
            format!("look banner #F5D04A,#4AA8F5 true {CLASSIC}")
        );
    }

    /// The page's report names, for each previewed pack, the keys it
    /// dropped: not one of its settings, not a value of it, or a list.
    #[test]
    fn a_tried_look_reports_the_keys_each_pack_dropped() {
        let mut s = previewing();
        let values = parse_look(
            r##"{"arrows": "0", "banner": "gold", "speed": "3", "team_colors": ["#000000"]}"##,
        )
        .unwrap();
        assert_eq!(
            s.preview_look(&values),
            r#"[{"pack_id":"test.look","dropped":["banner","speed","team_colors"]}]"#
        );
        assert_eq!(
            said(&s, "look"),
            [format!("look arrows #F5D04A,#4AA8F5 false {CLASSIC}")]
        );
    }

    /// A new version of the pack starts with the look being tried.
    #[test]
    fn a_reloaded_pack_keeps_the_tried_look() {
        let mut s = previewing();
        s.run_preview(vec![tried(r#"{"banner": "neon"}"#)]);
        s.swap_in_pack(look_pack(), true);
        assert_eq!(
            said(&s, "load")[1],
            "load  #F5D04A,#4AA8F5 true \
             assets/banners/classic/flag.png assets/banners/neon/capture.png"
        );
    }

    /// A stored (uncompressed) zip of `files`, as a page hands one over.
    fn zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in data {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 != 0 {
                        (c >> 1) ^ 0xEDB8_8320
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for (name, data) in files {
            let (crc, len, at) = (crc32(data), data.len() as u32, out.len() as u32);
            let fixed = |v: &mut Vec<u8>| {
                for x in [0u16, 0, 0, 0] {
                    v.extend(x.to_le_bytes()); // flags, method, time, date
                }
                v.extend(crc.to_le_bytes());
                v.extend(len.to_le_bytes());
                v.extend(len.to_le_bytes());
                v.extend((name.len() as u16).to_le_bytes());
                v.extend(0u16.to_le_bytes()); // extra
            };
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend(20u16.to_le_bytes());
            fixed(&mut out);
            out.extend(name.as_bytes());
            out.extend(data);
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            fixed(&mut central);
            for x in [0u16, 0, 0] {
                central.extend(x.to_le_bytes()); // comment, disk, internal
            }
            central.extend(0u32.to_le_bytes()); // external
            central.extend(at.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let (cd_at, cd_len, n) = (out.len() as u32, central.len() as u32, files.len() as u16);
        out.extend(central);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0u8; 4]);
        out.extend(n.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend(cd_len.to_le_bytes());
        out.extend(cd_at.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    /// Version `v` of a script-only pack, as a zip, whose script prints
    /// its version when it loads.
    fn versioned(v: u32) -> Vec<u8> {
        let script = format!("print('running {v}')").into_bytes();
        let hash: String = oss_session::pack::sha256(&script)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let manifest = format!(
            "pack_id = \"test.preview\"\nversion = \"1.0.{v}\"\napi_version = 1\n\
             name = \"Test\"\ndescription = \"A test.\"\nauthors = [\"Tester\"]\n\
             license = \"MIT\"\n\n[files]\n\"scripts/main.lua\" = \"{hash}\"\n"
        );
        zip(&[
            ("manifest.toml", manifest.into_bytes()),
            ("scripts/main.lua", script),
        ])
    }

    /// A pack of ship skins, as a zip: sheet `id` is a skin for the ships
    /// in `ships`, one for each of `sheets`, every frame opaque.
    fn skins(sheets: &[(u16, &[u8])]) -> Vec<u8> {
        scripted_skins(sheets, None)
    }

    /// [`skins`], with `script` as `scripts/main.lua` if there is one.
    fn scripted_skins(sheets: &[(u16, &[u8])], script: Option<&str>) -> Vec<u8> {
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 360, 144);
            enc.set_color(png::ColorType::Rgba);
            let mut wr = enc.write_header().unwrap();
            wr.write_image_data(&[200u8; 360 * 144 * 4]).unwrap();
        }
        let hash = |d: &[u8]| oss_session::pack::hex(&oss_session::pack::sha256(d));
        let mut manifest = "pack_id = \"test.skins\"\nversion = \"1.0.0\"\napi_version = 1\n\
             name = \"Skins\"\ndescription = \"A test.\"\nauthors = [\"Tester\"]\n\
             license = \"MIT\"\n"
            .to_string();
        for (id, ships) in sheets {
            let ships: Vec<String> = ships.iter().map(u8::to_string).collect();
            manifest += &format!(
                "\n[[ship_sheet]]\nid = {id}\nasset = \"assets/ships/skin.png\"\nframe_width = 36\n\
                 frame_height = 36\nskin_ships = [{}]\n",
                ships.join(", ")
            );
        }
        manifest += &format!(
            "\n[files]\n\"assets/ships/skin.png\" = \"{}\"\n",
            hash(&png)
        );
        let mut files = vec![("assets/ships/skin.png", png)];
        if let Some(script) = script {
            let script = script.as_bytes().to_vec();
            manifest += &format!("\"scripts/main.lua\" = \"{}\"\n", hash(&script));
            files.push(("scripts/main.lua", script));
        }
        files.insert(0, ("manifest.toml", manifest.into_bytes()));
        zip(&files)
    }

    /// #677 review: a new version whose script fails leaves the old one
    /// running, and its sheets with it; the next good version brings its
    /// own.
    #[test]
    fn a_reload_whose_script_fails_keeps_the_old_sheets() {
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![
            Command::Pack(scripted_skins(&[(1, &[0])], Some("print('one')"))),
            tried_skins(r#"{"me": {"ship": 0, "sheet": 1}}"#),
        ]);
        redraw(&mut s);
        let me = s.me_id;
        assert_eq!(drawn(&s, me, 0), Some(1));
        let sheets = |s: &Sandbox| {
            let mut ids: Vec<u16> = s.pack_sheets.keys().map(|&(_, id)| id).collect();
            ids.sort();
            ids
        };

        s.run_preview(vec![Command::QuietPack(scripted_skins(
            &[(2, &[0])],
            Some("error('broken')"),
        ))]);
        redraw(&mut s);
        assert_eq!(sheets(&s), [1], "the old version's sheets");
        assert_eq!(drawn(&s, me, 0), Some(1));

        s.run_preview(vec![Command::QuietPack(scripted_skins(
            &[(2, &[0])],
            Some("print('two')"),
        ))]);
        redraw(&mut s);
        assert_eq!(sheets(&s), [2], "the new version's");
        assert_eq!(drawn(&s, me, 0), None, "sheet 1 is gone");
    }

    /// The previewed pack's sheet ids on the `--pack` index, in order.
    fn sheet_ids(s: &Sandbox) -> Vec<u16> {
        let mut ids: Vec<u16> = s
            .pack_sheets
            .keys()
            .filter(|&&(idx, _)| idx == super::LOCAL_PACK_IDX)
            .map(|&(_, id)| id)
            .collect();
        ids.sort();
        ids
    }

    /// A pack's zip, read as the preview reads one.
    fn unzipped(bytes: &[u8]) -> oss_session::pack::Pack {
        oss_session::pack::validate_archive(
            bytes,
            oss_session::pack::API_VERSION,
            oss_proto::ext::PROTO,
        )
        .expect("the test pack is valid")
    }

    /// #677 review: every start of a new version brings its sheets, not
    /// only a reload that took. A pack at its first version (reloaded
    /// never) that becomes a HUD style and then a plain pack again starts
    /// afresh each time, as another version: its sheets follow.
    #[test]
    fn a_pack_started_afresh_brings_its_sheets() {
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![Command::Pack(scripted_skins(
            &[(1, &[0])],
            Some("print('plain')"),
        ))]);
        assert_eq!(sheet_ids(&s), [1]);

        // A HUD style, picked: its sheets are never decoded.
        let mut style = unzipped(&scripted_skins(&[(1, &[0])], Some("print('style')")));
        style.manifest.hud_style = true;
        s.swap_in_pack(style, true);
        let choices = s.pack_list.pick_style(Some("test.skins".into()));
        s.apply_switches(choices);
        assert!(s.pack_host.runs_as_style("test.skins"));
        assert_eq!(sheet_ids(&s), Vec::<u16>::new(), "a style's");

        // A plain pack again, with another sheet: started afresh.
        s.swap_in_pack(
            unzipped(&scripted_skins(&[(2, &[0])], Some("print('plain')"))),
            true,
        );
        assert!(s.pack_host.is_running("test.skins"));
        assert_eq!(sheet_ids(&s), [2]);
    }

    /// #677 review: a version handed over while the pack is off in the
    /// Packs menu brings its sheets when the pack is turned back on.
    #[test]
    fn a_pack_turned_back_on_brings_the_sheets_of_its_new_version() {
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![Command::Pack(scripted_skins(
            &[(1, &[0])],
            Some("print('one')"),
        ))]);
        assert_eq!(sheet_ids(&s), [1]);
        s.pack_list.selected = 0;
        let off = s.pack_list.toggle_selected().expect("it switches off");
        s.apply_switches(vec![off]);
        assert!(s.pack_list.is_off("test.skins"));

        s.run_preview(vec![Command::QuietPack(scripted_skins(
            &[(2, &[0])],
            Some("print('two')"),
        ))]);
        assert_eq!(sheet_ids(&s), [1], "off: the new files wait");

        let on = s.pack_list.toggle_selected().expect("it switches on");
        s.apply_switches(vec![on]);
        assert!(s.pack_host.is_running("test.skins"));
        assert_eq!(sheet_ids(&s), [2], "on: the new version's");
    }

    /// #677 review: trying the player's skin on another ship respawns
    /// them where the arena puts the new ship; the second ship parks beside
    /// them again.
    #[test]
    fn the_second_ship_follows_the_player_to_a_new_ship() {
        use crate::game::preview::PAIR_PID;
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![Command::Pair, Command::Pack(skins(&[(1, &[2])]))]);
        s.keep_pair();
        let pid = PAIR_PID as u16;
        // Far from where the player's new ship will spawn.
        let i = s.world.ship_index(pid).expect("parked");
        let far = oss_sim::fixed::Pos::new(
            s.world.ships[i].pos.x + 2000 * oss_sim::fixed::POS_SCALE,
            s.world.ships[i].pos.y,
        );
        s.world.ships[i].pos = far;

        s.run_preview(vec![tried_skins(r#"{"me": {"ship": 2, "sheet": 1}}"#)]);
        s.keep_pair();
        assert_eq!(s.me().kind, 2);
        let i = s.world.ship_index(pid).expect("parked again");
        let (mx, my) = s.me().pos.to_f32();
        let (x, y) = s.world.ships[i].pos.to_f32();
        assert!((x - mx).hypot(y - my) <= 100.0, "beside the player");
    }

    fn tried_skins(json: &str) -> Command {
        Command::Skins(crate::game::preview::parse_skins(json).unwrap())
    }

    /// Rebuilds the atlas with the loaded sheets, as the next frame drawn
    /// does.
    fn redraw(s: &mut Sandbox) {
        let (art, _, _) = crate::game::art::load_full(
            &s.asset_dirs,
            None,
            &std::collections::HashMap::new(),
            &s.pack_sheets,
        )
        .expect("the atlas with the sheets");
        s.art = art;
    }

    /// Player `id`'s ship as drawn, a `kind` facing direction 7: the
    /// previewed pack's sheet `Some(id)`, or `None` for the stock ship.
    fn drawn(s: &Sandbox, id: u16, kind: u8) -> Option<u16> {
        let frame = s.ship_frame(id, kind, 7, 0);
        if frame == s.art.ship_rolled(kind, 7, 0) {
            return None;
        }
        (0..8).find(|&sheet| {
            s.art.pack_ship_rolled(super::LOCAL_PACK_IDX, sheet, 7, 0) == Some(frame)
        })
    }

    /// website#606: a tried skin is drawn through the zone's skin path:
    /// the previewed pack's sheet on the player's ship, which changes to
    /// the ship it is tried on; a sheet that is not a skin for that ship,
    /// or no such sheet, is drawn stock; `{}` takes it off.
    #[test]
    fn a_tried_skin_draws_the_previewed_pack_s_sheet() {
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![Command::Pack(skins(&[(1, &[0]), (2, &[1, 3])]))]);
        redraw(&mut s);
        let me = s.me_id;
        assert_eq!(drawn(&s, me, 0), None, "nothing tried");

        s.run_preview(vec![tried_skins(r#"{"me": {"ship": 0, "sheet": 1}}"#)]);
        assert_eq!(drawn(&s, me, 0), Some(1));

        // Tried on a Javelin, the player flies one, wearing it.
        s.run_preview(vec![tried_skins(r#"{"me": {"ship": 1, "sheet": 2}}"#)]);
        assert_eq!(s.me().kind, 1);
        assert_eq!(drawn(&s, me, 1), Some(2));

        // Not a skin for a Warbird, or no such sheet: stock.
        s.run_preview(vec![tried_skins(r#"{"me": {"ship": 0, "sheet": 2}}"#)]);
        assert_eq!(s.me().kind, 0);
        assert_eq!(drawn(&s, me, 0), None, "not in skin_ships");
        s.run_preview(vec![tried_skins(r#"{"me": {"ship": 0, "sheet": 9}}"#)]);
        assert_eq!(drawn(&s, me, 0), None, "no such sheet");

        s.run_preview(vec![tried_skins(r#"{"me": {"ship": 0, "sheet": 1}}"#)]);
        assert_eq!(drawn(&s, me, 0), Some(1));
        s.run_preview(vec![tried_skins("{}")]);
        assert_eq!(drawn(&s, me, 0), None, "taken off");
        assert!(s.tried_visuals.is_empty());
    }

    /// website#606: a reloaded pack keeps the tried skins, drawn from its
    /// new sheets: a sheet gone from the new version is drawn stock, and
    /// back when it returns. A pack run beside it brings no sheets.
    #[test]
    fn a_reloaded_pack_keeps_its_tried_skins() {
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![
            Command::Pack(skins(&[(1, &[0])])),
            tried_skins(r#"{"me": {"ship": 0, "sheet": 1}}"#),
        ]);
        redraw(&mut s);
        let me = s.me_id;
        assert_eq!(drawn(&s, me, 0), Some(1));

        s.run_preview(vec![Command::QuietPack(skins(&[(2, &[0])]))]);
        redraw(&mut s);
        assert_eq!(drawn(&s, me, 0), None, "sheet 1 is gone");
        assert!(s.tried_visuals.contains_key(&me), "still tried");

        s.run_preview(vec![Command::QuietPack(skins(&[(1, &[0]), (2, &[0])]))]);
        redraw(&mut s);
        assert_eq!(drawn(&s, me, 0), Some(1), "back");

        s.run_preview(vec![Command::Pack(versioned(1))]);
        redraw(&mut s);
        assert_eq!(drawn(&s, me, 0), Some(1), "another pack beside it");
    }

    /// website#606: the `"pair"` scene parks a second ship near the
    /// player's, on its own freq, turning a step every quarter second. It
    /// becomes the ship its tried skin is for, where it was, and wears it.
    #[test]
    fn the_pair_scene_parks_a_second_ship_that_wears_its_skin() {
        use crate::game::preview::PAIR_PID;
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![Command::Pair, Command::Pack(skins(&[(1, &[3])]))]);
        redraw(&mut s);
        s.keep_pair();
        let pid = PAIR_PID as u16;
        let i = s.world.ship_index(pid).expect("the second ship is there");
        let other = &s.world.ships[i];
        assert!(other.is_alive());
        assert_eq!((other.kind, other.freq), (0, 1));
        assert_ne!(other.freq, s.me().freq);
        let (mx, my) = s.me().pos.to_f32();
        let (x, y) = other.pos.to_f32();
        let at = other.pos;
        assert!((x - mx).hypot(y - my) <= 100.0, "in view");
        assert_eq!(drawn(&s, pid, 0), None, "no skin tried");

        let before = s.world.ships[i].direction();
        s.world.tick += super::PAIR_TICKS_PER_STEP;
        s.keep_pair();
        assert_eq!(s.world.ships[i].direction(), (before + 1) % 40, "turning");

        s.run_preview(vec![tried_skins(r#"{"other": {"ship": 3, "sheet": 1}}"#)]);
        s.keep_pair();
        let i = s.world.ship_index(pid).unwrap();
        assert_eq!(s.world.ships[i].kind, 3);
        assert_eq!(s.world.ships[i].pos, at, "where it was");
        assert_eq!(drawn(&s, pid, 3), Some(1));
        assert_eq!(
            drawn(&s, s.me_id, s.me().kind),
            None,
            "the player wears none"
        );
    }

    /// The `"solo"` scene has no second ship, though a skin is tried on it.
    #[test]
    fn the_solo_scene_has_no_second_ship() {
        let mut s = Sandbox::for_test();
        s.preview();
        s.run_preview(vec![
            Command::Pack(skins(&[(1, &[0])])),
            tried_skins(r#"{"other": {"ship": 0, "sheet": 1}}"#),
        ]);
        s.keep_pair();
        assert_eq!(s.world.ships.len(), 1);
    }

    fn reloaded_lines(s: &Sandbox) -> usize {
        s.pack_host
            .console_text()
            .iter()
            .filter(|l| l.contains("reloaded version"))
            .count()
    }

    /// oss-client#600: `QuietPack` reaches the quiet reload: the new
    /// version runs and the console gets no "reloaded" line. `Pack` gets
    /// the line.
    #[test]
    fn a_quiet_reload_says_nothing_and_a_loud_one_says_so() {
        let mut s = Sandbox::for_test();
        s.run_preview(vec![Command::Pack(versioned(1))]);
        assert_eq!(said(&s, "running"), ["running 1"]);

        s.run_preview(vec![Command::QuietPack(versioned(2))]);
        assert_eq!(said(&s, "running"), ["running 1", "running 2"]);
        assert_eq!(reloaded_lines(&s), 0, "{:?}", s.pack_host.console_text());

        s.run_preview(vec![Command::Pack(versioned(3))]);
        assert_eq!(said(&s, "running")[2], "running 3");
        assert_eq!(reloaded_lines(&s), 1, "{:?}", s.pack_host.console_text());
    }

    /// A pack for the style tests: `test.style` version `1.0.<v>`, a HUD
    /// style if `hud_style`, whose script prints what `oss.send` is and
    /// whose `[stock_sheets]` give an all-red `hlthbar`.
    fn style_pack(hud_style: bool, v: u32) -> Vec<u8> {
        named_style_pack("test.style", hud_style, v)
    }

    /// [`style_pack`] under `pack_id`; its script prints the id too, unless
    /// it is `test.style`.
    fn named_style_pack(pack_id: &str, hud_style: bool, v: u32) -> Vec<u8> {
        let img = oss_assets::Image::filled(232, 28, [200, 0, 0, 255]).unwrap();
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 232, 28);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header()
                .unwrap()
                .write_image_data(&img.rgba)
                .unwrap();
        }
        let who = match pack_id {
            "test.style" => String::new(),
            other => format!("{other} "),
        };
        let script = format!("print('send {who}{v} ' .. type(oss.send))").into_bytes();
        let hash = |d: &[u8]| oss_session::pack::hex(&oss_session::pack::sha256(d));
        let manifest = format!(
            "pack_id = \"{pack_id}\"\nversion = \"1.0.{v}\"\napi_version = 2\n\
             name = \"Test\"\ndescription = \"A test.\"\nauthors = [\"Tester\"]\n\
             license = \"MIT\"\nhud_style = {hud_style}\n\n\
             [stock_sheets]\nhlthbar = \"assets/img/hlthbar.png\"\n\n\
             [files]\n\"assets/img/hlthbar.png\" = \"{}\"\n\"scripts/main.lua\" = \"{}\"\n",
            hash(&png),
            hash(&script)
        );
        zip(&[
            ("manifest.toml", manifest.into_bytes()),
            ("assets/img/hlthbar.png", png),
            ("scripts/main.lua", script),
        ])
    }

    /// The `hlthbar` the HUD is drawn with now, if a pack gives one: its
    /// top left pixel.
    fn hlthbar(s: &mut Sandbox) -> Option<[u8; 4]> {
        s.note_sheet_packs();
        let (sheets, _) = s.sheet_overrides();
        sheets.get("hlthbar").map(|i| i.pixel(0, 0).unwrap())
    }

    /// oss-client#673: a HUD style handed to the preview runs as the style,
    /// picked for the visit: the HUD part of the API only (`oss.send` is
    /// nil), its HUD sheet drawn. The pick isn't saved, and a new version
    /// handed over runs as the style too.
    #[test]
    fn a_previewed_hud_style_runs_as_the_style() {
        let mut s = Sandbox::for_test();
        assert_eq!(hlthbar(&mut s), None);
        s.run_preview(vec![Command::Pack(style_pack(true, 1))]);
        assert_eq!(said(&s, "send"), ["send 1 nil"]);
        assert_eq!(s.pack_list.picked_style(), Some("test.style"));
        assert!(s.pack_list.prefs.styles.is_empty(), "not saved");
        assert_eq!(hlthbar(&mut s), Some([200, 0, 0, 255]));

        s.run_preview(vec![Command::Pack(style_pack(true, 2))]);
        assert_eq!(said(&s, "send"), ["send 1 nil", "send 2 nil"]);
        assert_eq!(hlthbar(&mut s), Some([200, 0, 0, 255]));
    }

    /// The player's saved pick stays as it was while the preview tries a
    /// style, and the player's own pick in the HUD menu replaces the
    /// visit's: picking none stops the tried style.
    #[test]
    fn a_previewed_hud_style_leaves_the_saved_pick() {
        let mut s = Sandbox::for_test();
        s.pack_list
            .prefs
            .styles
            .insert("offline".into(), "test.other".into());
        s.run_preview(vec![Command::Pack(style_pack(true, 1))]);
        assert_eq!(said(&s, "send"), ["send 1 nil"]);
        assert_eq!(s.pack_list.picked_style(), Some("test.style"));
        assert_eq!(
            s.pack_list.prefs.styles.get("offline").map(String::as_str),
            Some("test.other")
        );

        let choices = s.pack_list.pick_style(None);
        s.apply_switches(choices);
        assert_eq!(s.pack_list.picked_style(), None);
        assert!(!s.pack_host.any_running("test.style"));
        assert_eq!(hlthbar(&mut s), None);
    }

    /// A style the preview tried before, handed over again after another
    /// style, starts once, from the new files: the old version never runs
    /// again. The other style stops.
    #[test]
    fn a_style_tried_again_starts_from_its_new_files() {
        let mut s = Sandbox::for_test();
        s.run_preview(vec![
            Command::Pack(named_style_pack("test.one", true, 1)),
            Command::Pack(named_style_pack("test.two", true, 1)),
            Command::Pack(named_style_pack("test.one", true, 2)),
        ]);
        assert_eq!(
            said(&s, "send"),
            [
                "send test.one 1 nil",
                "send test.two 1 nil",
                "send test.one 2 nil"
            ]
        );
        assert_eq!(s.pack_list.picked_style(), Some("test.one"));
        assert!(!s.pack_host.any_running("test.two"));
    }

    /// A previewed pack that becomes a HUD style in a new version runs as
    /// the style from then on, in place of the player's saved style, and as
    /// an ordinary pack again when it stops being one: the pick for the
    /// visit goes with it, and the saved style runs again.
    #[test]
    fn a_previewed_pack_becoming_a_style_and_back() {
        use oss_session::pack::{API_VERSION, validate_archive};
        let mut s = Sandbox::for_test();
        // The player's own style here, already running.
        let saved = validate_archive(
            &named_style_pack("test.saved", true, 1),
            API_VERSION,
            oss_proto::ext::PROTO,
        )
        .unwrap();
        s.pack_list
            .prefs
            .styles
            .insert("offline".into(), "test.saved".into());
        s.packs.push(saved.clone());
        assert!(s.pack_list.local(&saved, super::LOCAL_PACK_IDX));
        s.start_pack(&saved, super::LOCAL_PACK_IDX);

        s.run_preview(vec![Command::Pack(style_pack(false, 1))]);
        assert!(s.pack_host.any_running("test.saved"));
        s.run_preview(vec![Command::Pack(style_pack(true, 2))]);
        assert_eq!(s.pack_list.picked_style(), Some("test.style"));
        assert!(!s.pack_host.any_running("test.saved"));
        s.run_preview(vec![Command::Pack(style_pack(false, 3))]);
        assert_eq!(
            said(&s, "send"),
            [
                "send test.saved 1 nil",
                "send 1 function",
                "send 2 nil",
                "send 3 function",
                "send test.saved 1 nil"
            ]
        );
        assert_eq!(s.pack_list.picked_style(), Some("test.saved"));
        assert!(s.pack_host.any_running("test.saved"));
    }

    /// A pack that isn't a HUD style runs in the preview as before: the
    /// whole API, and no style is picked.
    #[test]
    fn a_previewed_pack_that_isnt_a_style_runs_as_before() {
        let mut s = Sandbox::for_test();
        s.run_preview(vec![Command::Pack(style_pack(false, 1))]);
        assert_eq!(said(&s, "send"), ["send 1 function"]);
        assert_eq!(s.pack_list.picked_style(), None);
    }
}

/// Pack widgets driven through a game session's own input path: keys go in
/// through [`InputState`] and [`Sandbox::update`], as the window sends them.
#[cfg(all(test, feature = "scripts"))]
mod session_tests {
    use oss_sandbox::Layer;
    use oss_sandbox::client::Screen;
    use winit::keyboard::KeyCode;

    use super::Sandbox;
    use crate::game::input::{Action, Binding, InputState, Mods, Stroke};
    use crate::game::packs::View;

    const VIEW: View = View {
        cam: (8192.0, 8192.0),
        world: (640.0, 400.0),
        hud: (640.0, 400.0),
        zoom: 1.0,
    };

    /// A game with `source` running as a loaded API 2 pack.
    fn session(source: &str) -> (Sandbox, InputState) {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        pack.manifest.pack_id = "test.widgets".into();
        pack.manifest.name = "Test".into();
        pack.manifest.api_version = 2;
        pack.files = std::collections::BTreeMap::from([(
            "scripts/main.lua".to_string(),
            source.as_bytes().to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        let mut s = Sandbox::for_test();
        s.pack_pending.push(pack);
        let mut input = InputState::default();
        frame(&mut s, &mut input);
        (s, input)
    }

    /// One frame: the update, then the packs' HUD hooks as the frame draws
    /// them.
    fn frame(s: &mut Sandbox, input: &mut InputState) {
        s.update(input);
        s.pack_host.set_view(VIEW);
        let out = s
            .pack_host
            .draw_hooks(Layer::Hud, Screen::new(640.0, 400.0, 1.0));
        s.pack_requests(out);
    }

    /// A key pressed and let go, in one frame.
    fn tap(s: &mut Sandbox, input: &mut InputState, stroke: Stroke) {
        input.press(stroke);
        frame(s, input);
        if let Some(k) = stroke.key {
            input.release(k);
        }
    }

    fn console(s: &Sandbox) -> Vec<String> {
        s.pack_host.console_text()
    }

    /// An ignored player's line, arriving as the zone sends it, reaches the
    /// packs but not the chat; another player's line reaches both.
    #[test]
    fn an_ignored_players_line_reaches_packs_but_not_the_chat() {
        let (mut s, mut input) = session("function on_chat(ev) print('heard ' .. ev.text) end");
        s.chat_filters.toggle("bob");
        let shown =
            |s: &Sandbox, text: &str| s.chat.lines(200, 100).iter().any(|l| l.text.contains(text));
        s.receive_chat(
            oss_session::chat_type::PUBLIC,
            3,
            Some("Bob".into()),
            "from bob".into(),
        );
        s.receive_chat(
            oss_session::chat_type::PUBLIC,
            4,
            Some("Ann".into()),
            "from ann".into(),
        );
        frame(&mut s, &mut input);
        assert!(!shown(&s, "from bob"), "the ignored line was shown");
        assert!(shown(&s, "from ann"));
        let heard = console(&s);
        assert!(
            heard.iter().any(|l| l.ends_with("heard from bob")),
            "{heard:?}"
        );
        assert!(
            heard.iter().any(|l| l.ends_with("heard from ann")),
            "{heard:?}"
        );
    }

    /// A field that asks for focus once F8, the pack's key, has been
    /// pressed, and a panel, so digits go to the pack. F9 takes the key
    /// capture, F10 gives it back.
    const FIELD: &str = "oss.bind_key('F8') oss.bind_key('F9') oss.bind_key('F10')
local text, want = '', false
function on_ui_event(ev)
  if ev.kind == 'key' and ev.down and ev.key == 'F8' then want = true end
  if ev.kind == 'key' and ev.down and ev.key == 'F9' then print('capture ' .. tostring(oss.capture_keys())) end
  if ev.kind == 'key' and ev.down and ev.key == 'F10' then oss.release_keys() end
  if ev.kind == 'change' and ev.id == 'name' then text = ev.value; print('change ' .. ev.value) end
  if ev.kind == 'key' and ev.down and ev.key == '1' then print('digit 1') end
end
function on_draw_hud(ui)
  ui.panel(400, 300, 100, 40, { title = 'Panel' })
  ui.input('name', 10, 40, 120, text, { focus = want })
end";

    /// While the HUD menu or its editor is up no pack gets a key, even one
    /// it bound; with it closed, the key is the pack's again.
    #[test]
    fn no_pack_hears_a_key_while_the_hud_menu_is_up() {
        let (mut s, mut input) = session(
            "oss.bind_key('F9')
function on_ui_event(ev)
  if ev.kind == 'key' and ev.down then print('key ' .. ev.key) end
end",
        );
        s.open_hud_menu();
        tap(&mut s, &mut input, Stroke::press(KeyCode::F9));
        let heard = |s: &Sandbox| console(s).iter().any(|l| l.ends_with("key F9"));
        assert!(!heard(&s), "{:?}", console(&s));
        tap(&mut s, &mut input, Stroke::press(KeyCode::Escape));
        assert!(!s.client_menu_open(), "Esc closed it");
        tap(&mut s, &mut input, Stroke::press(KeyCode::F9));
        assert!(heard(&s), "{:?}", console(&s));
    }

    /// The field's own key is what lets `focus = true` work here: the test
    /// below would prove nothing if it did not.
    fn focuses_on_f8(s: &mut Sandbox, input: &mut InputState) {
        tap(s, input, Stroke::press(KeyCode::F8));
        assert!(s.pack_host.field_focused(), "a fresh press of a bound key");
    }

    /// A digit sent to a pack's panel never lets the field take focus, even
    /// with the pack asking for it.
    #[test]
    fn a_digit_for_a_pack_panel_never_gives_focus() {
        let (mut s, mut input) = session(FIELD);
        focuses_on_f8(&mut s, &mut input);
        tap(&mut s, &mut input, Stroke::press(KeyCode::Escape));
        assert!(!s.pack_host.field_focused(), "Esc gave focus back");
        tap(
            &mut s,
            &mut input,
            Stroke::press(KeyCode::Digit1).typing('1'),
        );
        assert!(
            console(&s).iter().any(|l| l.ends_with("digit 1")),
            "the panel took it"
        );
        assert!(!s.pack_host.field_focused());
        assert!(s.chat.input.is_empty(), "and it started no chat line");
    }

    /// A non-empty chat line, typed through the game, blocks `focus = true`,
    /// even after the pack's own key.
    #[test]
    fn a_chat_line_blocks_focus() {
        let (mut s, mut input) = session(FIELD);
        tap(&mut s, &mut input, Stroke::text('x'));
        assert!(!s.chat.input.is_empty(), "the chat line is open");
        tap(&mut s, &mut input, Stroke::press(KeyCode::F8));
        assert!(!s.pack_host.field_focused());
        tap(
            &mut s,
            &mut input,
            Stroke::press(KeyCode::Backspace).typing('\u{8}'),
        );
        assert!(s.chat.input.is_empty(), "the line is empty again");
        focuses_on_f8(&mut s, &mut input);
    }

    /// A key capture held while a bound key is pressed blocks focus; once it
    /// is given back, the bound key works.
    #[test]
    fn a_held_capture_blocks_focus() {
        let (mut s, mut input) = session(FIELD);
        tap(&mut s, &mut input, Stroke::press(KeyCode::F9));
        assert!(s.pack_host.capture_held(), "{:?}", console(&s));
        tap(&mut s, &mut input, Stroke::press(KeyCode::F8));
        assert!(
            !s.pack_host.field_focused(),
            "a bound key under the capture"
        );
        assert!(s.pack_host.capture_held());
        tap(&mut s, &mut input, Stroke::press(KeyCode::KeyA).typing('a'));
        assert!(!s.pack_host.field_focused(), "a captured letter");
        tap(&mut s, &mut input, Stroke::press(KeyCode::F10));
        assert!(!s.pack_host.capture_held());
        focuses_on_f8(&mut s, &mut input);
    }

    /// A numpad digit, under a held capture, reaches the pack as the digit
    /// and keeps the capture: it is a number, not the start of a message.
    #[test]
    fn a_numpad_digit_under_a_capture_is_the_packs_digit() {
        let (mut s, mut input) = session(FIELD);
        tap(&mut s, &mut input, Stroke::press(KeyCode::F9));
        assert!(s.pack_host.capture_held(), "{:?}", console(&s));
        tap(
            &mut s,
            &mut input,
            Stroke::press(KeyCode::Numpad1).typing('1'),
        );
        assert!(
            console(&s).iter().any(|l| l.ends_with("digit 1")),
            "{:?}",
            console(&s)
        );
        assert!(s.pack_host.capture_held(), "the capture is still held");
        assert!(s.chat.input.is_empty(), "and nothing reached the chat line");
    }

    /// A letter the player has bound to a game action still types into a
    /// focused field, and does not do its game action meanwhile, even as the
    /// first key after `focus = true` took focus.
    #[test]
    fn a_bound_letter_types_into_a_focused_field() {
        let (mut s, mut input) = session(FIELD);
        input.bindings.add(
            Action::HidePackWidgets,
            Binding {
                key: KeyCode::KeyA,
                mods: Mods::None,
            },
        );
        focuses_on_f8(&mut s, &mut input);
        input.press(Stroke::press(KeyCode::KeyA).typing('a'));
        input.press(Stroke::press(KeyCode::KeyB).typing('b'));
        frame(&mut s, &mut input);
        assert!(!s.pack_host.widgets_hidden(), "A did not hide the widgets");
        assert!(s.pack_host.field_focused());
        assert!(
            console(&s).iter().any(|l| l.ends_with("change ab")),
            "{:?}",
            console(&s)
        );
        assert!(s.chat.input.is_empty(), "nothing reached the chat line");
        // With the field left, A is the game's again.
        input.release(KeyCode::KeyA);
        tap(&mut s, &mut input, Stroke::press(KeyCode::Escape));
        tap(&mut s, &mut input, Stroke::press(KeyCode::KeyA).typing('a'));
        assert!(s.pack_host.widgets_hidden());
    }

    /// Ctrl+H, pressed through the game, hides every pack's widgets and
    /// ends a field's focus; pressed again it shows them.
    #[test]
    fn ctrl_h_hides_widgets() {
        let (mut s, mut input) = session(FIELD);
        focuses_on_f8(&mut s, &mut input);
        input.press(Stroke::press(KeyCode::ControlLeft));
        tap(
            &mut s,
            &mut input,
            Stroke::press(KeyCode::KeyH).typing('\u{8}'),
        );
        assert!(s.pack_host.widgets_hidden());
        assert!(!s.pack_host.field_focused());
        tap(
            &mut s,
            &mut input,
            Stroke::press(KeyCode::KeyH).typing('\u{8}'),
        );
        assert!(!s.pack_host.widgets_hidden());
    }

    /// A click the client takes for itself, on a link in the chat log or on
    /// the arena list, still ends a field's focus, and the pack is told.
    #[test]
    fn a_click_on_a_link_ends_focus() {
        let (mut s, mut input) = session(FIELD);
        focuses_on_f8(&mut s, &mut input);
        s.link_spots.push((
            crate::game::start_spots::Rect::new(500.0, 10.0, 80.0, 12.0),
            "https://example.org".into(),
        ));
        assert_eq!(s.click(510.0, 15.0), None);
        assert!(s.link_prompt.is_some(), "the link took the click");
        assert!(!s.pack_host.field_focused());
    }

    /// The wheel over a pack's list is the pack's, except while a client
    /// menu or the help is up.
    #[test]
    fn the_wheel_is_never_a_packs_under_a_menu() {
        let (mut s, _) = session(
            "local rows = {}
for i = 1, 40 do rows[i] = 'row ' .. i end
function on_draw_hud(ui) ui.list('l', 10, 40, 180, 100, rows) end",
        );
        s.menu = true;
        assert!(!s.wheel(20.0, 50.0, -1.0), "the menu");
        s.menu = false;
        s.help_open = true;
        assert!(!s.wheel(20.0, 50.0, -1.0), "the help");
        s.help_open = false;
        assert!(s.wheel(20.0, 50.0, -1.0));
    }

    /// The scene packs see is the game's own: the player's ship, and a
    /// cloaked, stealthy enemy beside it only with X-radar.
    #[test]
    fn the_pack_scene_comes_from_the_game() {
        let (mut s, _) = session(FIELD);
        let me = s.world.ship_index(s.me_id).expect("the player's ship");
        let at = s.world.ships[me].pos;
        let enemy = s.world.add_ship(2, 3, 1);
        s.world.ships[enemy].pos = at;
        s.world.ships[enemy].toggles |= oss_sim::toggle::CLOAK | oss_sim::toggle::STEALTH;
        let scene = s.pack_scene(Some(me));
        assert_eq!(scene.ships(), [(me, true)], "the enemy is absent");
        s.world.ships[me].toggles |= oss_sim::toggle::XRADAR;
        let scene = s.pack_scene(Some(me));
        assert_eq!(
            scene.ships(),
            [(me, true), (enemy, true)],
            "X-radar shows it"
        );
    }

    /// A pack the zone requires ranks first on the HUD slot board even when
    /// no pack runs a script (#606): of two packs of art that both move the
    /// radar, the required one has it, though it started second.
    #[test]
    fn a_required_pack_with_no_script_outranks_an_earlier_one() {
        use crate::game::pack_list::{Row, Source, State};
        use oss_sandbox::hud_slots::{Classic, Rect, Seen, Slot};

        let art = |id: &str, anchor: &str| {
            let dir =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
            let mut pack = oss_session::pack::load_local(&dir).expect("a pack to start from");
            let text = format!(
                "pack_id = \"{id}\"\nversion = \"1.0.0\"\napi_version = 2\nname = \"{id}\"\n\
                 description = \"Art.\"\n[[hud_slot]]\nname = \"radar\"\nplace = {{ anchor = \"{anchor}\" }}\n"
            );
            pack.manifest = oss_session::pack::validate_manifest(&text, 2, u8::MAX).unwrap();
            pack.entry = None;
            pack.files.clear();
            pack
        };
        let row = |id: &str, pack_idx: u16, required: bool| Row {
            pack_id: id.into(),
            version: "1.0.0".into(),
            name: id.into(),
            authors: String::new(),
            size: 0,
            required,
            pack_idx,
            source: Source::Downloaded,
            state: State::On,
            muted: false,
            letter_off: false,
            cosmetic: false,
            hud_style: false,
            has_script: false,
            signed: false,
            entry: None,
        };

        let mut s = crate::game::sandbox::Sandbox::for_test();
        let mut classic = Classic {
            screen: (640, 480),
            ..Classic::default()
        };
        classic.rects[Slot::Radar as usize] = Rect::new(526, 366, 114, 114);
        s.pack_host
            .hud_board()
            .set_view(classic, &Default::default());
        s.pack_list.rows = vec![row("test.first", 1, false), row("test.zone", 2, true)];
        s.pack_host
            .start(&art("test.first", "tl"), 1, Default::default());
        s.pack_host
            .start(&art("test.zone", "bl"), 2, Default::default());
        assert!(!s.pack_host.any(), "no script runs");
        s.tick_packs(1.0 / 60.0);
        let board = s.pack_host.hud_board();
        assert_eq!(board.slot("test.zone", "radar").unwrap().by, Seen::You);
        assert_eq!(board.slot("test.first", "radar").unwrap().by, Seen::Pack);
    }
}

#[cfg(all(test, feature = "scripts"))]
mod action_keys {
    use std::collections::BTreeMap;

    use winit::keyboard::KeyCode;

    use crate::game::input::Stroke;
    use crate::game::sandbox::Sandbox;

    /// A pack action's key (lua-client-api 0.19.0) fires the action, but
    /// not while the menu has the keys: then it goes on as any key.
    #[test]
    fn an_action_key_fires_its_action_but_not_with_the_menu_up() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        pack.manifest.pack_id = "test.action".into();
        pack.files = BTreeMap::from([(
            "scripts/main.lua".to_string(),
            b"function on_load() oss.action('go', {label = 'Go', key = 'F9'}) end\n\
              function on_ui_event(ev) print(ev.kind .. ' ' .. ev.id) end"
                .to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        let mut s = Sandbox::for_test();
        let reserved = s.pack_reserved.clone();
        s.pack_host.start(&pack, 3, reserved);
        let f9 = || vec![Stroke::press(KeyCode::F9)];
        let fired = |s: &Sandbox| {
            s.pack_host
                .console_text()
                .iter()
                .any(|l| l.ends_with("action go"))
        };
        // Each of the client's menus, pages and prompts that takes the keys
        // keeps it: it goes on as any key, and nothing fires.
        type Open = fn(&mut Sandbox, bool);
        let opens: [(&str, Open); 8] = [
            ("the menu", |s, on| s.menu = on),
            ("help", |s, on| s.help_open = on),
            ("the pack list", |s, on| s.pack_list.open = on),
            ("the news", |s, on| s.news_open = on),
            ("the arena settings", |s, on| {
                s.arena_settings = on.then(|| {
                    crate::game::arena_settings::ArenaSettingsUi::new("0", "", Vec::new())
                });
            }),
            ("the banner editor", |s, on| {
                s.banner_editor = on.then(|| {
                    crate::game::banner_editor::BannerEditor::new(&[[0; 3]; 256], None, 16)
                });
            }),
            ("the link prompt", |s, on| {
                s.link_prompt = on.then(|| "https://example.org".to_string());
            }),
            ("the arena list", |s, on| {
                s.arena_list =
                    on.then(|| crate::game::sandbox::arenas::ArenaList::new(Vec::new(), None));
            }),
        ];
        for (name, open) in opens {
            open(&mut s, true);
            assert_eq!(s.route_pack_keys(f9()).len(), 1, "{name} keeps it");
            assert!(!fired(&s), "{name}");
            open(&mut s, false);
        }
        assert!(s.route_pack_keys(f9()).is_empty(), "the action takes it");
        assert!(fired(&s), "{:?}", s.pack_host.console_text());
    }

    /// A pack's bound key pressed while the player is writing a message
    /// (text on the chat line, or typed earlier in the same frame) still
    /// reaches the pack, but `oss.capture_keys` refuses: the letters that
    /// follow are the message's, and nothing the pack hands back can wipe
    /// it.
    #[test]
    fn a_bound_key_cannot_take_the_letters_from_a_message_being_written() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        pack.manifest.pack_id = "test.capture".into();
        pack.files = BTreeMap::from([(
            "scripts/main.lua".to_string(),
            b"function on_load() assert(oss.bind_key('F8')) assert(oss.bind_key('F9')) end
              function on_ui_event(ev)
                if ev.kind == 'key' and ev.down and ev.key == 'F8' then
                  print('captured ' .. tostring(oss.capture_keys()))
                  oss.release_keys()
                elseif ev.kind == 'key' and ev.down and ev.key == 'F9' then
                  print('captured ' .. tostring(oss.capture_keys()))
                end
              end"
            .to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        let mut s = Sandbox::for_test();
        let reserved = s.pack_reserved.clone();
        s.pack_host.start(&pack, 3, reserved);
        let said = |s: &Sandbox| -> Vec<String> {
            s.pack_host
                .console_text()
                .iter()
                .filter(|l| l.contains("captured "))
                .cloned()
                .collect()
        };
        let f8 = Stroke::press(KeyCode::F8);

        // Text on the line: the key reaches the pack, the capture is refused.
        s.chat.input = "hello".into();
        assert!(s.route_pack_keys(vec![f8]).is_empty(), "the pack's key");
        assert!(
            said(&s)
                .last()
                .is_some_and(|l| l.ends_with("captured false")),
            "{:?}",
            said(&s)
        );

        // Typed in the same frame, before it reached the line.
        s.chat.input.clear();
        let kept = s.route_pack_keys(vec![Stroke::text('h'), f8]);
        assert_eq!(kept.len(), 1, "the character goes on to the line");
        assert!(
            said(&s)
                .last()
                .is_some_and(|l| l.ends_with("captured false")),
            "{:?}",
            said(&s)
        );

        // A key that types, in the same frame.
        let h = Stroke::press(KeyCode::KeyH).typing('h');
        assert_eq!(s.route_pack_keys(vec![h, f8]).len(), 1);
        assert!(
            said(&s)
                .last()
                .is_some_and(|l| l.ends_with("captured false")),
            "{:?}",
            said(&s)
        );

        // An empty line: the capture is the pack's.
        assert!(s.route_pack_keys(vec![f8]).is_empty());
        assert!(
            said(&s)
                .last()
                .is_some_and(|l| l.ends_with("captured true")),
            "{:?}",
            said(&s)
        );

        // A pack holding the capture when text reaches the line (another
        // pack put it there) keeps it: calling again returns true.
        let f9 = Stroke::press(KeyCode::F9);
        assert!(s.route_pack_keys(vec![f9]).is_empty());
        assert!(s.pack_host.capture_held());
        s.chat.input = "from another pack".into();
        assert!(s.route_pack_keys(vec![f9]).is_empty());
        assert!(
            said(&s)
                .last()
                .is_some_and(|l| l.ends_with("captured true")),
            "{:?}",
            said(&s)
        );
        assert!(s.pack_host.capture_held());
    }

    /// oss-client#698: one pack holds the key capture and another puts text
    /// on the chat line. The holder's capture ends first (reason `client`),
    /// and the other pack's text takes the line; the holder, whose
    /// `chat_input` is refused outside the player's own input, can't put
    /// anything over it. Then: a typing release is the player writing a
    /// message, so the holder can't take the capture back in it.
    #[test]
    fn another_packs_text_ends_a_held_capture_first() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let load = |id: &str, source: &str| {
            let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
            pack.manifest.pack_id = id.into();
            pack.files =
                BTreeMap::from([("scripts/main.lua".to_string(), source.as_bytes().to_vec())]);
            pack.entry = Some("scripts/main.lua".into());
            pack
        };
        // The holder takes the letters on F8 and, on any release, says why,
        // tries to hand back what it held, and tries to take the letters
        // again.
        let holder = load(
            "test.holder",
            "function on_load() assert(oss.bind_key('F8')) end
             function on_ui_event(ev)
               if ev.kind == 'key' and ev.down and ev.key == 'F8' then
                 assert(oss.capture_keys())
               elseif ev.kind == 'release' then
                 print('released ' .. ev.reason)
                 local ok, got = pcall(oss.capture_keys)
                 print('again ' .. tostring(ok and got))
                 ok, got = pcall(oss.chat_input, 'held')
                 print('handed ' .. tostring(ok and got))
               end
             end",
        );
        // The other puts a line on F9.
        let other = load(
            "test.other",
            "function on_load() assert(oss.bind_key('F9')) end
             function on_ui_event(ev)
               if ev.kind == 'key' and ev.down and ev.key == 'F9' then
                 oss.chat_input(':Pilot2:')
               end
             end",
        );
        let mut s = Sandbox::for_test();
        let reserved = s.pack_reserved.clone();
        s.pack_host.start(&holder, 3, reserved.clone());
        s.pack_host.start(&other, 4, reserved);
        assert!(
            s.route_pack_keys(vec![Stroke::press(KeyCode::F8)])
                .is_empty()
        );
        assert!(s.pack_host.capture_held());

        assert!(
            s.route_pack_keys(vec![Stroke::press(KeyCode::F9)])
                .is_empty()
        );
        assert!(!s.pack_host.capture_held(), "the holder's capture ended");
        assert_eq!(s.chat.input, ":Pilot2:", "the other pack's text is last");
        let said = s.pack_host.console_text();
        let tail = |n: usize| said[said.len() - n..].to_vec();
        assert!(tail(3)[0].ends_with("released client"), "{said:?}");
        assert!(
            tail(3)[2].ends_with("handed false"),
            "no hand-back: {said:?}"
        );

        // A typing release: the Space goes on to the line after it, and the
        // holder can't take the letters back.
        s.chat.input.clear();
        assert!(
            s.route_pack_keys(vec![Stroke::press(KeyCode::F8)])
                .is_empty()
        );
        assert!(s.pack_host.capture_held());
        let space = Stroke::press(KeyCode::Space).typing(' ');
        assert_eq!(s.route_pack_keys(vec![space]).len(), 1, "the Space types");
        let said = s.pack_host.console_text();
        let tail = said[said.len() - 3..].to_vec();
        assert!(tail[0].ends_with("released typing"), "{said:?}");
        assert!(!tail[1].ends_with("again true"), "{said:?}");
        assert!(!s.pack_host.capture_held(), "{said:?}");
    }

    /// While Settings is up the game runs on an idle input with the player's
    /// own bindings: an action on a key the player freed of its game control
    /// (Rocket moved off F3) keeps it, and its saved binding stays.
    #[test]
    fn an_action_on_a_key_the_player_freed_survives_the_settings_screen() {
        use crate::game::input::{Action, Binding, InputState, Mods};
        use crate::game::packs::Shown;

        let mut input = InputState::new(Default::default());
        input.bindings.set(
            Action::Rocket,
            vec![Binding {
                key: KeyCode::F12,
                mods: Mods::Any,
            }],
        );
        let mut s = Sandbox::for_test();
        s.update_pack_reserved(&input);
        assert!(!s.pack_reserved.contains("F3"), "the player freed F3");
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = oss_session::pack::load_local(&dir).expect("the example pack loads");
        pack.manifest.pack_id = "test.action".into();
        pack.files = BTreeMap::from([(
            "scripts/main.lua".to_string(),
            b"function on_load() oss.action('go', {label = 'Go', key = 'F3'}) end".to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        let reserved = s.pack_reserved.clone();
        s.pack_host.start(&pack, 3, reserved);
        let key = |s: &Sandbox| {
            s.pack_host.actions()[0]
                .2
                .get("go")
                .and_then(|a| a.key.clone())
        };
        assert_eq!(key(&s).as_deref(), Some("F3"));

        // Settings opens: the frames run on the idle input.
        s.update_pack_reserved(&crate::app::idle_input(&input));
        let reserved = s.pack_reserved.clone();
        s.pack_host
            .tick(1.0, None, &[], Shown::default(), None, &reserved);
        assert!(!reserved.contains("F3"));
        assert_eq!(key(&s).as_deref(), Some("F3"), "the action keeps F3");
    }
}
