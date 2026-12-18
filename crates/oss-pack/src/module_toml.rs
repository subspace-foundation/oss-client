//! A server module's manifest, `module.toml`, checked by the rules of the
//! spec's `lua-server-api` page ("Module manifest", "Settings schema",
//! "Setting types"), as a feature bundle's checks need it: everything but
//! the check of `id` against a zone's configuration and of `api` against a
//! server, which only a server can make.

use std::collections::BTreeSet;

use toml::Value;

/// The most settings a manifest declares.
const MAX_SETTINGS: usize = 64;

/// What a bundle's checks need from a valid `module.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleManifest {
    /// The module's name: where a zone keeps its settings and saved data.
    pub id: String,
    /// The module's version.
    pub version: String,
    /// The `lua-server-api` version it is written for.
    pub api: String,
    /// The pack id its `DATA` traffic uses, if set.
    pub pack: Option<String>,
    /// Its settings, in manifest order.
    pub settings: Vec<Setting>,
    /// `npc` (lua-server-api 0.10.0): the module is the server half of an
    /// NPC pack. `false` when absent.
    pub npc: bool,
    /// `npcs` (lua-server-api 0.10.0): the other NPC packs whose NPCs it
    /// uses, pack ids in manifest order. Empty when absent.
    pub npcs: Vec<String>,
}

/// A declared setting, as a feature bundle's `[owner]` check needs it: its
/// type and its range keys, with the type's defaults where the manifest
/// gives none.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    /// The key as the manifest spells it.
    pub key: String,
    /// The type's name, as the manifest writes it (`int`, `staged_regions`).
    pub ty: &'static str,
    /// The lowest value (`int`, `number`) or count (`regions`,
    /// `staged_regions`, `path`, `stops`) it takes; for `text`, 1.
    pub min: Option<f64>,
    /// The highest value or count it takes; for `text`, its most characters.
    pub max: Option<f64>,
    /// A `choice` setting's choices, as it spells them; otherwise empty.
    pub choices: Vec<String>,
}

/// Why a manifest is not valid: one short phrase for the author. The spec's
/// code for every one of them is `bad_manifest`.
pub type Why = String;

fn bad<T>(why: impl Into<String>) -> Result<T, Why> {
    Err(why.into())
}

/// A setting's type, with its resolved range keys.
#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Int {
        min: i64,
        max: i64,
    },
    Number {
        min: f64,
        max: f64,
    },
    Bool,
    Choice(Vec<String>),
    Text {
        max: usize,
    },
    Freq,
    Region,
    Regions {
        min: usize,
        max: usize,
    },
    Staged {
        min: usize,
        max: usize,
    },
    Point,
    Path {
        min: usize,
        max: usize,
    },
    Stops {
        path: String,
        min: usize,
        max: usize,
    },
}

impl Kind {
    /// The setting as `[owner]` sees it.
    fn describe(&self, key: &str) -> Setting {
        let span = |ty, min: usize, max: usize| (ty, Some(min as f64), Some(max as f64));
        let (ty, min, max) = match self {
            Self::Int { min, max } => ("int", Some(*min as f64), Some(*max as f64)),
            Self::Number { min, max } => ("number", Some(*min), Some(*max)),
            Self::Bool => ("bool", None, None),
            Self::Choice(_) => ("choice", None, None),
            Self::Text { max } => span("text", 1, *max),
            Self::Freq => ("freq", None, None),
            Self::Region => ("region", None, None),
            Self::Regions { min, max } => span("regions", *min, *max),
            Self::Staged { min, max } => span("staged_regions", *min, *max),
            Self::Point => ("point", None, None),
            Self::Path { min, max } => span("path", *min, *max),
            Self::Stops { min, max, .. } => span("stops", *min, *max),
        };
        Setting {
            key: key.to_string(),
            ty,
            min,
            max,
            choices: match self {
                Self::Choice(c) => c.clone(),
                _ => Vec::new(),
            },
        }
    }

    fn map_bound(&self) -> bool {
        matches!(
            self,
            Self::Region
                | Self::Regions { .. }
                | Self::Staged { .. }
                | Self::Point
                | Self::Path { .. }
                | Self::Stops { .. }
        )
    }
}

/// `MAJOR.MINOR.PATCH`, decimal, no leading zeros.
pub(crate) fn semver(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.split('.');
    let mut part = || {
        let p = it.next()?;
        if p.is_empty()
            || !p.bytes().all(|b| b.is_ascii_digit())
            || (p.len() > 1 && p.starts_with('0'))
        {
            return None;
        }
        p.parse().ok()
    };
    let v = (part()?, part()?, part()?);
    it.next().is_none().then_some(v)
}

fn get_str(t: &toml::Table, k: &str, lo: usize, hi: usize, required: bool) -> Result<String, Why> {
    match t.get(k) {
        None if !required => Ok(String::new()),
        Some(Value::String(s)) if (lo..=hi).contains(&s.len()) => Ok(s.clone()),
        _ => bad(format!("{k} must be text of {lo} to {hi} bytes")),
    }
}

fn get_int(t: &toml::Table, k: &str, lo: i64, hi: i64, default: i64) -> Result<i64, Why> {
    match t.get(k) {
        None => Ok(default),
        Some(Value::Integer(i)) if (lo..=hi).contains(i) => Ok(*i),
        _ => bad(format!("{k} must be a whole number {lo} to {hi}")),
    }
}

fn count_range(t: &toml::Table, lo: i64, hi: i64) -> Result<(usize, usize), Why> {
    let (min, max) = (
        get_int(t, "min", lo, hi, lo)?,
        get_int(t, "max", lo, hi, hi)?,
    );
    if min > max {
        return bad("min is above max");
    }
    Ok((min as usize, max as usize))
}

fn toml_num(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

fn kind(t: &toml::Table, ty: &str) -> Result<Kind, Why> {
    let k = match ty {
        "int" => {
            let (lo, hi) = (i64::from(i32::MIN), i64::from(i32::MAX));
            let (min, max) = (
                get_int(t, "min", lo, hi, lo)?,
                get_int(t, "max", lo, hi, hi)?,
            );
            if min > max {
                return bad("min is above max");
            }
            Kind::Int { min, max }
        }
        "number" => {
            let num = |k: &str, d: f64| match t.get(k) {
                None => Ok(d),
                Some(v) => match toml_num(v) {
                    Some(n) if (-1e9..=1e9).contains(&n) => Ok(n),
                    _ => bad(format!("{k} must be a number within ±1000000000")),
                },
            };
            let (min, max) = (num("min", -1e9)?, num("max", 1e9)?);
            if min > max {
                return bad("min is above max");
            }
            Kind::Number { min, max }
        }
        "bool" => Kind::Bool,
        "choice" => {
            let Some(Value::Array(a)) = t.get("choices") else {
                return bad("a choice needs choices");
            };
            if a.is_empty() || a.len() > 32 {
                return bad("a choice has 1 to 32 choices");
            }
            let mut out = Vec::new();
            let mut seen = BTreeSet::new();
            for c in a {
                match c {
                    Value::String(s) if (1..=32).contains(&s.len()) => {
                        if !seen.insert(s.to_lowercase()) {
                            return bad("two choices differ only in case");
                        }
                        out.push(s.clone());
                    }
                    _ => return bad("a choice is text of 1 to 32 bytes"),
                }
            }
            Kind::Choice(out)
        }
        "text" => Kind::Text {
            max: get_int(t, "max", 1, 200, 64)? as usize,
        },
        "freq" => Kind::Freq,
        "region" => Kind::Region,
        "regions" => {
            let (min, max) = count_range(t, 1, 16)?;
            Kind::Regions { min, max }
        }
        "staged_regions" => {
            let (min, max) = count_range(t, 1, 16)?;
            Kind::Staged { min, max }
        }
        "point" => Kind::Point,
        "path" => {
            let (min, max) = count_range(t, 2, 64)?;
            Kind::Path { min, max }
        }
        "stops" => {
            let Some(Value::String(path)) = t.get("path") else {
                return bad("stops need the key of a path setting");
            };
            let (min, max) = count_range(t, 0, 16)?;
            Kind::Stops {
                path: path.clone(),
                min,
                max,
            }
        }
        other => return bad(format!("unknown setting type {other:?}")),
    };
    if matches!(k, Kind::Int { .. } | Kind::Number { .. }) && t.contains_key("unit") {
        get_str(t, "unit", 0, 16, true)?;
    }
    Ok(k)
}

/// Whether `v` is a valid value of a type that is not map-bound.
fn plain_ok(kind: &Kind, v: &Value) -> bool {
    match kind {
        Kind::Int { min, max } => v.as_integer().is_some_and(|i| (*min..=*max).contains(&i)),
        Kind::Number { min, max } => toml_num(v).is_some_and(|n| (*min..=*max).contains(&n)),
        Kind::Bool => v.as_bool().is_some(),
        Kind::Choice(c) => v.as_str().is_some_and(|s| c.iter().any(|x| x == s)),
        Kind::Text { max } => v.as_str().is_some_and(|s| s.len() <= *max),
        Kind::Freq => v.as_integer().is_some_and(|i| (0..=9999).contains(&i)),
        _ => false,
    }
}

/// A map-bound value before it is checked against a map.
enum Shape {
    Name,
    Names(usize),
    Stages(Vec<usize>),
    Points(Vec<[i64; 2]>),
    Ints(Vec<i64>),
}

fn shape(kind: &Kind, v: &Value) -> Option<Shape> {
    let strs = |v: &Value| -> Option<usize> {
        let a = v.as_array()?;
        a.iter().all(Value::is_str).then_some(a.len())
    };
    let pt = |v: &Value| -> Option<[i64; 2]> {
        match v.as_array()?.as_slice() {
            [Value::Integer(x), Value::Integer(y)] => Some([*x, *y]),
            _ => None,
        }
    };
    Some(match kind {
        Kind::Region => {
            v.as_str()?;
            Shape::Name
        }
        Kind::Regions { .. } => Shape::Names(strs(v)?),
        Kind::Staged { .. } => {
            Shape::Stages(v.as_array()?.iter().map(strs).collect::<Option<_>>()?)
        }
        Kind::Point => Shape::Points(vec![pt(v)?]),
        Kind::Path { .. } => Shape::Points(v.as_array()?.iter().map(pt).collect::<Option<_>>()?),
        Kind::Stops { .. } => Shape::Ints(
            v.as_array()?
                .iter()
                .map(Value::as_integer)
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

/// Whether a default has its type's TOML form and is within the range keys.
/// Map-bound defaults are checked against the map when the module loads.
fn default_ok(kind: &Kind, d: &Value) -> bool {
    if !kind.map_bound() {
        return plain_ok(kind, d);
    }
    let Some(shape) = shape(kind, d) else {
        return false;
    };
    let tile_ok = |p: &[i64; 2]| p.iter().all(|c| (0..=1023).contains(c));
    match (kind, &shape) {
        (Kind::Regions { min, max }, Shape::Names(n)) => (*min..=*max).contains(n),
        (Kind::Staged { min, max }, Shape::Stages(s)) => {
            (*min..=*max).contains(&s.len()) && s.iter().all(|x| (1..=8).contains(x))
        }
        (Kind::Point, Shape::Points(p)) => p.iter().all(tile_ok),
        (Kind::Path { min, max }, Shape::Points(p)) => {
            (*min..=*max).contains(&p.len()) && p.iter().all(tile_ok)
        }
        (Kind::Stops { min, max, .. }, Shape::Ints(v)) => {
            (*min..=*max).contains(&v.len())
                && v.iter().all(|e| *e >= 0)
                && v.windows(2).all(|w| w[0] < w[1])
        }
        (Kind::Region, Shape::Name) => true,
        _ => false,
    }
}

fn valid_key(k: &str) -> bool {
    (1..=64).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// A pack id, as in pack-format: never starting with "." (so never "." or "..").
fn is_pack_id(v: &str) -> bool {
    (1..=64).contains(&v.len())
        && !v.starts_with('.')
        && v.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// Checks the text of `module.toml`.
pub fn check(text: &str) -> Result<ModuleManifest, Why> {
    let m: toml::Table = match text.parse() {
        Ok(m) => m,
        Err(_) => return bad("it is not valid TOML"),
    };
    let id = get_str(&m, "id", 1, 32, true)?;
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return bad("id is lower-case letters, digits, - and _");
    }
    get_str(&m, "name", 1, 64, true)?;
    let version = get_str(&m, "version", 1, 64, true)?;
    let api = get_str(&m, "api", 1, 64, true)?;
    if semver(&version).is_none() {
        return bad("version must be MAJOR.MINOR.PATCH");
    }
    if semver(&api).is_none() {
        return bad("api must be MAJOR.MINOR.PATCH");
    }
    get_str(&m, "summary", 0, 200, false)?;
    let opt = |k: &str| -> Result<Option<String>, Why> {
        match m.get(k) {
            None => Ok(None),
            Some(Value::String(v)) if is_pack_id(v) => Ok(Some(v.clone())),
            Some(_) => bad(format!("{k} must be a pack id")),
        }
    };
    let (pack, _hud) = (opt("pack")?, opt("hud")?);
    let npc = match m.get("npc") {
        None => false,
        Some(Value::Boolean(b)) => *b,
        Some(_) => return bad("npc must be true or false"),
    };
    let npcs = match m.get("npcs") {
        None => Vec::new(),
        Some(Value::Array(a)) if a.len() <= 16 => {
            let mut out: Vec<String> = Vec::new();
            for v in a {
                match v {
                    Value::String(id) if is_pack_id(id) && !out.contains(id) => {
                        out.push(id.clone());
                    }
                    _ => return bad("npcs must be at most 16 pack ids without repeats"),
                }
            }
            out
        }
        Some(_) => return bad("npcs must be at most 16 pack ids without repeats"),
    };
    if let Some(v) = m.get("npc_access") {
        let ok = v.as_array().is_some_and(|a| {
            let mut seen = BTreeSet::new();
            a.iter().all(|x| {
                x.as_str()
                    .is_some_and(|s| matches!(s, "spawn" | "rewards" | "quests") && seen.insert(s))
            })
        });
        if !ok {
            return bad("npc_access must list spawn, rewards and quests without repeats");
        }
    }
    let list = match m.get("setting") {
        None => Vec::new(),
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return bad("setting must be an array of tables"),
    };
    if list.len() > MAX_SETTINGS {
        return bad(format!("more than {MAX_SETTINGS} settings"));
    }
    let mut settings: Vec<(String, Kind, Option<Value>)> = Vec::new();
    let mut seen = BTreeSet::new();
    for s in &list {
        let Value::Table(t) = s else {
            return bad("each setting is a table");
        };
        let key = match t.get("key") {
            Some(Value::String(k)) if valid_key(k) => k.clone(),
            _ => return bad("a setting key is 1 to 64 letters, digits or _"),
        };
        if !seen.insert(key.to_ascii_lowercase()) {
            return bad(format!("two settings are called {key}"));
        }
        let Some(Value::String(ty)) = t.get("type") else {
            return bad(format!("{key} has no type"));
        };
        let kind = kind(t, ty).map_err(|w| format!("{key}: {w}"))?;
        if !matches!(t.get("advanced"), None | Some(Value::Boolean(_))) {
            return bad(format!("{key}: advanced must be true or false"));
        }
        get_str(t, "label", 1, 64, true)?;
        get_str(t, "help", 0, 200, false)?;
        get_str(t, "group", 0, 32, false)?;
        settings.push((key, kind, t.get("default").cloned()));
    }
    // cross-checks: show_if, stops' paths, defaults
    for ((key, kind, default), raw) in settings.iter().zip(&list) {
        let t = raw.as_table().expect("checked above");
        if let Some(si) = t.get("show_if") {
            let ok = si.as_table().is_some_and(|si| {
                let target = si
                    .get("key")
                    .and_then(Value::as_str)
                    .filter(|k| k != key)
                    .and_then(|k| settings.iter().find(|o| o.0 == k));
                match (target, si.get("equals")) {
                    (Some(o), Some(eq)) if o.1.map_bound() => shape(&o.1, eq).is_some(),
                    (Some(o), Some(eq)) => plain_ok(&o.1, eq),
                    _ => false,
                }
            });
            if !ok {
                return bad(format!(
                    "{key}: show_if must name another setting and a value"
                ));
            }
        }
        if let Kind::Stops { path, .. } = kind
            && !settings
                .iter()
                .any(|o| &o.0 == path && matches!(o.1, Kind::Path { .. }))
        {
            return bad(format!("{key}: {path} is not a path setting"));
        }
        match default {
            None if !kind.map_bound() => return bad(format!("{key} needs a default")),
            Some(d) if !default_ok(kind, d) => {
                return bad(format!("{key}: the default is not a valid value"));
            }
            _ => {}
        }
    }
    Ok(ModuleManifest {
        id,
        version,
        api,
        pack,
        settings: settings
            .iter()
            .map(|(k, kind, _)| kind.describe(k))
            .collect(),
        npc,
        npcs,
    })
}
