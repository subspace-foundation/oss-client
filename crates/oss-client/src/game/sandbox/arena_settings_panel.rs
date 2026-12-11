//! The arena settings window in the game: opening it when the zone sends
//! `server.set`, its keys, the pointer, and carrying out what it asks (send
//! the changes, ask the zone again). The window itself is
//! [`crate::game::arena_settings`].

use oss_session::quickfix::{self, SettingLine};

use super::Sandbox;
use crate::game::arena_settings::{Action, ArenaSettingsUi, OPEN_UNASKED};
use crate::game::input::Stroke;
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

/// Lines the wheel moves the list by.
const WHEEL_LINES: i32 = 3;

impl Sandbox {
    /// The zone sent `server.set`. Asked for (or [`OPEN_UNASKED`]), it opens
    /// the window, or refreshes the one that is open; otherwise a chat line
    /// says it came.
    pub(super) fn arena_settings_arrived(&mut self, lines: Vec<SettingLine>, asked: bool) {
        if !asked && !OPEN_UNASKED && self.arena_settings.is_none() {
            self.message(
                "The zone sent its arena settings without being asked. ?quickfix opens them.",
                color::YELLOW,
            );
            return;
        }
        let query = if self.settings_query.is_empty() {
            "?quickfix".to_string()
        } else {
            self.settings_query.clone()
        };
        match self.arena_settings.as_mut() {
            Some(ui) => ui.reload(&query, lines),
            None => {
                let arena = self.pack_arena_name().unwrap_or_default();
                let arena = if arena.is_empty() {
                    "public"
                } else {
                    arena.as_str()
                };
                self.arena_settings = Some(ArenaSettingsUi::new(arena, &query, lines));
            }
        }
    }

    /// The zone refused the changes the window sent.
    pub(super) fn arena_settings_refused(&mut self) {
        if let Some(ui) = self.arena_settings.as_mut() {
            ui.refused();
        }
    }

    /// Notes the `?quickfix` line the player sent, so the window can ask the
    /// zone for the same settings again.
    pub(super) fn note_settings_query(&mut self, line: &str) {
        if quickfix::is_settings_command(line) {
            self.settings_query = line.trim().to_string();
        }
    }

    /// Keys while the window is up.
    pub(super) fn arena_settings_input(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool) {
        let Some(ui) = self.arena_settings.as_mut() else {
            return;
        };
        let action = ui.input(strokes, shift, ctrl);
        self.arena_settings_act(action);
    }

    /// A click while the window is up: it has the pointer.
    pub(super) fn arena_settings_click(&mut self, x: f32, y: f32) {
        let Some(ui) = self.arena_settings.as_mut() else {
            return;
        };
        let action = ui.click(x, y);
        self.arena_settings_act(action);
    }

    /// The wheel while the window is up scrolls its list.
    pub(super) fn arena_settings_wheel(&mut self, lines: f32) {
        if let Some(ui) = self.arena_settings.as_mut()
            && lines != 0.0
        {
            ui.scroll(if lines > 0.0 {
                -WHEEL_LINES
            } else {
                WHEEL_LINES
            });
        }
    }

    fn arena_settings_act(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Close => self.arena_settings = None,
            Action::Reload(line) => self.send_chat_line(&line),
            Action::Send { changes, permanent } => {
                let result = match self.net.as_mut() {
                    Some(net) => match net.session.send_setting_changes(&changes, permanent) {
                        Ok(_) => {
                            net.flush();
                            Ok(())
                        }
                        Err(e) => Err(e.to_string()),
                    },
                    None => Err("not connected to a zone".to_string()),
                };
                if let Some(ui) = self.arena_settings.as_mut() {
                    ui.sent(result);
                }
            }
        }
    }

    pub(super) fn draw_arena_settings(&mut self, c: &Canvas, r: &mut Renderer) {
        let cursor = self.pointer_at;
        if let Some(ui) = self.arena_settings.as_mut() {
            ui.draw(c, r, cursor);
        }
    }
}

#[cfg(test)]
mod tests {
    use oss_session::quickfix::parse_server_set;
    use winit::keyboard::KeyCode;

    use super::*;

    fn said(s: &Sandbox, text: &str) -> bool {
        s.chat.lines(200, 100).iter().any(|l| l.text.contains(text))
    }

    /// oss-client#373: asked-for settings open the window, which takes the
    /// keys, the wheel and the pointer until it closes; settings that come
    /// unasked only get a chat line.
    #[test]
    fn settings_open_the_window_which_has_the_keys_until_closed() {
        let lines = || parse_server_set(b"Bomb:BombExplodeDelay:150:::How long\r\n");
        let mut s = Sandbox::for_test();
        s.arena_settings_arrived(lines(), false);
        assert_eq!(s.arena_settings.is_some(), OPEN_UNASKED);
        if !OPEN_UNASKED {
            assert!(said(&s, "?quickfix opens them"));
        }
        s.arena_settings = None;

        s.note_settings_query("?quickfix bomb");
        s.note_settings_query("hello");
        assert_eq!(s.settings_query, "?quickfix bomb");
        s.arena_settings_arrived(lines(), true);
        assert!(s.arena_settings.is_some());
        assert!(s.client_menu_open());
        assert!(s.wheel(0.0, 0.0, -1.0), "the window takes the wheel");
        assert_eq!(s.click(-50.0, -50.0), None, "and the pointer");

        // Offline, a send can't go and the change is kept.
        s.arena_settings_input(&[Stroke::press(KeyCode::Enter)], false, false);
        s.arena_settings_input(&[Stroke::text('9')], false, false);
        s.arena_settings_input(&[Stroke::press(KeyCode::Enter)], false, false);
        s.arena_settings_input(&[Stroke::press(KeyCode::KeyS)], false, true);
        s.arena_settings_input(&[Stroke::press(KeyCode::Enter)], false, false);
        let ui = s.arena_settings.as_ref().unwrap();
        assert_eq!(ui.changed(), 1);

        // Esc warns about the unsent change, then closes.
        s.arena_settings_input(&[Stroke::press(KeyCode::Escape)], false, false);
        assert!(s.arena_settings.is_some());
        s.arena_settings_input(&[Stroke::press(KeyCode::Escape)], false, false);
        assert!(s.arena_settings.is_none());
        assert!(!s.client_menu_open());
    }
}
