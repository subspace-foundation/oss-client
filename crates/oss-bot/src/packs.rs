//! Pack scripts in a bot.
//!
//! A bot that asks for extensions gets the zone's packs like the graphical
//! client does (downloaded, or from `--pack-cache`) and runs each pack's
//! entry script in the same sandbox, with the client profile: `on_load`,
//! `on_tick`, `on_ext` and `on_ui_event` for the keys `--key` presses. A bot
//! has no screen, so nothing is drawn, and no sound card, so a sound is a log
//! line naming it. Sends go out on the pack's own `pack_idx`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use oss_sandbox::client::{ClientApi, ClientState, Pack as Script, UiEvent};
use oss_sandbox::{Effect, ErrorClass, Limits, Outcome};
use oss_session::pack::Pack;

/// The `pack_idx` a pack the zone does not list sends on. A zone never
/// grants it, so its sends go nowhere; the graphical client uses the same one
/// for its `--pack` packs.
pub const LOCAL_PACK_IDX: u16 = 0xFFFE;

/// Something a pack did that the bot carries out or reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// A `DATA` payload on the pack's own index.
    Send { pack_idx: u16, payload: Vec<u8> },
    /// The pack played one of its sounds.
    Played { pack: String, asset: String },
    /// A line the script printed.
    Print { pack: String, line: String },
    /// A call that failed, or the pack stopping.
    Error { pack: String, message: String },
}

struct Running {
    pack_id: String,
    api: ClientApi,
    script: Script,
    told_stopped: bool,
}

/// The packs a bot runs.
pub struct BotPacks {
    started: Instant,
    list: Vec<Running>,
}

impl Default for BotPacks {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            list: Vec::new(),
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
            sounds,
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
        };
        let mut out = Vec::new();
        running.take(&outcome, &mut out);
        self.list.push(running);
        out
    }

    /// A key press (down then up) for every running pack that bound it, and
    /// a digit for every running pack: a bot has no chat line to type into.
    pub fn key(&mut self, key: &str) -> Vec<Out> {
        let now = self.now();
        let digit = key.len() == 1 && key.as_bytes()[0].is_ascii_digit();
        let mut out = Vec::new();
        for p in &mut self.list {
            if !p.script.is_running() || !(digit || p.api.is_bound(key)) {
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
    use super::{BotPacks, Out};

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
        assert!(
            out.iter()
                .any(|o| matches!(o, Out::Print { line, .. } if line == "Voice Menu: press F3")),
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
}
