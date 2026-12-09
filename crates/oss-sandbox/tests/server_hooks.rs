#![cfg(feature = "lua")]
//! The hooks another profile builds on: a stored function called as one
//! budgeted call (`Script::call_function`), and the profile's own effects
//! kept in order with `print` (`Effect::Host`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use oss_sandbox::mlua::{Function, Lua, MultiValue, Table};
use oss_sandbox::{Api, Effect, ErrorClass, Host, Limits, Script};

const KEY: &str = "test.handlers";

/// A profile with `keep(fn)`, which stores a function, and `note(text)`,
/// which records an effect of its own.
#[derive(Clone, Default)]
struct Keeper {
    notes: Rc<RefCell<Vec<String>>>,
}

impl Api for Keeper {
    fn install(&self, lua: &Lua, env: &Table, host: &Host) -> oss_sandbox::mlua::Result<()> {
        let kept = lua.create_table()?;
        lua.set_named_registry_value(KEY, kept.clone())?;
        env.raw_set(
            "keep",
            lua.create_function(move |_, f: Function| kept.raw_push(f))?,
        )?;
        let (notes, host) = (self.notes.clone(), host.clone());
        env.raw_set(
            "note",
            lua.create_function(move |_, text: String| {
                let mut n = notes.borrow_mut();
                n.push(text);
                host.effect(Effect::Host((n.len() - 1) as u64));
                Ok(())
            })?,
        )?;
        Ok(())
    }
}

fn limits() -> Limits {
    Limits {
        wall_per_second: None,
        call_time: None,
        ..Limits::default()
    }
}

fn kept(lua: &Lua, i: usize) -> oss_sandbox::mlua::Result<Function> {
    let t: Table = lua.named_registry_value(KEY)?;
    t.raw_get(i)
}

fn load(src: &str) -> (Script<Keeper>, Keeper) {
    let api = Keeper::default();
    let (script, out) = Script::load(api.clone(), src.as_bytes(), BTreeMap::new(), limits(), 0);
    assert!(out.result.is_ok(), "{:?}", out.result);
    (script, api)
}

#[test]
fn a_stored_function_runs_with_its_arguments() {
    let (mut s, _) = load("keep(function(a, b) return a + b end)");
    let out = s.call_function(0, |lua| {
        Ok((
            kept(lua, 1)?,
            MultiValue::from_vec(vec![
                oss_sandbox::mlua::Value::Number(2.0),
                oss_sandbox::mlua::Value::Number(3.0),
            ]),
        ))
    });
    assert_eq!(out.result.unwrap(), vec![oss_sandbox::Value::Number(5.0)]);
}

#[test]
fn host_effects_stay_in_order_with_prints() {
    let (mut s, api) = load("keep(function() print('a') note('b') print('c') note('d') end)");
    let out = s.call_function(0, |lua| Ok((kept(lua, 1)?, MultiValue::new())));
    assert!(out.result.is_ok());
    assert_eq!(
        out.effects,
        vec![
            Effect::Print("a".into()),
            Effect::Host(0),
            Effect::Print("c".into()),
            Effect::Host(1),
        ]
    );
    assert_eq!(*api.notes.borrow(), vec!["b".to_owned(), "d".to_owned()]);
}

#[test]
fn a_runaway_stored_function_is_budget_and_three_disable_the_script() {
    let (mut s, _) = load("keep(function() while true do end end)");
    for t in 0..3 {
        let out = s.call_function(t, |lua| Ok((kept(lua, 1)?, MultiValue::new())));
        assert_eq!(out.error(), Some(ErrorClass::Budget));
    }
    assert!(!s.is_running());
    let out = s.call_function(3, |lua| Ok((kept(lua, 1)?, MultiValue::new())));
    assert_eq!(out.error(), Some(ErrorClass::Disabled));
}

#[test]
fn an_error_picking_the_function_is_a_runtime_error() {
    let (mut s, _) = load("-- nothing kept");
    let out = s.call_function(0, |lua| Ok((kept(lua, 1)?, MultiValue::new())));
    assert_eq!(out.error(), Some(ErrorClass::Runtime));
    assert!(s.is_running(), "a runtime error is not an overrun");
}
