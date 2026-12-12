//! The Esc menu: its rows, its keys, and leaving the game from it.

use oss_session::SPECTATOR;
use winit::keyboard::KeyCode;

use super::Sandbox;
use crate::game::input::{Action, Stroke};
use crate::game::start_spots::Rect;
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

impl Sandbox {
    /// Keys while the menu is up.
    pub(super) fn menu_input(
        &mut self,
        edges: &[Action],
        strokes: &[Stroke],
        (shift, ctrl): (bool, bool),
    ) {
        // The menu lists F2 and F12, so they work while it is up -- they used to
        // be thrown away unread here -- and it stays up, because in Continuum the
        // menu is where display switches are flipped. F11 changes ship, so it
        // puts the menu away as choosing a ship does.
        for e in edges {
            match e {
                Action::StatBox => self.statbox.cycle(),
                Action::ShowFps => self.fps_view = self.fps_view.next(),
                Action::Spectate => {
                    self.toggle_spectator();
                    self.menu = false;
                }
                _ => {}
            }
        }
        for stroke in strokes {
            // Esc+F3, F4, F5, F6 and F8: the original client's display switches.
            // The menu stays up, and the key is the menu's until let go, so the
            // weapon it fires in flight does not fire.
            // Only the bare key: Shift or Ctrl with it is not the switch.
            if let Some(key) = stroke.first_press()
                && !shift
                && !ctrl
                && flip_display(&mut self.display, key)
            {
                self.display_changed = true;
                self.keys_taken.push(key);
                continue;
            }
            // Keys that type nothing never reach Continuum's menu, so they
            // leave it up: F1 opens the help, and PgUp/PgDn adjust the stat
            // box, as the original's menu says. Ctrl+PgUp/PgDn scroll the log
            // the menu has put on screen (ours; Continuum cannot scroll), and
            // so does the wheel over it.
            if let Some(key @ (KeyCode::PageUp | KeyCode::PageDown)) = stroke.key {
                let down = key == KeyCode::PageDown;
                if ctrl {
                    self.chat.scroll_by(if down { -1 } else { 1 });
                } else if self.statbox.resize(down) {
                    self.display.statbox_rows = self.statbox.asked_rows() as u32;
                    self.display_changed = true;
                }
            }
            if stroke.first_press() == Some(KeyCode::F1) {
                self.help_open = true;
                self.help_page = 0;
                self.menu = false;
            }
            // `[` and `]` change the chat tab and leave the menu up (ours, as the
            // tabs are). Not the arrows: the flying keys stay live in the menu,
            // and those turn the ship.
            if let Some(step) = match stroke.text {
                Some('[') => Some(-1),
                Some(']') => Some(1),
                _ => None,
            } {
                self.chat.set_tab(self.chat.tab().step(step));
                continue;
            }
            // The menu answers to typed characters, and whichever one comes is
            // the last: "Any other key to resume game", which then types as
            // usual.
            if let Some(c) = stroke.text {
                let handled = self.menu_key(c);
                self.menu = false;
                if !handled {
                    self.chat.type_char(c);
                }
            }
        }
        if !self.menu {
            self.chat.scroll_to_bottom();
        }
    }

    /// Q on the menu, or `?quit`: leave the game and go back to the front end.
    ///
    /// Not out of the program -- that is the front end's own Quit. nullspace does
    /// the same, returning its `Run` loop to `GameScreen::MainMenu` when `Game`
    /// ends, and only the main menu breaks the loop.
    pub(super) fn request_leave(&mut self) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        if !self.can_leave() {
            // The original client's own wording, shown while it waits
            // (`SUBSPACE.EXE`, and nullspace's `Game::Update`).
            self.message("Exiting game...", color::YELLOW);
        }
    }

    /// Whether leaving is allowed yet: half your energy, as both originals ask, so
    /// that a losing fight cannot be quit out of. Spectators and a dead ship may go
    /// at once, and offline there is nobody to dodge.
    pub(super) fn can_leave(&self) -> bool {
        let me = self.me();
        may_leave(
            self.online() && !self.spectating && me.is_alive(),
            me.energy_points(),
            me.stats.max_energy as i32,
        )
    }

    /// The keystroke a click at this point means, where it lands on a menu row.
    ///
    /// `None` when the menu is down or the click missed every row -- and a miss
    /// inside the menu is still a miss, not "any other key", because a pointer
    /// that dismisses the menu wherever it lands would make the ships
    /// unclickable at the edges.
    pub fn click(&mut self, x: f32, y: f32) -> Option<Stroke> {
        if self.arena_settings.is_some() {
            self.arena_settings_click(x, y);
            return None;
        }
        if self.click_arena_list(x, y) || self.click_link(x, y) {
            self.unfocus_fields();
            return None;
        }
        if !self.menu {
            if !self.press_widget(x, y) && !self.click_pack(x, y) {
                self.click_ship(x, y);
            }
            return None;
        }
        self.menu_spots
            .iter()
            .find(|(rect, _)| rect.holds(x, y))
            .map(|(_, stroke)| *stroke)
    }

    /// One of the menu's own keys, or `false` for "any other key".
    fn menu_key(&mut self, ch: char) -> bool {
        let Some(choice) = menu_choice(ch, !self.news.is_empty(), self.online()) else {
            // A pack's row (#407): its menu key, as if pressed in flight.
            let rows = self.pack_rows();
            let ch = ch.to_ascii_lowercase();
            let Some((_, _, key)) = rows.into_iter().find(|(c, _, _)| *c == ch) else {
                return false;
            };
            let out = self.pack_host.open_menu(&key);
            self.pack_requests(out);
            return true;
        };
        match choice {
            MenuChoice::Quit => self.request_leave(),
            MenuChoice::Options => self.open_settings = true,
            MenuChoice::Spectate => self.request_ship(SPECTATOR),
            MenuChoice::News => {
                self.news_open = true;
                self.news_scroll = 0;
            }
            MenuChoice::Ship(kind) => self.request_ship(kind),
            MenuChoice::FrameRate => self.fps_view = self.fps_view.next(),
            MenuChoice::Arenas => self.ask_for_arenas(),
            MenuChoice::Packs => self.open_packs(),
            MenuChoice::IgnoreMacros => {
                self.display.ignore_macros = !self.display.ignore_macros;
                self.display_changed = true;
                let reply = if self.display.ignore_macros {
                    "Other players' macros: hidden"
                } else {
                    "Other players' macros: shown"
                };
                self.message(reply, color::GREEN);
            }
            MenuChoice::Banner => {
                // Chosen now, so offered to this zone even if one went before.
                self.own_seq_sent = false;
                match self.send_banner() {
                    Ok(()) => self.message(
                        "Banner sent. A zone shows it once you are in a ship, if it allows banners",
                        color::GREEN,
                    ),
                    Err(e) => self.message(e, color::GREEN),
                }
            }
        }
        true
    }

    /// The menu's rows for running packs with a menu key: each pack's letter
    /// in the menu, its name and the key it bound ([`pack_rows`]).
    fn pack_rows(&self) -> Vec<(char, String, String)> {
        pack_rows(
            &self.pack_host.menu_entries(),
            !self.news.is_empty(),
            self.online(),
        )
    }

    /// The digit keys the menu's eight ships answer to, in order, so a click on
    /// a ship row is the same keystroke as typing its number.
    const SHIP_DIGITS: [KeyCode; 8] = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
    ];

    /// The menu, in the box SubSpace and Continuum draw it in: keys down the left,
    /// ships down the right from column 26, and the line that says any other key
    /// puts it away. The wording and the columns are the original client's own
    /// (`SUBSPACE.EXE`, the block of strings beginning `-= Menu =-`); the frame,
    /// the fill and the rule under the title are Continuum's, out of `colors.bm2`.
    /// Only the entries this client actually has are listed.
    ///
    /// The rows are clickable, and a click on one **is** that key: the row
    /// records the keystroke it answers to and the click puts it on the input
    /// queue, so the menu's own logic never learns there was a pointer. That is
    /// only possible because a keystroke is one thing carrying its character --
    /// the menu reads characters, so a click that could only press a key code
    /// would do nothing here, exactly as `--press` could not.
    pub(super) fn draw_menu(&mut self, c: &Canvas, r: &mut Renderer) {
        let ships = [
            "Ships",
            "1 = Warbird",
            "2 = Javelin",
            "3 = Spider",
            "4 = Leviathan",
            "5 = Terrier",
            "6 = Weasel",
            "7 = Lancaster",
            "8 = Shark",
        ];
        let packs = self.pack_rows();
        let keys = menu_keys(&self.display, self.online(), !self.news.is_empty(), &packs);
        self.menu_spots.clear();
        // Spectator is a row under the eight ships, and it is there whether or
        // not there is a zone: "there's no spectator mode anywhere in the game
        // options menu" was the row being hidden offline, which is where the
        // lead was.
        let rows = keys.len().max(ships.len() + 1);

        // 40 characters across, as the original's longest line is, and up at the
        // top of the screen: the menu puts the whole message log on screen beneath
        // it, which is the point of it being out of the way (nullspace keeps the
        // same `(centred, y = 3)`).
        let w = 40.0 * 8.0;
        let h = menu_height(rows);
        let x = ((c.view_w - w) / 2.0).floor();
        let y = 4.0;
        c.panel(r, x, y, w, h);
        c.text_center(r, x + w / 2.0, y + 1.0, color::GREEN, "-= Menu =-");
        c.separator(r, x, y + 13.0, w);

        let row_y = |i: usize| y + 18.0 + i as f32 * 12.0;
        let half = 26.0 * 8.0;
        for (i, (line, stroke)) in keys.iter().enumerate() {
            self.menu_spots
                .push((Rect::new(x, row_y(i) - 1.0, half, 12.0), *stroke));
            c.text(r, x + 2.0, row_y(i), color::WHITE, line);
        }
        // The ships sit at column 26 of the box, where the original puts them, with
        // their heading in dark red and spectator under the eighth.
        let ship_x = x + 2.0 + half;
        for (i, line) in ships.iter().enumerate() {
            let colour = if i == 0 {
                color::DARK_RED
            } else {
                color::WHITE
            };
            // The heading is a heading; the eight under it are the ships, by the
            // digit the menu already answers to.
            if let Some(digit) = char::from_digit(i as u32, 10).filter(|_| i > 0) {
                let key = Self::SHIP_DIGITS[i - 1];
                self.menu_spots.push((
                    Rect::new(ship_x - 2.0, row_y(i) - 1.0, w - half, 12.0),
                    Stroke::press(key).typing(digit),
                ));
            }
            c.text(r, ship_x, row_y(i), colour, line);
        }
        self.menu_spots.push((
            Rect::new(ship_x - 2.0, row_y(ships.len()) - 1.0, w - half, 12.0),
            Stroke::press(KeyCode::KeyS).typing('s'),
        ));
        c.text(r, ship_x, row_y(ships.len()), color::WHITE, "S = Spectator");
        c.text(
            r,
            x + 2.0,
            row_y(rows),
            color::WHITE,
            "PgUp/PgDn = Adjust stat box",
        );
        c.text_center(
            r,
            x + w / 2.0,
            row_y(rows + 1),
            color::YELLOW,
            "Any other key to resume game",
        );
    }
}

/// The menu's key column: each row's text and the keystroke a click on it
/// is. The arena list is there in a zone, the news row when there is news.
fn menu_keys(
    display: &crate::config::Display,
    online: bool,
    has_news: bool,
    packs: &[(char, String, String)],
) -> Vec<(String, Stroke)> {
    let mut keys: Vec<(String, Stroke)> = vec![
        ("Q  = Quit".into(), Stroke::press(KeyCode::KeyQ).typing('q')),
        ("F1 = Help".into(), Stroke::press(KeyCode::F1)),
        ("F2 = Stat box".into(), Stroke::press(KeyCode::F2)),
        (
            on_off("F3 = Name tags", display.name_tags),
            Stroke::press(KeyCode::F3),
        ),
        (
            on_off("F4 = Radar", display.radar),
            Stroke::press(KeyCode::F4),
        ),
        (
            on_off("F5 = Messages", display.messages),
            Stroke::press(KeyCode::F5),
        ),
        (
            on_off("F6 = Help ticker", display.help_ticker),
            Stroke::press(KeyCode::F6),
        ),
        (
            on_off("F8 = Engine sounds", display.engine_sounds),
            Stroke::press(KeyCode::F8),
        ),
    ];
    if online {
        keys.push((
            " A = Arena list".into(),
            Stroke::press(KeyCode::KeyA).typing('a'),
        ));
    }
    if has_news {
        keys.push((
            " N = Zone news".into(),
            Stroke::press(KeyCode::KeyN).typing('n'),
        ));
    }
    keys.push((
        " B = Set banner".into(),
        Stroke::press(KeyCode::KeyB).typing('b'),
    ));
    keys.push((
        on_off(" I = Ignore macros", display.ignore_macros),
        Stroke::press(KeyCode::KeyI).typing('i'),
    ));
    keys.push((
        " O = Options".into(),
        Stroke::press(KeyCode::KeyO).typing('o'),
    ));
    keys.push((
        " P = Packs".into(),
        Stroke::press(KeyCode::KeyP).typing('p'),
    ));
    keys.push(("F12= Frame rate".into(), Stroke::press(KeyCode::F12)));
    // The packs' own menus (#407), under the client's rows.
    for (c, name, _) in packs {
        let name: String = name.chars().take(20).collect();
        keys.push((
            format!(" {} = {name}", c.to_ascii_uppercase()),
            Stroke::press(letter_key(*c)).typing(*c),
        ));
    }
    keys
}

/// Each running pack's letter in the Esc menu (#407), given its `(name,
/// key)` ([`crate::game::packs::Packs::menu_entries`]): the pack's own letter
/// key when the menu doesn't use that letter, else (and for a key that isn't
/// a letter, F7 say) the first letter, from E on ([`FREE_LETTERS`]), that
/// neither the menu nor another pack uses. So the Bots pack, whose B is the
/// menu's banner, is Esc then E. A pack is left out only when no letter is
/// free.
fn pack_rows(
    entries: &[(String, String)],
    has_news: bool,
    online: bool,
) -> Vec<(char, String, String)> {
    let menu_free = |c: char| menu_choice(c, has_news, online).is_none();
    let own = |key: &str| -> Option<char> {
        let mut chars = key.chars();
        let c = chars.next()?.to_ascii_lowercase();
        (chars.next().is_none() && c.is_ascii_lowercase()).then_some(c)
    };
    let mut letters: Vec<Option<char>> = vec![None; entries.len()];
    let mut taken: Vec<char> = Vec::new();
    for (i, (_, key)) in entries.iter().enumerate() {
        if let Some(c) = own(key).filter(|c| menu_free(*c) && !taken.contains(c)) {
            letters[i] = Some(c);
            taken.push(c);
        }
    }
    for slot in letters.iter_mut().filter(|l| l.is_none()) {
        if let Some(c) = FREE_LETTERS
            .chars()
            .find(|c| menu_free(*c) && !taken.contains(c))
        {
            *slot = Some(c);
            taken.push(c);
        }
    }
    entries
        .iter()
        .zip(letters)
        .filter_map(|((name, key), c)| Some((c?, name.clone(), key.clone())))
        .collect()
}

/// The order [`pack_rows`] hands out letters in when a pack can't have its
/// own: from E, so the Bots pack (B, taken by the banner) lands on E, the
/// maintainer's choice; A to D last.
const FREE_LETTERS: &str = "efghjklmnrtuvwxyzabcd";

/// The key code of a lower-case letter, for a pack row's click.
fn letter_key(c: char) -> KeyCode {
    const KEYS: [KeyCode; 26] = [
        KeyCode::KeyA,
        KeyCode::KeyB,
        KeyCode::KeyC,
        KeyCode::KeyD,
        KeyCode::KeyE,
        KeyCode::KeyF,
        KeyCode::KeyG,
        KeyCode::KeyH,
        KeyCode::KeyI,
        KeyCode::KeyJ,
        KeyCode::KeyK,
        KeyCode::KeyL,
        KeyCode::KeyM,
        KeyCode::KeyN,
        KeyCode::KeyO,
        KeyCode::KeyP,
        KeyCode::KeyQ,
        KeyCode::KeyR,
        KeyCode::KeyS,
        KeyCode::KeyT,
        KeyCode::KeyU,
        KeyCode::KeyV,
        KeyCode::KeyW,
        KeyCode::KeyX,
        KeyCode::KeyY,
        KeyCode::KeyZ,
    ];
    KEYS[(c as u8).saturating_sub(b'a').min(25) as usize]
}

/// The menu box's height for `rows` rows of keys: the title, the rows, the
/// bottom line and "Any other key".
fn menu_height(rows: usize) -> f32 {
    20.0 + (rows as f32 + 2.0) * 12.0
}

/// A menu row for a display switch, with its state in the box's last
/// column, so the menu says what the key will change.
fn on_off(row: &str, on: bool) -> String {
    format!("{row:<22}{}", if on { "on" } else { "off" })
}

/// Esc+F3, F4, F5, F6 or F8: flips that display switch and says so; any other
/// key changes nothing.
fn flip_display(d: &mut crate::config::Display, key: KeyCode) -> bool {
    let switch = match key {
        KeyCode::F3 => &mut d.name_tags,
        KeyCode::F4 => &mut d.radar,
        KeyCode::F5 => &mut d.messages,
        KeyCode::F6 => &mut d.help_ticker,
        KeyCode::F8 => &mut d.engine_sounds,
        _ => return false,
    };
    *switch = !*switch;
    true
}

/// Whether a player may leave the game yet.
///
/// Both originals make you wait until half your energy is back before the menu's Q
/// takes effect, so that a fight being lost cannot be quit out of: nullspace's
/// `Game::Update` tests `self->energy >= half_energy` with `half_energy` half the
/// ship's maximum, and shows "Exiting game..." until then. `in_a_fight` is false
/// for a spectator, a dead ship and an offline game, where there is nobody to dodge.
fn may_leave(in_a_fight: bool, energy: i32, max_energy: i32) -> bool {
    !in_a_fight || energy * 2 >= max_energy
}

/// What one of the menu's own keys means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuChoice {
    Quit,
    Options,
    Spectate,
    News,
    Ship(u8),
    /// Esc then F: Continuum's frame-rate key, which its menu does not list.
    FrameRate,
    /// Esc then A: the zone's arena list.
    Arenas,
    /// Esc then P: the Packs menu.
    Packs,
    /// Esc then I: other players' macro messages hidden or shown.
    IgnoreMacros,
    /// Esc then B: your banner sent again, from its file.
    Banner,
}

/// What a character typed on the menu does, or `None` for "any other key to
/// resume game".
///
/// Pulled out of the menu itself so that which rows the menu offers can be
/// checked without a window and a renderer. The only thing that varies is the
/// news row, which is there when the zone sent any news: spectator used to vary
/// too -- it was answered only when there was a zone -- and that is what left
/// the offline sandbox's menu with no spectator on it at all.
fn menu_choice(ch: char, has_news: bool, online: bool) -> Option<MenuChoice> {
    match ch.to_ascii_lowercase() {
        'q' => Some(MenuChoice::Quit),
        'o' => Some(MenuChoice::Options),
        's' => Some(MenuChoice::Spectate),
        'n' if has_news => Some(MenuChoice::News),
        'f' => Some(MenuChoice::FrameRate),
        'a' if online => Some(MenuChoice::Arenas),
        'p' => Some(MenuChoice::Packs),
        'i' => Some(MenuChoice::IgnoreMacros),
        'b' => Some(MenuChoice::Banner),
        d @ '1'..='8' => Some(MenuChoice::Ship(d as u8 - b'1')),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MenuChoice, flip_display, may_leave, menu_choice, menu_height, menu_keys, on_off, pack_rows,
    };
    use crate::config::Display;
    use crate::game::input::{Action, InputState, Stroke};
    use crate::game::sandbox::Sandbox;
    use winit::keyboard::KeyCode;

    /// Each of the four keys flips its own switch and no other; any other
    /// key flips nothing.
    #[test]
    fn the_display_keys_flip_their_own_switch() {
        let mut d = Display::default();
        assert!(flip_display(&mut d, KeyCode::F3));
        assert_eq!(
            d,
            Display {
                name_tags: false,
                ..Display::default()
            }
        );
        assert!(flip_display(&mut d, KeyCode::F4));
        assert!(flip_display(&mut d, KeyCode::F5));
        assert!(flip_display(&mut d, KeyCode::F8));
        assert!(!d.radar && !d.messages && !d.engine_sounds);
        assert!(flip_display(&mut d, KeyCode::F6));
        assert!(d.help_ticker);
        for key in [KeyCode::F2, KeyCode::F7, KeyCode::F12, KeyCode::KeyQ] {
            assert!(!flip_display(&mut d, key), "{key:?}");
        }
        assert!(flip_display(&mut d, KeyCode::F3));
        assert!(d.name_tags, "a second press turns it back on");
    }

    /// Esc, then F3, F4 and F5 held down: the switches flip, the menu stays
    /// up, and the rocket, brick and decoy those keys fire in flight do not
    /// fire -- they are held-key weapons, so clearing the key's edge alone
    /// would not have stopped them. Let go and pressed again with the menu
    /// down, F3 is the rocket key once more.
    #[test]
    fn esc_f3_f4_f5_switch_the_display_and_fire_nothing() {
        let mut s = Sandbox::for_test();
        let mut input = InputState::default();
        input.press(Stroke::press(KeyCode::Escape));
        s.update(&mut input);
        input.release(KeyCode::Escape);
        assert!(s.menu);
        for key in [KeyCode::F3, KeyCode::F4, KeyCode::F5, KeyCode::F6] {
            input.press(Stroke::press(key));
        }
        s.update(&mut input);
        assert!(s.menu, "the menu stays up");
        assert!(!s.display.name_tags && !s.display.radar && !s.display.messages);
        assert!(s.display.engine_sounds);
        assert!(s.display_changed, "the app is told to save them");
        assert!(s.display.help_ticker, "Esc+F6 turned the ticker on");
        for weapon in [Action::Rocket, Action::Brick, Action::Decoy, Action::Thor] {
            assert!(!input.action_held(weapon), "{weapon:?} fired from the menu");
        }
        for key in [KeyCode::F3, KeyCode::F4, KeyCode::F5, KeyCode::F6] {
            input.release(key);
        }
        // Esc puts the menu away; then F3 is the rocket again.
        input.press(Stroke::press(KeyCode::Escape));
        s.update(&mut input);
        input.release(KeyCode::Escape);
        assert!(!s.menu);
        input.press(Stroke::press(KeyCode::F3));
        assert!(input.action_held(Action::Rocket));
    }

    /// With every row it can have (a zone, with news), the menu sits in the
    /// top half of a 640x480 view, so the log it puts on screen is still
    /// below it.
    #[test]
    fn the_menu_fits_a_640_by_480_view() {
        let keys = menu_keys(&Display::default(), true, true, &[]);
        // The ship column is eight ships, its heading and Spectator.
        let rows = keys.len().max(10);
        assert!(
            4.0 + menu_height(rows) <= 480.0 / 2.0,
            "{rows} rows are {} high",
            menu_height(rows)
        );
    }

    fn menu_up() -> (Sandbox, InputState) {
        let mut s = Sandbox::for_test();
        let mut input = InputState::default();
        input.press(Stroke::press(KeyCode::Escape));
        s.update(&mut input);
        input.release(KeyCode::Escape);
        assert!(s.menu);
        (s, input)
    }

    fn tap(s: &mut Sandbox, input: &mut InputState, key: KeyCode) {
        input.press(Stroke::press(key));
        s.update(input);
        input.release(key);
    }

    /// Shift+F3 or Ctrl+F3 on the menu is not the name-tag switch.
    #[test]
    fn only_the_bare_f_key_flips_a_switch() {
        let (mut s, mut input) = menu_up();
        for held in [KeyCode::ShiftLeft, KeyCode::ControlLeft] {
            input.press(Stroke::press(held));
            tap(&mut s, &mut input, KeyCode::F3);
            input.release(held);
            assert!(s.display.name_tags, "{held:?}+F3 flipped it");
        }
        assert!(!s.display_changed);
        tap(&mut s, &mut input, KeyCode::F3);
        assert!(!s.display.name_tags);
    }

    /// Esc+PgUp/PgDn size the stat box and keep the size; Ctrl+PgUp/PgDn
    /// scroll the log instead and leave the box alone.
    #[test]
    fn menu_page_keys_size_the_box_and_ctrl_scrolls_the_log() {
        let (mut s, mut input) = menu_up();
        let rows = s.display.statbox_rows;
        tap(&mut s, &mut input, KeyCode::PageUp);
        assert_eq!(s.display.statbox_rows, rows - 1);
        assert!(s.display_changed, "the app is told to save it");
        assert!(s.menu, "the menu stays up");
        tap(&mut s, &mut input, KeyCode::PageDown);
        assert_eq!(s.display.statbox_rows, rows);
        for _ in 0..30 {
            s.message("a line", crate::game::view::color::WHITE);
        }
        input.press(Stroke::press(KeyCode::ControlLeft));
        tap(&mut s, &mut input, KeyCode::PageUp);
        tap(&mut s, &mut input, KeyCode::PageUp);
        input.release(KeyCode::ControlLeft);
        assert_eq!(s.chat.scrolled(), 2);
        assert_eq!(s.display.statbox_rows, rows, "the box is left alone");
    }

    /// `?kill` steps kill notices from the chat to mid-screen to nowhere and
    /// round again, and the app is told to keep the choice.
    #[test]
    fn kill_steps_where_kill_notices_go() {
        use crate::config::KillMessages;
        let mut s = Sandbox::for_test();
        let lines = |s: &Sandbox| s.chat.lines(200, 100).len();
        let before = lines(&s);
        s.kill_notice("a(0) killed by: b".into(), 0);
        assert_eq!(lines(&s), before + 1, "in the chat by default");
        assert!(s.client_command("?kill"));
        assert_eq!(s.display.kill_messages, KillMessages::Center);
        assert!(s.display_changed);
        let before = lines(&s);
        s.kill_notice("a(0) killed by: b".into(), 0);
        assert_eq!(lines(&s), before, "mid-screen, not in the chat");
        assert!(s.centre_note.is_some());
        assert!(s.client_command("?kill"));
        s.centre_note = None;
        s.kill_notice("a(0) killed by: b".into(), 0);
        assert!(
            s.centre_note.is_none() && lines(&s) == before + 1,
            "only the reply"
        );
        assert!(s.client_command("?kill"));
        assert_eq!(s.display.kill_messages, KillMessages::Chat);
    }

    /// `?ignore name` toggles; with no name and nobody ticked it answers
    /// with who is hidden rather than sending the line on.
    #[test]
    fn ignore_takes_a_name_or_lists() {
        let mut s = Sandbox::for_test();
        assert!(s.client_command("?ignore Bob"));
        assert_eq!(s.chat_filters.ignored(), ["bob"]);
        assert!(s.client_command("?ignore"));
        assert_eq!(s.chat_filters.ignored(), ["bob"], "nobody ticked: a list");
        assert!(s.client_command("?ignore bob"));
        assert!(s.chat_filters.ignored().is_empty());
    }

    /// Esc+I flips hiding macros, puts the menu away as letters do, and is
    /// kept.
    #[test]
    fn esc_i_flips_ignoring_macros() {
        let (mut s, mut input) = menu_up();
        input.press(Stroke::press(KeyCode::KeyI).typing('i'));
        s.update(&mut input);
        input.release(KeyCode::KeyI);
        assert!(s.display.ignore_macros);
        assert!(s.display_changed);
        assert!(!s.menu);
    }

    /// The chat lines shown now.
    fn shown(s: &Sandbox) -> Vec<String> {
        s.chat
            .lines(400, 100)
            .iter()
            .map(|l| l.text.clone())
            .collect()
    }

    /// #407: a pack keeps its own letter in the Esc menu when the menu
    /// doesn't use it; otherwise, or for a key that isn't a letter, it gets
    /// the first free letter.
    #[test]
    fn packs_get_their_own_letter_or_the_first_free_one() {
        let e = |name: &str, key: &str| (name.to_string(), key.to_string());
        let rows = pack_rows(
            &[
                e("Bots", "B"),
                e("Voice Menu", "V"),
                e("Quiz", "Q"),
                e("Clock", "F7"),
                e("Other bots", "B"),
            ],
            false,
            true,
        );
        let letters: Vec<(char, &str)> = rows.iter().map(|(c, n, _)| (*c, n.as_str())).collect();
        // B is the banner and Q is Quit: those packs, and the one whose key
        // isn't a letter, get free letters from E on (F is the frame rate,
        // I the macros).
        assert_eq!(
            letters,
            vec![
                ('e', "Bots"),
                ('v', "Voice Menu"),
                ('g', "Quiz"),
                ('h', "Clock"),
                ('j', "Other bots"),
            ]
        );
        assert_eq!(rows[3].2, "F7", "the key the pack bound is kept");
        assert_eq!(rows[0].2, "B", "Esc then E sends Bots its own B");
    }

    /// #407: with the Bots pack running, the Esc menu lists "E = Bots" (B
    /// stays the banner), and Esc then E opens its window: the pack takes the
    /// key capture, and nothing is typed or sent.
    #[test]
    fn esc_then_e_opens_the_bots_pack() {
        let bots = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/bots");
        let mut s = Sandbox::for_test();
        s.load_local_pack(&bots);
        let mut input = InputState::default();
        s.update(&mut input);
        assert!(s.pack_host.is_running("foundation.bots"));
        let packs = s.pack_rows();
        assert_eq!(packs, vec![('e', "Bots".to_string(), "B".to_string())]);
        let rows = menu_keys(&s.display, false, false, &packs);
        assert!(rows.iter().any(|(t, _)| t == " E = Bots"), "{rows:?}");
        assert!(rows.iter().any(|(t, _)| t == " B = Set banner"));

        input.press(Stroke::press(KeyCode::Escape));
        s.update(&mut input);
        input.release(KeyCode::Escape);
        assert!(s.menu);
        input.press(Stroke::press(KeyCode::KeyE).typing('e'));
        s.update(&mut input);
        assert!(!s.menu, "the menu is put away");
        assert!(s.chat.input.is_empty(), "no e typed");
        assert!(s.pack_host.capture_held(), "the Bots window has the keys");
        assert!(
            !shown(&s).iter().any(|l| l.contains("banner")),
            "{:?}",
            shown(&s)
        );
    }

    /// Esc+B with no banner set says where to set one, and puts the menu
    /// away like the other letter rows.
    #[test]
    fn esc_b_without_a_banner_says_where_to_set_one() {
        let (mut s, mut input) = menu_up();
        input.press(Stroke::press(KeyCode::KeyB).typing('b'));
        s.update(&mut input);
        assert!(!s.menu);
        assert!(
            shown(&s).iter().any(|l| l.contains("[profile] banner")),
            "{:?}",
            shown(&s)
        );
    }

    /// A banner file is read and matched to the game's colours; a wrong
    /// size is refused with its size, and with no zone nothing is sent.
    #[test]
    fn a_banner_file_is_read_and_checked() {
        let dir = std::env::temp_dir().join(format!("oss-banner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut palette = [[0u8; 3]; 256];
        palette[5] = [200, 10, 10];
        let mut s = Sandbox::for_test();
        s.art.banner_palette = Some(Box::new(palette));
        let small = dir.join("small.bmp");
        std::fs::write(&small, bmp24(4, 4, [200, 10, 10])).unwrap();
        s.banner_file = Some(small);
        let e = s.send_banner().unwrap_err();
        assert!(e.contains("4x4"), "{e}");
        let right = dir.join("right.bmp");
        std::fs::write(&right, bmp24(12, 8, [199, 12, 9])).unwrap();
        s.banner_file = Some(right);
        let e = s.send_banner().unwrap_err();
        assert!(
            e.contains("there is none here"),
            "read and matched, then: {e}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A sandbox with a zone session behind it, a palette with colour 5 a
    /// clear red, and a 12x8 banner file of that red (with a 4x4 one for a
    /// wrong size), in its own folder.
    fn with_session_and_banner() -> (Sandbox, oss_net::Server<u8>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "oss-banner-net-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mine.bmp");
        std::fs::write(&file, bmp24(12, 8, [199, 12, 9])).unwrap();
        let mut palette = [[0u8; 3]; 256];
        palette[5] = [200, 10, 10];
        let mut s = Sandbox::for_test();
        s.art.banner_palette = Some(Box::new(palette));
        s.banner_file = Some(file);
        let session = oss_session::Session::new(oss_session::SessionConfig::default(), 0, 1);
        s.net = Some(crate::game::online::Online::detached(session));
        let mut server = oss_net::Server::new(oss_net::Config::server());
        server.add_acceptor(Box::new(oss_net::VieAcceptor::default()));
        (s, server, dir)
    }

    /// Runs the session against `server` for a few simulated seconds and
    /// returns the banners it received (C2S `0x19`).
    fn banners_sent(s: &mut Sandbox, server: &mut oss_net::Server<u8>) -> Vec<[u8; 96]> {
        let session = &mut s.net.as_mut().unwrap().session;
        let mut got = Vec::new();
        for now in (10..3_000).step_by(10) {
            session.tick(now);
            session.flush(now);
            server.tick(now);
            while let Some(d) = session.poll_transmit() {
                server.handle_datagram(now, 0, &d);
            }
            while let Some((_, e)) = server.poll_event() {
                if let oss_net::Event::Packet(p) = e
                    && let Ok(oss_proto::C2SPacket::SetBanner(b)) = oss_proto::C2SPacket::decode(&p)
                {
                    got.push(b.banner.0);
                }
            }
            while let Some((_, d)) = server.poll_transmit() {
                session.handle_datagram(now, &d);
            }
        }
        got
    }

    /// Esc+B sends the file's pixels, matched to the palette, as C2S `0x19`.
    #[test]
    fn esc_b_sends_the_files_pixels() {
        let (mut s, mut server, dir) = with_session_and_banner();
        let mut input = InputState::default();
        s.menu = true;
        input.press(Stroke::press(KeyCode::KeyB).typing('b'));
        s.update(&mut input);
        assert!(
            shown(&s).iter().any(|l| l.contains("Banner sent")),
            "{:?}",
            shown(&s)
        );
        assert_eq!(banners_sent(&mut s, &mut server), vec![[5u8; 96]]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Entering an arena in a ship holds the banner back (a zone would
    /// refuse it), and the first switch to spectator sends it, once.
    #[test]
    fn the_banner_waits_for_spectator_mode() {
        let (mut s, mut server, dir) = with_session_and_banner();
        s.spectating = false;
        s.banner_due = true;
        s.send_banner_if_due();
        assert!(
            banners_sent(&mut s, &mut server).is_empty(),
            "not in a ship"
        );
        s.spectating = true;
        s.send_banner_if_due();
        s.send_banner_if_due();
        assert_eq!(banners_sent(&mut s, &mut server), vec![[5u8; 96]], "once");
        // Entering as a spectator sends it straight away.
        s.banner_due = true;
        s.send_banner_if_due();
        assert_eq!(banners_sent(&mut s, &mut server).len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A file over the cap is refused before it is decoded.
    #[test]
    fn a_huge_banner_file_is_refused() {
        let (mut s, _server, dir) = with_session_and_banner();
        let big = dir.join("big.bmp");
        std::fs::write(&big, vec![0u8; 70 * 1024]).unwrap();
        s.banner_file = Some(big);
        let e = s.send_banner().unwrap_err();
        assert!(e.contains("64 KiB"), "{e}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A 24-bit BMP of one colour.
    fn bmp24(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let row = (w * 3).div_ceil(4) * 4;
        let size = 54 + row * h;
        let mut v = b"BM".to_vec();
        for n in [size, 0, 54, 40, w, h] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&24u16.to_le_bytes());
        v.extend_from_slice(&[0; 24]);
        for _ in 0..h {
            for x in 0..row {
                v.push(if x < w * 3 {
                    rgb[2 - (x % 3) as usize]
                } else {
                    0
                });
            }
        }
        v
    }

    /// The log hides with Esc+F5 but the menu still shows it.
    #[test]
    fn hidden_messages_still_show_with_the_menu_up() {
        let mut s = Sandbox::for_test();
        assert!(s.log_shown());
        s.display.messages = false;
        assert!(!s.log_shown());
        s.menu = true;
        assert!(s.log_shown());
    }

    /// Radar off hides the small radar and gives packs no radar to click;
    /// Alt's whole-map radar still shows while held.
    #[test]
    fn radar_off_still_lets_alt_show_the_map() {
        let mut s = Sandbox::for_test();
        assert!(crate::game::hud::radar_shown(&s));
        s.display.radar = false;
        assert!(!crate::game::hud::radar_shown(&s));
        assert!(crate::game::hud::radar_area(&s, (8192.0, 8192.0), (640.0, 480.0)).is_none());
        s.big_radar = true;
        assert!(crate::game::hud::radar_shown(&s));
    }

    #[test]
    fn quitting_waits_for_half_your_energy() {
        // In a fight: half the ship's maximum, which is nullspace's test.
        assert!(!may_leave(true, 499, 1000));
        assert!(may_leave(true, 500, 1000));
        assert!(may_leave(true, 1000, 1000));
        // Spectating, dead or offline: nothing to dodge, so go at once.
        assert!(may_leave(false, 0, 1000));
        // A ship with no maximum at all must not trap the player in the game.
        assert!(may_leave(true, 0, 0));
    }

    /// The menu is the other bordered box on this screen, and its two columns
    /// are the kind of thing that fits until someone writes a longer ship name.
    #[test]
    fn the_menu_columns_hold_what_is_put_in_them() {
        // The box, and the column the ships start at, as `draw_menu` sets them.
        let w = 40.0 * 8.0;
        let half = 26.0 * 8.0;
        // Characters of the 8-pixel font that fit from `inset` to the border.
        let cols = |inset: f32| ((w - inset) / 8.0).floor() as usize;
        let ships = [
            "Ships",
            "1 = Warbird",
            "2 = Javelin",
            "3 = Spider",
            "4 = Leviathan",
            "5 = Terrier",
            "6 = Weasel",
            "7 = Lancaster",
            "8 = Shark",
            "S = Spectator",
        ];
        let room = cols(2.0 + half);
        for line in ships {
            assert!(
                line.chars().count() <= room,
                "{line:?} is {} characters in a column of {room}",
                line.chars().count()
            );
        }
        // And the widest lines of the left-hand column: the bottom line, which
        // runs the box's width, and the display switches, which stop short of
        // the ships at column 26.
        assert!("PgUp/PgDn = Adjust stat box".chars().count() <= cols(2.0));
        for on in [true, false] {
            let row = on_off("F8 = Engine sounds", on);
            assert!(row.chars().count() <= 25, "{row:?}");
        }
    }

    /// "There's no spectator mode anywhere in the game options menu." Offline,
    /// that was exactly true: the menu hid the row and the ship change refused
    /// spectator outright, so the sandbox -- where the lead was -- could not
    /// stop flying.
    #[test]
    fn the_menu_offers_spectator_with_or_without_a_zone() {
        // `false` here is "no news", which offline always is. S used to be
        // answered only when there was a zone, so this is the case that failed.
        assert_eq!(menu_choice('s', false, false), Some(MenuChoice::Spectate));
        assert_eq!(menu_choice('S', true, false), Some(MenuChoice::Spectate));
        // The news row is the one that genuinely varies, and still does.
        assert_eq!(menu_choice('n', false, false), None, "no news, no row");
        assert_eq!(menu_choice('n', true, false), Some(MenuChoice::News));
        // The rest of the menu, so that pulling this out changed nothing else.
        assert_eq!(menu_choice('q', false, false), Some(MenuChoice::Quit));
        assert_eq!(menu_choice('o', false, false), Some(MenuChoice::Options));
        assert_eq!(menu_choice('1', false, false), Some(MenuChoice::Ship(0)));
        assert_eq!(menu_choice('8', false, false), Some(MenuChoice::Ship(7)));
        assert_eq!(menu_choice('f', false, false), Some(MenuChoice::FrameRate));
        // The Packs menu is there offline too: `--pack` packs and the cache.
        assert_eq!(menu_choice('p', false, false), Some(MenuChoice::Packs));
        assert_eq!(
            menu_choice('i', false, false),
            Some(MenuChoice::IgnoreMacros)
        );
        assert_eq!(menu_choice('P', true, true), Some(MenuChoice::Packs));
        assert_eq!(menu_choice('b', false, true), Some(MenuChoice::Banner));
        assert_eq!(menu_choice('e', false, true), None, "E is free for packs");
        assert_eq!(
            menu_choice('9', false, false),
            None,
            "any other key resumes"
        );
        assert_eq!(menu_choice('x', true, false), None);
        // The arena list is the zone's, so the row is there only in a zone;
        // offline, A is any other key.
        assert_eq!(menu_choice('a', false, true), Some(MenuChoice::Arenas));
        assert_eq!(menu_choice('A', false, true), Some(MenuChoice::Arenas));
        assert_eq!(menu_choice('a', false, false), None);
    }
}
