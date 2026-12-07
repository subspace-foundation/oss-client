//! What the game gives pack scripts: what they may see, their keys and
//! clicks, their drawing, and carrying out what they ask for.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use web_time::Instant;

use oss_sandbox::Layer;
use oss_sandbox::client::{ChatKind, Command, GameEvent, Player, Screen};
use oss_session::chat_type;
use oss_sim::fixed::{ENERGY_SCALE, VEL_SCALE};
use oss_sim::toggle;

use super::{HEARING_RANGE, Sandbox};
use crate::game::hud;
use crate::game::input::{Action, InputState, Stroke, key_name};
use crate::game::packs::{self, Request, View};
use crate::game::view::Canvas;
use crate::gfx::Renderer;

/// The `pack_idx` a pack loaded with `--pack` sends on. The zone never lists
/// a pack on it, so its sends go nowhere; it is for trying a pack out.
pub(super) const LOCAL_PACK_IDX: u16 = 0xFFFE;

/// How often `--pack-watch` looks at the packs' files.
const WATCH_EVERY: Duration = Duration::from_millis(500);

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
        let id = pack.manifest.pack_id.clone();
        match self.packs.iter_mut().find(|p| p.manifest.pack_id == id) {
            Some(old) => *old = pack.clone(),
            None => self.packs.push(pack.clone()),
        }
        if self.pack_list.is_off(&id) {
            // Turned off in the Packs menu: the new files wait until it is on.
            return;
        }
        if self.pack_host.has(&id) {
            let out = self.pack_host.reload(&pack);
            self.pack_requests(out);
            if self.pack_host.any_running(&id) {
                self.pack_list.restarted(&id);
            }
        } else {
            self.start_pack(&pack, LOCAL_PACK_IDX);
        }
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
                    key,
                    data,
                    volume,
                    at,
                } => {
                    let (mut gain, mut pan) = (volume, 0.0);
                    if let Some((x, y)) = at {
                        let (mx, my) = self.camera(0.0);
                        let (dx, dy) = (x - mx, y - my);
                        gain *= (1.0 - (dx * dx + dy * dy).sqrt() / HEARING_RANGE).max(0.0);
                        pan = (dx / 600.0).clamp(-0.8, 0.8);
                    }
                    if let Some(a) = self.audio.as_mut() {
                        a.play_data(&key, &data, gain, pan);
                    }
                }
                Request::Message { text, color } => self.message(text, color),
                Request::ChatInput(text) => self.chat.fill(&text),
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
    }

    /// Gives packs the keys that are theirs and returns the rest. While a pack
    /// holds the key capture, the keys that type are its alone. A letter that
    /// is a pack's menu key, with the chat line empty, goes to that pack. A
    /// key a pack bound goes to it; with a pack panel on screen, the menu
    /// closed and the chat line empty, a digit goes to that pack instead of
    /// starting a line.
    pub(super) fn route_pack_keys(&mut self, strokes: Vec<Stroke>) -> Vec<Stroke> {
        if !self.pack_host.any() {
            return strokes;
        }
        let mut kept = Vec::with_capacity(strokes.len());
        for stroke in strokes {
            // A pack holding the key capture takes the keys that type, held
            // repeats included, so none of them reaches the chat line.
            if self.pack_host.capture_held()
                && let Some(key) = stroke.key
                && oss_sandbox::client::is_captured_key(&key_name(key))
            {
                if !stroke.repeat {
                    let (_, out) = self.pack_host.captured_key(&key_name(key));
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
                kept.push(stroke);
                continue;
            }
            let Some(key) = stroke.first_press() else {
                kept.push(stroke);
                continue;
            };
            let name = key_name(key);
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
            }
            let digit = name.len() == 1 && name.as_bytes()[0].is_ascii_digit();
            if digit && !self.menu && self.chat.input.is_empty() {
                let (taken, out) = self.pack_host.digit(name.as_bytes()[0] as char);
                self.pack_requests(out);
                if taken {
                    continue;
                }
            }
            kept.push(stroke);
        }
        kept
    }

    /// The players the game shows now, on screen or on the radar: the
    /// player while in a ship, and others alive and not hidden from that
    /// view (cloak on screen, stealth on the radar) unless X-radar shows them.
    fn pack_visible(&self, me_index: Option<usize>) -> Vec<Player> {
        let xradar = self.xradar();
        let view = self.pack_host.view();
        let radar = view.and_then(|v| hud::radar_area(self, v.cam, v.hud));
        (0..self.world.ships.len())
            .filter(|&i| {
                let s = &self.world.ships[i];
                if !s.is_alive() {
                    return false;
                }
                if Some(i) == me_index {
                    return !self.spectating;
                }
                let pos = s.pos.to_f32();
                let Some(v) = view else {
                    // Not drawn yet: every ship the screen would show.
                    return xradar || !s.is_on(toggle::CLOAK);
                };
                let hidden = (
                    !xradar && s.is_on(toggle::CLOAK),
                    !xradar && s.is_on(toggle::STEALTH),
                );
                shown(pos, v, radar, hidden)
            })
            .map(|i| self.pack_player(i))
            .collect()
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
    fn pack_player(&self, i: usize) -> Player {
        let ship = &self.world.ships[i];
        let (x, y) = ship.pos.to_f32();
        let name = self
            .net
            .as_ref()
            .and_then(|n| n.session.player(ship.id as i16))
            .map(|p| p.name.clone());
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
        if !self.pack_host.any() {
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
            p
        });
        let visible = self.pack_visible(me_index);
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
        if (self.menu || self.help_open || self.pack_list.open || self.news_open)
            && self.pack_host.capture_held()
        {
            let out = self.pack_host.release_capture();
            self.pack_requests(out);
        }
        let arena = self.pack_arena_name();
        let out = self.pack_host.tick(
            dt as f64,
            me,
            &visible,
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
fn shown(
    pos: (f32, f32),
    view: View,
    radar: Option<(f32, f32, f32, f32)>,
    hidden: (bool, bool),
) -> bool {
    let inside = |(x0, y0, x1, y1): (f32, f32, f32, f32)| {
        pos.0 >= x0 && pos.0 < x1 && pos.1 >= y0 && pos.1 < y1
    };
    let (hw, hh) = (view.world.0 / 2.0, view.world.1 / 2.0);
    let screen = (
        view.cam.0 - hw,
        view.cam.1 - hh,
        view.cam.0 + hw,
        view.cam.1 + hh,
    );
    (!hidden.0 && inside(screen)) || (!hidden.1 && radar.is_some_and(inside))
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

/// Whether a key, while a pack holds the key capture, means the player is
/// writing a message: it types a character and the capture does not take it
/// (Space, a punctuation mark, a character from an IME). Held repeats do not
/// count; the key that started them did.
fn ends_capture_by_typing(stroke: &Stroke) -> bool {
    let captured = stroke
        .key
        .is_some_and(|k| oss_sandbox::client::is_captured_key(&key_name(k)));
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

    use super::{PackWatch, WATCH_EVERY, ship_at, shown};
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

    /// A ship shows to packs where the game draws it: on screen unless
    /// cloaked, on the radar unless stealthy, nowhere else.
    #[test]
    fn players_are_shown_on_screen_or_radar() {
        let view = View {
            cam: (8192.0, 8192.0),
            world: (640.0, 400.0),
            hud: (640.0, 400.0),
            zoom: 1.0,
        };
        let radar = Some((7000.0, 7000.0, 9400.0, 9400.0));
        let near = (8300.0, 8100.0);
        let radar_only = (9000.0, 9000.0);
        let far = (12000.0, 12000.0);
        assert!(shown(near, view, radar, (false, false)));
        assert!(
            shown(near, view, radar, (true, false)),
            "cloaked but on the radar"
        );
        assert!(
            shown(near, view, radar, (false, true)),
            "stealthy but on screen"
        );
        assert!(!shown(near, view, radar, (true, true)));
        assert!(shown(radar_only, view, radar, (true, false)));
        assert!(!shown(radar_only, view, radar, (false, true)));
        assert!(!shown(radar_only, view, None, (false, false)), "no radar");
        assert!(!shown(far, view, radar, (false, false)));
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
