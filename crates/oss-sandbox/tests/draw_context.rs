#![cfg(feature = "lua")]
//! The drawing context's functions are made once per script and layer, and a
//! drawing call's options are read in one pass. These check that neither
//! changes what a pack sees.

use std::collections::BTreeMap;

use oss_sandbox::client::{ClientApi, ClientState, Screen};
use oss_sandbox::graphics::Style;
use oss_sandbox::{Effect, ErrorClass, Layer, Limits, Outcome, Script};

fn load(api_version: u8, src: &str) -> Script<ClientApi> {
    let limits = Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    };
    let api = ClientApi::new(ClientState {
        api_version,
        ..ClientState::default()
    });
    let (script, out) = Script::load(api, src.as_bytes(), BTreeMap::new(), limits, 0);
    assert!(out.result.is_ok(), "{out:?}");
    script
}

fn draw(script: &mut Script<ClientApi>, now: u64) -> Outcome {
    script.draw(Layer::Hud, Screen::new(640.0, 480.0, 1.0), now)
}

fn message(out: &Outcome) -> String {
    match &out.result {
        Err(f) => f.message.clone(),
        Ok(_) => panic!("no error: {out:?}"),
    }
}

fn styles(out: &Outcome) -> Vec<Style> {
    out.effects
        .iter()
        .filter_map(|e| match e {
            Effect::Draw { style: Some(s), .. } => Some((**s).clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_context_saved_from_one_run_fails_in_the_next_run_of_the_same_hook() {
    for api in [1, 2] {
        for call in ["saved.line(0, 0, 1, 1)", "saved.text_width('x')"] {
            let src = format!(
                "local saved
                 function on_draw_hud(ui)
                   if saved then {call} end
                   saved = ui
                 end"
            );
            let mut pack = load(api, &src);
            assert!(draw(&mut pack, 0).result.is_ok());
            let out = draw(&mut pack, 10);
            assert_eq!(out.error(), Some(ErrorClass::Runtime), "API {api}: {call}");
            assert!(
                message(&out).contains("valid only during its hook"),
                "API {api}: {call}: {out:?}"
            );
        }
    }
}

#[test]
fn each_run_gets_a_fresh_ui_table() {
    for api in [1, 2] {
        let mut pack = load(
            api,
            "local last
             function on_draw_hud(ui)
               assert(ui ~= last, 'the same table twice')
               assert(ui.mine == nil, 'a field from the last run')
               ui.mine = true
               last = ui
             end",
        );
        for now in [0, 10, 20] {
            let out = draw(&mut pack, now);
            assert!(out.result.is_ok(), "API {api}: {out:?}");
        }
    }
}

#[test]
fn the_draw_limit_counts_each_run_on_its_own() {
    for api in [1, 2] {
        let mut pack = load(
            api,
            "function on_draw_hud(ui) for i = 1, 1000 do ui.line(0, 0, i, i) end end",
        );
        for now in [0, 10, 20] {
            let out = draw(&mut pack, now);
            assert!(out.result.is_ok(), "API {api}: {out:?}");
            assert_eq!(out.effects.len(), 1000);
        }
        let mut over = load(
            api,
            "function on_draw_hud(ui) for i = 1, 1001 do ui.line(0, 0, i, i) end end",
        );
        assert_eq!(draw(&mut over, 0).error(), Some(ErrorClass::Limit));
    }
}

#[test]
fn options_read_the_same_from_small_and_big_tables() {
    // More entries than are gathered up front, and keys that are not
    // options: other strings, long strings, numbers and booleans.
    let mut pack = load(
        2,
        "function on_draw_hud(ui)
           ui.line(0, 0, 1, 1, { alpha = 0.5, key = 'small', width = 3, junk = 1, [1] = 'x' })
           local big = { alpha = 0.25, key = 'big', width = 2 }
           for i = 1, 40 do big['extra' .. i] = i end
           big[string.rep('k', 100)] = 1
           big[true] = 1
           ui.line(0, 0, 1, 1, big)
           ui.line(0, 0, 1, 1)
           ui.line(0, 0, 1, 1, {})
         end",
    );
    let out = draw(&mut pack, 0);
    assert!(out.result.is_ok(), "{out:?}");
    let s = styles(&out);
    assert_eq!(s.len(), 4);
    assert_eq!(
        (s[0].alpha, s[0].key.as_deref(), s[0].width),
        (Some(0.5), Some("small"), Some(3.0))
    );
    assert_eq!(
        (s[1].alpha, s[1].key.as_deref(), s[1].width),
        (Some(0.25), Some("big"), Some(2.0))
    );
    assert_eq!(s[2], Style::default());
    assert_eq!(s[3], Style::default());
}

#[test]
fn option_errors_are_unchanged() {
    let cases = [
        // Not a table: the arguments before it are still checked first.
        ("ui.line(0, 0, 1, 1, 'red')", "opts must be a table"),
        (
            "ui.line('a', 0, 1, 1, 'red')",
            "ui.line: x1 must be a number",
        ),
        (
            "ui.line(0, 0, 1, 1, { alpha = 2 })",
            "opts.alpha must be from 0 to 1",
        ),
        (
            "ui.line(0, 0, 1, 1, { alpha = 2, blend = 'x' })",
            "opts.alpha must be from 0 to 1",
        ),
        (
            "ui.line(0, 0, 1, 1, { blend = 'x' })",
            "opts.blend must be normal or add",
        ),
        (
            "ui.text(0, 0, 'x', { color = 'pink' })",
            "opts.color must be a colour name",
        ),
        (
            "ui.text(0, 0, 'x', { align = 'up' })",
            "opts.align must be left, center or right",
        ),
        (
            "ui.rect(0, 0, 1, 1, { fill = 1 })",
            "opts.fill must be true or false",
        ),
        (
            "ui.line(0, 0, 1, 1, { follow = 3 })",
            "opts.follow must be on the world or under layer",
        ),
    ];
    for (call, want) in cases {
        let mut pack = load(2, &format!("function on_draw_hud(ui) {call} end"));
        let out = draw(&mut pack, 0);
        assert!(message(&out).contains(want), "{call}: {out:?}");
        // The same table, padded past what is gathered up front.
        if call.contains('{') {
            let padded = call.replacen('{', "pad{", 1);
            let src = format!(
                "local function pad(t) for i = 1, 40 do t['extra' .. i] = i end return t end
                 function on_draw_hud(ui) {padded} end"
            );
            let mut pack = load(2, &src);
            let out = draw(&mut pack, 0);
            assert!(message(&out).contains(want), "padded {call}: {out:?}");
        }
    }
}

#[test]
fn a_pack_that_replaces_next_or_pairs_still_draws() {
    for api in [1, 2] {
        for globals in [
            "next = 5",
            "pairs = 5",
            "next = nil pairs = nil ipairs = nil",
            // A replacement that would see the context's own tables.
            "local real = next seen = 0 \
             next = function(t, k) seen = seen + 1 return real(t, k) end \
             pairs = function(t) seen = seen + 1 return real, t, nil end",
        ] {
            let src = format!(
                "{globals}
                 function on_draw_hud(ui)
                   ui.line(0, 0, 1, 1)
                   ui.text(0, 0, 'x')
                   assert(ui.width == 640 and ui.height == 480, 'the size')
                   assert(seen == nil or seen == 0, 'the pack saw the context being made')
                 end"
            );
            let mut pack = load(api, &src);
            for now in [0, 10] {
                let out = draw(&mut pack, now);
                assert!(out.result.is_ok(), "API {api}, {globals}: {out:?}");
                assert_eq!(out.effects.len(), 2, "API {api}, {globals}");
            }
        }
    }
}
