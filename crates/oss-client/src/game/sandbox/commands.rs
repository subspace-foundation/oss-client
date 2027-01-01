//! The commands this client answers itself instead of sending them to the zone,
//! and the sandbox's own offline commands.

use oss_session::chat_type;
use oss_sim::Prize;

use super::Sandbox;
use crate::game::view::color;

impl Sandbox {
    /// Asks the zone to move us to `arena` (blank: the next public one). `?go`
    /// and the arena list both come here.
    pub(super) fn go_to_arena(&mut self, arena: &str) {
        if let Some(net) = self.net.as_mut() {
            net.session.change_arena(arena);
            net.flush();
        }
        self.message(
            if arena.is_empty() {
                "Entering a public arena...".to_string()
            } else {
                format!("Entering arena {arena}...")
            },
            color::GREEN,
        );
    }

    /// Commands Continuum answers itself instead of sending on (nullspace
    /// `ChatController::HandleInputCommands`): `?go`, `?namelen`, `?lines` and
    /// `?status`.
    /// `?news` is ours — Continuum opens the news in a window of its own, which we
    /// have no equivalent of, so it gets a command and a menu key. Returns true
    /// when the line was handled here.
    pub(super) fn client_command(&mut self, line: &str) -> bool {
        let (word, rest) = match line.split_once(' ') {
            Some((w, r)) => (w, r.trim()),
            None => (line, ""),
        };
        // Both forms, because both originals taught one: nullspace takes
        // "?namelen x" with a space, and SubSpace's own F1 help documents
        // "?namelen=x". A player who types the one we did not take got no reply at
        // all, because the line went to the zone, which has no such command.
        let (word, rest) = match word.split_once('=') {
            Some((w, r)) if rest.is_empty() => (w, r.trim()),
            _ => (word, rest),
        };
        match word.to_ascii_lowercase().as_str() {
            // Offline there is no arena and no ship to report on, so these fall
            // through to the sandbox's own command list instead of being swallowed.
            "?go" if self.online() => {
                self.go_to_arena(rest);
                true
            }
            "?namelen" if !rest.is_empty() => {
                let reply = self.chat.set_namelen(rest);
                self.message(reply, color::GREEN);
                true
            }
            // Continuum's own: "Changes number of displayed message lines". With
            // no number it says what it is, so a player who guesses the command
            // learns the setting rather than having the line go to the zone,
            // which has no such command and answers nothing.
            "?lines" => {
                let reply = self.chat.set_lines(rest);
                self.message(reply, color::GREEN);
                true
            }
            // The original's: with a name, that player; with none, the one
            // ticked in the stat box. Each use turns it on or off.
            "?ignore" => {
                self.ignore_command(rest);
                true
            }
            // The original's: kill notices step from the chat area to the
            // middle of the screen to nowhere.
            "?kill" if rest.is_empty() => {
                let next = self.display.kill_messages.next();
                self.display.kill_messages = next;
                self.display_changed = true;
                let reply = match next {
                    crate::config::KillMessages::Chat => "Kill notices: in the chat",
                    crate::config::KillMessages::Center => "Kill notices: mid-screen",
                    crate::config::KillMessages::Off => "Kill notices: hidden",
                };
                self.message(reply, color::GREEN);
                true
            }
            // Ours: the player's own HUD layout. Alone, it opens the HUD menu.
            "?hud" => {
                let reply = self.hud_command(rest);
                self.message(reply, color::GREEN);
                true
            }
            "?status" if rest.is_empty() && self.online() => {
                self.show_status();
                true
            }
            // Ours, and the same thing in a zone as offline: leave for the front
            // end, exactly as Q on the menu does. Neither the original client nor
            // ASSS has a `?quit`, so no zone is waiting for one.
            "?quit" if rest.is_empty() => {
                self.request_leave();
                true
            }
            "?news" if rest.is_empty() => {
                if self.news.is_empty() {
                    self.message("This zone has no news.", color::YELLOW);
                } else {
                    self.news_open = true;
                    self.news_scroll = 0;
                }
                true
            }
            _ => false,
        }
    }

    /// `?hud`: the player's pins on the HUD's parts (lua-client-api, "The
    /// player's side"), which beat every pack, and "Let packs change my
    /// HUD". Returns the reply.
    ///
    /// - `?hud` opens the HUD menu and says what is set and how to set it;
    /// - `?hud pin <part> [at=<anchor>,<dx>,<dy>] [half=|side=|lines=|width=|w=|h=<n>] [row] [hidden]`
    ///   pins a part, as `[hud]` writes pins;
    /// - `?hud hide <part>` and `?hud show <part>` hide and show it;
    /// - `?hud unpin <part>` gives it back to packs and the client;
    /// - `?hud reset` clears every pin: the classic HUD; again within ten
    ///   seconds, it puts them back;
    /// - `?hud clear` puts every `[hud]` setting back to its default, the
    ///   pins, packs and Boxed HUD; again within ten seconds, it puts them
    ///   back;
    /// - `?hud packs on|off` lets packs change the HUD, or not.
    ///
    /// A part is a slot's name (`energy_bar`, `radar`...) or a pack's panel,
    /// `<pack id>:<name>`.
    pub(super) fn hud_command(&mut self, rest: &str) -> String {
        let (verb, args) = rest.split_once(' ').unwrap_or((rest, ""));
        let (part, fields) = args.trim().split_once(' ').unwrap_or((args.trim(), ""));
        let part = part.to_ascii_lowercase();
        let checked = || crate::config::pin_slot(&part).map(|()| part.clone());
        let reply = match verb.to_ascii_lowercase().as_str() {
            "" => {
                self.open_hud_menu();
                let packs = if self.hud.packs_on { "on" } else { "off" };
                let pins: Vec<String> = self
                    .hud
                    .pins
                    .iter()
                    .map(|(part, pin)| {
                        let text = crate::config::pin_text(pin);
                        if text.is_empty() {
                            part.clone()
                        } else {
                            format!("{part} {text}")
                        }
                    })
                    .collect();
                let pins = if pins.is_empty() {
                    "none".to_string()
                } else {
                    pins.join("; ")
                };
                return format!(
                    "HUD: packs may change it: {packs}. Pinned: {pins}. \
                     ?hud pin|hide|show|unpin <part>, ?hud reset, ?hud clear, ?hud packs on|off"
                );
            }
            "pin" => checked().and_then(|part| {
                let pin = crate::config::parse_pin(fields)?;
                crate::config::pin_fits(&part, &pin)?;
                let text = crate::config::pin_text(&pin);
                self.hud.pins.insert(part.clone(), pin);
                Ok(format!("HUD: {part} pinned {text}").trim_end().to_string())
            }),
            "hide" | "show" => checked().map(|part| {
                let hide = verb.eq_ignore_ascii_case("hide");
                let pin = self.hud.pins.entry(part.clone()).or_default();
                pin.hidden = hide;
                // Shown with nothing else changed is no pin at all: the part
                // is the client's (or a pack's) again.
                if *pin == oss_sandbox::hud_slots::Pin::default() {
                    self.hud.pins.remove(&part);
                }
                format!("HUD: {part} {}", if hide { "hidden" } else { "shown" })
            }),
            "unpin" => checked().map(|part| match self.hud.pins.remove(&part) {
                Some(_) => format!("HUD: {part} is no longer pinned"),
                None => format!("HUD: {part} was not pinned"),
            }),
            // As the reset key: again soon after puts the pins back.
            "reset" if args.is_empty() => return self.hud_reset("?hud reset"),
            "clear" if args.is_empty() => return self.hud_clear("?hud clear"),
            "packs" => match crate::config::Hud::packs_word(args.trim()) {
                Some(on) => {
                    self.hud.packs_on = on;
                    Ok(format!(
                        "HUD: packs {} change it",
                        if on { "may" } else { "may not" }
                    ))
                }
                None => Err("?hud packs on or ?hud packs off".to_string()),
            },
            _ => Err(
                "?hud pin|hide|show|unpin <part>, ?hud reset, ?hud clear, ?hud packs on|off"
                    .to_string(),
            ),
        };
        match reply {
            Ok(text) => {
                self.hud_changed = true;
                text
            }
            Err(e) => format!("HUD: {e}"),
        }
    }

    /// `?ignore [name]`: toggles hiding a player's chat. With no name it is the
    /// player the player ticked in the stat box themselves, while the box's
    /// selection is still on them (see [`StatBox::ticked`]); otherwise it
    /// lists who is hidden (ours, so the command always answers).
    ///
    /// [`StatBox::ticked`]: crate::game::statbox::StatBox::ticked
    fn ignore_command(&mut self, name: &str) {
        let name = if name.is_empty() {
            self.ticked_name()
        } else {
            Some(name.to_string())
        };
        let reply = match name {
            Some(name) if self.chat_filters.toggle(&name) => format!("Hiding chat from {name}"),
            Some(name) => format!("Showing chat from {name} again"),
            None if self.chat_filters.ignored().is_empty() => {
                "Nobody's chat is hidden. ?ignore name, or tick a player first.".to_string()
            }
            None => format!("Hidden: {}", self.chat_filters.ignored().join(", ")),
        };
        self.message(reply, color::GREEN);
    }

    /// The player ticked on purpose, by name, if they are still the one at
    /// that id and not yourself. The box checks this only when it is laid
    /// out, which it is not while hidden, so it is checked here too.
    pub(super) fn ticked_name(&self) -> Option<String> {
        let session = &self.net.as_ref()?.session;
        still_ticked(self.statbox.ticked(), self.viewer_pid(), |pid| {
            session.player(pid).map(|p| p.name.clone())
        })
    }

    /// How this session is encrypted, for a player who wants to know.
    ///
    /// A session that offered OpenSec and got no answer in time falls back to
    /// VIE, which is no encryption worth the name and pins no server key. That
    /// is said once in the connecting status and once in a log line, and both
    /// are gone the moment login finishes -- so a player it happened to could
    /// not find out, and nor could anyone diagnosing it afterwards.
    pub(super) fn connection_line(&self) -> Option<String> {
        let (server, cipher) = self.net.as_ref()?.connection();
        Some(format!("Connection: {server} ({cipher})"))
    }

    /// `?status`: how far each upgradeable stat is toward its maximum, counted in
    /// whole upgrades as Continuum counts them (nullspace `GetShipStatusPercent`),
    /// and how the session is encrypted.
    fn show_status(&mut self) {
        if let Some(line) = self.connection_line() {
            self.chat_message(chat_type::ARENA, -1, None, line);
        }
        let me = self.me();
        if me.kind as usize >= self.world.settings.ships.len() {
            return;
        }
        let s = &self.world.settings.ships[me.kind as usize];
        let stats = me.stats;
        let shrapnel = me.shrapnel;
        let pct = |upgrade: u32, maximum: u32, current: u32| {
            if upgrade == 0 {
                return 100;
            }
            let max_upgrades = (maximum / upgrade).max(1);
            (current / upgrade) * 100 / max_upgrades
        };
        let line = format!(
            "Recharge:{}%  Thruster:{}%  Speed:{}%  Rotation:{}%  Shrapnel:{shrapnel}",
            pct(s.upgrade_recharge, s.maximum_recharge, stats.recharge),
            pct(s.upgrade_thrust, s.maximum_thrust, stats.thrust),
            pct(s.upgrade_speed, s.maximum_speed, stats.speed),
            pct(s.upgrade_rotation, s.maximum_rotation, stats.rotation),
        );
        self.chat_message(chat_type::ARENA, -1, None, line);
    }

    /// Offline `?commands`.
    pub(super) fn local_command(&mut self, line: &str) {
        let mut words = line.split_whitespace();
        match words.next().map(str::to_ascii_lowercase).as_deref() {
            Some("?help") => {
                self.message(
                    "Commands: ?ship <1-8>, ?prize <id|name>, ?quit",
                    color::GREEN,
                );
            }
            Some("?ship") => match words
                .next()
                .and_then(|w| w.parse::<u8>().ok())
                .filter(|n| (1..=8).contains(n))
            {
                Some(n) => self.request_ship(n - 1),
                None => self.message("Usage: ?ship <1-8>", color::YELLOW),
            },
            Some("?prize") => {
                let arg = words.next().unwrap_or("");
                let prize = arg.parse::<i32>().ok().or_else(|| {
                    Prize::ALL
                        .iter()
                        .find(|p| format!("{p:?}").eq_ignore_ascii_case(arg))
                        .map(|p| *p as i32)
                });
                match prize {
                    Some(id) if (-28..=28).contains(&id) => {
                        let mut ev = Vec::new();
                        let me = self.me_index();
                        self.world.apply_prize(me, id, &mut ev);
                        self.handle_events(&ev);
                    }
                    _ => self.message("Usage: ?prize <1-28 or name, e.g. Thor>", color::YELLOW),
                }
            }
            Some("?quit") => self.request_leave(),
            Some(c) if c.starts_with('?') => {
                self.message(format!("Unknown command {c}; try ?help"), color::YELLOW)
            }
            _ => self.message(format!("> {line}"), color::WHITE),
        }
    }
}

/// The ticked player's name if `ticked` is still the same player: someone at
/// that id now (`name_of`) with the name they had when they were ticked, and
/// not yourself (`me`).
fn still_ticked(
    ticked: Option<(i16, &str)>,
    me: i16,
    name_of: impl Fn(i16) -> Option<String>,
) -> Option<String> {
    let (pid, name) = ticked?;
    (pid != me && name_of(pid).as_deref() == Some(name)).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::still_ticked;

    /// Ticked, then hidden with F2, then the player leaves and someone else
    /// gets their id: bare `?ignore` names nobody, rather than the newcomer.
    #[test]
    fn a_tick_names_only_the_player_it_was_given_to() {
        let bob = Some((4, "Bob"));
        let here = |pid: i16| (pid == 4).then(|| "Bob".to_string());
        assert_eq!(still_ticked(bob, 1, here), Some("Bob".into()));
        assert_eq!(still_ticked(bob, 1, |_| None), None, "Bob left");
        assert_eq!(
            still_ticked(bob, 1, |_| Some("Ann".into())),
            None,
            "Ann has Bob's old id"
        );
        assert_eq!(still_ticked(bob, 4, here), None, "yourself");
        assert_eq!(still_ticked(None, 1, here), None, "nobody ticked");
    }

    /// `?hud` pins, hides, shows and unpins parts, resets them all, and turns
    /// packs off and on; each change is marked for the app to save, and a
    /// bad part or field changes nothing.
    #[test]
    fn hud_command_changes_the_players_pins() {
        let mut s = crate::game::sandbox::Sandbox::for_test();
        assert!(s.client_command("?hud pin radar at=bl,0,-20 side=96"));
        let pin = s.hud.pins.get("radar").copied().expect("pinned");
        assert_eq!(crate::config::pin_text(&pin), "at=bl,0,-20 side=96");
        assert!(std::mem::take(&mut s.hud_changed));
        s.hud_command("hide example-pack:score");
        assert!(s.hud.pins["example-pack:score"].hidden);
        s.hud_command("show example-pack:score");
        assert!(
            !s.hud.pins.contains_key("example-pack:score"),
            "nothing left to pin"
        );
        s.hud_command("pin example-pack:score w=40");
        s.hud_command("hide example-pack:score");
        s.hud_command("show example-pack:score");
        assert_eq!(
            s.hud.pins["example-pack:score"].size.w,
            Some(40),
            "the size stays"
        );
        assert!(s.hud_command("unpin radar").contains("no longer pinned"));
        assert!(!s.hud.pins.contains_key("radar"));
        s.hud_changed = false;
        for bad in [
            "pin nonsense",
            "pin chat",
            "pin chat lines=x",
            "pin radar row",
            "pin radar half=100",
            "pin example-pack:score side=90",
            "pin bad=pack:x hidden",
            "hide pack:Bad-Name",
            "packs maybe",
            "fly",
        ] {
            let reply = s.hud_command(bad);
            assert!(reply.starts_with("HUD: "), "{bad}: {reply}");
            assert!(!s.hud_changed, "{bad} changed nothing");
        }
        assert_eq!(s.hud_command("packs off"), "HUD: packs may not change it");
        assert!(!s.hud.packs_on);
        assert_eq!(
            s.hud_command("reset"),
            "HUD reset to classic. ?hud reset again to undo."
        );
        assert!(s.hud.pins.is_empty() && s.hud_changed);
        assert!(s.hud_command("").contains("Pinned: none"));
    }
}
