//! Feature bundles: the spec's `feature-bundle` page. A bundle is one zip
//! with a server module (`server/`), a client pack (`pack/`) or both, and its
//! manifest `feature.toml`. This module checks a manifest and a bundle exactly
//! as the page says, with its codes and messages, resolves a bundle against
//! a zone and moves settings between versions; [`crate::feature_dir::build`] makes a bundle from
//! a feature's folder.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use oss_session::look::{Kind as LookKind, Look};
use oss_session::pack;
use toml::Value;

use crate::arena_file;
use crate::module_toml::{self, semver};
use crate::zip;

const MIB: u64 = 1 << 20;
/// Largest bundle archive (`too_large`).
pub const MAX_BUNDLE: usize = 8 * MIB as usize;

/// A problem found in a bundle or its manifest: the spec's `code`, `where`
/// it is, and its English `message`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bad {
    /// The spec's code, such as `unsafe_path`.
    pub code: &'static str,
    /// A field name, a bundle path, or nothing.
    pub at: Option<String>,
    /// The page's message, placeholders filled in.
    pub message: String,
    /// For `module_invalid`, `pack_invalid` and `npc_pack_invalid`: the inner
    /// problem's code.
    pub inner: Option<&'static str>,
}

impl Bad {
    fn new(code: &'static str, at: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            code,
            at: at.map(str::to_string),
            message: message.into(),
            inner: None,
        }
    }
}

impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Bad {}

type R<T> = Result<T, Bad>;

/// `pack` in `feature.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRef {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub cosmetic: bool,
}

/// `[requires]`, defaults filled in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Requires {
    pub server_api: Option<String>,
    pub client_api: Option<String>,
    pub server: Vec<String>,
    pub features: Vec<String>,
}

/// `[uses] ledger`, defaults filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ledger {
    pub earn_per_player_hour: i64,
    pub spend_per_player_hour: i64,
    pub items: Vec<String>,
    pub items_per_player_hour: i64,
}

/// `[uses]`, defaults filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uses {
    pub ledger: Option<Ledger>,
    pub store: String,
    pub scope: Vec<String>,
    /// `banners` (feature-bundle 0.9.0, only with `kind = "npcs"`): the
    /// banner packs its NPC pack grants from. Empty when absent.
    pub banners: Vec<String>,
}

/// One `[migrate]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrateEntry {
    /// Old key → new key.
    pub rename: BTreeMap<String, String>,
    pub drop: Vec<String>,
}

/// A limit in `[owner] settings`, as written: a whole number, or (for a
/// `number` setting) a fraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limit {
    Int(i64),
    Float(f64),
}

impl Limit {
    pub fn value(self) -> f64 {
        match self {
            Self::Int(i) => i as f64,
            Self::Float(x) => x,
        }
    }
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(i) => write!(f, "{i}"),
            Self::Float(x) => write!(f, "{x}"),
        }
    }
}

/// One entry of `[owner] settings`: what it narrows, each `None` when not given.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OwnerSetting {
    pub min: Option<Limit>,
    pub max: Option<Limit>,
    pub choices: Option<Vec<String>>,
}

/// `[owner]` (feature-bundle 0.4.0): an arena's owner may install the
/// feature and set these settings. Keys as written, in byte order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Owner {
    pub settings: BTreeMap<String, OwnerSetting>,
}

/// A valid `feature.toml`, with the defaults filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Feature {
    pub id: String,
    pub version: String,
    pub name: String,
    pub summary: String,
    pub license: String,
    pub authors: Vec<String>,
    pub homepage: Option<String>,
    pub module: Option<String>,
    pub pack: Option<PackRef>,
    pub requires: Requires,
    pub uses: Uses,
    /// By version.
    pub migrate: BTreeMap<String, MigrateEntry>,
    /// `None` without `[owner]`: for a zone's staff only.
    pub owner: Option<Owner>,
    /// `[pack_settings]` (feature-bundle 0.5.0): choices the zone passes to
    /// the pack, by key as written. Empty when absent.
    pub pack_settings: BTreeMap<String, PackChoice>,
    /// `kind` (feature-bundle 0.9.0): `Some("npcs")` for an NPC pack.
    pub kind: Option<String>,
    /// `[[graphics_slot]]` (feature-bundle 0.12.0): the pictures an arena may
    /// pick for the mode, in the manifest's order. Empty when absent.
    pub graphics_slots: Vec<GraphicsSlot>,
}

/// One `[[graphics_slot]]` (feature-bundle 0.12.0, "Graphics slots"): a stock
/// sheet the arena wears in place of the game's own (`sheet`), or a picture a
/// level-file object shows (`object`, with its largest size).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphicsSlot {
    pub id: String,
    pub label: String,
    pub hint: Option<String>,
    pub sheet: Option<String>,
    pub object: Option<u16>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    /// The slot's own picture: a bundle path directly in `graphics/`.
    pub stock: Option<String>,
}

impl GraphicsSlot {
    /// The size a picture must be, `(width, height, exactly)`: a sheet's own
    /// size exactly, or at most an object's `max_width` by `max_height`.
    /// `None` for a slot that takes no picture: one built by hand with a sheet
    /// that isn't a stock sheet, or without a sheet and both maxima.
    /// `parse_feature` never makes one.
    pub fn fits(&self) -> Option<(u32, u32, bool)> {
        match (&self.sheet, self.max_width, self.max_height) {
            (Some(s), _, _) => oss_session::stock_sheets::sheet_size(s).map(|(w, h)| (w, h, true)),
            (None, Some(w), Some(h)) => Some((w, h, false)),
            _ => None,
        }
    }
}

impl Feature {
    /// Whether the bundle is an NPC pack (`kind = "npcs"`).
    pub fn is_npc_pack(&self) -> bool {
        self.kind.as_deref() == Some("npcs")
    }
}

/// One `[pack_settings]` entry: `layout`, a `choice` whose choices are the
/// embedded pack's `[[layout]]` ids, or (feature-bundle 0.7.0) a `point` or
/// a `path` of tiles on the arena's map under any other key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackChoice {
    /// `choice`, `point` or `path`.
    pub ty: String,
    /// `layouts` for a `choice`; `None` otherwise.
    pub from: Option<String>,
    /// A `path`'s `min` and `max` tiles, defaults filled in; `None` otherwise.
    pub tiles: Option<(u32, u32)>,
}

impl PackChoice {
    /// A `point` or `path` choice as the setting it is checked as, its range
    /// its entry's; `None` for a `choice`.
    fn as_setting(&self, key: &str) -> Option<module_toml::Setting> {
        let ty = match self.ty.as_str() {
            "point" => "point",
            "path" => "path",
            _ => return None,
        };
        Some(module_toml::Setting {
            key: key.to_string(),
            ty,
            min: self.tiles.map(|(lo, _)| f64::from(lo)),
            max: self.tiles.map(|(_, hi)| f64::from(hi)),
            choices: Vec::new(),
        })
    }
}

/// A pack choice key (feature-bundle 0.7.0): 1 to 24 of `a`–`z`, `0`–`9`
/// and `_`, beginning with a letter.
fn is_choice_key(k: &str) -> bool {
    (1..=24).contains(&k.len())
        && k.as_bytes()[0].is_ascii_lowercase()
        && k.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Feature {
    /// The pack choice an `[owner]` key names, compared without regard to case.
    fn pack_choice(&self, k: &str) -> Option<&String> {
        self.pack_settings
            .keys()
            .find(|p| p.eq_ignore_ascii_case(k))
    }

    /// The name a bundle file has: `<id>-<version>.feature.zip`.
    pub fn file_name(&self) -> String {
        format!("{}-{}.feature.zip", self.id, self.version)
    }

    /// The embedded pack's path in the bundle, `pack/<id>-<version>.zip`.
    pub fn pack_path(&self) -> Option<String> {
        self.pack
            .as_ref()
            .map(|p| format!("pack/{}-{}.zip", p.id, p.version))
    }

    /// Where the bundle carries its pack's signature, if it carries one
    /// (feature-bundle 0.13.0): `pack/<pack_id>-<version>.pack.sig`.
    pub fn pack_sig_path(&self) -> Option<String> {
        self.pack
            .as_ref()
            .map(|p| format!("pack/{}-{}.pack.sig", p.id, p.version))
    }
}

// ---- values ---------------------------------------------------------------

/// A version, each part at most 65535.
pub fn version(s: &str) -> Option<[u64; 3]> {
    let (a, b, c) = semver(s)?;
    [a, b, c].iter().all(|n| *n <= 65535).then_some([a, b, c])
}

fn is_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

#[derive(Clone, Copy)]
enum Op {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
}

/// A version range: `(operator, version)` comparators.
pub struct Range(Vec<(Op, [u64; 3])>);

impl Range {
    /// Parses a version range, or `None` when it is not one.
    pub fn parse(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split(',').map(str::trim).collect();
        if !(1..=4).contains(&parts.len()) {
            return None;
        }
        let mut out = Vec::new();
        for p in parts {
            let (op, rest) = [
                (">=", Op::Ge),
                ("<=", Op::Le),
                (">", Op::Gt),
                ("<", Op::Lt),
                ("=", Op::Eq),
            ]
            .iter()
            .find_map(|(t, op)| p.strip_prefix(t).map(|r| (*op, r)))?;
            let rest = rest.trim_start();
            let nums: Vec<&str> = rest.split('.').collect();
            if nums.len() > 3 {
                return None;
            }
            let mut v = [0u64; 3];
            for (i, n) in nums.iter().enumerate() {
                if n.is_empty()
                    || !n.bytes().all(|b| b.is_ascii_digit())
                    || (n.len() > 1 && n.starts_with('0'))
                    || n.len() > 5
                {
                    return None;
                }
                v[i] = n.parse().ok()?;
                if v[i] > 65535 {
                    return None;
                }
            }
            out.push((op, v));
        }
        Some(Self(out))
    }

    /// Whether `v` satisfies every comparator.
    pub fn admits(&self, v: [u64; 3]) -> bool {
        self.0.iter().all(|(op, b)| match op {
            Op::Ge => v >= *b,
            Op::Gt => v > *b,
            Op::Le => v <= *b,
            Op::Lt => v < *b,
            Op::Eq => v == *b,
        })
    }
}

/// A capability requirement: name and minimum version (0 for any).
fn capability(e: &str) -> Option<(&str, u64)> {
    let (name, n) = match e.split_once(">=") {
        Some((name, n)) => {
            if n.is_empty()
                || !n.bytes().all(|b| b.is_ascii_digit())
                || (n.len() > 1 && n.starts_with('0'))
            {
                return None;
            }
            let n: u64 = if n.len() > 6 { 65536 } else { n.parse().ok()? };
            if !(1..=65535).contains(&n) {
                return None;
            }
            (name, n)
        }
        None => (e, 0),
    };
    let ok = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    ok.then_some((name, n))
}

/// A feature requirement split into its id and its range text (maybe empty).
fn feature_req(e: &str) -> (&str, &str) {
    let i = e.find(['<', '>', '=']).unwrap_or(e.len());
    e.split_at(i)
}

fn item_ok(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn setting_key_ok(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The look setting an `[owner]` key names (feature-bundle 0.8.0): the key
/// after `look.`, when it is `look.` and 1 to 24 letters, digits or `_`.
fn look_key(k: &str) -> Option<&str> {
    let rest = k.strip_prefix("look.")?;
    ((1..=24).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then_some(rest)
}

// ---- manifest -------------------------------------------------------------

fn wrong(f: &str, t: &str, at: &str) -> Bad {
    Bad::new("wrong_type", Some(at), format!("{f} must be {t}."))
}

fn text<'a>(f: &str, v: &'a Value, at: &str) -> R<&'a str> {
    v.as_str().ok_or_else(|| wrong(f, "text", at))
}

fn int(f: &str, v: &Value, at: &str) -> R<i64> {
    v.as_integer().ok_or_else(|| wrong(f, "a whole number", at))
}

fn list(f: &str, v: &Value, at: &str) -> R<Vec<String>> {
    v.as_array()
        .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_string)).collect())
        .ok_or_else(|| wrong(f, "a list of text", at))
}

fn table<'a>(f: &str, v: &'a Value, at: &str) -> R<&'a toml::Table> {
    v.as_table().ok_or_else(|| wrong(f, "a table", at))
}

fn length(f: &str, s: &str, lo: usize, hi: usize, at: &str) -> R<()> {
    if (lo..=hi).contains(&s.chars().count()) {
        Ok(())
    } else {
        Err(Bad::new(
            "bad_length",
            Some(at),
            format!("{f} must be {lo} to {hi} characters long."),
        ))
    }
}

fn missing(f: &str) -> Bad {
    Bad::new(
        "missing_field",
        Some(f),
        format!("feature.toml is missing the required field \"{f}\"."),
    )
}

fn invalid_id(f: &str, v: &str) -> Bad {
    Bad::new(
        "invalid_id",
        Some(f),
        format!(
            "{f} \"{v}\" is not a valid id: use lowercase letters, digits, \".\", \"_\" or \"-\" \
             (at most 64). The id must not start with \".\"."
        ),
    )
}

fn invalid_version(f: &str, v: &str) -> Bad {
    Bad::new(
        "invalid_version",
        Some(f),
        format!("{f} \"{v}\" is not a version like \"1.0.0\" (each part at most 65535)."),
    )
}

fn too_many(f: &str, n: usize) -> Bad {
    Bad::new(
        "too_many",
        Some(f),
        format!("{f} may list at most {n} entries."),
    )
}

fn bad_range(f: &str, v: &str) -> Bad {
    Bad::new(
        "bad_range",
        Some(f),
        format!("{f} \"{v}\" is not a version range like \">=0.4, <1\"."),
    )
}

fn bad_uses(f: &str, v: impl fmt::Display) -> Bad {
    Bad::new(
        "bad_uses",
        Some(f),
        format!("{f} \"{v}\" is not allowed in [uses]."),
    )
}

fn bad_owner(f: &str, v: impl fmt::Display) -> Bad {
    Bad::new(
        "bad_owner",
        Some("owner"),
        format!("{f} \"{v}\" is not allowed in [owner]."),
    )
}

fn bad_pack_settings(f: &str, v: impl fmt::Display) -> Bad {
    Bad::new(
        "bad_pack_settings",
        Some("pack_settings"),
        format!("{f} \"{v}\" is not allowed in [pack_settings]."),
    )
}

fn owner_mismatch(k: &str, d: impl fmt::Display) -> Bad {
    Bad::new(
        "owner_mismatch",
        Some("owner.settings"),
        format!("[owner] settings \"{k}\" does not fit the module: {d}"),
    )
}

fn sorted_keys(t: &toml::Table) -> Vec<&String> {
    let mut k: Vec<&String> = t.keys().collect();
    k.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    k
}

/// Checks the text of `feature.toml`, stopping at the first problem.
pub fn parse_feature(text_in: &str) -> R<Feature> {
    let d: toml::Table = text_in.parse().map_err(|_| {
        Bad::new(
            "toml_syntax",
            Some("feature.toml"),
            "feature.toml is not valid TOML.",
        )
    })?;
    let mut top = BTreeMap::new();
    for f in ["id", "version", "name", "summary", "license"] {
        let v = d.get(f).ok_or_else(|| missing(f))?;
        let s = text(f, v, f)?;
        match f {
            "id" if !is_id(s) => return Err(invalid_id(f, s)),
            "version" if version(s).is_none() => return Err(invalid_version(f, s)),
            "id" | "version" => {}
            "name" => length(f, s, 1, 64, f)?,
            "summary" => length(f, s, 1, 200, f)?,
            _ => length(f, s, 1, 64, f)?,
        }
        top.insert(f, s.to_string());
    }
    let authors = match d.get("authors") {
        None => Vec::new(),
        Some(v) => list("authors", v, "authors")?,
    };
    if authors.len() > 16 {
        return Err(too_many("authors", 16));
    }
    for a in &authors {
        length("each of authors", a, 1, 64, "authors")?;
    }
    let homepage = match d.get("homepage") {
        None => None,
        Some(v) => {
            let hp = text("homepage", v, "homepage")?;
            length("homepage", hp, 1, 256, "homepage")?;
            if !(hp.starts_with("https://") || hp.starts_with("http://")) {
                return Err(Bad::new(
                    "bad_homepage",
                    Some("homepage"),
                    "homepage must be a web address starting with https:// or http://.",
                ));
            }
            Some(hp.to_string())
        }
    };
    let module = match d.get("module") {
        None => None,
        Some(v) => {
            if text("module", v, "module")? != "server/" {
                return Err(Bad::new(
                    "bad_module",
                    Some("module"),
                    "module must be \"server/\".",
                ));
            }
            Some("server/".to_string())
        }
    };
    let pack = match d.get("pack") {
        None => None,
        Some(v) => Some(pack_ref(table("pack", v, "pack")?)?),
    };
    let kind = match d.get("kind") {
        None => None,
        Some(v) => {
            if text("kind", v, "kind")? != "npcs" {
                return Err(Bad::new("bad_kind", Some("kind"), "kind must be \"npcs\"."));
            }
            Some("npcs".to_string())
        }
    };
    let requires = requires(
        d.get("requires"),
        &top["id"],
        module.is_some(),
        pack.is_some(),
    )?;
    let uses = uses(d.get("uses"), &requires, kind.is_some())?;
    // since 0.9.0, after [uses]: an NPC pack needs the zone's NPC engine
    if kind.is_some() && !names_capability(&requires, "npc") {
        return Err(Bad::new(
            "npc_not_required",
            Some("requires.server"),
            "kind = \"npcs\" needs \"npc\" in [requires] server.",
        ));
    }
    let migrate = migrate_table(d.get("migrate"), &top["version"])?;
    let owner = owner_table(d.get("owner"))?;
    let pack_settings = pack_settings_table(d.get("pack_settings"), pack.is_some())?;
    // since 0.12.0, after [pack_settings]
    let graphics_slots = graphics_slots(d.get("graphics_slot"), module.is_some())?;
    let mut take = |k: &str| top.remove(k).expect("read above");
    Ok(Feature {
        id: take("id"),
        version: take("version"),
        name: take("name"),
        summary: take("summary"),
        license: take("license"),
        authors,
        homepage,
        module,
        pack,
        requires,
        uses,
        migrate,
        owner,
        pack_settings,
        kind,
        graphics_slots,
    })
}

fn bad_graphics_slot(f: &str, v: impl fmt::Display) -> Bad {
    Bad::new(
        "bad_graphics_slot",
        Some("graphics_slot"),
        format!("{f} \"{v}\" is not allowed in [[graphics_slot]]."),
    )
}

/// The members a `[[graphics_slot]]` may have, in the order the page checks
/// them; any other is checked last.
const SLOT_MEMBERS: [&str; 8] = [
    "id",
    "label",
    "hint",
    "sheet",
    "object",
    "max_width",
    "max_height",
    "stock",
];

/// `[[graphics_slot]]` (feature-bundle 0.12.0), as the page's messages order
/// it: an array of at most 16 tables, then each slot in order, its members
/// `id`, `label`, `hint`, `sheet`, `object`, `max_width`, `max_height`,
/// `stock`, and an unknown member last. A missing, not allowed or wrongly
/// typed member names itself; a value that breaks its rule, or repeats an
/// earlier slot's `id`, `sheet` or `object`, is quoted. A valid `object`
/// without a module is `bad_requires`, before the slot's next member.
fn graphics_slots(v: Option<&Value>, module: bool) -> R<Vec<GraphicsSlot>> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    let Value::Array(all) = v else {
        return Err(bad_graphics_slot("graphics_slot", "graphics_slot"));
    };
    if all.len() > 16 {
        return Err(bad_graphics_slot("graphics_slot", all.len()));
    }
    let mut out: Vec<GraphicsSlot> = Vec::new();
    for (i, e) in all.iter().enumerate() {
        let n = i + 1;
        let Value::Table(t) = e else {
            return Err(bad_graphics_slot("graphics_slot", n));
        };
        let f = format!("graphics_slot[{n}]");
        let bad = |v: &dyn fmt::Display| bad_graphics_slot(&f, v);
        let text_of = |m: &str| -> R<Option<&str>> {
            match t.get(m) {
                None => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.as_str())),
                Some(_) => Err(bad(&m)),
            }
        };
        let whole = |m: &str| -> R<Option<i64>> {
            match t.get(m) {
                None => Ok(None),
                Some(Value::Integer(x)) => Ok(Some(*x)),
                Some(_) => Err(bad(&m)),
            }
        };
        let id = text_of("id")?.ok_or_else(|| bad(&"id"))?;
        let id_ok = (1..=24).contains(&id.len())
            && id.starts_with(|c: char| c.is_ascii_lowercase())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !id_ok || out.iter().any(|s| s.id == id) {
            return Err(bad(&id));
        }
        let label = text_of("label")?.ok_or_else(|| bad(&"label"))?;
        if !(1..=48).contains(&label.chars().count()) {
            return Err(bad(&label));
        }
        let hint = text_of("hint")?;
        if let Some(h) = hint
            && !(1..=200).contains(&h.chars().count())
        {
            return Err(bad(&h));
        }
        let sheet = text_of("sheet")?;
        if sheet.is_none() && !t.contains_key("object") {
            return Err(bad(&"sheet"));
        }
        if let Some(s) = sheet
            && (oss_session::stock_sheets::sheet_size(s).is_none()
                || out.iter().any(|o| o.sheet.as_deref() == Some(s)))
        {
            return Err(bad(&s));
        }
        if sheet.is_some() && t.contains_key("object") {
            return Err(bad(&"object"));
        }
        let object = whole("object")?;
        if let Some(o) = object {
            if !(0..=32767).contains(&o) || out.iter().any(|s| s.object == Some(o as u16)) {
                return Err(bad(&o));
            }
            if !module {
                return Err(Bad::new(
                    "bad_requires",
                    Some("graphics_slot"),
                    format!("{f}.object is only for a bundle with a module."),
                ));
            }
        }
        let mut max = [None, None];
        for (k, m) in ["max_width", "max_height"].into_iter().enumerate() {
            match (object, whole(m)?) {
                (None, Some(_)) | (Some(_), None) => return Err(bad(&m)),
                (Some(_), Some(x)) if !(1..=2048).contains(&x) => return Err(bad(&x)),
                (Some(_), Some(x)) => max[k] = Some(x as u32),
                (None, None) => {}
            }
        }
        let stock = text_of("stock")?;
        if let Some(s) = stock {
            let ok = bundle_path_ok(s)
                && s.matches('/').count() == 1
                && s.strip_prefix("graphics/")
                    .is_some_and(|n| n.ends_with(".png") || n.ends_with(".bmp"));
            if !ok {
                return Err(bad(&s));
            }
        }
        if let Some(k) = sorted_keys(t)
            .into_iter()
            .find(|k| !SLOT_MEMBERS.contains(&k.as_str()))
        {
            return Err(bad(k));
        }
        out.push(GraphicsSlot {
            id: id.to_string(),
            label: label.to_string(),
            hint: hint.map(str::to_string),
            sheet: sheet.map(str::to_string),
            object: object.map(|o| o as u16),
            max_width: max[0],
            max_height: max[1],
            stock: stock.map(str::to_string),
        });
    }
    Ok(out)
}

/// Whether `[requires] server` names the capability `name`.
fn names_capability(req: &Requires, name: &str) -> bool {
    req.server
        .iter()
        .any(|e| capability(e).is_some_and(|(n, _)| n == name))
}

/// A TOML value written out, for a message that quotes one: text in quotes,
/// a list in brackets, a table inline.
fn written(v: &Value) -> String {
    match v {
        Value::String(t) => format!("{t:?}"),
        Value::Integer(i) => i.to_string(),
        Value::Float(x) => x.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Datetime(d) => d.to_string(),
        Value::Array(a) => format!("[{}]", a.iter().map(written).collect::<Vec<_>>().join(", ")),
        Value::Table(t) => format!(
            "{{ {} }}",
            t.iter()
                .map(|(k, v)| format!("{k} = {}", written(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `[pack_settings]` (feature-bundle 0.5.0, 0.7.0), as the page's messages
/// order it: the table, then `bad_requires` without a pack, then each entry
/// in byte order of its key (the key rule, at most 8): `type`, whether its
/// kind fits the key, `from` or a path's `min`, `max` and `min` over `max`,
/// and an unknown member last.
fn pack_settings_table(v: Option<&Value>, pack: bool) -> R<BTreeMap<String, PackChoice>> {
    let mut out = BTreeMap::new();
    let Some(v) = v else {
        return Ok(out);
    };
    let t = v
        .as_table()
        .ok_or_else(|| bad_pack_settings("pack_settings", "pack_settings"))?;
    if !pack {
        return Err(Bad::new(
            "bad_requires",
            Some("pack_settings"),
            "pack_settings is only for a bundle with a pack.",
        ));
    }
    // a value as written: text without its quotes
    let shown = |v: &Value| match v {
        Value::String(t) => t.clone(),
        other => written(other),
    };
    for (i, k) in sorted_keys(t).into_iter().enumerate() {
        if !is_choice_key(k) || i >= 8 {
            return Err(bad_pack_settings("pack_settings", k));
        }
        let e = t[k]
            .as_table()
            .ok_or_else(|| bad_pack_settings("pack_settings", k))?;
        let f = format!("pack_settings.{k}");
        let ty = match e.get("type") {
            None => return Err(bad_pack_settings(&f, "type")),
            Some(v) => match v.as_str() {
                Some(ty @ ("choice" | "point" | "path")) => ty,
                _ => return Err(bad_pack_settings(&f, shown(v))),
            },
        };
        if (ty == "choice") != (k == "layout") {
            return Err(bad_pack_settings("pack_settings", k));
        }
        let mut choice = PackChoice {
            ty: ty.into(),
            from: None,
            tiles: None,
        };
        let members: &[&str] = match ty {
            "choice" => {
                match e.get("from") {
                    None => return Err(bad_pack_settings(&f, "from")),
                    Some(v) if v.as_str() != Some("layouts") => {
                        return Err(bad_pack_settings(&f, shown(v)));
                    }
                    Some(_) => {}
                }
                choice.from = Some("layouts".into());
                &["type", "from"]
            }
            "point" => &["type"],
            _ => {
                let count = |m: &str, default: u32| match e.get(m) {
                    None => Ok(default),
                    Some(Value::Integer(n)) if (2..=64).contains(n) => Ok(*n as u32),
                    Some(v) => Err(bad_pack_settings(&f, shown(v))),
                };
                let lo = count("min", 2)?;
                let hi = count("max", 64)?;
                if lo > hi {
                    return Err(bad_pack_settings(&f, lo));
                }
                choice.tiles = Some((lo, hi));
                &["type", "min", "max"]
            }
        };
        if let Some(m) = sorted_keys(e)
            .into_iter()
            .find(|m| !members.contains(&m.as_str()))
        {
            return Err(bad_pack_settings(&f, m));
        }
        out.insert(k.clone(), choice);
    }
    Ok(out)
}

/// `[owner]`'s shape, as the page's Owner section orders it: the table's
/// keys, then the settings' count, then each entry in byte order of its key,
/// and its members in the order `min`, `max`, `choices`.
fn owner_table(v: Option<&Value>) -> R<Option<Owner>> {
    let Some(v) = v else {
        return Ok(None);
    };
    let t = v.as_table().ok_or_else(|| bad_owner("owner", "owner"))?;
    if let Some(k) = sorted_keys(t).into_iter().find(|k| *k != "settings") {
        return Err(bad_owner("owner", k));
    }
    let mut owner = Owner::default();
    let Some(s) = t.get("settings") else {
        return Ok(Some(owner));
    };
    let s = s.as_table().ok_or_else(|| bad_owner("owner", "settings"))?;
    if s.len() > 64 {
        return Err(bad_owner("owner.settings", "{}"));
    }
    let mut seen = BTreeSet::new();
    for k in sorted_keys(s) {
        if !(setting_key_ok(k) || look_key(k).is_some()) || !seen.insert(k.to_ascii_lowercase()) {
            return Err(bad_owner("owner.settings", k));
        }
        let e = s[k]
            .as_table()
            .ok_or_else(|| bad_owner("owner.settings", k))?;
        let f = format!("owner.settings.{k}");
        if let Some(m) = sorted_keys(e)
            .into_iter()
            .find(|m| !matches!(m.as_str(), "min" | "max" | "choices"))
        {
            return Err(bad_owner(&f, m));
        }
        let limit = |m: &str| match e.get(m) {
            None => Ok(None),
            Some(Value::Integer(i)) => Ok(Some(Limit::Int(*i))),
            Some(Value::Float(x)) if x.is_finite() => Ok(Some(Limit::Float(*x))),
            Some(_) => Err(bad_owner(&f, m)),
        };
        let (min, max) = (limit("min")?, limit("max")?);
        let choices = match e.get("choices") {
            None => None,
            Some(Value::Array(a)) if (1..=32).contains(&a.len()) => {
                let mut out: Vec<String> = Vec::new();
                for x in a {
                    let c = x.as_str().ok_or_else(|| bad_owner(&f, "choices"))?;
                    if !(1..=32).contains(&c.chars().count()) || out.iter().any(|o| o == c) {
                        return Err(bad_owner(&f, c));
                    }
                    out.push(c.to_string());
                }
                Some(out)
            }
            Some(_) => return Err(bad_owner(&f, "choices")),
        };
        owner
            .settings
            .insert(k.clone(), OwnerSetting { min, max, choices });
    }
    Ok(Some(owner))
}

/// Which setting types a member of an `[owner]` entry narrows.
fn member_allowed(m: &str, ty: &str) -> bool {
    match m {
        "min" => matches!(
            ty,
            "int" | "number" | "regions" | "staged_regions" | "path" | "stops"
        ),
        "max" => matches!(
            ty,
            "int" | "number" | "text" | "regions" | "staged_regions" | "path" | "stops"
        ),
        "choices" => ty == "choice",
        _ => false,
    }
}

/// `[owner] settings` against the module's settings (step 11.6), or, for a
/// bundle without a module (step 12), against none. Since feature-bundle
/// 0.6.0 a `staged_regions` setting may be one, `min` and `max` counting its
/// stages within its own (1 to 16 when it gives none).
fn check_owner(f: &Feature, settings: &[module_toml::Setting]) -> R<()> {
    let Some(owner) = &f.owner else {
        return Ok(());
    };
    // entries that name a pack choice are checked against the pack (step
    // 13.5), and since 0.8.0 those that name a look setting too (step 13.6),
    // when the bundle has a pack: without one a `look.` key is checked as
    // any other, and names no module setting
    for (k, lim) in owner
        .settings
        .iter()
        .filter(|(k, _)| f.pack_choice(k).is_none())
    {
        if look_key(k).is_some() && f.pack.is_some() {
            continue;
        }
        let Some(s) = settings.iter().find(|s| s.key.eq_ignore_ascii_case(k)) else {
            return Err(owner_mismatch(k, "the module has no such setting."));
        };
        owner_entry_fits(k, lim, s)?;
    }
    Ok(())
}

/// One `[owner] settings` entry against the setting it names: its members
/// allowed for the type, each within its own end of the setting's range, and
/// `min` at most `max`.
fn owner_entry_fits(k: &str, lim: &OwnerSetting, s: &module_toml::Setting) -> R<()> {
    {
        let not_allowed =
            |m: &str| owner_mismatch(k, format!("{m} is not allowed for a {} setting.", s.ty));
        for (m, given) in [("min", lim.min), ("max", lim.max)] {
            let Some(v) = given else { continue };
            // a fraction only narrows a `number`
            if !member_allowed(m, s.ty) || (matches!(v, Limit::Float(_)) && s.ty != "number") {
                return Err(not_allowed(m));
            }
            // each narrows its own end: min at least the setting's min, max at
            // most its max (a max below the setting's min is "min is greater
            // than max", below)
            let outside = match m {
                "min" => s.min.is_some_and(|lo| v.value() < lo),
                _ => s.max.is_some_and(|hi| v.value() > hi),
            };
            if outside {
                return Err(owner_mismatch(
                    k,
                    format!("{m} is outside the setting's own range."),
                ));
            }
        }
        let lo = lim.min.map(Limit::value).or(s.min);
        let hi = lim.max.map(Limit::value).or(s.max);
        if let (Some(lo), Some(hi)) = (lo, hi)
            && (lim.min.is_some() || lim.max.is_some())
            && lo > hi
        {
            return Err(owner_mismatch(k, "min is greater than max."));
        }
        if let Some(cs) = &lim.choices {
            if !member_allowed("choices", s.ty) {
                return Err(not_allowed("choices"));
            }
            if let Some(c) = cs.iter().find(|c| !s.choices.contains(c)) {
                return Err(owner_mismatch(
                    k,
                    format!("\"{c}\" is not one of the setting's choices."),
                ));
            }
        }
    }
    Ok(())
}

fn pack_ref(pk: &toml::Table) -> R<PackRef> {
    let mut got = Vec::new();
    for k in ["id", "version", "sha256"] {
        let f = format!("pack.{k}");
        let v = pk.get(k).ok_or_else(|| missing(&f))?;
        let s = text(&f, v, &f)?;
        match k {
            "id" if !is_id(s) => return Err(invalid_id(&f, s)),
            "version" if version(s).is_none() => return Err(invalid_version(&f, s)),
            "sha256"
                if !(s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) =>
            {
                return Err(Bad::new(
                    "bad_sha256",
                    Some("pack.sha256"),
                    "pack.sha256 must be a 64-character lowercase SHA-256.",
                ));
            }
            _ => {}
        }
        got.push(s.to_string());
    }
    let cosmetic = match pk.get("cosmetic") {
        None => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| wrong("pack.cosmetic", "true or false", "pack.cosmetic"))?,
    };
    for k in sorted_keys(pk) {
        if !["id", "version", "sha256", "cosmetic"].contains(&k.as_str()) {
            return Err(Bad::new(
                "unknown_key",
                Some("pack"),
                format!("pack has no key \"{k}\"."),
            ));
        }
    }
    let [id, version, sha256]: [String; 3] = got.try_into().expect("three keys");
    Ok(PackRef {
        id,
        version,
        sha256,
        cosmetic,
    })
}

fn requires(v: Option<&Value>, own_id: &str, module: bool, pack: bool) -> R<Requires> {
    let empty = toml::Table::new();
    let rq = match v {
        None => &empty,
        Some(v) => table("requires", v, "requires")?,
    };
    let mut out = Requires::default();
    match rq.get("server_api") {
        None if module => return Err(missing("requires.server_api")),
        None => {}
        Some(v) => {
            let f = "requires.server_api";
            let s = text(f, v, f)?;
            if !module {
                return Err(Bad::new(
                    "bad_requires",
                    Some(f),
                    format!("{f} is only for a bundle with a module."),
                ));
            }
            if Range::parse(s).is_none() {
                return Err(bad_range(f, s));
            }
            out.server_api = Some(s.to_string());
        }
    }
    if let Some(v) = rq.get("client_api") {
        let f = "requires.client_api";
        let s = text(f, v, f)?;
        if !pack {
            return Err(Bad::new(
                "bad_requires",
                Some(f),
                format!("{f} is only for a bundle with a pack."),
            ));
        }
        if Range::parse(s).is_none() {
            return Err(bad_range(f, s));
        }
        out.client_api = Some(s.to_string());
    }
    for key in ["server", "features"] {
        let f = format!("requires.{key}");
        let lst = match rq.get(key) {
            None => Vec::new(),
            Some(v) => list(&f, v, &f)?,
        };
        if lst.len() > 16 {
            return Err(too_many(&f, 16));
        }
        let entry = format!("{f} entry");
        let mut seen = BTreeSet::new();
        for e in &lst {
            let bad = || {
                Bad::new(
                    "bad_requirement",
                    Some(&f),
                    format!("{entry} \"{e}\" is not a valid requirement, or repeats one."),
                )
            };
            if key == "server" {
                let (name, _) = capability(e).ok_or_else(bad)?;
                if !seen.insert(name.to_string()) {
                    return Err(bad());
                }
            } else {
                let (fid, rng) = feature_req(e);
                if !is_id(fid)
                    || (!rng.is_empty() && Range::parse(rng).is_none())
                    || seen.contains(fid)
                {
                    return Err(bad());
                }
                if fid == own_id {
                    return Err(Bad::new(
                        "self_reference",
                        Some(&f),
                        format!("{entry} cannot name this feature itself (\"{e}\")."),
                    ));
                }
                seen.insert(fid.to_string());
            }
        }
        if key == "server" {
            out.server = lst;
        } else {
            out.features = lst;
        }
    }
    for k in sorted_keys(rq) {
        if !["server_api", "client_api", "server", "features"].contains(&k.as_str()) {
            return Err(Bad::new(
                "unknown_key",
                Some("requires"),
                format!("requires has no key \"{k}\"."),
            ));
        }
    }
    Ok(out)
}

fn uses(v: Option<&Value>, req: &Requires, npc_pack: bool) -> R<Uses> {
    let empty = toml::Table::new();
    let us = match v {
        None => &empty,
        Some(v) => table("uses", v, "uses")?,
    };
    let ledger = match us.get("ledger") {
        None => None,
        Some(v) => {
            let lg = table("uses.ledger", v, "uses.ledger")?;
            if !names_capability(req, "ledger") {
                return Err(Bad::new(
                    "ledger_not_required",
                    Some("uses.ledger"),
                    "[uses] ledger needs \"ledger\" in [requires] server.",
                ));
            }
            let amount = |k: &str, hi: i64| -> R<i64> {
                let f = format!("uses.ledger.{k}");
                let n = match lg.get(k) {
                    None => 0,
                    Some(v) => int(&f, v, &f)?,
                };
                if !(0..=hi).contains(&n) {
                    return Err(bad_uses(&f, n));
                }
                Ok(n)
            };
            let earn = amount("earn_per_player_hour", 1_000_000)?;
            let spend = amount("spend_per_player_hour", 1_000_000)?;
            let f = "uses.ledger.items";
            let items = match lg.get("items") {
                None => Vec::new(),
                Some(v) => list(f, v, f)?,
            };
            if items.len() > 32 {
                return Err(too_many(f, 32));
            }
            for x in &items {
                if !item_ok(x) || items.iter().filter(|y| *y == x).count() > 1 {
                    return Err(bad_uses(f, x));
                }
            }
            let per = amount("items_per_player_hour", 1000)?;
            for k in sorted_keys(lg) {
                if ![
                    "earn_per_player_hour",
                    "spend_per_player_hour",
                    "items",
                    "items_per_player_hour",
                ]
                .contains(&k.as_str())
                {
                    return Err(bad_uses("uses.ledger", k));
                }
            }
            Some(Ledger {
                earn_per_player_hour: earn,
                spend_per_player_hour: spend,
                items,
                items_per_player_hour: per,
            })
        }
    };
    let store = match us.get("store") {
        None => "none".to_string(),
        Some(v) => {
            let s = text("uses.store", v, "uses.store")?;
            if s != "none" && s != "module" {
                return Err(bad_uses("uses.store", s));
            }
            s.to_string()
        }
    };
    // since 0.9.0, only in an NPC pack: pack ids, at most 16, no repeats.
    // Outside one, `banners` is refused here, in its place in the table
    // (after `store`, before `scope` and the unknown keys), as the vectors'
    // `where` of `uses.banners` reads it; the spec's "as an unknown key
    // would be" leaves that order open.
    let banners = match us.get("banners") {
        None => Vec::new(),
        Some(_) if !npc_pack => {
            return Err(Bad {
                at: Some("uses.banners".into()),
                ..bad_uses("uses", "banners")
            });
        }
        Some(v) => {
            let f = "uses.banners";
            let b = list(f, v, f)?;
            if b.len() > 16 {
                return Err(too_many(f, 16));
            }
            for (i, x) in b.iter().enumerate() {
                if !is_id(x) || b[..i].contains(x) {
                    return Err(bad_uses(f, x));
                }
            }
            b
        }
    };
    let scope = match us.get("scope") {
        None => vec!["zone".to_string(), "arena".to_string()],
        Some(v) => {
            let sc = list("uses.scope", v, "uses.scope")?;
            let off = sc.iter().find(|x| {
                !(x.as_str() == "zone" || x.as_str() == "arena")
                    || sc.iter().filter(|y| y == x).count() > 1
            });
            if let Some(x) = off {
                return Err(bad_uses("uses.scope", x));
            }
            if sc.is_empty() {
                return Err(bad_uses("uses.scope", "[]"));
            }
            sc
        }
    };
    for k in sorted_keys(us) {
        if !["ledger", "store", "banners", "scope"].contains(&k.as_str()) {
            return Err(bad_uses("uses", k));
        }
    }
    Ok(Uses {
        ledger,
        store,
        scope,
        banners,
    })
}

fn migrate_table(v: Option<&Value>, own: &str) -> R<BTreeMap<String, MigrateEntry>> {
    let empty = toml::Table::new();
    let mg = match v {
        None => &empty,
        Some(v) => table("migrate", v, "migrate")?,
    };
    if mg.len() > 32 {
        return Err(too_many("migrate", 32));
    }
    let mine = version(own).expect("checked before");
    let mut out = BTreeMap::new();
    for v in sorted_keys(mg) {
        let bm = |d: String| {
            Bad::new(
                "bad_migrate",
                Some("migrate"),
                format!("[migrate] \"{v}\" is not a valid entry: {d}"),
            )
        };
        let Some(ver) = version(v) else {
            return Err(bm("it is not a version like \"1.0.0\".".into()));
        };
        if ver > mine {
            return Err(bm("it is newer than the bundle's version.".into()));
        }
        let e = table(&format!("migrate.{v}"), &mg[v], "migrate")?;
        if e.keys().any(|k| k != "rename" && k != "drop") {
            return Err(bm("it has a member other than rename and drop.".into()));
        }
        if e.is_empty() {
            return Err(bm("it has neither rename nor drop.".into()));
        }
        let rename = match e.get("rename") {
            None => &empty,
            Some(r) => table(&format!("migrate.{v}.rename"), r, "migrate")?,
        };
        let drop = match e.get("drop") {
            None => Vec::new(),
            Some(d) => list(&format!("migrate.{v}.drop"), d, "migrate")?,
        };
        if rename.len() > 64 || drop.len() > 64 {
            return Err(bm("it has more than 64 renames or 64 drops.".into()));
        }
        let mut pairs = BTreeMap::new();
        for (a, b) in rename {
            let b = text(&format!("migrate.{v}.rename.{a}"), b, "migrate")?;
            for k in [a.as_str(), b] {
                if !setting_key_ok(k) {
                    return Err(bm(format!("\"{k}\" is not a valid setting key.")));
                }
            }
            if a.eq_ignore_ascii_case(b) {
                return Err(bm(format!("\"{a}\" is renamed to itself.")));
            }
            pairs.insert(a.clone(), b.to_string());
        }
        for k in &drop {
            if !setting_key_ok(k) {
                return Err(bm(format!("\"{k}\" is not a valid setting key.")));
            }
        }
        out.insert(
            v.clone(),
            MigrateEntry {
                rename: pairs,
                drop,
            },
        );
    }
    Ok(out)
}

// ---- archive --------------------------------------------------------------

/// The module of a valid bundle: from `server/module.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInfo {
    pub id: String,
    pub version: String,
    pub api: String,
}

/// The pack of a valid bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackInfo {
    /// `pack/<id>-<version>.zip`.
    pub path: String,
    /// SHA-256 of the pack archive: its pack identity.
    pub archive_sha256: [u8; 32],
    /// The pack's content hash.
    pub content_hash: [u8; 32],
    /// The ids of the layouts it offers, in order (pack-format 0.4.0); empty
    /// for none, as for a `[[layout]]` that breaks a rule.
    pub layouts: Vec<String>,
}

/// A bundle that passed every check.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// SHA-256 of the archive.
    pub archive_sha256: [u8; 32],
    pub feature: Feature,
    pub module: Option<ModuleInfo>,
    pub pack: Option<PackInfo>,
    /// For an NPC pack (feature-bundle 0.9.0): what its NPC files hold.
    pub npc_pack: Option<NpcPackInfo>,
    /// Every file, by bundle path.
    pub files: BTreeMap<String, Vec<u8>>,
}

/// The pack signature a valid bundle carries, as a zone that installs it
/// keeps it (feature-bundle 0.13.0, the `pack_signature` operation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackSignature {
    /// The bundle carries none: the pack is unsigned.
    None,
    /// It verifies against the pack's archive, with the key it names: the
    /// file's text and that key.
    Verified { text: String, key: [u8; 32] },
    /// It fails (`bad_signature_file` or `bad_signature`): a zone keeps none
    /// and installs the pack as unsigned.
    Fails(Bad),
}

impl Bundle {
    /// The pack signature this bundle carries, checked as a zone checks it:
    /// against the pack archive's SHA-256, with the key the file names as the
    /// one trusted key. Never part of [`check`]: a missing, malformed or
    /// failing pack signature never makes a bundle invalid.
    pub fn pack_signature(&self) -> PackSignature {
        let (Some(path), Some(pack)) = (self.feature.pack_sig_path(), &self.pack) else {
            return PackSignature::None;
        };
        let Some(text) = self.files.get(&path) else {
            return PackSignature::None;
        };
        match crate::sign::verify_pack_signature_own(&pack.archive_sha256, text) {
            Ok(key) => PackSignature::Verified {
                text: String::from_utf8(text.clone()).expect("a parsed signature file is UTF-8"),
                key,
            },
            Err(b) => PackSignature::Fails(b),
        }
    }
}

/// What a valid NPC pack's files hold, as `check_npc_pack` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpcPackInfo {
    /// Its NPCs' ids, in the checker's order.
    pub npcs: Vec<String>,
    /// Its quests' and world events' ids, in the checker's order.
    pub quests: Vec<String>,
    /// Whether it has a module (`false` for a data-only pack).
    pub hooks: bool,
}

fn bundle_path_ok(p: &str) -> bool {
    if p == "README.md" || p == "CHANGELOG.md" {
        return true;
    }
    if p.len() > 128 || p.starts_with('/') || p.contains('\\') {
        return false;
    }
    p.split('/').all(|c| {
        !c.is_empty()
            && c != "."
            && c != ".."
            && c.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Root,
    Server,
    /// Since 0.9.0: an NPC pack's files in `server/`.
    Npc,
    Pack,
    Media,
    /// Since 0.9.0: a mode's map and level files.
    Arena,
    /// Since 0.12.0: graphics slots' stock pictures.
    Graphics,
}

/// The folders of `server/` that hold NPC files.
const NPC_DIRS: [&str; 3] = ["npcs", "loot", "quests"];

/// Where a file may be by the layout, or `None` when it is outside it.
fn place(p: &str) -> Option<Place> {
    let parts: Vec<&str> = p.split('/').collect();
    match parts.as_slice() {
        [one] => ["feature.toml", "README.md", "CHANGELOG.md"]
            .contains(one)
            .then_some(Place::Root),
        ["server", "module.toml" | "main.lua"] => Some(Place::Server),
        ["server", "places.toml" | "rewards.toml" | "spawners.toml"] => Some(Place::Npc),
        ["server", "scripts", ..] => Some(Place::Server),
        ["server", d, ..] if NPC_DIRS.contains(d) => Some(Place::Npc),
        ["server", ..] => None,
        ["pack", ..] => Some(Place::Pack),
        ["media", ..] => Some(Place::Media),
        ["arena", ..] => Some(Place::Arena),
        ["graphics", ..] => Some(Place::Graphics),
        _ => None,
    }
}

fn file_type_ok(p: &str, at: Place) -> bool {
    let last = p.rsplit('/').next().unwrap_or(p);
    let ext = last.rsplit_once('.').map_or("", |(_, e)| e);
    let depth = p.matches('/').count();
    match at {
        Place::Root => true,
        Place::Server => p == "server/module.toml" || ext == "lua",
        // since 0.13.0 also a pack signature file; any other .sig is file_type
        Place::Pack => depth == 1 && (ext == "zip" || is_pack_sig(p)),
        Place::Media => (ext == "png" || ext == "jpg") && depth == 1,
        // a .npc.toml directly in npcs/, a .toml in loot/, a .quest.toml in
        // quests/, or one of the three named files
        Place::Npc => match p.split('/').nth(1) {
            Some("npcs") => depth == 2 && last.ends_with(".npc.toml"),
            Some("loot") => depth == 2 && ext == "toml",
            Some("quests") => depth == 2 && last.ends_with(".quest.toml"),
            _ => true,
        },
        Place::Arena => (ext == "lvl" || ext == "lvz") && depth == 1,
        Place::Graphics => (ext == "png" || ext == "bmp") && depth == 1,
    }
}

/// Whether `p` is named as a pack signature file (feature-bundle 0.13.0).
/// Such a file never counts for `pack_missing` or `pack_undeclared`.
fn is_pack_sig(p: &str) -> bool {
    p.ends_with(".pack.sig")
}

/// The one-file limit for `p`: `(code, bytes)`.
fn limit_for(p: &str, at: Place) -> Option<(&'static str, u64)> {
    if at == Place::Server && p.ends_with(".lua") {
        return Some(("script_too_large", 262_144));
    }
    // the pack's archive; a pack signature file is never read by checking
    // (feature-bundle 0.13.0), so no limit of its own
    if at == Place::Pack && !is_pack_sig(p) {
        return Some(("file_too_large", 4 * MIB));
    }
    if [
        "README.md",
        "CHANGELOG.md",
        "feature.toml",
        "server/module.toml",
    ]
    .contains(&p)
    {
        return Some(("file_too_large", 65_536));
    }
    match at {
        Place::Media => Some(("file_too_large", MIB)),
        Place::Npc => Some(("file_too_large", 65_536)),
        Place::Arena if p.ends_with(".lvl") => Some(("file_too_large", 2 * MIB)),
        Place::Arena => Some(("file_too_large", 4 * MIB)),
        Place::Graphics => Some(("file_too_large", MIB)),
        _ => None,
    }
}

fn unexpected(p: &str) -> Bad {
    Bad::new(
        "unexpected_path",
        Some(p),
        format!("{p} is outside feature.toml, server/, pack/, media/, README.md and CHANGELOG.md."),
    )
}

/// Runs the page's checks on a bundle archive, in order, stopping at the
/// first problem.
pub fn check(data: &[u8]) -> R<Bundle> {
    if data.len() > MAX_BUNDLE {
        return Err(Bad::new(
            "too_large",
            None,
            format!(
                "The bundle is {} bytes; bundles may be at most 8 MiB (8388608 bytes).",
                data.len()
            ),
        ));
    }
    let entries = zip::entries(data)
        .ok_or_else(|| Bad::new("not_zip", None, "The bundle is not a readable zip archive."))?;
    let files: Vec<&zip::Entry> = entries.iter().filter(|e| !e.is_dir()).collect();
    if files.len() > 512 {
        return Err(Bad::new(
            "too_many_files",
            None,
            format!(
                "The bundle has {} files; bundles may have at most 512.",
                files.len()
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    for e in &entries {
        let p = e.name.as_str();
        let name = if e.is_dir() { &p[..p.len() - 1] } else { p };
        if !matches!(e.method, 0 | 8) || e.flags & 1 != 0 {
            return Err(Bad::new(
                "unsupported_zip",
                Some(p),
                format!(
                    "{p} is encrypted or uses a compression method other than stored or deflate."
                ),
            ));
        }
        if e.is_symlink() {
            return Err(Bad::new(
                "symlink",
                Some(p),
                format!("{p} is a symbolic link; bundles may not contain links."),
            ));
        }
        if !bundle_path_ok(name) {
            return Err(Bad::new(
                "unsafe_path",
                Some(p),
                format!(
                    "{p} is not a valid bundle path: use relative paths with \"/\" and only lowercase letters, digits, \".\", \"_\" and \"-\"."
                ),
            ));
        }
        if !seen.insert(name.to_string()) {
            return Err(Bad::new(
                "duplicate_path",
                Some(p),
                format!("{p} appears more than once in the bundle."),
            ));
        }
        if e.is_dir() {
            let parts: Vec<&str> = name.split('/').collect();
            let ok = match parts.as_slice() {
                ["server", rest @ ..] => rest
                    .first()
                    .is_none_or(|s| *s == "scripts" || NPC_DIRS.contains(s)),
                [top, ..] => ["pack", "media", "arena", "graphics"].contains(top),
                [] => false,
            };
            if !ok {
                return Err(unexpected(p));
            }
            continue;
        }
        let at = place(name).ok_or_else(|| unexpected(p))?;
        if !file_type_ok(name, at) {
            return Err(Bad::new(
                "file_type",
                Some(p),
                format!("{p} has a file type bundles may not contain there."),
            ));
        }
        if let Some((code, max)) = limit_for(name, at)
            && e.size > max
        {
            let n = e.size;
            let message = if code == "script_too_large" {
                format!("{p} is {n} bytes; scripts may be at most 256 KiB (262144 bytes).")
            } else {
                format!("{p} is {n} bytes; it may be at most {max} bytes.")
            };
            return Err(Bad::new(code, Some(p), message));
        }
    }
    // media/, since 0.9.0 arena/ and since 0.12.0 graphics/ hold at most 16
    // files each
    for dir in ["media/", "arena/", "graphics/"] {
        let n = files.iter().filter(|e| e.name.starts_with(dir)).count();
        if n > 16 {
            return Err(Bad::new(
                "too_many_files",
                Some(dir),
                format!("The bundle has {n} files in {dir}; bundles may have at most 16 there."),
            ));
        }
    }
    let total: u64 = files.iter().map(|e| e.size).sum();
    if total > 16 * MIB {
        return Err(Bad::new(
            "too_large_unpacked",
            None,
            format!(
                "The bundle unpacks to {total} bytes; bundles may unpack to at most 16 MiB (16777216 bytes)."
            ),
        ));
    }
    if !files.iter().any(|e| e.name == "feature.toml") {
        return Err(Bad::new(
            "missing_manifest",
            None,
            "The bundle has no feature.toml at its root.",
        ));
    }
    let mut content = BTreeMap::new();
    for e in &files {
        let data = zip::read(data, e).ok_or_else(|| {
            Bad::new(
                "corrupt",
                Some(&e.name),
                format!(
                    "{} is damaged: its contents do not match the zip directory.",
                    e.name
                ),
            )
        })?;
        content.insert(e.name.clone(), data);
    }
    let text = std::str::from_utf8(&content["feature.toml"]).map_err(|_| {
        Bad::new(
            "toml_syntax",
            Some("feature.toml"),
            "feature.toml is not valid TOML.",
        )
    })?;
    let f = parse_feature(text)?;
    // the module's files: server/ without, since 0.9.0, the NPC files
    let has_server = content
        .keys()
        .any(|n| n.starts_with("server/") && place(n) != Some(Place::Npc));
    if f.module.is_some() && !has_server {
        return Err(Bad::new(
            "module_missing",
            Some("module"),
            "feature.toml names a module, but the bundle has no server/ folder.",
        ));
    }
    if has_server && f.module.is_none() {
        return Err(Bad::new(
            "module_undeclared",
            Some("module"),
            "The bundle has a server/ folder, but feature.toml does not set module = \"server/\".",
        ));
    }
    let want = f.pack_path();
    if let (Some(w), Some(p)) = (&want, &f.pack)
        && !content.contains_key(w)
    {
        return Err(Bad::new(
            "pack_missing",
            Some(w),
            format!(
                "feature.toml names the pack {} {}, but the bundle has no {w}.",
                p.id, p.version
            ),
        ));
    }
    for p in content
        .keys()
        .filter(|n| n.starts_with("pack/") && !is_pack_sig(n))
    {
        if Some(p) != want.as_ref() {
            return Err(Bad::new(
                "pack_undeclared",
                Some(p),
                format!("{p} is in pack/, but feature.toml does not name it as the bundle's pack."),
            ));
        }
    }
    // Since feature-bundle 0.3.0 a pack with no module and no native capability is a
    // pack-only bundle; only a bundle with nothing at all to install is refused.
    if f.module.is_none() && f.pack.is_none() && f.requires.server.is_empty() {
        return Err(Bad::new(
            "no_server_half",
            Some("requires.server"),
            "The bundle has no module and no pack, so [requires] server must name the capability that is its server half.",
        ));
    }
    // since 0.9.0, in zip order: NPC files only in an NPC pack, arena/ files
    // never in one
    let order: Vec<&str> = files.iter().map(|e| e.name.as_str()).collect();
    if !f.is_npc_pack()
        && let Some(p) = order.iter().find(|p| place(p) == Some(Place::Npc))
    {
        return Err(Bad::new(
            "npc_files_undeclared",
            Some(p),
            format!("{p} is an NPC pack file, but feature.toml does not set kind = \"npcs\"."),
        ));
    }
    if f.is_npc_pack()
        && let Some(p) = order.iter().find(|p| place(p) == Some(Place::Arena))
    {
        return Err(Bad::new(
            "arena_in_npc_pack",
            Some(p),
            format!("{p} is an arena file, which a bundle of kind \"npcs\" may not have."),
        ));
    }
    // since 0.12.0: each slot's stock is in the bundle (in slot order), and
    // each graphics/ file is some slot's stock (in zip order)
    for s in &f.graphics_slots {
        if let Some(p) = &s.stock
            && !content.contains_key(p)
        {
            return Err(Bad::new(
                "graphics_missing",
                Some(p),
                format!(
                    "graphics_slot \"{}\" names {p}, but the bundle has no such file.",
                    s.id
                ),
            ));
        }
    }
    if let Some(p) = order.iter().find(|p| {
        place(p) == Some(Place::Graphics)
            && !f
                .graphics_slots
                .iter()
                .any(|s| s.stock.as_deref() == Some(**p))
    }) {
        return Err(Bad::new(
            "graphics_undeclared",
            Some(p),
            format!("{p} is in graphics/, but no graphics slot names it."),
        ));
    }
    // since 0.13.0, in zip order: a pack signature file other than the pack's
    // own (any at all without a pack). The file itself is never read here.
    let own_sig = f.pack_sig_path();
    if let Some(p) = order.iter().find(|p| {
        place(p) == Some(Place::Pack) && is_pack_sig(p) && Some(**p) != own_sig.as_deref()
    }) {
        return Err(Bad::new(
            "pack_signature_undeclared",
            Some(p),
            format!("{p} is in pack/, but it is not the signature of the bundle's pack."),
        ));
    }
    let (module, settings) = match f.module {
        None => {
            // step 12: no module, so no settings an owner could set
            check_owner(&f, &[])?;
            (None, Vec::new())
        }
        Some(_) => {
            let (info, settings) = check_module(&f, &content)?;
            (Some(info), settings)
        }
    };
    let mut scripts = false;
    let pack = match (&f.pack, &want) {
        (Some(p), Some(w)) => {
            let (info, look, has_scripts) = check_pack(p, w, &content[w])?;
            check_pack_choices(&f, &info)?;
            check_owner_look(&f, &look)?;
            scripts = has_scripts;
            Some(info)
        }
        _ => None,
    };
    let npc_pack = if f.is_npc_pack() {
        Some(check_npc_files(&f, &content, &settings, &want, scripts)?)
    } else {
        None
    };
    check_arena_files(&order, &content)?;
    check_stock_pictures(&f, &content)?;
    Ok(Bundle {
        archive_sha256: pack::sha256(data),
        feature: f,
        module,
        pack,
        npc_pack,
        files: content,
    })
}

/// A picture's width and height from its header (feature-bundle 0.12.0,
/// "Graphics slots"), by its ending: only these bytes are read, nothing is
/// decoded. `None` when the header isn't there or a side is less than 1.
pub fn picture_size(path: &str, b: &[u8]) -> Option<(u32, u32)> {
    let u32_be = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().expect("4 bytes"));
    let u32_le = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().expect("4 bytes"));
    let i32_le = |i: usize| i32::from_le_bytes(b[i..i + 4].try_into().expect("4 bytes"));
    let (w, h) = if path.ends_with(".png") {
        if b.len() < 24 || b[..8] != *b"\x89PNG\r\n\x1a\n" || &b[12..16] != b"IHDR" {
            return None;
        }
        (u32_be(16), u32_be(20))
    } else {
        if b.len() < 26 || &b[..2] != b"BM" || u32_le(14) < 40 {
            return None;
        }
        // a negative height is a picture stored top row first; i32::MIN has no
        // absolute value in 32 bits
        let (w, h) = (i32_le(18), i32_le(22));
        (
            u32::try_from(w).ok()?,
            h.checked_abs().and_then(|h| u32::try_from(h).ok())?,
        )
    };
    (w >= 1 && h >= 1).then_some((w, h))
}

/// Step 16 (feature-bundle 0.12.0), each slot's stock in slot order: its
/// header (`graphics_image`), then whether it fits the slot (`graphics_size`).
fn check_stock_pictures(f: &Feature, content: &BTreeMap<String, Vec<u8>>) -> R<()> {
    for (n, s) in f.graphics_slots.iter().enumerate() {
        let Some(p) = &s.stock else { continue };
        let Some((w, h)) = picture_size(p, &content[p]) else {
            let t = if p.ends_with(".png") { "PNG" } else { "BMP" };
            return Err(Bad::new(
                "graphics_image",
                Some(p),
                format!("{p} is not a {t} image whose size can be read."),
            ));
        };
        let Some((mw, mh, exactly)) = s.fits() else {
            return Err(bad_graphics_slot(
                &format!("graphics_slot[{}]", n + 1),
                &s.id,
            ));
        };
        let ok = if exactly {
            (w, h) == (mw, mh)
        } else {
            w <= mw && h <= mh
        };
        if !ok {
            let d = if exactly { "exactly" } else { "at most" };
            return Err(Bad::new(
                "graphics_size",
                Some(p),
                format!(
                    "{p} is {w}×{h}; graphics_slot \"{}\" takes {d} {mw}×{mh}.",
                    s.id
                ),
            ));
        }
    }
    Ok(())
}

/// Step 14 (feature-bundle 0.9.0), in an NPC pack: a data-only pack's pack
/// holds no client scripts; the NPC files pass `check_npc_pack`, given every
/// file in `server/` by its path, the module's settings, and no map, banner
/// packs or reserved ships, its first error being the bundle's; and each
/// banner pack `rewards.toml` uses is in `[uses] banners`.
fn check_npc_files(
    f: &Feature,
    content: &BTreeMap<String, Vec<u8>>,
    settings: &[module_toml::Setting],
    pack_path: &Option<String>,
    pack_scripts: bool,
) -> R<NpcPackInfo> {
    let hooks = f.module.is_some();
    if !hooks
        && pack_scripts
        && let Some(p) = pack_path
    {
        return Err(Bad::new(
            "npc_pack_scripts",
            Some(p),
            format!("{p} holds client scripts, which a data-only NPC pack's pack may not have."),
        ));
    }
    // A file that is not text is left out of the check: check_npc_pack
    // reports it as an input problem (`wrong_type`, "{path} must be text."),
    // in byte order of its path, after the problems with its settings and
    // before any file's own.
    let mut files = BTreeMap::new();
    let mut not_text = None;
    for (p, b) in content.iter().filter(|(p, _)| p.starts_with("server/")) {
        match std::str::from_utf8(b) {
            Ok(t) => {
                files.insert(p.clone(), t.to_string());
            }
            Err(_) => {
                not_text.get_or_insert(p.as_str());
            }
        }
    }
    let cx = oss_npc::check::CheckContext {
        settings: settings
            .iter()
            .map(|s| {
                let numeric = matches!(s.ty, "int" | "number");
                oss_npc::check::SettingDecl {
                    key: s.key.clone(),
                    kind: s.ty.to_string(),
                    min: s.min.filter(|_| numeric),
                    max: s.max.filter(|_| numeric),
                }
            })
            .collect(),
        ..oss_npc::check::CheckContext::default()
    };
    let report = oss_npc::check::check_report(&oss_npc::check::NpcPack { files }, &cx);
    let first = report
        .problems
        .iter()
        .find(|p| p.severity == oss_npc::check::Severity::Error);
    if let Some(path) = not_text
        && first.is_none_or(|e| e.file.is_some())
    {
        return Err(Bad {
            inner: Some("wrong_type"),
            ..Bad::new(
                "npc_pack_invalid",
                Some(path),
                format!("{path} is not a valid NPC pack file: {path} must be text."),
            )
        });
    }
    if let Some(e) = first {
        // The bundle message needs a path, and a pack-check error without a
        // file (a settings problem such as `setting_clash`) has none: the
        // spec leaves `where` open there, so it names the NPC files' folder.
        let p = e.file.as_deref().unwrap_or("server/");
        return Err(Bad {
            inner: Some(e.code),
            ..Bad::new(
                "npc_pack_invalid",
                Some(p),
                format!("{p} is not a valid NPC pack file: {}", e.message),
            )
        });
    }
    for b in uses_banners(content) {
        if !f.uses.banners.contains(&b) {
            return Err(Bad::new(
                "banners_not_used",
                Some("server/rewards.toml"),
                format!(
                    "server/rewards.toml uses the banner pack \"{b}\", which [uses] banners does not list."
                ),
            ));
        }
    }
    Ok(NpcPackInfo {
        npcs: report.npcs.into_iter().map(|n| n.id).collect(),
        quests: report.quests.into_iter().map(|q| q.id).collect(),
        hooks,
    })
}

/// The banner packs `server/rewards.toml` lists in `uses_banners`, in order;
/// none when it has no such list (the NPC checker has passed the file).
fn uses_banners(content: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let Some(table) = content
        .get("server/rewards.toml")
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|t| t.parse::<toml::Table>().ok())
    else {
        return Vec::new();
    };
    table
        .get("uses_banners")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Step 15 (feature-bundle 0.9.0): the `arena/` files in zip order. A second
/// map is `too_many_maps`; a file whose name or content fails the zone
/// link's check for its kind is `arena_file_invalid`.
fn check_arena_files(order: &[&str], content: &BTreeMap<String, Vec<u8>>) -> R<()> {
    let mut maps = 0;
    for p in order.iter().filter(|p| place(p) == Some(Place::Arena)) {
        let name = p.strip_prefix("arena/").unwrap_or(p);
        // step 4 let only .lvl and .lvz files into arena/
        let Some(kind) = arena_file::Kind::of(name) else {
            continue;
        };
        if kind == arena_file::Kind::Map {
            maps += 1;
            if maps > 1 {
                return Err(Bad::new(
                    "too_many_maps",
                    Some(p),
                    format!("{p} is a second map; arena/ may hold one."),
                ));
            }
        }
        let data = content.get(*p).map_or(&[][..], Vec::as_slice);
        let ok = arena_file::name_ok(name)
            && match kind {
                arena_file::Kind::Map => arena_file::map_ok(data),
                arena_file::Kind::Level => arena_file::level_ok(data),
            };
        if !ok {
            return Err(Bad::new(
                "arena_file_invalid",
                Some(p),
                format!(
                    "{p} does not pass the zone link's check for a {}.",
                    kind.noun()
                ),
            ));
        }
    }
    Ok(())
}

fn check_module(
    f: &Feature,
    content: &BTreeMap<String, Vec<u8>>,
) -> R<(ModuleInfo, Vec<module_toml::Setting>)> {
    const AT: &str = "server/module.toml";
    let Some(raw) = content.get(AT) else {
        return Err(Bad::new(
            "missing_module_manifest",
            Some(AT),
            "The bundle has no server/module.toml.",
        ));
    };
    if !content.contains_key("server/main.lua") {
        return Err(Bad::new(
            "missing_main",
            Some("server/main.lua"),
            "The bundle has no server/main.lua.",
        ));
    }
    let mm = std::str::from_utf8(raw)
        .ok()
        .and_then(|t| module_toml::check(t).ok())
        .ok_or_else(|| Bad {
            inner: Some("bad_manifest"),
            ..Bad::new(
                "module_invalid",
                Some(AT),
                "server/module.toml is not a valid module manifest (bad_manifest).",
            )
        })?;
    if mm.version != f.version {
        return Err(Bad::new(
            "version_mismatch",
            Some(AT),
            format!(
                "server/module.toml has version \"{}\", but the bundle is version \"{}\".",
                mm.version, f.version
            ),
        ));
    }
    let range = f.requires.server_api.as_deref().unwrap_or_default();
    let admitted = version(&mm.api)
        .zip(Range::parse(range))
        .is_some_and(|(v, r)| r.admits(v));
    if !admitted {
        return Err(Bad::new(
            "api_mismatch",
            Some(AT),
            format!(
                "server/module.toml is written for server API {}, which [requires] server_api \"{range}\" does not admit.",
                mm.api
            ),
        ));
    }
    if let (Some(p), Some(mp)) = (&f.pack, &mm.pack)
        && *mp != p.id
    {
        return Err(Bad::new(
            "module_pack_mismatch",
            Some(AT),
            format!(
                "server/module.toml sends its data as pack \"{mp}\", but the bundle's pack is \"{}\".",
                p.id
            ),
        ));
    }
    check_owner(f, &mm.settings)?;
    // step 11.7: a pack choice's key is not a module setting's
    for k in f.pack_settings.keys() {
        if let Some(s) = mm.settings.iter().find(|s| s.key.eq_ignore_ascii_case(k)) {
            return Err(Bad::new(
                "pack_setting_clash",
                Some("pack_settings"),
                format!(
                    "pack_settings \"{k}\" has the name of the module setting \"{}\".",
                    s.key
                ),
            ));
        }
    }
    // step 11.8 (0.9.0): npc = true exactly in an NPC pack
    if mm.npc != f.is_npc_pack() {
        return Err(Bad::new(
            "npc_kind_mismatch",
            Some(AT),
            "server/module.toml must set npc = true in a bundle of kind \"npcs\", and only there.",
        ));
    }
    // step 11.9 (0.9.0): each NPC pack it uses is a required feature, and
    // then the zone's NPC engine is required too
    for id in &mm.npcs {
        if !f.requires.features.iter().any(|e| feature_req(e).0 == id) {
            return Err(Bad::new(
                "npcs_not_required",
                Some(AT),
                format!(
                    "server/module.toml uses the NPC pack \"{id}\", which [requires] features does not name."
                ),
            ));
        }
    }
    if !mm.npcs.is_empty() && !names_capability(&f.requires, "npc") {
        return Err(Bad::new(
            "npc_not_required",
            Some("requires.server"),
            "A module with npcs needs \"npc\" in [requires] server.",
        ));
    }
    let info = ModuleInfo {
        id: mm.id,
        version: mm.version,
        api: mm.api,
    };
    Ok((info, mm.settings))
}

/// Steps 13.1 to 13.3: the pack's hash, its own checks and its identity.
/// Also gives its look, and whether it holds client scripts (a file under
/// `scripts/` or an `entry`), for step 14.1.
fn check_pack(p: &PackRef, at: &str, zip_bytes: &[u8]) -> R<(PackInfo, Look, bool)> {
    let sha = pack::sha256(zip_bytes);
    if pack::hex(&sha) != p.sha256 {
        return Err(Bad::new(
            "pack_hash",
            Some(at),
            format!("{at} does not match pack.sha256 in feature.toml."),
        ));
    }
    // The pack format's compatibility gates are not applied.
    let inner = pack::validate_archive(zip_bytes, u8::MAX, u8::MAX).map_err(|e| Bad {
        inner: Some(e.code),
        ..Bad::new(
            "pack_invalid",
            Some(at),
            format!("{at} is not a valid pack: {}", e.message),
        )
    })?;
    let m = &inner.manifest;
    let fields = [
        ("pack_id", m.pack_id.clone(), p.id.clone()),
        ("version", m.version.clone(), p.version.clone()),
        ("cosmetic", m.cosmetic.to_string(), p.cosmetic.to_string()),
    ];
    if let Some((f, v, s)) = fields.iter().find(|(_, v, s)| v != s) {
        return Err(Bad::new(
            "pack_mismatch",
            Some(at),
            format!("{at} has {f} \"{v}\", but feature.toml says \"{s}\"."),
        ));
    }
    let info = PackInfo {
        path: at.to_string(),
        archive_sha256: sha,
        content_hash: inner.content_hash,
        layouts: m.layouts.iter().map(|l| l.id.clone()).collect(),
    };
    let scripts = m.entry.is_some() || inner.files.keys().any(|k| k.starts_with("scripts/"));
    Ok((info, inner.look(), scripts))
}

/// Step 13.6 (feature-bundle 0.8.0): the `[owner] settings` entries that name
/// a look setting, in byte order of their keys, fit the pack's look: the pack
/// declares it (its key matched without regard to case); `min` and `max` only
/// for an `int`, `number` or `scale` setting, a fraction only for the last
/// two, each within its own end of the setting's range and `min` at most
/// `max`; `choices` only for a `choice` setting (its choices' ids) or a
/// `variant` setting (the ids of its set's variants). A `[[setting]]` the
/// pack format refused does not fail step 2 (pack-format "Look"): the pack
/// then has no look settings, so each `look.` key names none
/// (subspace-extensions#258 asks the spec to say so).
fn check_owner_look(f: &Feature, look: &Look) -> R<()> {
    let Some(owner) = &f.owner else {
        return Ok(());
    };
    for (k, lim) in &owner.settings {
        let Some(name) = look_key(k) else { continue };
        let Some(s) = look
            .settings
            .iter()
            .find(|s| s.key.eq_ignore_ascii_case(name))
        else {
            return Err(owner_mismatch(k, "the pack has no such look setting."));
        };
        let ty = s.kind.name();
        let not_allowed =
            |m: &str| owner_mismatch(k, format!("{m} is not allowed for a {ty} setting."));
        let range = match &s.kind {
            LookKind::Int { min, max, .. } => Some((*min as f64, *max as f64)),
            LookKind::Number { min, max, .. } | LookKind::Scale { min, max } => Some((*min, *max)),
            _ => None,
        };
        for (m, given) in [("min", lim.min), ("max", lim.max)] {
            let Some(v) = given else { continue };
            let Some((lo, hi)) = range else {
                return Err(not_allowed(m));
            };
            // a fraction only narrows a `number` or a `scale`
            if matches!(v, Limit::Float(_)) && matches!(s.kind, LookKind::Int { .. }) {
                return Err(not_allowed(m));
            }
            let outside = match m {
                "min" => v.value() < lo,
                _ => v.value() > hi,
            };
            if outside {
                return Err(owner_mismatch(
                    k,
                    format!("{m} is outside the setting's own range."),
                ));
            }
        }
        if let Some((lo, hi)) = range
            && (lim.min.is_some() || lim.max.is_some())
            && lim.min.map_or(lo, Limit::value) > lim.max.map_or(hi, Limit::value)
        {
            return Err(owner_mismatch(k, "min is greater than max."));
        }
        let Some(cs) = &lim.choices else { continue };
        match &s.kind {
            LookKind::Choice { choices } => {
                if let Some(c) = cs.iter().find(|c| !choices.iter().any(|x| &x.id == *c)) {
                    return Err(owner_mismatch(
                        k,
                        format!("\"{c}\" is not one of the setting's choices."),
                    ));
                }
            }
            LookKind::Variant { from } => {
                let of_set =
                    |c: &String| look.variants.iter().any(|v| &v.set == from && &v.id == c);
                if let Some(c) = cs.iter().find(|c| !of_set(c)) {
                    return Err(owner_mismatch(
                        k,
                        format!("\"{c}\" is not a variant of the set \"{from}\"."),
                    ));
                }
            }
            _ => return Err(not_allowed("choices")),
        }
    }
    Ok(())
}

/// Steps 13.4 and 13.5: each pack choice that takes the pack's layouts finds
/// some, and the `[owner]` entries that name a pack choice fit it.
fn check_pack_choices(f: &Feature, p: &PackInfo) -> R<()> {
    for (k, c) in &f.pack_settings {
        if c.from.as_deref() == Some("layouts") && p.layouts.is_empty() {
            return Err(Bad::new(
                "no_layouts",
                Some("pack_settings"),
                format!(
                    "pack_settings \"{k}\" takes its choices from the pack's layouts, but {} offers none.",
                    p.path
                ),
            ));
        }
    }
    let Some(owner) = &f.owner else {
        return Ok(());
    };
    for (k, lim) in owner
        .settings
        .iter()
        .filter(|(k, _)| f.pack_choice(k).is_some())
    {
        // a point or path: as that setting, its range its entry's (0.7.0)
        let choice = f
            .pack_settings
            .iter()
            .find(|(p, _)| p.eq_ignore_ascii_case(k))
            .map(|(_, c)| c);
        if let Some(s) = choice.and_then(|c| c.as_setting(k)) {
            owner_entry_fits(k, lim, &s)?;
            continue;
        }
        for (m, given) in [("min", lim.min.is_some()), ("max", lim.max.is_some())] {
            if given {
                return Err(owner_mismatch(
                    k,
                    format!("{m} is not allowed for a choice setting."),
                ));
            }
        }
        if let Some(c) = lim
            .choices
            .iter()
            .flatten()
            .find(|c| !p.layouts.contains(c))
        {
            return Err(owner_mismatch(
                k,
                format!("\"{c}\" is not one of the pack's layouts."),
            ));
        }
    }
    Ok(())
}

// ---- resolve --------------------------------------------------------------

/// What a zone says about itself, for [`resolve`].
#[derive(Debug, Clone, Default)]
pub struct Zone {
    /// The Lua server module API version it implements.
    pub server_api: String,
    /// Native capability → version.
    pub capabilities: BTreeMap<String, u64>,
    /// Installed feature → version.
    pub features: BTreeMap<String, String>,
    /// Every module it runs → the feature that installed it, or none.
    pub modules: BTreeMap<String, Option<String>>,
}

/// One condition that does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmet {
    pub kind: &'static str,
    pub name: Option<String>,
    pub need: String,
    pub have: Option<String>,
}

/// Every reason the bundle `f` (with its module's id and api, if it has a
/// module) cannot run in `zone` in `scope`; empty when it can.
pub fn resolve(f: &Feature, module: Option<(&str, &str)>, zone: &Zone, scope: &str) -> Vec<Unmet> {
    let mut out = Vec::new();
    let unmet = |kind, name: Option<&str>, need: &str, have: Option<String>| Unmet {
        kind,
        name: name.map(str::to_string),
        need: need.to_string(),
        have,
    };
    let zv = version(&zone.server_api);
    if f.module.is_some() {
        let range = f.requires.server_api.as_deref().unwrap_or_default();
        let ok = zv
            .zip(Range::parse(range))
            .is_some_and(|(v, r)| r.admits(v));
        if !ok {
            out.push(unmet(
                "server_api",
                None,
                range,
                Some(zone.server_api.clone()),
            ));
        }
        let api = module.map_or("", |m| m.1);
        let ok = version(api)
            .zip(zv)
            .is_some_and(|(m, z)| m[0] == z[0] && m[1] <= z[1]);
        if !ok {
            out.push(unmet(
                "module_api",
                None,
                api,
                Some(zone.server_api.clone()),
            ));
        }
    }
    let mid = module.map(|m| m.0);
    if let Some(id) = mid
        && let Some(owner) = zone.modules.get(id)
        && owner.as_deref() != Some(f.id.as_str())
    {
        out.push(unmet("module_taken", Some(id), &f.id, owner.clone()));
    }
    if zone.features.contains_key(&f.id) {
        let mut old: Vec<&String> = zone
            .modules
            .iter()
            .filter(|(_, o)| o.as_deref() == Some(f.id.as_str()))
            .map(|(m, _)| m)
            .collect();
        old.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        for m in old {
            if Some(m.as_str()) != mid {
                out.push(unmet("module_changed", None, m, mid.map(str::to_string)));
            }
        }
    }
    for e in &f.requires.server {
        let (name, n) = capability(e).expect("checked when parsed");
        let have = zone.capabilities.get(name);
        if have.is_none_or(|h| *h < n) {
            out.push(unmet("capability", Some(name), e, have.map(u64::to_string)));
        }
    }
    for e in &f.requires.features {
        let (fid, rng) = feature_req(e);
        let have = zone.features.get(fid);
        let ok = have.is_some_and(|h| {
            rng.is_empty()
                || version(h)
                    .zip(Range::parse(rng))
                    .is_some_and(|(v, r)| r.admits(v))
        });
        if !ok {
            out.push(unmet("feature", Some(fid), e, have.cloned()));
        }
    }
    if !f.uses.scope.iter().any(|s| s == scope) {
        out.push(unmet("scope", None, scope, Some(f.uses.scope.join(","))));
    }
    out
}

// ---- migrate --------------------------------------------------------------

/// What [`migrate`] did to one arena's section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Migrated {
    /// The section after updating.
    pub settings: BTreeMap<String, String>,
    /// `(from, to)`, `from` as the section spelled it.
    pub renamed: Vec<(String, String)>,
    pub dropped: Vec<String>,
    pub conflicts: Vec<String>,
}

/// Moves one arena's settings from installed version `from` to `f`'s
/// version, as the spec page's "Migrate" section says.
pub fn migrate(f: &Feature, from: &str, settings: &BTreeMap<String, String>) -> Migrated {
    let mut out = Migrated {
        settings: settings.clone(),
        ..Migrated::default()
    };
    let (Some(i), Some(n)) = (version(from), version(&f.version)) else {
        return out;
    };
    let matches = |s: &BTreeMap<String, String>, k: &str| -> Vec<String> {
        // BTreeMap order is byte order.
        s.keys()
            .filter(|x| x.eq_ignore_ascii_case(k))
            .cloned()
            .collect()
    };
    let mut entries: Vec<([u64; 3], &MigrateEntry)> = f
        .migrate
        .iter()
        .filter_map(|(v, e)| version(v).map(|v| (v, e)))
        .filter(|(v, _)| i < *v && *v <= n)
        .collect();
    entries.sort_by_key(|(v, _)| *v);
    for (_, e) in entries {
        for (old, new) in &e.rename {
            let mut olds = matches(&out.settings, old);
            if olds.is_empty() {
                continue;
            }
            if matches(&out.settings, new).is_empty() {
                let first = olds.remove(0);
                let v = out.settings.remove(&first).expect("matched");
                out.settings.insert(new.clone(), v);
                out.renamed.push((first, new.clone()));
            }
            for o in olds {
                out.settings.remove(&o);
                out.conflicts.push(o);
            }
        }
        for k in &e.drop {
            for have in matches(&out.settings, k) {
                out.settings.remove(&have);
                out.dropped.push(have);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(sheet: Option<&str>, max: Option<(u32, u32)>) -> GraphicsSlot {
        GraphicsSlot {
            id: "beacon".into(),
            label: "Beacon".into(),
            hint: None,
            sheet: sheet.map(str::to_string),
            object: sheet.is_none().then_some(7000),
            max_width: max.map(|m| m.0),
            max_height: max.map(|m| m.1),
            stock: None,
        }
    }

    /// oss-client#607: a slot built by hand that takes no picture is `None`,
    /// never a panic.
    #[test]
    fn fits_a_hand_built_slot_without_panicking() {
        assert_eq!(slot(Some("flag"), None).fits(), Some((160, 32, true)));
        assert_eq!(slot(None, Some((96, 40))).fits(), Some((96, 40, false)));
        assert_eq!(slot(Some("flags"), None).fits(), None);
        assert_eq!(slot(None, None).fits(), None);
        let mut half = slot(None, Some((96, 40)));
        half.max_height = None;
        assert_eq!(half.fits(), None);
    }

    /// A feature built by hand with such a slot is refused when its stock is
    /// checked, as the slot rule would refuse it in a manifest.
    #[test]
    fn checking_a_stock_for_a_slot_that_takes_no_picture_is_refused() {
        let mut f = parse_feature(
            "id = \"example.flags\"\nversion = \"1.0.0\"\nname = \"Flags\"\nsummary = \"s\"\nlicense = \"MIT\"\n",
        )
        .unwrap();
        let mut s = slot(Some("flags"), None);
        s.stock = Some("graphics/flag.png".into());
        f.graphics_slots.push(s);
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&160u32.to_be_bytes());
        png.extend_from_slice(&32u32.to_be_bytes());
        let content = BTreeMap::from([("graphics/flag.png".to_string(), png)]);
        let e = check_stock_pictures(&f, &content).unwrap_err();
        assert_eq!(e.code, "bad_graphics_slot");
        assert_eq!(
            e.message,
            "graphics_slot[1] \"beacon\" is not allowed in [[graphics_slot]]."
        );
    }
}
