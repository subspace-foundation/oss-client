//! Runs the vendored `hud-slots.json` vectors (lua-client-api 0.18.0, the
//! `hud_slots` operation) against [`oss_sandbox::hud_slots`].

use oss_sandbox::hud_slots::{
    Anchor, By, Claim, Classic, Draw, How, Panel, Pin, Place, REF_NAMES, Rank, Rect, Resolved,
    Size, Slot, State, energy_half_width, events, refs, resolve,
};
use serde_json::{Map, Value, json};

const VECTORS: &str = include_str!("vectors/lua-client-api/hud-slots.json");

fn int(v: &Value) -> i32 {
    v.as_i64().expect("an integer") as i32
}

fn opt(v: &Value, k: &str) -> Option<i32> {
    v.get(k).map(int)
}

fn rect(v: &Value) -> Rect {
    Rect::new(int(&v["x"]), int(&v["y"]), int(&v["w"]), int(&v["h"]))
}

fn place(v: &Value) -> Place {
    Place {
        anchor: Anchor::from_name(v["anchor"].as_str().unwrap()).unwrap(),
        dx: opt(v, "dx").unwrap_or(0),
        dy: opt(v, "dy").unwrap_or(0),
    }
}

fn size(v: Option<&Value>) -> Size {
    let Some(v) = v else { return Size::default() };
    Size {
        half: opt(v, "half"),
        side: opt(v, "side"),
        lines: opt(v, "lines"),
        width: opt(v, "width"),
        w: opt(v, "w"),
        h: opt(v, "h"),
    }
}

fn classic(input: &Value) -> Classic {
    let c = &input["classic"];
    Classic {
        screen: (int(&input["screen"]["w"]), int(&input["screen"]["h"])),
        rects: Slot::ALL.map(|s| rect(&c[s.name()])),
        radar_text: (int(&c["radar"]["text"][0]), int(&c["radar"]["text"][1])),
        chat_line: int(&c["chat"]["line"]),
    }
}

fn state(v: &Value) -> State {
    let pins = v["pins"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, p)| {
            let pin = Pin {
                place: p.get("place").map(place),
                size: size(p.get("size")),
                row: p.get("row").and_then(Value::as_bool).unwrap_or(false),
                hidden: p.get("hidden").and_then(Value::as_bool).unwrap_or(false),
            };
            (k.clone(), pin)
        })
        .collect();
    let claims = v["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let h = &c["how"];
            Claim {
                pack: c["pack"].as_str().unwrap().into(),
                rank: match c["rank"].as_str().unwrap() {
                    "required" => Rank::Required,
                    "style" => Rank::Style,
                    "pack" => Rank::Pack,
                    r => panic!("rank {r}"),
                },
                slot: Slot::from_name(c["name"].as_str().unwrap()).unwrap(),
                how: How {
                    draw: match h.get("draw").and_then(Value::as_str).unwrap_or("classic") {
                        "classic" => Draw::Classic,
                        "own" => Draw::Own,
                        "hidden" => Draw::Hidden,
                        d => panic!("draw {d}"),
                    },
                    place: h.get("place").map(place),
                    size: size(h.get("size")),
                    row: h.get("row").and_then(Value::as_bool).unwrap_or(false),
                },
            }
        })
        .collect();
    let panels = v["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let wh = |k: &str| {
                let s = p.get(k).unwrap_or(&p["size"]);
                (int(&s["w"]), int(&s["h"]))
            };
            Panel {
                pack: p["pack"].as_str().unwrap().into(),
                name: p["name"].as_str().unwrap().into(),
                w: int(&p["size"]["w"]),
                h: int(&p["size"]["h"]),
                min: wh("min"),
                max: wh("max"),
                place: place(&p["place"]),
                boxed: p.get("frame").and_then(Value::as_str) == Some("box"),
            }
        })
        .collect();
    State {
        pack_slots: v["pack_slots"].as_u64().map(|m| m as u16),
        packs_on: v["packs_on"].as_bool().unwrap_or(true),
        pins,
        claims,
        panels,
    }
}

fn draw_name(d: Draw) -> &'static str {
    match d {
        Draw::Classic => "classic",
        Draw::Own => "own",
        Draw::Hidden => "hidden",
    }
}

fn result_json(
    input: &Value,
    c: &Classic,
    s: &State,
    r: &Resolved,
    before: Option<(&State, &Resolved)>,
) -> Value {
    let mut slots = Map::new();
    for (slot, p) in Slot::ALL.iter().zip(&r.slots) {
        let mut o =
            json!({"x": p.rect.x, "y": p.rect.y, "w": p.rect.w, "h": p.rect.h, "shown": p.shown});
        let o = o.as_object_mut().unwrap();
        match &p.by {
            By::Classic => {
                o.insert("by".into(), json!("classic"));
            }
            By::Player => {
                o.insert("by".into(), json!("player"));
            }
            By::Pack(pack) => {
                o.insert("by".into(), json!("pack"));
                o.insert("pack".into(), json!(pack));
                o.insert("draw".into(), json!(draw_name(p.draw.unwrap())));
            }
        }
        if p.row {
            o.insert("row".into(), json!(true));
        }
        slots.insert(slot.name().into(), Value::Object(o.clone()));
    }
    for ((key, p), panel) in r.panels.iter().zip(&s.panels) {
        let by = if p.by == By::Player { "player" } else { "pack" };
        let mut o = json!({"x": p.rect.x, "y": p.rect.y, "w": p.rect.w, "h": p.rect.h,
            "shown": p.shown, "by": by, "pack": panel.pack});
        if p.boxed {
            o["frame"] = json!("box");
        }
        slots.insert(key.clone(), o);
    }
    let claims: Vec<Value> = s
        .claims
        .iter()
        .zip(&r.claims)
        .map(|(cl, o)| {
            let mut v = json!({"pack": cl.pack, "name": cl.slot.name(), "got": o.got});
            if let Some(why) = o.why {
                v["why"] = json!(why.name());
            }
            v
        })
        .collect();
    let mut out = json!({"slots": slots, "claims": claims});
    if let Some(names) = input
        .get("refs")
        .and_then(Value::as_array)
        .filter(|n| !n.is_empty())
    {
        let points = refs(c, r);
        let mut m = Map::new();
        for n in names {
            let n = n.as_str().unwrap();
            let i = REF_NAMES.iter().position(|r| *r == n).unwrap();
            m.insert(n.into(), json!([points[i].0, points[i].1]));
        }
        out["refs"] = Value::Object(m);
    }
    if let Some(before) = before {
        let evs: Vec<Value> = events(before, (s, r))
            .into_iter()
            .map(|e| {
                let mut v = json!({"pack": e.pack, "name": e.slot.name(),
                    "kind": if e.got { "got" } else { "lost" }});
                if let Some(why) = e.why.filter(|_| !e.got) {
                    v["why"] = json!(why.name());
                }
                v
            })
            .collect();
        out["events"] = json!(evs);
    }
    out
}

#[test]
fn hud_slots_vectors() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 65, "the vendored file's case count");
    let mut failed = Vec::new();
    for case in cases {
        let input = &case["input"];
        let c = classic(input);
        let mut prev: Option<(State, Resolved)> = None;
        let mut results = Vec::new();
        for sv in input["states"].as_array().unwrap() {
            let s = state(sv);
            let r = resolve(&c, &s);
            results.push(result_json(
                input,
                &c,
                &s,
                &r,
                prev.as_ref().map(|(a, b)| (a, b)),
            ));
            prev = Some((s, r));
        }
        let got = json!({"results": results});
        if got != case["expect"]["ok"] {
            failed.push(format!(
                "{}\n  want {}\n  got  {}",
                case["id"], case["expect"]["ok"], got
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

#[test]
fn half_width_follows_the_slot() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let c = classic(&file["cases"][0]["input"]);
    let r = resolve(&c, &State::default());
    assert_eq!(energy_half_width(&r), 240);
    let mut s = State::default();
    s.pins.insert(
        "energy_bar".into(),
        Pin {
            size: Size {
                half: Some(100),
                ..Size::default()
            },
            ..Pin::default()
        },
    );
    assert_eq!(energy_half_width(&resolve(&c, &s)), 100);
    s.pins.get_mut("energy_bar").unwrap().hidden = true;
    assert_eq!(energy_half_width(&resolve(&c, &s)), 0);
}
