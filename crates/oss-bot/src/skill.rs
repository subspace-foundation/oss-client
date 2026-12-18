//! Skill levels: `easy`, `normal`, `hard` and `expert`, each a set of the
//! brain's knobs ([`Level`]), tuned with the bench ladder so that each level
//! beats the one below it about three times in four.
//!
//! The levels differ mostly in reaction and aim, which players read as fair,
//! rather than in what the bot knows. They set the human senses: a bot with
//! `--senses machine` keeps the machine's senses at every level, and the
//! level sets the rest.
//!
//! For tuning, a skill file sets the knobs one by one, `name = value` a line
//! (a small part of TOML): `skill` (a level to start from), the perception
//! settings `perceive_ms`, `react_ms`, `react_spread_ms`, `aware_px` and `radar_px`, the
//! aim knobs ([`AimKnobs::NAMES`]), the dodge knobs ([`DodgeKnobs::NAMES`]),
//! `goals` and `pathing`. Values may be quoted; `#` starts a comment.

use crate::aim::{AimKnobs, Weapons};
use crate::dodge::DodgeKnobs;
use crate::perception::Knobs;

/// A skill level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skill {
    Easy,
    Normal,
    Hard,
    Expert,
}

impl Skill {
    pub const ALL: [Skill; 4] = [Self::Easy, Self::Normal, Self::Hard, Self::Expert];

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == text)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Normal => "normal",
            Self::Hard => "hard",
            Self::Expert => "expert",
        }
    }

    /// The level's knobs.
    pub fn level(self) -> Level {
        let senses = |perceive_ms, react_ms, react_spread_ms, aware_px| Knobs {
            perceive_ms,
            react_ms,
            react_spread_ms,
            aware_px,
            radar_px: f64::INFINITY,
        };
        let aim = |aim_error, lead, accel, reserve, weapons, bounces| AimKnobs {
            aim_error,
            lead,
            accel,
            reserve,
            weapons,
            bounces,
        };
        let dodge = |horizon_ms, candidates| DodgeKnobs {
            horizon_ms,
            candidates,
        };
        // Tuned from the design's starting table on the ladder (300 and 400
        // fights a pair): easy leads more (0.45, not 0.3) or normal beat it 87% of the
        // time; hard and expert keep less energy in reserve; expert reacts
        // faster and dodges further ahead, and leads without the target's
        // acceleration, which missed more than it hit.
        match self {
            Self::Easy => Level {
                senses: senses(150, 450, 120, 600.0),
                aim: aim(1.5, 0.45, false, 0.1, Weapons::Gun, 0),
                dodge: dodge(0, 16),
                goals: true,
                pathing: false,
            },
            Self::Normal => Level {
                senses: senses(100, 300, 80, 900.0),
                aim: aim(0.8, 0.7, false, 0.3, Weapons::GunBombs, 0),
                dodge: dodge(300, 6),
                goals: true,
                pathing: true,
            },
            Self::Hard => Level {
                senses: senses(70, 200, 50, 1200.0),
                aim: aim(0.4, 1.0, false, 0.3, Weapons::GunBombs, 1),
                dodge: dodge(450, 10),
                goals: true,
                pathing: true,
            },
            Self::Expert => Level {
                senses: senses(40, 110, 20, f64::INFINITY),
                aim: aim(0.15, 1.0, false, 0.2, Weapons::Value, 2),
                dodge: dodge(900, 16),
                goals: true,
                pathing: true,
            },
        }
    }
}

/// The knobs a skill level sets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// The human senses (a bot with machine senses keeps those).
    pub senses: Knobs,
    pub aim: AimKnobs,
    pub dodge: DodgeKnobs,
    pub goals: bool,
    pub pathing: bool,
}

impl Default for Level {
    /// The brain with no level given: human senses, and every other knob at
    /// its own default (full aim, dodging, goals and pathing).
    fn default() -> Self {
        Self {
            senses: Knobs::default(),
            aim: AimKnobs::default(),
            dodge: DodgeKnobs::default(),
            goals: true,
            pathing: true,
        }
    }
}

/// The perception settings a level sets, by name.
pub const SENSE_NAMES: [&str; 5] = [
    "perceive_ms",
    "react_ms",
    "react_spread_ms",
    "aware_px",
    "radar_px",
];

fn on_off(name: &str, value: &str) -> Result<bool, String> {
    match value {
        "on" | "true" => Ok(true),
        "off" | "false" => Ok(false),
        _ => Err(format!("{name} must be on or off")),
    }
}

impl Level {
    /// Sets one knob by name (not `skill`).
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let ms = |v: &str| {
            v.parse::<u32>()
                .ok()
                .filter(|&m| m <= 10_000)
                .ok_or_else(|| format!("{name} must be milliseconds, 0 to 10000"))
        };
        match name {
            "perceive_ms" => self.senses.perceive_ms = ms(value)?,
            "react_ms" => self.senses.react_ms = ms(value)?,
            "react_spread_ms" => self.senses.react_spread_ms = ms(value)?,
            "aware_px" | "radar_px" => {
                let setting = if name == "aware_px" {
                    &mut self.senses.aware_px
                } else {
                    &mut self.senses.radar_px
                };
                *setting = value
                    .parse::<u32>()
                    .ok()
                    .filter(|p| (1..=16384).contains(p))
                    .ok_or_else(|| format!("{name} must be 1 to 16384"))?
                    .into()
            }
            "goals" => self.goals = on_off(name, value)?,
            "pathing" => self.pathing = on_off(name, value)?,
            n if AimKnobs::NAMES.contains(&n) => self.aim.set(n, value)?,
            n if DodgeKnobs::NAMES.contains(&n) => self.dodge.set(n, value)?,
            _ => return Err(format!("no setting {name}")),
        }
        Ok(())
    }

    /// Reads a skill file over `base`: a `skill` line starts from that level
    /// instead, and each other line sets its knob, in order.
    pub fn read(text: &str, base: Level) -> Result<Level, String> {
        let mut level = base;
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let at = |e: String| format!("line {}: {e}", n + 1);
            let (k, v) = line
                .split_once('=')
                .ok_or_else(|| at(format!("{line} must be name = value")))?;
            let (k, v) = (k.trim(), v.trim());
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(v);
            if k == "skill" {
                level = Skill::parse(v)
                    .ok_or_else(|| at("skill must be easy, normal, hard or expert".into()))?
                    .level();
            } else {
                level.set(k, v).map_err(at)?;
            }
        }
        Ok(level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_rise_in_reaction_aim_and_dodging() {
        let l: Vec<Level> = Skill::ALL.iter().map(|s| s.level()).collect();
        for w in l.windows(2) {
            assert!(w[1].senses.react_ms < w[0].senses.react_ms);
            assert!(w[1].senses.perceive_ms < w[0].senses.perceive_ms);
            assert!(w[1].aim.aim_error < w[0].aim.aim_error);
            assert!(w[1].dodge.horizon_ms > w[0].dodge.horizon_ms);
        }
        for s in Skill::ALL {
            assert_eq!(Skill::parse(s.name()), Some(s));
        }
        assert_eq!(Skill::parse("godlike"), None);
    }

    #[test]
    fn a_skill_file_starts_from_a_level_and_sets_knobs_in_order() {
        let text = "# tuning\nskill = \"hard\"\nreact_ms = 250\naim_error = 0.6 # wider\nweapons = \"gun\"\npathing = false\n";
        let l = Level::read(text, Level::default()).unwrap();
        let hard = Skill::Hard.level();
        assert_eq!(l.senses.react_ms, 250);
        assert_eq!(l.senses.perceive_ms, hard.senses.perceive_ms);
        assert_eq!(l.aim.aim_error, 0.6);
        assert_eq!(l.aim.weapons, Weapons::Gun);
        assert!(!l.pathing);
        assert_eq!(l.dodge, hard.dodge);
        // Without a skill line, it goes over the base.
        let l = Level::read("dodge_ms = 0", Skill::Easy.level()).unwrap();
        assert_eq!(l.aim, Skill::Easy.level().aim);
        assert_eq!(l.dodge.horizon_ms, 0);
        for bad in ["skill = godlike", "react_ms", "lasers = on", "lead = 3"] {
            let e = Level::read(bad, Level::default()).unwrap_err();
            assert!(e.starts_with("line 1:"), "{bad}: {e}");
        }
    }
}
