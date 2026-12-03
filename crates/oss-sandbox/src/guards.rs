//! The string and pattern guards: the `string` and `table.concat` functions a
//! script gets, each checking its sizes before the engine does the work.

use std::cell::Cell;
use std::rc::Rc;

use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue};

use crate::{MAX_PATTERN, MAX_PATTERN_COST, MAX_STRING, MAX_SUBJECT, limit};

/// The guarded `string` functions, as one table. The sandbox puts one copy in
/// each script's `string` and another, which only the host holds, behind the
/// string metatable.
pub(crate) fn string_functions(
    lua: &Lua,
    orig: &Table,
) -> mlua::Result<Vec<(&'static str, Function)>> {
    let mut out = Vec::new();
    for name in ["byte", "char", "len", "lower", "reverse", "sub", "upper"] {
        out.push((name, orig.raw_get::<Function>(name)?));
    }
    out.push(("rep", rep(lua, orig.raw_get("rep")?)?));
    out.push(("format", format(lua, orig.raw_get("format")?)?));
    out.push(("find", find(lua, orig.raw_get("find")?)?));
    out.push(("match", matcher(lua, orig.raw_get("match")?, false)?));
    out.push(("gmatch", matcher(lua, orig.raw_get("gmatch")?, true)?));
    out.push(("gsub", gsub(lua, orig.raw_get("gsub")?)?));
    Ok(out)
}

/// The length of a string argument, as Lua would coerce it, or `None` when it
/// is not a string or number (the original function then raises its own error).
fn str_len(lua: &Lua, v: Option<&LuaValue>) -> Option<usize> {
    match v? {
        LuaValue::String(s) => Some(s.as_bytes().len()),
        v @ (LuaValue::Integer(_) | LuaValue::Number(_)) => lua
            .coerce_string(v.clone())
            .ok()
            .flatten()
            .map(|s| s.as_bytes().len()),
        _ => None,
    }
}

fn str_bytes(lua: &Lua, v: Option<&LuaValue>) -> Option<Vec<u8>> {
    match v? {
        LuaValue::String(s) => Some(s.as_bytes().to_vec()),
        v @ (LuaValue::Integer(_) | LuaValue::Number(_)) => lua
            .coerce_string(v.clone())
            .ok()
            .flatten()
            .map(|s| s.as_bytes().to_vec()),
        _ => None,
    }
}

/// A size argument as Lua reads it: a number, or a string that converts to
/// one (`string.rep('x', '9')` repeats nine times).
fn number(lua: &Lua, v: Option<&LuaValue>) -> Option<f64> {
    match v? {
        LuaValue::Integer(i) => Some(*i as f64),
        LuaValue::Number(n) => Some(*n),
        v @ LuaValue::String(_) => lua.coerce_number(v.clone()).ok().flatten(),
        _ => None,
    }
}

fn truthy(v: Option<&LuaValue>) -> bool {
    !matches!(
        v,
        None | Some(LuaValue::Nil) | Some(LuaValue::Boolean(false))
    )
}

/// Refuses a result over the string limit.
fn check_result(len: usize, what: &str) -> mlua::Result<()> {
    if len > MAX_STRING {
        return Err(limit(format!("{what}: result over {MAX_STRING} bytes")));
    }
    Ok(())
}

fn rep(lua: &Lua, orig: Function) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: MultiValue| {
        let s = args.front();
        let n = args.get(1);
        if let (Some(len), Some(count)) = (str_len(lua, s), number(lua, n)) {
            if len == 0 || count < 1.0 {
                return Ok(MultiValue::from_vec(vec![LuaValue::String(
                    lua.create_string("")?,
                )]));
            }
            if len as f64 * count.floor() > MAX_STRING as f64 {
                return Err(limit(format!("string.rep: result over {MAX_STRING} bytes")));
            }
        }
        // The separator Lua 5.2+ accepts is not part of the common subset.
        let two: Vec<LuaValue> = args.iter().take(2).cloned().collect();
        orig.call::<MultiValue>(MultiValue::from_vec(two))
    })
}

fn format(lua: &Lua, orig: Function) -> mlua::Result<Function> {
    lua.create_function(move |_, args: MultiValue| {
        let out = orig.call::<MultiValue>(args)?;
        if let Some(LuaValue::String(s)) = out.front() {
            check_result(s.as_bytes().len(), "string.format")?;
        }
        Ok(out)
    })
}

/// Checks a pattern and subject against the pattern guards.
pub(crate) fn check_pattern(pattern: &[u8], subject_len: usize, gmatch: bool) -> mlua::Result<()> {
    if pattern.len() > MAX_PATTERN {
        return Err(limit(format!("pattern longer than {MAX_PATTERN} bytes")));
    }
    if subject_len > MAX_SUBJECT {
        return Err(limit(format!(
            "pattern subject longer than {MAX_SUBJECT} bytes"
        )));
    }
    if pattern_cost(pattern, subject_len, gmatch) > MAX_PATTERN_COST {
        return Err(limit("pattern too costly for this subject"));
    }
    Ok(())
}

/// `n ^ (u + a) × 2 ^ o`, the sandbox page's bound on a pattern's worst case.
pub(crate) fn pattern_cost(p: &[u8], subject_len: usize, gmatch: bool) -> f64 {
    let mut i = 0;
    let mut anchored = false;
    if !gmatch && p.first() == Some(&b'^') {
        anchored = true;
        i = 1;
    }
    let (mut unbounded, mut optional) = (0i32, 0i32);
    while i < p.len() {
        match p[i] {
            b'(' | b')' => {
                i += 1;
                continue;
            }
            b'$' if i + 1 == p.len() => {
                i += 1;
                continue;
            }
            b'%' => match p.get(i + 1) {
                Some(b'b') => {
                    i += 4;
                    continue;
                }
                Some(b'f') => {
                    i = set_end(p, i + 2);
                    continue;
                }
                Some(_) => i += 2,
                None => i += 1,
            },
            b'[' => i = set_end(p, i),
            _ => i += 1,
        }
        match p.get(i) {
            Some(b'*' | b'+' | b'-') => {
                unbounded += 1;
                i += 1;
            }
            Some(b'?') => {
                optional += 1;
                i += 1;
            }
            _ => {}
        }
    }
    let a = if anchored { 0 } else { 1 };
    (subject_len.max(1) as f64).powi(unbounded + a) * 2f64.powi(optional)
}

/// The index just past the `[...]` set starting at `i`, read as Lua reads it:
/// the first character (after a `^`) is always part of the set.
fn set_end(p: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    if p.get(j) == Some(&b'^') {
        j += 1;
    }
    loop {
        let Some(&c) = p.get(j) else { return p.len() };
        j += 1;
        if c == b'%' {
            j += 1;
        }
        match p.get(j) {
            None => return p.len(),
            Some(b']') => return j + 1,
            Some(_) => {}
        }
    }
}

/// Guards the pattern of a call, or leaves the call to raise its own type error.
fn guard_args(lua: &Lua, args: &MultiValue, gmatch: bool) -> mlua::Result<()> {
    let n = str_len(lua, args.front());
    let p = str_bytes(lua, args.get(1));
    if let (Some(n), Some(p)) = (n, p) {
        check_pattern(&p, n, gmatch)?;
    }
    Ok(())
}

fn find(lua: &Lua, orig: Function) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: MultiValue| {
        if !truthy(args.get(3)) {
            guard_args(lua, &args, false)?;
        }
        orig.call::<MultiValue>(args)
    })
}

fn matcher(lua: &Lua, orig: Function, gmatch: bool) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: MultiValue| {
        guard_args(lua, &args, gmatch)?;
        orig.call::<MultiValue>(args)
    })
}

fn gsub(lua: &Lua, orig: Function) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: MultiValue| {
        guard_args(lua, &args, false)?;
        let (Some(n), Some(pattern)) = (str_len(lua, args.front()), str_bytes(lua, args.get(1)))
        else {
            return orig.call::<MultiValue>(args);
        };
        let mut args = args;
        match args.get(2).cloned() {
            Some(repl @ (LuaValue::String(_) | LuaValue::Integer(_) | LuaValue::Number(_))) => {
                let repl = str_bytes(lua, Some(&repl)).unwrap_or_default();
                // Count the matches first: the subject is small, so this is cheap.
                let mut count_args: Vec<LuaValue> = args.iter().take(2).cloned().collect();
                count_args.push(LuaValue::String(lua.create_string("%0")?));
                if let Some(max) = args.get(3) {
                    count_args.push(max.clone());
                }
                let counted = orig.call::<MultiValue>(MultiValue::from_vec(count_args))?;
                let count = number(lua, counted.get(1)).unwrap_or(0.0);
                let bound = gsub_bound(n, count, &repl, &pattern);
                if bound > MAX_STRING as f64 {
                    return Err(limit(format!(
                        "string.gsub: result over {MAX_STRING} bytes"
                    )));
                }
            }
            Some(repl @ (LuaValue::Function(_) | LuaValue::Table(_))) => {
                let total = Rc::new(Cell::new(n));
                let wrapped = lua.create_function(move |lua, caps: MultiValue| {
                    let v: LuaValue = match &repl {
                        LuaValue::Function(f) => f
                            .call::<MultiValue>(caps)?
                            .into_iter()
                            .next()
                            .unwrap_or(LuaValue::Nil),
                        LuaValue::Table(t) => {
                            t.get(caps.front().cloned().unwrap_or(LuaValue::Nil))?
                        }
                        _ => LuaValue::Nil,
                    };
                    if let Some(len) = str_len(lua, Some(&v)) {
                        total.set(total.get().saturating_add(len));
                        check_result(total.get(), "string.gsub")?;
                    }
                    Ok(v)
                })?;
                if let Some(slot) = args.get_mut(2) {
                    *slot = LuaValue::Function(wrapped);
                }
            }
            _ => {}
        }
        let out = orig.call::<MultiValue>(args)?;
        if let Some(LuaValue::String(s)) = out.front() {
            check_result(s.as_bytes().len(), "string.gsub")?;
        }
        Ok(out)
    })
}

/// An upper bound on a string replacement's result: the unmatched subject, the
/// literal text of each replacement, and each capture reference, whose text
/// across all matches is at most the subject (matches do not overlap), plus
/// room for position captures.
fn gsub_bound(n: usize, count: f64, repl: &[u8], pattern: &[u8]) -> f64 {
    let (mut literal, mut refs) = (0usize, 0usize);
    let mut i = 0;
    while i < repl.len() {
        if repl[i] == b'%' && i + 1 < repl.len() {
            if repl[i + 1].is_ascii_digit() {
                refs += 1;
            } else {
                literal += 1;
            }
            i += 2;
        } else {
            literal += 1;
            i += 1;
        }
    }
    let positions = if pattern.windows(2).any(|w| w == b"()") {
        24.0
    } else {
        0.0
    };
    n as f64 + count * literal as f64 + refs as f64 * (n as f64 + count * positions)
}

/// The guarded `table.concat`.
pub(crate) fn concat(lua: &Lua, orig: Function) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: MultiValue| {
        if let Some(LuaValue::Table(t)) = args.front() {
            let sep = match args.get(1) {
                None | Some(LuaValue::Nil) => Some(0),
                v => str_len(lua, v),
            };
            let first = match args.get(2) {
                None | Some(LuaValue::Nil) => Some(1.0),
                v => number(lua, v),
            };
            let last = match args.get(3) {
                None | Some(LuaValue::Nil) => Some(t.raw_len() as f64),
                v => number(lua, v),
            };
            if let (Some(sep), Some(first), Some(last)) = (sep, first, last) {
                // Luau reads these as 32-bit ints, and an out-of-range one
                // converts differently on each CPU; refuse it the same way on all.
                let int = |v: f64| {
                    (v.is_finite() && v.abs() <= i32::MAX as f64).then(|| v.floor() as i64)
                };
                let (Some(first), Some(last)) = (int(first), int(last)) else {
                    return Err(mlua::Error::runtime("table.concat: index out of range"));
                };
                let mut total = 0f64;
                let mut parts = 0f64;
                let mut i = first;
                while i <= last {
                    let v: LuaValue = t.raw_get(i)?;
                    match str_len(lua, Some(&v)) {
                        Some(len) => total += len as f64,
                        // Not a string: the original raises its own error.
                        None => return orig.call::<MultiValue>(args),
                    }
                    parts += 1.0;
                    if total + (parts - 1.0) * sep as f64 > MAX_STRING as f64 {
                        return Err(limit(format!(
                            "table.concat: result over {MAX_STRING} bytes"
                        )));
                    }
                    i += 1;
                }
            }
        }
        orig.call::<MultiValue>(args)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_matches_the_spec_examples() {
        // One quantifier anywhere in a 2 KiB subject is allowed.
        assert!(pattern_cost(b"a*b", 2048, false) <= MAX_PATTERN_COST);
        // An anchored trim works up to about 215 bytes.
        assert!(pattern_cost(b"^%s*(.-)%s*$", 215, false) <= MAX_PATTERN_COST);
        assert!(pattern_cost(b"^%s*(.-)%s*$", 216, false) > MAX_PATTERN_COST);
        // gmatch never anchors.
        assert_eq!(pattern_cost(b"^a*", 10, true), 100.0);
        assert_eq!(pattern_cost(b"^a*", 10, false), 10.0);
    }

    #[test]
    fn items_are_read_as_lua_reads_them() {
        // An escaped quantifier is a literal; a set is one item.
        assert_eq!(pattern_cost(b"%*[+*]", 100, false), 100.0);
        // `%b` and `%f` are not quantifiable; a final `$` is not an item.
        assert_eq!(pattern_cost(b"%b()%f[%w]x$", 100, false), 100.0);
        // A `]` first in a set belongs to the set.
        assert_eq!(pattern_cost(b"[]a]*", 100, false), 10_000.0);
        assert_eq!(pattern_cost(b"a?b?", 1, false), 4.0);
    }
}
