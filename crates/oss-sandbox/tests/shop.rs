#![cfg(feature = "lua")]
//! The `example.shop` example pack (`examples/shop`, spec page `shop`) run
//! against the client API with a pretend clock. Its decoder and its requests
//! pass the spec's vectors (`vectors/shop/`). A scripted session opens the
//! shop, buys, is refused, sells and changes ship; an ability is used and
//! cools down; every refusal the page defines is shown to the player in
//! plain words; and what a zone sends cannot stop the pack or ring its sounds.

mod look_host;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_sandbox::client::{ClientApi, ClientState, PackSettings, Player, Screen, UiEvent};
use oss_sandbox::store::{Saved, Store};
use oss_sandbox::{Color, DrawOp, Effect, Layer, Limits, Outcome, Script, Value};

const IDX: u16 = 5;

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shop")
}

/// Every file of the pack, by pack path.
fn files() -> BTreeMap<String, Vec<u8>> {
    let dir = example();
    let mut files = BTreeMap::new();
    for sub in ["scripts", "assets", "assets/icons", "sounds"] {
        for e in std::fs::read_dir(dir.join(sub)).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            files.insert(format!("{sub}/{name}"), std::fs::read(&path).unwrap());
        }
    }
    files
}

fn limits() -> Limits {
    Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    }
}

fn me(ship: i64) -> Player {
    Player {
        pid: Some(1),
        name: Some("Pilot".into()),
        ship: Some(ship),
        freq: Some(0),
        x: Some(8192.0),
        y: Some(8192.0),
        ..Player::default()
    }
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// A value from the script as JSON, numbers as floats, so that it compares
/// with the vectors' JSON (see [`floats`]). An empty table is a list.
fn json(v: &Value) -> serde_json::Value {
    match v {
        Value::Nil => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Number(n) => serde_json::json!(*n),
        Value::String(s) => serde_json::Value::String(String::from_utf8(s.clone()).unwrap()),
        Value::Array(a) => serde_json::Value::Array(a.iter().map(json).collect()),
        Value::Object(o) if o.is_empty() => serde_json::Value::Array(Vec::new()),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), json(v))).collect(),
    }
}

fn floats(v: &serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Number(n) => serde_json::json!(n.as_f64().unwrap()),
        serde_json::Value::Array(a) => serde_json::Value::Array(a.iter().map(floats).collect()),
        serde_json::Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), floats(v))).collect(),
        other => other.clone(),
    }
}

/// The pack's `wire` module behind two globals, for the vectors.
fn wire() -> Script<ClientApi> {
    let source = b"local wire = require('wire')\n\
        function decode(p) return wire.decode(p) end\n\
        function request(a, r, i, n) return wire.request(a, r, i, n) end\n";
    let wire = files()
        .into_iter()
        .filter(|(k, _)| k == "scripts/wire.lua")
        .collect();
    let api = ClientApi::new(ClientState {
        pack_idx: IDX,
        api_version: 2,
        ..ClientState::default()
    });
    let (script, load) = Script::load(api, source, wire, limits(), 0);
    assert!(load.result.is_ok(), "{load:?}");
    script
}

fn vectors_in(file: &str) -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/shop")
        .join(file);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn vectors() -> serde_json::Value {
    vectors_in("messages.json")
}

/// The cases of both message files: 0.1's, and 0.2's exp and `REWARD`.
fn all_cases() -> Vec<serde_json::Value> {
    ["messages.json", "rewards.json"]
        .iter()
        .flat_map(|f| vectors_in(f)["cases"].as_array().unwrap().clone())
        .collect()
}

/// Every decode vector through the pack's own decoder: each message it
/// accepts, field for field, and each error by name.
#[test]
fn the_decoder_passes_the_spec_vectors() {
    let mut w = wire();
    let mut n = 0;
    for case in &all_cases() {
        if case["op"] != "decode" {
            continue;
        }
        n += 1;
        let id = case["id"].as_str().unwrap();
        let payload = hex(case["input"]["payload_hex"].as_str().unwrap());
        let o = w.call("decode", &[Value::String(payload)], 0);
        let got = o.result.unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let want = &case["expect"];
        if let Some(err) = want.get("error") {
            assert_eq!(got.first(), Some(&Value::Nil), "{id}: {got:?}");
            assert_eq!(got.get(1).and_then(Value::as_str), err.as_str(), "{id}");
            continue;
        }
        let got = json(got.first().unwrap_or(&Value::Nil));
        assert_eq!(got, floats(&want["ok"]), "{id}");
    }
    assert_eq!(n, 81, "decode cases");
}

/// The requests the pack sends, against the encode vectors for the client's
/// messages. (The server's messages are the server's to encode.)
#[test]
fn the_requests_pass_the_spec_vectors() {
    let mut w = wire();
    let mut n = 0;
    for case in vectors()["cases"].as_array().unwrap() {
        let m = &case["input"]["message"];
        let msg = m["msg"].as_str().unwrap_or("");
        if case["op"] != "encode" || !["catalog_req", "buy", "sell", "use"].contains(&msg) {
            continue;
        }
        let id = case["id"].as_str().unwrap();
        let num = |k: &str| Value::Number(m[k].as_f64().unwrap_or(0.0));
        let o = w.call(
            "request",
            &[
                Value::String(msg.into()),
                num("req"),
                num("item_id"),
                num("count"),
            ],
            0,
        );
        let got = o.result.unwrap_or_else(|e| panic!("{id}: {e:?}"));
        match case["expect"].get("ok") {
            Some(ok) => {
                n += 1;
                let Some(Value::String(bytes)) = got.first() else {
                    panic!("{id}: {got:?}")
                };
                assert_eq!(*bytes, hex(ok["payload_hex"].as_str().unwrap()), "{id}");
            }
            // The pack never asks for a count of 0: it refuses to encode one.
            None => assert_eq!(got.first(), Some(&Value::Nil), "{id}: {got:?}"),
        }
    }
    assert_eq!(n, 4, "request cases");
}

// ---- the server's messages, as the spec's tables give them ----------------

struct Item {
    id: u16,
    category: u8,
    name: &'static str,
    buy: u32,
    sell: u32,
    ships: u8,
    max: u16,
    usable: bool,
    consumed: bool,
    cooldown: u32,
    props: &'static [(&'static str, i32)],
}

/// The item keys of a catalogue (shop 0.3.0), one per item; "" for none.
fn keyed(mut payload: Vec<u8>, keys: &[&str]) -> Vec<u8> {
    for k in keys {
        str8(&mut payload, k);
    }
    payload
}

fn str8(out: &mut Vec<u8>, s: &str) {
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

fn catalog(id: u32, categories: &[(u8, &str)], items: &[Item]) -> Vec<u8> {
    let mut out = vec![0x11];
    out.extend_from_slice(&id.to_le_bytes());
    out.push(categories.len() as u8);
    for (c, name) in categories {
        out.push(*c);
        str8(&mut out, name);
    }
    out.extend_from_slice(&(items.len() as u16).to_le_bytes());
    for i in items {
        out.extend_from_slice(&i.id.to_le_bytes());
        out.push(i.category);
        str8(&mut out, i.name);
        str8(&mut out, "A part for testing.");
        out.extend_from_slice(&i.buy.to_le_bytes());
        out.extend_from_slice(&i.sell.to_le_bytes());
        out.push(i.ships);
        out.extend_from_slice(&i.max.to_le_bytes());
        out.push(u8::from(i.usable) | (u8::from(i.consumed) << 1));
        out.extend_from_slice(&i.cooldown.to_le_bytes());
        out.push(i.props.len() as u8);
        for (k, d) in i.props {
            str8(&mut out, k);
            out.extend_from_slice(&d.to_le_bytes());
        }
    }
    out
}

fn inventory(money: u32, ship: u8, items: &[(u16, u16)]) -> Vec<u8> {
    let mut out = vec![0x12];
    out.extend_from_slice(&money.to_le_bytes());
    out.push(ship);
    out.extend_from_slice(&(items.len() as u16).to_le_bytes());
    for (id, n) in items {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&n.to_le_bytes());
    }
    out
}

fn result(req: u16, action: u8, status: u8, item: u16, message: &str) -> Vec<u8> {
    let mut out = vec![0x13];
    out.extend_from_slice(&req.to_le_bytes());
    out.push(action);
    out.push(status);
    out.extend_from_slice(&item.to_le_bytes());
    str8(&mut out, message);
    out
}

fn cooldown(item: u16, remaining: u32) -> Vec<u8> {
    let mut out = vec![0x14];
    out.extend_from_slice(&item.to_le_bytes());
    out.extend_from_slice(&remaining.to_le_bytes());
    out
}

/// A small catalogue: two modules for every ship, a heavy one for ship 3
/// (Leviathan) alone, and an ability with a 15 s cooldown.
fn shop_catalog() -> Vec<u8> {
    catalog(
        7,
        &[(1, "Power"), (2, "Abilities")],
        &[
            Item {
                id: 1,
                category: 1,
                name: "Capacitor Bank",
                buy: 400,
                sell: 200,
                ships: 0xff,
                max: 4,
                usable: false,
                consumed: false,
                cooldown: 0,
                props: &[("energy", 150)],
            },
            Item {
                id: 2,
                category: 1,
                name: "Fast Charger",
                buy: 500,
                sell: 0,
                ships: 0xff,
                max: 1,
                usable: false,
                consumed: false,
                cooldown: 0,
                props: &[("recharge", 120)],
            },
            Item {
                id: 3,
                category: 1,
                name: "Glass Reactor",
                buy: 1200,
                sell: 400,
                ships: 1 << 3,
                max: 1,
                usable: false,
                consumed: false,
                cooldown: 0,
                props: &[("energy", 600), ("recharge", -200)],
            },
            Item {
                id: 9,
                category: 2,
                name: "Burst Drive",
                buy: 300,
                sell: 100,
                ships: 0xff,
                max: 2,
                usable: true,
                consumed: false,
                cooldown: 1500,
                props: &[],
            },
        ],
    )
}

// ---- a session ----------------------------------------------------------------

struct Run {
    script: Script<ClientApi>,
    now: u64,
    sends: Vec<Vec<u8>>,
    sounds: Vec<String>,
    /// The text and buttons of the last HUD run.
    texts: Vec<String>,
    buttons: Vec<String>,
    /// The last HUD run's images and buttons, with where they were drawn.
    images: Vec<Drawn>,
    button_boxes: Vec<(String, [f64; 4])>,
    /// The last HUD run's texts with their alpha (`None`: not given).
    alphas: Vec<(String, Option<f64>)>,
    /// The last HUD run's texts with where they were drawn: `x, y` and the
    /// pivot's x (0 left, 0.5 centred, 1 right-aligned).
    text_boxes: Vec<(String, f64, f64, f64)>,
    /// The last HUD run's button labels, with the click each has (if any),
    /// and how many client panels (`ui.panel`) it drew.
    labels: Vec<(String, Option<String>)>,
    panels: usize,
    /// The last HUD run's client panels (`ui.panel`): `x, y, w, h`.
    panel_boxes: Vec<[f64; 4]>,
    /// Where the client's player list ends (`ui.ref("stat_box")`, its
    /// bottom right corner).
    stat_box: (f32, f32),
    /// The radar's top left corner (`ui.ref("radar")`) where the player has
    /// moved it; `None` is where the client lays it out. Its line of text
    /// (`ui.ref("radar_text")`) is 16 above it either way.
    radar: Option<(f64, f64)>,
    /// The HUD's size in HUD units, and the player's UI scale (`ui.scale`).
    screen: (f64, f64),
    ui_scale: f64,
    hud_runs: usize,
    /// The last HUD run's item rows (`ui.item_row`), in call order.
    rows: Vec<oss_sandbox::item_rows::Row>,
    /// Where the client's item column ends (`ui.ref("specials_bottom")`,
    /// its bottom right corner); `None` is where the client lays it out.
    specials_bottom: Option<(f32, f32)>,
}

/// One `ui.image` of a HUD run: the asset, `x, y, w, h`, and its `src`.
#[derive(Clone, Debug)]
struct Drawn {
    asset: String,
    at: [f64; 4],
    src: Option<[f64; 4]>,
}

impl Run {
    fn new() -> Self {
        Self::with(|_| {})
    }

    /// A run under `limits` in place of the tests' (which leave the
    /// wall-clock checks off).
    fn with_limits(limits: Limits) -> Self {
        Self::build(|_| {}, limits)
    }

    /// A run whose client state `change` adjusts first.
    fn with(change: impl FnOnce(&mut ClientState)) -> Self {
        Self::build(change, limits())
    }

    fn build(change: impl FnOnce(&mut ClientState), limits: Limits) -> Self {
        Self::build_from(change, limits, None)
    }

    /// A run of `source` in place of the pack's `scripts/main.lua`, with the
    /// pack's other files to `require`.
    fn from_source(source: &str) -> Self {
        Self::build_from(|_| {}, limits(), Some(source.as_bytes().to_vec()))
    }

    fn build_from(
        change: impl FnOnce(&mut ClientState),
        limits: Limits,
        main: Option<Vec<u8>>,
    ) -> Self {
        let files = files();
        let images = files
            .iter()
            .filter(|(p, _)| p.ends_with(".png"))
            .map(|(path, png)| {
                let n = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
                (path.clone(), (n(16), n(20)))
            })
            .collect();
        let sounds = files
            .keys()
            .filter(|p| p.ends_with(".wav"))
            .cloned()
            .collect();
        let source = main.unwrap_or_else(|| files["scripts/main.lua"].clone());
        // The pack's look, as a client gives it (`oss.look()`).
        let manifest = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shop/manifest.toml"),
        )
        .unwrap();
        let loaded = oss_session::look::LookDecl::parse(&manifest)
            .unwrap()
            .load(files.keys().map(String::as_str));
        let mut state = ClientState {
            look: look_host::source(loaded, |_| None),
            pack_paths: files.keys().cloned().collect(),
            pack_idx: IDX,
            me: Some(me(0)),
            arena_name: Some("Arena One".into()),
            api_version: 2,
            images,
            sounds,
            ..ClientState::default()
        };
        // Most tests read the modern window (its texts and pictures): the
        // player chose it, in the pack's saved data. The classic style's own
        // tests clear it.
        state
            .store
            .set(b"style", Some(Saved::Text(b"modern".to_vec())));
        change(&mut state);
        let api = ClientApi::new(state);
        let (script, load) = Script::load(api, &source, files, limits, 0);
        let mut run = Self {
            script,
            now: 0,
            sends: Vec::new(),
            sounds: Vec::new(),
            texts: Vec::new(),
            buttons: Vec::new(),
            images: Vec::new(),
            button_boxes: Vec::new(),
            alphas: Vec::new(),
            text_boxes: Vec::new(),
            labels: Vec::new(),
            panels: 0,
            panel_boxes: Vec::new(),
            // The list with one player in it, at the classic HUD's size.
            stat_box: (116.0, 33.0),
            radar: None,
            screen: (1024.0, 768.0),
            ui_scale: 1.0,
            hud_runs: 0,
            rows: Vec::new(),
            specials_bottom: None,
        };
        run.take(&load);
        run
    }

    fn take(&mut self, o: &Outcome) {
        assert!(o.result.is_ok(), "{o:?}");
        for e in &o.effects {
            match e {
                Effect::Send { pack_idx, payload } => {
                    assert_eq!(*pack_idx, IDX);
                    self.sends.push(payload.clone());
                }
                Effect::Sound { asset, .. } => self.sounds.push(asset.clone()),
                Effect::Print(p) => panic!("the pack printed {p:?}"),
                _ => {}
            }
        }
    }

    /// Runs the client for `ms` milliseconds: the timers and a HUD run every
    /// 10 ms.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            let o = self.script.tick(0.01, self.now);
            self.take(&o);
            let o = self.script.advance_to(self.now);
            self.take(&o);
            self.hud();
        }
    }

    fn hud(&mut self) {
        // Supply the client HUD places the shop reads each frame.
        let (w, h) = self.screen;
        let (left, _, bottom) = weapon_column(w, h);
        let mut refs = [(0.0, 0.0); 12];
        refs[3] = self.stat_box;
        refs[6] = ((w / 2.0).floor() as f32, 28.0);
        refs[5] = self
            .specials_bottom
            .unwrap_or((26.0, item_column_bottom(h) as f32));
        let side = (w / 24.0).floor() * 4.0;
        let (rx, ry) = self.radar.unwrap_or((w - 6.0 - side, h - 6.0 - side));
        refs[8] = (rx as f32, ry as f32);
        refs[9] = ((rx + side) as f32, (ry - 16.0) as f32);
        refs[11] = (left as f32, bottom as f32);
        oss_sandbox::client::publish_hud_refs(refs, 240.0);
        let o = self.script.draw(
            Layer::Hud,
            Screen::new(self.screen.0, self.screen.1, self.ui_scale),
            self.now,
        );
        self.take(&o);
        self.hud_runs += 1;
        self.texts.clear();
        self.buttons.clear();
        self.images.clear();
        self.button_boxes.clear();
        self.alphas.clear();
        self.text_boxes.clear();
        self.labels.clear();
        self.panels = 0;
        self.panel_boxes.clear();
        self.rows = o
            .effects
            .iter()
            .filter_map(|e| match e {
                Effect::ItemRow(row) => Some((**row).clone()),
                _ => None,
            })
            .collect();
        for e in &o.effects {
            if let Effect::Draw { op, style, .. } = e {
                match op {
                    DrawOp::Text { text, x, y, .. } => {
                        let pivot = style.as_ref().and_then(|s| s.pivot).map_or(0.0, |p| p.0);
                        self.text_boxes.push((text.clone(), *x, *y, pivot));
                        self.texts.push(text.clone());
                        self.alphas
                            .push((text.clone(), style.as_ref().and_then(|s| s.alpha)));
                    }
                    DrawOp::Button {
                        id,
                        x,
                        y,
                        w,
                        h,
                        label,
                        ..
                    } => {
                        if !label.is_empty() {
                            self.labels.push((label.clone(), id.clone()));
                        }
                        if let Some(id) = id {
                            self.buttons.push(id.clone());
                            self.button_boxes.push((id.clone(), [*x, *y, *w, *h]));
                        }
                    }
                    DrawOp::Panel { x, y, w, h, .. } => {
                        self.panels += 1;
                        self.panel_boxes.push([*x, *y, *w, *h]);
                    }
                    DrawOp::Image { asset, x, y, w, h } => self.images.push(Drawn {
                        asset: asset.clone(),
                        at: [*x, *y, w.unwrap_or(0.0), h.unwrap_or(0.0)],
                        src: style.as_ref().and_then(|s| s.src),
                    }),
                    _ => {}
                }
            }
        }
    }

    fn call(&mut self, hook: &str, args: &[Value]) {
        let o = self.script.call(hook, args, self.now);
        self.take(&o);
    }

    fn ext(&mut self, payload: &[u8]) {
        let o = self.script.ext(payload, self.now);
        self.take(&o);
        // Long messages are read in slices on timers.
        self.run(200);
    }

    /// [`Run::ext`] without the time after it: what is read in slices is
    /// still being read.
    fn ext_now(&mut self, payload: &[u8]) {
        let o = self.script.ext(payload, self.now);
        self.take(&o);
    }

    fn click(&mut self, id: &str) {
        assert!(
            self.buttons.iter().any(|b| b == id),
            "no button {id}: {:?}",
            self.buttons
        );
        let o = self
            .script
            .ui_event(&UiEvent::Click { id: id.into() }, self.now);
        self.take(&o);
        self.run(10);
    }

    /// Opens the window the way a player does: the pack's menu key (which
    /// the client's Esc menu also lists), or its Shop button where it has
    /// no key.
    fn open(&mut self) {
        if self.window() {
            return;
        }
        match self.script.api().menu_keys().first().cloned() {
            Some(k) => self.key(&k),
            None => self.click("open"),
        }
        assert!(self.window(), "{:?}", self.texts);
    }

    /// Whether the window is open, in either style.
    fn window(&self) -> bool {
        self.shows("ORBITAL EXCHANGE") || self.shows("Orbital Exchange")
    }

    /// The click of the button labelled `label`, if one is drawn.
    fn label(&self, label: &str) -> Option<Option<String>> {
        self.labels
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, id)| id.clone())
    }

    /// Uses ability `id` the way a player does: opens the market, picks
    /// its category and the item, and clicks Use on its detail panel.
    fn use_item(&mut self, id: u16) {
        self.open();
        self.click("category:2");
        self.click("select:1");
        self.click(&format!("use:{id}"));
    }

    /// Whether the window's line of this visit's earnings reads `amount`
    /// ("+50"): the HUD shows only the credits, so this opens the window
    /// and closes it again if it was closed.
    fn visit(&mut self, amount: &str) -> bool {
        let was_open = self.window();
        self.open();
        let ok = self.shows(&format!("This visit {amount} cr"));
        if !was_open {
            self.click("close");
        }
        ok
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.contains(text))
    }

    fn key(&mut self, key: &str) {
        let o = self.script.ui_event(
            &UiEvent::Key {
                key: key.into(),
                down: true,
            },
            self.now,
        );
        self.take(&o);
        self.run(10);
    }

    fn sent(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.sends)
    }
}

fn buy(req: u16, item: u16) -> Vec<u8> {
    let mut out = vec![0x02];
    out.extend_from_slice(&req.to_le_bytes());
    out.extend_from_slice(&item.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out
}

/// A pack in an arena with the shop: the zone sends the catalogue and the
/// inventory on entry, unasked, and the pack shows the player's money.
fn in_shop() -> Run {
    in_shop_at((1024.0, 768.0))
}

/// The open window's bounds, `x0, y0, x1, y1`: every panel, picture and
/// button the last HUD run drew after opening, less the HUD's own (the
/// credits line and the item column, drawn closed too).
fn window_bounds(r: &mut Run) -> [f64; 4] {
    r.run(10);
    let closed_images = r.images.len();
    let closed_buttons = r.button_boxes.len();
    let closed_panels = r.panel_boxes.len();
    r.open();
    r.run(10);
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut take = |[x, y, w, h]: [f64; 4]| {
        b = [b[0].min(x), b[1].min(y), b[2].max(x + w), b[3].max(y + h)];
    };
    for d in r.images.iter().skip(closed_images) {
        take(d.at);
    }
    for (_, at) in r.button_boxes.iter().skip(closed_buttons) {
        take(*at);
    }
    for at in r.panel_boxes.iter().skip(closed_panels) {
        take(*at);
    }
    b
}

/// #704: in both styles, with the catalogue in and without it, the window
/// lies wholly on screen at 640x480 and 800x600, above the chat and the
/// radar's line of text and between the HUD's side columns, with the player
/// list ending after one player (33), about six (100), about eight (130) and
/// past a quarter of the screen (160). Where it reaches the list sideways it
/// is below the list too, wherever that leaves room: the modern window
/// scales down to fit; the classic window, a fixed 290 high, covers the
/// list's bottom where the room between the list and the radar is shorter
/// than that.
#[test]
fn the_window_lies_on_screen_below_the_player_list() {
    for style in ["classic", "modern"] {
        for screen in [(640.0, 480.0), (800.0, 600.0)] {
            for (catalogue, list) in [false, true]
                .into_iter()
                .flat_map(|c| [(c, 33.0), (c, 100.0), (c, 130.0), (c, 160.0)])
            {
                let mut r = Run::with(move |s| {
                    s.store
                        .set(b"style", Some(Saved::Text(style.as_bytes().to_vec())));
                });
                r.screen = screen;
                r.stat_box = (116.0, list);
                r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
                if catalogue {
                    r.ext(&shop_catalog());
                    r.ext(&inventory(1000, 0, &[]));
                }
                r.run(100);
                let [x0, y0, x1, y1] = window_bounds(&mut r);
                let list = f64::from(list);
                let what = format!("{style} at {screen:?}, catalogue {catalogue}, list to {list}");
                let (w, h) = screen;
                let (columns_left, _, _) = weapon_column(w, h);
                assert!(x0 < x1 && y0 < y1, "{what}: nothing drawn");
                assert!(
                    x0 >= 26.0 && x1 <= columns_left,
                    "{what}: {x0}..{x1} across, between the columns at 26 and {columns_left}"
                );
                assert!(y0 >= 6.0 && y1 <= h - 72.0, "{what}: {y0}..{y1} down");
                let (radar_text, _) = radar_text_top(w, h);
                assert!(
                    y1 <= radar_text - 4.0,
                    "{what}: {y1} down, the radar's text at {radar_text}"
                );
                let room = radar_text - 4.0 - (list + 4.0);
                // Below the list where the window reaches it sideways (the
                // list is 116 wide) and there is room for that.
                if list < h / 4.0 && x0 < 116.0 && (style == "modern" || room >= 290.0) {
                    assert!(y0 > list, "{what}: {y0} down, the list ending at {list}");
                }
            }
        }
    }
}

/// #704: a radar the player has moved up the screen, to the top right or
/// the middle of the right edge, doesn't squeeze the window or hide it: it
/// is drawn as it is with no radar below it (the chat alone bounding it).
#[test]
fn a_radar_moved_up_the_screen_leaves_the_window_as_it_is() {
    for style in ["classic", "modern"] {
        for screen in [(640.0, 480.0), (800.0, 600.0)] {
            for list in [33.0, 100.0] {
                let bounds = |radar: Option<(f64, f64)>| {
                    let mut r = Run::with(move |s| {
                        s.store
                            .set(b"style", Some(Saved::Text(style.as_bytes().to_vec())));
                    });
                    r.screen = screen;
                    r.stat_box = (116.0, list);
                    r.radar = radar;
                    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
                    r.run(100);
                    window_bounds(&mut r)
                };
                let (w, h) = screen;
                let side = (w / 24.0).floor() * 4.0;
                // No radar below the window: off the bottom of the screen.
                let usual = bounds(Some((w - 6.0 - side, h + 100.0)));
                for (name, at) in [
                    ("top right", (w - 6.0 - side, 6.0)),
                    ("middle right", (w - 6.0 - side, (h - side) / 2.0)),
                ] {
                    let moved = bounds(Some(at));
                    assert_eq!(
                        moved, usual,
                        "{style} at {screen:?}, list to {list}, the radar at the {name}"
                    );
                }
            }
        }
    }
}

/// A shop session in `style` on a HUD `screen` units large, whose client
/// gives `ui.slot("stat_box")` as `list` (`x, y, w, h`; `None` is hidden)
/// where `list_slot` is set, and otherwise only `ui.ref("stat_box")` at
/// `stat_box`; the window's bounds when opened.
fn bounds_with_list(
    style: &'static str,
    screen: (f64, f64),
    stat_box: (f32, f32),
    list_slot: Option<Option<[f64; 4]>>,
) -> [f64; 4] {
    let main = String::from_utf8(files()["scripts/main.lua"].clone()).unwrap();
    let source = match list_slot {
        None => main,
        Some(slot) => {
            let answer = match slot {
                Some([x, y, w, h]) => {
                    format!("{{ x = {x}, y = {y}, w = {w}, h = {h}, shown = true, by = 'player' }}")
                }
                None => "{ x = 0, y = 0, w = 116, h = 33, shown = false, by = 'player' }".into(),
            };
            main + &format!(
                "\nlocal draw_hud = on_draw_hud\n\
                 function on_draw_hud(ui)\n\
                   local moved = {{}}\n\
                   for k, v in pairs(ui) do moved[k] = v end\n\
                   moved.slot = function(name)\n\
                     if name == 'stat_box' then return {answer} end\n\
                     return nil\n\
                   end\n\
                   draw_hud(moved)\n\
                 end\n"
            )
        }
    };
    let mut r = Run::build_from(
        move |s| {
            s.store
                .set(b"style", Some(Saved::Text(style.as_bytes().to_vec())));
        },
        limits(),
        Some(source.into_bytes()),
    );
    r.screen = screen;
    r.stat_box = stat_box;
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    r.run(100);
    window_bounds(&mut r)
}

/// #708's review: at 1024x768 and 1920x1080 the window doesn't reach the
/// player list, so a long list (past a quarter of the screen) leaves it
/// where it is with one player, in both styles.
#[test]
fn a_long_list_the_window_does_not_reach_leaves_it_as_it_is() {
    for style in ["classic", "modern"] {
        for screen in [(1024.0, 768.0), (1920.0, 1080.0)] {
            let one = bounds_with_list(style, screen, (116.0, 33.0), None);
            for list in [33.0, 240.0, 400.0] {
                assert_eq!(
                    bounds_with_list(style, screen, (116.0, list), None),
                    one,
                    "{style} at {screen:?}, the list ending at {list}"
                );
            }
        }
    }
}

/// #708's review: a player list moved down the screen (into the lower
/// half, or starting below the quarter line the window's top stops at, so
/// the window couldn't clear it anyway), or hidden, leaves the window as it
/// is with no list above it; one at its home that the window reaches still
/// moves it down.
#[test]
fn a_list_moved_down_or_hidden_leaves_the_window_as_it_is() {
    for style in ["classic", "modern"] {
        for screen in [(640.0, 480.0), (800.0, 600.0)] {
            let (w, h) = screen;
            let clear =
                bounds_with_list(style, screen, (0.0, 0.0), Some(Some([0.0, 0.0, 0.0, 0.0])));
            let hidden = bounds_with_list(style, screen, (116.0, 100.0), Some(None));
            assert_eq!(hidden, clear, "{style} at {screen:?}: a hidden list");
            let down = bounds_with_list(
                style,
                screen,
                (116.0, h as f32 - 80.0),
                Some(Some([0.0, h / 2.0 + 10.0, 116.0, 100.0])),
            );
            assert_eq!(
                down, clear,
                "{style} at {screen:?}: the list in the lower half"
            );
            let middle = bounds_with_list(
                style,
                screen,
                (116.0, (h / 4.0 + 43.0) as f32),
                Some(Some([0.0, h / 4.0 + 10.0, 116.0, 33.0])),
            );
            assert_eq!(
                middle, clear,
                "{style} at {screen:?}: the list starting below the quarter line"
            );
            let right = bounds_with_list(
                style,
                screen,
                (w as f32, 100.0),
                Some(Some([w - 20.0, 0.0, 20.0, 100.0])),
            );
            // A list at the far right edge, which neither window reaches.
            assert_eq!(
                right, clear,
                "{style} at {screen:?}: the list beyond the window"
            );
            let home = bounds_with_list(
                style,
                screen,
                (116.0, 100.0),
                Some(Some([0.0, 0.0, 116.0, 100.0])),
            );
            // Below it, where there is room: always for the modern window; the
            // classic one, a fixed 290 high, covers the list at 640x480.
            if style == "modern" || h >= 600.0 {
                assert!(
                    home[1] > 100.0,
                    "{style} at {screen:?}: below the list at home, {home:?}"
                );
            }
        }
    }
}

/// [`in_shop`] on a HUD `screen` units large.
fn in_shop_at(screen: (f64, f64)) -> Run {
    let mut r = Run::new();
    r.screen = screen;
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    assert!(r.sent().is_empty(), "the zone sends the catalogue on entry");
    r.ext(&shop_catalog());
    r.ext(&inventory(1000, 0, &[]));
    r.run(100);
    assert!(r.shows("1,000"), "{:?}", r.texts);
    r
}

/// Open, buy, a refused buy, sell and a ship change: what the pack sends and
/// what the player reads. (The ability has its own test, below.)
#[test]
fn a_session_buys_is_refused_sells_and_changes_ship() {
    let mut r = in_shop();
    r.open();
    assert!(r.shows("ORBITAL EXCHANGE"));
    assert!(
        r.shows("Capacitor Bank") && r.shows("Fast Charger"),
        "{:?}",
        r.texts
    );

    // Buy: BUY, then the answer and the new inventory.
    r.click("buy:1");
    assert_eq!(r.sent(), [buy(1, 1)]);
    assert!(r.shows("Awaiting exchange reply"));
    r.ext(&result(
        1,
        1,
        0,
        1,
        "Bought 1 x Capacitor Bank for 400. You have 600.",
    ));
    r.ext(&inventory(600, 0, &[(1, 1)]));
    assert!(r.shows("Confirmed"), "{:?}", r.texts);
    assert!(r.shows("Bought 1 x Capacitor Bank"));
    assert!(r.shows("600"));
    assert!(r.shows("1 / 4 held"));
    assert_eq!(r.sounds.pop().as_deref(), Some("sounds/buy.wav"));

    // A refused buy: the reason and the server's sentence.
    r.click("select:3");
    r.click("buy:3");
    assert_eq!(r.sent(), [buy(2, 3)]);
    r.ext(&result(2, 1, 3, 3, "Your ship cannot carry Glass Reactor."));
    assert!(r.shows("Current hull is ineligible"), "{:?}", r.texts);
    assert!(r.shows("Your ship cannot carry Glass Reactor."));
    assert_eq!(r.sounds.pop().as_deref(), Some("sounds/refuse.wav"));

    // Sell.
    r.click("select:1");
    r.click("sell:1");
    let mut sell = buy(3, 1);
    sell[0] = 0x03;
    assert_eq!(r.sent(), [sell]);
    r.ext(&result(
        3,
        2,
        0,
        1,
        "Sold 1 x Capacitor Bank for 200. You have 800.",
    ));
    r.ext(&inventory(800, 0, &[]));
    assert!(r.shows("Sold 1 x Capacitor Bank"));
    assert_eq!(r.sounds.pop().as_deref(), Some("sounds/sell.wav"));

    // A ship change: the server sends the new hull's inventory.
    r.script.api().update(|s| s.me = Some(me(3)));
    r.ext(&inventory(800, 3, &[(3, 1)]));
    assert!(r.shows("Leviathan"), "{:?}", r.texts);
    r.click("hangar");
    assert!(r.shows("Active hull"));
    assert!(r.shows("Glass Reactor"));
    assert!(r.shows("energy") && r.shows("+600"), "{:?}", r.texts);
}

/// Every status the page defines, and one it doesn't, reads plainly in the
/// window, with the server's sentence under it; the refusal also shows
/// with the window closed.
#[test]
fn every_refusal_is_shown_plainly() {
    let reasons = [
        (1, "Item no longer in catalogue"),
        (2, "Trade unavailable for this item"),
        (3, "Current hull is ineligible"),
        (4, "Trade outside the store area"),
        (5, "Hull limit reached"),
        (6, "Insufficient credits"),
        (7, "Item missing from current hull"),
        (8, "Item cannot be activated"),
        (9, "Ability is cooling down"),
        (10, "Exchange busy. Try again shortly."),
        (11, "Request refused"),
        (99, "Request refused"),
    ];
    let mut r = in_shop();
    r.open();
    for (n, (status, text)) in reasons.iter().enumerate() {
        let req = n as u16 + 1;
        r.click("buy:1");
        assert_eq!(r.sent(), [buy(req, 1)]);
        let why = format!("Reason {status}.");
        r.ext(&result(req, 1, *status, 1, &why));
        assert!(r.shows(text), "status {status}: {:?}", r.texts);
        assert!(r.shows(&why), "status {status}: {:?}", r.texts);
        assert_eq!(r.sounds.pop().as_deref(), Some("sounds/refuse.wav"));
    }
    r.click("close");
    assert!(
        r.shows("Request refused") && r.shows("Reason 99."),
        "{:?}",
        r.texts
    );
}

/// No answer within 4 s: the pack says so and takes requests again; an
/// answer to another request is not taken for it.
#[test]
fn a_lost_reply_is_reported() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    r.sent();
    r.ext(&result(77, 1, 0, 1, "Not yours."));
    assert!(r.shows("Awaiting exchange reply"));
    r.run(4000);
    assert!(r.shows("No exchange reply"), "{:?}", r.texts);
    r.click("buy:1");
    assert_eq!(r.sent(), [buy(2, 1)]);
}

/// An ability: Use on its detail panel in the market sends USE; the button
/// counts the cooldown down, the chime says when it is ready again, and the
/// zone's refusal while it cools down is shown. Without the ability held
/// there is no Use to click. On the HUD, abilities are the client's own item
/// rows (below), so it draws no bar of its own.
#[test]
fn an_ability_is_used_and_cools_down() {
    let mut r = in_shop();
    r.open();
    r.click("category:2");
    assert!(r.shows("Burst Drive") && r.shows("Use"), "{:?}", r.texts);
    assert!(
        !r.buttons.iter().any(|b| b == "use:9"),
        "not held: {:?}",
        r.buttons
    );
    r.click("close");
    r.ext(&inventory(1000, 0, &[(9, 1)]));
    r.run(100);
    assert!(
        !r.shows("Burst Drive") && !r.shows("ABILITIES"),
        "{:?}",
        r.texts
    );
    assert!(r.images.is_empty() && r.buttons.is_empty());
    r.use_item(9);
    assert_eq!(r.sent(), [vec![0x04, 1, 0, 9, 0]]);
    r.ext(&result(1, 3, 0, 9, "Used Burst Drive."));
    assert!(r.shows("Used Burst Drive."), "{:?}", r.texts);
    r.ext(&cooldown(9, 1500));
    assert!(r.shows("Use  15s"), "{:?}", r.texts);
    r.run(5000);
    assert!(r.shows("Use  10s"), "{:?}", r.texts);
    assert!(!r.sounds.iter().any(|s| s == "sounds/ready.wav"));
    r.run(10_000);
    assert!(r.sounds.iter().any(|s| s == "sounds/ready.wav"));
    assert!(!r.shows("Use  "), "{:?}", r.texts);
    // Used again while cooling down, the server refuses.
    r.ext(&cooldown(9, 1500));
    r.click("use:9");
    r.sent();
    r.ext(&result(2, 3, 9, 9, "Burst Drive is not ready yet."));
    assert!(r.shows("Ability is cooling down"), "{:?}", r.texts);
}

/// The held abilities are item rows (lua-client-api 0.20.0), one each, in
/// the client's item column: the item's own icon (or the pack's ability
/// badge for an item with no picture), its count, its cooldown in seconds
/// while it cools down, and a click that uses it, as the window's Use does.
#[test]
fn abilities_are_item_rows_that_count_cool_down_and_use() {
    let mut r = in_shop();
    assert!(r.rows.is_empty(), "none held: {:?}", r.rows);
    r.ext(&inventory(1000, 0, &[(9, 2)]));
    r.run(100);
    assert_eq!(r.rows.len(), 1, "{:?}", r.rows);
    let row = &r.rows[0];
    assert_eq!(row.icon, "assets/icons/ability.png", "no key, no picture");
    assert_eq!(
        (row.count, row.cooldown, row.id.as_deref()),
        (Some(2), None, Some("use:9"))
    );
    let o = r
        .script
        .ui_event(&UiEvent::Click { id: "use:9".into() }, r.now);
    r.take(&o);
    assert_eq!(r.sent(), [vec![0x04, 1, 0, 9, 0]], "a click uses it");
    r.ext(&result(1, 3, 0, 9, "Used Burst Drive."));
    r.ext(&cooldown(9, 1500));
    let left = r.rows[0].cooldown.expect("cooling down");
    assert!((13.0..=15.0).contains(&left), "{left}");
    assert_eq!(r.rows[0].count, Some(2), "the count stays");
    r.run(5000);
    let later = r.rows[0].cooldown.expect("still cooling down");
    assert!((left - later - 5.0).abs() < 0.5, "{left} then {later}");
    r.run(10_000);
    assert_eq!(r.rows[0].cooldown, None, "ready");
    // An item with a key has its own icon, the same picture as in the
    // window.
    let keyed = catalog_keyed();
    r.ext(&keyed);
    r.ext(&inventory(1000, 0, &[(9, 1)]));
    r.run(100);
    assert_eq!(r.rows.len(), 1, "{:?}", r.rows);
    assert_eq!(r.rows[0].icon, "assets/icons/repel.png");
    assert!(
        files().contains_key("assets/icons/repel.png"),
        "the pack carries it"
    );
}

/// The bottom of the client's item column on a HUD `h` high, as the client
/// lays it out (`icons_top` in its game/hud.rs): seven rows of 25 from its
/// top, at the left edge.
fn item_column_bottom(h: f64) -> f64 {
    (h * 0.57 + 1.0 - 100.0).floor() - 20.0 + 7.0 * 25.0
}

/// On a client without item rows, the abilities are a look-alike in the same
/// place: under the client's item column (`ui.ref("specials_bottom")`), and
/// following it when it moves, each with its count, then its seconds left,
/// and a click that uses it.
#[test]
fn without_item_rows_the_abilities_are_a_look_alike_under_the_item_column() {
    let main = String::from_utf8(files()["scripts/main.lua"].clone()).unwrap();
    // A client older than 0.20.0: the HUD context has no `item_row`.
    let older = main
        + "\nlocal draw_hud = on_draw_hud\n\
           function on_draw_hud(ui)\n\
             local old = {}\n\
             for k, v in pairs(ui) do old[k] = v end\n\
             old.item_row = nil\n\
             draw_hud(old)\n\
           end\n";
    let mut r = Run::from_source(&older);
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    r.ext(&shop_catalog());
    r.ext(&inventory(1000, 0, &[(9, 2)]));
    r.run(100);
    assert!(r.rows.is_empty(), "{:?}", r.rows);
    let (x, y) = (0.0, item_column_bottom(r.screen.1));
    let boxes: Vec<_> = r
        .button_boxes
        .iter()
        .filter(|(id, _)| id == "use:9")
        .collect();
    assert_eq!(boxes.len(), 1, "{:?}", r.button_boxes);
    assert_eq!(boxes[0].1, [x, y, 26.0, 24.0]);
    // The player moves the column: the rows go with it.
    r.specials_bottom = Some((300.0, 200.0));
    r.run(10);
    let moved: Vec<_> = r
        .button_boxes
        .iter()
        .filter(|(id, _)| id == "use:9")
        .collect();
    assert_eq!(moved[0].1, [274.0, 200.0, 26.0, 24.0]);
    r.specials_bottom = None;
    r.run(10);
    assert!(
        r.text_boxes
            .iter()
            .any(|(t, tx, ty, _)| t == "2" && *tx == x + 28.0 && *ty == y + 6.0),
        "{:?}",
        r.text_boxes
    );
    r.click("use:9");
    assert_eq!(r.sent(), [vec![0x04, 1, 0, 9, 0]], "a click uses it");
    r.ext(&result(1, 3, 0, 9, "Used Burst Drive."));
    r.ext(&cooldown(9, 1500));
    assert!(
        r.texts.iter().any(|t| t == "15" || t == "14"),
        "{:?}",
        r.texts
    );
    // Dead or spectating, the client draws no item column: nor does the
    // look-alike.
    let held = |r: &Run| r.button_boxes.iter().any(|(id, _)| id == "use:9");
    r.script.api().update(|s| {
        s.me = Some(Player {
            alive: Some(false),
            ..me(0)
        })
    });
    r.run(10);
    assert!(!held(&r), "dead: {:?}", r.button_boxes);
    r.script.api().update(|s| s.me = Some(me(8)));
    r.run(10);
    assert!(!held(&r), "spectating: {:?}", r.button_boxes);
    r.script.api().update(|s| s.me = Some(me(0)));
    r.run(10);
    assert!(held(&r), "back in a ship: {:?}", r.button_boxes);
}

/// [`shop_catalog`]'s ability with the item key `repel`, one the pack has a
/// picture for.
fn catalog_keyed() -> Vec<u8> {
    keyed(shop_catalog_id(8), &["", "", "", "repel"])
}

/// The sample catalogue on the server has no abilities: the HUD is the
/// credits line alone, as with them.
#[test]
fn no_ability_bar_without_abilities() {
    let mut r = Run::new();
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    // A catalogue like the server's sample one: no item is usable.
    let plain = catalog(
        8,
        &[(1, "Power")],
        &[Item {
            id: 1,
            category: 1,
            name: "Capacitor Bank",
            buy: 400,
            sell: 200,
            ships: 0xff,
            max: 4,
            usable: false,
            consumed: false,
            cooldown: 0,
            props: &[("energy", 150)],
        }],
    );
    r.ext(&plain);
    r.ext(&inventory(1000, 0, &[]));
    r.run(100);
    assert_eq!(r.texts, ["1,000 cr"]);
}

/// Malformed or unknown `DATA` is ignored without an error, and a request
/// from the server's side is not acted on.
#[test]
fn bad_data_is_ignored() {
    let mut r = in_shop();
    for p in [
        &[][..],
        &[0x13, 1],
        &[0x12, 0, 0, 0, 0, 9, 0, 0],
        &[0x02, 1, 0, 1, 0, 1, 0],
        &[0x7f],
    ] {
        r.ext(p);
    }
    assert!(r.shows("1,000"));
    assert!(r.sent().is_empty());
}

/// One key, F9, opens and closes the window. F8 and F10, which other packs
/// hold, are not bound, so they never buy or sell: trading is a click.
#[test]
fn only_the_open_key_is_bound() {
    let mut r = in_shop();
    assert!(r.script.api().bound_keys().is_empty());
    assert_eq!(r.script.api().menu_keys(), ["X"]);
    // The key is the way in (the client lists it in its Esc menu): no
    // Shop button on the HUD.
    assert!(r.buttons.is_empty(), "{:?}", r.buttons);
    r.key("X");
    assert!(r.shows("ORBITAL EXCHANGE"));
    for k in ["F8", "F9", "F10", "F6"] {
        r.key(k);
    }
    assert!(r.sent().is_empty());
    assert!(r.shows("ORBITAL EXCHANGE"));
    r.click("hangar");
    assert!(r.shows("CARRIED MODULES"), "{:?}", r.texts);
    r.click("shop");
    r.click("buy:1");
    assert_eq!(r.sent(), [buy(1, 1)]);
    r.key("X");
    assert!(!r.shows("ORBITAL EXCHANGE"));
}

/// When another pack holds `X`, the shop takes the next free letter of
/// its own (never F8 to F10, which other packs share). Only with none free
/// does the HUD show a Shop button, and that opens it.
#[test]
fn without_its_letter_the_next_or_a_button_is_the_way_in() {
    let enter = |r: &mut Run| {
        r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
        r.ext(&shop_catalog());
        r.ext(&inventory(1000, 0, &[]));
    };
    let mut r = Run::with(|s| {
        s.menu_keys_taken.insert("X".into());
    });
    enter(&mut r);
    assert_eq!(r.script.api().menu_keys(), ["O"]);
    assert!(r.buttons.is_empty(), "{:?}", r.buttons);
    r.key("O");
    assert!(r.shows("ORBITAL EXCHANGE"));

    let mut r = Run::with(|s| {
        for k in ["X", "O", "K", "J"] {
            s.menu_keys_taken.insert(k.into());
        }
    });
    enter(&mut r);
    assert!(r.script.api().bound_keys().is_empty());
    assert!(r.script.api().menu_keys().is_empty());
    assert_eq!(r.buttons, ["open"]);
    r.click("open");
    assert!(r.shows("ORBITAL EXCHANGE"));
}

/// Leaving the arena forgets the zone's catalogue, money and a request in
/// flight; the next arena's messages start it afresh, without a request.
#[test]
fn an_arena_change_starts_afresh() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    assert_eq!(r.sent(), [buy(1, 1)]);
    r.call("on_arena_leave", &[]);
    r.call("on_arena_enter", &[Value::String(b"Arena Two".to_vec())]);
    r.run(100);
    assert!(r.sent().is_empty());
    assert!(!r.shows("1,000") && r.shows("---"), "{:?}", r.texts);
    assert!(!r.shows("ORBITAL EXCHANGE"));
    r.ext(&shop_catalog());
    r.ext(&inventory(250, 0, &[]));
    assert!(r.shows("250"), "{:?}", r.texts);
    r.open();
    assert!(!r.shows("Awaiting exchange reply"));
    r.click("buy:1");
    assert_eq!(r.sent(), [buy(2, 1)]);
}

/// With no catalogue, opening the window asks for one; asking again within
/// 10 s sends nothing but tells the player it was asked.
#[test]
fn a_missing_catalogue_is_asked_for_and_the_button_answers() {
    let mut r = Run::new();
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    r.run(100);
    assert!(r.sent().is_empty());
    r.open();
    assert_eq!(r.sent(), [vec![0x01]], "CATALOG_REQ");
    r.click("refresh");
    assert!(r.sent().is_empty());
    assert!(r.shows("Catalogue requested"), "{:?}", r.texts);
    r.run(10_000);
    r.click("refresh");
    assert_eq!(r.sent(), [vec![0x01]]);
}

/// Only an ability of the catalogue that this hull holds rings the ready
/// sound when its cooldown ends; a zone naming other items rings nothing.
#[test]
fn only_a_held_ability_chimes() {
    let mut r = in_shop();
    let ready = |r: &Run| r.sounds.iter().filter(|s| *s == "sounds/ready.wav").count();
    // Not in the catalogue, not usable, and usable but not held.
    for id in [42, 1, 9] {
        for _ in 0..20 {
            r.ext(&cooldown(id, 500));
            r.ext(&cooldown(id, 0));
        }
    }
    assert_eq!(ready(&r), 0);
    r.ext(&inventory(1000, 0, &[(9, 1)]));
    r.run(200);
    r.ext(&cooldown(9, 500));
    r.ext(&cooldown(9, 0));
    assert_eq!(ready(&r), 1);
}

/// A catalogue change starts the detail panel at its first modifier.
#[test]
fn a_new_catalogue_starts_at_the_first_modifier() {
    let mut r = in_shop();
    r.open();
    r.click("select:3");
    r.click("prop:2");
    assert!(r.shows("recharge"), "{:?}", r.texts);
    let mut other = shop_catalog();
    other[1] = 8;
    r.ext(&other);
    r.run(200);
    assert!(r.shows("energy  +150"), "{:?}", r.texts);
}

/// A catalogue of `n` items, each with one modifier.
fn big_catalog(n: u16) -> Vec<u8> {
    let items: Vec<Item> = (1..=n)
        .map(|id| Item {
            id,
            category: 1,
            name: "Part",
            buy: 10,
            sell: 5,
            ships: 0xff,
            max: 1,
            usable: false,
            consumed: false,
            cooldown: 0,
            props: &[("energy", 1)],
        })
        .collect();
    catalog(9, &[(1, "Parts")], &items)
}

/// Hostile sizes from a zone neither stop the pack nor fill its memory: an
/// INVENTORY of 65,535 entries is refused, and the largest catalogue the
/// page allows with 4096 stacks on each of the eight hulls fits in the
/// sandbox's memory.
#[test]
fn hostile_sizes_do_not_stop_the_pack() {
    let mut r = in_shop();
    let all: Vec<(u16, u16)> = (1..=u16::MAX).map(|i| (i, 1)).collect();
    r.ext(&inventory(5, 0, &all));
    r.run(1000);
    assert!(r.script.is_running());
    assert!(r.shows("1,000"), "the inventory is refused: {:?}", r.texts);

    // Read 32 entries every 60 ms: about 8 s for the largest.
    r.ext(&big_catalog(4096));
    r.run(10_000);
    let full: Vec<(u16, u16)> = (1..=4096).map(|i| (i, 1)).collect();
    for ship in 0..8u8 {
        r.script.api().update(|s| s.me = Some(me(i64::from(ship))));
        r.ext(&inventory(9999, ship, &full));
        r.run(10_000);
        assert!(r.script.is_running(), "stopped on hull {ship}");
    }
    r.open();
    r.click("hangar");
    assert!(r.shows("Active hull"), "{:?}", r.texts);
    assert!(r.shows("1 / 1366"), "{:?}", r.texts);
    assert!(r.shows("energy") && r.shows("+4096"), "{:?}", r.texts);
}

/// A catalogue built byte by byte: `n` items in one category, each with
/// `props` modifiers named by `key(item, j)`, usable or not.
fn raw_catalog(
    id: u32,
    n: u16,
    props: u8,
    usable: bool,
    key: impl Fn(u16, u8) -> String,
) -> Vec<u8> {
    // The shortest name and description when there are many modifiers.
    let (name, desc) = if props > 8 {
        ("P", "")
    } else {
        ("Part", "A part.")
    };
    raw_catalog_with(id, n, props, usable, name, desc, key)
}

/// [`raw_catalog`] with every item's name and description given.
fn raw_catalog_with(
    id: u32,
    n: u16,
    props: u8,
    usable: bool,
    name: &str,
    desc: &str,
    key: impl Fn(u16, u8) -> String,
) -> Vec<u8> {
    let mut out = vec![0x11];
    out.extend_from_slice(&id.to_le_bytes());
    out.push(1);
    out.push(1);
    str8(&mut out, "Parts");
    out.extend_from_slice(&n.to_le_bytes());
    for item in 1..=n {
        out.extend_from_slice(&item.to_le_bytes());
        out.push(1);
        str8(&mut out, name);
        str8(&mut out, desc);
        out.extend_from_slice(&10u32.to_le_bytes());
        out.extend_from_slice(&5u32.to_le_bytes());
        out.push(0xff);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.push(u8::from(usable));
        out.extend_from_slice(&(if usable { 500u32 } else { 0 }).to_le_bytes());
        out.push(props);
        for j in 0..props {
            str8(&mut out, &key(item, j));
            out.extend_from_slice(&1i32.to_le_bytes());
        }
    }
    assert!(
        out.len() <= 262_144,
        "{} bytes is past the page's limit",
        out.len()
    );
    out
}

/// Every hull holding one of each of the catalogue's `n` items.
fn fill_hulls(r: &mut Run, n: u16) {
    let full: Vec<(u16, u16)> = (1..=n).map(|i| (i, 1)).collect();
    for ship in 0..8u8 {
        r.script.api().update(|s| s.me = Some(me(i64::from(ship))));
        r.ext(&inventory(9999, ship, &full));
        r.run(3000);
        assert!(r.script.is_running(), "stopped on hull {ship}");
    }
}

/// The review's memory probes: large catalogues of every shape the page
/// allows, alone, with full hulls, and one replacing another, never stop
/// the pack. Each either loads or is dropped with a plain notice.
#[test]
fn memory_probes_do_not_stop_the_pack() {
    // 2,000 items with 16 modifiers each, and no inventory.
    let mut r = in_shop();
    let wide = raw_catalog(20, 2000, 16, false, |_, j| char::from(b'a' + j).to_string());
    assert!(wide.len() > 230_000, "{}", wide.len());
    r.ext(&wide);
    r.run(15_000);
    assert!(r.script.is_running());
    r.open();
    assert!(r.buttons.iter().any(|b| b == "buy:1"), "{:?}", r.texts);

    // 4,096 items, each with its own modifier key, on all eight hulls,
    // usable and not.
    for usable in [false, true] {
        let mut r = in_shop();
        r.ext(&raw_catalog(21, 4096, 1, usable, |i, _| format!("k{i:05}")));
        r.run(15_000);
        assert!(r.script.is_running());
        fill_hulls(&mut r, 4096);
        // Eight full hulls take a while to total at the bounded rate.
        r.run(30_000);
        assert!(r.script.is_running());
        r.open();
        r.click("hangar");
        assert!(r.shows("First 48 modifiers shown"), "{:?}", r.texts);
    }

    // One catalogue of 1,200 items with 32 modifiers, then another with a
    // new id: the first is let go before the second is read.
    let mut r = in_shop();
    let key = |_, j: u8| char::from(b'a' + j % 26).to_string();
    let first = raw_catalog(30, 1200, 32, false, key);
    let second = raw_catalog(31, 1200, 32, false, key);
    r.ext(&first);
    r.run(15_000);
    fill_hulls(&mut r, 1200);
    r.ext(&second);
    r.run(15_000);
    assert!(r.script.is_running());
    r.open();
    assert!(r.buttons.iter().any(|b| b == "buy:1"), "{:?}", r.texts);
}

/// Cooldowns heard before the catalogue are let go when it comes, all but
/// its abilities', so the zone's real cooldowns are timed afterwards; and
/// the ready chime rings at most once a second.
#[test]
fn early_cooldowns_are_released_and_the_chime_is_throttled() {
    let mut r = Run::new();
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    for id in 1000..5096u16 {
        let o = r.script.ext(&cooldown(id, 6000), r.now);
        r.take(&o);
    }
    r.run(100);
    r.ext(&shop_catalog());
    r.ext(&inventory(1000, 0, &[(9, 1)]));
    r.run(200);
    let ready = |r: &Run| r.sounds.iter().filter(|s| *s == "sounds/ready.wav").count();
    r.ext(&cooldown(9, 500));
    r.ext(&cooldown(9, 0));
    assert_eq!(ready(&r), 1, "a real cooldown is timed after the junk");
    // Again within the second: no second chime. After it: one more.
    r.ext(&cooldown(9, 500));
    r.ext(&cooldown(9, 0));
    assert_eq!(ready(&r), 1);
    r.run(1000);
    r.ext(&cooldown(9, 500));
    r.ext(&cooldown(9, 0));
    assert_eq!(ready(&r), 2);
}

/// A catalogue past what the pack holds is dropped whole, with a plain
/// notice and no request loop; the next one that fits is shown.
#[test]
fn a_catalogue_too_large_to_hold_is_dropped_and_said() {
    let mut r = in_shop();
    // 4096 items whose descriptions bring it nearly to the page's limit.
    let desc = "A part for testing, again.";
    let huge = raw_catalog_with(40, 4096, 1, false, "Part", desc, |_, _| "energy".into());
    assert!(
        huge.len() <= 262_144 && huge.len() > 255_000,
        "{}",
        huge.len()
    );
    r.ext(&huge);
    r.run(15_000);
    assert!(r.script.is_running());
    r.open();
    assert!(
        r.shows("This zone's catalogue is too large"),
        "{:?}",
        r.texts
    );
    assert!(!r.buttons.iter().any(|b| b == "refresh"));
    assert!(r.sent().is_empty(), "no request loop");
    r.ext(&shop_catalog());
    r.run(200);
    assert!(r.buttons.iter().any(|b| b == "buy:1"), "{:?}", r.texts);
}

/// An inventory being totalled, the Hangar open, and then a new catalogue
/// (one that fits, and one too large to hold): the HUD draws on every
/// frame (`Run::hud` fails on an error) and each hull ends with totals.
#[test]
fn a_new_catalogue_mid_total_keeps_the_hangar_drawing() {
    let stacks: Vec<(u16, u16)> = (1..=300).map(|i| (i, 1)).collect();
    let desc = "A part for testing, again.";
    let too_large = raw_catalog_with(40, 4096, 1, false, "Part", desc, |_, _| "energy".into());
    // A new catalogue that turns out malformed once its id is read.
    let mut malformed = big_catalog(4096);
    malformed.truncate(malformed.len() - 3);
    for (next, shows) in [
        (big_catalog(4096), "energy"),
        (too_large, "No modifiers reported"),
        (malformed, "No modifiers reported"),
    ] {
        let mut r = in_shop();
        r.open();
        r.click("hangar");
        let o = r.script.ext(&inventory(1000, 0, &stacks), r.now);
        r.take(&o);
        // One slice of the totals in, the new catalogue arrives.
        r.run(90);
        let o = r.script.ext(&next, r.now);
        r.take(&o);
        r.run(15_000);
        assert!(r.script.is_running());
        assert!(r.shows(shows), "{:?}", r.texts);
        assert!(!r.shows("Reading loadout"), "{:?}", r.texts);
    }
}

/// The player changes ship while a large inventory of the old hull is
/// still being read, and the new hull's small one, sent right after it,
/// finishes first. Both hulls are kept for the hangar, but the newest
/// inventory stays the current one: its hull, its money, and trading.
#[test]
fn a_late_inventory_of_another_hull_does_not_take_over() {
    let mut r = in_shop();
    let big: Vec<(u16, u16)> = (1..=1500).map(|i| (i, 1)).collect();
    let o = r.script.ext(&inventory(1000, 0, &big), r.now);
    r.take(&o);
    r.script.api().update(|s| s.me = Some(me(1)));
    let o = r.script.ext(&inventory(900, 1, &[(5, 2)]), r.now);
    r.take(&o);
    r.run(10_000);
    r.open();
    assert!(r.shows("900") && !r.shows("1,000"), "{:?}", r.texts);
    assert!(!r.shows("+100"), "{:?}", r.texts);
    assert!(
        r.shows("Javelin"),
        "the new hull stays active: {:?}",
        r.texts
    );
    r.sent();
    r.click("buy:1");
    assert_eq!(r.sent().len(), 1, "trading works: {:?}", r.texts);
    assert!(!r.shows("Awaiting hull telemetry"), "{:?}", r.texts);
    // The old hull's inventory was still read, for the hangar.
    r.click("hangar");
    r.click("hull:0");
    assert!(r.shows("1 / 500"), "{:?}", r.texts);
    r.click("hull:1");
    assert!(r.shows("x2"), "{:?}", r.texts);
}

/// Two large inventories for different hulls arriving together, with a
/// ship change between them, are both read (a newer one replaces only the
/// same hull's), and the newest stays the active hull.
#[test]
fn inventories_of_two_hulls_are_both_kept() {
    let mut r = in_shop();
    let first: Vec<(u16, u16)> = (1..=600).map(|i| (i, 1)).collect();
    let second: Vec<(u16, u16)> = (1..=300).map(|i| (i, 2)).collect();
    // Sent back to back, with a ship change between them.
    let o = r.script.ext(&inventory(1000, 0, &first), r.now);
    r.take(&o);
    r.script.api().update(|s| s.me = Some(me(1)));
    let o = r.script.ext(&inventory(800, 1, &second), r.now);
    r.take(&o);
    r.run(5000);
    r.open();
    assert!(
        r.shows("Javelin") && r.shows("800"),
        "the newest hull is active: {:?}",
        r.texts
    );
    r.click("hangar");
    r.click("hull:0");
    assert!(r.shows("1 / 200"), "{:?}", r.texts);
    r.click("hull:1");
    assert!(r.shows("1 / 100") && r.shows("x2"), "{:?}", r.texts);
}

/// How many times `sound` played since the run began.
fn plays(r: &Run, sound: &str) -> usize {
    r.sounds.iter().filter(|s| s.as_str() == sound).count()
}

/// A reward the zone pays, then a loss: each is a toast beside the credits
/// and the session's earnings, with one quiet sound.
#[test]
fn a_reward_and_a_loss_are_toasted_and_counted() {
    let mut r = in_shop();
    assert!(r.visit("+0"), "{:?}", r.texts);
    assert!(!r.shows("EXP"), "no experience is sent: {:?}", r.texts);
    r.ext(&inventory(1050, 0, &[]));
    assert!(r.shows("1,050") && r.shows("+50"), "{:?}", r.texts);
    assert!(r.visit("+50"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 1);
    // A second later, a loss: its own toast and sound.
    r.run(1000);
    r.ext(&inventory(1020, 0, &[]));
    assert!(r.shows("-30") && r.visit("+20"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 2);
    // An arena change starts the session afresh.
    r.call("on_arena_leave", &[]);
    r.call("on_arena_enter", &[Value::String(b"Arena Two".to_vec())]);
    r.ext(&shop_catalog());
    r.ext(&inventory(1020, 0, &[]));
    assert!(r.visit("+0") && !r.shows("-30"), "{:?}", r.texts);
}

/// Rewards within a second are one toast with one sound.
#[test]
fn a_burst_of_rewards_is_one_toast() {
    let mut r = in_shop();
    for money in [1010, 1030, 1060] {
        let o = r.script.ext(&inventory(money, 0, &[]), r.now);
        r.take(&o);
        r.run(100);
    }
    assert!(r.shows("+60") && !r.shows("+30"), "{:?}", r.texts);
    assert!(r.visit("+60"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 1);
    // After the second, a new toast.
    r.run(1000);
    r.ext(&inventory(1065, 0, &[]));
    assert!(r.shows("+5") && !r.shows("+60"), "{:?}", r.texts);
    assert!(r.visit("+65"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 2);
}

/// The player's own buy and sell are never toasted. From a shop 0.1 zone,
/// which never says why money changed, the inventory after a trade is all
/// the trade's: a reward paid in it is not guessed at.
#[test]
fn a_trade_is_not_a_reward() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    r.ext(&result(1, 1, 0, 1, "Bought."));
    r.ext(&inventory(600, 0, &[(1, 1)]));
    assert!(r.shows("600") && r.shows("-400"), "{:?}", r.texts);
    assert!(r.visit("+0"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 0);
    // A sale whose inventory also holds 25 credits more than its price:
    // shown as the trade's change, not toasted.
    r.sent();
    r.click("sell:1");
    assert_eq!(r.sent().len(), 1);
    r.ext(&result(2, 2, 0, 1, "Sold."));
    r.ext(&inventory(825, 0, &[]));
    assert!(r.shows("825") && r.shows("+225"), "{:?}", r.texts);
    assert!(r.visit("+0"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 0);
    // A refused buy is no trade: the next change is a reward.
    r.click("buy:1");
    r.ext(&result(3, 1, 6, 1, "No."));
    r.ext(&inventory(845, 0, &[]));
    assert!(r.visit("+20"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 1);
}

/// A hundred inventories in one second, with money going up and down and
/// out to the extremes, three seconds running, under the client's own
/// instruction budgets: no call fails, the pack never overruns, and each
/// second uses under half of the budget. The wall-clock backstop is off, as
/// in the conformance vectors, so a slow test machine can't trip it.
#[test]
fn a_hundred_inventories_in_a_second() {
    let limits = Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    };
    let per_second = limits.instructions_per_second.unwrap();
    let mut r = Run::with_limits(limits);
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    r.ext(&shop_catalog());
    r.ext(&inventory(1000, 0, &[]));
    for _ in 0..3 {
        let runs = r.hud_runs;
        let sounds = plays(&r, "sounds/reward.wav");
        let used = r.script.instructions();
        for i in 0..100u32 {
            let money = match i % 4 {
                0 => 0,
                1 => u32::MAX,
                2 => 1000 + i,
                _ => 7,
            };
            let o = r.script.ext(&inventory(money, 0, &[]), r.now);
            r.take(&o);
            r.run(10);
        }
        assert!(r.shows(" cr"), "{:?}", r.texts);
        assert!(
            plays(&r, "sounds/reward.wav") - sounds <= 2,
            "at most one reward sound a second: {:?}",
            r.sounds
        );
        // The harness draws the HUD every 10 ms, as often as these arrive.
        assert_eq!(r.hud_runs - runs, 100);
        let used = r.script.instructions() - used;
        assert!(used < per_second / 2, "{used} instructions in one second");
        assert!(r.script.disabled().is_none(), "{:?}", r.script.disabled());
    }
    assert!(r.script.is_running(), "{:?}", r.script.disabled());
    // The burst settles to one toast, and later rewards still show.
    r.run(1000);
    r.ext(&inventory(10, 0, &[]));
    assert!(r.shows("+3"), "{:?}", r.texts);
}

/// An `INVENTORY` with the player's exp after the items (shop 0.2).
fn inventory_exp(money: u32, ship: u8, items: &[(u16, u16)], exp: u32) -> Vec<u8> {
    let mut out = inventory(money, ship, items);
    out.extend_from_slice(&exp.to_le_bytes());
    out
}

/// A `REWARD` (shop 0.2).
fn reward(money: i32, exp: i32, reason: u8, text: &str) -> Vec<u8> {
    let mut out = vec![0x15];
    out.extend_from_slice(&money.to_le_bytes());
    out.extend_from_slice(&exp.to_le_bytes());
    out.push(reason);
    out.push(text.len() as u8);
    out.extend_from_slice(text.as_bytes());
    out
}

/// An inventory may carry the player's exp (shop 0.2): it is read but not
/// shown, as nothing uses it yet. A payload with part of an exp is dropped
/// whole.
#[test]
fn exp_is_read_but_not_shown() {
    let mut r = in_shop();
    r.ext(&inventory_exp(1000, 0, &[], 300));
    assert_eq!(r.texts, ["1,000 cr"]);
    // The same money: not a reward.
    assert_eq!(plays(&r, "sounds/reward.wav"), 0);
    r.ext(&inventory_exp(1000, 0, &[(1, 1)], 12_500));
    assert_eq!(r.texts, ["1,000 cr"]);
    // Two bytes of an exp are `truncated`: nothing of it is taken.
    let mut cut = inventory_exp(2000, 0, &[], 7);
    cut.truncate(cut.len() - 2);
    r.ext(&cut);
    assert!(r.shows("1,000 cr") && !r.shows("2,000"), "{:?}", r.texts);
}

/// A shop 0.2 zone says why with `REWARD`: its money and exp are toasted
/// with the reason or the zone's text, once, and its `INVENTORY` after it is
/// not toasted again. Exp alone is a reward too.
#[test]
fn a_reward_message_is_toasted_once() {
    let mut r = in_shop();
    r.ext(&reward(50, 10, 1, ""));
    r.ext(&inventory_exp(1050, 0, &[], 10));
    assert!(r.shows("+50 cr  kill"), "{:?}", r.texts);
    assert!(r.shows("1,050 cr") && !r.shows("EXP"), "{:?}", r.texts);
    assert!(r.visit("+50"), "not counted twice: {:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 1);

    // Exp alone: the HUD shows no exp, so no toast and no sound.
    r.run(1000);
    r.ext(&reward(0, 5, 2, ""));
    r.ext(&inventory_exp(1050, 0, &[], 15));
    assert!(!r.shows("play time"), "{:?}", r.texts);
    assert!(r.visit("+50"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 1);

    // A loss with the zone's own text; an unknown reason is shown as other.
    r.run(1000);
    r.ext(&reward(-100, 0, 4, "Fine"));
    r.ext(&inventory_exp(950, 0, &[], 15));
    assert!(
        r.shows("-100") && r.shows("Fine") && r.visit("-50"),
        "{:?}",
        r.texts
    );
    r.run(1000);
    r.ext(&reward(1, 0, 200, ""));
    assert!(
        r.shows("+1") && !r.shows("Fine") && r.shows("other"),
        "{:?}",
        r.texts
    );
    assert_eq!(plays(&r, "sounds/reward.wav"), 3);

    // Having said why once, the zone is not second-guessed: a change it
    // gives no REWARD for is not toasted.
    r.run(1000);
    r.ext(&inventory_exp(951, 0, &[], 15));
    r.run(1000);
    r.ext(&inventory_exp(2000, 0, &[], 15));
    assert!(r.shows("2,000") && r.visit("-49"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 3);

    // A REWARD a zone sends wrong (both deltas 0) is dropped.
    r.ext(&reward(0, 0, 1, ""));
    assert_eq!(plays(&r, "sounds/reward.wav"), 3);
}

/// Rewards from REWARD within a second join one toast; their labels stay
/// only while they agree.
#[test]
fn reward_messages_within_a_second_join() {
    let mut r = in_shop();
    for _ in 0..3 {
        let o = r.script.ext(&reward(20, 2, 1, ""), r.now);
        r.take(&o);
        r.run(100);
    }
    assert!(r.shows("+60 cr  kill"), "{:?}", r.texts);
    let o = r.script.ext(&reward(5, 0, 3, ""), r.now);
    r.take(&o);
    r.run(100);
    assert!(r.shows("+65 cr") && !r.shows("kill"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 1);
}

/// A `REWARD` without text is labelled by its reason; reason 0 and values
/// the spec doesn't name are shown as "other".
#[test]
fn an_unnamed_reason_is_other() {
    let mut r = in_shop();
    r.ext(&reward(30, 0, 0, ""));
    assert!(r.shows("+30") && r.shows("other"), "{:?}", r.texts);
    r.run(1000);
    r.ext(&reward(4, 0, 9, ""));
    assert!(r.shows("+4 cr  other"), "{:?}", r.texts);
    r.run(1000);
    r.ext(&reward(4, 0, 2, ""));
    assert!(r.shows("play time") && !r.shows("other"), "{:?}", r.texts);
}

/// A confirmed trade whose `INVENTORY` never comes (a server breaking the
/// spec) doesn't hide later money changes: after two seconds the next one is
/// a reward again.
#[test]
fn a_lost_trade_inventory_does_not_hide_rewards() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    r.ext(&result(1, 1, 0, 1, "Bought."));
    r.run(3000);
    r.ext(&inventory(1040, 0, &[]));
    assert!(r.visit("+40"), "{:?}", r.texts);
    assert_eq!(plays(&r, "sounds/reward.wav"), 1);
}

/// Trade A is confirmed and its `INVENTORY` never comes; trade B starts at
/// once, which takes A's lapse timer. Whether B is refused or gets no
/// reply, the later money change is a reward again.
#[test]
fn a_lost_trade_inventory_lapses_behind_a_second_trade() {
    for refused in [true, false] {
        let mut r = in_shop();
        r.open();
        r.click("buy:1");
        r.ext(&result(1, 1, 0, 1, "Bought."));
        r.sent();
        r.click("buy:1");
        assert_eq!(r.sent().len(), 1, "B was sent");
        if refused {
            r.ext(&result(2, 1, 6, 1, "No."));
        } else {
            r.run(5000);
            assert!(r.shows("No exchange reply"), "{:?}", r.texts);
        }
        r.ext(&inventory(1040, 0, &[]));
        assert!(r.visit("+40"), "refused {refused}: {:?}", r.texts);
        assert_eq!(plays(&r, "sounds/reward.wav"), 1, "refused {refused}");
    }
}

// ---- placement, frames and notices (0.2.3) ------------------------------------

/// Where the client draws the text over the radar, on a HUD `w` by `h`
/// units large: its top, and the radar's right edge (`game/hud.rs`).
fn radar_text_top(w: f64, h: f64) -> (f64, f64) {
    let side = (w / 24.0).floor() * 4.0;
    (h - side - 6.0 - 16.0, w - 6.0)
}

/// The client's weapon and toggle column down the right edge, on a HUD `w`
/// by `h` units large: its left edge, top and bottom (`game/hud.rs`: six
/// rows of 25 from `icons_top`).
fn weapon_column(w: f64, h: f64) -> (f64, f64, f64) {
    let top = (h * 0.57 + 1.0 - 100.0).floor() - 20.0;
    (w - 26.0, top, top + 150.0)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// Where `text` was drawn in the last HUD run: `x, y` and its pivot's x
/// (0 left, 0.5 centred, 1 right-aligned).
fn text_at(r: &Run, text: &str) -> (f64, f64, f64) {
    r.text_boxes
        .iter()
        .find(|(t, ..)| t == text)
        .map(|(_, x, y, p)| (*x, *y, *p))
        .unwrap_or_else(|| panic!("no {text:?}: {:?}", r.texts))
}

/// The credits are one line of the client's own HUD text, "1,000 cr", with
/// no panel, image or button: right-aligned at the radar's right edge, on
/// the line over the text above the radar. A notice stacks over it, every
/// line clear of the client's weapon and toggle column (guns, bombs,
/// stealth, cloak, x-radar, antiwarp) where it is beside it. Nothing of the
/// pack's is drawn over the radar or its text.
#[test]
fn the_credits_sit_just_above_the_radar() {
    for screen in [
        (1024.0, 768.0),
        (1440.0, 900.0),
        (1280.0, 800.0),
        (1920.0, 1080.0),
        (2560.0, 1440.0),
        (800.0, 600.0),
        (640.0, 480.0),
    ] {
        let (w, h) = screen;
        let mut r = in_shop_at(screen);
        let (top, radar_right) = radar_text_top(w, h);
        let (x, y, pivot) = text_at(&r, "1,000 cr");
        assert!(
            close(x, radar_right) && close(y, top - 14.0),
            "{screen:?}: {x} {y}"
        );
        assert_eq!(pivot, 1.0, "right-aligned");
        assert!(r.images.is_empty(), "{screen:?}: {:?}", r.images);
        assert!(r.buttons.is_empty(), "{screen:?}: {:?}", r.buttons);
        assert!(
            !r.texts
                .iter()
                .any(|t| t.contains("exp") || t.contains("EXP"))
        );
        // A refusal: its two lines over the credits, the detail lower.
        r.open();
        r.click("buy:1");
        r.ext(&result(1, 1, 6, 1, "Not enough credits."));
        r.click("close");
        let (_, notice_y, _) = text_at(&r, "Insufficient credits");
        let (_, detail_y, _) = text_at(&r, "Not enough credits.");
        assert!(
            notice_y < detail_y && detail_y < y,
            "{notice_y} {detail_y} {y}"
        );
        let (column_x, column_top, column_bottom) = weapon_column(w, h);
        for (t, x, y, pivot) in &r.text_boxes {
            assert!(*y + 12.0 <= top + 1e-6, "{screen:?}: {t} is over the radar");
            let beside = *y < column_bottom && *y + 12.0 > column_top;
            assert!(
                !(beside && *pivot == 1.0 && *x > column_x - 4.0 + 1e-6),
                "{screen:?}: {t} at {x},{y} is over the weapon column"
            );
        }
    }
}

/// `ui.ref` where a client has it: the credits follow the text over the
/// radar and the weapon column it reports; a `nil` from it (no radar drawn,
/// say) falls back to the client's own layout rather than failing.
#[test]
fn the_credits_follow_ui_ref_and_survive_nil() {
    let source = r#"
local view = require('view')
local S = {
  tab = 'shop', hulls = {}, cooldowns = {}, clock = 0, keys = { open = 'X' }, earned = 0,
  ability_page = 1, notice_serial = 0, fading = false, error = false,
  inventory = { money = 1000, ship = 0 }, look = { credits_at = 'radar', notices = true, notice_secs = 4 },
}
local mode = 'nil'
function on_ui_event(ev)
  if ev.kind == 'click' then mode = ev.id end
end
function on_draw_hud(ui)
  local fake = setmetatable({
    ref = function(name)
      if mode == 'nil' then return nil end
      if name == 'radar_text' then return 900, 500 end
      if name == 'weapons_bottom' then return ui.width - 26, 600 end
      if name == 'energy_below' then return 400, 40 end
      error('unexpected ref ' .. tostring(name))
    end,
  }, { __index = ui })
  view.draw(fake, S)
end
"#;
    let mut r = Run::from_source(source);
    r.run(20);
    // nil: the client's layout at 1024x768, at the radar's right edge.
    let (top, radar_right) = radar_text_top(1024.0, 768.0);
    let (x, y, _) = text_at(&r, "1,000 cr");
    assert!(close(x, radar_right) && close(y, top - 14.0), "{x} {y}");
    // The client's places: the line over its radar text, 4 clear of the
    // column it reports, which reaches down beside the line.
    let o = r
        .script
        .ui_event(&UiEvent::Click { id: "ref".into() }, r.now);
    r.take(&o);
    r.run(20);
    let (x, y, _) = text_at(&r, "1,000 cr");
    assert!(close(y, 486.0), "{y}");
    assert!(close(x, 1024.0 - 26.0 - 4.0), "{x}");
}

/// Pack settings from the zone in the look's `look.` keys, as the pack
/// editor writes them: where the credits sit, whether trade messages show
/// and for how long. A value that is not one of the setting's is its
/// default; leaving the arena drops the zone's settings.
#[test]
fn the_look_moves_and_quiets_the_hud() {
    let look = |pairs: &[(&str, &str)]| PackSettings {
        revision: 1,
        entries: pairs
            .iter()
            .map(|(k, v)| (format!("look.{k}"), v.as_bytes().to_vec()))
            .collect(),
        can_configure: false,
    };
    let mut r = in_shop_at((1440.0, 900.0));
    let set = |r: &mut Run, s: PackSettings| {
        let o = r.script.settings_arrived(Some(s), r.now);
        r.take(&o);
        r.run(10);
    };
    // Top right, under the energy number.
    set(&mut r, look(&[("credits_at", "top_right")]));
    assert_eq!(text_at(&r, "1,000 cr"), (1436.0, 28.0, 1.0));
    // Under the energy bar, centred, a notice below it.
    set(
        &mut r,
        look(&[("credits_at", "under_energy"), ("notice_secs", "2")]),
    );
    assert_eq!(text_at(&r, "1,000 cr"), (720.0, 32.0, 0.5));
    r.open();
    r.click("buy:1");
    r.ext(&result(1, 1, 0, 1, "Bought 1."));
    r.ext(&inventory(600, 0, &[(1, 1)]));
    r.click("close");
    let (_, notice_y, pivot) = text_at(&r, "Confirmed");
    assert!(notice_y > 32.0 && pivot == 0.5, "{notice_y}");
    // 2 s: gone after 2.
    r.run(2100);
    assert!(!r.shows("Confirmed"), "{:?}", r.texts);
    // Hidden credits; trade messages off.
    set(&mut r, look(&[("credits_at", "off"), ("notices", "0")]));
    assert!(!r.shows(" cr"), "{:?}", r.texts);
    r.open();
    r.click("buy:1");
    r.ext(&result(2, 1, 6, 1, "No."));
    assert!(
        r.shows("Insufficient credits"),
        "the window still says: {:?}",
        r.texts
    );
    r.click("close");
    assert!(!r.shows("Insufficient credits"), "{:?}", r.texts);
    // Values that aren't the settings' are their defaults.
    set(
        &mut r,
        look(&[
            ("credits_at", "moon"),
            ("notices", "yes"),
            ("notice_secs", "99"),
        ]),
    );
    let (top, right) = radar_text_top(1440.0, 900.0);
    assert_eq!(text_at(&r, "600 cr"), (right, top - 14.0, 1.0));
    // Leaving drops them: the defaults again in the next arena.
    set(&mut r, look(&[("credits_at", "top_right")]));
    r.call("on_arena_leave", &[]);
    let o = r.script.settings_arrived(None, r.now);
    r.take(&o);
    r.call("on_arena_enter", &[Value::String(b"Arena Two".to_vec())]);
    r.ext(&shop_catalog());
    r.ext(&inventory(600, 0, &[]));
    assert_eq!(text_at(&r, "600 cr"), (right, top - 14.0, 1.0));
}

/// At a fractional UI scale and a window scale below 1, every plate's nine
/// slices start and end on whole pixels and meet their neighbours exactly:
/// no seam between them and no overlap.
#[test]
fn plate_slices_meet_on_whole_pixels_at_any_scale() {
    for (screen, ui_scale) in [
        ((1706.0, 1066.0), 1.5),
        ((700.0, 520.0), 1.25),
        ((1024.0, 768.0), 1.75),
    ] {
        let mut r = in_shop_at(screen);
        r.ui_scale = ui_scale;
        r.run(10);
        r.open();
        let mut checked = 0;
        for d in r.images.iter().filter(|d| d.src.is_some()) {
            if ![
                "assets/detail.png",
                "assets/button.png",
                "assets/active.png",
            ]
            .contains(&d.asset.as_str())
            {
                continue;
            }
            let [x, y, w, h] = d.at;
            for v in [x, y, x + w, y + h] {
                let px = v * ui_scale;
                assert!(close(px, px.round()), "{screen:?}@{ui_scale}: {d:?}");
            }
            let src = d.src.unwrap();
            // A left or top slice: the next one along starts where it ends.
            if src[0] == 0.0 {
                assert!(
                    r.images.iter().any(|n| n.asset == d.asset
                        && n.src.is_some_and(|s| s[0] == 10.0 && s[1] == src[1])
                        && close(n.at[0], x + w)
                        && close(n.at[1], y)),
                    "{screen:?}@{ui_scale}: nothing meets {d:?}"
                );
                checked += 1;
            }
            if src[1] == 0.0 {
                assert!(
                    r.images.iter().any(|n| n.asset == d.asset
                        && n.src.is_some_and(|s| s[1] == 10.0 && s[0] == src[0])
                        && close(n.at[1], y + h)
                        && close(n.at[0], x)),
                    "{screen:?}@{ui_scale}: nothing below {d:?}"
                );
            }
        }
        assert!(checked > 10, "{screen:?}: {checked} plates checked");
    }
}

/// Every plate (the panels and buttons) drawn at another size than its
/// image's is drawn in nine slices, with its corners and edges at their own
/// thickness, so the outline stays whole: on the HUD, the market and the
/// hangar.
#[test]
fn plates_keep_their_borders_at_any_size() {
    let sizes = [
        ("assets/detail.png", (320.0, 294.0)),
        ("assets/button.png", (248.0, 68.0)),
        ("assets/active.png", (248.0, 68.0)),
    ];
    let check = |r: &Run, what: &str| {
        let mut sliced = 0;
        for d in &r.images {
            let Some(&(_, (iw, ih))) = sizes.iter().find(|(a, _)| *a == d.asset) else {
                continue;
            };
            match d.src {
                None => assert_eq!(
                    (d.at[2], d.at[3]),
                    (iw, ih),
                    "{what}: a plate squashed whole: {d:?}"
                ),
                Some([_, _, sw, sh]) => {
                    sliced += 1;
                    if sw == 10.0 {
                        assert_eq!(d.at[2], 10.0, "{what}: {d:?}");
                    }
                    if sh == 10.0 {
                        assert_eq!(d.at[3], 10.0, "{what}: {d:?}");
                    }
                }
            }
        }
        assert!(sliced > 0, "{what}: no plates drawn");
    };
    let mut r = in_shop();
    // The HUD draws no plates at all: the credits are a line of text.
    assert!(r.images.is_empty(), "{:?}", r.images);
    r.open();
    check(&r, "market");
    r.click("hangar");
    check(&r, "hangar");
    assert!(r.shows("Active hull"), "{:?}", r.texts);
}

fn alpha_of(r: &Run, text: &str) -> Option<f64> {
    r.alphas
        .iter()
        .find(|(t, _)| t.contains(text))
        .and_then(|(_, a)| *a)
}

/// A trade's answer stays 4 s, fading over its last half second, then goes;
/// with the window closed too.
#[test]
fn a_confirmation_goes_away_after_four_seconds() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    r.sent();
    r.ext(&result(1, 1, 0, 1, "Bought 1 x Capacitor Bank for 400."));
    r.ext(&inventory(600, 0, &[(1, 1)]));
    r.click("close");
    // 410 ms since the answer.
    assert!(
        r.shows("Confirmed") && r.shows("Bought 1 x"),
        "{:?}",
        r.texts
    );
    assert_eq!(alpha_of(&r, "Confirmed"), Some(1.0));
    r.run(3000);
    assert!(r.shows("Confirmed"), "{:?}", r.texts);
    r.run(400);
    assert_eq!(alpha_of(&r, "Confirmed"), Some(0.0), "fading");
    r.run(300);
    assert!(
        !r.shows("Confirmed") && !r.shows("Bought 1 x"),
        "{:?}",
        r.texts
    );
}

/// A refusal stays 6 s.
#[test]
fn a_refusal_goes_away_after_six_seconds() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    r.sent();
    r.ext(&result(1, 1, 6, 1, "You have 1000; it costs 4000."));
    r.click("close");
    r.run(5000);
    assert!(r.shows("Insufficient credits"), "{:?}", r.texts);
    r.run(1000);
    assert!(
        !r.shows("Insufficient credits") && !r.shows("it costs"),
        "{:?}",
        r.texts
    );
}

/// A second trade's answer gets its own 4 s: the first's lifetime does not
/// cut it short.
#[test]
fn a_new_notice_starts_its_own_lifetime() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    r.sent();
    r.ext(&result(1, 1, 0, 1, "First."));
    r.run(3000);
    r.click("buy:1");
    r.sent();
    r.ext(&result(2, 1, 0, 1, "Second."));
    r.run(2000);
    assert!(r.shows("Second."), "{:?}", r.texts);
    r.run(2000);
    assert!(
        !r.shows("Second.") && !r.shows("Confirmed"),
        "{:?}",
        r.texts
    );
}

/// The lost reply's message goes too, after 6 s.
#[test]
fn a_lost_reply_message_goes_away() {
    let mut r = in_shop();
    r.open();
    r.click("buy:1");
    r.sent();
    r.run(4000);
    assert!(r.shows("No exchange reply"), "{:?}", r.texts);
    r.run(5000);
    assert!(r.shows("No exchange reply"), "{:?}", r.texts);
    r.run(1100);
    assert!(!r.shows("No exchange reply"), "{:?}", r.texts);
}

/// Every timer the pack has, running at once, with the notice's: within
/// the sandbox's 8, so nothing fails. (The catalogue request's, an ability's
/// flash, its cooldown clock, the ready chime, a reward toast, a trade's
/// request, the notice, and the reader of a long inventory.)
#[test]
fn every_timer_at_once_fits() {
    let mut r = Run::new();
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    r.run(100);
    r.open();
    assert_eq!(r.sent(), [vec![0x01]], "CATALOG_REQ");
    r.ext(&shop_catalog());
    r.ext(&inventory(1000, 0, &[(1, 1), (9, 1)]));
    r.run(500);
    r.use_item(9);
    r.sent();
    r.ext_now(&result(1, 3, 0, 9, "Used Burst Drive."));
    r.ext_now(&cooldown(9, 1500));
    r.run(30);
    r.ext_now(&cooldown(9, 0));
    r.ext_now(&reward(40, 0, 1, ""));
    r.click("category:1");
    r.click("buy:1");
    assert_eq!(r.sent(), [buy(2, 1)]);
    r.ext_now(&result(2, 1, 0, 1, "Bought."));
    let many: Vec<(u16, u16)> = (1000..1400).map(|id| (id, 1)).collect();
    r.ext_now(&inventory(600, 0, &many));
    r.run(10);
    assert!(r.shows("Confirmed"), "{:?}", r.texts);
    // Every hook and timer ran without error (`take` checks), to the end.
    r.run(12_000);
    assert!(!r.shows("Confirmed"), "{:?}", r.texts);
}

// ---- the window's styles, and pictures by item key ---------------------------

/// The zone's look settings (`look.<key>`), as the pack editor writes them.
fn look(pairs: &[(&str, &str)]) -> PackSettings {
    PackSettings {
        revision: 1,
        entries: pairs
            .iter()
            .map(|(k, v)| (format!("look.{k}"), v.as_bytes().to_vec()))
            .collect(),
        can_configure: false,
    }
}

/// A shop session whose player's saved data is `saved` (`style` only), with
/// the zone's look `zone`, the catalogue and an inventory in.
fn styled(saved: Option<&str>, zone: &[(&str, &str)]) -> Run {
    let saved = saved.map(str::to_owned);
    let mut r = Run::with(move |s| {
        s.store = Store::default();
        if let Some(v) = saved {
            s.store.set(b"style", Some(Saved::Text(v.into_bytes())));
        }
    });
    if !zone.is_empty() {
        let o = r.script.settings_arrived(Some(look(zone)), r.now);
        r.take(&o);
    }
    r.call("on_arena_enter", &[Value::String(b"Arena One".to_vec())]);
    r.ext(&shop_catalog());
    r.ext(&inventory(1000, 0, &[]));
    r.run(100);
    r
}

/// The style the open window is drawn in.
fn style_of(r: &mut Run) -> &'static str {
    r.open();
    if r.shows("ORBITAL EXCHANGE") {
        "modern"
    } else {
        assert!(r.shows("Orbital Exchange"), "{:?}", r.texts);
        "classic"
    }
}

fn saved_style(r: &Run) -> Option<String> {
    match r.script.api().store().get(b"style") {
        Some(Saved::Text(t)) => Some(String::from_utf8(t.clone()).unwrap()),
        _ => None,
    }
}

/// With nothing chosen, the window is classic: the client's own panels and
/// buttons, its font in its named colours, and no pictures at all. The
/// market is the approved layout: categories, an Item/Cost/Held table, the
/// chosen item's description and stats, and Buy and Sell as client buttons.
#[test]
fn the_window_is_classic_by_default() {
    let mut r = styled(None, &[]);
    assert_eq!(style_of(&mut r), "classic");
    assert!(r.panels >= 4, "{}", r.panels);
    assert!(r.images.is_empty(), "{:?}", r.images);
    for t in [
        "Market",
        "Hangar",
        "> Power",
        "  Abilities",
        "Item",
        "Cost",
        "Held",
        "> Capacitor Bank",
        "0/4",
        "Fits this hull",
        "A part for testing.",
        "energy +150",
        "This visit +0 cr",
        "Style: Classic",
        "X close",
    ] {
        assert!(r.texts.iter().any(|x| x == t), "{t}: {:?}", r.texts);
    }
    // Every text is in one of the client's named colours, never a tint.
    let o = r
        .script
        .draw(Layer::Hud, Screen::new(1024.0, 768.0, 1.0), r.now);
    for e in &o.effects {
        if let Effect::Draw {
            op: DrawOp::Text { text, .. },
            style,
            ..
        } = e
        {
            assert!(
                style.as_ref().and_then(|s| s.color).is_none(),
                "{text}: tinted"
            );
        }
    }
    assert_eq!(r.label("Buy 400"), Some(Some("buy:1".into())));
    assert_eq!(r.label("Sell 200"), Some(Some("sell:1".into())));
}

/// The classic market trades like the modern one: Buy sends BUY; an
/// unaffordable cost is red; an ability's Use is there only while the hull
/// holds one, sends USE and counts its cooldown down; the hangar lists the
/// hulls and what this one carries.
#[test]
fn the_classic_market_trades_and_uses() {
    let mut r = styled(None, &[]);
    r.open();
    r.click("buy:1");
    assert_eq!(r.sent(), [vec![0x02, 1, 0, 1, 0, 1, 0]]);
    r.ext(&result(1, 1, 0, 1, "Bought 1."));
    r.ext(&inventory(300, 0, &[(1, 1)]));
    assert!(r.shows("Confirmed"), "{:?}", r.texts);
    // 300 credits left: the 400 and 500 parts are out of reach.
    let red: Vec<_> = r
        .script
        .draw(Layer::Hud, Screen::new(1024.0, 768.0, 1.0), r.now)
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::Draw {
                op:
                    DrawOp::Text {
                        text,
                        color: Some(Color::Red),
                        ..
                    },
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        red.contains(&"400".into()) && red.contains(&"1,200".into()),
        "{red:?}"
    );
    // The ability: no Use to click before the hull holds one.
    r.click("category:2");
    assert_eq!(r.label("Use"), Some(None), "{:?}", r.labels);
    r.ext(&inventory(300, 0, &[(1, 1), (9, 1)]));
    r.click("select:1");
    assert_eq!(r.label("Use"), Some(Some("use:9".into())), "{:?}", r.labels);
    r.click("use:9");
    assert_eq!(r.sent(), [vec![0x04, 2, 0, 9, 0]]);
    r.ext(&result(2, 3, 0, 9, "Used."));
    r.ext(&cooldown(9, 1500));
    assert!(r.label("Use 15s").is_some(), "{:?}", r.labels);
    r.run(5000);
    assert!(r.label("Use 10s").is_some(), "{:?}", r.labels);
    // The hangar.
    r.click("hangar");
    for t in [
        "> Warbird *",
        "  Javelin",
        "Warbird carries",
        "Capacitor Bank",
        "x1",
        "Modifiers",
    ] {
        assert!(r.texts.iter().any(|x| x == t), "{t}: {:?}", r.texts);
    }
    r.click("hull:3");
    assert!(
        r.shows("> Leviathan") && r.shows("Fly it to load"),
        "{:?}",
        r.texts
    );
}

/// A long category is paged, 6 items to a page in the classic table.
#[test]
fn the_classic_table_pages() {
    let items: Vec<Item> = (1..=8)
        .map(|id| Item {
            id,
            category: 1,
            name: ["P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8"][usize::from(id) - 1],
            buy: 10,
            sell: 5,
            ships: 0xff,
            max: 1,
            usable: false,
            consumed: false,
            cooldown: 0,
            props: &[],
        })
        .collect();
    let mut r = styled(None, &[]);
    r.ext(&catalog(8, &[(1, "Power")], &items));
    r.open();
    assert!(
        r.shows("P6") && !r.shows("P7") && r.shows("1/2"),
        "{:?}",
        r.texts
    );
    r.click("page:2");
    assert!(
        r.shows("> P7") && r.shows("P8") && !r.shows("P6"),
        "{:?}",
        r.texts
    );
    assert_eq!(r.label("Buy 10"), Some(Some("buy:7".into())));
}

/// The zone sets the default style; a player may pick their own from the
/// window's Style line, which is kept in the pack's saved data and wins
/// over the zone's default on the next visit.
#[test]
fn a_player_picks_their_own_style_and_it_is_saved() {
    // The zone's default.
    let mut r = styled(None, &[("style", "modern")]);
    assert_eq!(style_of(&mut r), "modern");
    // The player's choice, from the window.
    let mut r = styled(None, &[]);
    assert_eq!(style_of(&mut r), "classic");
    r.click("style");
    assert_eq!(style_of(&mut r), "modern");
    assert_eq!(saved_style(&r).as_deref(), Some("modern"));
    r.click("style");
    assert_eq!(style_of(&mut r), "classic");
    assert_eq!(saved_style(&r).as_deref(), Some("classic"));
    // Saved, it beats the zone's default.
    let mut r = styled(Some("classic"), &[("style", "modern")]);
    assert_eq!(style_of(&mut r), "classic");
    // A saved value that isn't a style is no choice.
    let mut r = styled(Some("gold"), &[("style", "modern")]);
    assert_eq!(style_of(&mut r), "modern");
}

/// A zone that locks the style draws every player's window in its own, and
/// offers no Style line.
#[test]
fn the_zone_can_lock_the_style() {
    let mut r = styled(
        Some("classic"),
        &[("style", "modern"), ("style_locked", "1")],
    );
    assert_eq!(style_of(&mut r), "modern");
    assert!(!r.buttons.iter().any(|b| b == "style"), "{:?}", r.buttons);
    assert!(r.label("Style: Modern").is_none());
    let mut r = styled(Some("modern"), &[("style_locked", "1")]);
    assert_eq!(style_of(&mut r), "classic");
    assert!(!r.shows("Style:"), "{:?}", r.texts);
    // Unlocked again, the player's own choice is back.
    let o = r
        .script
        .settings_arrived(Some(look(&[("style_locked", "0")])), r.now);
    r.take(&o);
    r.run(10);
    assert_eq!(style_of(&mut r), "modern");
}

/// Pictures come only by item key (shop 0.3.0): the pack's own sheet cell
/// for a key it carries, and no picture for an item without a key or with
/// a key the pack has none for. The item's stats never pick one.
#[test]
fn pictures_come_only_by_key() {
    let cells = |r: &Run| -> Vec<f64> {
        r.images
            .iter()
            .filter(|d| d.asset == "assets/equipment.png")
            .map(|d| d.src.unwrap()[0] / 128.0)
            .collect()
    };
    // Modern: a row's picture and the chosen item's.
    let mut r = in_shop();
    r.open();
    assert!(
        cells(&r).is_empty(),
        "no keys, no pictures: {:?}",
        cells(&r)
    );
    r.ext(&keyed(
        shop_catalog_id(8),
        &["cell", "", "mystery", "patch-kit"],
    ));
    assert!(r.shows("Capacitor Bank"), "{:?}", r.texts);
    // Capacitor Bank (cell 1) in its row and as the chosen item; Fast
    // Charger has no key and Glass Reactor's key isn't one the pack has.
    assert_eq!(cells(&r), [1.0, 1.0], "{:?}", r.images);
    r.click("select:2");
    assert_eq!(cells(&r), [1.0], "{:?}", r.images);
    r.click("category:2");
    assert_eq!(cells(&r), [0.0, 0.0], "{:?}", r.images);
    // A catalogue whose keys break the page's rules is refused whole: the
    // one before stays, pictures and all.
    r.ext(&keyed(shop_catalog_id(9), &["Cell", "", "", ""]));
    assert!(r.shows("Burst Drive"), "{:?}", r.texts);
    assert_eq!(cells(&r), [0.0, 0.0], "{:?}", r.images);
}

/// [`shop_catalog`] under another catalogue id, so it is read again.
fn shop_catalog_id(id: u32) -> Vec<u8> {
    let mut c = shop_catalog();
    c[1..5].copy_from_slice(&id.to_le_bytes());
    c
}
