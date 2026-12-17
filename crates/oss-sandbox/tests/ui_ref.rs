#![cfg(feature = "lua")]

use oss_sandbox::client::{ClientApi, ClientState, Screen, hud_refs_changes, publish_hud_refs};
use oss_sandbox::{DrawOp, Effect, ErrorClass, Layer, Limits, Script, Value};
use serde_json::Value as Json;

fn load(api_version: u8, source: &str) -> Script<ClientApi> {
    let api = ClientApi::new(ClientState {
        api_version,
        ..ClientState::default()
    });
    let limits = Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    };
    let (script, out) = Script::load(api, source.as_bytes(), Default::default(), limits, 0);
    assert!(out.result.unwrap().is_empty() && out.effects.is_empty());
    script
}

fn run(case: &Json, api: u8) {
    let input = &case["input"];
    let id = &case["id"];
    let mut script = load(api, input["source"].as_str().unwrap());
    let step = &input["steps"][0];
    let ui = &step["args"][0]["ui"];
    let number = |v: &Json| v.as_f64().unwrap();
    let screen = Screen::new(
        number(&ui["width"]),
        number(&ui["height"]),
        number(&ui["scale"]),
    );
    if let Some(refs) = ui["refs"].as_object() {
        let names = [
            "top_left",
            "center",
            "bottom_right",
            "stat_box",
            "specials_top",
            "specials_bottom",
            "energy_below",
            "chat_top",
            "radar",
            "radar_text",
            "weapons_top",
            "weapons_bottom",
        ];
        let points = names.map(|name| match refs.get(name) {
            Some(p) => (number(&p[0]) as f32, number(&p[1]) as f32),
            None => (0.0, 0.0),
        });
        publish_hud_refs(points, number(&refs["energy_below"][2]) as f32);
    }
    let layer = match step["call"].as_str().unwrap() {
        "on_draw_hud" => Layer::Hud,
        "on_draw_world" => Layer::World,
        other => panic!("{other}"),
    };
    let out = script.draw(layer, screen, 0);
    let want = &case["expect"]["ok"]["steps"][0];
    if want["error"] == "runtime" {
        assert_eq!(out.error(), Some(ErrorClass::Runtime), "{id}");
        return;
    }
    let values: Vec<_> = want["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| match v {
            Json::Bool(b) => Value::Bool(*b),
            _ => Value::Number(number(v)),
        })
        .collect();
    assert_eq!(out.result.unwrap(), values, "{id}");
    let effects = want["effects"].as_array().unwrap();
    assert_eq!(out.effects.len(), effects.len(), "{id}");
    for (got, expected) in out.effects.iter().zip(effects) {
        let Effect::Draw {
            layer: Layer::Hud,
            op:
                DrawOp::Rect {
                    x,
                    y,
                    w,
                    h,
                    color,
                    fill,
                },
            ..
        } = got
        else {
            panic!("{id}: {got:?}");
        };
        let rect = &expected["ui"];
        assert_eq!(rect["op"], "rect");
        assert_eq!(
            [*x, *y, *w, *h],
            ["x", "y", "w", "h"].map(|k| number(&rect[k]))
        );
        assert_eq!(color.unwrap().name(), rect["color"]);
        assert_eq!(*fill, rect["fill"].as_bool());
    }
}

#[test]
fn ui_ref_vectors() {
    let file: Json =
        serde_json::from_str(include_str!("vectors/lua-client-api/ui-ref.json")).unwrap();
    for case in file["cases"].as_array().unwrap() {
        for api in [1, 2] {
            // Each test host starts without a published frame.
            std::thread::scope(|scope| scope.spawn(|| run(case, api)).join().unwrap());
        }
    }
}

#[test]
fn energy_follows_the_latest_frame() {
    let mut script = load(
        2,
        "function on_draw_hud(ui) return ui.ref('energy_below') end",
    );
    let screen = Screen::new(1440.0, 900.0, 1.0);
    for (now, y, half) in [(0, 28.0, 240.0), (10, 12.0, 0.0)] {
        let mut points = [(0.0, 0.0); 12];
        points[6] = (720.0, y);
        publish_hud_refs(points, half);
        let out = script.draw(Layer::Hud, screen, now);
        assert_eq!(
            out.result.unwrap(),
            [720.0, y as f64, half as f64].map(Value::Number)
        );
        assert!(!script.api().read_live(), "ui.ref is not a live read");
    }
}

/// A change of the published points counts once; the same points again don't.
#[test]
fn a_change_of_the_points_is_counted_once() {
    let mut points = [(0.0, 0.0); 12];
    points[6] = (720.0, 28.0);
    publish_hud_refs(points, 240.0);
    let seen = hud_refs_changes();
    publish_hud_refs(points, 240.0);
    assert_eq!(hud_refs_changes(), seen);
    publish_hud_refs(points, 0.0);
    assert_eq!(hud_refs_changes(), seen + 1);
    points[6] = (720.0, 12.0);
    publish_hud_refs(points, 0.0);
    assert_eq!(hud_refs_changes(), seen + 2);
}
