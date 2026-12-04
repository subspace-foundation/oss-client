//! Plain values that cross between a script and its host.

use std::collections::BTreeMap;

#[cfg(feature = "lua")]
use mlua::{Lua, MultiValue};

#[cfg(feature = "lua")]
/// How deep [`Value::from_lua`] follows nested tables; deeper ones become `Nil`.
const MAX_DEPTH: usize = 32;

#[cfg(feature = "lua")]
/// How many table entries [`Value::from_lua`] converts in one value, in all.
const MAX_ENTRIES: usize = 65_536;

/// A plain value: what hosts pass to a script and get back from it. Functions,
/// userdata and anything else that is not plain data never cross; converting
/// one gives `Nil`.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `nil`.
    Nil,
    /// A boolean.
    Bool(bool),
    /// A number. Luau has one number type, so integers are whole floats.
    Number(f64),
    /// A string of raw bytes.
    String(Vec<u8>),
    /// A table whose keys are exactly `1..n` (an empty table is an empty array).
    Array(Vec<Value>),
    /// Any other table, with its keys converted to strings.
    Object(BTreeMap<String, Value>),
}

impl Value {
    /// A string value from text.
    pub fn str(s: &str) -> Self {
        Self::String(s.as_bytes().to_vec())
    }

    /// The value as text, if it is a string of valid UTF-8.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    /// The value as a number, if it is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }

    #[cfg(feature = "lua")]
    /// Converts a Lua value. Tables are read raw (no metamethods run).
    pub fn from_lua(v: &mlua::Value) -> Self {
        let mut budget = MAX_ENTRIES;
        convert(v, 0, &mut budget)
    }

    #[cfg(feature = "lua")]
    /// Converts all of a call's return values.
    pub fn from_multi(values: &MultiValue) -> Vec<Self> {
        let mut budget = MAX_ENTRIES;
        values.iter().map(|v| convert(v, 0, &mut budget)).collect()
    }

    #[cfg(feature = "lua")]
    /// Builds the Lua value.
    pub fn to_lua(&self, lua: &Lua) -> mlua::Result<mlua::Value> {
        Ok(match self {
            Self::Nil => mlua::Value::Nil,
            Self::Bool(b) => mlua::Value::Boolean(*b),
            Self::Number(n) => mlua::Value::Number(*n),
            Self::String(b) => mlua::Value::String(lua.create_string(b)?),
            Self::Array(items) => {
                let t = lua.create_table_with_capacity(items.len(), 0)?;
                for (i, item) in items.iter().enumerate() {
                    t.raw_set(i + 1, item.to_lua(lua)?)?;
                }
                mlua::Value::Table(t)
            }
            Self::Object(map) => {
                let t = lua.create_table_with_capacity(0, map.len())?;
                for (k, item) in map {
                    t.raw_set(k.as_str(), item.to_lua(lua)?)?;
                }
                mlua::Value::Table(t)
            }
        })
    }
}

#[cfg(feature = "lua")]
fn convert(v: &mlua::Value, depth: usize, budget: &mut usize) -> Value {
    match v {
        mlua::Value::Nil => Value::Nil,
        mlua::Value::Boolean(b) => Value::Bool(*b),
        mlua::Value::Integer(i) => Value::Number(*i as f64),
        mlua::Value::Number(n) => Value::Number(*n),
        mlua::Value::String(s) => Value::String(s.as_bytes().to_vec()),
        mlua::Value::Table(t) if depth < MAX_DEPTH => {
            let mut entries = Vec::new();
            for pair in t.pairs::<mlua::Value, mlua::Value>() {
                let Ok((k, v)) = pair else { break };
                if *budget == 0 {
                    break;
                }
                *budget -= 1;
                entries.push((k, v));
            }
            let n = entries.len();
            let is_array = entries.iter().all(|(k, _)| match k {
                mlua::Value::Integer(i) => *i >= 1 && (*i as usize) <= n,
                mlua::Value::Number(f) => f.fract() == 0.0 && *f >= 1.0 && (*f as usize) <= n,
                _ => false,
            });
            if is_array {
                let mut items = vec![Value::Nil; n];
                for (k, v) in &entries {
                    let i = match k {
                        mlua::Value::Integer(i) => *i as usize,
                        mlua::Value::Number(f) => *f as usize,
                        _ => continue,
                    };
                    items[i - 1] = convert(v, depth + 1, budget);
                }
                Value::Array(items)
            } else {
                let mut map = BTreeMap::new();
                for (k, v) in &entries {
                    let key = match k {
                        mlua::Value::String(s) => s.to_string_lossy(),
                        mlua::Value::Integer(i) => i.to_string(),
                        mlua::Value::Number(f) => f.to_string(),
                        mlua::Value::Boolean(b) => b.to_string(),
                        _ => continue,
                    };
                    map.insert(key, convert(v, depth + 1, budget));
                }
                Value::Object(map)
            }
        }
        _ => Value::Nil,
    }
}
