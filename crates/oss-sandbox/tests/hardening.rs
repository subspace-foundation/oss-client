#![cfg(feature = "lua")]
//! Sandbox cases beyond the spec vectors: ways around a guard that the
//! vectors do not try.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use oss_sandbox::client::{ClientApi, ClientState};
use oss_sandbox::{Common, Effect, ErrorClass, Limits, Script, Value};

fn limits() -> Limits {
    Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    }
}

fn load(src: &str) -> (Script<Common>, oss_sandbox::Outcome) {
    Script::load(Common, src.as_bytes(), BTreeMap::new(), limits(), 0)
}

fn load_error(src: &str) -> Option<ErrorClass> {
    load(src).1.error()
}

#[test]
fn callbacks_inside_library_functions_are_budgeted() {
    // gsub callback, __tostring through print, __index through table.concat.
    assert_eq!(
        load_error("string.gsub('aaa', 'a', function() while true do end end)"),
        Some(ErrorClass::Budget)
    );
    assert_eq!(
        load_error("print(setmetatable({}, { __tostring = function() while true do end end }))"),
        Some(ErrorClass::Budget)
    );
    assert_eq!(
        load_error(
            "local t = setmetatable({}, { __index = function() while true do end end })\nreturn string.gsub('ab', '%a', t)"
        ),
        Some(ErrorClass::Budget)
    );
}

#[test]
fn a_function_replacement_cannot_build_a_huge_string() {
    let big = "local s = string.rep('b', 1000)\nreturn string.gsub(string.rep('a', 2000), 'a', function() return s end)";
    assert_eq!(load_error(big), Some(ErrorClass::Limit));
    let t = "local s = string.rep('b', 1000)\nreturn string.gsub(string.rep('a', 2000), 'a', { a = s })";
    assert_eq!(load_error(t), Some(ErrorClass::Limit));
    // Capture references are bounded by the subject, not over-counted.
    let refs = "local s = string.rep('ab ', 600)\nreturn #string.gsub(s, '(%a+)', '%1%1%1')";
    assert_eq!(load(refs).1.result.unwrap(), vec![Value::Number(4200.0)]);
}

#[test]
fn degenerate_sizes_return_at_once() {
    let started = Instant::now();
    assert_eq!(
        load("return #string.rep('', 1e15)").1.result.unwrap(),
        vec![Value::Number(0.0)]
    );
    assert_eq!(
        load_error("return table.concat({}, '', 1, 1e12)"),
        Some(ErrorClass::Runtime)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_string_metatable_and_engine_extras_are_out_of_reach() {
    let probe = "return type(buffer), type(vector), type(string.split), type(table.clone), type(table.freeze), type(math.clamp), type(rawget), type(getfenv)";
    let values = load(probe).1.result.unwrap();
    assert!(values.iter().all(|v| *v == Value::str("nil")), "{values:?}");
    // Replacing a function in the script's string table does not reach methods.
    assert_eq!(
        load("string.upper = nil\nreturn ('a'):upper()")
            .1
            .result
            .unwrap(),
        vec![Value::str("A")]
    );
}

#[test]
fn a_memory_error_does_not_poison_later_calls() {
    let (mut s, l) = load(
        "function hog() local t = {} for i = 1, 20 do t[i] = string.rep('a', 1048000) .. i end end\nfunction small() return #string.rep('x', 500000) end",
    );
    assert!(l.result.is_ok());
    assert_eq!(s.call("hog", &[], 0).error(), Some(ErrorClass::Memory));
    assert_eq!(
        s.call("small", &[], 1).result.unwrap(),
        vec![Value::Number(500000.0)]
    );
}

#[test]
fn a_disabled_pack_tells_why_and_stops_drawing_and_sending() {
    let api = ClientApi::new(ClientState {
        pack_idx: 4,
        ..Default::default()
    });
    let src = "function on_tick() oss.send('x') while true do end end";
    let (mut pack, l) = Script::load(api, src.as_bytes(), BTreeMap::new(), limits(), 0);
    assert!(l.result.is_ok());
    for t in [0, 10, 20] {
        assert_eq!(pack.tick(0.01, t).error(), Some(ErrorClass::Budget));
    }
    assert!(!pack.is_running());
    assert_eq!(pack.disabled().map(|f| f.class), Some(ErrorClass::Budget));
    let after = pack.tick(0.01, 30);
    assert_eq!(after.error(), Some(ErrorClass::Disabled));
    assert!(after.effects.is_empty());
}

#[test]
fn sends_carry_the_hosts_pack_index_only() {
    let api = ClientApi::new(ClientState {
        pack_idx: 7,
        ..Default::default()
    });
    // Tampering with the oss table or passing an index changes nothing.
    let src =
        "oss.pack_idx = 1\nlocal send = oss.send\nreturn send('a', 1), send('b', { pack_idx = 2 })";
    let (_, out) = Script::load(api, src.as_bytes(), BTreeMap::new(), limits(), 0);
    let sends: Vec<_> = out
        .effects
        .iter()
        .filter_map(|e| {
            if let Effect::Send { pack_idx, .. } = e {
                Some(*pack_idx)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(sends, vec![7, 7]);
}

/// A pack on the control index (a player's personal pack, pack-format
/// "Personal packs") has no channel: `oss.send` returns false and nothing
/// goes out.
#[test]
fn a_pack_on_the_control_index_sends_nothing() {
    let api = ClientApi::new(ClientState {
        pack_idx: oss_sandbox::client::CONTROL_PACK_IDX,
        ..Default::default()
    });
    let (_, out) = Script::load(api, b"return oss.send('a')", BTreeMap::new(), limits(), 0);
    assert_eq!(out.result.unwrap(), vec![Value::Bool(false)]);
    assert!(!out.effects.iter().any(|e| matches!(e, Effect::Send { .. })));
}

#[test]
fn numeric_strings_do_not_get_past_the_string_guards() {
    assert_eq!(
        load_error("return #string.rep('x', '2000000')"),
        Some(ErrorClass::Limit)
    );
    let concat = "local t = {}\nfor i = 1, 55 do t[i] = string.rep('z', 20000) end\nreturn #table.concat(t, '', '1', '55')";
    assert_eq!(load_error(concat), Some(ErrorClass::Limit));
    // Small numeric strings still work, as in Lua.
    assert_eq!(
        load("return string.rep('ab', '3')").1.result.unwrap(),
        vec![Value::str("ababab")]
    );
}

#[test]
fn print_is_capped_in_lines_and_bytes() {
    let (_, out) = load("local s = string.rep('p', 1000000)\nfor i = 1, 1000 do print(s, i) end");
    assert!(out.result.is_ok());
    let lines: Vec<&String> = out
        .effects
        .iter()
        .filter_map(|e| {
            if let Effect::Print(l) = e {
                Some(l)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(lines.len(), oss_sandbox::MAX_PRINTS_PER_SECOND as usize);
    assert!(lines.iter().all(|l| l.len() <= oss_sandbox::MAX_PRINT_LINE));
}

#[test]
fn draw_text_is_capped() {
    use oss_sandbox::client::Screen;
    use oss_sandbox::{DrawOp, Layer};
    let src = "function on_draw_hud(ui) ui.text(0, 0, string.rep('t', 1000000)) end";
    let (mut pack, _) = Script::load(
        ClientApi::default(),
        src.as_bytes(),
        BTreeMap::new(),
        limits(),
        0,
    );
    let out = pack.draw(Layer::Hud, Screen::new(640.0, 480.0, 1.0), 0);
    match &out.effects[..] {
        [
            Effect::Draw {
                op: DrawOp::Text { text, .. },
                ..
            },
        ] => assert_eq!(text.len(), oss_sandbox::client::MAX_DRAW_TEXT),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_call_past_its_wall_clock_time_ends_as_budget() {
    // Instruction budget off, so only the clock can stop it.
    let l = Limits {
        instructions: u64::MAX,
        call_time: Some(Duration::from_millis(5)),
        wall_per_second: None,
        ..Limits::default()
    };
    let started = Instant::now();
    let (_, out) = Script::load(Common, b"while true do end", BTreeMap::new(), l, 0);
    assert_eq!(out.error(), Some(ErrorClass::Budget));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn raising_the_memory_message_is_an_ordinary_error() {
    let out = load("local ok, e = pcall(error, 'not enough memory', 0)\nreturn ok, e").1;
    assert_eq!(
        out.result.unwrap(),
        vec![Value::Bool(false), Value::str("not enough memory")]
    );
}

#[test]
fn a_reload_with_files_swaps_them_only_when_it_takes_over() {
    let files = |v: &str| {
        BTreeMap::from([(
            "scripts/lib.lua".to_string(),
            format!("return '{v}'").into_bytes(),
        )])
    };
    let main = b"local lib = require('lib')\nfunction which() return lib end";
    let (mut s, l) = Script::load(Common, main, files("one"), limits(), 0);
    assert!(l.result.is_ok());
    assert_eq!(
        s.call("which", &[], 0).result.unwrap(),
        vec![Value::str("one")]
    );

    // A failed main chunk keeps the old version and its old files.
    let failed = s.try_reload(b"function (", Some(files("two")), 1);
    assert_eq!(
        failed.err().and_then(|o| o.error()),
        Some(ErrorClass::Syntax)
    );
    assert_eq!(
        s.call("which", &[], 1).result.unwrap(),
        vec![Value::str("one")]
    );

    // A good one takes over with the new files.
    assert!(s.try_reload(main, Some(files("two")), 2).is_ok());
    assert_eq!(
        s.call("which", &[], 2).result.unwrap(),
        vec![Value::str("two")]
    );
}
