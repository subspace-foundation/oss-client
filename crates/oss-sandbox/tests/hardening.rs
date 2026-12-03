//! Sandbox cases beyond the spec vectors: ways around a guard that the
//! vectors do not try.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use oss_sandbox::client::{ClientApi, ClientState};
use oss_sandbox::{Common, Effect, ErrorClass, Limits, Script, Value};

fn limits() -> Limits {
    Limits {
        cpu_per_second: None,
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
