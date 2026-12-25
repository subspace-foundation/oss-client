//! Offline pack preview for a web page: the browser build's `start_preview`,
//! `reload_pack`, `reload_pack_quiet` and `fire` (see `web/README.md`). The page hands over a pack's
//! zip and preview events. They wait here until the sandbox's next frame takes
//! them, and once a second the sandbox reports what its packs cost.
//!
//! Nothing here is the browser's. The queue and the event names are plain Rust,
//! so they are tested natively.

use std::sync::Mutex;

use oss_sandbox::client::{ChatKind, GameEvent, Player};

/// What the page asked for, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// A pack's zip: started if it is new, swapped in for the running version
    /// if it is not. A pack that fails its checks or its script leaves the
    /// running version alone, and the error goes to the packs' console.
    Pack(Vec<u8>),
    /// [`Command::Pack`], but a reload that succeeds tells the packs'
    /// console nothing (`reload_pack_quiet`). A failed one still says why.
    QuietPack(Vec<u8>),
    /// A preview event for the packs' hooks.
    Fire(Fired),
}

/// A preview event, as `fire(kind, arg)` names it.
#[derive(Debug, Clone, PartialEq)]
pub enum Fired {
    /// `kill`: another player kills a third.
    Kill,
    /// `kill.mine`: the player kills another.
    KillMine,
    /// `death`: another player kills the player.
    Death,
    /// `goal`, arg the scoring freq (default 0).
    Goal { freq: i64 },
    /// `flag_victory`, arg `"<freq> <points>"` (defaults 0 and 1000).
    FlagVictory { freq: i64, points: i64 },
    /// `arena`, arg the text of an arena message.
    Arena(String),
}

/// The pids preview events give players who aren't there: the sandbox's own
/// ships start at 0, so these sit well clear of them.
pub const RIVAL_PID: i64 = 1000;
pub const BYSTANDER_PID: i64 = 1001;

static QUEUE: Mutex<Vec<Command>> = Mutex::new(Vec::new());

/// Queues `command` for the sandbox's next frame.
pub fn push(command: Command) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push(command);
    }
}

/// Everything queued since the last call.
pub fn take() -> Vec<Command> {
    QUEUE
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

/// Reads `fire(kind, arg)`.
pub fn parse(kind: &str, arg: &str) -> Result<Fired, String> {
    let arg = arg.trim();
    let int = |s: Option<&str>, default: i64| -> Result<i64, String> {
        match s {
            None | Some("") => Ok(default),
            Some(s) => s
                .parse()
                .map_err(|_| format!("{kind}: '{s}' is not a whole number")),
        }
    };
    let mut words = arg.split_whitespace();
    Ok(match kind.trim() {
        "kill" => Fired::Kill,
        "kill.mine" => Fired::KillMine,
        "death" => Fired::Death,
        "goal" => Fired::Goal {
            freq: int(words.next(), 0)?,
        },
        "flag_victory" => Fired::FlagVictory {
            freq: int(words.next(), 0)?,
            points: int(words.next(), 1000)?,
        },
        "arena" => Fired::Arena(arg.to_string()),
        other => {
            return Err(format!(
                "no preview event '{other}': use kill, kill.mine, death, goal, flag_victory or arena"
            ));
        }
    })
}

fn someone(pid: i64, name: &str, freq: i64) -> Player {
    Player {
        pid: Some(pid),
        name: Some(name.to_string()),
        ship: Some(0),
        freq: Some(freq),
        ..Player::default()
    }
}

/// The game event a preview event stands for, with `me` the player.
pub fn event(fired: &Fired, me: Player) -> GameEvent {
    let other_freq = me.freq.map_or(1, |f| if f == 1 { 2 } else { 1 });
    let rival = someone(RIVAL_PID, "Rival", other_freq);
    match fired {
        Fired::Kill => GameEvent::Kill {
            killer: rival,
            killed: someone(BYSTANDER_PID, "Bystander", me.freq.unwrap_or(0)),
            bounty: 10,
            flags: 0,
        },
        Fired::KillMine => GameEvent::Kill {
            killer: me,
            killed: rival,
            bounty: 10,
            flags: 0,
        },
        Fired::Death => GameEvent::Kill {
            killer: rival,
            killed: me,
            bounty: 10,
            flags: 0,
        },
        Fired::Goal { freq } => GameEvent::Goal {
            freq: *freq,
            pid: None,
        },
        Fired::FlagVictory { freq, points } => GameEvent::FlagVictory {
            freq: *freq,
            points: *points,
        },
        Fired::Arena(text) => GameEvent::Chat {
            kind: ChatKind::Arena,
            from: None,
            text: text.clone(),
        },
    }
}

/// What one pack cost over the last second.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stat {
    pub pack_id: String,
    /// Shapes its draw hooks keep, on all layers.
    pub draws: usize,
    /// Keyed shapes (elements) it has.
    pub keyed: usize,
    /// Particles alive.
    pub particles: usize,
    /// The most area it drew in one frame, in screens (the cap is 4).
    pub area: f64,
    /// Sounds it started.
    pub sounds: u32,
    /// Times it started or stopped music.
    pub music: u32,
    /// The pack path of the last sound it started (`sounds/chime.wav`), in
    /// this window or before, across reloads too.
    pub last_sound: Option<String>,
    /// Script errors.
    pub errors: u32,
    /// Calls that ran out of time or memory.
    pub overruns: u32,
    /// Why it stopped, once it has.
    pub disabled: Option<String>,
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The stats as the page gets them: a JSON array, one object per pack.
pub fn json(stats: &[Stat]) -> String {
    let items: Vec<String> = stats
        .iter()
        .map(|s| {
            format!(
                "{{\"pack_id\":{},\"draws\":{},\"keyed\":{},\"particles\":{},\"area\":{:.3},\"sounds\":{},\"errors\":{},\"overruns\":{},\"disabled\":{},\"music\":{},\"last_sound\":{}}}",
                json_string(&s.pack_id),
                s.draws,
                s.keyed,
                s.particles,
                if s.area.is_finite() { s.area } else { 0.0 },
                s.sounds,
                s.errors,
                s.overruns,
                s.disabled.as_deref().map_or("null".to_string(), json_string),
                s.music,
                s.last_sound.as_deref().map_or("null".to_string(), json_string),
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

type Sink = fn(&str);
static SINK: Mutex<Option<Sink>> = Mutex::new(None);

/// Where the stats go (the browser build: `globalThis.ossPreviewStats`).
pub fn set_sink(sink: Sink) {
    if let Ok(mut s) = SINK.lock() {
        *s = Some(sink);
    }
}

/// Hands the stats to the sink, if there is one.
pub fn report(json: &str) {
    let sink = SINK.lock().ok().and_then(|s| *s);
    if let Some(sink) = sink {
        sink(json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_read_by_name() {
        assert_eq!(parse("kill", ""), Ok(Fired::Kill));
        assert_eq!(parse("kill.mine", ""), Ok(Fired::KillMine));
        assert_eq!(parse("death", ""), Ok(Fired::Death));
        assert_eq!(parse("goal", "2"), Ok(Fired::Goal { freq: 2 }));
        assert_eq!(parse("goal", ""), Ok(Fired::Goal { freq: 0 }));
        assert_eq!(
            parse("flag_victory", "1 500"),
            Ok(Fired::FlagVictory {
                freq: 1,
                points: 500
            })
        );
        assert_eq!(
            parse("arena", " gg all "),
            Ok(Fired::Arena("gg all".into()))
        );
        assert!(parse("goal", "x").unwrap_err().contains("whole number"));
        assert!(
            parse("explode", "")
                .unwrap_err()
                .contains("no preview event")
        );
    }

    #[test]
    fn kills_name_the_player_the_right_way_round() {
        let me = someone(0, "Me", 0);
        match event(&Fired::KillMine, me.clone()) {
            GameEvent::Kill { killer, killed, .. } => {
                assert_eq!(killer.pid, Some(0));
                assert_eq!(killed.pid, Some(RIVAL_PID));
                assert_ne!(killed.freq, Some(0), "the rival is on another team");
            }
            other => panic!("{other:?}"),
        }
        match event(&Fired::Death, me.clone()) {
            GameEvent::Kill { killer, killed, .. } => {
                assert_eq!((killer.pid, killed.pid), (Some(RIVAL_PID), Some(0)));
            }
            other => panic!("{other:?}"),
        }
        match event(&Fired::Kill, me) {
            GameEvent::Kill { killer, killed, .. } => {
                assert_ne!(killer.pid, Some(0));
                assert_ne!(killed.pid, Some(0));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_queue_hands_out_in_order_once() {
        // The queue is global: this test is its only user in the test binary.
        push(Command::Fire(Fired::Death));
        push(Command::Pack(vec![1, 2]));
        push(Command::QuietPack(vec![3]));
        assert_eq!(
            take(),
            vec![
                Command::Fire(Fired::Death),
                Command::Pack(vec![1, 2]),
                Command::QuietPack(vec![3])
            ]
        );
        assert!(take().is_empty());
    }

    #[test]
    fn stats_are_json() {
        let s = Stat {
            pack_id: "a.\"b\"".into(),
            draws: 3,
            area: 0.25,
            disabled: Some("it used too much time".into()),
            music: 2,
            last_sound: Some("sounds/chime.wav".into()),
            ..Stat::default()
        };
        assert_eq!(
            json(&[s, Stat::default()]),
            "[{\"pack_id\":\"a.\\\"b\\\"\",\"draws\":3,\"keyed\":0,\"particles\":0,\"area\":0.250,\"sounds\":0,\"errors\":0,\"overruns\":0,\"disabled\":\"it used too much time\",\"music\":2,\"last_sound\":\"sounds/chime.wav\"},{\"pack_id\":\"\",\"draws\":0,\"keyed\":0,\"particles\":0,\"area\":0.000,\"sounds\":0,\"errors\":0,\"overruns\":0,\"disabled\":null,\"music\":0,\"last_sound\":null}]"
        );
    }
}
