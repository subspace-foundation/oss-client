//! Pack scripts in a bot.
//!
//! A bot that asks for extensions gets the zone's packs like the graphical
//! client does (downloaded, or from `--pack-cache`) and runs each pack's
//! entry script in the same sandbox, with the client profile: `on_load`,
//! `on_arena_enter` and `on_arena_leave`, `on_tick`, `on_ext`, `on_ui_event`
//! for the keys `--key` presses, and the draw hooks on a screen of
//! [`SCREEN`]'s size. A bot has no screen, so what a pack draws is reported
//! as [`Out::Drew`] when it changes, and no sound card, so a sound is a log
//! line naming it. The pack sees the player and the players in view that the
//! host gives it ([`BotPacks::set_view`]). Sends go out on the pack's own
//! `pack_idx`. The zone's settings for a pack reach it with
//! [`BotPacks::settings`], and its `oss.configure` requests come back as
//! [`Out::Configure`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Instant;

use oss_sandbox::client::{
    ClientApi, ClientState, Command, Look as PackLook, LookSet, LookSource, Pack as Script,
    PackSettings, Player, Screen, UiEvent,
};
use oss_sandbox::{DrawOp, Effect, ErrorClass, Layer, Limits, Outcome};
use oss_session::look;
use oss_session::pack::Pack;

/// The `pack_idx` a pack the zone does not list sends on. A zone never
/// grants it, so its sends go nowhere; the graphical client uses the same one
/// for its `--pack` packs.
pub const LOCAL_PACK_IDX: u16 = 0xFFFE;

/// The screen a bot's packs draw on: 1024 by 768 pixels at UI scale 1.
pub const SCREEN: Screen = Screen::new(1024.0, 768.0, 1.0);

/// A look value in Lua's shape (lua-client-api "Look").
fn look_lua(v: &look::Value) -> oss_sandbox::Value {
    use oss_sandbox::Value as V;
    match v {
        look::Value::Color(s) | look::Value::Text(s) | look::Value::Id(s) => V::str(s),
        look::Value::Int(i) | look::Value::Volume(i) => V::Number(*i as f64),
        look::Value::Number(x) | look::Value::Scale(x) => V::Number(*x),
        look::Value::Bool(b) => V::Bool(*b),
        look::Value::Anchor(a) => V::Object(BTreeMap::from([
            ("anchor".to_string(), V::str(&a.anchor)),
            ("dx".to_string(), V::Number(a.dx as f64)),
            ("dy".to_string(), V::Number(a.dy as f64)),
        ])),
        look::Value::Teams(v) => V::Array(v.iter().map(look_lua).collect()),
    }
}

/// A pack's look for its script (lua-client-api "Look"): the zone's
/// `look.` keys, then the defaults, as `oss-client` resolves it. A bot has
/// no player overrides, so none are resolved; a zone value that is not
/// valid is skipped and logged once.
fn look_source(pack: &Pack) -> LookSource {
    let loaded = pack.look();
    if loaded.settings.is_empty() && loaded.variants.is_empty() {
        return LookSource::default();
    }
    let pack_id = pack.manifest.pack_id.clone();
    let logged: RefCell<BTreeSet<(String, Vec<u8>)>> = RefCell::default();
    let f = move |held: Option<&PackSettings>| {
        let entries = held.map(|h| &h.entries);
        let values: Vec<look::Value> = loaded
            .settings
            .iter()
            .map(|s| {
                let key = format!("look.{}", s.key);
                if let Some(text) = entries.and_then(|e| e.get(&key))
                    && std::str::from_utf8(text)
                        .ok()
                        .and_then(|t| look::read_value(s, &loaded.variants, t))
                        .is_none()
                    && logged.borrow_mut().insert((key.clone(), text.clone()))
                {
                    log::warn!(
                        "[{pack_id}] the zone's {key} is not a valid value; its default is used"
                    );
                }
                look::resolve(s, &loaded.variants, entries, None)
            })
            .collect();
        let mut sets: Vec<LookSet> = Vec::new();
        for v in &loaded.variants {
            if sets.iter().any(|s| s.set == v.set) {
                continue;
            }
            let id = look::chosen_variant(&loaded, &values, &v.set).unwrap_or(&v.id);
            let chosen = loaded
                .variants
                .iter()
                .find(|c| c.set == v.set && c.id == id)
                .unwrap_or(v);
            sets.push(LookSet {
                set: v.set.clone(),
                chosen: chosen.dir.clone(),
                default: v.dir.clone(),
            });
        }
        PackLook {
            values: loaded
                .settings
                .iter()
                .zip(&values)
                .map(|(s, v)| (s.key.clone(), look_lua(v)))
                .collect(),
            sets,
        }
    };
    LookSource(Some(Rc::new(f)))
}

/// Something a pack did that the bot carries out or reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// A `DATA` payload on the pack's own index.
    Send { pack_idx: u16, payload: Vec<u8> },
    /// The pack played one of its sounds.
    Played { pack: String, asset: String },
    /// A line the script printed.
    Print { pack: String, line: String },
    /// `oss.burst` (API 2): particles a client would draw; a bot has no
    /// screen, so it is only logged.
    Burst {
        pack: String,
        burst: Box<oss_sandbox::graphics::Burst>,
    },
    /// Text the pack put in the chat line (`oss.chat_input`); a bot has none,
    /// so it is only logged.
    ChatLine { pack: String, text: String },
    /// `oss.configure`: a change of the pack's settings for the zone. Values
    /// are the new ones, an empty one deleting the key. Answer it with
    /// [`BotPacks::configured`].
    Configure {
        pack: String,
        pack_idx: u16,
        changes: BTreeMap<String, Vec<u8>>,
    },
    /// A call that failed, or the pack stopping.
    Error { pack: String, message: String },
    /// What a draw hook drew, when it differs from the last time.
    Drew {
        pack: String,
        layer: Layer,
        ops: Vec<DrawOp>,
    },
}

struct Running {
    pack_id: String,
    api: ClientApi,
    script: Script,
    told_stopped: bool,
    /// What each layer drew last: world, then HUD.
    drawn: [Vec<DrawOp>; 3],
    /// The error each layer's draw hook last reported, so one that repeats
    /// on every draw is reported once.
    draw_error: [Option<String>; 3],
}

/// The packs a bot runs.
pub struct BotPacks {
    started: Instant,
    list: Vec<Running>,
    me: Option<Player>,
    visible: Vec<Player>,
    arena: Option<String>,
    commands: Vec<Command>,
    /// The zone's settings for each `pack_idx` in this arena.
    settings: BTreeMap<u16, PackSettings>,
}

impl Default for BotPacks {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            list: Vec::new(),
            me: None,
            visible: Vec::new(),
            arena: None,
            commands: Vec::new(),
            settings: BTreeMap::new(),
        }
    }
}

impl BotPacks {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Whether a pack with this `pack_id` was started (running or not).
    pub fn has(&self, pack_id: &str) -> bool {
        self.list.iter().any(|p| p.pack_id == pack_id)
    }

    /// Whether any pack is running.
    pub fn any(&self) -> bool {
        self.list.iter().any(|p| p.script.is_running())
    }

    /// Starts a pack's script, if it has one, on `pack_idx`. A pack started
    /// again (a reconnect) replaces the old one.
    pub fn start(&mut self, pack: &Pack, pack_idx: u16) -> Vec<Out> {
        let id = pack.manifest.pack_id.clone();
        let Some(source) = pack.entry.as_ref().and_then(|e| pack.files.get(e)) else {
            return Vec::new();
        };
        self.list.retain(|p| p.pack_id != id);
        let sounds: BTreeSet<String> = pack
            .files
            .keys()
            .filter(|p| {
                let p = p.to_ascii_lowercase();
                p.ends_with(".wav") || p.ends_with(".wa2")
            })
            .cloned()
            .collect();
        let api = ClientApi::new(ClientState {
            pack_idx,
            api_version: pack.manifest.api_version,
            look: look_source(pack),
            pack_paths: pack.files.keys().cloned().collect(),
            images: oss_assets::image_sizes(&pack.files),
            sounds,
            me: self.me.clone(),
            visible_players: self.visible.clone(),
            arena_name: self.arena.clone(),
            commands: self.commands.clone(),
            settings: self.settings.get(&pack_idx).cloned(),
            files: pack
                .files
                .iter()
                .filter(|(p, _)| oss_sandbox::client::readable_asset(p))
                .map(|(p, b)| (p.clone(), b.clone()))
                .collect(),
            ..Default::default()
        });
        let now = self.now();
        let files: BTreeMap<String, Vec<u8>> = pack.files.clone();
        let (script, outcome) = Script::load(api.clone(), source, files, Limits::default(), now);
        let mut running = Running {
            pack_id: id,
            api,
            script,
            told_stopped: false,
            drawn: Default::default(),
            draw_error: Default::default(),
        };
        let mut out = Vec::new();
        // A pack started inside an arena was told it is in one: the sandbox
        // calls `on_arena_enter` right after `on_load`.
        running.take(&outcome, &mut out);
        self.list.push(running);
        out
    }

    /// The zone's command list is now `commands`: when that changes what
    /// `oss.commands()` returns, each running pack's `on_commands` runs.
    pub fn set_commands(&mut self, commands: Vec<Command>) -> Vec<Out> {
        if commands == self.commands {
            return Vec::new();
        }
        self.commands = commands;
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            p.api.update(|s| s.commands.clone_from(&self.commands));
            if p.script.is_running() {
                let o = p.script.commands_changed(now);
                p.take(&o, &mut out);
            }
        }
        out
    }

    /// The zone's settings for the pack at `pack_idx` arrived (`Some`), or
    /// the bot dropped every pack's (`None`: it entered another arena). A
    /// running pack is told as the client API says: `on_settings` for new
    /// settings, `on_configured(false, "unavailable")` for a change still
    /// waiting when they are dropped.
    pub fn settings(&mut self, pack_idx: Option<u16>, settings: Option<PackSettings>) -> Vec<Out> {
        match (pack_idx, &settings) {
            (Some(idx), Some(s)) => {
                self.settings.insert(idx, s.clone());
            }
            _ => self.settings.clear(),
        }
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if pack_idx.is_some_and(|idx| idx != p.api.pack_idx()) {
                continue;
            }
            let o = p.script.settings_arrived(settings.clone(), now);
            p.take(&o, &mut out);
        }
        out
    }

    /// The zone answered the pack at `pack_idx`'s change: `"ok"` or a reason
    /// (`on_configured`).
    pub fn configured(&mut self, pack_idx: u16, status: &str) -> Vec<Out> {
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if p.api.pack_idx() == pack_idx && p.script.is_running() {
                let o = p.script.configured(status, now);
                p.take(&o, &mut out);
            }
        }
        out
    }

    /// Whether a running pack has read the command list.
    pub fn wants_commands(&self) -> bool {
        self.list
            .iter()
            .any(|p| p.script.is_running() && p.api.commands_read())
    }

    /// What the packs see of the game: the player (`oss.me()`) and the
    /// players in view (`oss.visible_players()`), from now on.
    pub fn set_view(&mut self, me: Option<Player>, visible: Vec<Player>) {
        for p in &self.list {
            p.api.update(|s| {
                s.me.clone_from(&me);
                s.visible_players.clone_from(&visible);
            });
        }
        self.me = me;
        self.visible = visible;
    }

    /// The player entered the arena `Some(name)` or left it (`None`): calls
    /// `on_arena_enter(name)` or `on_arena_leave()`.
    pub fn arena(&mut self, entered: Option<&str>) -> Vec<Out> {
        let now = self.now();
        self.arena = entered.map(String::from);
        let mut out = Vec::new();
        for p in &mut self.list {
            p.api.update(|s| s.arena_name = entered.map(String::from));
            if !p.script.is_running() {
                continue;
            }
            let o = match entered {
                Some(name) => {
                    p.script
                        .call("on_arena_enter", &[oss_sandbox::Value::str(name)], now)
                }
                None => p.script.call("on_arena_leave", &[], now),
            };
            p.take(&o, &mut out);
        }
        out
    }

    /// Runs every pack's `on_draw_world`, `on_draw_hud` and (API 2)
    /// `on_draw_under` on [`SCREEN`].
    /// What a layer drew is reported when it differs from the last time.
    pub fn draw(&mut self) -> Vec<Out> {
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            for (slot, layer) in [Layer::World, Layer::Hud, Layer::Under]
                .into_iter()
                .enumerate()
            {
                if !p.script.is_running() {
                    continue;
                }
                let o = p.script.draw(layer, SCREEN, now);
                let ops: Vec<DrawOp> = o
                    .effects
                    .iter()
                    .filter_map(|e| match e {
                        Effect::Draw { op, .. } if o.result.is_ok() => Some(op.clone()),
                        _ => None,
                    })
                    .collect();
                let mut taken = Vec::new();
                p.take(&o, &mut taken);
                let error = o
                    .result
                    .as_ref()
                    .err()
                    .map(|f| format!("{}: {}", f.class, f.message));
                if error.is_some() && error == p.draw_error[slot] {
                    taken.retain(|t| !matches!(t, Out::Error { message, .. } if Some(message) == error.as_ref()));
                }
                p.draw_error[slot] = error;
                out.append(&mut taken);
                if ops != p.drawn[slot] {
                    out.push(Out::Drew {
                        pack: p.pack_id.clone(),
                        layer,
                        ops: ops.clone(),
                    });
                    p.drawn[slot] = ops;
                }
            }
        }
        out
    }

    /// A key press (down then up) for every running pack that bound it (as a
    /// key or a menu key), and a digit for every running pack: a bot has no
    /// chat line to type into. While a pack holds the key capture, the keys
    /// that type are its alone, and Esc then ends the capture.
    pub fn key(&mut self, key: &str) -> Vec<Out> {
        use oss_sandbox::client::is_captured_key;
        let now = self.now();
        let digit = key.len() == 1 && key.as_bytes()[0].is_ascii_digit();
        let mut out = Vec::new();
        let captured = self
            .list
            .iter()
            .any(|p| p.script.is_running() && p.api.has_capture());
        // Space types and is not captured: it ends the capture, and the pack
        // may hand what it held to the chat line.
        if captured && key == "Space" {
            for p in &mut self.list {
                if p.script.is_running() && p.api.has_capture() {
                    let o = p.script.release_keys(oss_sandbox::Release::Typing, now);
                    p.take(&o, &mut out);
                }
            }
            return out;
        }
        for p in &mut self.list {
            let takes = if captured && is_captured_key(key) {
                p.api.has_capture()
            } else {
                digit || p.api.is_bound(key) || p.api.menu_keys().iter().any(|k| k == key)
            };
            if !p.script.is_running() || !takes {
                continue;
            }
            for down in [true, false] {
                let ev = UiEvent::Key {
                    key: key.to_string(),
                    down,
                };
                let o = p.script.ui_event(&ev, now);
                p.take(&o, &mut out);
            }
            if key == "Esc" && p.api.has_capture() {
                let o = p.script.release_keys(oss_sandbox::Release::Esc, now);
                p.take(&o, &mut out);
            }
        }
        out
    }

    /// `DATA` from the zone for `pack_idx`.
    pub fn ext(&mut self, pack_idx: u16, payload: &[u8]) -> Vec<Out> {
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if p.script.is_running() && p.api.pack_idx() == pack_idx {
                let o = p.script.ext(payload, now);
                p.take(&o, &mut out);
            }
        }
        out
    }

    /// Runs `on_tick` and due timers.
    pub fn tick(&mut self, dt: f64) -> Vec<Out> {
        let now = self.now();
        let mut out = Vec::new();
        for p in &mut self.list {
            if !p.script.is_running() {
                continue;
            }
            let o = p.script.tick(dt, now);
            p.take(&o, &mut out);
            let o = p.script.advance_to(now);
            p.take(&o, &mut out);
        }
        out
    }
}

/// Who a pack in a bot sees in view, as `oss.visible_players()`: the bot
/// itself (`me`), then every other player in a ship whose position the bot
/// knows. A bot has no screen to limit this, but it leaves out who the
/// client would not show: cloaked players and players who died (`dead`)
/// and have not moved since.
pub fn visible_players<'a>(
    me: Option<Player>,
    players: impl IntoIterator<Item = &'a oss_session::Player>,
    dead: &BTreeSet<i16>,
) -> Vec<Player> {
    let me_pid = me.as_ref().and_then(|m| m.pid);
    let mut list: Vec<Player> = me.into_iter().collect();
    for p in players {
        let Some(pos) = p.position else { continue };
        if Some(p.pid as i64) == me_pid
            || p.ship == oss_session::SPECTATOR
            || pos.status & oss_proto::position::status::CLOAK != 0
            || dead.contains(&p.pid)
        {
            continue;
        }
        list.push(Player {
            pid: Some(p.pid as i64),
            name: Some(p.name.clone()),
            ship: Some(p.ship as i64),
            freq: Some(p.freq as i64),
            x: Some(pos.x as f64),
            y: Some(pos.y as f64),
            ..Player::default()
        });
    }
    list
}

impl Running {
    fn take(&mut self, o: &Outcome, out: &mut Vec<Out>) {
        let hard = matches!(o.error(), Some(ErrorClass::Budget | ErrorClass::Memory));
        for e in &o.effects {
            match e {
                Effect::Print(line) => out.push(Out::Print {
                    pack: self.pack_id.clone(),
                    line: line.clone(),
                }),
                Effect::Send { pack_idx, payload } if !hard => out.push(Out::Send {
                    pack_idx: *pack_idx,
                    payload: payload.clone(),
                }),
                Effect::Sound { asset, .. } if !hard => out.push(Out::Played {
                    pack: self.pack_id.clone(),
                    asset: asset.clone(),
                }),
                Effect::Burst(b) if !hard => out.push(Out::Burst {
                    pack: self.pack_id.clone(),
                    burst: b.clone(),
                }),
                Effect::ChatInput(text) if !hard => out.push(Out::ChatLine {
                    pack: self.pack_id.clone(),
                    text: text.clone(),
                }),
                // Sent even after a hard failure: the pack waits for an
                // answer, and the zone's is the one it gets.
                Effect::Configure { changes, .. } => out.push(Out::Configure {
                    pack: self.pack_id.clone(),
                    pack_idx: self.api.pack_idx(),
                    changes: changes
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone().unwrap_or_default()))
                        .collect(),
                }),
                _ => {}
            }
        }
        if let Err(f) = &o.result
            && f.class != ErrorClass::Disabled
        {
            out.push(Out::Error {
                pack: self.pack_id.clone(),
                message: format!("{}: {}", f.class, f.message),
            });
        }
        if !self.script.is_running() && !self.told_stopped {
            self.told_stopped = true;
            out.push(Out::Error {
                pack: self.pack_id.clone(),
                message: "stopped".into(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BotPacks, Out, PackSettings, visible_players};

    fn example() -> oss_session::pack::Pack {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        oss_session::pack::load_local(&dir).expect("the example pack loads")
    }

    /// The shipped `examples/voice-menu.zip` is the `examples/voice-menu`
    /// directory: same files, same content hash. Rebuild it when they differ
    /// (`docs/testing.md` says how).
    #[test]
    fn the_shipped_zip_matches_the_example_directory() {
        let zip =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu.zip");
        let zipped = oss_session::pack::load_local(&zip).expect("the zip is a valid pack");
        let dir = example();
        assert_eq!(zipped.files, dir.files);
        assert_eq!(zipped.content_hash, dir.content_hash);
        assert_eq!(zipped.manifest.pack_id, "example.voice-menu");
    }

    /// With no keys of its own, a bot's Voice Menu binds F3; F3 then 2 asks
    /// for clip 2, and the zone's PLAY for clip 2 plays it.
    #[test]
    fn a_bot_drives_the_voice_menu() {
        let mut packs = BotPacks::default();
        let out = packs.start(&example(), 5);
        // No key hint is printed (oss-client#423): F3 then 2 below shows
        // the key was bound.
        assert!(
            !out.iter().any(|o| matches!(o, Out::Print { .. })),
            "{out:?}"
        );
        assert!(packs.key("2").is_empty(), "digits wait for the menu");
        assert!(packs.key("F3").is_empty());
        assert_eq!(
            packs.key("2"),
            [Out::Send {
                pack_idx: 5,
                payload: vec![0x01, 0x02]
            }]
        );
        assert_eq!(
            packs.ext(5, &[0x02, 0x02, 0x07, 0x00]),
            [Out::Played {
                pack: "example.voice-menu".into(),
                asset: "sounds/clip2.wav".into()
            }]
        );
        assert!(packs.ext(6, &[0x02, 0x02, 0x07, 0x00]).is_empty());
    }

    fn script(source: &str) -> oss_session::pack::Pack {
        let mut pack = example();
        pack.manifest.pack_id = "test.script".into();
        pack.files = std::collections::BTreeMap::from([(
            "scripts/main.lua".to_string(),
            source.as_bytes().to_vec(),
        )]);
        pack.entry = Some("scripts/main.lua".into());
        pack
    }

    /// A pack with a look: a `skin` variant set (its first variant the
    /// default) and a `title` text setting, for the look tests below.
    fn look_pack(source: &str) -> oss_session::pack::Pack {
        let mut pack = script(source);
        pack.manifest.look = oss_session::look::LookDecl::parse(
            "[[variant]]\n\
             set = \"skin\"\nid = \"plain\"\nname = \"Plain\"\ndir = \"assets/plain\"\n\
             [[variant]]\n\
             set = \"skin\"\nid = \"gold\"\nname = \"Gold\"\ndir = \"assets/gold\"\n\
             [[setting]]\n\
             key = \"title\"\ntype = \"text\"\nname = \"Title\"\ndefault = \"Default\"\n\
             [[setting]]\n\
             key = \"skin\"\ntype = \"variant\"\nname = \"Skin\"\nfrom = \"skin\"\n",
        )
        .expect("the look is valid");
        pack.files
            .insert("assets/plain/marker.txt".into(), b"plain".to_vec());
        pack.files
            .insert("assets/gold/marker.txt".into(), b"gold".to_vec());
        pack
    }

    fn player(pid: i64, name: &str) -> oss_sandbox::client::Player {
        oss_sandbox::client::Player {
            pid: Some(pid),
            name: Some(name.into()),
            ship: Some(1),
            freq: Some(0),
            x: Some(512.0),
            y: Some(512.0),
            ..oss_sandbox::client::Player::default()
        }
    }

    fn printed(out: &[Out]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Out::Print { line, .. } => Some(line.clone()),
                _ => None,
            })
            .collect()
    }

    /// oss-client#107: a pack sees the player and players the host gives,
    /// and one started inside an arena gets `on_arena_enter`.
    #[test]
    fn a_pack_sees_the_bot_and_a_late_one_enters_the_arena() {
        let src = "function on_arena_enter(n) print('enter ' .. n .. ' ' .. oss.me().name .. ' ' .. #oss.visible_players()) end";
        let mut packs = BotPacks::default();
        packs.set_view(
            Some(player(4, "Bot")),
            vec![player(4, "Bot"), player(7, "Pilot")],
        );
        let early = packs.start(&script(src), 1);
        assert!(printed(&early).is_empty(), "no arena yet");
        assert_eq!(printed(&packs.arena(Some("0"))), ["enter 0 Bot 2"]);
        // A pack that starts after the arena was entered is told too.
        let mut late = script(src);
        late.manifest.pack_id = "test.late".into();
        assert_eq!(printed(&packs.start(&late, 2)), ["enter 0 Bot 2"]);
    }

    /// The draw hooks run, and what they draw is reported when it changes.
    #[test]
    fn a_bot_reports_a_drawing_when_it_changes() {
        let mut packs = BotPacks::default();
        packs.start(
            &script("N = 0\nfunction on_draw_hud(ui) ui.text(1, 2, 'n' .. N) end\nfunction on_ext() N = N + 1 end"),
            1,
        );
        let drew = |out: &[Out]| -> Vec<String> {
            out.iter()
                .filter_map(|o| match o {
                    Out::Drew { ops, .. } => Some(format!("{ops:?}")),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(drew(&packs.draw()).len(), 1);
        assert!(drew(&packs.draw()).is_empty(), "unchanged");
        packs.ext(1, b"x");
        let again = drew(&packs.draw());
        assert!(again.len() == 1 && again[0].contains("n1"), "{again:?}");
    }

    /// A draw hook that fails the same way on every draw is reported once,
    /// and again after it has drawn without the error.
    #[test]
    fn a_repeating_draw_error_is_reported_once() {
        let mut packs = BotPacks::default();
        packs.start(
            &script("BAD = true\nfunction on_draw_hud(ui) if BAD then error('boom') end end\nfunction on_ext() BAD = not BAD end"),
            1,
        );
        let errors = |out: &[Out]| {
            out.iter()
                .filter(|o| matches!(o, Out::Error { .. }))
                .count()
        };
        assert_eq!(errors(&packs.draw()), 1);
        assert_eq!(errors(&packs.draw()), 0, "the same error again");
        packs.ext(1, b"x");
        assert_eq!(errors(&packs.draw()), 0, "drew fine");
        packs.ext(1, b"x");
        assert_eq!(errors(&packs.draw()), 1, "failing again is new");
    }

    /// A bot's view leaves out spectators, players with no position,
    /// cloaked players and the dead, and lists the bot first, once.
    #[test]
    fn a_bots_view_leaves_out_whom_the_client_would_not_show() {
        let at = |pid: i16, ship: u8, status: u8| oss_session::Player {
            pid,
            name: format!("p{pid}"),
            squad: String::new(),
            ship,
            freq: 0,
            kill_points: 0,
            flag_points: 0,
            wins: 0,
            losses: 0,
            flags: 0,
            position: Some(oss_session::RemotePosition {
                x: 100,
                y: 200,
                status,
                ..Default::default()
            }),
        };
        let cloak = oss_proto::position::status::CLOAK;
        let mut unplaced = at(6, 1, 0);
        unplaced.position = None;
        let players = [
            at(4, 1, 0),
            at(5, 2, 0),
            unplaced,
            at(7, oss_session::SPECTATOR, 0),
            at(8, 3, cloak),
            at(9, 4, 0),
        ];
        let dead = std::collections::BTreeSet::from([9]);
        let view = visible_players(Some(player(4, "Bot")), &players, &dead);
        let pids: Vec<_> = view.iter().map(|p| p.pid.unwrap()).collect();
        assert_eq!(pids, [4, 5]);
        assert_eq!(
            (view[1].x, view[1].y, view[1].ship),
            (Some(100.0), Some(200.0), Some(2))
        );
        let unknown_me: Vec<_> = visible_players(None, &players, &Default::default())
            .iter()
            .map(|p| p.pid.unwrap())
            .collect();
        assert_eq!(
            unknown_me,
            [4, 5, 9],
            "without `me` the bot is listed as anyone"
        );
    }

    fn command(name: &str, args: &str, category: &str, help: &str) -> oss_sandbox::client::Command {
        oss_sandbox::client::Command {
            name: name.into(),
            args: args.into(),
            summary: format!("Does {name}."),
            category: category.into(),
            help: help.into(),
            targets: vec!["none".into()],
        }
    }

    /// oss-client#110: the example Zone Commands pack opens on its key,
    /// lists categories, a category's commands and one command's help, and
    /// follows a new list.
    #[test]
    fn the_zone_commands_example_browses_the_list() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/zone-commands");
        let pack = oss_session::pack::load_local(&dir).expect("the example loads");
        let mut packs = BotPacks::default();
        // No key hint is printed (oss-client#423); F10 opening it below
        // shows the key was bound.
        assert!(printed(&packs.start(&pack, 1)).is_empty());
        let drawn = |packs: &mut BotPacks| -> String {
            let ops: Vec<String> = packs
                .draw()
                .iter()
                .filter_map(|o| match o {
                    Out::Drew { ops, .. } => Some(format!("{ops:?}")),
                    _ => None,
                })
                .collect();
            ops.join("\n")
        };
        assert!(drawn(&mut packs).is_empty(), "closed: draws nothing");
        assert!(
            packs
                .set_commands(vec![
                    command("find", "<name>", "", ""),
                    command(
                        "next",
                        "[queue]",
                        "Matches",
                        "Joins the queue.\nWith no queue, the arena's own."
                    ),
                    command("sheep", "", "", ""),
                ])
                .is_empty()
        );
        packs.key("F10");
        let menu = drawn(&mut packs);
        for want in [
            "Zone Commands (3)",
            "1  All (3)",
            "2  Other (2)",
            "3  Matches (1)",
        ] {
            assert!(menu.contains(want), "{want} in {menu}");
        }
        packs.key("3");
        let list = drawn(&mut packs);
        assert!(list.contains("?next [queue]  Does next."), "{list}");
        assert!(!list.contains("?find"), "only the category: {list}");
        packs.key("1");
        let help = drawn(&mut packs);
        assert!(help.contains("With no queue, the arena's own."), "{help}");
        assert!(help.contains("Sent: public"), "{help}");
        packs.key("9");
        packs.key("9");
        assert!(
            drawn(&mut packs).contains("1  All (3)"),
            "back to the categories"
        );
        // Long text in more than one byte per character wraps and is cut on
        // character boundaries.
        let wide = "é".repeat(70);
        packs.set_commands(vec![command("find", "<name>", "", &format!("ab {wide}"))]);
        packs.key("1");
        packs.key("1");
        let help = drawn(&mut packs);
        assert!(help.contains(&"é".repeat(52)), "{help}");
        assert!(help.contains(&"é".repeat(18)), "{help}");
        packs.key("9");
        packs.key("9");
        // A new list redraws the menu with it.
        packs.set_commands(vec![command("find", "<name>", "", "")]);
        assert!(drawn(&mut packs).contains("Zone Commands (1)"));
    }

    /// oss-client#477: a bot-run pack with a look reads the zone's
    /// `look.<key>` values through `oss.look()`, as it does in the client.
    #[test]
    fn a_bot_pack_reads_the_zones_look_through_oss_look() {
        let src = "function on_ext() print(oss.look().title) end";
        let mut packs = BotPacks::default();
        packs.start(&look_pack(src), 1);
        assert_eq!(printed(&packs.ext(1, b"x")), ["Default"]);
        packs.settings(
            Some(1),
            Some(PackSettings {
                revision: 1,
                entries: std::collections::BTreeMap::from([(
                    "look.title".to_string(),
                    b"Zone title".to_vec(),
                )]),
                can_configure: false,
            }),
        );
        assert_eq!(printed(&packs.ext(1, b"x")), ["Zone title"]);
    }

    /// oss-client#477: `oss.variant_path` works under a bot: it picks the
    /// variant the look chooses, among the pack's file paths.
    #[test]
    fn oss_variant_path_works_under_a_bot() {
        let src = "function on_ext() print(oss.variant_path('skin', 'marker.txt')) end";
        let mut packs = BotPacks::default();
        packs.start(&look_pack(src), 1);
        assert_eq!(printed(&packs.ext(1, b"x")), ["assets/plain/marker.txt"]);
        packs.settings(
            Some(1),
            Some(PackSettings {
                revision: 1,
                entries: std::collections::BTreeMap::from([(
                    "look.skin".to_string(),
                    b"gold".to_vec(),
                )]),
                can_configure: false,
            }),
        );
        assert_eq!(printed(&packs.ext(1, b"x")), ["assets/gold/marker.txt"]);
    }
}
