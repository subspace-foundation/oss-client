#![cfg(feature = "lua")]
//! Runs the vendored `lua-sandbox` and `lua-client-api` conformance vectors
//! (see `tests/vectors/README.md`) against the sandbox.

mod look_host;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oss_sandbox::client::{
    BallSeen, ChatKind, ClientApi, ClientState, Command, FlagSeen, GameEvent, Listed, LookSource,
    PackSettings, Player, Scores, Screen, UiEvent, Walls, publish_item_column,
};
use oss_sandbox::graphics::{Motion, Style, hex_text};
use oss_sandbox::item_rows::{self, Column, Items, Rect as IRect, Row};
use oss_sandbox::store::{Saved, Store};
use oss_sandbox::widgets::{Action, Kind, Places, Widget};
use oss_sandbox::{Api, Common, DrawOp, Effect, Layer, Limits, Outcome, Release, Script, Value};
use oss_session::look;
use serde_json::{Value as Json, json};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors")
}

/// Vectors run on host time only, so the wall-clock backstop (a SHOULD
/// measured on the real clock) is off. The instruction budgets stay on.
fn limits() -> Limits {
    Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    }
}

fn to_value(j: &Json) -> Value {
    match j {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Number(n.as_f64().unwrap()),
        Json::String(s) => Value::str(s),
        Json::Array(a) => Value::Array(a.iter().map(to_value).collect()),
        Json::Object(o) => {
            if let Some(Json::String(h)) = o.get("bytes_hex") {
                return Value::String(hex_decode(h));
            }
            Value::Object(o.iter().map(|(k, v)| (k.clone(), to_value(v))).collect())
        }
    }
}

fn hex_decode(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn to_json(v: &Value) -> Json {
    match v {
        Value::Nil => Json::Null,
        Value::Bool(b) => json!(b),
        Value::Number(n) => json!(n),
        Value::String(s) => json!(String::from_utf8_lossy(s)),
        Value::Array(a) => Json::Array(a.iter().map(to_json).collect()),
        Value::Object(o) => Json::Object(o.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()),
    }
}

fn effect_json(e: &Effect) -> Json {
    match e {
        Effect::Print(s) => json!({ "print": s }),
        Effect::ChatInput(text) => json!({ "chat_input": { "text": text } }),
        Effect::Action {
            id,
            label,
            group,
            key,
        } => json!({ "action": { "id": id, "label": label, "group": group, "key": key } }),
        Effect::RemoveAction(id) => json!({ "remove_action": { "id": id } }),
        Effect::CaptureKeys { edit: false } => json!({ "capture_keys": {} }),
        Effect::CaptureKeys { edit: true } => json!({ "capture_keys": { "edit": true } }),
        Effect::ReleaseKeys => json!({ "release_keys": {} }),
        Effect::Configure { base, changes } => json!({ "configure": {
            "base": base,
            "changes": changes.iter().map(|(k, v)| (k.clone(), match v {
                Some(v) => json!(String::from_utf8_lossy(v)),
                None => Json::Null,
            })).collect::<serde_json::Map<_, _>>(),
        }}),
        Effect::Send { pack_idx, payload } => {
            json!({ "send": { "pack_idx": pack_idx, "payload_hex": hex(payload) } })
        }
        Effect::Sound {
            asset,
            volume,
            pos,
            opts,
        } => {
            let mut s = json!({ "asset": asset, "volume": volume, "x": pos.map(|p| p.0), "y": pos.map(|p| p.1) });
            if let Some(o) = opts {
                s["pitch"] = json!(o.pitch);
                s["key"] = json!(o.key);
            }
            json!({ "sound": s })
        }
        Effect::StopSound(key) => json!({ "stop_sound": { "key": key } }),
        Effect::ItemRow(r) => {
            let at = r.returned.expect("a drawn row");
            json!({ "ui": {
                "op": "item_row", "icon": r.icon, "x": at.x, "y": at.y, "w": at.w, "h": at.h,
                "count": r.count, "cooldown": r.cooldown, "id": r.id, "style": {},
            }})
        }
        Effect::Music(m) => json!({ "music": {
            "asset": m.asset, "volume": m.volume, "loop": m.looped,
            "fade": m.fade, "crossfade": m.crossfade,
        }}),
        Effect::Burst(b) => json!({ "burst": {
            "layer": b.layer.name(),
            "x": b.x, "y": b.y, "image": b.image, "count": b.count,
            "speed": [b.speed.0, b.speed.1], "angle": [b.angle.0, b.angle.1], "life": [b.life.0, b.life.1],
            "scale": [b.scale.0, b.scale.1], "alpha": [b.alpha.0, b.alpha.1],
            "color": b.color.text(), "blend": b.blend.name(), "drag": b.drag, "gravity": b.gravity,
        }}),
        Effect::Draw { op, style, .. } => {
            let mut ui = json!(match op {
                DrawOp::Panel { x, y, w, h, title } =>
                    json!({ "op": "panel", "x": x, "y": y, "w": w, "h": h, "title": title }),
                DrawOp::Text {
                    x,
                    y,
                    text,
                    color,
                    align,
                } =>
                    json!({ "op": "text", "x": x, "y": y, "text": text, "color": color.map(|c| c.name()), "align": align.map(|a| a.name()) }),
                DrawOp::Rect {
                    x,
                    y,
                    w,
                    h,
                    color,
                    fill,
                } =>
                    json!({ "op": "rect", "x": x, "y": y, "w": w, "h": h, "color": color.map(|c| c.name()), "fill": fill }),
                DrawOp::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    color,
                } =>
                    json!({ "op": "line", "x1": x1, "y1": y1, "x2": x2, "y2": y2, "color": color.map(|c| c.name()) }),
                DrawOp::Button {
                    x,
                    y,
                    w,
                    h,
                    label,
                    id,
                } =>
                    json!({ "op": "button", "x": x, "y": y, "w": w, "h": h, "label": label, "id": id }),
                DrawOp::Image { asset, x, y, w, h } =>
                    json!({ "op": "image", "asset": asset, "x": x, "y": y, "w": w, "h": h }),
                DrawOp::Widget(w) => return widget_json(w, style.as_deref()),
            });
            if let Some(st) = style {
                if let Some(c) = st.color {
                    ui["color"] = json!(hex_text(c));
                }
                ui["style"] = style_json(st);
            }
            json!({ "ui": ui })
        }
        _ => json!({ "unknown": format!("{e:?}") }),
    }
}

/// A widget's effect: its accent is the style's `color`.
fn widget_json(w: &Widget, style: Option<&Style>) -> Json {
    let mut ui = match &w.kind {
        Kind::Window {
            x,
            y,
            w: ww,
            h,
            title,
            draggable,
            closable,
            collapsible,
            collapsed,
        } => json!({ "op": "window", "x": x, "y": y, "w": ww, "h": h, "title": title,
            "draggable": draggable, "closable": closable, "collapsible": collapsible, "collapsed": collapsed }),
        Kind::Toggle {
            x, y, label, on, ..
        } => {
            json!({ "op": "toggle", "x": x, "y": y, "label": label, "on": on })
        }
        Kind::Slider {
            x,
            y,
            w: ww,
            value,
            min,
            max,
            step,
        } => {
            json!({ "op": "slider", "x": x, "y": y, "w": ww, "value": value, "min": min, "max": max, "step": step })
        }
        Kind::Input {
            x,
            y,
            w: ww,
            text,
            max,
            placeholder,
            focused,
        } => json!({ "op": "input", "x": x, "y": y, "w": ww, "text": text, "max": max,
            "placeholder": placeholder, "focused": focused }),
        Kind::List {
            x,
            y,
            w: ww,
            h,
            rows,
            selected,
        } => json!({ "op": "list", "x": x, "y": y, "w": ww, "h": h, "selected": selected,
            "items": rows.iter().map(|r| json!({ "text": r.text, "color": r.color.text(), "icon": r.icon })).collect::<Vec<_>>() }),
    };
    ui["id"] = json!(w.id);
    let mut st = style.map_or_else(|| json!({}), style_json);
    if let Some(c) = w.accent {
        st["color"] = json!(c.text());
    }
    ui["style"] = st;
    json!({ "ui": ui })
}

/// The API 2 options a draw was given, as the vectors write them.
fn style_json(s: &Style) -> Json {
    let mut o = serde_json::Map::new();
    let mut put = |k: &str, v: Option<Json>| {
        if let Some(v) = v {
            o.insert(k.into(), v);
        }
    };
    let motion = |m: &Motion| {
        let mut o = serde_json::Map::new();
        for (k, v) in [
            ("x", m.x),
            ("y", m.y),
            ("alpha", m.alpha),
            ("scale", m.scale),
            ("rotate", m.rotate),
        ] {
            if let Some(v) = v {
                o.insert(k.into(), json!(v));
            }
        }
        Json::Object(o)
    };
    put("alpha", s.alpha.map(|v| json!(v)));
    put("blend", s.blend.map(|b| json!(b.name())));
    put("rotate", s.rotate.map(|v| json!(v)));
    put("scale", s.scale.map(|v| json!(v)));
    put("pivot", s.pivot.map(|(a, b)| json!([a, b])));
    put("tint", s.tint.map(|c| json!(hex_text(c))));
    put("src", s.src.map(|r| json!(r)));
    put("font", s.font.as_ref().map(|f| json!(f)));
    put("font_advance", s.font_advance.map(|v| json!(v)));
    put("width", s.width.map(|v| json!(v)));
    put("key", s.key.as_ref().map(|k| json!(k)));
    put("ease", s.ease.map(|v| json!(v)));
    put("from", s.from.as_ref().map(motion));
    put("spin", s.spin.map(|v| json!(v)));
    put(
        "pulse",
        s.pulse.map(|p| {
            let mut o = serde_json::Map::new();
            o.insert("rate".into(), json!(p.rate));
            if let Some(a) = p.alpha {
                o.insert("alpha".into(), json!(a));
            }
            if let Some(v) = p.scale {
                o.insert("scale".into(), json!(v));
            }
            Json::Object(o)
        }),
    );
    put("follow", s.follow.map(|v| json!(v)));
    Json::Object(o)
}

fn outcome_json(o: &Outcome) -> Json {
    match &o.result {
        Ok(values) => {
            // An item row that returned nil draws nothing: it is no effect of
            // the page's.
            let drawn = o
                .effects
                .iter()
                .filter(|e| !matches!(e, Effect::ItemRow(r) if r.returned.is_none()));
            json!({ "values": values.iter().map(to_json).collect::<Vec<_>>(), "effects": drawn.map(effect_json).collect::<Vec<_>>() })
        }
        Err(f) => json!({ "error": f.class.as_str() }),
    }
}

/// JSON equality with numbers compared by value.
fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

fn player(j: &Json) -> Player {
    Player {
        pid: j["pid"].as_i64(),
        name: j["name"].as_str().map(String::from),
        ship: j["ship"].as_i64(),
        freq: j["freq"].as_i64(),
        x: j["x"].as_f64(),
        y: j["y"].as_f64(),
        vx: j["vx"].as_f64(),
        vy: j["vy"].as_f64(),
        rotation: j["rotation"].as_i64(),
        energy: j["energy"].as_i64(),
        bounty: j["bounty"].as_i64(),
        alive: j["alive"].as_bool(),
        on_screen: j["on_screen"].as_bool(),
        label: j["label"].is_object().then(|| {
            let n = |k: &str| j["label"][k].as_f64().unwrap();
            [n("x"), n("y"), n("w"), n("h")]
        }),
        flags: j["flags"].as_i64(),
    }
}

/// The host's `players`: the stat box's list.
fn listed(j: &Json) -> Vec<Listed> {
    j.as_array()
        .into_iter()
        .flatten()
        .map(|p| Listed {
            pid: p["pid"].as_i64().unwrap(),
            name: p["name"].as_str().unwrap().to_string(),
            freq: p["freq"].as_i64().unwrap(),
            kills: p["kills"].as_i64(),
            deaths: p["deaths"].as_i64(),
            points: p["points"].as_i64(),
        })
        .collect()
}

/// The host's `flags` and `balls`: what the client draws.
fn flags_seen(j: &Json) -> Vec<FlagSeen> {
    j.as_array()
        .into_iter()
        .flatten()
        .map(|f| FlagSeen {
            id: f["id"].as_i64().unwrap(),
            x: f["x"].as_f64().unwrap(),
            y: f["y"].as_f64().unwrap(),
            freq: f["freq"].as_i64(),
        })
        .collect()
}

fn balls_seen(j: &Json) -> Vec<BallSeen> {
    j.as_array()
        .into_iter()
        .flatten()
        .map(|b| BallSeen {
            id: b["id"].as_i64().unwrap(),
            x: b["x"].as_f64().unwrap(),
            y: b["y"].as_f64().unwrap(),
            carrier: b["carrier"].as_i64(),
        })
        .collect()
}

/// The host's `scores`; absent is `{ "teams": {} }`.
fn scores(j: &Json) -> Scores {
    Scores {
        teams: j["teams"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.parse().unwrap(), v.as_i64().unwrap()))
            .collect(),
        timer: j["timer"].as_f64(),
    }
}

/// The host's `store`: the pack's saved data at start.
fn store(j: &Json) -> Store {
    let mut s = Store::default();
    for (k, v) in j.as_object().into_iter().flatten() {
        let value = match v {
            Json::String(t) => Saved::Text(t.as_bytes().to_vec()),
            Json::Number(n) => Saved::Number(n.as_f64().unwrap()),
            _ => panic!("store value {v}"),
        };
        assert!(s.set(k.as_bytes(), Some(value)));
    }
    s
}

/// The host's `walls`: the listed tiles stop a ship, the rest of the map not.
fn walls(j: &Json) -> Option<Walls> {
    let tiles: BTreeSet<(u16, u16)> = j
        .as_array()?
        .iter()
        .map(|t| (t[0].as_u64().unwrap() as u16, t[1].as_u64().unwrap() as u16))
        .collect();
    Some(Walls::from_fn(|x, y| tiles.contains(&(x, y))))
}

/// Pack settings in the host's shape, or `None` for `null` or absent.
fn settings(j: &Json) -> Option<PackSettings> {
    let o = j.as_object()?;
    Some(PackSettings {
        revision: o["revision"].as_u64().unwrap() as u32,
        entries: o["entries"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().as_bytes().to_vec()))
            .collect(),
        can_configure: o["can_configure"].as_bool().unwrap(),
    })
}

/// A `commands` list, in the shape `oss.commands()` returns.
fn commands(j: &Json) -> Vec<Command> {
    let text = |c: &Json, k: &str| c[k].as_str().unwrap_or_default().to_string();
    j.as_array()
        .map(|a| {
            a.iter()
                .map(|c| Command {
                    name: text(c, "name"),
                    args: text(c, "args"),
                    summary: text(c, "summary"),
                    category: text(c, "category"),
                    help: text(c, "help"),
                    targets: c["targets"]
                        .as_array()
                        .map(|t| {
                            t.iter()
                                .filter_map(|w| w.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

thread_local! {
    /// The host's `glyph_width` for the case being run.
    static GLYPH_WIDTH: std::cell::Cell<f64> = const { std::cell::Cell::new(8.0) };
    /// The player's look overrides the test host keeps for the case being
    /// run, in `load_look`'s form of a default.
    static OVERRIDES: std::cell::RefCell<BTreeMap<String, look::Toml>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// A JSON value as manifest TOML; null fields are left out (absent).
fn toml(j: &Json) -> look::Toml {
    match j {
        Json::String(s) => look::Toml::Str(s.clone()),
        Json::Number(n) => match n.as_i64() {
            Some(i) => look::Toml::Int(i),
            None => look::Toml::Float(n.as_f64().unwrap()),
        },
        Json::Bool(b) => look::Toml::Bool(*b),
        Json::Array(a) => look::Toml::List(a.iter().map(toml).collect()),
        Json::Object(o) => look::Toml::Table(
            o.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), toml(v)))
                .collect(),
        ),
        Json::Null => look::Toml::Other,
    }
}

/// The host's `look`: the settings and variants as `load_look` gives them
/// (loaded again from a manifest of them), and the player's overrides at
/// start, which [`OVERRIDES`] then holds.
fn look_source(j: &Json) -> (LookSource, BTreeSet<String>) {
    OVERRIDES.with_borrow_mut(|o| {
        *o = j["overrides"]
            .as_object()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), toml(v))).collect())
            .unwrap_or_default()
    });
    if j.is_null() {
        return (LookSource::default(), BTreeSet::new());
    }
    let paths: BTreeSet<String> = j["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap().to_string())
        .collect();
    let list = |k: &str| match &j[k] {
        Json::Array(a) if a.is_empty() => None,
        v => Some(toml(v)),
    };
    let decl = look::LookDecl {
        variant: list("variants"),
        setting: list("settings"),
    };
    let loaded = decl.load(paths.iter().map(String::as_str));
    let source = look_host::source(loaded, |k| OVERRIDES.with_borrow(|o| o.get(k).cloned()));
    (source, paths)
}

fn client_api(host: &Json) -> ClientApi {
    GLYPH_WIDTH.set(host["glyph_width"].as_f64().unwrap_or(8.0));
    let (look, pack_paths) = look_source(&host["look"]);
    let strings = |k: &str| {
        host[k]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    ClientApi::new(ClientState {
        pack_idx: host["pack_idx"].as_u64().unwrap_or(0) as u16,
        me: if host["me"].is_object() {
            Some(player(&host["me"]))
        } else {
            None
        },
        visible_players: host["visible_players"]
            .as_array()
            .map(|a| a.iter().map(player).collect())
            .unwrap_or_default(),
        arena_name: host["arena_name"].as_str().map(String::from),
        walls: walls(&host["walls"]),
        store: store(&host["store"]),
        commands: commands(&host["commands"]),
        sounds: strings("sounds"),
        reserved_keys: strings("reserved_keys"),
        selected: host["selected"].as_i64(),
        files: host["files"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().as_bytes().to_vec()))
                    .collect()
            })
            .unwrap_or_default(),
        menu_keys_taken: strings("menu_keys_taken"),
        no_letter_menu_key: host["letter_menu_key"].as_bool() == Some(false),
        settings: settings(&host["settings"]),
        look,
        pack_paths,
        api_version: host["api_version"].as_u64().unwrap_or(1) as u8,
        images: host["images"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| {
                        let n = |i: usize| v[i].as_u64().unwrap() as u32;
                        (k.clone(), (n(0), n(1)))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        // The host's `hidden` list is what the test client knows but does
        // not show: it is never put in the state, as a client filters it out
        // before a pack can see it. The expected results check that none of
        // it appears; the client's own filter is tested in oss-client.
        players: listed(&host["players"]),
        flags: flags_seen(&host["flags"]),
        balls: balls_seen(&host["balls"]),
        scores: scores(&host["scores"]),
        game_clock: Default::default(),
        windows: Places::new(
            host["windows"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| (k.clone(), (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())))
                .collect(),
        ),
        chat_open: host["chat_open"].as_bool().unwrap_or(false),
        keys_taken: strings("keys_taken"),
        actions_elsewhere: BTreeSet::new(),
        bindings: oss_sandbox::actions::Bindings::new(
            host["action_keys"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(id, k)| (id.clone(), k.as_str().map(String::from))),
        ),
        focus_elsewhere: false,
        capture_elsewhere: false,
        hud_style: false,
    })
}

/// How a step calls into the script; only the client profile has drawing
/// contexts.
trait Runner {
    fn call_step(&mut self, name: &str, args: &[Json], now: u64) -> Outcome;
    /// The `game` step: a game event as the client's game code receives it.
    fn game_step(&mut self, kind: &str, data: &Json, now: u64) -> Outcome;
}

impl Runner for Script<Common> {
    fn call_step(&mut self, name: &str, args: &[Json], now: u64) -> Outcome {
        self.call(name, &args.iter().map(to_value).collect::<Vec<_>>(), now)
    }

    fn game_step(&mut self, kind: &str, _: &Json, _: u64) -> Outcome {
        panic!("a game step ({kind}) in the common profile");
    }
}

fn game_event(kind: &str, d: &Json) -> GameEvent {
    match kind {
        "kill" => GameEvent::Kill {
            killer: player(&d["killer"]),
            killed: player(&d["killed"]),
            bounty: d["bounty"].as_i64().unwrap(),
            flags: d["flags"].as_i64().unwrap(),
        },
        "chat" => GameEvent::Chat {
            kind: match d["kind"].as_str().unwrap() {
                "public" => ChatKind::Public,
                "team" => ChatKind::Team,
                "freq" => ChatKind::Freq,
                "arena" => ChatKind::Arena,
                "private" => ChatKind::Private,
                "remote" => ChatKind::Remote,
                "channel" => ChatKind::Channel,
                "moderator" => ChatKind::Moderator,
                k => panic!("chat kind {k:?}"),
            },
            from: d["from"].is_object().then(|| player(&d["from"])),
            text: d["text"].as_str().unwrap().to_string(),
        },
        "goal" => GameEvent::Goal {
            freq: d["freq"].as_i64().unwrap(),
            pid: d["pid"].as_i64(),
        },
        "flag_victory" => GameEvent::FlagVictory {
            freq: d["freq"].as_i64().unwrap(),
            points: d["points"].as_i64().unwrap(),
        },
        k => panic!("game event {k:?}"),
    }
}

/// The test host's item column for a HUD context (lua-client-api 0.20.0):
/// `items` (absent: a zero-height column ending at `specials_bottom`; null:
/// none), `item_frame`, and `chat` (absent: from `chat_top` to the bottom
/// right corner, when `refs` gives it). With `rows_before`.
fn item_column(ui: &Json) -> (Column, usize) {
    let n = |v: &Json| v.as_f64().unwrap();
    let frame = match ui["item_frame"].as_array() {
        Some(f) => (n(&f[0]), n(&f[1])),
        None => item_rows::DEFAULT_FRAME,
    };
    let (width, height) = (n(&ui["width"]), n(&ui["height"]));
    let refs = &ui["refs"];
    let items = match &ui["items"] {
        Json::Null if ui.get("items").is_some() => None,
        Json::Null => {
            let sb = &refs["specials_bottom"];
            let (sx, sy) = (sb[0].as_f64().unwrap_or(0.0), sb[1].as_f64().unwrap_or(0.0));
            Some(Items {
                at: IRect {
                    x: sx - frame.0,
                    y: sy,
                    w: frame.0,
                    h: 0.0,
                },
                row: false,
            })
        }
        i => Some(Items {
            at: IRect {
                x: n(&i["x"]),
                y: n(&i["y"]),
                w: n(&i["w"]),
                h: n(&i["h"]),
            },
            row: i["row"].as_bool().unwrap_or(false),
        }),
    };
    let chat = match &ui["chat"] {
        Json::Null => refs["chat_top"].as_array().map(|p| {
            let (x, y) = (n(&p[0]), n(&p[1]));
            IRect {
                x,
                y,
                w: width - x,
                h: height - y,
            }
        }),
        c => Some(IRect {
            x: n(&c["x"]),
            y: n(&c["y"]),
            w: n(&c["w"]),
            h: n(&c["h"]),
        }),
    };
    let before = ui["rows_before"].as_u64().unwrap_or(0) as usize;
    (
        Column {
            width,
            height,
            items,
            frame,
            chat,
        },
        before,
    )
}

/// The `item_rows` operation's case: `{ rows, rerun }`.
fn item_rows_op(input: &Json) -> Json {
    let (column, before) = item_column(&input["ui"]);
    let rows: Vec<Row> = input["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| Row {
            icon: r["icon"].as_str().unwrap().to_string(),
            count: r["count"].as_u64().map(|c| c as u32),
            cooldown: r["cooldown"].as_f64(),
            id: r["id"].as_str().map(String::from),
            returned: r["returned"].as_array().map(|a| {
                let n = |i: usize| a[i].as_f64().unwrap();
                IRect {
                    x: n(0),
                    y: n(1),
                    w: n(2),
                    h: n(3),
                }
            }),
        })
        .collect();
    let (placed, rerun) =
        item_rows::item_rows(&column, before, &rows, input["elapsed"].as_f64().unwrap());
    let rows: Vec<Json> = placed
        .iter()
        .map(|p| match p {
            Some(p) => json!({ "x": p.at.x, "y": p.at.y, "w": p.at.w, "h": p.at.h, "dim": p.dim, "tab": p.tab }),
            None => Json::Null,
        })
        .collect();
    json!({ "rows": rows, "rerun": rerun })
}

impl Runner for Script<ClientApi> {
    fn call_step(&mut self, name: &str, args: &[Json], now: u64) -> Outcome {
        if let Some(ui) = args.first().and_then(|a| a.get("ui")) {
            if name == "on_draw_hud" {
                let (column, before) = item_column(ui);
                publish_item_column(column, before);
            }
            let or = |k: &str, d: f64| ui[k].as_f64().unwrap_or(d);
            let screen = Screen {
                glyph_width: GLYPH_WIDTH.get(),
                camera_x: or("camera_x", 0.0),
                camera_y: or("camera_y", 0.0),
                zoom: or("zoom", 1.0),
                ..Screen::new(
                    ui["width"].as_f64().unwrap(),
                    ui["height"].as_f64().unwrap(),
                    ui["scale"].as_f64().unwrap(),
                )
            };
            let layer = match name {
                "on_draw_world" => Layer::World,
                "on_draw_under" => Layer::Under,
                _ => Layer::Hud,
            };
            return self.draw(layer, screen, now);
        }
        // A key or click handed to `on_ui_event` is the host delivering the
        // player's input (`oss.chat_input` is allowed during it).
        if name == "on_ui_event"
            && let Some(ev) = args.first()
        {
            let input = match ev["kind"].as_str() {
                Some("key") => Some(UiEvent::Key {
                    key: ev["key"].as_str().unwrap_or_default().to_string(),
                    down: ev["down"].as_bool().unwrap_or(false),
                }),
                Some("click") => Some(UiEvent::Click {
                    id: ev["id"].as_str().unwrap_or_default().to_string(),
                }),
                _ => None,
            };
            if let Some(input) = input {
                return self.ui_event(&input, now);
            }
        }
        self.call(name, &args.iter().map(to_value).collect::<Vec<_>>(), now)
    }

    fn game_step(&mut self, kind: &str, data: &Json, now: u64) -> Outcome {
        if kind == "commands" {
            // The client's list arrived: when it differs from the one the
            // pack sees, the host updates it, then tells the pack.
            let list = commands(&data["commands"]);
            let mut changed = false;
            self.api().update(|s| {
                changed = s.commands != list;
                s.commands = list;
            });
            if !changed {
                return Outcome {
                    result: Ok(Vec::new()),
                    effects: Vec::new(),
                };
            }
            return self.commands_changed(now);
        }
        if kind == "settings" {
            return self.settings_arrived(settings(&data["settings"]), now);
        }
        // The game clock (0.24.0): a HUD_STATE or HUD_TIMER arrived for a
        // game HUD pack (`pack`, "game" when absent), or the host dropped
        // what it holds. The host holds it; nothing is delivered.
        if let Some(outcome) = game_clock_step(self.api(), kind, data, now) {
            return outcome;
        }
        // Actions (0.19.0): a press, the player's rebind, and a key the
        // player gave another holder, which keeps it from then on.
        let key = data["key"].as_str();
        match kind {
            "press" => return self.press(key.unwrap(), now),
            "rebind" => return self.rebind(data["id"].as_str().unwrap(), key, now),
            "key_taken" => {
                let key = key.unwrap();
                self.api().update(|s| {
                    s.keys_taken.insert(key.to_string());
                });
                return self.key_taken(key, now);
            }
            _ => {}
        }
        if kind == "look_override" {
            let key = data["key"].as_str().unwrap().to_string();
            let value = &data["value"];
            return self.change_look(
                || {
                    OVERRIDES.with_borrow_mut(|o| match value {
                        Json::Null => o.remove(&key),
                        v => o.insert(key, toml(v)),
                    });
                },
                now,
            );
        }
        if kind == "configured" {
            return self.configured(data["status"].as_str().unwrap(), now);
        }
        if kind == "select" {
            return self.select(data["pid"].as_i64(), now);
        }
        if kind == "widget" {
            let n = |k: &str| data[k].as_f64().unwrap();
            let action = match data["action"].as_str().unwrap() {
                "switch" => Action::Switch,
                "slide" => Action::Slide(n("value")),
                "type" => Action::Type(data["text"].as_str().unwrap().to_string()),
                "enter" => Action::Enter,
                "pick" => Action::Pick(data["index"].as_i64().unwrap()),
                "drop" => Action::Drop(n("x"), n("y")),
                "close" => Action::Close,
                "collapse" => Action::Collapse,
                a => panic!("widget action {a:?}"),
            };
            return self.widget(data["id"].as_str().unwrap(), &action, now);
        }
        if kind == "focus" {
            return self.focus(data["id"].as_str(), now);
        }
        if kind == "release" {
            let reason = data["reason"]
                .as_str()
                .map_or(Some(Release::Client), Release::from_name)
                .expect("a release reason the spec names");
            return self.release_keys(reason, now);
        }
        self.game(&game_event(kind, data), now)
    }
}

fn run<A: Api>(api: A, input: &Json) -> Json
where
    Script<A>: Runner,
{
    let source = match (&input["source"], &input["source_file"]) {
        (Json::String(s), _) => s.as_bytes().to_vec(),
        (_, Json::String(f)) => std::fs::read(dir().join("fixtures").join(f)).unwrap(),
        _ => panic!("no source"),
    };
    let files: BTreeMap<String, Vec<u8>> = input["files"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().as_bytes().to_vec()))
                .collect()
        })
        .unwrap_or_default();
    let (mut script, load) = Script::load(api, &source, files, limits(), 0);
    let mut now = 0;
    let mut steps = Vec::new();
    for step in input["steps"].as_array().cloned().unwrap_or_default() {
        if let Some(t) = step["at_ms"].as_u64() {
            now = t;
        }
        let out = if let Some(name) = step["call"].as_str() {
            let args = step["args"].as_array().cloned().unwrap_or_default();
            script.call_step(name, &args, now)
        } else if let Some(t) = step["advance_to_ms"].as_u64() {
            now = t;
            script.advance_to(t)
        } else if let Some(src) = step["reload"].as_str() {
            script.reload(src.as_bytes(), now)
        } else if let Some(kind) = step["game"].as_str() {
            script.game_step(kind, &step["data"], now)
        } else {
            panic!("unknown step {step}");
        };
        steps.push(outcome_json(&out));
    }
    json!({ "load": outcome_json(&load), "steps": steps })
}

fn run_file(rel: &str) -> Vec<String> {
    let text = std::fs::read_to_string(dir().join(rel)).unwrap();
    let file: Json = serde_json::from_str(&text).unwrap();
    let mut failures = Vec::new();
    for case in file["cases"].as_array().unwrap() {
        let input = &case["input"];
        let got = match input["profile"].as_str() {
            _ if case["op"] == "item_rows" => item_rows_op(input),
            Some("common") => run(Common, input),
            Some("client") => run(client_api(&input["host"]), input),
            p => panic!("profile {p:?}"),
        };
        let want = &case["expect"]["ok"];
        if !same(&got, want) {
            let id = format!(
                "{}/{}",
                rel.trim_end_matches(".json"),
                case["id"].as_str().unwrap()
            );
            failures.push(format!("{id}\n  want {want}\n  got  {got}"));
        }
    }
    failures
}

fn check(files: &[&str]) {
    let failures: Vec<String> = files.iter().flat_map(|f| run_file(f)).collect();
    assert!(
        failures.is_empty(),
        "{} failing case(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn sandbox_globals() {
    check(&["lua-sandbox/globals.json"]);
}

#[test]
fn sandbox_language() {
    check(&["lua-sandbox/language.json"]);
}

#[test]
fn sandbox_lifecycle() {
    check(&["lua-sandbox/lifecycle.json"]);
}

#[test]
fn sandbox_limits() {
    check(&["lua-sandbox/limits.json"]);
}

#[test]
fn sandbox_require() {
    check(&["lua-sandbox/require.json"]);
}

#[test]
fn client_pack_api() {
    check(&[
        "lua-client-api/api.json",
        "lua-client-api/clarifications.json",
        "lua-client-api/drawing.json",
        "lua-client-api/example.json",
        "lua-client-api/game-events.json",
        "lua-client-api/commands.json",
        "lua-client-api/state.json",
        "lua-client-api/store.json",
        "lua-client-api/select.json",
        "lua-client-api/chat-input.json",
        "lua-client-api/menu-keys.json",
        "lua-client-api/settings.json",
        "lua-client-api/graphics-2.json",
        "lua-client-api/game-state.json",
        "lua-client-api/widgets.json",
        "lua-client-api/sound-music.json",
        "lua-client-api/follow.json",
        "lua-client-api/capture-edit.json",
        "lua-client-api/look.json",
        "lua-client-api/item-rows.json",
        "lua-client-api/actions.json",
        "lua-client-api/game-clock.json",
    ]);
}

/// The `hud_state`, `hud_timer` and `hud_drop` game steps (lua-client-api
/// 0.24.0), on what the host holds for `oss.game_clock()` and
/// `oss.arena_timers()`; `None` for any other step.
fn game_clock_step(api: &ClientApi, kind: &str, data: &Json, now: u64) -> Option<Outcome> {
    use oss_sandbox::game_hud::{ClockMsg, TimerSet};
    let pack = data["pack"].as_str().unwrap_or("game");
    let ms = |k: &str| data[k].as_u64().map(|v| v as u32);
    let flag = |k: &str| data[k].as_bool() == Some(true);
    match kind {
        "hud_state" => {
            let timer = flag("timer").then(|| ClockMsg {
                ms: ms("timer_ms").unwrap(),
                running: flag("running"),
                up: flag("up"),
            });
            api.update(|s| s.game_clock.state(pack, timer, now));
        }
        "hud_timer" => {
            let id = data["id"].as_str().unwrap();
            match data["op"].as_str() {
                Some("set") => {
                    let t = TimerSet {
                        id: id.to_string(),
                        ms: ms("ms").unwrap(),
                        total_ms: ms("total_ms").unwrap(),
                        running: flag("running"),
                        anchor: 0,
                        dx: 0,
                        dy: 0,
                        look: 0,
                        colour: [0; 3],
                        freq: data["freq"].as_u64().map(|f| f as u16),
                        label: data["label"].as_str().unwrap().to_string(),
                    };
                    api.update(|s| s.game_clock.timer_set(pack, &t, now));
                }
                Some("clear") => api.update(|s| s.game_clock.timer_clear(id)),
                op => panic!("hud_timer op {op:?}"),
            }
        }
        "hud_drop" => match data["reason"].as_str() {
            Some("arena") => api.update(|s| s.game_clock.leave_arena()),
            Some("stopped") => api.update(|s| s.game_clock.pack_stopped(pack)),
            r => panic!("hud_drop reason {r:?}"),
        },
        _ => return None,
    }
    Some(Outcome {
        result: Ok(Vec::new()),
        effects: Vec::new(),
    })
}
