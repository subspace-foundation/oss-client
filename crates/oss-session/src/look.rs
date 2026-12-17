//! A pack's look (pack-format 0.5.0 "Look"): the `[[variant]]` folders of
//! art and sound it can switch between, and the `[[setting]]` knobs a zone,
//! an arena's owner and, for readability, a player may turn.
//!
//! [`load_look`] reads and checks both tables, as the spec's `load_look`
//! does; [`read_value`] reads a setting's value from its text form, as its
//! `read_look_value` does, and [`text_form`] writes one. A table that breaks
//! a rule never makes the pack invalid: the pack is left with no variants or
//! no settings, and [`Look::problems`] says why, for the pack's author.
//!
//! [`resolve`] picks the value a setting is drawn with, and [`source`] gives
//! a pack's script its whole look (lua-client-api "Look"), each value in
//! Lua's shape by [`lua_value`], for the client and for bots alike.

use crate::pack::{PackError, is_pack_path};

/// Most variants a pack offers.
pub const MAX_VARIANTS: usize = 128;
/// Most variant sets a pack has.
pub const MAX_SETS: usize = 8;
/// Most variants in one set.
pub const MAX_SET_VARIANTS: usize = 16;
/// Most look settings a pack has.
pub const MAX_SETTINGS: usize = 32;
/// Most teams a `per_team` setting gives values for.
pub const MAX_TEAMS: i64 = 8;
/// Furthest an anchor's offset goes either way, in HUD units.
pub const MAX_OFFSET: i64 = 200;

/// One `[[variant]]`: a folder of files that restyles a set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// The set it belongs to; a set's first variant is its default.
    pub set: String,
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// The folder holding the files it changes.
    pub dir: String,
    /// A `.png` still of it, for the pages that let a zone pick one.
    pub preview: Option<String>,
}

/// One of a `choice` setting's choices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

/// A setting's type, with its range keys (defaults filled in).
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// `palette`: the only colours allowed, upper-case, if set.
    Color {
        palette: Option<Vec<String>>,
    },
    /// At most `max` bytes, using only `tokens` in braces.
    Text {
        max: usize,
        tokens: Vec<String>,
    },
    Int {
        min: i64,
        max: i64,
        step: i64,
        unit: Option<String>,
    },
    /// `step` is a hint for the control only.
    Number {
        min: f64,
        max: f64,
        step: Option<f64>,
        unit: Option<String>,
    },
    Bool,
    Choice {
        choices: Vec<Choice>,
    },
    /// The id of a variant of set `from`.
    Variant {
        from: String,
    },
    Anchor,
    Scale {
        min: f64,
        max: f64,
    },
    Volume,
}

impl Kind {
    /// The type's name in the manifest.
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Color { .. } => "color",
            Kind::Text { .. } => "text",
            Kind::Int { .. } => "int",
            Kind::Number { .. } => "number",
            Kind::Bool => "bool",
            Kind::Choice { .. } => "choice",
            Kind::Variant { .. } => "variant",
            Kind::Anchor => "anchor",
            Kind::Scale { .. } => "scale",
            Kind::Volume => "volume",
        }
    }
}

/// Where an anchored element sits: one of nine places on the screen, then
/// moved by `dx` and `dy` HUD units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    /// `tl`, `tc`, `tr`, `ml`, `mc`, `mr`, `bl`, `bc` or `br`.
    pub anchor: String,
    pub dx: i64,
    pub dy: i64,
}

/// A look setting's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `#RRGGBB` or `#RRGGBBAA`, upper-case.
    Color(String),
    Text(String),
    Int(i64),
    Number(f64),
    Bool(bool),
    /// A choice's or a variant's id.
    Id(String),
    Anchor(Anchor),
    Scale(f64),
    Volume(i64),
    /// A `per_team` setting's values, the first for team 0.
    Teams(Vec<Value>),
}

/// `show_if`: show a setting only while another one has a value.
#[derive(Debug, Clone, PartialEq)]
pub struct ShowIf {
    pub key: String,
    /// A `bool`, or a choice's or a variant's id.
    pub equals: Value,
}

/// One `[[setting]]`, checked, with its defaults filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub key: String,
    pub kind: Kind,
    pub name: String,
    pub group: Option<String>,
    pub help: Option<String>,
    /// A player may override it, for readability.
    pub player: bool,
    /// How many teams it gives a value for, if it is per team.
    pub per_team: Option<usize>,
    /// The value when nothing sets it: a [`Value::Teams`] of `per_team`
    /// values for a per-team setting.
    pub default: Value,
    pub show_if: Option<ShowIf>,
}

/// A pack's look: its variants and settings, in the manifest's order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Look {
    pub variants: Vec<Variant>,
    pub settings: Vec<Setting>,
    /// `[[variant]]`'s first problem, then `[[setting]]`'s: none, one or
    /// both. A table with a problem gives no entries.
    pub problems: Vec<PackError>,
}

/// A manifest value as written, for the look's checks.
#[derive(Debug, Clone, PartialEq)]
pub enum Toml {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<Toml>),
    Table(Vec<(String, Toml)>),
    /// A date or time: never a valid look field.
    Other,
}

// Never NaN in practice is not needed: equality here only compares
// manifests, and a NaN default is refused when the look is loaded.
impl Eq for Toml {}

impl Toml {
    /// A manifest item as written; `None` for an absent one.
    pub fn of_item(item: &toml_edit::Item) -> Option<Toml> {
        match item {
            toml_edit::Item::None => None,
            toml_edit::Item::Value(v) => Some(Self::of_value(v)),
            toml_edit::Item::Table(t) => Some(Self::of_table(t)),
            toml_edit::Item::ArrayOfTables(a) => {
                Some(Toml::List(a.iter().map(|t| Self::of_table(t)).collect()))
            }
        }
    }

    fn of_table(t: &dyn toml_edit::TableLike) -> Toml {
        Toml::Table(
            t.iter()
                .filter_map(|(k, v)| Some((k.to_string(), Self::of_item(v)?)))
                .collect(),
        )
    }

    fn of_value(v: &toml_edit::Value) -> Toml {
        match v {
            toml_edit::Value::String(s) => Toml::Str(s.value().clone()),
            toml_edit::Value::Integer(i) => Toml::Int(*i.value()),
            toml_edit::Value::Float(f) => Toml::Float(*f.value()),
            toml_edit::Value::Boolean(b) => Toml::Bool(*b.value()),
            toml_edit::Value::Datetime(_) => Toml::Other,
            toml_edit::Value::Array(a) => Toml::List(a.iter().map(Self::of_value).collect()),
            toml_edit::Value::InlineTable(t) => Self::of_table(t),
        }
    }

    fn get(&self, key: &str) -> Option<&Toml> {
        match self {
            Toml::Table(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn str(&self) -> Option<&str> {
        match self {
            Toml::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A finite number, whole or not.
    fn number(&self) -> Option<f64> {
        match self {
            Toml::Int(i) => Some(*i as f64),
            Toml::Float(f) if f.is_finite() => Some(*f),
            _ => None,
        }
    }
}

/// The `[[variant]]` and `[[setting]]` tables as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LookDecl {
    pub variant: Option<Toml>,
    pub setting: Option<Toml>,
}

impl LookDecl {
    /// The look's tables from a manifest's top-level table.
    pub fn from_manifest(doc: &toml_edit::Table) -> Self {
        Self {
            variant: doc.get("variant").and_then(Toml::of_item),
            setting: doc.get("setting").and_then(Toml::of_item),
        }
    }

    /// The look's tables from a manifest's text; `None` if it is not TOML.
    pub fn parse(manifest: &str) -> Option<Self> {
        let doc: toml_edit::DocumentMut = manifest.parse().ok()?;
        Some(Self::from_manifest(doc.as_table()))
    }

    /// Reads and checks the look against the pack's file paths.
    pub fn load<'a>(&self, files: impl IntoIterator<Item = &'a str>) -> Look {
        let files: Vec<&str> = files.into_iter().collect();
        load(self.variant.as_ref(), self.setting.as_ref(), &files)
    }
}

/// The spec's `load_look`: the manifest's `variant` and `setting` items
/// (absent ones `None`) and the archive's file paths.
pub fn load_look(
    variant: Option<&toml_edit::Item>,
    setting: Option<&toml_edit::Item>,
    files: &[&str],
) -> Look {
    load(
        variant.and_then(Toml::of_item).as_ref(),
        setting.and_then(Toml::of_item).as_ref(),
        files,
    )
}

fn load(variant: Option<&Toml>, setting: Option<&Toml>, files: &[&str]) -> Look {
    let mut look = Look::default();
    match read_variants(variant, files) {
        Ok(v) => look.variants = v,
        Err(e) => look.problems.push(e),
    }
    match read_settings(setting, &look.variants) {
        Ok(s) => look.settings = s,
        Err(e) => look.problems.push(e),
    }
    look
}

fn err(code: &'static str, at: String, message: String) -> PackError {
    PackError::new(code, Some(&at), message)
}

/// The entries of a table list, or `None` if it is not a list of tables.
fn tables(v: &Toml) -> Option<&[Toml]> {
    match v {
        Toml::List(l) if l.iter().all(|t| matches!(t, Toml::Table(_))) => Some(l),
        _ => None,
    }
}

fn is_name(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn is_id(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn chars_within(s: &str, hi: usize) -> bool {
    (1..=hi).contains(&s.chars().count())
}

// ---- variants ----

const VARIANT_FIELDS: [&str; 6] = ["set", "id", "name", "description", "dir", "preview"];

fn variant_type() -> PackError {
    err(
        "variant_type",
        "variant".into(),
        "variant must be a list of tables, each with the text fields set, id, name and dir.".into(),
    )
}

fn read_variants(v: Option<&Toml>, files: &[&str]) -> Result<Vec<Variant>, PackError> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    let list = tables(v).ok_or_else(variant_type)?;
    let typed = list.iter().all(|t| {
        VARIANT_FIELDS
            .iter()
            .all(|f| t.get(f).is_none_or(|v| v.str().is_some()))
    });
    if !typed {
        return Err(variant_type());
    }
    if !(1..=MAX_VARIANTS).contains(&list.len()) {
        return Err(err(
            "variant_count",
            "variant".into(),
            format!("variant must list 1 to {MAX_VARIANTS} variants."),
        ));
    }
    let mut out: Vec<Variant> = Vec::with_capacity(list.len());
    for (n, t) in list.iter().enumerate() {
        let i = n + 1;
        let at = |f: &str| format!("variant.{i}.{f}");
        let text = |f: &str| t.get(f).and_then(Toml::str).map(str::to_string);
        let need = |f: &str| {
            text(f).ok_or_else(|| {
                err(
                    "variant_missing",
                    at(f),
                    format!("variant {i} is missing the field \"{f}\"."),
                )
            })
        };
        let length = |f: &str, v: &str, hi: usize| {
            if chars_within(v, hi) {
                Ok(())
            } else {
                Err(err(
                    "variant_length",
                    at(f),
                    format!("variant {i} {f} must be 1 to {hi} characters long."),
                ))
            }
        };
        let set = need("set")?;
        if !is_name(&set, 24) {
            return Err(err(
                "variant_set",
                at("set"),
                format!(
                    "variant {i} set \"{set}\" is not valid: use lowercase letters, digits or \"_\", starting with a letter (at most 24)."
                ),
            ));
        }
        let in_set = out.iter().filter(|v| v.set == set).count();
        if in_set == 0 {
            let mut sets: Vec<&str> = Vec::new();
            for v in &out {
                if !sets.contains(&v.set.as_str()) {
                    sets.push(&v.set);
                }
            }
            if sets.len() >= MAX_SETS {
                return Err(err(
                    "variant_sets",
                    at("set"),
                    format!(
                        "variant {i} set \"{set}\" would be a ninth set: a pack has at most {MAX_SETS}."
                    ),
                ));
            }
        }
        let id = need("id")?;
        if !is_id(&id) {
            return Err(err(
                "variant_id",
                at("id"),
                format!(
                    "variant {i} id \"{id}\" is not valid: use lowercase letters, digits, \"_\" or \"-\" (at most 32)."
                ),
            ));
        }
        if out.iter().any(|v| v.set == set && v.id == id) {
            return Err(err(
                "variant_duplicate",
                at("id"),
                format!(
                    "variant {i} id \"{id}\" is already used by an earlier variant of set \"{set}\"."
                ),
            ));
        }
        if in_set >= MAX_SET_VARIANTS {
            return Err(err(
                "variant_set_full",
                at("id"),
                format!(
                    "variant {i} would be the 17th variant of set \"{set}\": a set has at most {MAX_SET_VARIANTS}."
                ),
            ));
        }
        let name = need("name")?;
        length("name", &name, 64)?;
        let description = text("description");
        if let Some(d) = &description {
            length("description", d, 280)?;
        }
        let dir = need("dir")?;
        let folder = format!("{dir}/");
        if !is_pack_path(&dir) || !files.iter().any(|f| f.starts_with(&folder)) {
            return Err(err(
                "variant_dir",
                at("dir"),
                format!("variant {i} dir \"{dir}\" is not a folder of the pack."),
            ));
        }
        let preview = text("preview");
        if let Some(p) = &preview
            && !(is_pack_path(p) && p.ends_with(".png") && files.contains(&p.as_str()))
        {
            return Err(err(
                "variant_preview",
                at("preview"),
                format!("variant {i} preview \"{p}\" is not a .png file of the pack."),
            ));
        }
        out.push(Variant {
            set,
            id,
            name,
            description,
            dir,
            preview,
        });
    }
    Ok(out)
}

// ---- settings ----

const TYPES: [&str; 10] = [
    "color", "text", "int", "number", "bool", "choice", "variant", "anchor", "scale", "volume",
];
const ANCHORS: [&str; 9] = ["tl", "tc", "tr", "ml", "mc", "mr", "bl", "bc", "br"];
const TOKENS: [&str; 3] = ["team", "player", "score"];
/// Furthest a `number` goes either way.
const NUMBER_LIMIT: f64 = 1_000_000_000.0;

fn setting_type() -> PackError {
    err(
        "setting_type",
        "setting".into(),
        "setting must be a list of tables, each with the text fields key, type and name.".into(),
    )
}

/// Digits after the point of a finite number as written shortest.
fn places(x: f64) -> usize {
    let s = format!("{x}");
    s.split_once('.').map_or(0, |(_, f)| f.len())
}

/// A colour as `#RRGGBB` or `#RRGGBBAA`, upper-case, if it is one.
fn color(s: &str) -> Option<String> {
    let hex = s.strip_prefix('#')?;
    (matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| s.to_ascii_uppercase())
}

/// Whether `s` is a valid value of a text setting: within `max` bytes, no
/// control character, and braces only around one of `tokens`.
fn text_ok(s: &str, max: usize, tokens: &[String]) -> bool {
    if s.len() > max
        || s.chars()
            .any(|c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
    {
        return false;
    }
    let mut rest = s;
    while let Some(at) = rest.find(['{', '}']) {
        if rest[at..].starts_with('}') {
            return false;
        }
        let after = &rest[at + 1..];
        let Some(end) = after.find(['{', '}']) else {
            return false;
        };
        if !after[end..].starts_with('}') || !tokens.iter().any(|t| *t == after[..end]) {
            return false;
        }
        rest = &after[end + 1..];
    }
    true
}

/// One value of a setting (not per team), as written in the manifest.
fn value_of(kind: &Kind, v: &Toml, variants: &[Variant]) -> Option<Value> {
    match kind {
        Kind::Color { palette } => {
            let c = color(v.str()?)?;
            palette
                .as_ref()
                .is_none_or(|p| p.contains(&c))
                .then_some(Value::Color(c))
        }
        Kind::Text { max, tokens } => {
            let s = v.str()?;
            text_ok(s, *max, tokens).then(|| Value::Text(s.to_string()))
        }
        Kind::Int { min, max, step, .. } => match v {
            Toml::Int(i) if (min..=max).contains(&i) && (i - min) % step == 0 => {
                Some(Value::Int(*i))
            }
            _ => None,
        },
        Kind::Number { min, max, .. } => {
            let x = v.number()?;
            ((*min..=*max).contains(&x) && places(x) <= 6).then_some(Value::Number(x))
        }
        Kind::Bool => match v {
            Toml::Bool(b) => Some(Value::Bool(*b)),
            _ => None,
        },
        Kind::Choice { choices } => {
            let s = v.str()?;
            choices
                .iter()
                .any(|c| c.id == s)
                .then(|| Value::Id(s.to_string()))
        }
        Kind::Variant { from } => {
            let s = v.str()?;
            variants
                .iter()
                .any(|x| x.set == *from && x.id == s)
                .then(|| Value::Id(s.to_string()))
        }
        Kind::Anchor => {
            let anchor = v.get("anchor")?.str()?;
            let offset = |k: &str| match v.get(k) {
                None => Some(0),
                Some(Toml::Int(d)) if (-MAX_OFFSET..=MAX_OFFSET).contains(d) => Some(*d),
                Some(_) => None,
            };
            if !matches!(v, Toml::Table(_)) || !ANCHORS.contains(&anchor) {
                return None;
            }
            Some(Value::Anchor(Anchor {
                anchor: anchor.to_string(),
                dx: offset("dx")?,
                dy: offset("dy")?,
            }))
        }
        Kind::Scale { min, max } => {
            let x = v.number()?;
            ((*min..=*max).contains(&x) && places(x) <= 2).then_some(Value::Scale(x))
        }
        Kind::Volume => match v {
            Toml::Int(i) if (0..=100).contains(i) => Some(Value::Volume(*i)),
            _ => None,
        },
    }
}

/// A setting's value when its manifest gives no default, if it has one.
fn implied_default(kind: &Kind, variants: &[Variant]) -> Option<Value> {
    match kind {
        Kind::Bool => Some(Value::Bool(false)),
        Kind::Choice { choices } => choices.first().map(|c| Value::Id(c.id.clone())),
        Kind::Variant { from } => variants
            .iter()
            .find(|v| v.set == *from)
            .map(|v| Value::Id(v.id.clone())),
        Kind::Scale { .. } => Some(Value::Scale(1.0)),
        Kind::Volume => Some(Value::Volume(100)),
        _ => None,
    }
}

fn read_settings(v: Option<&Toml>, variants: &[Variant]) -> Result<Vec<Setting>, PackError> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    let list = tables(v).ok_or_else(setting_type)?;
    let typed = list.iter().all(|t| {
        let is = |f: &str, ok: fn(&Toml) -> bool| t.get(f).is_none_or(ok);
        ["key", "type", "name", "group", "help"]
            .iter()
            .all(|f| is(f, |v| v.str().is_some()))
            && is("player", |v| matches!(v, Toml::Bool(_)))
            && is("per_team", |v| matches!(v, Toml::Int(_)))
            && is("show_if", |v| matches!(v, Toml::Table(_)))
    });
    if !typed {
        return Err(setting_type());
    }
    if !(1..=MAX_SETTINGS).contains(&list.len()) {
        return Err(err(
            "setting_count",
            "setting".into(),
            format!("setting must list 1 to {MAX_SETTINGS} settings."),
        ));
    }
    let mut out: Vec<Setting> = Vec::with_capacity(list.len());
    for (n, t) in list.iter().enumerate() {
        out.push(read_setting(n + 1, t, &out, variants)?);
    }
    for (n, t) in list.iter().enumerate() {
        let Some(s) = t.get("show_if") else {
            continue;
        };
        let i = n + 1;
        let show_if = read_show_if(s, &out[n].key, &out, variants).ok_or_else(|| {
            err(
                "setting_show_if",
                format!("setting.{i}.show_if"),
                format!(
                    "setting {i} show_if must name another setting that is a bool, choice or variant, and one of its values."
                ),
            )
        })?;
        out[n].show_if = Some(show_if);
    }
    Ok(out)
}

fn read_show_if(s: &Toml, own: &str, settings: &[Setting], variants: &[Variant]) -> Option<ShowIf> {
    let key = s.get("key")?.str()?;
    let other = settings.iter().find(|o| o.key == key && o.key != own)?;
    if other.per_team.is_some()
        || !matches!(
            other.kind,
            Kind::Bool | Kind::Choice { .. } | Kind::Variant { .. }
        )
    {
        return None;
    }
    let equals = value_of(&other.kind, s.get("equals")?, variants)?;
    Some(ShowIf {
        key: key.to_string(),
        equals,
    })
}

fn read_setting(
    i: usize,
    t: &Toml,
    earlier: &[Setting],
    variants: &[Variant],
) -> Result<Setting, PackError> {
    let at = |f: &str| format!("setting.{i}.{f}");
    let text = |f: &str| t.get(f).and_then(Toml::str).map(str::to_string);
    let missing = |f: &str| {
        err(
            "setting_missing",
            at(f),
            format!("setting {i} is missing the field \"{f}\"."),
        )
    };
    let length = |f: &str, v: &str, hi: usize| {
        if chars_within(v, hi) {
            Ok(())
        } else {
            Err(err(
                "setting_length",
                at(f),
                format!("setting {i} {f} must be 1 to {hi} characters long."),
            ))
        }
    };
    let key = text("key").ok_or_else(|| missing("key"))?;
    if !is_name(&key, 24) {
        return Err(err(
            "setting_key",
            at("key"),
            format!(
                "setting {i} key \"{key}\" is not valid: use lowercase letters, digits or \"_\", starting with a letter (at most 24)."
            ),
        ));
    }
    if earlier.iter().any(|s| s.key == key) {
        return Err(err(
            "setting_duplicate",
            at("key"),
            format!("setting {i} key \"{key}\" is already used by an earlier setting."),
        ));
    }
    let ty = text("type").ok_or_else(|| missing("type"))?;
    if !TYPES.contains(&ty.as_str()) {
        return Err(err(
            "setting_kind",
            at("type"),
            format!("setting {i} type \"{ty}\" is not a setting type."),
        ));
    }
    let name = text("name").ok_or_else(|| missing("name"))?;
    length("name", &name, 64)?;
    let group = text("group");
    if let Some(g) = &group {
        length("group", g, 32)?;
    }
    let help = text("help");
    if let Some(h) = &help {
        length("help", h, 200)?;
    }
    let player = matches!(t.get("player"), Some(Toml::Bool(true)));
    if player && !matches!(ty.as_str(), "color" | "bool" | "scale" | "volume") {
        return Err(err(
            "setting_player",
            at("player"),
            format!(
                "setting {i} player may be true only on a color, bool, scale or volume setting."
            ),
        ));
    }
    let per_team = match t.get("per_team") {
        None => None,
        Some(Toml::Int(n))
            if (1..=MAX_TEAMS).contains(n)
                && matches!(ty.as_str(), "color" | "bool" | "int" | "number") =>
        {
            Some(*n as usize)
        }
        Some(_) => {
            return Err(err(
                "setting_per_team",
                at("per_team"),
                format!(
                    "setting {i} per_team must be a whole number from 1 to 8, on a color, bool, int or number setting."
                ),
            ));
        }
    };
    let kind = read_kind(i, &ty, t, variants, &missing)?;
    let bad_default = || {
        err(
            "setting_default",
            at("default"),
            format!("setting {i} default is not a valid value for it."),
        )
    };
    let one = match t.get("default") {
        Some(d) => {
            if let (Some(n), Toml::List(l)) = (per_team, d) {
                if l.len() != n {
                    return Err(bad_default());
                }
                let values: Option<Vec<Value>> =
                    l.iter().map(|v| value_of(&kind, v, variants)).collect();
                let values = values.ok_or_else(bad_default)?;
                return Ok(Setting {
                    key,
                    kind,
                    name,
                    group,
                    help,
                    player,
                    per_team,
                    default: Value::Teams(values),
                    show_if: None,
                });
            }
            value_of(&kind, d, variants).ok_or_else(bad_default)?
        }
        None => match &kind {
            Kind::Color { .. }
            | Kind::Text { .. }
            | Kind::Int { .. }
            | Kind::Number { .. }
            | Kind::Anchor => return Err(missing("default")),
            Kind::Scale { min, max } if !(*min..=*max).contains(&1.0) => {
                return Err(bad_default());
            }
            _ => implied_default(&kind, variants).ok_or_else(bad_default)?,
        },
    };
    let default = match per_team {
        Some(n) => Value::Teams(vec![one; n]),
        None => one,
    };
    Ok(Setting {
        key,
        kind,
        name,
        group,
        help,
        player,
        per_team,
        default,
        show_if: None,
    })
}

/// A setting's type with its range keys, checked in the spec's order.
fn read_kind(
    i: usize,
    ty: &str,
    t: &Toml,
    variants: &[Variant],
    missing: &dyn Fn(&str) -> PackError,
) -> Result<Kind, PackError> {
    let range = |f: &str| {
        err(
            "setting_range",
            format!("setting.{i}.{f}"),
            format!("setting {i} {f} is not valid for a {ty} setting."),
        )
    };
    // A range key's value: its default when absent, else `ok` of it.
    let key = |f: &str, ok: &dyn Fn(&Toml) -> bool| -> Result<Option<&Toml>, PackError> {
        match t.get(f) {
            None => Ok(None),
            Some(v) if ok(v) => Ok(Some(v)),
            Some(_) => Err(range(f)),
        }
    };
    let unit = |f: &str| -> Result<Option<String>, PackError> {
        Ok(
            key(f, &|v| v.str().is_some_and(|s| (1..=16).contains(&s.len())))?
                .and_then(Toml::str)
                .map(str::to_string),
        )
    };
    Ok(match ty {
        "color" => {
            let palette = key("palette", &|v| {
                let Toml::List(l) = v else { return false };
                let cs: Option<Vec<String>> = l.iter().map(|c| color(c.str()?)).collect();
                cs.is_some_and(|cs| {
                    (1..=32).contains(&cs.len())
                        && cs.iter().enumerate().all(|(n, c)| !cs[..n].contains(c))
                })
            })?;
            Kind::Color {
                palette: palette.map(|p| match p {
                    Toml::List(l) => l.iter().filter_map(|c| color(c.str()?)).collect(),
                    _ => Vec::new(),
                }),
            }
        }
        "text" => {
            let max = key("max", &|v| matches!(v, Toml::Int(1..=64)))?;
            let tokens = key("tokens", &|v| {
                let Toml::List(l) = v else { return false };
                l.iter().enumerate().all(|(n, x)| {
                    x.str().is_some_and(|s| TOKENS.contains(&s)) && !l[..n].contains(x)
                })
            })?;
            Kind::Text {
                max: match max {
                    Some(Toml::Int(m)) => *m as usize,
                    _ => 32,
                },
                tokens: match tokens {
                    Some(Toml::List(l)) => l
                        .iter()
                        .filter_map(|x| x.str().map(str::to_string))
                        .collect(),
                    _ => Vec::new(),
                },
            }
        }
        "int" => {
            let whole = |v: &Toml| matches!(v, Toml::Int(i) if i32::try_from(*i).is_ok());
            let as_int = |v: Option<&Toml>, d: i64| match v {
                Some(Toml::Int(x)) => *x,
                _ => d,
            };
            let min = as_int(key("min", &whole)?, i64::from(i32::MIN));
            let max = as_int(key("max", &whole)?, i64::from(i32::MAX));
            if min > max {
                return Err(range("max"));
            }
            let step = as_int(key("step", &|v| matches!(v, Toml::Int(1..)))?, 1);
            Kind::Int {
                min,
                max,
                step,
                unit: unit("unit")?,
            }
        }
        "number" => {
            let bound = |v: &Toml| {
                v.number()
                    .is_some_and(|x| x.abs() <= NUMBER_LIMIT && places(x) <= 6)
            };
            let min = key("min", &bound)?
                .and_then(Toml::number)
                .unwrap_or(-NUMBER_LIMIT);
            let max = key("max", &bound)?
                .and_then(Toml::number)
                .unwrap_or(NUMBER_LIMIT);
            if min > max {
                return Err(range("max"));
            }
            let step = key("step", &|v| {
                v.number().is_some_and(|x| x > 0.0 && places(x) <= 6)
            })?
            .and_then(Toml::number);
            Kind::Number {
                min,
                max,
                step,
                unit: unit("unit")?,
            }
        }
        "bool" => Kind::Bool,
        "choice" => {
            let list = t.get("choices").ok_or_else(|| missing("choices"))?;
            let choices = read_choices(list).ok_or_else(|| range("choices"))?;
            Kind::Choice { choices }
        }
        "variant" => {
            let from = t.get("from").ok_or_else(|| missing("from"))?;
            let from = from.str().ok_or_else(|| range("from"))?;
            if !variants.iter().any(|v| v.set == from) {
                return Err(err(
                    "setting_from",
                    format!("setting.{i}.from"),
                    format!("setting {i} from \"{from}\" names no variant set of the pack."),
                ));
            }
            Kind::Variant {
                from: from.to_string(),
            }
        }
        "anchor" => Kind::Anchor,
        "scale" => {
            let bound = |v: &Toml| {
                v.number()
                    .is_some_and(|x| (0.5..=2.0).contains(&x) && places(x) <= 2)
            };
            let min = key("min", &bound)?.and_then(Toml::number).unwrap_or(0.5);
            let max = key("max", &bound)?.and_then(Toml::number).unwrap_or(2.0);
            if min > max {
                return Err(range("max"));
            }
            Kind::Scale { min, max }
        }
        _ => Kind::Volume,
    })
}

fn read_choices(list: &Toml) -> Option<Vec<Choice>> {
    let Toml::List(l) = list else { return None };
    if !(1..=16).contains(&l.len()) {
        return None;
    }
    let mut out: Vec<Choice> = Vec::with_capacity(l.len());
    for c in l {
        let id = c.get("id")?.str()?;
        let name = c.get("name")?.str()?;
        if !matches!(c, Toml::Table(_))
            || !is_id(id)
            || !chars_within(name, 64)
            || out.iter().any(|o| o.id == id)
        {
            return None;
        }
        out.push(Choice {
            id: id.to_string(),
            name: name.to_string(),
        });
    }
    Some(out)
}

// ---- values' text forms ----

/// An int's text form: an optional `-` and digits with no leading zero.
fn int_form(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    let ok = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    if ok { s.parse().ok() } else { None }
}

/// A number with an int part as `int_form` and at most `places` digits
/// after an optional point.
fn decimal_form(s: &str, places: usize) -> Option<f64> {
    let (whole, frac) = match s.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (s, None),
    };
    int_form(whole)?;
    if let Some(f) = frac
        && !((1..=places).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    s.parse().ok()
}

/// One value of `kind` from its text form, unchecked against its rules.
fn parse_one(kind: &Kind, s: &str) -> Option<Toml> {
    Some(match kind {
        Kind::Color { .. } | Kind::Text { .. } | Kind::Choice { .. } | Kind::Variant { .. } => {
            Toml::Str(s.to_string())
        }
        Kind::Int { .. } | Kind::Volume => Toml::Int(int_form(s)?),
        Kind::Number { .. } => {
            if s.len() > 16 {
                return None;
            }
            Toml::Float(decimal_form(s, 6)?)
        }
        Kind::Scale { .. } => {
            if s.starts_with('-') {
                return None;
            }
            Toml::Float(decimal_form(s, 2)?)
        }
        Kind::Bool => match s {
            "1" => Toml::Bool(true),
            "0" => Toml::Bool(false),
            _ => return None,
        },
        Kind::Anchor => {
            let parts: Vec<&str> = s.split(',').collect();
            let mut t = vec![("anchor".to_string(), Toml::Str(parts[0].to_string()))];
            match parts.as_slice() {
                [_] => {}
                [_, dx, dy] => {
                    t.push(("dx".into(), Toml::Int(int_form(dx)?)));
                    t.push(("dy".into(), Toml::Int(int_form(dy)?)));
                }
                _ => return None,
            }
            Toml::Table(t)
        }
    })
}

/// The spec's `read_look_value`: `setting`'s value from its text form, or
/// `None` when `text` is not a value of it (a reader then uses the default).
pub fn read_value(setting: &Setting, variants: &[Variant], text: &str) -> Option<Value> {
    let one = |s: &str| value_of(&setting.kind, &parse_one(&setting.kind, s)?, variants);
    match setting.per_team {
        Some(n) => {
            let parts: Vec<&str> = text.split(';').collect();
            if parts.len() != n {
                return None;
            }
            parts
                .into_iter()
                .map(one)
                .collect::<Option<Vec<_>>>()
                .map(Value::Teams)
        }
        None => one(text),
    }
}

/// A value's text form, as a writer writes it: colours upper-case, an
/// anchor alone when both offsets are 0, a number with no trailing zeros.
pub fn text_form(value: &Value) -> String {
    match value {
        Value::Color(c) => c.to_ascii_uppercase(),
        Value::Text(s) | Value::Id(s) => s.clone(),
        Value::Int(i) | Value::Volume(i) => i.to_string(),
        // Shortest form: `{}` never writes an exponent or trailing zeros.
        Value::Number(x) | Value::Scale(x) => format!("{x}"),
        Value::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        Value::Anchor(a) if a.dx == 0 && a.dy == 0 => a.anchor.clone(),
        Value::Anchor(a) => format!("{},{},{}", a.anchor, a.dx, a.dy),
        Value::Teams(v) => v.iter().map(text_form).collect::<Vec<_>>().join(";"),
    }
}

/// A value of `setting` in `load_look`'s form of a default (a player's
/// override), checked: a per-team setting's is a list of one value a team.
pub fn check_value(setting: &Setting, variants: &[Variant], v: &Toml) -> Option<Value> {
    match (setting.per_team, v) {
        (Some(n), Toml::List(l)) if l.len() == n => l
            .iter()
            .map(|x| value_of(&setting.kind, x, variants))
            .collect::<Option<Vec<_>>>()
            .map(Value::Teams),
        (Some(_), _) => None,
        (None, v) => value_of(&setting.kind, v, variants),
    }
}

/// The value `setting` is drawn with (lua-client-api "Look"): the first
/// valid one of the player's `override` (only for a setting with `player =
/// true`), `look.<key>` among the zone's settings `entries`, and the
/// default. One that is not valid is skipped.
pub fn resolve(
    setting: &Setting,
    variants: &[Variant],
    entries: Option<&std::collections::BTreeMap<String, Vec<u8>>>,
    override_: Option<&Toml>,
) -> Value {
    let from_player = override_
        .filter(|_| setting.player)
        .and_then(|v| check_value(setting, variants, v));
    let from_zone = || {
        let text = entries?.get(&format!("look.{}", setting.key))?;
        read_value(setting, variants, std::str::from_utf8(text).ok()?)
    };
    from_player
        .or_else(from_zone)
        .unwrap_or_else(|| setting.default.clone())
}

/// The id of the variant chosen for `set`: the value of the first setting
/// of type `variant` whose `from` is `set`, else the set's first variant.
pub fn chosen_variant<'a>(look: &'a Look, values: &'a [Value], set: &str) -> Option<&'a str> {
    let chosen = look
        .settings
        .iter()
        .zip(values)
        .find_map(|(s, v)| match (&s.kind, v) {
            (Kind::Variant { from }, Value::Id(id)) if from == set => Some(id.as_str()),
            _ => None,
        });
    chosen.or_else(|| {
        look.variants
            .iter()
            .find(|v| v.set == set)
            .map(|v| v.id.as_str())
    })
}

impl Value {
    /// The value in `load_look`'s form of a default, as an override is kept.
    pub fn to_toml(&self) -> Toml {
        match self {
            Value::Color(s) | Value::Text(s) | Value::Id(s) => Toml::Str(s.clone()),
            Value::Int(i) | Value::Volume(i) => Toml::Int(*i),
            Value::Number(x) | Value::Scale(x) => Toml::Float(*x),
            Value::Bool(b) => Toml::Bool(*b),
            Value::Anchor(a) => Toml::Table(vec![
                ("anchor".into(), Toml::Str(a.anchor.clone())),
                ("dx".into(), Toml::Int(a.dx)),
                ("dy".into(), Toml::Int(a.dy)),
            ]),
            Value::Teams(v) => Toml::List(v.iter().map(Value::to_toml).collect()),
        }
    }
}

/// A look value in Lua's shape (lua-client-api "Look").
pub fn lua_value(v: &Value) -> oss_sandbox::Value {
    use oss_sandbox::Value as V;
    match v {
        Value::Color(s) | Value::Text(s) | Value::Id(s) => V::str(s),
        Value::Int(i) | Value::Volume(i) => V::Number(*i as f64),
        Value::Number(x) | Value::Scale(x) => V::Number(*x),
        Value::Bool(b) => V::Bool(*b),
        Value::Anchor(a) => V::Object(std::collections::BTreeMap::from([
            ("anchor".to_string(), V::str(&a.anchor)),
            ("dx".to_string(), V::Number(a.dx as f64)),
            ("dy".to_string(), V::Number(a.dy as f64)),
        ])),
        Value::Teams(v) => V::Array(v.iter().map(lua_value).collect()),
    }
}

/// Resolves `pack`'s look for its script (lua-client-api "Look"), with the
/// settings the zone holds for it: each setting's value by [`resolve`] (the
/// player's `overrides`, if the host has any, then the zone's `look.` keys,
/// then the default) and the variant each set has chosen. A zone value that
/// is not valid is skipped and logged once. A pack without a look gets an
/// empty source.
pub fn source(
    pack: &crate::pack::Pack,
    overrides: Option<std::rc::Rc<std::cell::RefCell<Overrides>>>,
) -> oss_sandbox::client::LookSource {
    let pack_id = pack.manifest.pack_id.clone();
    source_warning(pack, overrides, move |key| {
        log::warn!("[{pack_id}] the zone's {key} is not a valid value; its default is used");
    })
}

/// [`source`], with `warn` told the `look.<key>` of each zone value that is
/// not valid, once for each key and text.
fn source_warning(
    pack: &crate::pack::Pack,
    overrides: Option<std::rc::Rc<std::cell::RefCell<Overrides>>>,
    warn: impl Fn(&str) + 'static,
) -> oss_sandbox::client::LookSource {
    use oss_sandbox::client::{Look as PackLook, LookSet, LookSource, PackSettings};
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    let loaded = pack.look();
    if loaded.settings.is_empty() && loaded.variants.is_empty() {
        return LookSource::default();
    }
    let warned: RefCell<BTreeSet<(String, Vec<u8>)>> = RefCell::default();
    let f = move |held: Option<&PackSettings>| {
        let entries = held.map(|h| &h.entries);
        let o = overrides.as_ref().map(|o| o.borrow());
        let values: Vec<Value> = loaded
            .settings
            .iter()
            .map(|s| {
                let key = format!("look.{}", s.key);
                if let Some(text) = entries.and_then(|e| e.get(&key))
                    && std::str::from_utf8(text)
                        .ok()
                        .and_then(|t| read_value(s, &loaded.variants, t))
                        .is_none()
                    && warned.borrow_mut().insert((key.clone(), text.clone()))
                {
                    warn(&key);
                }
                let override_ = o.as_ref().and_then(|o| o.0.get(&s.key));
                resolve(s, &loaded.variants, entries, override_)
            })
            .collect();
        let mut sets: Vec<LookSet> = Vec::new();
        for v in &loaded.variants {
            if sets.iter().any(|s| s.set == v.set) {
                continue;
            }
            let id = chosen_variant(&loaded, &values, &v.set).unwrap_or(&v.id);
            let chosen = loaded
                .variants
                .iter()
                .find(|c| c.set == v.set && c.id == id)
                .unwrap_or(v);
            sets.push(LookSet {
                set: v.set.clone(),
                chosen: chosen.dir.clone(),
                default: v.dir.clone(),
            });
        }
        PackLook {
            values: loaded
                .settings
                .iter()
                .zip(&values)
                .map(|(s, v)| (s.key.clone(), lua_value(v)))
                .collect(),
            sets,
        }
    };
    LookSource(Some(std::rc::Rc::new(f)))
}

/// A player's look overrides for one pack, key to value in `load_look`'s
/// form of a default, kept as written: one no longer valid for the pack is
/// skipped when the look is resolved, not dropped.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Overrides(pub std::collections::BTreeMap<String, Toml>);

impl Overrides {
    /// Reads the TOML table [`Overrides::to_text`] writes; `None` if it is
    /// not one.
    pub fn from_text(text: &str) -> Option<Self> {
        let doc: toml_edit::DocumentMut = text.parse().ok()?;
        Some(Self(
            doc.as_table()
                .iter()
                .filter_map(|(k, v)| Some((k.to_string(), Toml::of_item(v)?)))
                .collect(),
        ))
    }

    /// The overrides as a TOML table, one `key = value` line each.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.0 {
            out.push_str(&toml_key(k));
            out.push_str(" = ");
            v.write(&mut out);
            out.push('\n');
        }
        out
    }
}

fn toml_key(k: &str) -> String {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        k.to_string()
    } else {
        let mut s = String::new();
        Toml::Str(k.to_string()).write(&mut s);
        s
    }
}

impl Toml {
    /// Writes the value as an inline TOML value.
    fn write(&self, out: &mut String) {
        use std::fmt::Write as _;
        match self {
            Toml::Str(s) => {
                out.push('"');
                for c in s.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        c if c.is_control() => {
                            let _ = write!(out, "\\u{:04X}", c as u32);
                        }
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            Toml::Int(i) => {
                let _ = write!(out, "{i}");
            }
            Toml::Float(x) if x.is_nan() => out.push_str("nan"),
            Toml::Float(x) if x.is_infinite() => {
                out.push_str(if *x > 0.0 { "inf" } else { "-inf" })
            }
            // `{:?}` always writes a point or an exponent, as TOML needs.
            Toml::Float(x) => {
                let _ = write!(out, "{x:?}");
            }
            Toml::Bool(b) => {
                let _ = write!(out, "{b}");
            }
            Toml::List(l) => {
                out.push('[');
                for (n, v) in l.iter().enumerate() {
                    if n > 0 {
                        out.push_str(", ");
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Toml::Table(kv) => {
                out.push('{');
                for (n, (k, v)) in kv.iter().enumerate() {
                    out.push_str(if n > 0 { ", " } else { " " });
                    out.push_str(&toml_key(k));
                    out.push_str(" = ");
                    v.write(out);
                }
                out.push_str(if kv.is_empty() { "}" } else { " }" });
            }
            // A date never comes from a value; an empty string stands in.
            Toml::Other => out.push_str("\"\""),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> toml_edit::DocumentMut {
        text.parse().unwrap()
    }

    fn look(text: &str, files: &[&str]) -> Look {
        let d = doc(text);
        load_look(d.get("variant"), d.get("setting"), files)
    }

    fn one(setting: &str) -> Result<Setting, PackError> {
        let mut l = look(&format!("[[setting]]\n{setting}\n"), &[]);
        match l.problems.pop() {
            Some(p) => Err(p),
            None => Ok(l.settings.remove(0)),
        }
    }

    fn code(setting: &str) -> &'static str {
        one(setting).unwrap_err().code
    }

    #[test]
    fn each_type_reads_its_text_form_and_writes_it_back() {
        let cases = [
            (
                "type = \"color\"\ndefault = \"#000000\"",
                "#46e0ee",
                "#46E0EE",
            ),
            (
                "type = \"text\"\ndefault = \"\"\ntokens = [\"team\"]",
                "{team} wins",
                "{team} wins",
            ),
            ("type = \"int\"\ndefault = 0\nmin = -10", "-4", "-4"),
            ("type = \"number\"\ndefault = 0", "0.25", "0.25"),
            ("type = \"bool\"", "1", "1"),
            (
                "type = \"choice\"\nchoices = [{ id = \"a\", name = \"A\" }]",
                "a",
                "a",
            ),
            (
                "type = \"anchor\"\ndefault = { anchor = \"tc\" }",
                "br,-16,8",
                "br,-16,8",
            ),
            (
                "type = \"anchor\"\ndefault = { anchor = \"tc\" }",
                "br,0,0",
                "br",
            ),
            ("type = \"scale\"", "1.25", "1.25"),
            ("type = \"volume\"", "40", "40"),
        ];
        for (body, text, written) in cases {
            let s = one(&format!("key = \"k\"\nname = \"K\"\n{body}")).unwrap();
            let v = read_value(&s, &[], text).unwrap_or_else(|| panic!("{body}: {text}"));
            assert_eq!(text_form(&v), written, "{body}");
            assert_eq!(read_value(&s, &[], &text_form(&v)), Some(v), "{body}");
        }
    }

    #[test]
    fn each_type_keeps_to_its_bounds() {
        let k = "key = \"k\"\nname = \"K\"\n";
        let int = one(&format!(
            "{k}type = \"int\"\nmin = 0\nmax = 10\nstep = 5\ndefault = 5"
        ))
        .unwrap();
        assert_eq!(read_value(&int, &[], "10"), Some(Value::Int(10)));
        assert_eq!(read_value(&int, &[], "15"), None);
        let text = one(&format!("{k}type = \"text\"\nmax = 4\ndefault = \"\"")).unwrap();
        assert_eq!(
            read_value(&text, &[], "abcd"),
            Some(Value::Text("abcd".into()))
        );
        assert_eq!(read_value(&text, &[], "abcde"), None);
        assert_eq!(read_value(&text, &[], "é é"), None, "five bytes");
        assert_eq!(read_value(&text, &[], "a}"), None);
        let number = one(&format!(
            "{k}type = \"number\"\nmin = -1\nmax = 1\ndefault = 0"
        ))
        .unwrap();
        assert_eq!(read_value(&number, &[], "-1"), Some(Value::Number(-1.0)));
        assert_eq!(read_value(&number, &[], "1.000001"), None);
        assert_eq!(read_value(&number, &[], "-0.5"), Some(Value::Number(-0.5)));
        let scale = one(&format!("{k}type = \"scale\"\nmin = 0.5\nmax = 1.5")).unwrap();
        assert_eq!(read_value(&scale, &[], "0.5"), Some(Value::Scale(0.5)));
        assert_eq!(read_value(&scale, &[], "1.51"), None);
        let volume = one(&format!("{k}type = \"volume\"")).unwrap();
        assert_eq!(read_value(&volume, &[], "0"), Some(Value::Volume(0)));
        assert_eq!(read_value(&volume, &[], "-1"), None);
        let anchor = one(&format!(
            "{k}type = \"anchor\"\ndefault = {{ anchor = \"mc\" }}"
        ))
        .unwrap();
        assert!(read_value(&anchor, &[], "mc,200,-200").is_some());
        assert_eq!(read_value(&anchor, &[], "mc,0,-201"), None);
        assert_eq!(read_value(&anchor, &[], "xx"), None);
    }

    #[test]
    fn an_int_bound_stays_inside_32_bits() {
        let k = "key = \"k\"\nname = \"K\"\ntype = \"int\"\ndefault = 0\n";
        for field in ["min", "max"] {
            for bad in [-2147483649i64, 2147483648] {
                let p = one(&format!("{k}{field} = {bad}")).unwrap_err();
                let at = format!("setting.1.{field}");
                assert_eq!(p.code, "setting_range", "{field} = {bad}");
                assert_eq!(p.at.as_deref(), Some(at.as_str()));
            }
        }
        let s = one(&format!("{k}min = -2147483648\nmax = 2147483647")).unwrap();
        assert_eq!(
            s.kind,
            Kind::Int {
                min: -2147483648,
                max: 2147483647,
                step: 1,
                unit: None,
            }
        );
    }

    #[test]
    fn per_team_reads_one_value_a_team() {
        let s =
            one("key = \"k\"\nname = \"K\"\ntype = \"bool\"\nper_team = 2\nplayer = true").unwrap();
        assert_eq!(
            s.default,
            Value::Teams(vec![Value::Bool(false), Value::Bool(false)])
        );
        assert_eq!(
            read_value(&s, &[], "1;0"),
            Some(Value::Teams(vec![Value::Bool(true), Value::Bool(false)]))
        );
        assert_eq!(read_value(&s, &[], "1"), None);
        assert_eq!(read_value(&s, &[], "1;0;1"), None);
        assert_eq!(text_form(&s.default), "0;0");
        assert_eq!(
            code("key = \"k\"\nname = \"K\"\ntype = \"bool\"\nper_team = 2\ndefault = [true]"),
            "setting_default"
        );
        assert_eq!(
            code("key = \"k\"\nname = \"K\"\ntype = \"volume\"\nper_team = 2"),
            "setting_per_team"
        );
    }

    #[test]
    fn a_player_overrides_only_what_helps_reading() {
        for ty in ["bool", "scale", "volume"] {
            assert!(
                one(&format!(
                    "key = \"k\"\nname = \"K\"\ntype = \"{ty}\"\nplayer = true"
                ))
                .is_ok()
            );
        }
        assert_eq!(
            code("key = \"k\"\nname = \"K\"\ntype = \"text\"\nplayer = true\ndefault = \"\""),
            "setting_player"
        );
    }

    #[test]
    fn a_bad_table_leaves_only_itself_out() {
        let l = look(
            "[[variant]]\nset = \"Bad\"\nid = \"a\"\nname = \"A\"\ndir = \"assets/a\"\n\n\
             [[setting]]\nkey = \"k\"\nname = \"K\"\ntype = \"bool\"\n",
            &["assets/a/x.png"],
        );
        assert!(l.variants.is_empty());
        assert_eq!(l.settings.len(), 1);
        assert_eq!(l.problems.len(), 1);
        assert_eq!(l.problems[0].code, "variant_set");
    }

    #[test]
    fn resolving_takes_the_players_then_the_zones_then_the_default() {
        let l = look(
            "[[setting]]\nkey = \"arrows\"\nname = \"A\"\ntype = \"bool\"\nplayer = true\ndefault = true\n\
             [[setting]]\nkey = \"text\"\nname = \"T\"\ntype = \"text\"\ndefault = \"hi\"\n",
            &[],
        );
        let (arrows, text) = (&l.settings[0], &l.settings[1]);
        let zone = std::collections::BTreeMap::from([
            ("look.arrows".to_string(), b"0".to_vec()),
            ("look.text".to_string(), b"yo".to_vec()),
        ]);
        assert_eq!(resolve(arrows, &[], None, None), Value::Bool(true));
        assert_eq!(resolve(arrows, &[], Some(&zone), None), Value::Bool(false));
        assert_eq!(
            resolve(arrows, &[], Some(&zone), Some(&Toml::Bool(true))),
            Value::Bool(true)
        );
        assert_eq!(
            resolve(arrows, &[], Some(&zone), Some(&Toml::Str("off".into()))),
            Value::Bool(false),
            "an invalid override is skipped"
        );
        assert_eq!(
            resolve(text, &[], Some(&zone), Some(&Toml::Str("mine".into()))),
            Value::Text("yo".into()),
            "no override on a zone-only setting"
        );
        let bad = std::collections::BTreeMap::from([("look.text".to_string(), b"a\tb".to_vec())]);
        assert_eq!(
            resolve(text, &[], Some(&bad), None),
            Value::Text("hi".into())
        );
    }

    /// The example pack with this look and the variant folders' files.
    fn pack_with_look(manifest: &str, files: &[&str]) -> crate::pack::Pack {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/voice-menu");
        let mut pack = crate::pack::load_local(&dir).expect("the example pack loads");
        pack.manifest.look = LookDecl::parse(manifest).expect("the look is TOML");
        for f in files {
            pack.files.insert(f.to_string(), b"x".to_vec());
        }
        assert!(
            pack.look().problems.is_empty(),
            "{:?}",
            pack.look().problems
        );
        pack
    }

    fn held(entries: &[(&str, &str)]) -> oss_sandbox::client::PackSettings {
        oss_sandbox::client::PackSettings {
            revision: 1,
            entries: entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
                .collect(),
            can_configure: false,
        }
    }

    /// oss-client#515: a zone value that is not valid gives the default, and
    /// is warned about once for each key and text, not on every resolve.
    #[test]
    fn a_bad_zone_value_falls_back_and_is_warned_once() {
        use oss_sandbox::Value as V;
        let pack = pack_with_look(
            "[[setting]]\nkey = \"hud\"\nname = \"H\"\ntype = \"color\"\ndefault = \"#F5D04A\"\n",
            &[],
        );
        let warned = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let sink = warned.clone();
        let source = source_warning(&pack, None, move |key| sink.borrow_mut().push(key.into()));
        let hud =
            |settings: Option<&oss_sandbox::client::PackSettings>| source.get(settings).values;

        let red = held(&[("look.hud", "red")]);
        assert_eq!(hud(Some(&red)), [("hud".to_string(), V::str("#F5D04A"))]);
        assert_eq!(hud(Some(&red)), [("hud".to_string(), V::str("#F5D04A"))]);
        assert_eq!(*warned.borrow(), ["look.hud"], "once for the same text");

        assert_eq!(
            hud(Some(&held(&[("look.hud", "blue")]))),
            [("hud".to_string(), V::str("#F5D04A"))]
        );
        assert_eq!(warned.borrow().len(), 2, "a new bad text is warned about");

        assert_eq!(
            hud(Some(&held(&[("look.hud", "#46e0ee")]))),
            [("hud".to_string(), V::str("#46E0EE"))]
        );
        assert_eq!(hud(None), [("hud".to_string(), V::str("#F5D04A"))]);
        assert_eq!(
            warned.borrow().len(),
            2,
            "valid and absent values warn nothing"
        );
    }

    /// oss-client#515: values that are not text reach Lua in their shape (an
    /// anchor as a table), a `variant` setting chooses its set's folder, and
    /// a player's override counts only when the host passes overrides.
    #[test]
    fn the_shared_source_shapes_values_chooses_variants_and_takes_overrides() {
        use oss_sandbox::Value as V;
        let pack = pack_with_look(
            "[[variant]]\nset = \"skin\"\nid = \"plain\"\nname = \"Plain\"\ndir = \"assets/plain\"\n\
             [[variant]]\nset = \"skin\"\nid = \"gold\"\nname = \"Gold\"\ndir = \"assets/gold\"\n\
             [[setting]]\nkey = \"pos\"\nname = \"P\"\ntype = \"anchor\"\ndefault = { anchor = \"tc\" }\n\
             [[setting]]\nkey = \"skin\"\nname = \"S\"\ntype = \"variant\"\nfrom = \"skin\"\n\
             [[setting]]\nkey = \"arrows\"\nname = \"A\"\ntype = \"bool\"\nplayer = true\ndefault = true\n",
            &["assets/plain/a.png", "assets/gold/a.png"],
        );
        let zone = held(&[
            ("look.pos", "br,-16,8"),
            ("look.skin", "gold"),
            ("look.arrows", "0"),
        ]);
        let overrides = std::rc::Rc::new(std::cell::RefCell::new(Overrides(
            std::collections::BTreeMap::from([("arrows".to_string(), Toml::Bool(true))]),
        )));

        let bot = source(&pack, None).get(Some(&zone));
        let anchor = V::Object(std::collections::BTreeMap::from([
            ("anchor".to_string(), V::str("br")),
            ("dx".to_string(), V::Number(-16.0)),
            ("dy".to_string(), V::Number(8.0)),
        ]));
        assert_eq!(
            bot.values,
            [
                ("pos".to_string(), anchor.clone()),
                ("skin".to_string(), V::str("gold")),
                ("arrows".to_string(), V::Bool(false)),
            ]
        );
        assert_eq!(
            bot.sets,
            [oss_sandbox::client::LookSet {
                set: "skin".into(),
                chosen: "assets/gold".into(),
                default: "assets/plain".into(),
            }]
        );

        let client = source(&pack, Some(overrides.clone()));
        let player = client.get(Some(&zone));
        assert_eq!(player.values[2], ("arrows".to_string(), V::Bool(true)));
        overrides.borrow_mut().0.clear();
        let player = client.get(Some(&zone));
        assert_eq!(
            player.values[2],
            ("arrows".to_string(), V::Bool(false)),
            "read when resolved"
        );
    }

    #[test]
    fn overrides_survive_their_text() {
        let o = Overrides(std::collections::BTreeMap::from([
            (
                "colors".to_string(),
                Value::Teams(vec![Value::Color("#FF0000".into())]).to_toml(),
            ),
            ("scale".to_string(), Toml::Float(1.0)),
            (
                "panel".to_string(),
                Value::Anchor(Anchor {
                    anchor: "br".into(),
                    dx: -16,
                    dy: 8,
                })
                .to_toml(),
            ),
            ("odd key".to_string(), Toml::Str("q\"\\\u{1}".into())),
            ("on".to_string(), Toml::Bool(false)),
            ("n".to_string(), Toml::Int(-3)),
        ]));
        assert_eq!(Overrides::from_text(&o.to_text()), Some(o));
        assert_eq!(Overrides::from_text("not = = toml"), None);
    }
}
