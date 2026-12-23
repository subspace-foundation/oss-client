//! Who flies each ship in a bench fight.

use oss_proto::{Packet, position::C2SPosition};
use oss_session::RemotePosition;
use oss_sim::ShipInput;

use crate::aim::AimKnobs;
use crate::behave::Behaviour;
use crate::dodge::DodgeKnobs;
use crate::perception::{Knobs, Senses};
use crate::probe::Manoeuvre;
use crate::skill::{Level, Skill};

/// A fixed manoeuvre, flown without looking at anyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// Thrust ahead, never turn, fire now and then: it goes back and forth
    /// across the room off the walls.
    Straight,
    /// Thrust and turn one way, firing: a circle strafe.
    Circle,
    /// Thrust, and turn left, right or not at all for a random while, firing.
    Jink,
    /// Hold still, turn to the nearest enemy and fire when it is in the sights.
    /// It knows where everyone is: a turret, not a player.
    Stand,
}

/// A ship's pilot.
#[derive(Debug, Clone, PartialEq)]
pub enum PilotKind {
    /// The bot's brain, seeing the others through its perception.
    Brain {
        behaviour: Behaviour,
        knobs: Knobs,
        /// How it aims ([`crate::aim`]); `None` is the plain aim from before
        /// lead aim (`aim=plain`), straight at the target.
        aim: Option<AimKnobs>,
        /// How it looks ahead to dodge ([`crate::dodge`]).
        dodge: DodgeKnobs,
        /// Whether it chooses goals ([`crate::goals`]): `goals=off` keeps it
        /// to its behaviour, as before goals.
        goals: bool,
        /// Whether it routes round walls ([`crate::path`]) and knows the map
        /// for its shots: `pathing=off` flies straight and shoots blind, as
        /// before.
        pathing: bool,
        items: Option<bool>,
    },
    Script(Script),
    /// One of oss-bot's measuring manoeuvres (`--manoeuvre`), firing every
    /// half second.
    Probe(Manoeuvre),
    /// A recorded player's movement and shots, played back.
    Replay(Track),
}

/// One ship in a fight.
#[derive(Debug, Clone, PartialEq)]
pub struct PilotSpec {
    pub kind: PilotKind,
    /// 0 (Warbird) to 7 (Shark).
    pub ship: u8,
    pub freq: u16,
    /// How it is named in the report.
    pub label: String,
    /// `at=X:Y`: the tile it starts at, and starts again at after a death,
    /// at rest; without, where the arena spawns it.
    pub at: Option<(i32, i32)>,
}

impl PilotSpec {
    /// Reads `--pilot`: a kind, then `,key=value` options.
    ///
    /// Kinds: `brain` (chases), `straight`, `circle`, `jink`, `stand`,
    /// `probe:<manoeuvre>` and `replay:<file>`. Options: `ship=1..8`
    /// (default 1), `freq=<n>` (default the pilot's number, so everyone is an
    /// enemy), `at=X:Y` (the tile it starts and restarts at), and for a brain `senses=human|machine`, the perception
    /// settings `perceive_ms`, `react_ms`, `react_spread_ms`, `aware_px`, `radar_px`,
    /// `aim=lead|plain`, the aim knobs ([`AimKnobs::set`]), the dodge
    /// knobs ([`DodgeKnobs::set`]), `goals=on|off`, `pathing=on|off`, and
    /// `skill=easy|normal|hard|expert` ([`crate::skill`]), which sets them all
    /// (the human senses only) and which each knob given goes over.
    /// `index` is the pilot's place on the command line, from 0.
    pub fn parse(text: &str, index: usize) -> Result<Self, String> {
        let mut parts = text.split(',');
        let head = parts.next().unwrap_or("").trim();
        let (word, arg) = head.split_once(':').unwrap_or((head, ""));
        let mut senses = Senses::Human;
        let mut skill = None;
        let mut items = None;
        let mut ship = 0u8;
        let mut freq = index as u16;
        let mut over = crate::perception::Overrides::default();
        let mut at = None;
        let (mut plain, mut aimed) = (false, false);
        // The knobs given, set over the level in the order given.
        let mut sets: Vec<(&str, &str)> = Vec::new();
        for opt in parts {
            let (k, v) = opt
                .split_once('=')
                .ok_or_else(|| format!("--pilot {text}: {opt} must be key=value"))?;
            let (k, v) = (k.trim(), v.trim());
            let bad = || format!("--pilot {text}: bad {k}");
            let ms = |v: &str| v.parse::<u32>().ok().filter(|&m| m <= 10_000);
            match k {
                "ship" => {
                    ship = v
                        .parse::<u8>()
                        .ok()
                        .filter(|s| (1..=8).contains(s))
                        .ok_or_else(bad)?
                        - 1
                }
                "freq" => {
                    freq = v
                        .parse::<u16>()
                        .ok()
                        .filter(|&f| f < 10_000)
                        .ok_or_else(bad)?
                }
                "senses" => senses = Senses::parse(v).ok_or_else(bad)?,
                "at" => {
                    at = Some(
                        v.split_once(':')
                            .and_then(|(x, y)| {
                                Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?))
                            })
                            .filter(|&(x, y)| (1..1023).contains(&x) && (1..1023).contains(&y))
                            .ok_or_else(bad)?,
                    )
                }
                "items" => {
                    items = Some(match v {
                        "on" => true,
                        "off" => false,
                        _ => return Err(bad()),
                    });
                    aimed = true;
                }
                "skill" => {
                    skill = Some(Skill::parse(v).ok_or_else(bad)?);
                    aimed = true;
                }
                "perceive_ms" => over.perceive_ms = Some(ms(v).ok_or_else(bad)?),
                "react_ms" => over.react_ms = Some(ms(v).ok_or_else(bad)?),
                "react_spread_ms" => over.react_spread_ms = Some(ms(v).ok_or_else(bad)?),
                "aware_px" | "radar_px" => {
                    let setting = if k == "aware_px" {
                        &mut over.aware_px
                    } else {
                        &mut over.radar_px
                    };
                    *setting = Some(
                        v.parse::<u32>()
                            .ok()
                            .filter(|p| (1..=16384).contains(p))
                            .ok_or_else(bad)?
                            .into(),
                    )
                }
                "aim" => {
                    plain = match v {
                        "plain" => true,
                        "lead" => false,
                        _ => return Err(bad()),
                    };
                    aimed = true;
                }
                k if k == "goals"
                    || k == "pathing"
                    || DodgeKnobs::NAMES.contains(&k)
                    || AimKnobs::NAMES.contains(&k) =>
                {
                    sets.push((k, v));
                    aimed = true;
                }
                _ => return Err(format!("--pilot {text}: unknown option {k}")),
            }
        }
        let mut level = skill.map_or_else(Level::default, Skill::level);
        for (k, v) in sets {
            level
                .set(k, v)
                .map_err(|e| format!("--pilot {text}: {e}"))?;
        }
        // Machine senses are the same at every level.
        let base = match senses {
            Senses::Machine => Senses::Machine.knobs(),
            Senses::Human => level.senses,
        };
        let kind = match (word, arg) {
            ("brain", "") => PilotKind::Brain {
                behaviour: Behaviour::Chase,
                knobs: over.over(base),
                aim: (!plain).then_some(level.aim),
                dodge: level.dodge,
                goals: level.goals,
                pathing: level.pathing,
                items,
            },
            ("straight", "") => PilotKind::Script(Script::Straight),
            ("circle", "") => PilotKind::Script(Script::Circle),
            ("jink", "") => PilotKind::Script(Script::Jink),
            ("stand", "") => PilotKind::Script(Script::Stand),
            ("probe", m) => PilotKind::Probe(
                Manoeuvre::parse(m).ok_or_else(|| format!("--pilot {text}: no manoeuvre {m}"))?,
            ),
            ("replay", path) if !path.is_empty() => {
                let data =
                    std::fs::read(path).map_err(|e| format!("--pilot {text}: {path}: {e}"))?;
                PilotKind::Replay(Track::from_replay(&data).map_err(|e| format!("{path}: {e}"))?)
            }
            _ => return Err(format!("--pilot {text}: unknown pilot")),
        };
        if (over != Default::default() || aimed) && !matches!(kind, PilotKind::Brain { .. }) {
            return Err(format!(
                "--pilot {text}: skill, perception, aim, dodge, goal and pathing settings are for a brain"
            ));
        }
        Ok(Self {
            kind,
            ship,
            freq,
            label: format!("{}:{head}", index + 1),
            at,
        })
    }
}

/// The controls a script holds at tick `t`. `aim` is how far the nearest enemy
/// is round from the ship's heading (in turns, negative is left) and how far
/// away (pixels), for [`Script::Stand`]; `r` is a random number, and `jink`
/// the pilot's current jink (-1 left, 0 ahead, 1 right).
pub fn script_input(s: Script, t: u32, aim: Option<(f64, f64)>, jink: i8) -> ShipInput {
    match s {
        Script::Straight => ShipInput {
            forward: true,
            gun: t.is_multiple_of(40),
            ..Default::default()
        },
        Script::Circle => ShipInput {
            forward: true,
            right: true,
            gun: t.is_multiple_of(25),
            ..Default::default()
        },
        Script::Jink => ShipInput {
            forward: true,
            left: jink < 0,
            right: jink > 0,
            gun: t.is_multiple_of(30),
            ..Default::default()
        },
        Script::Stand => {
            let Some((turn, dist)) = aim else {
                return ShipInput::default();
            };
            let aimed = turn.abs() <= crate::behave::AIMED / 2.0;
            ShipInput {
                left: turn < -crate::behave::AIMED / 2.0,
                right: turn > crate::behave::AIMED / 2.0,
                gun: aimed && dist < crate::behave::FIRE_RANGE,
                ..Default::default()
            }
        }
    }
}

/// A recorded player's positions, from a replay's own position packets.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Track {
    /// Each position the recording client sent, with its time since the
    /// recording started, in order.
    pub points: Vec<(u32, RemotePosition)>,
}

impl Track {
    /// The position packets (C2S `0x03`) a replay's client sent. Other records
    /// are skipped. A replay without any is an error.
    pub fn from_replay(data: &[u8]) -> Result<Self, String> {
        let replay =
            oss_formats::replay::Replay::parse(data).map_err(|e| format!("not a replay: {e:?}"))?;
        let mut points = Vec::new();
        for r in &replay.records {
            if r.kind != oss_formats::replay::RecordKind::ClientPacket
                || r.data.first() != Some(&C2SPosition::TYPE)
            {
                continue;
            }
            let Ok(p) = C2SPosition::decode(&r.data) else {
                continue;
            };
            points.push((
                r.time_ms,
                RemotePosition {
                    x: p.x,
                    y: p.y,
                    x_speed: p.x_speed,
                    y_speed: p.y_speed,
                    rotation: p.rotation.rem_euclid(40) as u8,
                    status: p.status,
                    bounty: p.bounty,
                    weapon: (p.weapon.kind() != 0).then_some(p.weapon),
                    ..Default::default()
                },
            ));
        }
        if points.is_empty() {
            return Err("the replay has none of its player's positions".into());
        }
        Ok(Self { points })
    }

    /// The recording's length, in milliseconds.
    pub fn duration_ms(&self) -> u32 {
        self.points.last().map_or(0, |p| p.0) - self.points.first().map_or(0, |p| p.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilots_parse() {
        let p = PilotSpec::parse("brain,ship=3,freq=7,senses=machine,react_ms=50", 0).unwrap();
        assert_eq!((p.ship, p.freq), (2, 7));
        let PilotKind::Brain { knobs, .. } = p.kind else {
            panic!("a brain")
        };
        assert_eq!((knobs.perceive_ms, knobs.react_ms), (0, 50));
        assert_eq!(knobs.radar_px, f64::INFINITY);
        let p = PilotSpec::parse("brain,radar_px=2400,skill=normal", 0).unwrap();
        let PilotKind::Brain { knobs, .. } = p.kind else {
            panic!("a brain")
        };
        assert_eq!(knobs.radar_px, 2400.0);
        assert!(PilotSpec::parse("brain,radar_px=0", 0).is_err());
        let p = PilotSpec::parse("jink", 4).unwrap();
        assert_eq!(
            (p.kind, p.ship, p.freq),
            (PilotKind::Script(Script::Jink), 0, 4)
        );
        assert_eq!(
            PilotSpec::parse("probe:weave", 1).unwrap().kind,
            PilotKind::Probe(Manoeuvre::Weave)
        );
        for bad in [
            "dragon",
            "brain,ship=9",
            "brain,colour=red",
            "stand,react_ms=5",
            "probe:spin",
            "replay:",
            "brain,senses=robot",
        ] {
            assert!(PilotSpec::parse(bad, 0).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_stand_pilot_turns_to_its_target_and_fires_when_aimed() {
        let i = script_input(Script::Stand, 0, Some((0.2, 300.0)), 0);
        assert!(i.right && !i.gun);
        let i = script_input(Script::Stand, 0, Some((0.0, 300.0)), 0);
        assert!(i.gun && !i.left && !i.right);
        let i = script_input(Script::Stand, 0, Some((0.0, 5000.0)), 0);
        assert!(!i.gun, "out of range");
        assert_eq!(
            script_input(Script::Stand, 0, None, 0),
            ShipInput::default()
        );
    }

    #[test]
    fn a_track_comes_from_the_replays_own_positions() {
        use oss_formats::replay::{RecordKind, header, write_record};
        let mut file = header(0).to_vec();
        let mut pos = Vec::new();
        C2SPosition {
            x: 8000,
            y: 8100,
            x_speed: 2000,
            rotation: 10,
            ..Default::default()
        }
        .encode(&mut pos);
        write_record(&mut file, RecordKind::Meta, 0, b"player=Someone");
        write_record(&mut file, RecordKind::ClientPacket, 100, &pos);
        write_record(&mut file, RecordKind::ServerPacket, 150, &[0x28, 0, 0]);
        write_record(&mut file, RecordKind::ClientPacket, 300, &pos);
        let t = Track::from_replay(&file).expect("a track");
        assert_eq!(t.points.len(), 2);
        assert_eq!(
            (t.points[0].0, t.points[0].1.x, t.points[0].1.rotation),
            (100, 8000, 10)
        );
        assert_eq!(t.duration_ms(), 200);
        let mut empty = header(0).to_vec();
        write_record(&mut empty, RecordKind::Meta, 0, b"player=Someone");
        assert!(Track::from_replay(&empty).is_err());
        assert!(Track::from_replay(b"nope").is_err());
    }
}
