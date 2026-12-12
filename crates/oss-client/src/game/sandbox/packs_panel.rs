//! The Packs menu (Esc, then P): the zone's packs and `--pack` packs, what
//! each is doing and why, and the player's switches -- an optional pack on
//! or off, a pack's sounds muted, the pack cache cleared. The list and its
//! rules are [`crate::game::pack_list`]; this is the screen and the keys.

use std::path::PathBuf;

use oss_session::pack::Pack;
use winit::keyboard::KeyCode;

use super::Sandbox;
use crate::game::chat;
use crate::game::input::Stroke;
use crate::game::pack_list::{Choice, Row, State, size_text};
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
        self.pack_host.set_data_root(data);
        self.pack_list.use_prefs(path);
    }

    /// The player's client-only effects, from the settings. Turning "Show
    /// cosmetics" off stops every cosmetic pack (they stay held back, and
    /// cosmetic packs that arrive later don't start); turning it on starts
    /// them again, except those the player turned off one by one.
    pub fn set_cosmetics(&mut self, cosmetics: crate::config::Cosmetics) {
        let was_hidden = self.cosmetics.hidden;
        self.cosmetics = cosmetics;
        if cosmetics.hidden != was_hidden {
            // Pack banners (form 2) show only with cosmetics on.
            self.refresh_banners();
        }
        if cosmetics.hidden == self.pack_list.cosmetics_hidden {
            return;
        }
        let choices = self.pack_list.set_cosmetics_hidden(cosmetics.hidden);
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
                _ => {}
            }
        }
        if changed {
            let text = if cosmetics.hidden {
                "Show cosmetics is off: cosmetic packs are stopped."
            } else {
                "Show cosmetics is on: cosmetic packs are running again."
            };
            self.message(text, color::YELLOW);
        }
    }

    /// Starts a pack's script, muted from its first call if the player
    /// muted it.
    pub(super) fn start_pack(&mut self, pack: &Pack, pack_idx: u16) {
        let id = &pack.manifest.pack_id;
        self.pack_host
            .set_muted(id, self.pack_list.prefs.muted.contains(id));
        self.sync_pack_zone();
        let letter_key = self.pack_list.letter_key_allowed(id);
        let started =
            self.pack_host
                .start_as(pack, pack_idx, self.pack_reserved.clone(), letter_key);
        self.pack_requests(started);
    }

    /// Points packs' saved data at this game's zone (its address and port,
    /// or offline), before anything reads or changes it.
    fn sync_pack_zone(&mut self) {
        let zone = self.zone_address().map(String::from);
        self.pack_host.set_zone(zone.as_deref());
    }

    /// The menu's P: puts the list up, with the cache counted afresh.
    pub(super) fn open_packs(&mut self) {
        self.sync_pack_zone();
        self.pack_list.open = true;
        self.pack_list.clear_armed = false;
        self.pack_list.clear_data_armed = false;
        self.pack_list.cache = crate::game::online::pack_cache().usage();
    }

    /// Keys while the list is up. Up and Down pick a pack, Enter or Space
    /// turns an optional one on or off, M mutes it, K lets it take a letter
    /// menu key or not, C (twice) clears the cache, and Esc puts the list
    /// away.
    pub(super) fn packs_panel_input(&mut self, strokes: &[Stroke]) {
        for stroke in strokes {
            let choice = match stroke.key {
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
                    Some(KeyCode::KeyM) => self.pack_list.mute_selected(),
                    Some(KeyCode::KeyK) => self.pack_list.letter_key_selected(),
                    Some(KeyCode::KeyC) => self.pack_list.clear_cache(),
                    Some(KeyCode::KeyD) => self.pack_list.clear_data(),
                    _ => None,
                },
            };
            if let Some(choice) = choice {
                self.pack_choice(choice);
            }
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
            Choice::Mute { pack_id, muted } => self.pack_host.set_muted(&pack_id, muted),
            Choice::LetterKey { pack_id, pack_idx } => {
                let off = self.pack_list.prefs.letters_off.contains(&pack_id);
                let pack = self
                    .packs
                    .iter()
                    .find(|p| p.manifest.pack_id == pack_id)
                    .cloned();
                if let Some(pack) = pack
                    && self.pack_host.is_running(&pack_id)
                {
                    let out = self.pack_host.stop(&pack_id);
                    self.pack_requests(out);
                    self.start_pack(&pack, pack_idx);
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
        let stopped: Vec<(String, String)> = self
            .pack_host
            .stopped()
            .map(|(id, why)| (id.to_string(), why))
            .collect();
        for (id, why) in stopped {
            self.pack_list.stopped(&id, why);
        }

        let width = ((c.view_w - 32.0) / 8.0).max(16.0) as usize;
        c.rect(
            r,
            8.0,
            8.0,
            c.view_w - 16.0,
            c.view_h - 16.0,
            [0.0, 0.0, 0.0, 0.9],
        );
        c.text(r, 16.0, 16.0, color::YELLOW, "Packs (Esc closes)");
        let mut y = 36.0;
        let line = |r: &mut Renderer, y: &mut f32, colour: u32, text: &str| {
            for part in chat::wrap(text, width, true) {
                c.text(r, 16.0, *y, colour, &part);
                *y += 12.0;
            }
        };
        if self.pack_list.rows.is_empty() {
            line(r, &mut y, color::WHITE, "This zone offers no packs.");
        }
        let bottom = c.view_h - 16.0 - 4.0 * 12.0;
        for (i, row) in self.pack_list.rows.iter().enumerate() {
            if y > bottom {
                break;
            }
            let chosen = i == self.pack_list.selected;
            let saved = self.pack_host.saved_size(&row.pack_id) as u64;
            let (head, mut detail) = row_lines(row, chosen);
            if saved > 0 {
                detail.push_str(&format!(", saved data {}", size_text(saved)));
            }
            line(
                r,
                &mut y,
                if chosen { color::YELLOW } else { color::WHITE },
                &head,
            );
            line(r, &mut y, state_colour(&row.state), &detail);
            y += 4.0;
        }

        let (n, bytes) = self.pack_list.cache;
        let selected = self.pack_list.rows.get(self.pack_list.selected);
        let cache = if let Some(row) = selected.filter(|_| self.pack_list.clear_data_armed) {
            format!(
                "Press D again to delete {}'s saved data for this zone.",
                row.name
            )
        } else if self.pack_list.clear_armed {
            format!(
                "Press C again to remove {n} cached pack(s) ({}). Packs in use keep running.",
                size_text(bytes)
            )
        } else {
            format!("Cache: {n} pack(s), {}.", size_text(bytes))
        };
        let mut y = c.view_h - 16.0 - 2.0 * 12.0;
        c.text(r, 16.0, y, color::YELLOW, &truncate(&cache, width));
        y += 12.0;
        c.text(
            r,
            16.0,
            y,
            color::WHITE,
            &truncate(
                "Up/Down = pick  Enter = on/off  M = mute  K = letter key  D = clear saved data  C = clear cache",
                width,
            ),
        );
    }
}

/// A row's two lines: name, version, required or optional, size and where it
/// came from; then its id, authors, mute and state.
fn row_lines(row: &Row, chosen: bool) -> (String, String) {
    let mark = if chosen { '>' } else { ' ' };
    let kind = if row.required { "required" } else { "optional" };
    let size = if row.size > 0 {
        format!(", {}", size_text(row.size))
    } else {
        String::new()
    };
    let head = format!(
        "{mark} {} {} ({kind}, {}{size})",
        row.name,
        row.version,
        row.source_text()
    );
    let by = if row.authors.is_empty() {
        String::new()
    } else {
        format!(" by {}", row.authors)
    };
    let muted = if row.muted { ", muted" } else { "" };
    let letter = if row.letter_off {
        ", no letter key"
    } else {
        ""
    };
    let detail = format!(
        "    {}{by}: {}{muted}{letter}",
        row.pack_id,
        row.state_text()
    );
    (head, detail)
}

fn state_colour(state: &State) -> u32 {
    match state {
        State::On => color::GREEN,
        State::Fetching | State::Off | State::Held => color::WHITE,
        State::Stopped(_) | State::Failed(_) => color::RED,
    }
}

fn truncate(s: &str, width: usize) -> String {
    s.chars().take(width).collect()
}

#[cfg(test)]
mod tests {
    use super::row_lines;
    use crate::game::pack_list::{Row, Source, State};

    #[test]
    fn a_row_says_what_the_pack_is_and_what_it_is_doing() {
        let row = Row {
            pack_id: "example.lights".into(),
            version: "0.2.1".into(),
            name: "Lights".into(),
            authors: "A. Author".into(),
            size: 40 * 1024,
            required: false,
            pack_idx: 2,
            source: Source::Downloaded,
            state: State::Off,
            muted: true,
            letter_off: false,
            cosmetic: false,
        };
        let (head, detail) = row_lines(&row, true);
        assert_eq!(head, "> Lights 0.2.1 (optional, downloaded, 40 KB)");
        assert_eq!(detail, "    example.lights by A. Author: off, muted");

        let fetching = Row {
            name: "example.voice".into(),
            authors: String::new(),
            size: 0,
            required: true,
            source: Source::Zone,
            state: State::Fetching,
            muted: false,
            letter_off: false,
            cosmetic: false,
            ..row
        };
        let (head, detail) = row_lines(&fetching, false);
        assert_eq!(head, "  example.voice 0.2.1 (required, zone)");
        assert_eq!(detail, "    example.lights: fetching");
    }

    /// The chat lines shown now.
    fn shown(s: &super::Sandbox) -> Vec<String> {
        s.chat
            .lines(400, 100)
            .iter()
            .map(|l| l.text.clone())
            .collect()
    }

    fn pack_lines(s: &super::Sandbox) -> Vec<String> {
        shown(s)
            .into_iter()
            .filter(|l| l.starts_with("Pack"))
            .collect()
    }

    /// #405: `--pack` packs write one "Packs loaded (N)." line between
    /// them, not a "loaded from <path>" and a "script running" line each.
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
            pack: oss_proto::ext::PackEntry {
                id: id.into(),
                version: [1, 0, 0],
                sha256: [idx as u8; 32],
            },
        };
        (listing, Box::new(pack))
    }

    /// #409 review: a pack the zone never sends doesn't hold the line back
    /// for good. After the wait the line is written for what came, and the
    /// straggler gets its own red line, once.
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

    /// "Show cosmetics" off stops a running cosmetic pack (`examples/name-fx`)
    /// and leaves another (`examples/arena-clock`) running; on starts it again.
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
}
