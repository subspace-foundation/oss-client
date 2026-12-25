//! The stat box: the player list in the top-left corner, in Continuum's views.
//!
//! F2 cycles Names → Points → Point Sort → Team Sort → Full → Frequency → hidden;
//! Page Up/Down move the selection, a player at a time, or in the Frequency
//! view, which draws a row per team, a team at a time (to its first player). The selected player is the target for private
//! messages (`/text`), the one a spectator follows with Ctrl or Tab, and the one
//! F7 attaches to as a turret. Layout follows Continuum's: an 8×12 font, a
//! header line with the player count, then one 12-pixel row per player. This module
//! only lays the box out; drawing is in [`super::sandbox`].

use super::view::color;

/// Padding around the box.
const BORDER: f32 = 3.0;
const HEADER_HEIGHT: f32 = 14.0;
/// Room for the selection/spectator marker before each name.
const MARKER_WIDTH: f32 = 8.0;
const ROW: f32 = 12.0;
/// Rows shown at once unless the player sets another number (Esc+PgUp/PgDn).
pub const DEFAULT_ROWS: usize = 20;
/// The most rows a box may be set to, whatever the view.
pub const MAX_ROWS: usize = 100;
/// Where the log's bottom row sits above the view's bottom edge, and the gap
/// kept between the box and the log's top row.
const LOG_BOTTOM: f32 = 16.0;
const LOG_GAP: f32 = 4.0;
/// Names are cut to this many characters.
const NAME_CHARS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Names,
    Points,
    PointSort,
    TeamSort,
    Full,
    Frequency,
    Hidden,
}

impl View {
    fn next(self) -> View {
        match self {
            View::Names => View::Points,
            View::Points => View::PointSort,
            View::PointSort => View::TeamSort,
            View::TeamSort => View::Full,
            View::Full => View::Frequency,
            View::Frequency => View::Hidden,
            View::Hidden => View::Names,
        }
    }
}

/// One player as the stat box sees them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Entry {
    pub pid: i16,
    pub name: String,
    pub squad: String,
    pub spectator: bool,
    pub freq: i16,
    pub kill_points: i32,
    pub flag_points: i32,
    pub wins: i16,
    pub losses: i16,
    pub flags: i16,
    /// The zone's staff tag beside the name (`M`, `S` or `Z`), only as the
    /// zone sent it (`STAFF_LEVELS`) and while staff markers are on.
    pub staff: Option<char>,
}

impl Entry {
    pub fn points(&self) -> i64 {
        self.kill_points as i64 + self.flag_points as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub x: f32,
    pub y: f32,
    pub align: Align,
    pub color: u32,
    pub text: String,
}

/// The mark before a row: an 8×8 tile of `spectate.bm2`, as the original
/// draws it (a red arrow at the selected row, a green S for a spectator).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Selected,
    Spectator,
    SelectedSpectator,
}

/// The side of a `spectate.bm2` tile.
pub const MARKER_TILE: u32 = 8;

impl Marker {
    /// Its tile in `spectate.bm2`: the arrow, the S, and both together.
    pub fn tile(self) -> u32 {
        match self {
            Marker::Selected => 0,
            Marker::Spectator => 1,
            Marker::SelectedSpectator => 2,
        }
    }
}

/// A laid-out box in game pixels from the top-left of the screen.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    /// Background rectangle (x, y, w, h).
    pub rect: (f32, f32, f32, f32),
    /// The line under the header (y).
    pub separator: f32,
    pub texts: Vec<Text>,
    pub markers: Vec<(f32, f32, Marker)>,
    /// Where each listed player's banner goes, if they have one: (player,
    /// x, y) of its top-left corner. The original draws banners just after
    /// the name column in the Points, Point Sort, Team Sort and Full views,
    /// and not in Names or Frequency.
    pub banners: Vec<(i16, f32, f32)>,
}

/// Where a row's banner starts: one unit past the widest name.
const BANNER_X: f32 = BORDER + MARKER_WIDTH + 3.0 + NAME_CHARS as f32 * 8.0;

impl Layout {
    fn text(&mut self, x: f32, y: f32, align: Align, color: u32, text: impl Into<String>) {
        self.texts.push(Text {
            x,
            y,
            align,
            color,
            text: text.into(),
        });
    }

    /// The banner place for `e`'s row at `y`.
    fn banner(&mut self, e: &Entry, y: f32) {
        self.banners.push((e.pid, BANNER_X, y + 1.0));
    }

    /// The name column, with its marker.
    fn name(&mut self, e: &Entry, y: f32, selected: bool, same_freq: bool) {
        let marker = match (selected, e.spectator) {
            (true, false) => Some(Marker::Selected),
            (true, true) => Some(Marker::SelectedSpectator),
            (false, true) => Some(Marker::Spectator),
            (false, false) => None,
        };
        if let Some(m) = marker {
            self.markers.push((BORDER, y + 3.0, m));
        }
        // a staff tag takes the name column's last two places, a space and
        // the letter, so the column (and the banners after it) keep their place
        let room = if e.staff.is_some() {
            NAME_CHARS - 2
        } else {
            NAME_CHARS
        };
        let name: String = e.name.chars().take(room).collect();
        let x = BORDER + MARKER_WIDTH + 2.0;
        let after = (name.chars().count() + 1) as f32 * 8.0;
        self.text(x, y, Align::Left, row_color(same_freq), name);
        if let Some(tag) = e.staff {
            self.text(x + after, y, Align::Left, color::GREEN, tag.to_string());
        }
    }
}

fn row_color(same_freq: bool) -> u32 {
    if same_freq {
        color::YELLOW
    } else {
        color::WHITE
    }
}

fn digits(n: i64) -> f32 {
    n.to_string().len() as f32
}

#[derive(Debug, Clone)]
pub struct StatBox {
    pub view: View,
    /// Rows the player asked for (Esc+PgUp/PgDn), 1 to [`MAX_ROWS`].
    rows: usize,
    /// Rows a view the last drawn height fits, at least 1.
    fit: usize,
    /// Index into the sorted list, as of the last layout (or moved since).
    selected: usize,
    /// Whether PgUp/PgDn moved `selected` since the last layout.
    moved: bool,
    /// Teams PgUp/PgDn moved the selection by in the Frequency view since
    /// the last layout (down positive): that view draws one row per team,
    /// so a press moves a team, not a player.
    team_steps: isize,
    /// First row shown.
    top: usize,
    /// First team shown in the Frequency view, which draws a row per team
    /// and so scrolls by team.
    team_top: usize,
    /// Player at the selection, from the last layout. The next layout finds
    /// them again wherever the sort has put them, as the original does, so
    /// the selection follows the player and not the row; before anyone is
    /// selected it is you.
    selected_pid: Option<i16>,
    /// The player the player selected themselves (PgUp/PgDn and the Shift
    /// forms), by id and name, while the selection is still on them. It
    /// clears when they leave, when their id comes to name someone else, or
    /// when the selection moves off them.
    ticked: Option<(i16, String)>,
}

impl Default for StatBox {
    fn default() -> Self {
        Self {
            view: View::default(),
            rows: DEFAULT_ROWS,
            fit: MAX_ROWS,
            selected: 0,
            moved: false,
            team_steps: 0,
            top: 0,
            team_top: 0,
            selected_pid: None,
            ticked: None,
        }
    }
}

/// How many rows fit in a view `view_h` units high above a message log of
/// `log_rows` rows (the typing line included); at least one.
pub fn rows_fitting(view_h: f32, log_rows: usize) -> usize {
    let log = LOG_BOTTOM + log_rows as f32 * ROW + LOG_GAP;
    let room = view_h - log - HEADER_HEIGHT - 2.0 * BORDER;
    ((room / ROW).floor().max(1.0) as usize).min(MAX_ROWS)
}

impl StatBox {
    /// The rows shown now: the player's number, cut to what the view fits.
    pub fn shown_rows(&self) -> usize {
        self.rows.min(self.fit).max(1)
    }

    /// The rows the player asked for.
    pub fn asked_rows(&self) -> usize {
        self.rows
    }

    /// Sets the rows asked for, from the settings: 1 to [`MAX_ROWS`].
    pub fn set_rows(&mut self, rows: usize) {
        self.rows = rows.clamp(1, MAX_ROWS);
    }

    /// The view being drawn is `view_h` high, over a log of `log_rows` rows.
    pub fn fit_to(&mut self, view_h: f32, log_rows: usize) {
        self.fit = rows_fitting(view_h, log_rows);
    }

    /// Esc+PgUp (`grow` false) and Esc+PgDn (`grow` true): one row fewer or
    /// one more, from what is shown, never past what the view fits. Returns
    /// whether the number changed.
    pub fn resize(&mut self, grow: bool) -> bool {
        let shown = self.shown_rows();
        let wanted = if grow {
            (shown + 1).min(self.fit)
        } else {
            shown.saturating_sub(1).max(1)
        };
        let changed = wanted != self.rows;
        self.rows = wanted;
        changed
    }

    /// Shift+PgUp/PgDn: moves the selection a box's worth of rows; shows the
    /// box if hidden.
    pub fn page_selection(&mut self, down: bool) {
        if self.view == View::Hidden {
            self.view = View::Names;
            return;
        }
        let step = self.shown_rows();
        if self.view == View::Frequency {
            self.step_teams(if down {
                step as isize
            } else {
                -(step as isize)
            });
            return;
        }
        self.selected = if down {
            self.selected + step
        } else {
            self.selected.saturating_sub(step)
        };
        self.moved = true;
    }

    /// F2: next view.
    pub fn cycle(&mut self) {
        self.view = self.view.next();
    }

    /// Page Up/Down: moves the selection; shows the box if hidden.
    pub fn move_selection(&mut self, down: bool) {
        if self.view == View::Hidden {
            self.view = View::Names;
        } else if self.view == View::Frequency {
            self.step_teams(if down { 1 } else { -1 });
        } else if down {
            self.selected += 1;
            self.moved = true;
        } else {
            self.selected = self.selected.saturating_sub(1);
            self.moved = true;
        }
    }

    /// Frequency view: moves the selection `n` teams; the next layout puts
    /// it on that team's first player.
    fn step_teams(&mut self, n: isize) {
        self.team_steps += n;
        self.moved = true;
    }

    /// The selected player, as of the last layout.
    pub fn selected(&self) -> Option<i16> {
        self.selected_pid
    }

    /// The player the player selected on purpose, by id and the name they
    /// had then, if the last layout still had the selection on them: not you
    /// by default, and not whoever the selection passed to when they left.
    ///
    /// Only a layout checks this, and none runs while the box is hidden (or
    /// you are not listed), so a caller acting on the tick compares the name
    /// with who holds that id now.
    pub fn ticked(&self) -> Option<(i16, &str)> {
        self.ticked
            .as_ref()
            .map(|(pid, name)| (*pid, name.as_str()))
    }

    /// Sorts `players` for the current view and lays the box out. `me` is your
    /// player id. Returns `None` when hidden.
    pub fn layout(&mut self, me: i16, players: &[Entry]) -> Option<Layout> {
        let me_entry = players.iter().find(|p| p.pid == me)?;
        if self.view == View::Hidden {
            return None;
        }
        let my_freq = me_entry.freq;
        let order = sorted(self.view, me, my_freq, players);
        let moved = std::mem::take(&mut self.moved);
        let team_steps = std::mem::take(&mut self.team_steps);
        if moved && team_steps != 0 && self.view == View::Frequency {
            let teams = team_order(&order);
            let wanted = self.selected_pid.unwrap_or(me);
            let freq = order
                .iter()
                .find(|e| e.pid == wanted)
                .map_or(my_freq, |e| e.freq);
            let at = teams.iter().position(|&f| f == freq).unwrap_or(0) as isize;
            let to = (at + team_steps).clamp(0, teams.len().saturating_sub(1) as isize);
            if let Some(&f) = teams.get(to as usize) {
                self.selected = order.iter().position(|e| e.freq == f).unwrap_or(0);
            }
        } else if !moved {
            let wanted = self.selected_pid.unwrap_or(me);
            if let Some(i) = order.iter().position(|e| e.pid == wanted) {
                self.selected = i;
            }
        }
        self.selected = self.selected.min(order.len().saturating_sub(1));
        self.selected_pid = order.get(self.selected).map(|e| e.pid);
        if moved {
            self.ticked = order.get(self.selected).map(|e| (e.pid, e.name.clone()));
        } else if let Some((pid, name)) = &self.ticked {
            let same = self.selected_pid == Some(*pid)
                && order.iter().any(|e| e.pid == *pid && e.name == *name);
            if !same {
                self.ticked = None;
            }
        }
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + self.shown_rows() {
            self.top = self.selected + 1 - self.shown_rows();
        }
        self.top = self.top.min(order.len().saturating_sub(self.shown_rows()));
        if self.view == View::Frequency {
            // The same for the team rows: the selected player's team in view.
            let teams = team_order(&order);
            let rows = self.shown_rows();
            let freq = order.get(self.selected).map(|e| e.freq);
            let at = teams.iter().position(|&f| Some(f) == freq).unwrap_or(0);
            if at < self.team_top {
                self.team_top = at;
            } else if at >= self.team_top + rows {
                self.team_top = at + 1 - rows;
            }
            self.team_top = self.team_top.min(teams.len().saturating_sub(rows));
        }
        let mut l = Layout::default();
        let count = players.len().to_string();
        let width = match self.view {
            View::Names => {
                l.text(49.0, BORDER + 1.0, Align::Center, color::GREEN, count);
                self.rows(&mut l, &order, my_freq, |_, _, _| {});
                108.0
            }
            View::Points | View::PointSort => {
                let width = 124.0 + points_width(players);
                l.text(49.0, BORDER + 1.0, Align::Center, color::GREEN, count);
                let header = if self.view == View::PointSort {
                    "Point Sort"
                } else {
                    "Points"
                };
                l.text(width, BORDER + 1.0, Align::Right, color::GREEN, header);
                self.rows(&mut l, &order, my_freq, |l, e, y| {
                    l.banner(e, y);
                    let c = row_color(e.freq == my_freq);
                    l.text(width, y, Align::Right, c, e.points().to_string());
                });
                width
            }
            View::TeamSort => {
                let width = 124.0 + points_width(players);
                l.text(49.0, BORDER + 1.0, Align::Center, color::GREEN, count);
                l.text(width, BORDER + 1.0, Align::Right, color::GREEN, "Team Sort");
                self.team_rows(&mut l, &order, my_freq, width);
                width
            }
            View::Full => {
                self.full(&mut l, &order, my_freq, &count);
                452.0
            }
            View::Frequency => frequency(
                &mut l,
                &order,
                my_freq,
                self.selected_pid,
                self.team_top,
                self.shown_rows(),
            ),
            View::Hidden => unreachable!(),
        };
        let bottom = l
            .texts
            .iter()
            .map(|t| t.y + ROW)
            .fold(BORDER + HEADER_HEIGHT, f32::max);
        l.rect = (BORDER, BORDER, width, bottom - BORDER + 1.0);
        l.separator = BORDER + 13.0;
        Some(l)
    }

    /// One row per visible player: name, then `extra` columns.
    fn rows(
        &self,
        l: &mut Layout,
        order: &[&Entry],
        my_freq: i16,
        mut extra: impl FnMut(&mut Layout, &Entry, f32),
    ) {
        for (row, (i, e)) in order
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.shown_rows())
            .enumerate()
        {
            let y = BORDER + HEADER_HEIGHT + 1.0 + row as f32 * ROW;
            l.name(e, y, i == self.selected, e.freq == my_freq);
            extra(l, e, y);
        }
    }

    /// Team Sort: a "0001-------------  3" line before each team.
    fn team_rows(&self, l: &mut Layout, order: &[&Entry], my_freq: i16, width: f32) {
        let mut y = BORDER + HEADER_HEIGHT + 1.0;
        let mut lines = 0;
        let mut previous: Option<i16> = order.get(self.top.wrapping_sub(1)).map(|e| e.freq);
        for (i, e) in order.iter().enumerate().skip(self.top) {
            if lines >= self.shown_rows() {
                break;
            }
            if previous != Some(e.freq) {
                let members = order.iter().filter(|p| p.freq == e.freq).count();
                l.text(
                    BORDER + 1.0,
                    y,
                    Align::Left,
                    color::DARK_RED,
                    format!("{:04}-------------", e.freq),
                );
                l.text(
                    BORDER + 1.0 + 18.0 * 8.0,
                    y,
                    Align::Left,
                    color::DARK_RED,
                    members.to_string(),
                );
                previous = Some(e.freq);
                y += ROW;
                lines += 1;
                if lines >= self.shown_rows() {
                    break;
                }
            }
            l.name(e, y, i == self.selected, e.freq == my_freq);
            l.banner(e, y);
            let c = row_color(e.freq == my_freq);
            l.text(width, y, Align::Right, c, e.points().to_string());
            y += ROW;
            lines += 1;
        }
    }

    /// Full: squad, wins, losses, rating and average points per kill.
    fn full(&self, l: &mut Layout, order: &[&Entry], my_freq: i16, count: &str) {
        const SQUAD_X: f32 = 133.0;
        const W_X: f32 = SQUAD_X + 17.0 * 8.0;
        const L_X: f32 = W_X + 7.0 * 8.0;
        const R_X: f32 = L_X + 7.0 * 8.0;
        const WIDTH: f32 = 452.0;
        let y0 = BORDER + 1.0;
        l.text(49.0, y0, Align::Center, color::GREEN, count);
        l.text(SQUAD_X, y0, Align::Left, color::GREEN, "Squad");
        l.text(W_X, y0, Align::Left, color::GREEN, "W");
        l.text(L_X, y0, Align::Left, color::GREEN, "L");
        l.text(R_X, y0, Align::Left, color::GREEN, "R");
        l.text(WIDTH, y0, Align::Right, color::GREEN, "Ave");
        self.rows(l, order, my_freq, |l, e, y| {
            l.banner(e, y);
            let c = row_color(e.freq == my_freq);
            let squad: String = e.squad.chars().take(10).collect();
            l.text(SQUAD_X, y, Align::Left, c, squad);
            l.text(W_X + 8.0, y, Align::Right, c, e.wins.to_string());
            l.text(L_X + 8.0, y, Align::Right, c, e.losses.to_string());
            l.text(R_X + 8.0, y, Align::Right, c, rating(e).to_string());
            l.text(WIDTH, y, Align::Right, c, format!("{:.1}", average(e)));
        });
    }
}

/// Continuum's rating: kill points and net kills, damped for players with few wins.
pub fn rating(e: &Entry) -> i64 {
    let (w, lo) = (e.wins as i64, e.losses as i64);
    ((e.kill_points as i64 + (w - lo) * 10) * 10 / (w + 100).max(1)).max(0)
}

/// Kill points per win.
pub fn average(e: &Entry) -> f64 {
    if e.wins > 0 {
        e.kill_points as f64 / e.wins as f64
    } else {
        0.0
    }
}

fn points_width(players: &[Entry]) -> f32 {
    let max = players.iter().map(Entry::points).max().unwrap_or(0);
    // At least room for the "Point Sort" header beyond the names.
    (digits(max) * 8.0).max(8.0)
}

/// Frequency: one row per team with summed points, wins, losses and flags.
fn frequency(
    l: &mut Layout,
    order: &[&Entry],
    my_freq: i16,
    selected: Option<i16>,
    top: usize,
    rows: usize,
) -> f32 {
    let mut teams: Vec<(i16, i64, i64, i64, i64)> = Vec::new();
    for e in order {
        match teams.iter_mut().find(|t| t.0 == e.freq) {
            Some(t) => {
                t.1 += e.points();
                t.2 += e.wins as i64;
                t.3 += e.losses as i64;
                t.4 += e.flags as i64;
            }
            None => teams.push((
                e.freq,
                e.points(),
                e.wins as i64,
                e.losses as i64,
                e.flags as i64,
            )),
        }
    }
    let pw = teams.iter().map(|t| digits(t.1)).fold(1.0, f32::max) * 8.0;
    let width = 252.0 + pw;
    let freq_x = 41.0 + BORDER;
    let points_x = freq_x + pw + 33.0;
    let win_x = points_x + 64.0;
    let lose_x = win_x + 64.0;
    let y0 = BORDER + 1.0;
    l.text(freq_x, y0, Align::Right, color::GREEN, "Freq");
    l.text(points_x, y0, Align::Right, color::GREEN, "Points");
    l.text(win_x, y0, Align::Right, color::GREEN, "Win");
    l.text(lose_x, y0, Align::Right, color::GREEN, "Lose");
    l.text(width, y0, Align::Right, color::GREEN, "Flag");
    let selected_freq =
        selected.and_then(|pid| order.iter().find(|e| e.pid == pid).map(|e| e.freq));
    let shown = teams.iter().skip(top).take(rows);
    for (row, &(freq, points, wins, losses, flags)) in shown.enumerate() {
        let y = BORDER + HEADER_HEIGHT + 1.0 + row as f32 * ROW;
        let c = row_color(freq == my_freq);
        l.text(freq_x, y, Align::Right, c, format!("{freq:4}"));
        l.text(points_x, y, Align::Right, c, points.to_string());
        l.text(win_x, y, Align::Right, c, wins.to_string());
        l.text(lose_x, y, Align::Right, c, losses.to_string());
        l.text(width, y, Align::Right, c, flags.to_string());
        if selected_freq == Some(freq) {
            l.markers.push((BORDER, y + 3.0, Marker::Selected));
        }
    }
    width
}

/// The teams in `order`, the order the Frequency view draws them in: each
/// team's players are together in it.
fn team_order(order: &[&Entry]) -> Vec<i16> {
    let mut teams: Vec<i16> = Vec::new();
    for e in order {
        if teams.last() != Some(&e.freq) {
            teams.push(e.freq);
        }
    }
    teams
}

/// Which of a player's numbers a view draws: (kills, deaths, points). The
/// stat box's wins are kills and its losses deaths.
pub fn columns(view: View) -> (bool, bool, bool) {
    match view {
        View::Names | View::Hidden | View::Frequency => (false, false, false),
        View::Points | View::PointSort | View::TeamSort => (false, false, true),
        View::Full => (true, true, false),
    }
}

/// The players the stat box lists in `view`, in its order, as packs' API 2
/// `oss.players()` gives them: every player, spectators included, in the
/// order the box draws them; none while the box is hidden or in the
/// Frequency view, which draws team totals and no players.
pub fn listing(view: View, me: i16, players: &[Entry]) -> Vec<&Entry> {
    if matches!(view, View::Hidden | View::Frequency) {
        return Vec::new();
    }
    let my_freq = players.iter().find(|p| p.pid == me).map_or(0, |p| p.freq);
    sorted(view, me, my_freq, players)
}

/// Continuum's orders: you first, then your team by name, then everyone else by name
/// (Names, Points, Full) or by team then name (Team Sort, Frequency); Point Sort is by
/// points, highest first.
fn sorted(view: View, me: i16, my_freq: i16, players: &[Entry]) -> Vec<&Entry> {
    let by_name = |a: &&Entry, b: &&Entry| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    };
    if view == View::PointSort {
        let mut all: Vec<&Entry> = players.iter().collect();
        all.sort_by(|a, b| b.points().cmp(&a.points()).then_with(|| by_name(a, b)));
        return all;
    }
    let mut out: Vec<&Entry> = players.iter().filter(|p| p.pid == me).collect();
    let mut team: Vec<&Entry> = players
        .iter()
        .filter(|p| p.pid != me && p.freq == my_freq)
        .collect();
    team.sort_by(by_name);
    let mut others: Vec<&Entry> = players.iter().filter(|p| p.freq != my_freq).collect();
    if matches!(view, View::TeamSort | View::Frequency) {
        others.sort_by(|a, b| a.freq.cmp(&b.freq).then_with(|| by_name(a, b)));
    } else {
        others.sort_by(by_name);
    }
    out.extend(team);
    out.extend(others);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i16, name: &str, freq: i16, kill_points: i32, wins: i16, losses: i16) -> Entry {
        Entry {
            pid,
            name: name.into(),
            freq,
            kill_points,
            wins,
            losses,
            ..Default::default()
        }
    }

    fn players() -> Vec<Entry> {
        vec![
            p(1, "zed", 1, 50, 5, 1),
            p(2, "Me", 0, 10, 1, 2),
            p(3, "bob", 0, 300, 9, 0),
            p(4, "amy", 2, 0, 0, 0),
            p(5, "Cat", 1, 20, 2, 2),
        ]
    }

    fn names(l: &Layout) -> Vec<String> {
        l.texts
            .iter()
            .filter(|t| t.x == BORDER + MARKER_WIDTH + 2.0)
            .map(|t| t.text.clone())
            .collect()
    }

    #[test]
    fn views_sort_like_continuum() {
        let ps = players();
        let mut sb = StatBox::default();
        let l = sb.layout(2, &ps).unwrap();
        assert_eq!(names(&l), ["Me", "bob", "amy", "Cat", "zed"]);
        assert_eq!(l.texts[0].text, "5"); // player count
        sb.cycle();
        sb.cycle();
        assert_eq!(sb.view, View::PointSort);
        let l = sb.layout(2, &ps).unwrap();
        assert_eq!(names(&l), ["bob", "zed", "Cat", "Me", "amy"]);
        sb.cycle();
        let l = sb.layout(2, &ps).unwrap();
        assert_eq!(names(&l), ["Me", "bob", "Cat", "zed", "amy"]);
        let headers: Vec<_> = l
            .texts
            .iter()
            .filter(|t| t.color == color::DARK_RED && t.text.contains('-'))
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(
            headers,
            [
                "0000-------------",
                "0001-------------",
                "0002-------------"
            ]
        );
        // Your own team is yellow.
        let me = l.texts.iter().find(|t| t.text == "Me").unwrap();
        assert_eq!(me.color, color::YELLOW);
        for _ in 0..3 {
            sb.cycle();
        }
        assert_eq!(sb.view, View::Hidden);
        assert!(sb.layout(2, &ps).is_none());
    }

    /// Esc+PgUp/PgDn change the rows one at a time, between one and what the
    /// view fits; the box then shows that many.
    #[test]
    fn the_box_is_sized_within_the_view() {
        let ps: Vec<Entry> = (0..60)
            .map(|i| p(i, &format!("p{i:02}"), 0, 0, 0, 0))
            .collect();
        let mut sb = StatBox::default();
        assert_eq!(sb.shown_rows(), DEFAULT_ROWS);
        assert!(sb.resize(false));
        assert_eq!(names(&sb.layout(0, &ps).unwrap()).len(), DEFAULT_ROWS - 1);
        for _ in 0..200 {
            sb.resize(false);
        }
        assert_eq!(sb.asked_rows(), 1, "never fewer than one");
        assert!(!sb.resize(false));
        // A 640x480 view fits what is left above the log: five rows and the
        // typing line there.
        sb.fit_to(480.0, 6);
        let fit = rows_fitting(480.0, 6);
        assert!((DEFAULT_ROWS..40).contains(&fit), "{fit}");
        // The box at its largest ends above the log's top row, at any height.
        for h in [480.0f32, 768.0, 1080.0, 1440.0] {
            let log_rows = h as usize / 100 + 2;
            let n = rows_fitting(h, log_rows);
            let bottom = 2.0 * BORDER + HEADER_HEIGHT + n as f32 * ROW;
            let log_top = h - LOG_BOTTOM - log_rows as f32 * ROW;
            assert!(
                bottom <= log_top,
                "{h}: box ends at {bottom}, log starts at {log_top}"
            );
        }
        for _ in 0..200 {
            sb.resize(true);
        }
        assert_eq!(sb.asked_rows(), fit, "never more than the view fits");
        assert_eq!(names(&sb.layout(0, &ps).unwrap()).len(), fit);
        // A number saved on a taller screen is cut to a shorter one, not lost.
        sb.set_rows(80);
        assert_eq!(sb.asked_rows(), 80);
        assert_eq!(sb.shown_rows(), fit);
        sb.set_rows(0);
        assert_eq!(sb.asked_rows(), 1);
    }

    /// The Frequency view draws a row per team, so PgUp/PgDn move a team a
    /// press, the selection on that team's first player and the highlight
    /// on its row; past either end it stays. Other views step by player.
    #[test]
    fn the_frequency_view_steps_by_team() {
        // Teams of 3 (yours), 1 and 2.
        let ps = vec![
            p(1, "me", 0, 0, 0, 0),
            p(2, "ann", 0, 0, 0, 0),
            p(3, "bob", 0, 0, 0, 0),
            p(4, "cat", 1, 0, 0, 0),
            p(5, "dan", 2, 0, 0, 0),
            p(6, "eve", 2, 0, 0, 0),
        ];
        let mut sb = StatBox {
            view: View::Frequency,
            ..StatBox::default()
        };
        // The row the highlight is on.
        let row = |l: &Layout| -> Vec<usize> {
            l.markers
                .iter()
                .filter(|m| m.2 == Marker::Selected)
                .map(|m| ((m.1 - 3.0 - BORDER - HEADER_HEIGHT - 1.0) / ROW).round() as usize)
                .collect()
        };
        let l = sb.layout(1, &ps).unwrap();
        assert_eq!((sb.selected(), row(&l)), (Some(1), vec![0]), "your team");
        let down = |sb: &mut StatBox, d: bool| {
            sb.move_selection(d);
            let l = sb.layout(1, &ps).unwrap();
            (sb.selected(), row(&l))
        };
        assert_eq!(down(&mut sb, true), (Some(4), vec![1]), "team two: cat");
        assert_eq!(sb.ticked(), Some((4, "cat")));
        assert_eq!(
            down(&mut sb, true),
            (Some(5), vec![2]),
            "team three: dan first"
        );
        assert_eq!(
            down(&mut sb, true),
            (Some(5), vec![2]),
            "the last team stays"
        );
        assert_eq!(down(&mut sb, false), (Some(4), vec![1]));
        assert_eq!(
            down(&mut sb, false),
            (Some(1), vec![0]),
            "your team: you first"
        );
        assert_eq!(
            down(&mut sb, false),
            (Some(1), vec![0]),
            "the first team stays"
        );
        // Two presses before a layout move two teams.
        sb.move_selection(true);
        sb.move_selection(true);
        sb.layout(1, &ps);
        assert_eq!(sb.selected(), Some(5));
        // Shift+PgUp moves a box's worth of teams: back to the first.
        sb.page_selection(false);
        sb.layout(1, &ps);
        assert_eq!(sb.selected(), Some(1));
        // Team Sort, the same order with a row per player: one player a press.
        sb.view = View::TeamSort;
        sb.move_selection(true);
        sb.layout(1, &ps);
        assert_eq!(sb.selected(), Some(2), "ann, the next player");
        sb.move_selection(true);
        sb.layout(1, &ps);
        assert_eq!(sb.selected(), Some(3), "bob");
    }

    /// The Frequency view scrolls by team: the selected team's row stays in
    /// view, as the selected player's does in the other views.
    #[test]
    fn the_frequency_view_keeps_the_selected_team_in_view() {
        // Six teams: yours (0) and 1 to 5, a player each.
        let ps: Vec<Entry> = (0..6)
            .map(|i| p(i + 1, &format!("p{i}"), i, 0, 0, 0))
            .collect();
        let mut sb = StatBox {
            view: View::Frequency,
            ..StatBox::default()
        };
        sb.set_rows(3);
        // The teams drawn, top to bottom, and the highlighted row.
        let shown = |sb: &mut StatBox| -> (Vec<i16>, Vec<usize>) {
            let l = sb.layout(1, &ps).unwrap();
            let teams = l
                .texts
                .iter()
                .filter(|t| t.x == 41.0 + BORDER && t.y > BORDER + 1.0)
                .map(|t| t.text.trim().parse().unwrap())
                .collect();
            let rows = l
                .markers
                .iter()
                .filter(|m| m.2 == Marker::Selected)
                .map(|m| ((m.1 - 3.0 - BORDER - HEADER_HEIGHT - 1.0) / ROW).round() as usize)
                .collect();
            (teams, rows)
        };
        assert_eq!(shown(&mut sb), (vec![0, 1, 2], vec![0]));
        for _ in 0..3 {
            sb.move_selection(true);
            shown(&mut sb);
        }
        // The fourth team: teams 2 to 4 shown, the highlight on the bottom row.
        assert_eq!(sb.selected(), Some(4));
        assert_eq!(shown(&mut sb), (vec![1, 2, 3], vec![2]));
        sb.move_selection(true);
        assert_eq!(shown(&mut sb), (vec![2, 3, 4], vec![2]));
        // Back up: the top row follows only once the highlight reaches it.
        sb.move_selection(false);
        sb.move_selection(false);
        assert_eq!(shown(&mut sb), (vec![2, 3, 4], vec![0]));
        for _ in 0..3 {
            sb.move_selection(false);
            shown(&mut sb);
        }
        assert_eq!(
            shown(&mut sb),
            (vec![0, 1, 2], vec![0]),
            "teams 1 to 3 again"
        );
        // Fewer teams than rows: nothing scrolls.
        sb.set_rows(10);
        for _ in 0..8 {
            sb.move_selection(true);
            shown(&mut sb);
        }
        assert_eq!(shown(&mut sb), (vec![0, 1, 2, 3, 4, 5], vec![5]));
    }

    /// The selection stays on the player through a re-sort; when they leave
    /// it passes to whoever is next in their place but is no longer a tick;
    /// a fresh box selects you, which is no tick either.
    #[test]
    fn the_selection_follows_the_player_not_the_row() {
        let mut ps = vec![
            p(1, "me", 0, 0, 0, 0),
            p(2, "ann", 1, 30, 0, 0),
            p(3, "bob", 1, 20, 0, 0),
            p(4, "cat", 1, 10, 0, 0),
        ];
        let mut sb = StatBox {
            view: View::PointSort,
            ..StatBox::default()
        };
        sb.layout(1, &ps);
        assert_eq!(sb.selected(), Some(1), "a fresh box selects you");
        assert_eq!(sb.ticked(), None, "which is no tick");
        // Point Sort: ann, bob, cat, me. Two up from you is bob.
        sb.move_selection(false);
        sb.move_selection(false);
        sb.layout(1, &ps);
        let bob = Some((3, "bob"));
        assert_eq!((sb.selected(), sb.ticked()), (Some(3), bob), "bob");
        // Points move bob to the top: still bob.
        ps[2].kill_points = 50;
        sb.layout(1, &ps);
        assert_eq!((sb.selected(), sb.ticked()), (Some(3), bob));
        // A newcomer sorts in above him: still bob.
        ps.push(p(5, "dan", 1, 90, 0, 0));
        sb.layout(1, &ps);
        assert_eq!((sb.selected(), sb.ticked()), (Some(3), bob));
        // Bob leaves: the selection passes on, the tick does not.
        ps.retain(|e| e.pid != 3);
        sb.layout(1, &ps);
        assert!(sb.selected().is_some_and(|pid| pid != 3));
        assert_eq!(sb.ticked(), None);
        // Ticking again, then someone else taking that id: no tick.
        sb.move_selection(true);
        sb.layout(1, &ps);
        let (pid, _) = sb.ticked().expect("ticked");
        let e = ps.iter_mut().find(|e| e.pid == pid).unwrap();
        e.name = "eve".into();
        sb.layout(1, &ps);
        assert_eq!(sb.ticked(), None, "the id is someone else's now");
    }

    /// While the box is hidden no layout runs, so the tick keeps the name it
    /// was given with, for the caller to check against the id's holder.
    #[test]
    fn a_hidden_box_keeps_the_ticks_name() {
        let ps = vec![p(1, "me", 0, 0, 0, 0), p(4, "bob", 0, 0, 0, 0)];
        let mut sb = StatBox::default();
        sb.layout(1, &ps);
        sb.move_selection(true);
        sb.layout(1, &ps);
        assert_eq!(sb.ticked(), Some((4, "bob")));
        sb.view = View::Hidden;
        let ann = vec![p(1, "me", 0, 0, 0, 0), p(4, "ann", 0, 0, 0, 0)];
        assert!(sb.layout(1, &ann).is_none());
        assert_eq!(sb.ticked(), Some((4, "bob")), "still bob's name");
    }

    /// Banners go after the name column in Points, Point Sort, Team Sort
    /// and Full, one per listed row, and not in Names or Frequency.
    #[test]
    fn banners_have_a_place_in_four_views() {
        let ps = vec![p(1, "me", 0, 5, 0, 0), p(2, "ann", 1, 9, 0, 0)];
        for view in [View::Points, View::PointSort, View::TeamSort, View::Full] {
            let mut sb = StatBox {
                view,
                ..StatBox::default()
            };
            let l = sb.layout(1, &ps).unwrap();
            let mut pids: Vec<i16> = l.banners.iter().map(|b| b.0).collect();
            pids.sort();
            assert_eq!(pids, [1, 2], "{view:?}");
            let name_x = l.texts.iter().find(|t| t.text == "ann").unwrap().x;
            for &(_, x, _) in &l.banners {
                assert!(x >= name_x + NAME_CHARS as f32 * 8.0, "{view:?}: {x}");
            }
        }
        for view in [View::Names, View::Frequency] {
            let mut sb = StatBox {
                view,
                ..StatBox::default()
            };
            assert!(sb.layout(1, &ps).unwrap().banners.is_empty(), "{view:?}");
        }
    }

    /// A staff tag sits beside the name, in every view that lists names, and
    /// takes the column's last two places so a long name is cut for it and
    /// nothing after the column moves. A player with no tag is drawn as
    /// before, and a list with no staff has no tag at all.
    #[test]
    fn staff_tags_beside_names_in_every_view() {
        let staff = |mut e: Entry, t| {
            e.staff = Some(t);
            e
        };
        let ps = vec![
            staff(p(1, "me", 0, 5, 0, 0), 'Z'),
            p(2, "ann", 1, 9, 0, 0),
            staff(p(3, "averylongname", 1, 1, 0, 0), 'M'),
        ];
        let plain: Vec<Entry> = ps
            .iter()
            .cloned()
            .map(|e| Entry { staff: None, ..e })
            .collect();
        for view in [
            View::Names,
            View::Points,
            View::PointSort,
            View::TeamSort,
            View::Full,
        ] {
            let mut sb = StatBox {
                view,
                ..StatBox::default()
            };
            sb.set_rows(10);
            let l = sb.layout(1, &ps).unwrap();
            let at = |s: &str| {
                l.texts
                    .iter()
                    .find(|t| t.text == s)
                    .unwrap_or_else(|| panic!("{view:?}: no {s:?}"))
            };
            let me = at("me");
            let z = at("Z");
            assert_eq!(
                (z.y, z.x),
                (me.y, me.x + 3.0 * 8.0),
                "{view:?}: Z one space after \"me\""
            );
            assert_eq!(z.color, color::GREEN);
            let long = at("averylongn");
            assert_eq!(
                at("M").x,
                long.x + 11.0 * 8.0,
                "{view:?}: the cut name, a space, M"
            );
            assert!(
                at("M").x + 8.0 <= long.x + NAME_CHARS as f32 * 8.0,
                "{view:?}: within the column"
            );
            assert!(
                !l.texts.iter().any(|t| t.text == "S"),
                "{view:?}: ann has no tag"
            );
            let untagged = sb.layout(1, &plain).unwrap();
            assert!(
                untagged
                    .texts
                    .iter()
                    .all(|t| !["M", "Z"].contains(&t.text.as_str())),
                "{view:?}"
            );
            assert!(
                untagged.texts.iter().any(|t| t.text == "averylongnam"),
                "{view:?}: whole 12 without a tag"
            );
            assert_eq!(
                l.banners, untagged.banners,
                "{view:?}: banners keep their place"
            );
        }
    }

    /// Shift+PgUp/PgDn move the selection a box at a time.
    #[test]
    fn shift_paging_moves_a_box_at_a_time() {
        let ps: Vec<Entry> = (0..60)
            .map(|i| p(i, &format!("p{i:02}"), 0, 0, 0, 0))
            .collect();
        let mut sb = StatBox::default();
        sb.set_rows(10);
        sb.layout(0, &ps);
        sb.page_selection(true);
        sb.layout(0, &ps);
        assert_eq!(sb.selected(), Some(10));
        sb.page_selection(true);
        sb.page_selection(false);
        sb.layout(0, &ps);
        assert_eq!(sb.selected(), Some(10));
        sb.page_selection(false);
        sb.page_selection(false);
        sb.layout(0, &ps);
        assert_eq!(sb.selected(), Some(0), "stops at the top");
        sb.view = View::Hidden;
        sb.page_selection(true);
        assert_eq!(sb.view, View::Names, "a hidden box shows first");
    }

    #[test]
    fn selection_scrolls_and_reports_the_player() {
        let ps: Vec<Entry> = (0..30)
            .map(|i| p(i, &format!("p{i:02}"), 0, 0, 0, 0))
            .collect();
        let mut sb = StatBox::default();
        for _ in 0..25 {
            sb.move_selection(true);
        }
        let l = sb.layout(0, &ps).unwrap();
        assert_eq!(sb.selected(), Some(25));
        let shown = names(&l);
        assert_eq!(shown.len(), DEFAULT_ROWS);
        assert_eq!(shown.last().map(String::as_str), Some("p25"));
        assert_eq!(l.markers.len(), 1);
        for _ in 0..100 {
            sb.move_selection(true);
        }
        sb.layout(0, &ps);
        assert_eq!(sb.selected(), Some(29));
    }

    #[test]
    fn full_and_frequency_numbers() {
        let e = p(1, "x", 0, 300, 9, 0);
        assert_eq!(rating(&e), (300 + 90) * 10 / 109);
        assert!((average(&e) - 33.3).abs() < 0.05);
        assert_eq!(rating(&p(1, "y", 0, 0, 0, 50)), 0);

        let mut sb = StatBox {
            view: View::Frequency,
            ..Default::default()
        };
        let l = sb.layout(2, &players()).unwrap();
        let row = |freq: &str| -> Vec<String> {
            let y = l.texts.iter().find(|t| t.text == freq).unwrap().y;
            l.texts
                .iter()
                .filter(|t| t.y == y)
                .map(|t| t.text.clone())
                .collect()
        };
        // Team 0: Me + bob. Team 1: zed + Cat.
        assert_eq!(row("   0"), ["   0", "310", "10", "2", "0"]);
        assert_eq!(row("   1"), ["   1", "70", "7", "3", "0"]);
    }
}
