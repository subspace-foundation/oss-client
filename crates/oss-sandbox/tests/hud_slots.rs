//! Runs the vendored `hud-slots.json` vectors (lua-client-api 0.23.0, the
//! `hud_slots` operation) against [`oss_sandbox::hud_slots`].

use oss_sandbox::hud_slots::{
    Anchor, Board, By, Claim, Classic, Draw, Event, How, Panel, Pin, Place, REF_NAMES, Rank, Rect,
    Resolved, Size, Slot, State, energy_half_width, events, refs, resolve,
};
use serde_json::{Map, Value, json};

const VECTORS: &str = include_str!("vectors/lua-client-api/hud-slots.json");

/// The vendored cases the client doesn't pass yet: lua-client-api 0.21.0's
/// `scale` size field, which oss-client#635 brings to the resolver and the
/// drawing. Exact: the vector test fails if one of these starts passing (take
/// it off the list) or any other case fails, so the gap can't grow unseen.
const NOT_YET: [&str; 7] = [
    "resize-scale-status",
    "resize-scale-limits",
    "resize-scale-fits-screen",
    "resize-scale-fits-turned",
    "resize-scale-turned",
    "resize-scale-pack",
    "resize-scale-reset",
];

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
        margin: 0,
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
        out["events"] = events_json(events(before, (s, r)));
    }
    out
}

/// `on_hud_slot` calls as the vectors write them.
fn events_json(evs: Vec<Event>) -> Value {
    let evs: Vec<Value> = evs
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
    json!(evs)
}

#[test]
fn hud_slots_vectors() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 83, "the vendored file's case count");
    let mut failed = Vec::new();
    let mut not_yet = Vec::new();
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
        let id = case["id"].as_str().unwrap();
        let passed = got == case["expect"]["ok"];
        if NOT_YET.contains(&id) {
            if passed {
                failed.push(format!("{id} passes now: take it off NOT_YET"));
            } else {
                not_yet.push(id);
            }
        } else if !passed {
            failed.push(format!(
                "{id}\n  want {}\n  got  {got}",
                case["expect"]["ok"]
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
    assert_eq!(
        not_yet, NOT_YET,
        "every NOT_YET case is in the vendored file, in order"
    );
}

/// The same vectors through the client's [`Board`], as packs drive it:
/// each state's packs join in the order they first appear, and the board
/// is brought from one state to the next by the calls a pack makes (a
/// `hud_take` for a new or changed request, a `hud_release` for one that
/// went, `hud_panel` for a new or changed panel). The `on_hud_slot` calls
/// [`Board::take_events`] then gives are the ones each vector expects:
/// none for a request's own call, and one for each request whose `got`
/// changed since the state before.
#[test]
fn the_board_tells_what_the_vectors_expect() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let mut failed = Vec::new();
    let mut ran = 0;
    for case in file["cases"].as_array().unwrap() {
        let input = &case["input"];
        let Some(want) = case["expect"]["ok"]["results"].as_array() else {
            continue;
        };
        let c = classic(input);
        let board = Board::default();
        let mut joined: Vec<String> = Vec::new();
        let mut prev = State::default();
        for (i, sv) in input["states"].as_array().unwrap().iter().enumerate() {
            let s = state(sv);
            board.set_view(c, &s);
            let packs = s
                .claims
                .iter()
                .map(|cl| cl.pack.clone())
                .chain(s.panels.iter().map(|p| p.pack.clone()));
            for pack in packs {
                if !joined.contains(&pack) {
                    board.join(&pack, joined.len() as u16, Rank::Pack);
                    joined.push(pack);
                }
            }
            for cl in &s.claims {
                board.set_rank(&cl.pack, cl.rank);
            }
            for cl in &prev.claims {
                if !s
                    .claims
                    .iter()
                    .any(|n| n.pack == cl.pack && n.slot == cl.slot)
                {
                    board.release(&cl.pack, cl.slot.name());
                }
            }
            for p in &prev.panels {
                if !s.panels.iter().any(|n| n.key() == p.key()) {
                    board.release(&p.pack, &p.name);
                }
            }
            for cl in &s.claims {
                if !prev.claims.contains(cl) {
                    board.take(&cl.pack, cl.slot, cl.how);
                }
            }
            for p in &s.panels {
                if !prev.panels.contains(p) {
                    board.panel(p.clone());
                }
            }
            // A vector gives the calls from one state to the next only; the
            // calls that build the first state (a pack told it lost to a
            // higher rank after its own take said yes) are not in it.
            let got = events_json(board.take_events());
            let Some(expect) = want[i].get("events").cloned() else {
                prev = s;
                continue;
            };
            if got != expect {
                failed.push(format!(
                    "{} state {i}\n  want {expect}\n  got  {got}",
                    case["id"]
                ));
            }
            ran += 1;
            prev = s;
        }
    }
    let with_events = file["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["expect"]["ok"]["results"].as_array())
        .flatten()
        .filter(|r| r.get("events").is_some())
        .count();
    assert!(with_events > 0);
    assert_eq!(ran, with_events, "every state with calls was compared");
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

/// A client that draws its own parts in boxes asks for room round them
/// (`State::margin`): a pack panel the client places keeps that far from
/// every slot the client still places (#523), but none round an empty
/// slot or the kill notice.
#[test]
fn default_panels_keep_the_margin_round_the_client_s_slots() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let c = classic(&file["cases"][0]["input"]);
    let panel = Panel {
        pack: "p".into(),
        name: "score".into(),
        w: 100,
        h: 40,
        min: (100, 40),
        max: (100, 40),
        place: Place {
            anchor: Anchor::BR,
            dx: 0,
            dy: 0,
        },
        boxed: false,
    };
    let with = |margin: i32| State {
        panels: vec![panel.clone()],
        margin,
        ..State::default()
    };
    let grown = |r: &Rect, m: i32| Rect::new(r.x - m, r.y - m, r.w + 2 * m, r.h + 2 * m);
    let (plain, kept) = (resolve(&c, &with(0)), resolve(&c, &with(8)));
    let at = |r: &Resolved| r.panels[0].1.rect;
    for slot in &kept.slots {
        if slot.shown && slot.rect.w > 0 && slot.rect.h > 0 {
            let room = grown(&slot.rect, 8);
            assert!(
                !room.overlaps(&at(&kept)),
                "{:?} clear of {room:?}",
                at(&kept)
            );
        }
    }
    assert_ne!(at(&plain), at(&kept), "the margin moved it");

    // No room is kept round an empty slot (a closed list) or the kill
    // notice, which the client never boxes: a panel on either stays put.
    let mut c = c;
    c.rects[Slot::StatBox as usize] = Rect::new(0, 0, 0, 0);
    let note = c.rects[Slot::CentreNote as usize];
    for (anchor, over) in [(Anchor::TL, None), (Anchor::MC, Some(note))] {
        let mut p = panel.clone();
        p.place = Place {
            anchor,
            dx: 0,
            dy: over.map_or(0, |n| n.y + n.h / 2 - c.screen.1 / 2),
        };
        let st = State {
            panels: vec![p],
            margin: 8,
            ..State::default()
        };
        let r = at(&resolve(&c, &st));
        match over {
            None => assert_eq!(
                (r.x, r.y),
                (0, 0),
                "{anchor:?}: not moved for the empty list"
            ),
            Some(n) => assert!(
                r.overlaps(&n),
                "{anchor:?}: {r:?} stays over the notice {n:?}"
            ),
        }
    }
}
