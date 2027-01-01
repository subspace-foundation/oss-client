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
        if self.banner_editor.is_some() {
            self.banner_editor_click(x, y);
            return None;
        }
        if self.hud_edit_click(x, y) {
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
        let spot = self
            .menu_spots
            .iter()
            .find(|(rect, _)| rect.holds(x, y))
            .map(|(_, spot)| spot.clone())?;
        match spot {
            Spot::Key(stroke) => Some(stroke),
            // A pack's row opens that pack, letter or none (#407), and puts
            // the menu away as its letter would.
            Spot::Pack(id) => {
                self.menu = false;
                self.open_pack_menu(&id);
                None
            }
        }
    }

    /// One of the menu's own keys, or `false` for "any other key".
    fn menu_key(&mut self, ch: char) -> bool {
        if ch.to_ascii_lowercase() == HUD_LETTER
            && let Some(row) = self
                .pack_rows()
                .into_iter()
                .find(|r| r.letter == Some(HUD_LETTER))
        {
            self.open_pack_menu(&row.id);
            return true;
        }
        let Some(choice) = menu_choice(ch, !self.news.is_empty(), self.online()) else {
            // A pack's row (#407): its menu key, as if pressed in flight.
            let ch = ch.to_ascii_lowercase();
            let Some(row) = self.pack_rows().into_iter().find(|r| r.letter == Some(ch)) else {
                return false;
            };
            self.open_pack_menu(&row.id);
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
            MenuChoice::Banner => self.open_banner_editor(),
            MenuChoice::Hud => self.open_hud_menu(),
        }
        true
    }

    /// The menu's rows for running packs with a menu key ([`pack_rows`]).
    fn pack_rows(&self) -> Vec<PackRow> {
        pack_rows(&self.pack_host.menu_entries())
    }

    /// A pack's Esc menu row, by letter or click: the pack gets its own menu
    /// key (#407).
    fn open_pack_menu(&mut self, pack_id: &str) {
        let out = self.pack_host.open_menu(pack_id);
        self.pack_requests(out);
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
        let m = self.lay_out_menu(c.view_w, c.view_h);
        let (x, y, w) = (m.x, m.y, m.w);
        c.panel(r, x, y, w, m.h);
        c.text_center(r, x + w / 2.0, y + 1.0, color::GREEN, "-= Menu =-");
        c.separator(r, x, y + 13.0, w);
        let row_y = |i: usize| menu_row_y(y, i);
        for (i, line) in m.keys.iter().enumerate() {
            c.text(r, x + 2.0, row_y(i), color::WHITE, line);
        }
        // The ships sit at column 26 of the box, where the original puts them, with
        // their heading in dark red and spectator under the eighth.
        // A view too short for the whole ship column shows its first rows
        // (the keys still work).
        let ship_x = x + 2.0 + MENU_HALF;
        for (i, line) in ships.iter().enumerate().take(m.ships) {
            let colour = if i == 0 {
                color::DARK_RED
            } else {
                color::WHITE
            };
            c.text(r, ship_x, row_y(i), colour, line);
        }
        if m.ships == SHIP_ROWS {
            c.text(r, ship_x, row_y(ships.len()), color::WHITE, "S = Spectator");
        }
        // Rows the key column has no room for, under Spectator (#428).
        for (i, line) in m.more.iter().enumerate() {
            c.text(r, ship_x, row_y(m.ships + i), color::WHITE, line);
        }
        c.text(
            r,
            x + 2.0,
            row_y(m.rows),
            color::WHITE,
            "PgUp/PgDn = Adjust stat box",
        );
        c.text_center(
            r,
            x + w / 2.0,
            row_y(m.rows + 1),
            color::YELLOW,
            "Any other key to resume game",
        );
    }

    /// Where the menu goes in a view this wide, its key column, and where
    /// each row answers a click: fills `menu_spots`, so a row can never be
    /// somewhere other than where it is drawn.
    fn lay_out_menu(&mut self, view_w: f32, view_h: f32) -> MenuBox {
        let packs = self.pack_rows();
        let keys = menu_keys(&self.display, self.online(), !self.news.is_empty(), &packs);
        let y = 4.0;
        let fit = menu_rows_fit(view_h - y);
        let (keys, more) = menu_columns(keys, fit);
        // Spectator is a row under the eight ships, and it is there whether or
        // not there is a zone: "there's no spectator mode anywhere in the game
        // options menu" was the row being hidden offline, which is where the
        // lead was. Only a view too short for the ship column cuts it.
        let ships = SHIP_ROWS.min(fit);
        let rows = keys.len().max(ships + more.len());
        // 40 characters across, as the original's longest line is, and up at the
        // top of the screen: the menu puts the whole message log on screen beneath
        // it, which is the point of it being out of the way (nullspace keeps the
        // same `(centred, y = 3)`).
        let w = 40.0 * 8.0;
        let x = ((view_w - w) / 2.0).floor();
        let row_y = |i: usize| menu_row_y(y, i);
        self.menu_spots.clear();
        for (i, (_, spot)) in keys.iter().enumerate() {
            self.menu_spots
                .push((Rect::new(x, row_y(i) - 1.0, MENU_HALF, 12.0), spot.clone()));
        }
        // The eight ships, by the digit the menu already answers to, and
        // spectator under them.
        let ship_x = x + 2.0 + MENU_HALF;
        for (i, key) in Self::SHIP_DIGITS
            .iter()
            .enumerate()
            .take(ships.saturating_sub(1))
        {
            let digit = char::from_digit(i as u32 + 1, 10).unwrap_or('1');
            self.menu_spots.push((
                Rect::new(ship_x - 2.0, row_y(i + 1) - 1.0, w - MENU_HALF, 12.0),
                Spot::Key(Stroke::press(*key).typing(digit)),
            ));
        }
        if ships == SHIP_ROWS {
            self.menu_spots.push((
                Rect::new(ship_x - 2.0, row_y(9) - 1.0, w - MENU_HALF, 12.0),
                Spot::Key(Stroke::press(KeyCode::KeyS).typing('s')),
            ));
        }
        for (i, (_, spot)) in more.iter().enumerate() {
            self.menu_spots.push((
                Rect::new(ship_x - 2.0, row_y(ships + i) - 1.0, w - MENU_HALF, 12.0),
                spot.clone(),
            ));
        }
        MenuBox {
            keys: keys.into_iter().map(|(t, _)| t).collect(),
            more: more.into_iter().map(|(t, _)| t).collect(),
            ships,
            rows,
            x,
            y,
            w,
            h: menu_height(rows),
        }
    }
}

/// The menu's key column: each row's text and the keystroke a click on it
/// is. The arena list is there in a zone, the news row when there is news.
fn menu_keys(
    display: &crate::config::Display,
    online: bool,
    has_news: bool,
    packs: &[PackRow],
) -> Vec<(String, Spot)> {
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
    // H is the HUD menu's unless a pack names it as its own key: then the
    // pack keeps it, and the HUD menu is `?hud`.
    if !packs.iter().any(|p| p.letter == Some(HUD_LETTER)) {
        keys.push((" H = HUD".into(), Stroke::press(KeyCode::KeyH).typing('h')));
    }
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
    let mut rows: Vec<(String, Spot)> = keys.into_iter().map(|(t, k)| (t, Spot::Key(k))).collect();
    // The packs' own menus (#407), under the client's rows. A click opens the
    // pack, with or without a letter.
    for p in packs {
        let name: String = p.name.chars().take(20).collect();
        let letter = p.letter.map_or(' ', |c| c.to_ascii_uppercase());
        rows.push((format!(" {letter} = {name}"), Spot::Pack(p.id.clone())));
    }
    rows
}

/// What a click on an Esc menu row does: a keystroke, or open a pack's menu
/// (#407; a pack row without a letter has no keystroke to be).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Spot {
    Key(Stroke),
    Pack(String),
}

/// The rows the ship column uses: its heading, the eight ships and
/// Spectator.
const SHIP_ROWS: usize = 10;

/// How many characters a row under Spectator has: the ship column's width.
const SHIP_COLUMN: usize = 14;

/// How many rows of keys a menu box this high has room for, with its title,
/// its two lines at the foot and the bottom edge; at least one. (The client
/// sets no smallest view: at scale 8 a 1080-pixel screen is a 135-pixel view.)
fn menu_rows_fit(height: f32) -> usize {
    let mut rows = 1;
    while menu_height(rows + 1) <= height {
        rows += 1;
    }
    rows
}

/// A menu row: its text and what a click on it does.
pub(super) type MenuRow = (String, Spot);

/// The key column and the rows under Spectator (#428), for a box with room
/// for `fit` rows. The key column keeps the client's own rows, then packs,
/// down to the box's foot; what is past them goes under the ship column (as
/// much of it as `fit` leaves), its text cut to that column. When even that
/// runs out, the last row says how many more there are: P opens the packs
/// menu, where every pack is, and F1 the help, where every key is, when a
/// row of the client's own is hidden too. That row is under Spectator, or the
/// key column's last when nothing fits there, so the box never runs past
/// `fit` rows and a hidden row is never hidden silently.
fn menu_columns(keys: Vec<MenuRow>, fit: usize) -> (Vec<MenuRow>, Vec<MenuRow>) {
    let fit = fit.max(1);
    let mut left = keys;
    if left.len() <= fit {
        return (left, Vec::new());
    }
    let mut over = left.split_off(fit);
    let room = fit - SHIP_ROWS.min(fit);
    let cut = |t: &str| t.chars().take(SHIP_COLUMN).collect::<String>();
    if over.len() <= room {
        return (left, over.into_iter().map(|(t, s)| (cut(&t), s)).collect());
    }
    let mut right: Vec<MenuRow> = Vec::new();
    if room > 0 {
        let rest = over.split_off(room - 1);
        right = over.into_iter().map(|(t, s)| (cut(&t), s)).collect();
        over = rest;
    } else if let Some(last) = left.pop() {
        over.insert(0, last);
    }
    let packs_only = over.iter().all(|(_, s)| matches!(s, Spot::Pack(_)));
    let (label, stroke) = if packs_only {
        ("P", Stroke::press(KeyCode::KeyP).typing('p'))
    } else {
        ("F1", Stroke::press(KeyCode::F1))
    };
    let more = (
        cut(&format!("+{} more ({label})", over.len())),
        Spot::Key(stroke),
    );
    if room > 0 {
        right.push(more);
    } else {
        left.push(more);
    }
    (left, right)
}

/// The menu as [`Sandbox::lay_out_menu`] placed it.
struct MenuBox {
    keys: Vec<String>,
    /// Rows under Spectator, when the key column is full.
    more: Vec<String>,
    /// How many of the ship column's rows (heading, eight ships, Spectator)
    /// the view has room for.
    ships: usize,
    rows: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Where the ships start across the menu: column 26, as the original's.
const MENU_HALF: f32 = 26.0 * 8.0;

/// The top of the menu's row `i`, for a menu at `y`.
fn menu_row_y(y: f32, i: usize) -> f32 {
    y + 18.0 + i as f32 * 12.0
}

/// A running pack's row in the Esc menu (#407).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PackRow {
    /// Its letter in the menu; `None` once every free letter is taken, when
    /// the row is there to click.
    letter: Option<char>,
    id: String,
    name: String,
}

/// The Esc menu's pack rows (#407), from each running pack's `(pack id,
/// name, key)` ([`crate::game::packs::Packs::menu_entries`]), in pack id
/// order. A pack's letter is its own key when that is a letter the menu
/// never uses and no pack before it took; otherwise (and for a key that
/// isn't a letter, F7 say) the first of [`FREE_LETTERS`] not taken. So the
/// Bots pack, whose B is the menu's banner, is Esc then E.
///
/// The letters stay put: they don't depend on the order packs started in,
/// nor on the menu's own state (A, the arena list, and N, the news, count
/// as taken offline and without news too). When the letters run out a pack
/// still gets its row, without one, to click.
fn pack_rows(entries: &[(String, String, String)]) -> Vec<PackRow> {
    // The menu's letters are kept from packs, but for H: a pack that names
    // it keeps it, over the HUD menu.
    let menus = |c: char| c != HUD_LETTER && menu_choice(c, true, true).is_some();
    let own = |key: &str| -> Option<char> {
        let mut chars = key.chars();
        let c = chars.next()?.to_ascii_lowercase();
        (chars.next().is_none() && c.is_ascii_lowercase()).then_some(c)
    };
    let mut sorted: Vec<&(String, String, String)> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut letters: Vec<Option<char>> = vec![None; sorted.len()];
    let mut taken: Vec<char> = Vec::new();
    for (i, (_, _, key)) in sorted.iter().enumerate() {
        if let Some(c) = own(key).filter(|c| !menus(*c) && !taken.contains(c)) {
            letters[i] = Some(c);
            taken.push(c);
        }
    }
    for slot in letters.iter_mut().filter(|l| l.is_none()) {
        *slot = FREE_LETTERS.chars().find(|c| !taken.contains(c));
        taken.extend(*slot);
    }
    sorted
        .into_iter()
        .zip(letters)
        .map(|((id, name, _), letter)| PackRow {
            letter,
            id: id.clone(),
            name: name.clone(),
        })
        .collect()
}

/// The letters [`pack_rows`] hands out when a pack can't have its own: from
/// E, so the Bots pack (B, the banner) lands on E, the maintainer's choice;
/// C and D last. None of them is ever the menu's (it has Q, O, S, N, F, A,
/// P, I, B and H).
const FREE_LETTERS: &str = "egjklmrtuvwxyzcd";

/// The HUD menu's letter, which gives way to a pack that names it.
const HUD_LETTER: char = 'h';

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
    /// Esc then B: the banner editor, which can also send your banner
    /// again from its file (L).
    Banner,
    /// Esc then H: the HUD menu, with the layout editor.
    Hud,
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
        'h' => Some(MenuChoice::Hud),
        d @ '1'..='8' => Some(MenuChoice::Ship(d as u8 - b'1')),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FREE_LETTERS, MenuChoice, MenuRow, PackRow, SHIP_COLUMN, SHIP_ROWS, Spot, flip_display,
        may_leave, menu_choice, menu_columns, menu_height, menu_keys, menu_rows_fit, on_off,
        pack_rows,
    };
    #[cfg(feature = "scripts")]
    use super::{MENU_HALF, menu_row_y};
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

    /// `n` pack rows, as [`menu_keys`] makes them.
    fn many_packs(n: usize) -> Vec<PackRow> {
        let entries: Vec<_> = (0..n)
            .map(|i| {
                entry(
                    &format!("example.p{i:02}"),
                    &format!("Pack number {i:02}"),
                    "F7",
                )
            })
            .collect();
        pack_rows(&entries)
    }

    /// #428: with a few packs nothing moves: they stay in the key column.
    #[test]
    fn a_few_packs_stay_in_the_key_column() {
        let keys = menu_keys(&Display::default(), true, true, &many_packs(3));
        let n = keys.len();
        let (left, more) = fits(keys, 480.0);
        assert_eq!((left.len(), more.len()), (n, 0));
    }

    /// Checks one layout of `keys` in a view `h` high: the box fits, rows
    /// under Spectator fit their column, and every row is drawn or counted
    /// by a last "+N more" row, which names P when only packs are hidden.
    fn fits(keys: Vec<MenuRow>, h: f32) -> (Vec<MenuRow>, Vec<MenuRow>) {
        let all = keys.clone();
        let fit = menu_rows_fit(h - 4.0);
        let (left, more) = menu_columns(keys, fit);
        let rows = left.len().max(SHIP_ROWS.min(fit) + more.len());
        assert!(rows <= fit, "{h}: {rows} rows, room for {fit}");
        assert!(4.0 + menu_height(rows) <= h, "{h}: {rows} rows");
        assert!(more.iter().all(|(t, _)| t.chars().count() <= SHIP_COLUMN));
        let rest: Vec<_> = left
            .iter()
            .chain(&more)
            .filter(|(t, _)| t.starts_with('+'))
            .collect();
        let shown: Vec<&Spot> = left
            .iter()
            .chain(&more)
            .filter(|(t, _)| !t.starts_with('+'))
            .map(|(_, spot)| spot)
            .collect();
        let hidden: Vec<&(String, Spot)> = all
            .iter()
            .filter(|(_, spot)| !shown.contains(&spot))
            .collect();
        match rest.as_slice() {
            [] => assert!(hidden.is_empty(), "{h}: {hidden:?} hidden silently"),
            [(t, spot)] => {
                let packs = hidden.iter().all(|(_, spot)| matches!(spot, Spot::Pack(_)));
                let (key, stroke) = if packs {
                    ("P", Stroke::press(KeyCode::KeyP).typing('p'))
                } else {
                    ("F1", Stroke::press(KeyCode::F1))
                };
                let want: String = format!("+{} more ({key})", hidden.len())
                    .chars()
                    .take(SHIP_COLUMN)
                    .collect();
                assert_eq!(*t, want, "{h}");
                assert_eq!(*spot, Spot::Key(stroke));
            }
            more => panic!("{h}: {more:?}"),
        }
        (left, more)
    }

    /// #428: however many packs there are, the menu fits the view, down to
    /// one row high (the client sets no smallest view; 135 is a 1080-pixel
    /// screen at scale 8): the key column stops at the box's foot, the rest
    /// go under Spectator, and a hidden row is always counted by a last
    /// "+N more" row, never dropped.
    #[test]
    fn the_menu_fits_any_view_with_many_packs() {
        for h in [480.0, 400.0, 240.0, 170.0, 168.0, 135.0, 100.0, 60.0] {
            for n in [0, 8, 21, 22, 40, 60] {
                for (online, news) in [(true, true), (false, false)] {
                    let keys = menu_keys(&Display::default(), online, news, &many_packs(n));
                    fits(keys, h);
                }
            }
        }
    }

    /// #428: at 640x480 only packs go past the key column, and "+N more"
    /// opens the packs menu.
    #[test]
    fn the_menu_fits_a_640_by_480_view_with_many_packs() {
        let keys = menu_keys(&Display::default(), true, true, &many_packs(60));
        let (left, more) = fits(keys, 480.0);
        assert!(left.iter().all(|(t, _)| !t.starts_with('+')));
        assert!(
            more.last().is_some_and(|(t, _)| t.ends_with("more (P)")),
            "{more:?}"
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

    /// [`tap`] for a key that types `c`.
    fn tap_char(s: &mut Sandbox, input: &mut InputState, key: KeyCode, c: char) {
        input.press(Stroke::press(key).typing(c));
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

    /// `(pack id, name, key)`, as [`crate::game::packs::Packs::menu_entries`] gives them.
    fn entry(id: &str, name: &str, key: &str) -> (String, String, String) {
        (id.to_string(), name.to_string(), key.to_string())
    }

    /// The `(letter, name)` of each pack row.
    fn letters(rows: &[PackRow]) -> Vec<(Option<char>, &str)> {
        rows.iter().map(|r| (r.letter, r.name.as_str())).collect()
    }

    /// #407: a pack keeps its own letter in the Esc menu when the menu
    /// doesn't use it; otherwise, or for a key that isn't a letter, it gets
    /// the first free letter from E on. Rows come in pack id order.
    #[test]
    fn packs_get_their_own_letter_or_the_first_free_one() {
        let rows = pack_rows(&[
            entry("foundation.bots", "Bots", "B"),
            entry("foundation.voice-menu", "Voice Menu", "V"),
            entry("example.quiz", "Quiz", "Q"),
            entry("example.clock", "Clock", "F7"),
            entry("example.other-bots", "Other bots", "B"),
        ]);
        // B is the banner and Q is Quit: those packs, and the one whose key
        // isn't a letter, get free letters from E on (F is the frame rate,
        // H the HUD, I the macros), in pack id order.
        assert_eq!(
            letters(&rows),
            vec![
                (Some('e'), "Clock"),
                (Some('g'), "Other bots"),
                (Some('j'), "Quiz"),
                (Some('k'), "Bots"),
                (Some('v'), "Voice Menu"),
            ]
        );
        assert_eq!(rows[3].id, "foundation.bots");
    }

    /// #407 review: the same packs get the same letters whatever order they
    /// started in, so a player's E stays E.
    #[test]
    fn pack_letters_do_not_depend_on_start_order() {
        let mut entries = vec![
            entry("foundation.bots", "Bots", "B"),
            entry("foundation.voice-menu", "Voice Menu", "V"),
            entry("example.quiz", "Quiz", "Q"),
            entry("example.clock", "Clock", "F7"),
            entry("example.vote", "Vote", "V"),
            entry("example.other-bots", "Other bots", "B"),
        ];
        let first = pack_rows(&entries);
        // Every rotation and its reverse: each pack first and last once.
        for n in 0..entries.len() {
            entries.rotate_left(1);
            assert_eq!(pack_rows(&entries), first, "rotated {n}");
            let mut back = entries.clone();
            back.reverse();
            assert_eq!(pack_rows(&back), first, "reversed {n}");
        }
        // The Bots pack alone, or with the Voice Menu, is E.
        let bots = entry("foundation.bots", "Bots", "B");
        let voice = entry("foundation.voice-menu", "Voice Menu", "V");
        for set in [
            vec![bots.clone()],
            vec![voice.clone(), bots.clone()],
            vec![bots, voice],
        ] {
            let rows = pack_rows(&set);
            let b = rows.iter().find(|r| r.name == "Bots").unwrap();
            assert_eq!(b.letter, Some('e'), "{set:?}");
        }
    }

    /// #407 review: A (the arena list) and N (the news) count as taken
    /// whether or not they are on the menu, so a pack's letter doesn't
    /// change on going online or when news comes in.
    #[test]
    fn pack_letters_do_not_change_with_news_or_going_online() {
        let rows = pack_rows(&[
            entry("example.arenas", "Arena picker", "A"),
            entry("example.news", "Newsreader", "N"),
            entry("foundation.bots", "Bots", "B"),
        ]);
        assert_eq!(
            letters(&rows),
            vec![
                (Some('e'), "Arena picker"),
                (Some('g'), "Newsreader"),
                (Some('j'), "Bots"),
            ]
        );
        let pack_lines = |online: bool, news: bool| -> Vec<String> {
            menu_keys(&Display::default(), online, news, &rows)
                .into_iter()
                .filter(|(_, spot)| matches!(spot, Spot::Pack(_)))
                .map(|(t, _)| t)
                .collect()
        };
        let offline = pack_lines(false, false);
        assert_eq!(
            offline,
            vec![" E = Arena picker", " G = Newsreader", " J = Bots"]
        );
        for (online, news) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                pack_lines(online, news),
                offline,
                "online {online}, news {news}"
            );
        }
    }

    /// #407 review: once the free letters run out, a pack still has its
    /// row, without a letter, and a click on it opens that pack.
    #[test]
    fn packs_past_the_last_letter_keep_a_row_to_click() {
        let entries: Vec<_> = (0..20)
            .map(|i| entry(&format!("example.p{i:02}"), &format!("Pack {i:02}"), "F7"))
            .collect();
        let rows = pack_rows(&entries);
        assert_eq!(rows.len(), 20, "every pack has a row");
        let lettered: String = rows.iter().filter_map(|r| r.letter).collect();
        assert_eq!(lettered, FREE_LETTERS, "each free letter once, in order");
        assert!(
            rows[FREE_LETTERS.len()..]
                .iter()
                .all(|r| r.letter.is_none())
        );
        assert_eq!(rows[19].id, "example.p19");
        let keys = menu_keys(&Display::default(), true, true, &rows);
        let last = keys.last().unwrap();
        assert_eq!(last.0, "   = Pack 19");
        assert_eq!(last.1, Spot::Pack("example.p19".into()));
    }

    /// A pack that names H as its own key keeps it: the HUD row gives way
    /// (the HUD menu is still `?hud`), and no other pack's letter moves.
    #[test]
    fn a_pack_naming_h_keeps_it() {
        let rows = pack_rows(&[
            entry("example.a", "Bots", "B"),
            entry("example.h", "Helper", "H"),
        ]);
        assert_eq!(
            letters(&rows),
            vec![(Some('e'), "Bots"), (Some('h'), "Helper")]
        );
        let keys = menu_keys(&Display::default(), true, true, &rows);
        assert!(!keys.iter().any(|(t, _)| t == " H = HUD"), "{keys:?}");
        assert!(keys.iter().any(|(t, _)| t == " H = Helper"), "{keys:?}");
        // Without it, H is the HUD's and no pack is handed it.
        let rows = pack_rows(&[entry("example.a", "Bots", "B")]);
        let keys = menu_keys(&Display::default(), true, true, &rows);
        assert!(keys.iter().any(|(t, _)| t == " H = HUD"));
    }

    /// Esc then up a sandbox with the Bots pack running.
    #[cfg(feature = "scripts")]
    fn bots_menu_up() -> (Sandbox, InputState) {
        let bots = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/bots");
        let mut s = Sandbox::for_test();
        s.load_local_pack(&bots);
        let mut input = InputState::default();
        s.update(&mut input);
        assert!(s.pack_host.is_running("foundation.bots"));
        input.press(Stroke::press(KeyCode::Escape));
        s.update(&mut input);
        input.release(KeyCode::Escape);
        assert!(s.menu);
        (s, input)
    }

    /// #407: with the Bots pack running, the Esc menu lists "E = Bots" (B
    /// stays the banner), and Esc then E opens its window: the pack takes the
    /// key capture, and nothing is typed or sent.
    #[cfg(feature = "scripts")]
    #[test]
    fn esc_then_e_opens_the_bots_pack() {
        let (mut s, mut input) = bots_menu_up();
        let packs = s.pack_rows();
        assert_eq!(letters(&packs), vec![(Some('e'), "Bots")]);
        let rows = menu_keys(&s.display, false, false, &packs);
        assert!(rows.iter().any(|(t, _)| t == " E = Bots"), "{rows:?}");
        assert!(rows.iter().any(|(t, _)| t == " B = Set banner"));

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

    /// #416: the Bots window holds an editing capture, so the arrows, Enter
    /// and Delete are its: they neither fly the ship nor open the chat line,
    /// and the capture lasts. Once Esc ends it, the arrows steer again.
    #[cfg(feature = "scripts")]
    #[test]
    fn the_bots_window_takes_the_arrows_enter_and_delete() {
        let (mut s, mut input) = bots_menu_up();
        input.press(Stroke::press(KeyCode::KeyE).typing('e'));
        s.update(&mut input);
        input.release(KeyCode::KeyE);
        s.update(&mut input);
        assert!(s.pack_host.edit_capture_held(), "an editing capture");
        for key in [
            KeyCode::ArrowLeft,
            KeyCode::ArrowDown,
            KeyCode::Enter,
            KeyCode::NumpadEnter,
            KeyCode::Delete,
        ] {
            input.press(Stroke::press(key));
            s.update(&mut input);
            assert!(!input.action_held(Action::Left), "{key:?} steers nothing");
            assert!(!input.action_held(Action::Backward), "{key:?}");
            assert!(!input.take_edges().contains(&Action::Multifire), "{key:?}");
            input.release(key);
            s.update(&mut input);
            assert!(!s.typing(), "{key:?} opened no chat line");
            assert!(s.pack_host.edit_capture_held(), "{key:?} kept the capture");
        }
        input.press(Stroke::press(KeyCode::Escape));
        s.update(&mut input);
        input.release(KeyCode::Escape);
        s.update(&mut input);
        assert!(!s.pack_host.capture_held(), "Esc ends it");
        input.press(Stroke::press(KeyCode::ArrowLeft));
        s.update(&mut input);
        assert!(input.action_held(Action::Left), "the arrows steer again");
    }

    /// #407: a click on the Bots row does what Esc then E does.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_click_on_a_pack_row_opens_that_pack() {
        let (mut s, _input) = bots_menu_up();
        s.lay_out_menu(640.0, 480.0);
        let rect = s
            .menu_spots
            .iter()
            .find(|(_, spot)| *spot == Spot::Pack("foundation.bots".into()))
            .map(|(rect, _)| *rect)
            .expect("the Bots row is clickable");
        assert_eq!(s.click(rect.x + 4.0, rect.y + rect.h / 2.0), None);
        assert!(!s.menu, "the menu is put away");
        assert!(s.pack_host.capture_held(), "the Bots window has the keys");
    }

    /// `n` running packs, `example.p00` up, each printing which it is when
    /// its menu key reaches it, and the Esc menu up.
    #[cfg(feature = "scripts")]
    fn crowded_menu_up(n: usize) -> (Sandbox, InputState) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/bots");
        let base = oss_session::pack::load_local(&dir).expect("a pack to start from");
        let mut s = Sandbox::for_test();
        for i in 0..n {
            let id = format!("example.p{i:02}");
            let source = format!(
                "function on_load() oss.bind_menu_key('F7') end\n\
                 function on_ui_event(ev)\n\
                   if ev.kind == 'key' and ev.down then print('opened {id}') end\n\
                 end"
            );
            let mut pack = base.clone();
            pack.manifest.pack_id = id;
            pack.manifest.name = format!("Pack number {i:02}");
            pack.files = std::collections::BTreeMap::from([(
                "scripts/main.lua".to_string(),
                source.into_bytes(),
            )]);
            pack.entry = Some("scripts/main.lua".into());
            s.pack_host.start(&pack, 10 + i as u16, Default::default());
        }
        let mut input = InputState::default();
        s.update(&mut input);
        assert_eq!(s.pack_rows().len(), n, "every pack has a menu");
        input.press(Stroke::press(KeyCode::Escape));
        s.update(&mut input);
        input.release(KeyCode::Escape);
        assert!(s.menu);
        (s, input)
    }

    #[cfg(feature = "scripts")]
    fn opened(s: &Sandbox) -> Vec<String> {
        s.pack_host
            .console_text()
            .into_iter()
            .filter(|l| l.contains("opened"))
            .collect()
    }

    /// The middle of the row drawn under Spectator whose text starts with
    /// `text`, in a 640x240 view: 14 rows of the client's own, two packs in
    /// the key column, five under Spectator and "+5 more (P)". Found from
    /// where [`Sandbox::draw_menu`] draws it, so a click there tests that the
    /// clickable rows match the drawn ones.
    #[cfg(feature = "scripts")]
    fn drawn_at(s: &mut Sandbox, text: &str) -> (f32, f32) {
        let m = s.lay_out_menu(640.0, 240.0);
        let i = m
            .more
            .iter()
            .position(|t| t.starts_with(text))
            .unwrap_or_else(|| panic!("no row {text:?} under Spectator: {:?}", m.more));
        let x = m.x + 2.0 + MENU_HALF + 4.0;
        (x, menu_row_y(m.y, m.ships + i) + 6.0)
    }

    /// #428: a pack moved under Spectator still opens by a click on its row
    /// and by its letter.
    #[cfg(feature = "scripts")]
    #[test]
    fn a_pack_under_spectator_opens_by_click_and_by_key() {
        let (mut s, mut input) = crowded_menu_up(12);
        let (x, y) = drawn_at(&mut s, " L = Pack");
        assert_eq!(s.click(x, y), None);
        assert!(!s.menu, "the menu is put away");
        s.update(&mut input);
        assert!(
            opened(&s).iter().any(|l| l.ends_with("opened example.p04")),
            "{:?}",
            opened(&s)
        );

        // By its letter: the fifth free one, l.
        let (mut s, mut input) = crowded_menu_up(12);
        let rows = s.pack_rows();
        let letter = rows
            .iter()
            .find(|p| p.id == "example.p04")
            .and_then(|p| p.letter);
        assert_eq!(letter, Some('l'));
        input.press(Stroke::press(KeyCode::KeyL).typing('l'));
        s.update(&mut input);
        input.release(KeyCode::KeyL);
        s.update(&mut input);
        assert!(!s.menu);
        assert!(
            opened(&s).iter().any(|l| l.ends_with("opened example.p04")),
            "{:?}",
            opened(&s)
        );
    }

    /// #428: "+N more (P)" opens the packs menu, by a click and by P, and
    /// no pack hears it.
    #[cfg(feature = "scripts")]
    #[test]
    fn plus_more_opens_the_packs_menu_by_click_and_by_key() {
        let p = Spot::Key(Stroke::press(KeyCode::KeyP).typing('p'));
        let (mut s, mut input) = crowded_menu_up(12);
        let m = s.lay_out_menu(640.0, 240.0);
        assert_eq!(
            m.more.last().map(String::as_str),
            Some("+5 more (P)"),
            "{:?}",
            m.more
        );
        let (x, y) = drawn_at(&mut s, "+5 more");
        // A click on a key row is that keystroke, for the input queue.
        let stroke = s.click(x, y).expect("the row is a keystroke");
        assert_eq!(Spot::Key(stroke), p);
        input.press(stroke);
        s.update(&mut input);
        assert!(s.pack_list.open, "the packs menu is up");
        assert!(opened(&s).is_empty(), "{:?}", opened(&s));

        let (mut s, mut input) = crowded_menu_up(12);
        input.press(Stroke::press(KeyCode::KeyP).typing('p'));
        s.update(&mut input);
        assert!(s.pack_list.open, "the packs menu is up");
        assert!(opened(&s).is_empty(), "{:?}", opened(&s));
    }

    /// Esc+B puts the menu away like the other letter rows and opens the
    /// banner editor; its L, with no banner file set, says where to set one.
    /// Without the game's colours there is no editor, and it says why.
    #[test]
    fn esc_b_opens_the_banner_editor() {
        let (mut s, mut input) = menu_up();
        s.art.banner_palette = Some(Box::new([[0u8; 3]; 256]));
        input.press(Stroke::press(KeyCode::KeyB).typing('b'));
        s.update(&mut input);
        input.release(KeyCode::KeyB);
        assert!(!s.menu);
        assert!(s.banner_editor.is_some(), "the editor is up");
        tap_char(&mut s, &mut input, KeyCode::KeyL, 'l');
        assert!(
            shown(&s).iter().any(|l| l.contains("[profile] banner")),
            "{:?}",
            shown(&s)
        );
        assert!(s.banner_editor.is_some(), "still up");
        tap(&mut s, &mut input, KeyCode::Escape);
        assert!(s.banner_editor.is_none(), "Esc closes it");
        assert!(!s.menu, "and doesn't open the menu");

        // The pointer, as the app hands it over each frame: a left press
        // and drag paints a stroke until let go, the right button erases.
        let (mut s, mut input) = menu_up();
        s.art.banner_palette = Some(Box::new([[0u8; 3]; 256]));
        tap_char(&mut s, &mut input, KeyCode::KeyB, 'b');
        let grid = s.banner_editor.as_ref().unwrap().layout().grid;
        let cell = |col: f32| (grid.x + col * 16.0 + 8.0, grid.y + 8.0);
        let row =
            |s: &Sandbox| s.banner_editor.as_ref().unwrap().sequence().frames[0][..6].to_vec();
        let (x, y) = cell(0.0);
        assert_eq!(s.click(x, y), None);
        s.pointer(Some(cell(4.0)), false);
        s.pointer(Some(cell(4.0)), true);
        s.pointer(Some(cell(5.0)), false);
        assert_eq!(
            row(&s),
            [1, 1, 1, 1, 1, 0],
            "painted to where it was let go"
        );
        s.right_button(Some(cell(1.0)), true, false);
        s.pointer(Some(cell(2.0)), false);
        s.right_button(Some(cell(2.0)), false, true);
        s.pointer(Some(cell(3.0)), false);
        assert_eq!(row(&s), [1, 0, 0, 1, 1, 0], "erased while held");

        let (mut s, mut input) = menu_up();
        s.art.banner_palette = None;
        input.press(Stroke::press(KeyCode::KeyB).typing('b'));
        s.update(&mut input);
        assert!(s.banner_editor.is_none());
        assert!(
            shown(&s).iter().any(|l| l.contains("tiles.bm2")),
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

    /// Esc+B, then L in the editor, sends the file's pixels, matched to the
    /// palette, as C2S `0x19`, and the editor shows them.
    #[test]
    fn esc_b_then_l_sends_the_files_pixels() {
        let (mut s, mut server, dir) = with_session_and_banner();
        let mut input = InputState::default();
        s.menu = true;
        s.spectating = true;
        input.press(Stroke::press(KeyCode::KeyB).typing('b'));
        s.update(&mut input);
        input.release(KeyCode::KeyB);
        tap_char(&mut s, &mut input, KeyCode::KeyL, 'l');
        assert!(
            shown(&s).iter().any(|l| l.contains("Banner sent")),
            "{:?}",
            shown(&s)
        );
        assert_eq!(banners_sent(&mut s, &mut server), vec![[5u8; 96]]);
        let editor = s.banner_editor.as_ref().expect("still up");
        assert_eq!(editor.sequence().frames, vec![[5u8; 96]]);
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
