//! A pack's Look page in the Packs menu: the settings of its look a player
//! may change for themself, for readability (`player = true`: colours, on
//! and off switches, sizes and volume), and a way back to the zone's look.
//! The maintainer's decision: player overrides are readability-only, so the
//! page offers nothing else.
//!
//! What it changes are the player's overrides, kept on their machine and
//! never sent (lua-client-api "Look"). The page works out each change; the
//! Packs menu carries it out ([`Edit`]) and the pack is told (`on_look`).
//! Nothing here draws but [`draw`], so the rules are tested without a window.

use oss_session::look::{self, Kind, Setting, Toml, Value};

use super::pack_list::{MARKER_GAP, first_shown, marker_x};
use super::view::{Canvas, color};
use crate::gfx::Renderer;

/// The colour-blind palettes a per-team colour setting takes in one key,
/// each eight colours, team 0 first, readable on the game's dark screen.
pub const PRESETS: [(&str, [&str; 8]); 4] = [
    // Okabe and Ito's colours, ordered for red-green (deuteranopia).
    (
        "Deuteranopia",
        [
            "#E69F00", "#56B4E9", "#F0E442", "#0072B2", "#D55E00", "#CC79A7", "#009E73", "#FFFFFF",
        ],
    ),
    // The same, led by blue and yellow (protanopia: reds look dark).
    (
        "Protanopia",
        [
            "#0072B2", "#F0E442", "#56B4E9", "#E69F00", "#FFFFFF", "#CC79A7", "#009E73", "#D55E00",
        ],
    ),
    // Reds against cyans (tritanopia: blue and yellow look alike).
    (
        "Tritanopia",
        [
            "#E03C31", "#00B3B3", "#F5F5F5", "#FF7FBF", "#8C1C13", "#4AD9D9", "#B0B0B0", "#7F0050",
        ],
    ),
    (
        "High contrast",
        [
            "#FFFF00", "#00FFFF", "#FF00FF", "#FFFFFF", "#00FF00", "#FF8000", "#8080FF", "#FF4040",
        ],
    ),
];

/// The colours Left and Right step through for a single colour setting
/// without a palette of its own: the high-contrast preset's.
const STEPS: [&str; 8] = PRESETS[3].1;

/// How far Left and Right move a size, and a volume.
const SCALE_STEP: f64 = 0.05;
const VOLUME_STEP: i64 = 10;

/// One setting on the page: what it is, its value in effect, and whether
/// that value is the player's own override.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub setting: Setting,
    pub value: Value,
    pub mine: bool,
}

/// A key the page answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    /// 1 to 4: a colour-blind preset ([`PRESETS`]).
    Preset(usize),
    /// Backspace or Delete: this setting back to the zone's.
    Clear,
    /// R, twice: every setting back to the zone's.
    Reset,
    /// Esc: back to the list.
    Back,
}

/// What a key asks the Packs menu to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Set the player's override of `key`, in `load_look`'s form.
    Set(String, Toml),
    /// Clear the override of `key`.
    Clear(String),
    /// Clear every override of the pack ("Reset to the zone's look").
    ResetAll,
    /// Leave the page.
    Back,
}

/// The page, open on one pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookPage {
    pub pack_id: String,
    pub pack_name: String,
    /// The picked setting, an index into the items.
    pub selected: usize,
    /// R was pressed once: the foot asks for a second press.
    pub reset_armed: bool,
}

/// The settings of a look that a player may change: those with `player =
/// true` (only colours, switches, sizes and volumes may have it).
pub fn player_settings(look: &look::Look) -> Vec<&Setting> {
    look.settings.iter().filter(|s| s.player).collect()
}

impl LookPage {
    pub fn new(pack_id: &str, pack_name: &str) -> Self {
        Self {
            pack_id: pack_id.to_string(),
            pack_name: pack_name.to_string(),
            selected: 0,
            reset_armed: false,
        }
    }

    /// Answers a key with what to change, if anything.
    pub fn input(&mut self, key: Key, items: &[Item]) -> Option<Edit> {
        let armed = std::mem::take(&mut self.reset_armed);
        let n = items.len();
        self.selected = self.selected.min(n.saturating_sub(1));
        let item = items.get(self.selected);
        match key {
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                None
            }
            Key::Down => {
                self.selected = (self.selected + 1).min(n.saturating_sub(1));
                None
            }
            Key::Back => Some(Edit::Back),
            Key::Reset if armed => Some(Edit::ResetAll),
            Key::Reset => {
                self.reset_armed = items.iter().any(|i| i.mine);
                None
            }
            Key::Clear => item
                .filter(|i| i.mine)
                .map(|i| Edit::Clear(i.setting.key.clone())),
            Key::Left | Key::Right => {
                let item = item?;
                let dir = if key == Key::Right { 1 } else { -1 };
                let next = step(&item.setting, &item.value, dir)?;
                Some(Edit::Set(item.setting.key.clone(), next))
            }
            Key::Preset(p) => {
                let item = item?;
                let n = item.setting.per_team?;
                let (_, colours) = PRESETS.get(p)?;
                let value = Toml::List(
                    colours
                        .iter()
                        .take(n)
                        .map(|c| Toml::Str((*c).to_string()))
                        .collect(),
                );
                // A pack that limits its colours to a palette may refuse
                // a preset; it is then not offered.
                look::check_value(&item.setting, &[], &value)?;
                Some(Edit::Set(item.setting.key.clone(), value))
            }
        }
    }

    /// The page's lines, cut to `width` columns: a line for each setting (its
    /// name and its value, with `*` for the player's own), each with its
    /// colour and the swatches drawn after it, which take room too.
    pub fn lines(&self, items: &[Item], width: usize) -> Vec<Line> {
        items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let picked = i == self.selected;
                let mark = if picked { ">" } else { " " };
                let own = if item.mine { "*" } else { " " };
                let name = &item.setting.name;
                let swatches = swatches(&item.value);
                let room = width.saturating_sub(swatch_columns(swatches.len()));
                let text = format!("{mark}{own}{name:<24} {}", shown(&item.value));
                Line {
                    colour: if picked { color::YELLOW } else { color::WHITE },
                    text: text.chars().take(room).collect(),
                    swatches,
                }
            })
            .collect()
    }

    /// The foot, each line with its colour and at most `width` columns:
    /// the picked setting's help, or a pending reset's question (each
    /// wrapped to two lines at most); the presets, on team colours; then
    /// the keys.
    pub fn foot(&self, items: &[Item], width: usize) -> Vec<(u32, String)> {
        let item = items.get(self.selected);
        let mut out = Vec::new();
        if self.reset_armed {
            let ask = format!(
                "Press R again to put every setting of {} back to the zone's look.",
                self.pack_name
            );
            out.extend(wrap(&ask, width, 2).into_iter().map(|l| (color::YELLOW, l)));
        } else if let Some(help) = item.and_then(|i| i.setting.help.as_deref()) {
            out.extend(wrap(help, width, 2).into_iter().map(|l| (color::WHITE, l)));
        }
        let teams = item.is_some_and(|i| {
            matches!(i.setting.kind, Kind::Color { .. }) && i.setting.per_team.is_some()
        });
        let keys = if teams {
            out.push((color::WHITE, cut(PRESET_KEYS, width)));
            "Up/Down pick  1-4 preset  Del zone's  R reset all  Esc back"
        } else {
            "Up/Down pick  Left/Right change  Del zone's  R reset all  Esc back"
        };
        out.push((color::WHITE, cut(keys, width)));
        out
    }

    /// Which of `n` settings show in a view this big, as the Packs list
    /// scrolls: the room runs from [`TOP`] to above the tallest foot
    /// ([`FOOT_LINES`]), so it stays put as the pick's help changes. A list
    /// longer than the room scrolls with the pick, and its lines then end
    /// [`MARKER_GAP`] columns before the ^ and v markers.
    pub fn window(&self, n: usize, view_w: f32, view_h: f32) -> Window {
        let bottom = view_h - 16.0 - FOOT_LINES as f32 * 12.0 - 4.0;
        let room = (((bottom - TOP) / LINE_H).max(1.0)) as usize;
        let shown = n.min(room);
        let picked = self.selected.min(n.saturating_sub(1));
        let first = first_shown(picked, room, n);
        let scrolls = n > room;
        let width = if scrolls {
            let to_marker = ((marker_x(view_w) - 16.0) / 8.0).max(0.0) as usize;
            to_marker.saturating_sub(MARKER_GAP).max(1)
        } else {
            columns(view_w)
        };
        Window {
            first,
            shown,
            width,
            up: first > 0,
            down: first + shown < n,
        }
    }
}

/// The settings a Look page shows, from [`LookPage::window`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// The first setting shown.
    pub first: usize,
    /// How many are shown from it.
    pub shown: usize,
    /// The columns each line may take.
    pub width: usize,
    /// There are settings above (^) or below (v) the ones shown.
    pub up: bool,
    pub down: bool,
}

/// Where the first setting's line is drawn, and each line's height.
const TOP: f32 = 36.0;
const LINE_H: f32 = 14.0;

/// The most lines the foot takes: the help or the reset question (two at
/// most), the presets and the keys.
const FOOT_LINES: usize = 4;

/// The presets' keys, on a setting of team colours.
const PRESET_KEYS: &str = "1 Deuteranopia  2 Protanopia  3 Tritanopia  4 High contrast";

/// Columns of text across the page at `view_w` pixels, as the Packs list
/// has them.
pub fn columns(view_w: f32) -> usize {
    ((view_w - 32.0) / 8.0).max(16.0) as usize
}

/// The columns `n` swatches take after a line: a space, then 14 pixels each.
fn swatch_columns(n: usize) -> usize {
    if n == 0 { 0 } else { 1 + (n * 14).div_ceil(8) }
}

fn cut(s: &str, width: usize) -> String {
    s.chars().take(width).collect()
}

/// `text` in lines of at most `width` columns, broken at spaces, at most
/// `max` of them; the last is cut if there is more.
fn wrap(text: &str, width: usize, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let len = line.chars().count();
        if len > 0 && len + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > max {
        let rest = lines.split_off(max - 1).join(" ");
        lines.push(rest);
    }
    lines.into_iter().map(|l| cut(&l, width)).collect()
}

/// One line of the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub colour: u32,
    pub text: String,
    /// Colours drawn as small squares after the text.
    pub swatches: Vec<[f32; 4]>,
}

/// A value as the page shows it.
fn shown(v: &Value) -> String {
    match v {
        Value::Bool(b) => if *b { "on" } else { "off" }.to_string(),
        Value::Scale(x) => format!("{:.0}%", x * 100.0),
        Value::Volume(n) => format!("{n}%"),
        // Colours show as swatches, with the text form beside them.
        Value::Color(c) => c.clone(),
        Value::Teams(v) => {
            if v.iter().all(|x| matches!(x, Value::Color(_))) {
                String::new()
            } else {
                v.iter().map(shown).collect::<Vec<_>>().join(" ")
            }
        }
        other => look::text_form(other),
    }
}

/// `#RRGGBB` or `#RRGGBBAA` as RGBA.
fn rgba(c: &str) -> Option<[f32; 4]> {
    let hex = c.strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    let a = if hex.len() == 8 { byte(6)? } else { 255 };
    Some([byte(0)?, byte(2)?, byte(4)?, a].map(|b| f32::from(b) / 255.0))
}

fn swatches(v: &Value) -> Vec<[f32; 4]> {
    match v {
        Value::Color(c) => rgba(c).into_iter().collect(),
        Value::Teams(t) => t
            .iter()
            .filter_map(|x| match x {
                Value::Color(c) => rgba(c),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The value Left (`dir` -1) or Right (+1) gives, as an override; `None`
/// when it would not change (an end of the range, or a per-team colour,
/// which takes the presets).
fn step(s: &Setting, v: &Value, dir: i64) -> Option<Toml> {
    let next = match (&s.kind, v) {
        (Kind::Bool, Value::Bool(b)) => Value::Bool(!b),
        (Kind::Scale { min, max }, Value::Scale(x)) => {
            // On the 0.05 grid, kept to two places so it stays a valid scale.
            let to = ((x / SCALE_STEP).round() + dir as f64) * SCALE_STEP;
            Value::Scale((to.clamp(*min, *max) * 100.0).round() / 100.0)
        }
        (Kind::Volume, Value::Volume(n)) => Value::Volume((n + dir * VOLUME_STEP).clamp(0, 100)),
        (Kind::Color { palette }, Value::Color(c)) if s.per_team.is_none() => {
            let list: Vec<String> = match palette {
                Some(p) => p.clone(),
                None => STEPS.iter().map(|c| c.to_string()).collect(),
            };
            let at = list.iter().position(|x| x == c);
            let n = list.len() as i64;
            let i = match at {
                Some(i) => (i as i64 + dir).rem_euclid(n),
                None if dir > 0 => 0,
                None => n - 1,
            };
            Value::Color(list[i as usize].clone())
        }
        _ => return None,
    };
    (next != *v).then(|| next.to_toml())
}

/// Draws the page over the game, as the Packs list is.
pub fn draw(c: &Canvas, r: &mut Renderer, page: &LookPage, items: &[Item]) {
    let width = columns(c.view_w);
    c.rect(
        r,
        8.0,
        8.0,
        c.view_w - 16.0,
        c.view_h - 16.0,
        [0.0, 0.0, 0.0, 0.9],
    );
    let title = format!("Look: {} (* is yours; Esc back)", page.pack_name);
    c.text(r, 16.0, 16.0, color::YELLOW, &cut(&title, width));
    let mut y = TOP;
    if items.is_empty() {
        c.text(
            r,
            16.0,
            y,
            color::WHITE,
            &cut("This pack has nothing you can change.", width),
        );
    }
    let win = page.window(items.len(), c.view_w, c.view_h);
    let lines = page.lines(items, win.width);
    for line in lines.iter().skip(win.first).take(win.shown) {
        c.text(r, 16.0, y, line.colour, &line.text);
        let mut x = 16.0 + (line.text.chars().count() as f32 + 1.0) * 8.0;
        for s in &line.swatches {
            c.rect(r, x, y, 10.0, 10.0, [1.0, 1.0, 1.0, 0.6]);
            c.rect(r, x + 1.0, y + 1.0, 8.0, 8.0, *s);
            x += 14.0;
        }
        y += LINE_H;
    }
    if win.up {
        c.text(r, marker_x(c.view_w), TOP, color::WHITE, "^");
    }
    if win.down {
        let last = TOP + (win.shown - 1) as f32 * LINE_H;
        c.text(r, marker_x(c.view_w), last, color::WHITE, "v");
    }
    // The foot, on an opaque strip to the window's edges, so the chat under
    // it does not show.
    let foot = page.foot(items, width);
    let top = c.view_h - 16.0 - foot.len() as f32 * 12.0;
    c.rect(
        r,
        0.0,
        top - 4.0,
        c.view_w,
        c.view_h - top + 4.0,
        [0.0, 0.0, 0.0, 1.0],
    );
    for (i, (colour, text)) in foot.iter().enumerate() {
        c.text(r, 16.0, top + i as f32 * 12.0, *colour, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A look with one player setting of each type a player may change,
    /// and one the zone's alone.
    fn items() -> Vec<Item> {
        let decl = look::LookDecl::parse(
            "[[setting]]\nkey = \"team_colors\"\nname = \"Team colours\"\ntype = \"color\"\n\
             player = true\nper_team = 2\ndefault = [\"#F5D04A\", \"#4AA8F5\"]\n\
             [[setting]]\nkey = \"marker\"\nname = \"Marker\"\ntype = \"color\"\nplayer = true\n\
             default = \"#FFFFFF\"\n\
             [[setting]]\nkey = \"arrows\"\nname = \"Edge arrows\"\ntype = \"bool\"\nplayer = true\n\
             default = true\nhelp = \"Arrows at the screen's edge.\"\n\
             [[setting]]\nkey = \"size\"\nname = \"Panel size\"\ntype = \"scale\"\nplayer = true\n\
             [[setting]]\nkey = \"volume\"\nname = \"Sounds\"\ntype = \"volume\"\nplayer = true\n\
             [[setting]]\nkey = \"banner\"\nname = \"Banner text\"\ntype = \"text\"\ndefault = \"\"\n",
        )
        .unwrap();
        let loaded = decl.load(std::iter::empty());
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        player_settings(&loaded)
            .into_iter()
            .map(|s| Item {
                setting: s.clone(),
                value: s.default.clone(),
                mine: false,
            })
            .collect()
    }

    fn set(key: &str, v: Toml) -> Option<Edit> {
        Some(Edit::Set(key.into(), v))
    }

    #[test]
    fn the_page_offers_exactly_the_player_settings() {
        let keys: Vec<String> = items().into_iter().map(|i| i.setting.key).collect();
        assert_eq!(keys, ["team_colors", "marker", "arrows", "size", "volume"]);
    }

    #[test]
    fn each_type_changes_with_left_and_right() {
        let items = items();
        let mut page = LookPage::new("p", "P");
        page.selected = 1;
        assert_eq!(
            page.input(Key::Right, &items),
            set("marker", Toml::Str(STEPS[4].into()))
        );
        assert_eq!(
            page.input(Key::Left, &items),
            set("marker", Toml::Str(STEPS[2].into()))
        );
        page.selected = 2;
        assert_eq!(
            page.input(Key::Left, &items),
            set("arrows", Toml::Bool(false))
        );
        page.selected = 3;
        assert_eq!(
            page.input(Key::Right, &items),
            set("size", Toml::Float(1.05))
        );
        assert_eq!(
            page.input(Key::Left, &items),
            set("size", Toml::Float(0.95))
        );
        page.selected = 4;
        assert_eq!(page.input(Key::Right, &items), None, "volume is at 100");
        assert_eq!(page.input(Key::Left, &items), set("volume", Toml::Int(90)));
        // Each new value is one the setting takes.
        for (i, key) in [(1, Key::Right), (3, Key::Left), (4, Key::Left)] {
            page.selected = i;
            let Some(Edit::Set(_, v)) = page.input(key, &items) else {
                panic!()
            };
            assert!(
                look::check_value(&items[i].setting, &[], &v).is_some(),
                "{v:?}"
            );
        }
    }

    #[test]
    fn a_size_stops_at_the_ends_of_its_range() {
        let mut items = items();
        items[3].value = Value::Scale(2.0);
        let mut page = LookPage::new("p", "P");
        page.selected = 3;
        assert_eq!(page.input(Key::Right, &items), None);
        items[3].value = Value::Scale(0.52);
        assert_eq!(page.input(Key::Left, &items), set("size", Toml::Float(0.5)));
    }

    #[test]
    fn team_colours_take_the_colour_blind_presets() {
        let items = items();
        let mut page = LookPage::new("p", "P");
        assert_eq!(page.input(Key::Right, &items), None, "presets only");
        for (p, (_, colours)) in PRESETS.iter().enumerate() {
            let want = Toml::List(
                colours[..2]
                    .iter()
                    .map(|c| Toml::Str(c.to_string()))
                    .collect(),
            );
            assert_eq!(page.input(Key::Preset(p), &items), set("team_colors", want));
        }
        assert_eq!(page.input(Key::Preset(4), &items), None);
        // On a setting that is not a team's colours, presets do nothing.
        page.selected = 2;
        assert_eq!(page.input(Key::Preset(0), &items), None);
        let foot = page.foot(&items, 76);
        assert_eq!(foot[0].1, "Arrows at the screen's edge.");
        assert!(
            foot[1].1.starts_with("Up/Down pick  Left/Right"),
            "{foot:?}"
        );
    }

    #[test]
    fn every_preset_is_eight_distinct_colours() {
        for (name, colours) in PRESETS {
            let mut seen: Vec<&str> = colours.to_vec();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), 8, "{name}");
            assert!(colours.iter().all(|c| rgba(c).is_some()), "{name}");
        }
    }

    #[test]
    fn a_palette_limits_presets_and_steps() {
        let decl = look::LookDecl::parse(
            "[[setting]]\nkey = \"c\"\nname = \"C\"\ntype = \"color\"\nplayer = true\nper_team = 2\n\
             palette = [\"#FFFFFF\", \"#000000\"]\ndefault = [\"#FFFFFF\", \"#000000\"]\n\
             [[setting]]\nkey = \"d\"\nname = \"D\"\ntype = \"color\"\nplayer = true\n\
             palette = [\"#FFFFFF\", \"#000000\"]\ndefault = \"#FFFFFF\"\n",
        )
        .unwrap();
        let loaded = decl.load(std::iter::empty());
        let items: Vec<Item> = loaded
            .settings
            .iter()
            .map(|s| Item {
                setting: s.clone(),
                value: s.default.clone(),
                mine: false,
            })
            .collect();
        let mut page = LookPage::new("p", "P");
        assert_eq!(page.input(Key::Preset(0), &items), None);
        page.selected = 1;
        assert_eq!(
            page.input(Key::Right, &items),
            set("d", Toml::Str("#000000".into()))
        );
    }

    #[test]
    fn clear_and_reset_go_back_to_the_zones_look() {
        let mut items = items();
        let mut page = LookPage::new("p", "Race HUD");
        assert_eq!(page.input(Key::Clear, &items), None, "nothing of yours");
        assert_eq!(page.input(Key::Reset, &items), None);
        assert!(!page.reset_armed, "nothing to reset");
        items[2].mine = true;
        page.selected = 2;
        assert_eq!(
            page.input(Key::Clear, &items),
            Some(Edit::Clear("arrows".into()))
        );
        assert_eq!(page.input(Key::Reset, &items), None);
        assert!(page.reset_armed);
        assert!(page.foot(&items, 76)[0].1.contains("Press R again"));
        assert_eq!(page.input(Key::Reset, &items), Some(Edit::ResetAll));
        // Any other key disarms it.
        page.input(Key::Reset, &items);
        page.input(Key::Down, &items);
        assert_eq!(page.input(Key::Reset, &items), None);
        assert_eq!(page.input(Key::Back, &items), Some(Edit::Back));
    }

    #[test]
    fn lines_show_values_mark_the_players_own_and_carry_swatches() {
        let mut items = items();
        items[2].mine = true;
        let page = LookPage::new("p", "P");
        let lines = page.lines(&items, 76);
        assert!(lines[0].text.starts_with("> Team colours"));
        assert_eq!(lines[0].swatches.len(), 2);
        assert_eq!(lines[0].colour, color::YELLOW);
        assert!(lines[1].text.ends_with("#FFFFFF"));
        assert!(lines[2].text.starts_with(" *Edge arrows"));
        assert!(lines[2].text.ends_with("on"));
        assert!(lines[3].text.ends_with("100%"));
        assert!(lines[4].text.ends_with("100%"));
        let foot = page.foot(&items, 76);
        assert_eq!(foot.len(), 2, "team colours have no help: {foot:?}");
        assert_eq!(foot[0].1, PRESET_KEYS);
        assert!(foot[1].1.contains("1-4 preset"));
    }

    /// The review of #489: at 640 pixels wide (76 columns) every line of the
    /// page fits, with eight team colours, a long name and long help; the
    /// keys and presets are whole, and long text wraps rather than running
    /// off the screen.
    #[test]
    fn the_page_fits_640_wide() {
        let width = columns(640.0);
        assert_eq!(width, 76);
        let decl = look::LookDecl::parse(
            "[[setting]]\nkey = \"teams\"\nname = \"Team colours for every one of the eight teams\"\n\
             type = \"color\"\nplayer = true\nper_team = 8\n\
             default = [\"#111111\", \"#222222\", \"#333333\", \"#444444\", \"#555555\", \"#666666\", \"#777777\", \"#888888\"]\n\
             help = \"Each team's colour on the radar, the scoreboard and the names over ships, team 0 first; a preset sets all eight at once.\"\n\
             [[setting]]\nkey = \"arrows\"\nname = \"Arrows\"\ntype = \"bool\"\nplayer = true\n\
             default = true\n",
        )
        .unwrap();
        let loaded = decl.load(std::iter::empty());
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        let items: Vec<Item> = loaded
            .settings
            .iter()
            .map(|s| Item {
                setting: s.clone(),
                value: s.default.clone(),
                mine: true,
            })
            .collect();
        let mut page = LookPage::new("p", "A pack with a rather long name for its Look page");
        for line in page.lines(&items, width) {
            let used = line.text.chars().count() + swatch_columns(line.swatches.len());
            assert!(used <= width, "{used}: {line:?}");
        }
        assert_eq!(page.lines(&items, width)[0].swatches.len(), 8);

        let foot = page.foot(&items, width);
        assert!(
            foot.iter().all(|(_, l)| l.chars().count() <= width),
            "{foot:?}"
        );
        assert_eq!(foot.len(), 4, "help in two lines, presets, keys: {foot:?}");
        assert!(
            foot[1].1.ends_with("eight at once."),
            "wrapped whole: {foot:?}"
        );
        assert_eq!(foot[2].1, PRESET_KEYS);
        assert!(foot[3].1.ends_with("R reset all  Esc back"), "{foot:?}");

        page.input(Key::Reset, &items);
        let foot = page.foot(&items, width);
        assert!(
            foot.iter().all(|(_, l)| l.chars().count() <= width),
            "{foot:?}"
        );
        assert!(foot[1].1.ends_with("back to the zone's look."), "{foot:?}");

        page.selected = 1;
        page.reset_armed = false;
        let foot = page.foot(&items, width);
        assert_eq!(foot.len(), 1);
        assert!(foot[0].1.ends_with("R reset all  Esc back"), "{foot:?}");
    }

    /// #491: a look with more player settings than fit at 640x480 (a look
    /// may have 32; 26 fit).
    fn many_items(n: usize) -> Vec<Item> {
        let toml: String = (1..=n)
            .map(|i| {
                format!(
                    "[[setting]]\nkey = \"s{i}\"\nname = \"Switch number {i}\"\ntype = \"bool\"\n\
                     player = true\ndefault = true\nhelp = \"Turns part {i} of the panel on or off.\"\n"
                )
            })
            .collect();
        let loaded = look::LookDecl::parse(&toml)
            .unwrap()
            .load(std::iter::empty());
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        player_settings(&loaded)
            .into_iter()
            .map(|s| Item {
                setting: s.clone(),
                value: s.default.clone(),
                mine: false,
            })
            .collect()
    }

    /// The pixel row of the lowest list line's bottom, for a window.
    fn list_end(w: &Window) -> f32 {
        TOP + w.shown as f32 * LINE_H
    }

    /// #491: at 640x480, a list longer than the room above the foot scrolls
    /// with the pick, as the Packs list does: no line runs under the foot's
    /// strip, the ^ and v markers say there is more, and the lines end
    /// before the markers.
    #[test]
    fn a_long_settings_list_scrolls_above_the_foot_at_640x480() {
        let items = many_items(32);
        let mut page = LookPage::new("p", "Many switches");
        let w = page.window(items.len(), 640.0, 480.0);
        assert!(w.shown < items.len(), "the fixture must not fit: {w:?}");
        assert!(w.shown >= 20, "most of the screen is used: {w:?}");
        assert_eq!((w.first, w.up, w.down), (0, false, true));
        // The foot's strip starts 4 pixels above its first line; the tallest
        // foot has FOOT_LINES lines.
        assert!(list_end(&w) <= 480.0 - 16.0 - FOOT_LINES as f32 * 12.0 - 4.0);
        let marker_col = ((marker_x(640.0) - 16.0) / 8.0) as usize;
        assert!(w.width + MARKER_GAP <= marker_col, "{w:?}");
        for line in page.lines(&items, w.width) {
            assert!(line.text.chars().count() <= w.width, "{line:?}");
        }

        // Down to the last setting: the list follows the pick.
        for _ in 0..items.len() {
            page.input(Key::Down, &items);
            let w = page.window(items.len(), 640.0, 480.0);
            assert!(
                (w.first..w.first + w.shown).contains(&page.selected),
                "pick {} off {w:?}",
                page.selected
            );
            assert!(page.foot(&items, w.width).len() <= FOOT_LINES);
        }
        let w = page.window(items.len(), 640.0, 480.0);
        assert_eq!(page.selected, items.len() - 1);
        assert_eq!(w.first, items.len() - w.shown);
        assert_eq!((w.up, w.down), (true, false));

        // Back up to the top.
        for _ in 0..items.len() {
            page.input(Key::Up, &items);
        }
        assert_eq!(page.window(items.len(), 640.0, 480.0).first, 0);
    }

    /// A list that fits is not scrolled and keeps the whole width.
    #[test]
    fn a_short_settings_list_does_not_scroll() {
        let items = items();
        let page = LookPage::new("p", "P");
        let w = page.window(items.len(), 640.0, 480.0);
        assert_eq!(
            (w.first, w.shown, w.up, w.down),
            (0, items.len(), false, false)
        );
        assert_eq!(w.width, columns(640.0));
    }

    #[test]
    fn long_text_wraps_at_spaces_and_the_last_line_is_cut() {
        assert_eq!(wrap("aa bb cc", 5, 3), ["aa bb", "cc"]);
        assert_eq!(wrap("aa bb cc dd", 5, 2), ["aa bb", "cc dd"]);
        assert_eq!(wrap("aa bb cc dd ee", 5, 2), ["aa bb", "cc dd"]);
        assert_eq!(wrap("abcdefgh", 5, 2), ["abcde"]);
        assert_eq!(wrap("", 5, 2), Vec::<String>::new());
    }
}
