//! Offline pack preview for a web page: the browser build's `start_preview`,
//! `reload_pack`, `reload_pack_quiet`, `fire`, `set_look` and `try_skin` (see
//! `web/README.md`). The page hands over a pack's zip, preview events, and
//! look values and skins to try. They wait here until the sandbox's next
//! frame takes them, and once a second the sandbox reports what its packs
//! cost.
//!
//! Nothing here is the browser's. The queue and the event names are plain Rust,
//! so they are tested natively.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use oss_sandbox::client::{ChatKind, GameEvent, Player};
use oss_session::look::{Look, read_value};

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
    /// Look values to try (`set_look`), as [`parse_look`] reads them: they
    /// replace the last ones tried.
    Look(LookValues),
    /// Skins to try (`try_skin`), as [`parse_skins`] reads them: they
    /// replace the last ones tried.
    Skins(TriedSkins),
    /// `start_preview`'s `"pair"` scene: a second ship, parked in view.
    Pair,
}

/// A preview's scene, as `start_preview` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    /// `"solo"` (or `""`): the built-in map, the player's ship alone.
    Solo,
    /// `"pair"`: the built-in map, and a second ship parked in view of the
    /// player's, on its own freq, turning slowly.
    Pair,
}

/// Reads `start_preview`'s `scene`.
pub fn parse_scene(scene: &str) -> Result<Scene, String> {
    match scene.trim() {
        "" | "solo" => Ok(Scene::Solo),
        "pair" => Ok(Scene::Pair),
        other => Err(format!(
            "no preview scene '{other}': use \"solo\" or \"pair\""
        )),
    }
}

/// One skin to try: the ship (0-7) that wears it and the `id` of one of
/// the previewed pack's `[[ship_sheet]]` tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriedSkin {
    pub ship: u8,
    pub sheet: u16,
}

/// The skins `try_skin` puts on: the player's ship's, and the second
/// ship's (the `"pair"` scene's). `None` wears none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TriedSkins {
    pub me: Option<TriedSkin>,
    pub other: Option<TriedSkin>,
}

/// Setting keys to values in an arena's `look.` text form, as `set_look`
/// gives them. `None` is a value that has no text form (a list or an
/// object), which every pack drops.
pub type LookValues = BTreeMap<String, Option<String>>;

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
/// The `"pair"` scene's second ship's pid, clear of both.
pub const PAIR_PID: i64 = 1002;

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

/// Reads `set_look(json)`: a JSON object of setting keys to values in an
/// arena's `look.` text form (`"#F5D04A;#4AA8F5"`, `"neon"`). A number is
/// taken as written and `true` or `false` as `1` or `0`; `null` leaves the
/// key out, so it falls back as an unset one does. A list or an object is
/// kept as `None`, to be dropped and reported, and so is a string with a
/// lone surrogate escape (`"\ud800"`), which is no text at all. Anything but
/// an object, or text that is not JSON, is an error.
pub fn parse_look(json: &str) -> Result<LookValues, String> {
    let mut r = JsonReader::new(json, "set_look");
    let fields = match r.value(0)? {
        Json::Object(fields) => fields,
        _ => return Err("set_look takes a JSON object of setting keys to values".into()),
    };
    r.space();
    if r.at != r.s.len() {
        return Err(format!("set_look: unexpected text at byte {}", r.at));
    }
    let mut out = LookValues::new();
    for (key, value) in fields {
        let text = match value {
            Json::Null => {
                out.remove(&key);
                continue;
            }
            Json::Text(s) | Json::Number(s) => Some(s),
            Json::Bool(b) => Some(if b { "1" } else { "0" }.to_string()),
            Json::Other | Json::Object(_) => None,
        };
        out.insert(key, text);
    }
    Ok(out)
}

/// Reads `try_skin(json)`: `{"me": {"ship": 0-7, "sheet": <id>}, "other":
/// {...}}`, either part left out (or `null`) for no skin, so `{}` takes
/// every skin off. `ship` and `sheet` are JSON whole numbers, not strings.
/// Text that is not JSON, anything but an object, a part that is not an
/// object, another part's name, or a part without a good `ship` and
/// `sheet`, is an error.
pub fn parse_skins(json: &str) -> Result<TriedSkins, String> {
    let mut r = JsonReader::new(json, "try_skin");
    let fields = match r.value(0)? {
        Json::Object(fields) => fields,
        _ => {
            return Err(
                "try_skin takes a JSON object: {\"me\": {\"ship\": 0, \"sheet\": 1}}".into(),
            );
        }
    };
    r.space();
    if r.at != r.s.len() {
        return Err(format!("try_skin: unexpected text at byte {}", r.at));
    }
    let mut out = TriedSkins::default();
    for (part, value) in fields {
        let slot = match part.as_str() {
            "me" => &mut out.me,
            "other" => &mut out.other,
            _ => {
                return Err(format!(
                    "try_skin: no part {part:?}: use \"me\" or \"other\""
                ));
            }
        };
        *slot = match value {
            Json::Null => None,
            Json::Object(fields) => Some(tried_skin(&part, &fields)?),
            _ => return Err(format!("try_skin: \"{part}\" is not an object")),
        };
    }
    Ok(out)
}

/// One part of `try_skin`'s JSON: its `ship` and `sheet`.
fn tried_skin(part: &str, fields: &[(String, Json)]) -> Result<TriedSkin, String> {
    let number = |key: &str, max: u16| {
        let text = fields
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| match v {
                Json::Number(t) => Some(t.as_str()),
                _ => None,
            });
        text.and_then(|t| t.parse::<u16>().ok())
            .filter(|&n| n <= max)
            .ok_or_else(|| format!("try_skin: \"{part}\" needs a \"{key}\" from 0 to {max}"))
    };
    Ok(TriedSkin {
        ship: number("ship", 7)? as u8,
        sheet: number("sheet", u16::MAX)?,
    })
}

/// The keys of `values` that `look` drops: not one of its settings, or not
/// a value of that setting, as a bad `look.` key of an arena is dropped.
pub fn dropped(look: &Look, values: &LookValues) -> Vec<String> {
    values
        .iter()
        .filter(|(key, text)| {
            let kept = look
                .settings
                .iter()
                .find(|s| &s.key == *key)
                .zip(text.as_deref())
                .and_then(|(s, t)| read_value(s, &look.variants, t));
            kept.is_none()
        })
        .map(|(key, _)| key.clone())
        .collect()
}

/// The `entries` of the settings a set of tried look values stands for:
/// `look.<key>` for each value with a text form.
pub fn look_entries(values: &LookValues) -> BTreeMap<String, Vec<u8>> {
    values
        .iter()
        .filter_map(|(k, v)| Some((format!("look.{k}"), v.as_ref()?.as_bytes().to_vec())))
        .collect()
}

static LOOK_REVISION: AtomicU32 = AtomicU32::new(0);

/// A revision for the next tried look's settings, each above the last.
pub fn next_revision() -> u32 {
    LOOK_REVISION.fetch_add(1, Ordering::Relaxed) + 1
}

/// One JSON value, as [`parse_look`] and [`parse_skins`] read it; nested
/// 32 deep at most.
enum Json {
    Null,
    Bool(bool),
    /// A string.
    Text(String),
    /// A number, as written.
    Number(String),
    /// A list.
    Other,
    Object(Vec<(String, Json)>),
}

struct JsonReader<'a> {
    s: &'a [u8],
    at: usize,
    /// The last string read had a lone surrogate escape, read as U+FFFD.
    lone: bool,
    /// The export reading it, for its errors.
    name: &'static str,
}

impl<'a> JsonReader<'a> {
    fn new(json: &'a str, name: &'static str) -> Self {
        Self {
            s: json.as_bytes(),
            at: 0,
            lone: false,
            name,
        }
    }

    fn space(&mut self) {
        while self.s.get(self.at).is_some_and(|c| c.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    fn bad(&self) -> String {
        format!("{}: not JSON at byte {}", self.name, self.at)
    }

    fn eat(&mut self, c: u8) -> Result<(), String> {
        self.space();
        if self.s.get(self.at) == Some(&c) {
            self.at += 1;
            Ok(())
        } else {
            Err(self.bad())
        }
    }

    fn word(&mut self, w: &str, v: Json) -> Result<Json, String> {
        if self.s[self.at..].starts_with(w.as_bytes()) {
            self.at += w.len();
            Ok(v)
        } else {
            Err(self.bad())
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > 32 {
            return Err(format!("{}: nested too deeply", self.name));
        }
        self.space();
        match self.s.get(self.at) {
            Some(b'{') => {
                self.at += 1;
                let mut fields = Vec::new();
                self.space();
                if self.s.get(self.at) == Some(&b'}') {
                    self.at += 1;
                } else {
                    loop {
                        self.space();
                        let key = self.string()?;
                        self.eat(b':')?;
                        fields.push((key, self.value(depth + 1)?));
                        self.space();
                        match self.s.get(self.at) {
                            Some(b',') => self.at += 1,
                            Some(b'}') => {
                                self.at += 1;
                                break;
                            }
                            _ => return Err(self.bad()),
                        }
                    }
                }
                Ok(Json::Object(fields))
            }
            Some(b'[') => {
                self.at += 1;
                self.space();
                if self.s.get(self.at) == Some(&b']') {
                    self.at += 1;
                    return Ok(Json::Other);
                }
                loop {
                    self.value(depth + 1)?;
                    self.space();
                    match self.s.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Json::Other);
                        }
                        _ => return Err(self.bad()),
                    }
                }
            }
            // A value with a lone surrogate is dropped, as a list is; a key
            // with one keeps U+FFFD in its place, and so names no setting.
            Some(b'"') => {
                let text = self.string()?;
                Ok(if self.lone {
                    Json::Other
                } else {
                    Json::Text(text)
                })
            }
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'n') => self.word("null", Json::Null),
            Some(c) if *c == b'-' || c.is_ascii_digit() => {
                let start = self.at;
                while self
                    .s
                    .get(self.at)
                    .is_some_and(|c| c.is_ascii_digit() || b"+-.eE".contains(c))
                {
                    self.at += 1;
                }
                let text = std::str::from_utf8(&self.s[start..self.at]).map_err(|_| self.bad())?;
                if text.parse::<f64>().is_err() {
                    return Err(self.bad());
                }
                Ok(Json::Number(text.to_string()))
            }
            _ => Err(self.bad()),
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.s.get(self.at..self.at + 4).ok_or_else(|| self.bad())?;
        let h = std::str::from_utf8(h).map_err(|_| self.bad())?;
        let n = u32::from_str_radix(h, 16).map_err(|_| self.bad())?;
        self.at += 4;
        Ok(n)
    }

    fn string(&mut self) -> Result<String, String> {
        if self.s.get(self.at) != Some(&b'"') {
            return Err(self.bad());
        }
        self.at += 1;
        self.lone = false;
        let mut out = Vec::new();
        loop {
            match *self.s.get(self.at).ok_or_else(|| self.bad())? {
                b'"' => {
                    self.at += 1;
                    return String::from_utf8(out).map_err(|_| self.bad());
                }
                b'\\' => {
                    self.at += 1;
                    let c = *self.s.get(self.at).ok_or_else(|| self.bad())?;
                    self.at += 1;
                    let ch = match c {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let mut n = self.hex4()?;
                            // A high surrogate takes a low one after it; any
                            // other escape there is read on its own.
                            if (0xD800..0xDC00).contains(&n)
                                && self.s.get(self.at..self.at + 2) == Some(b"\\u")
                            {
                                let back = self.at;
                                self.at += 2;
                                let lo = self.hex4()?;
                                if (0xDC00..0xE000).contains(&lo) {
                                    n = 0x10000 + ((n - 0xD800) << 10) + (lo - 0xDC00);
                                } else {
                                    self.at = back;
                                }
                            }
                            char::from_u32(n).unwrap_or_else(|| {
                                self.lone = true;
                                '\u{fffd}'
                            })
                        }
                        _ => return Err(self.bad()),
                    };
                    let mut buf = [0; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                c if c < 0x20 => return Err(self.bad()),
                c => {
                    out.push(c);
                    self.at += 1;
                }
            }
        }
    }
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

/// What the page gets after a `set_look`: a JSON array of `{pack_id,
/// dropped}`, one object per previewed pack, `dropped` the keys it dropped.
pub fn look_json(reports: &[(String, Vec<String>)]) -> String {
    let items: Vec<String> = reports
        .iter()
        .map(|(pack_id, dropped)| {
            let keys: Vec<String> = dropped.iter().map(|k| json_string(k)).collect();
            format!(
                "{{\"pack_id\":{},\"dropped\":[{}]}}",
                json_string(pack_id),
                keys.join(",")
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

type Sink = fn(&str);
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static LOOK_SINK: Mutex<Option<Sink>> = Mutex::new(None);

/// Where a `set_look`'s report goes (the browser build:
/// `globalThis.ossPreviewLook`).
pub fn set_look_sink(sink: Sink) {
    if let Ok(mut s) = LOOK_SINK.lock() {
        *s = Some(sink);
    }
}

/// Hands a `set_look`'s report to its sink, if there is one.
pub fn report_look(json: &str) {
    let sink = LOOK_SINK.lock().ok().and_then(|s| *s);
    if let Some(sink) = sink {
        sink(json);
    }
}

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
    fn look_values_are_read_from_a_json_object() {
        let got = parse_look(
            r##" { "team_colors": "#000000;#111111", "size": 1.5, "arrows": false,
                 "list": [1, {"a": "b"}], "obj": {"a": "b"}, "gone": null, "esc": "a\"\\\u00e9\ud83d\ude00\n" } "##,
        )
        .unwrap();
        let want: LookValues = [
            ("team_colors", Some("#000000;#111111")),
            ("size", Some("1.5")),
            ("arrows", Some("0")),
            ("list", None),
            ("obj", None),
            ("esc", Some("a\"\\\u{e9}\u{1f600}\n")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
        .collect();
        assert_eq!(got, want);
        assert_eq!(parse_look("{}"), Ok(LookValues::new()));
        // A later null takes back an earlier value.
        assert_eq!(
            parse_look(r#"{"a": "1", "a": null}"#),
            Ok(LookValues::new())
        );
        assert_eq!(
            parse_look(r#"{"t": true}"#).unwrap()["t"].as_deref(),
            Some("1")
        );
        for bad in [
            "",
            "[]",
            "\"x\"",
            "{",
            "{\"a\"}",
            "{\"a\": tru}",
            "{\"a\": 1,}",
            "{} x",
            "{\"a\": \"\u{1}\"}",
            "{\"a\": -}",
            "{\"a\": \"\\uzzzz\"}",
            "{\"a\": \"\\ud800\\uzz\"}",
        ] {
            assert!(parse_look(bad).is_err(), "{bad:?}");
        }
        // A lone surrogate drops that value, not the call: alone, before
        // another escape (read on its own), or a low one first.
        let lone = parse_look(
            r#"{"a": "\ud800", "b": "x\ud800\u0041", "c": "\udc00\ud800", "d": "ok",
                "\ud800\u0041k": "1"}"#,
        )
        .unwrap();
        assert_eq!(lone["a"], None);
        assert_eq!(lone["b"], None);
        assert_eq!(lone["c"], None);
        assert_eq!(lone["d"].as_deref(), Some("ok"));
        assert_eq!(lone["\u{fffd}Ak"].as_deref(), Some("1"), "{lone:?}");
        let deep = format!("{{\"a\":{}1{}}}", "[".repeat(40), "]".repeat(40));
        assert!(parse_look(&deep).unwrap_err().contains("deeply"));
        assert!(parse_look("[]").unwrap_err().contains("JSON object"));
    }

    /// website#606: `try_skin`'s JSON, a part for each ship.
    #[test]
    fn tried_skins_are_read_by_part() {
        let skin = |ship, sheet| Some(TriedSkin { ship, sheet });
        assert_eq!(
            parse_skins(r#"{"me": {"ship": 2, "sheet": 7}, "other": {"sheet": 65535, "ship": 7}}"#),
            Ok(TriedSkins {
                me: skin(2, 7),
                other: skin(7, 65535),
            })
        );
        assert_eq!(
            parse_skins(r#" {"other": {"ship": 0, "sheet": 1}} "#),
            Ok(TriedSkins {
                me: None,
                other: skin(0, 1),
            })
        );
        // Left out, or null: no skin; `{}` takes them all off.
        assert_eq!(parse_skins("{}"), Ok(TriedSkins::default()));
        assert_eq!(
            parse_skins(r#"{"me": null, "other": null}"#),
            Ok(TriedSkins::default())
        );
    }

    #[test]
    fn a_bad_try_skin_is_an_error() {
        for (json, error) in [
            ("", "try_skin: not JSON at byte 0"),
            ("{\"me\": ", "try_skin: not JSON at byte 7"),
            ("[]", "try_skin takes a JSON object"),
            ("{} {}", "try_skin: unexpected text at byte 3"),
            (r#"{"me": 3}"#, r#"try_skin: "me" is not an object"#),
            (r#"{"me": [1, 2]}"#, r#"try_skin: "me" is not an object"#),
            (r#"{"you": {}}"#, r#"try_skin: no part "you""#),
            (
                r#"{"me": {}}"#,
                r#"try_skin: "me" needs a "ship" from 0 to 7"#,
            ),
            (
                r#"{"me": {"ship": 8, "sheet": 1}}"#,
                r#"try_skin: "me" needs a "ship" from 0 to 7"#,
            ),
            (
                r#"{"other": {"ship": -1, "sheet": 1}}"#,
                r#"try_skin: "other" needs a "ship" from 0 to 7"#,
            ),
            (
                r#"{"me": {"ship": 1}}"#,
                r#"try_skin: "me" needs a "sheet" from 0 to 65535"#,
            ),
            (
                r#"{"me": {"ship": 1, "sheet": 1.5}}"#,
                r#"try_skin: "me" needs a "sheet" from 0 to 65535"#,
            ),
            (
                r#"{"me": {"ship": 1, "sheet": 65536}}"#,
                r#"try_skin: "me" needs a "sheet" from 0 to 65535"#,
            ),
            (
                r#"{"me": {"ship": 1, "sheet": true}}"#,
                r#"try_skin: "me" needs a "sheet" from 0 to 65535"#,
            ),
            (
                r#"{"me": {"ship": "1", "sheet": 1}}"#,
                r#"try_skin: "me" needs a "ship" from 0 to 7"#,
            ),
            (
                r#"{"me": {"ship": 1, "sheet": "1"}}"#,
                r#"try_skin: "me" needs a "sheet" from 0 to 65535"#,
            ),
        ] {
            let got = parse_skins(json).expect_err(json);
            assert!(got.starts_with(error), "{json}: {got}");
        }
    }

    #[test]
    fn scenes_are_read_by_name() {
        assert_eq!(parse_scene(""), Ok(Scene::Solo));
        assert_eq!(parse_scene(" solo "), Ok(Scene::Solo));
        assert_eq!(parse_scene("pair"), Ok(Scene::Pair));
        assert_eq!(
            parse_scene("crowd"),
            Err("no preview scene 'crowd': use \"solo\" or \"pair\"".into())
        );
    }

    #[test]
    fn a_tried_look_drops_unknown_keys_and_bad_values() {
        let decl = oss_session::look::LookDecl::parse(
            "[[setting]]\nkey = \"arrows\"\nname = \"Arrows\"\ntype = \"bool\"\ndefault = true\n",
        )
        .unwrap();
        let look = decl.load(std::iter::empty());
        let values: LookValues = [("arrows", Some("0")), ("speed", Some("3")), ("list", None)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
            .collect();
        assert_eq!(dropped(&look, &values), ["list", "speed"]);
        let one: LookValues = [("arrows".to_string(), Some("yes".to_string()))].into();
        assert_eq!(dropped(&look, &one), ["arrows"]);
        assert_eq!(
            look_entries(&values),
            BTreeMap::from([
                ("look.arrows".to_string(), b"0".to_vec()),
                ("look.speed".to_string(), b"3".to_vec()),
            ])
        );
        assert!(next_revision() < next_revision());
        assert_eq!(
            look_json(&[
                ("a.b".into(), vec!["x".into(), "y\"".into()]),
                ("c".into(), vec![])
            ]),
            r#"[{"pack_id":"a.b","dropped":["x","y\""]},{"pack_id":"c","dropped":[]}]"#
        );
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
