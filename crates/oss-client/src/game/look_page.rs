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

    /// The page's lines: a heading, then a line for each setting (its name
    /// and its value, with `*` for the player's own), each with its colour
    /// and the swatches drawn after it.
    pub fn lines(&self, items: &[Item]) -> Vec<Line> {
        items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let picked = i == self.selected;
                let mark = if picked { ">" } else { " " };
                let own = if item.mine { "*" } else { " " };
                let name = &item.setting.name;
                Line {
                    colour: if picked { color::YELLOW } else { color::WHITE },
                    text: format!("{mark}{own}{name:<24} {}", shown(&item.value)),
                    swatches: swatches(&item.value),
                }
            })
            .collect()
    }

    /// The foot: the picked setting's help, or a pending reset's question;
    /// then the keys.
    pub fn foot(&self, items: &[Item]) -> [String; 2] {
        let first = if self.reset_armed {
            format!(
                "Press R again to put every setting of {} back to the zone's look.",
                self.pack_name
            )
        } else {
            items
                .get(self.selected)
                .and_then(|i| i.setting.help.clone())
                .unwrap_or_default()
        };
        let keys = match items
            .get(self.selected)
            .map(|i| (&i.setting.kind, i.setting.per_team))
        {
            Some((Kind::Color { .. }, Some(_))) => {
                "1 Deuteranopia 2 Protanopia 3 Tritanopia 4 High contrast  Del zone's  R reset  Esc back"
            }
            _ => "Left/Right change  Del zone's  R reset all  Esc back",
        };
        [first, keys.to_string()]
    }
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
    c.rect(
        r,
        8.0,
        8.0,
        c.view_w - 16.0,
        c.view_h - 16.0,
        [0.0, 0.0, 0.0, 0.9],
    );
    c.text(
        r,
        16.0,
        16.0,
        color::YELLOW,
        &format!("Look: {} (* is yours; Esc back)", page.pack_name),
    );
    let mut y = 36.0;
    if items.is_empty() {
        c.text(
            r,
            16.0,
            y,
            color::WHITE,
            "This pack has nothing you can change.",
        );
    }
    for line in page.lines(items) {
        c.text(r, 16.0, y, line.colour, &line.text);
        let mut x = 16.0 + (line.text.chars().count() as f32 + 1.0) * 8.0;
        for s in &line.swatches {
            c.rect(r, x, y, 10.0, 10.0, [1.0, 1.0, 1.0, 0.6]);
            c.rect(r, x + 1.0, y + 1.0, 8.0, 8.0, *s);
            x += 14.0;
        }
        y += 14.0;
    }
    let [first, keys] = page.foot(items);
    let colour = if page.reset_armed {
        color::YELLOW
    } else {
        color::WHITE
    };
    c.text(r, 16.0, c.view_h - 16.0 - 2.0 * 12.0, colour, &first);
    c.text(r, 16.0, c.view_h - 16.0 - 12.0, color::WHITE, &keys);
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
        assert!(page.foot(&items)[1].starts_with("Left/Right"));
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
        assert!(page.foot(&items)[0].contains("Press R again"));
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
        let lines = page.lines(&items);
        assert!(lines[0].text.starts_with("> Team colours"));
        assert_eq!(lines[0].swatches.len(), 2);
        assert_eq!(lines[0].colour, color::YELLOW);
        assert!(lines[1].text.ends_with("#FFFFFF"));
        assert!(lines[2].text.starts_with(" *Edge arrows"));
        assert!(lines[2].text.ends_with("on"));
        assert!(lines[3].text.ends_with("100%"));
        assert!(lines[4].text.ends_with("100%"));
        assert_eq!(page.foot(&items)[0], "", "team colours have no help");
    }
}
