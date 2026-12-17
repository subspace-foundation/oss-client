//! A test host's look (lua-client-api "Look"): a pack's settings and
//! variants as pack-format's `load_look` checks them, resolved as a client
//! does, from the player's overrides, the zone's `look.` keys and the
//! defaults.

use std::collections::BTreeMap;
use std::rc::Rc;

use oss_sandbox::Value;
use oss_sandbox::client::{Look, LookSet, LookSource, PackSettings};
use oss_session::look;

/// A look value in Lua's shape.
pub fn lua_value(v: &look::Value) -> Value {
    match v {
        look::Value::Color(s) | look::Value::Text(s) | look::Value::Id(s) => Value::str(s),
        look::Value::Int(i) | look::Value::Volume(i) => Value::Number(*i as f64),
        look::Value::Number(x) | look::Value::Scale(x) => Value::Number(*x),
        look::Value::Bool(b) => Value::Bool(*b),
        look::Value::Anchor(a) => Value::Object(BTreeMap::from([
            ("anchor".to_string(), Value::str(&a.anchor)),
            ("dx".to_string(), Value::Number(a.dx as f64)),
            ("dy".to_string(), Value::Number(a.dy as f64)),
        ])),
        look::Value::Teams(v) => Value::Array(v.iter().map(lua_value).collect()),
    }
}

/// The host's look of `loaded`, with the player's override of a key from
/// `override_of`.
pub fn source(
    loaded: look::Look,
    override_of: impl Fn(&str) -> Option<look::Toml> + 'static,
) -> LookSource {
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let f = move |held: Option<&PackSettings>| {
        let values: Vec<look::Value> = loaded
            .settings
            .iter()
            .map(|s| {
                let o = override_of(&s.key);
                look::resolve(s, &loaded.variants, held.map(|h| &h.entries), o.as_ref())
            })
            .collect();
        let mut sets: Vec<LookSet> = Vec::new();
        for v in &loaded.variants {
            if sets.iter().any(|s| s.set == v.set) {
                continue;
            }
            let id = look::chosen_variant(&loaded, &values, &v.set).unwrap();
            let chosen = loaded
                .variants
                .iter()
                .find(|c| c.set == v.set && c.id == id)
                .unwrap();
            sets.push(LookSet {
                set: v.set.clone(),
                chosen: chosen.dir.clone(),
                default: v.dir.clone(),
            });
        }
        Look {
            values: loaded
                .settings
                .iter()
                .zip(&values)
                .map(|(s, v)| (s.key.clone(), lua_value(v)))
                .collect(),
            sets,
        }
    };
    LookSource(Some(Rc::new(f)))
}
