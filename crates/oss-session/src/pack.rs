//! Packs: the archive and manifest checks, the content hash, loose packs for
//! development, and the cache downloaded packs are kept in.
//!
//! Everything here follows the `pack-format` page of the Open SubSpace
//! extension spec (version 0.1.0, draft), and `tests/pack_vectors.rs` runs its
//! conformance vectors against this module. The messages are the spec's,
//! word for word, so a pack author sees the same sentence from every client,
//! server and tool.
//!
//! Archives come from servers, and servers are not trusted. A pack is read in
//! memory and never unpacked to disk: nothing in it is used until every check
//! has passed, inflating stops at each entry's declared size, and a cached
//! archive is hashed again every time it is read.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::store::{BlobStore, FolderStore, Stored};

mod hud_manifest;
pub use hud_manifest::{HudDecl, load_hud};

/// The pack script API this client implements: 2, API 1 plus the graphics
/// of `lua-client-api` "Graphics (API 2)". A pack asks for 1 or 2.
pub const API_VERSION: u8 = 2;
/// Largest archive, in bytes (`too_large`).
pub const MAX_ARCHIVE: usize = 4 * 1024 * 1024;
/// Most files in a pack, `manifest.toml` included (`too_many_files`).
pub const MAX_FILES: usize = 256;
/// Largest script, declared size (`script_too_large`).
pub const MAX_SCRIPT: u64 = 256 * 1024;
/// Largest unpacked total, declared sizes (`too_large_unpacked`).
pub const MAX_UNPACKED: u64 = 16 * 1024 * 1024;
/// Longest pack path, in bytes.
const MAX_PATH: usize = 128;

/// Why a pack was refused: the spec's `code`, `where` the problem is, and
/// its one-sentence message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackError {
    /// The spec's code, such as `unsafe_path`.
    pub code: &'static str,
    /// A field name, a pack path, `manifest.toml`, or nothing.
    pub at: Option<String>,
    /// The message for the pack's author and the player.
    pub message: String,
}

impl PackError {
    pub(crate) fn new(code: &'static str, at: Option<&str>, message: String) -> Self {
        Self {
            code,
            at: at.map(str::to_string),
            message,
        }
    }
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PackError {}

/// A valid `manifest.toml`, with the defaults filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub pack_id: String,
    pub version: String,
    pub api_version: u8,
    pub name: String,
    pub description: String,
    pub authors: Vec<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    /// The entry script as written, if set.
    pub entry: Option<String>,
    pub min_ext_protocol: u8,
    pub requires: Vec<String>,
    pub conflicts: Vec<String>,
    /// The pack only changes how players look: always optional, and the
    /// player can turn every cosmetic pack off. Self-declared.
    pub cosmetic: bool,
    /// `hud_style = true` (pack-format 0.13.0, "HUD styles"): the pack is a
    /// HUD style, which the player picks for the whole HUD and which runs
    /// the HUD part of the client API only. Always optional.
    pub hud_style: bool,
    /// `game_hud = "major.minor.patch"` (spec page `game-hud`,
    /// "Compatibility"): the version of the game-hud page a game HUD pack
    /// reads, as `[major, minor, patch]`. A value of another form counts as
    /// absent, so it is `None` then too and never makes the pack invalid
    /// (see [`game_hud_version`]).
    pub game_hud: Option<[u32; 3]>,
    /// `[files]`: pack path to lower-case hex SHA-256, if present.
    pub files: Option<BTreeMap<String, String>>,
    /// The `[[ship_sheet]]` tables as written. A bad one doesn't make the
    /// pack invalid; [`Pack::ship_sheets`] checks them.
    pub ship_sheets: Vec<SheetDecl>,
    /// The `[lighting]` table as written (spec page `lighting`), if any. A bad
    /// entry doesn't make the pack invalid; [`Pack::lighting`] checks it.
    pub lighting: Option<crate::lighting::LightingDecl>,
    /// The `[[layout]]` layouts the pack offers (pack-format 0.4.0), in order:
    /// the first is its default. Empty when it has none, or when the table
    /// breaks a rule; then [`Manifest::layout_problem`] says which.
    pub layouts: Vec<Layout>,
    /// The first problem with `[[layout]]`, if any. It never makes the pack
    /// invalid: the pack just offers no layouts. A tool shows it to the author.
    pub layout_problem: Option<PackError>,
    /// The `[[banner]]` tables as written (spec page `banners`). A bad one
    /// doesn't make the pack invalid; [`Pack::banners`] checks them.
    pub banners: Vec<crate::banner_pack::BannerDecl>,
    /// The `[[variant]]` and `[[setting]]` tables as written (pack-format
    /// 0.5.0 "Look"). A bad one doesn't make the pack invalid; [`Pack::look`]
    /// checks them against the pack's files.
    pub look: crate::look::LookDecl,
    /// The `[stock_sheets]` table as written (pack-format "Stock sheets"). A
    /// bad entry doesn't make the pack invalid;
    /// [`crate::stock_sheets::resolve`] checks it.
    pub stock_sheets: crate::stock_sheets::StockSheetsDecl,
    /// `[[hud_slot]]` and `[[hud_panel]]` (pack-format 0.13.0): requests
    /// made for the pack when it starts, before its `on_load`. A bad entry
    /// is skipped with a problem and doesn't make the pack invalid.
    pub hud: HudDecl,
}

/// One of a pack's named, ready-made layouts (pack-format 0.4.0 "Layouts").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub id: String,
    pub name: String,
    pub description: String,
}

/// A pack that passed every check, held in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    /// SHA-256 of the archive: the pack's identity on the wire and in the
    /// cache. `None` for a loose directory, which has no archive.
    pub archive_sha256: Option<[u8; 32]>,
    /// The [content hash](content_hash) of the files.
    pub content_hash: [u8; 32],
    pub manifest: Manifest,
    /// The entry script, resolved: `entry`, else `scripts/main.lua` if
    /// present, else none (the pack runs no code).
    pub entry: Option<String>,
    /// Every file but `manifest.toml`, by pack path.
    pub files: BTreeMap<String, Vec<u8>>,
}

/// SHA-256 of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Lower-case hex.
pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// The content hash and the listing it is the SHA-256 of: one line
/// `<sha256 hex>  <path>\n` per file, sorted by path bytes. `files` excludes
/// `manifest.toml`.
pub fn content_hash(files: &BTreeMap<String, Vec<u8>>) -> ([u8; 32], String) {
    // A BTreeMap of Strings iterates in byte order, which is the order asked for.
    let listing: String = files
        .iter()
        .map(|(path, data)| format!("{}  {path}\n", hex(&sha256(data))))
        .collect();
    (sha256(listing.as_bytes()), listing)
}

// ---- paths, ids and versions ----

fn is_pack_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with('.')
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn is_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
                && p.len() <= 5
                && p.parse::<u32>().is_ok_and(|n| n <= 65535)
        })
}

/// The spec's pack path rules.
pub fn is_pack_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_PATH
        && s.split('/').all(|c| {
            !c.is_empty()
                && c != "."
                && c != ".."
                && c.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
                })
        })
}

fn top_level_ok(path: &str, is_dir: bool) -> bool {
    if !is_dir && path == "manifest.toml" {
        return true;
    }
    let top = path.split('/').next().unwrap_or("");
    let nested = path.contains('/');
    matches!(top, "scripts" | "assets" | "sounds") && (is_dir || nested)
}

fn file_type_ok(path: &str) -> bool {
    if path == "manifest.toml" {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let allowed: &[&str] = match path.split('/').next() {
        Some("scripts") => &["lua"],
        // `ogg` needs script API 2: checked with the manifest.
        Some("sounds") => &["wav", "wa2", "ogg"],
        Some("assets") => &["png", "bmp", "bm2", "wav", "wa2", "json", "txt"],
        _ => &[],
    };
    allowed.contains(&ext)
}

/// The checks every path goes through, archive entry or loose file, in the
/// spec's order after the zip-specific ones.
fn check_path(
    name: &str,
    path: &str,
    is_dir: bool,
    size: u64,
    seen: &mut BTreeSet<String>,
) -> Result<(), PackError> {
    if !is_pack_path(path) {
        return Err(PackError::new(
            "unsafe_path",
            Some(name),
            format!(
                "{name} is not a valid pack path: use relative paths with \"/\" and only lowercase letters, digits, \".\", \"_\" and \"-\"."
            ),
        ));
    }
    if !seen.insert(name.to_string()) {
        return Err(PackError::new(
            "duplicate_path",
            Some(name),
            format!("{name} appears more than once in the pack."),
        ));
    }
    if !top_level_ok(path, is_dir) {
        return Err(PackError::new(
            "unexpected_path",
            Some(name),
            format!("{name} is outside manifest.toml, scripts/, assets/ and sounds/."),
        ));
    }
    if is_dir {
        return Ok(());
    }
    if !file_type_ok(path) {
        return Err(PackError::new(
            "file_type",
            Some(name),
            format!("{name} has a file type packs may not contain."),
        ));
    }
    if path.starts_with("scripts/") && size > MAX_SCRIPT {
        return Err(PackError::new(
            "script_too_large",
            Some(name),
            format!("{name} is {size} bytes; scripts may be at most 256 KiB (262144 bytes)."),
        ));
    }
    Ok(())
}

// ---- manifest ----

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// A manifest's `game_hud` value as `[major, minor, patch]`: a string of
/// three whole numbers joined by dots (game-hud, "Compatibility"). Anything
/// else, a string of another form or a value that isn't a string, counts as
/// absent. A number past `u32::MAX` reads as `u32::MAX`, which compares the
/// same way against the page's versions.
pub fn game_hud_version(item: Option<&toml_edit::Item>) -> Option<[u32; 3]> {
    let text = item?.as_str()?;
    let mut parts = text.split('.');
    let mut v = [0u32; 3];
    for n in &mut v {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().unwrap_or(u32::MAX);
    }
    parts.next().is_none().then_some(v)
}

fn wrong_type(f: &str, t: &str) -> PackError {
    PackError::new("wrong_type", Some(f), format!("{f} must be {t}."))
}

fn bad_length(f: &str, at: &str, lo: usize, hi: usize) -> PackError {
    PackError::new(
        "bad_length",
        Some(at),
        format!("{f} must be {lo} to {hi} characters long."),
    )
}

fn invalid_pack_id(f: &str, at: &str, v: &str) -> PackError {
    PackError::new(
        "invalid_pack_id",
        Some(at),
        format!(
            "{f} \"{v}\" is not a valid pack id: use lowercase letters, digits, \".\", \"_\" or \"-\" (at most 64). The id must not start with \".\"."
        ),
    )
}

struct Fields<'a>(&'a dyn toml_edit::TableLike);

impl Fields<'_> {
    fn item(&self, f: &str) -> Option<&toml_edit::Item> {
        self.0.get(f).filter(|i| !i.is_none())
    }

    fn required(&self, f: &str) -> Result<&toml_edit::Item, PackError> {
        self.item(f).ok_or_else(|| {
            PackError::new(
                "missing_field",
                Some(f),
                format!("manifest.toml is missing the required field \"{f}\"."),
            )
        })
    }

    fn text(&self, f: &str, item: &toml_edit::Item) -> Result<String, PackError> {
        item.as_str()
            .map(str::to_string)
            .ok_or_else(|| wrong_type(f, "text"))
    }

    fn sized_text(&self, f: &str, lo: usize, hi: usize) -> Result<Option<String>, PackError> {
        let Some(item) = self.item(f) else {
            return Ok(None);
        };
        let v = self.text(f, item)?;
        if !(lo..=hi).contains(&chars(&v)) {
            return Err(bad_length(f, f, lo, hi));
        }
        Ok(Some(v))
    }

    fn byte(&self, f: &str, item: &toml_edit::Item) -> Result<u8, PackError> {
        let n = match item.as_value() {
            Some(toml_edit::Value::Integer(n)) => *n.value(),
            _ => return Err(wrong_type(f, "a whole number")),
        };
        u8::try_from(n).ok().filter(|n| *n >= 1).ok_or_else(|| {
            PackError::new(
                "out_of_range",
                Some(f),
                format!("{f} must be a whole number from 1 to 255."),
            )
        })
    }

    fn text_list(&self, f: &str, max: usize) -> Result<Vec<String>, PackError> {
        let Some(item) = self.item(f) else {
            return Ok(Vec::new());
        };
        let list = item
            .as_array()
            .ok_or_else(|| wrong_type(f, "a list of text"))?;
        let items: Vec<String> = list
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or_else(|| wrong_type(f, "a list of text"))?;
        if items.len() > max {
            return Err(PackError::new(
                "too_many",
                Some(f),
                format!("{f} may list at most {max} entries."),
            ));
        }
        Ok(items)
    }

    fn id_list(&self, f: &str, own: &str) -> Result<Vec<String>, PackError> {
        let ids = self.text_list(f, 32)?;
        for id in &ids {
            if !is_pack_id(id) {
                return Err(invalid_pack_id(&format!("{f} entry"), f, id));
            }
            if id == own {
                return Err(PackError::new(
                    "self_reference",
                    Some(f),
                    format!("{f} cannot name this pack itself (\"{id}\")."),
                ));
            }
        }
        Ok(ids)
    }
}

/// Validates `manifest.toml`, stopping at the first problem in the spec's
/// field order, then the compatibility gates against a client implementing
/// script API `api` and extension protocol `ext`.
pub fn validate_manifest(text: &str, api: u8, ext: u8) -> Result<Manifest, PackError> {
    let doc = toml_edit::Document::parse(text).map_err(|_| {
        PackError::new(
            "toml_syntax",
            Some("manifest.toml"),
            "manifest.toml is not valid TOML.".into(),
        )
    })?;
    let m = Fields(doc.as_table());

    let pack_id = m.text("pack_id", m.required("pack_id")?)?;
    if !is_pack_id(&pack_id) {
        return Err(invalid_pack_id("pack_id", "pack_id", &pack_id));
    }
    let version = m.text("version", m.required("version")?)?;
    if !is_version(&version) {
        return Err(PackError::new(
            "invalid_version",
            Some("version"),
            format!(
                "version \"{version}\" is not a version like \"1.0.0\" (each part at most 65535)."
            ),
        ));
    }
    let api_version = m.byte("api_version", m.required("api_version")?)?;
    m.required("name")?;
    let name = m.sized_text("name", 1, 64)?.unwrap_or_default();
    m.required("description")?;
    let description = m.sized_text("description", 1, 280)?.unwrap_or_default();
    let authors = m.text_list("authors", 16)?;
    if authors.iter().any(|a| !(1..=64).contains(&chars(a))) {
        return Err(bad_length("each of authors", "authors", 1, 64));
    }
    let license = m.sized_text("license", 1, 64)?;
    let homepage = m.sized_text("homepage", 1, 256)?;
    if let Some(h) = &homepage
        && !(h.starts_with("https://") || h.starts_with("http://"))
    {
        return Err(PackError::new(
            "bad_homepage",
            Some("homepage"),
            "homepage must be a web address starting with https:// or http://.".into(),
        ));
    }
    let entry = match m.item("entry") {
        None => None,
        Some(item) => {
            let e = m.text("entry", item)?;
            if !(is_pack_path(&e) && e.starts_with("scripts/") && e.ends_with(".lua")) {
                return Err(PackError::new(
                    "bad_entry",
                    Some("entry"),
                    format!("entry \"{e}\" must be a .lua file under scripts/."),
                ));
            }
            Some(e)
        }
    };
    let min_ext_protocol = match m.item("min_ext_protocol") {
        None => 1,
        Some(item) => m.byte("min_ext_protocol", item)?,
    };
    let requires = m.id_list("requires", &pack_id)?;
    let conflicts = m.id_list("conflicts", &pack_id)?;
    let cosmetic = match m.item("cosmetic") {
        None => false,
        Some(item) => item
            .as_bool()
            .ok_or_else(|| wrong_type("cosmetic", "true or false"))?,
    };
    let hud_style = match m.item("hud_style") {
        None => false,
        Some(item) => item
            .as_bool()
            .ok_or_else(|| wrong_type("hud_style", "true or false"))?,
    };
    let game_hud = game_hud_version(m.item("game_hud"));
    let files = match m.item("files") {
        None => None,
        Some(item) => {
            let table = item.as_table_like().ok_or_else(|| {
                PackError::new("wrong_type", Some("files"), "files must be a table.".into())
            })?;
            let mut listed: Vec<(&str, &toml_edit::Item)> = table.iter().collect();
            listed.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            let mut files = BTreeMap::new();
            for (path, hash) in listed {
                if !is_pack_path(path) || path == "manifest.toml" {
                    return Err(PackError::new(
                        "bad_files_path",
                        Some("files"),
                        format!("[files] lists \"{path}\", which is not a valid pack path."),
                    ));
                }
                let hash = hash.as_str().filter(|h| {
                    h.len() == 64
                        && h.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                });
                let Some(hash) = hash else {
                    return Err(PackError::new(
                        "bad_files_hash",
                        Some("files"),
                        format!(
                            "[files] entry \"{path}\" must be a 64-character lowercase SHA-256."
                        ),
                    ));
                };
                files.insert(path.to_string(), hash.to_string());
            }
            Some(files)
        }
    };
    if api_version > api {
        return Err(PackError::new(
            "api_unsupported",
            Some("api_version"),
            format!(
                "This pack needs script API {api_version}, but this client supports API {api}."
            ),
        ));
    }
    if min_ext_protocol > ext {
        return Err(PackError::new(
            "protocol_unsupported",
            Some("min_ext_protocol"),
            format!(
                "This pack needs extension protocol {min_ext_protocol}, but this client supports protocol {ext}."
            ),
        ));
    }
    let (layouts, layout_problem) = load_layouts(doc.get("layout"));
    Ok(Manifest {
        version,
        api_version,
        name,
        description,
        authors,
        license,
        homepage,
        entry,
        min_ext_protocol,
        requires,
        conflicts,
        cosmetic,
        hud_style,
        game_hud,
        files,
        ship_sheets: sheet_decls(doc.as_table()),
        lighting: crate::lighting::LightingDecl::from_manifest(doc.as_table()),
        layouts,
        layout_problem,
        banners: crate::banner_pack::decls(doc.as_table()),
        look: crate::look::LookDecl::from_manifest(doc.as_table()),
        stock_sheets: crate::stock_sheets::StockSheetsDecl::from_manifest(doc.as_table()),
        hud: load_hud(doc.as_table(), &pack_id),
        pack_id,
    })
}

// ---- layouts (pack-format 0.4.0) ----

/// Most layouts a pack offers.
pub const MAX_LAYOUTS: usize = 16;

fn layout_type() -> PackError {
    PackError::new(
        "layout_type",
        Some("layout"),
        "layout must be a list of tables, each with the text fields id, name and description."
            .into(),
    )
}

/// The spec's `load_layouts`: a manifest's `layout` value (`[[layout]]`, or
/// the same written inline as `layout = [{ .. }]`), or `None` without one.
/// Gives the layouts in order, or none and the first problem.
pub fn load_layouts(item: Option<&toml_edit::Item>) -> (Vec<Layout>, Option<PackError>) {
    match read_layouts(item) {
        Ok(l) => (l, None),
        Err(e) => (Vec::new(), Some(e)),
    }
}

fn read_layouts(item: Option<&toml_edit::Item>) -> Result<Vec<Layout>, PackError> {
    let Some(item) = item.filter(|i| !i.is_none()) else {
        return Ok(Vec::new());
    };
    // Each entry as a table, or `None` for one that is not a table.
    let entries: Vec<Option<&dyn toml_edit::TableLike>> = if let Some(a) = item.as_array_of_tables()
    {
        a.iter()
            .map(|t| Some(t as &dyn toml_edit::TableLike))
            .collect()
    } else if let Some(a) = item.as_array() {
        a.iter()
            .map(|v| v.as_inline_table().map(|t| t as &dyn toml_edit::TableLike))
            .collect()
    } else {
        return Err(layout_type());
    };
    if !(1..=MAX_LAYOUTS).contains(&entries.len()) {
        return Err(PackError::new(
            "layout_count",
            Some("layout"),
            format!("layout must list 1 to {MAX_LAYOUTS} layouts."),
        ));
    }
    let mut out: Vec<Layout> = Vec::with_capacity(entries.len());
    for (n, t) in entries.into_iter().enumerate() {
        let i = n + 1;
        let t = t.ok_or_else(layout_type)?;
        let field = |f: &str| -> Result<String, PackError> {
            match t.get(f).filter(|v| !v.is_none()) {
                None => Err(PackError::new(
                    "layout_missing",
                    Some(&format!("layout.{i}.{f}")),
                    format!("layout {i} is missing the field \"{f}\"."),
                )),
                Some(v) => v.as_str().map(str::to_string).ok_or_else(layout_type),
            }
        };
        let length = |f: &str, v: &str, hi: usize| {
            if (1..=hi).contains(&chars(v)) {
                Ok(())
            } else {
                Err(PackError::new(
                    "layout_length",
                    Some(&format!("layout.{i}.{f}")),
                    format!("layout {i} {f} must be 1 to {hi} characters long."),
                ))
            }
        };
        let id = field("id")?;
        let id_ok = (1..=32).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if !id_ok {
            return Err(PackError::new(
                "layout_id",
                Some(&format!("layout.{i}.id")),
                format!(
                    "layout {i} id \"{id}\" is not valid: use lowercase letters, digits, \"_\" or \"-\" (at most 32)."
                ),
            ));
        }
        if out.iter().any(|l| l.id == id) {
            return Err(PackError::new(
                "layout_duplicate",
                Some(&format!("layout.{i}.id")),
                format!("layout {i} id \"{id}\" is already used by an earlier layout."),
            ));
        }
        let name = field("name")?;
        length("name", &name, 64)?;
        let description = field("description")?;
        length("description", &description, 280)?;
        out.push(Layout {
            id,
            name,
            description,
        });
    }
    Ok(out)
}

// ---- ship sheets (spec page `ship-visual`) ----

/// Least and most frame width or height of a ship sheet, in pixels.
pub const SHEET_FRAME_RANGE: std::ops::RangeInclusive<u32> = 8..=1024;

/// Most frame width or height of a ship sheet that has a roll image, in
/// pixels.
pub const ROLL_FRAME_MAX: u32 = 64;

/// One `[[ship_sheet]]` table as written: a field of the wrong type is
/// `None`, which makes the sheet invalid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SheetDecl {
    pub id: Option<i64>,
    pub asset: Option<String>,
    pub frame_width: Option<i64>,
    pub frame_height: Option<i64>,
    /// Whether `frame_width` / `frame_height` were present at all.
    pub has_width: bool,
    pub has_height: bool,
    /// `roll_asset`, if present and text.
    pub roll_asset: Option<String>,
    /// `skin_ships`: `None` when absent, `Some(None)` when it is not a list
    /// of integers.
    pub skin_ships: Option<Option<Vec<i64>>>,
    /// `name`: `None` when absent, `Some(None)` when it is not text.
    pub name: Option<Option<String>>,
}

/// A ship sheet that can be used: 40 frames of `frame_width` ×
/// `frame_height` in 10 columns and 4 rows of `asset`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShipSheet {
    pub id: u16,
    pub asset: String,
    pub frame_width: u32,
    pub frame_height: u32,
    /// The usable roll image: the same frames at 10 roll angles, blocks of
    /// 10 columns and 4 rows stacked top to bottom (10 × `frame_width` by
    /// 40 × `frame_height`). `None` draws the ship level.
    pub roll_asset: Option<String>,
    /// For a skin sheet, the ships (0–7) that may wear it; `None` for a sheet
    /// that is not a skin.
    pub skin: Option<Vec<u8>>,
    /// The sheet's `name`, if it has one.
    pub name: Option<String>,
}

/// Frame size of a skin sheet, in pixels: the stock ships' (spec page
/// `ship-visual`, "Skins").
pub const SKIN_FRAME: u32 = 36;

/// Fewest opaque pixels any frame of a skin sheet may have.
pub const SKIN_MIN_OPAQUE: u32 = 200;

/// Furthest the centre of a skin frame's opaque pixels may be from the
/// frame's centre, in pixels.
pub const SKIN_MAX_OFFSET: f64 = 5.0;

/// Longest `name` of a ship sheet, in characters.
pub const SHEET_NAME_MAX: usize = 32;

/// The pixel figures of an image's frames that the skin rules check: the
/// fewest opaque pixels (alpha 128 or more) in any frame, and the largest
/// distance of any frame's opaque centre from that frame's centre
/// (infinite for a frame with none).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStats {
    pub min_opaque: u32,
    pub max_offset: f64,
}

impl FrameStats {
    /// Whether the frames keep the skin rules.
    pub fn skin_ok(&self) -> bool {
        self.min_opaque >= SKIN_MIN_OPAQUE && self.max_offset <= SKIN_MAX_OFFSET
    }
}

/// The [`FrameStats`] of an RGBA8 image `width` × `height` cut into frames of
/// `fw` × `fh`, or `None` if it isn't a whole number of frames.
pub fn frame_stats(rgba: &[u8], width: u32, height: u32, fw: u32, fh: u32) -> Option<FrameStats> {
    if fw == 0 || fh == 0 || !width.is_multiple_of(fw) || !height.is_multiple_of(fh) {
        return None;
    }
    if rgba.len() != width as usize * height as usize * 4 {
        return None;
    }
    let mut out = FrameStats {
        min_opaque: u32::MAX,
        max_offset: 0.0,
    };
    let (cx, cy) = (f64::from(fw) / 2.0, f64::from(fh) / 2.0);
    for fy in 0..height / fh {
        for fx in 0..width / fw {
            let (mut n, mut sx, mut sy) = (0u32, 0.0f64, 0.0f64);
            for y in 0..fh {
                let row = (fy * fh + y) as usize * width as usize;
                for x in 0..fw {
                    let i = (row + (fx * fw + x) as usize) * 4;
                    if rgba[i + 3] >= 128 {
                        n += 1;
                        sx += f64::from(x) + 0.5;
                        sy += f64::from(y) + 0.5;
                    }
                }
            }
            out.min_opaque = out.min_opaque.min(n);
            let off = if n == 0 {
                f64::INFINITY
            } else {
                (sx / f64::from(n) - cx).hypot(sy / f64::from(n) - cy)
            };
            out.max_offset = out.max_offset.max(off);
        }
    }
    Some(out)
}

/// The page's `choose_sprite`: whether a client draws a player's sheet
/// (`true`) or the stock sprite. `sheet` is `None` with no usable sheet, else
/// the sheet's skin ships (`None` for a sheet that is not a skin). A radius
/// other than the stock one is a visual such as a larger hull, and draws its
/// sheet; with the stock radius, only a skin for `ship` is drawn, and not
/// when the viewer asked to see stock ships.
pub fn draws_sheet(
    ship: u8,
    radius: i32,
    stock_radius: i32,
    sheet: Option<Option<&[u8]>>,
    show_stock: bool,
) -> bool {
    match sheet {
        None => false,
        Some(_) if radius != stock_radius => true,
        Some(skin) => !show_stock && skin.is_some_and(|s| s.contains(&ship)),
    }
}

/// The page's `load_sheets`: the usable sheets in input order, and the
/// indexes of the others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sheets {
    pub valid: Vec<ShipSheet>,
    pub invalid: Vec<usize>,
}

fn sheet_decls(doc: &toml_edit::Table) -> Vec<SheetDecl> {
    let Some(item) = doc.get("ship_sheet") else {
        return Vec::new();
    };
    let Some(tables) = item.as_array_of_tables() else {
        return Vec::new();
    };
    let int = |t: &toml_edit::Table, f: &str| t.get(f).and_then(|i| i.as_integer());
    tables
        .iter()
        .map(|t| SheetDecl {
            id: int(t, "id"),
            asset: t.get("asset").and_then(|i| i.as_str()).map(str::to_string),
            frame_width: int(t, "frame_width"),
            frame_height: int(t, "frame_height"),
            has_width: t.contains_key("frame_width"),
            has_height: t.contains_key("frame_height"),
            roll_asset: t
                .get("roll_asset")
                .and_then(|i| i.as_str())
                .map(str::to_string),
            skin_ships: t.get("skin_ships").map(|i| {
                i.as_array()
                    .and_then(|a| a.iter().map(|v| v.as_integer()).collect())
            }),
            name: t.get("name").map(|i| i.as_str().map(str::to_string)),
        })
        .collect()
}

/// The frame size of one sheet, if it keeps the page's rules. `size` gives
/// the width and height of a PNG the pack holds.
fn sheet_frames(
    d: &SheetDecl,
    size: &impl Fn(&str) -> Option<(u32, u32)>,
) -> Option<(u16, String, u32, u32)> {
    let id = u16::try_from(d.id?).ok().filter(|&id| id != 0)?;
    let asset = d.asset.as_deref()?;
    if !(is_pack_path(asset) && asset.starts_with("assets/") && asset.ends_with(".png")) {
        return None;
    }
    let (w, h) = size(asset)?;
    let in_range = |n: u32| SHEET_FRAME_RANGE.contains(&n);
    let (fw, fh) = match (d.has_width, d.has_height) {
        (false, false) => {
            if w % 10 != 0 || h % 4 != 0 {
                return None;
            }
            (w / 10, h / 4)
        }
        (true, true) => {
            let fw = u32::try_from(d.frame_width?).ok()?;
            let fh = u32::try_from(d.frame_height?).ok()?;
            if !(in_range(fw) && in_range(fh)) || u64::from(fw) * 10 != u64::from(w) {
                return None;
            }
            if u64::from(fh) * 4 != u64::from(h) {
                return None;
            }
            (fw, fh)
        }
        _ => return None,
    };
    (in_range(fw) && in_range(fh)).then(|| (id, asset.to_string(), fw, fh))
}

/// The roll image of a usable sheet with frames `fw` × `fh`, if it keeps the
/// page's rules (spec page `ship-visual`, "Roll images").
fn roll_image(
    d: &SheetDecl,
    fw: u32,
    fh: u32,
    size: &impl Fn(&str) -> Option<(u32, u32)>,
) -> Option<String> {
    let roll = d.roll_asset.as_deref()?;
    if !(is_pack_path(roll) && roll.starts_with("assets/") && roll.ends_with(".png")) {
        return None;
    }
    if fw > ROLL_FRAME_MAX || fh > ROLL_FRAME_MAX {
        return None;
    }
    (size(roll)? == (fw * 10, fh * 40)).then(|| roll.to_string())
}

/// A skin sheet's ships, if `skin_ships` keeps the page's rules: a
/// non-empty list of distinct ships 0–7.
fn skin_ships(list: &[i64]) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    for &s in list {
        let s = u8::try_from(s).ok().filter(|&s| s < 8)?;
        if out.contains(&s) {
            return None;
        }
        out.push(s);
    }
    (!out.is_empty()).then_some(out)
}

/// The sheet's `name` and skin ships, if they keep the page's rules (spec
/// page `ship-visual`, "Skins"); `Err` makes the sheet invalid.
#[allow(clippy::type_complexity)]
fn skin_and_name(
    d: &SheetDecl,
    asset: &str,
    fw: u32,
    fh: u32,
    stats: &impl Fn(&str, u32, u32) -> Option<FrameStats>,
) -> Result<(Option<Vec<u8>>, Option<String>), ()> {
    let name = match &d.name {
        None => None,
        Some(Some(n)) if (1..=SHEET_NAME_MAX).contains(&n.chars().count()) => Some(n.clone()),
        Some(_) => return Err(()),
    };
    let skin = match &d.skin_ships {
        None => None,
        Some(list) => {
            let ships = list.as_deref().and_then(skin_ships).ok_or(())?;
            if (fw, fh) != (SKIN_FRAME, SKIN_FRAME)
                || !stats(asset, fw, fh).is_some_and(|s| s.skin_ok())
            {
                return Err(());
            }
            Some(ships)
        }
    };
    Ok((skin, name))
}

/// Checks ship sheets (the page's `load_sheets`). `size` gives the width and
/// height of a PNG the pack holds, by pack path, or `None` if it holds no
/// such image; `stats` gives the [`FrameStats`] of one, cut into frames of
/// the given size (asked only for skin sheets and their roll images). Every
/// sheet sharing an id with another is invalid.
pub fn load_sheets(
    decls: &[SheetDecl],
    size: impl Fn(&str) -> Option<(u32, u32)>,
    stats: impl Fn(&str, u32, u32) -> Option<FrameStats>,
) -> Sheets {
    let mut count: BTreeMap<i64, usize> = BTreeMap::new();
    for d in decls {
        if let Some(id) = d.id {
            *count.entry(id).or_default() += 1;
        }
    }
    let mut out = Sheets::default();
    for (i, d) in decls.iter().enumerate() {
        let shared =
            d.id.is_some_and(|id| count.get(&id).copied().unwrap_or(0) > 1);
        let checked = sheet_frames(d, &size).filter(|_| !shared).and_then(|f| {
            let (skin, name) = skin_and_name(d, &f.1, f.2, f.3, &stats).ok()?;
            Some((f, skin, name))
        });
        match checked {
            Some(((id, asset, frame_width, frame_height), skin, name)) => {
                let roll_asset = roll_image(d, frame_width, frame_height, &size).filter(|r| {
                    skin.is_none()
                        || stats(r, frame_width, frame_height).is_some_and(|s| s.skin_ok())
                });
                out.valid.push(ShipSheet {
                    id,
                    asset,
                    frame_width,
                    frame_height,
                    roll_asset,
                    skin,
                    name,
                });
            }
            None => out.invalid.push(i),
        }
    }
    out
}

/// The width and height a PNG file says it has (its `IHDR`), without
/// decoding it; `None` if it doesn't start like a PNG.
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 24 || !data.starts_with(SIGNATURE) || &data[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
    Some((w, h))
}

// ---- image limits (pack-format 0.5.0) ----

/// Widest and tallest image a pack loads, in pixels.
pub const MAX_IMAGE_SIDE: u32 = 2048;

/// Most bytes of a pack's images held decoded at once, as RGBA.
pub const MAX_IMAGES_HELD: u64 = 64 << 20;

/// The width and height a PNG (its `IHDR`) or BMP (its info header) says
/// it has, read before decoding; `None` for anything else.
pub fn image_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.starts_with(b"\x89PNG") {
        return png_size(data);
    }
    if !data.starts_with(b"BM") {
        return None;
    }
    let u16_at = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let i32_at = |at: usize| Some(i32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if i32_at(14)? == 12 {
        // BITMAPCOREHEADER: 16-bit sizes.
        Some((u32::from(u16_at(18)?), u32::from(u16_at(20)?)))
    } else {
        Some((i32_at(18)?.unsigned_abs(), i32_at(22)?.unsigned_abs()))
    }
}

/// Why a pack's image is not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageRefusal {
    /// Its header is not a PNG's or a BMP's.
    Unreadable,
    /// Wider or taller than [`MAX_IMAGE_SIDE`].
    TooLarge(u32, u32),
    /// It would take the pack's decoded images past [`MAX_IMAGES_HELD`].
    OverBudget,
}

impl fmt::Display for ImageRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable => f.write_str("it is not a PNG or BMP image"),
            Self::TooLarge(w, h) => write!(
                f,
                "it is {w}x{h} pixels; an image may be at most {MAX_IMAGE_SIDE}x{MAX_IMAGE_SIDE}"
            ),
            Self::OverBudget => write!(
                f,
                "the pack's images would take more than {} MiB decoded",
                MAX_IMAGES_HELD >> 20
            ),
        }
    }
}

/// Checks a pack's image from its header alone, before it is decoded,
/// when the pack already holds `held` bytes of decoded images. Gives the
/// bytes it takes decoded, as RGBA.
pub fn check_image(data: &[u8], held: u64) -> Result<u64, ImageRefusal> {
    let (w, h) = image_size(data).ok_or(ImageRefusal::Unreadable)?;
    if w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
        return Err(ImageRefusal::TooLarge(w, h));
    }
    let bytes = u64::from(w) * u64::from(h) * 4;
    if held + bytes > MAX_IMAGES_HELD {
        return Err(ImageRefusal::OverBudget);
    }
    Ok(bytes)
}

/// The width and height of each image among a pack's `files` that it may
/// load, read from their headers: the files with an image's extension
/// whose header is readable and within [`MAX_IMAGE_SIDE`].
pub fn image_sizes(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, (u32, u32)> {
    files
        .iter()
        .filter(|(p, _)| {
            let p = p.to_ascii_lowercase();
            [".png", ".bmp", ".bm2"].iter().any(|e| p.ends_with(e))
        })
        .filter_map(|(p, data)| {
            let (w, h) = image_size(data)?;
            (w <= MAX_IMAGE_SIDE && h <= MAX_IMAGE_SIDE).then(|| (p.clone(), (w, h)))
        })
        .collect()
}

impl Pack {
    /// The pack's look (pack-format 0.5.0), checked against its files: its
    /// variants and settings, or none of a table that breaks a rule, with
    /// the problem for the pack's author.
    pub fn look(&self) -> crate::look::Look {
        self.manifest
            .look
            .load(self.files.keys().map(String::as_str))
    }

    /// The pack's ship sheets, checked against the PNG files it holds.
    /// The pack's usable banners by id (spec page `banners`): none unless
    /// it is cosmetic.
    pub fn banners(&self) -> BTreeMap<u16, crate::banner_pack::PackBanner> {
        crate::banner_pack::banners(self.manifest.cosmetic, &self.manifest.banners, |path| {
            self.files.get(path).map(Vec::as_slice)
        })
    }

    pub fn ship_sheets(&self) -> Sheets {
        load_sheets(
            &self.manifest.ship_sheets,
            |path| self.files.get(path).and_then(|d| png_size(d)),
            |path, fw, fh| {
                let data = self.files.get(path)?;
                if !data.starts_with(b"\x89PNG") {
                    return None;
                }
                let image = oss_assets::decode_image(data).ok()?;
                frame_stats(&image.rgba, image.width, image.height, fw, fh)
            },
        )
    }
}

// ---- zip ----

/// One central directory entry.
struct ZipEntry {
    name: String,
    flags: u16,
    method: u16,
    crc32: u32,
    compressed: u64,
    size: u64,
    external: u32,
    local_offset: u64,
}

impl ZipEntry {
    fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The central directory, or `None` when `b` is not a zip this reader can
/// follow (no end record, a directory outside the file, or Zip64).
fn central_directory(b: &[u8]) -> Option<Vec<ZipEntry>> {
    const EOCD: u32 = 0x0605_4b50;
    const CENTRAL: u32 = 0x0201_4b50;
    let lowest = b.len().saturating_sub(22 + 0xFFFF);
    let eocd = (lowest..=b.len().checked_sub(22)?)
        .rev()
        .find(|&i| u32_at(b, i) == Some(EOCD))?;
    let count = usize::from(u16_at(b, eocd + 10)?);
    let cd_size = u32_at(b, eocd + 12)? as usize;
    let cd_offset = u32_at(b, eocd + 16)? as usize;
    if count == 0xFFFF || cd_offset == 0xFFFF_FFFF || cd_offset.checked_add(cd_size)? > eocd {
        return None;
    }
    let mut at = cd_offset;
    let mut entries = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        if u32_at(b, at)? != CENTRAL {
            return None;
        }
        let name_len = usize::from(u16_at(b, at + 28)?);
        let extra_len = usize::from(u16_at(b, at + 30)?);
        let comment_len = usize::from(u16_at(b, at + 32)?);
        let name = b.get(at + 46..at + 46 + name_len)?;
        entries.push(ZipEntry {
            name: String::from_utf8_lossy(name).into_owned(),
            flags: u16_at(b, at + 8)?,
            method: u16_at(b, at + 10)?,
            crc32: u32_at(b, at + 16)?,
            compressed: u64::from(u32_at(b, at + 20)?),
            size: u64::from(u32_at(b, at + 24)?),
            external: u32_at(b, at + 38)?,
            local_offset: u64::from(u32_at(b, at + 42)?),
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Some(entries)
}

fn corrupt(name: &str) -> PackError {
    PackError::new(
        "corrupt",
        Some(name),
        format!("{name} is damaged: its contents do not match the zip directory."),
    )
}

/// An entry's contents, checked against its local header, declared size and
/// CRC-32. Inflating stops one byte past the declared size.
fn read_entry(b: &[u8], e: &ZipEntry) -> Result<Vec<u8>, PackError> {
    const LOCAL: u32 = 0x0403_4b50;
    let bad = || corrupt(&e.name);
    let at = usize::try_from(e.local_offset).map_err(|_| bad())?;
    if u32_at(b, at) != Some(LOCAL) {
        return Err(bad());
    }
    let name_len = usize::from(u16_at(b, at + 26).ok_or_else(bad)?);
    let extra_len = usize::from(u16_at(b, at + 28).ok_or_else(bad)?);
    let local_name = b.get(at + 30..at + 30 + name_len).ok_or_else(bad)?;
    if local_name != e.name.as_bytes() {
        return Err(bad());
    }
    let start = at + 30 + name_len + extra_len;
    let len = usize::try_from(e.compressed).map_err(|_| bad())?;
    let data = b
        .get(start..start.checked_add(len).ok_or_else(bad)?)
        .ok_or_else(bad)?;
    let out = match e.method {
        0 => data.to_vec(),
        _ => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(data)
                .take(e.size + 1)
                .read_to_end(&mut out)
                .map_err(|_| bad())?;
            out
        }
    };
    if out.len() as u64 != e.size || crc32fast::hash(&out) != e.crc32 {
        return Err(bad());
    }
    Ok(out)
}

/// `too_large`: an archive of `len` bytes, over [`MAX_ARCHIVE`].
fn too_large(len: u64) -> PackError {
    PackError::new(
        "too_large",
        None,
        format!("The pack is {len} bytes; packs may be at most 4 MiB (4194304 bytes)."),
    )
}

/// Runs the spec's archive checks on `bytes`, in order, and returns the
/// pack. `api` and `ext` are what this client implements, for the manifest's
/// compatibility gates.
pub fn validate_archive(bytes: &[u8], api: u8, ext: u8) -> Result<Pack, PackError> {
    if bytes.len() > MAX_ARCHIVE {
        return Err(too_large(bytes.len() as u64));
    }
    let entries = central_directory(bytes).ok_or_else(|| {
        PackError::new(
            "not_zip",
            None,
            "The pack is not a readable zip archive.".into(),
        )
    })?;
    let file_count = entries.iter().filter(|e| !e.is_dir()).count();
    if file_count > MAX_FILES {
        return Err(PackError::new(
            "too_many_files",
            None,
            format!("The pack has {file_count} files; packs may have at most 256."),
        ));
    }
    let mut seen = BTreeSet::new();
    for e in &entries {
        let name = e.name.as_str();
        if !matches!(e.method, 0 | 8) || e.flags & 1 != 0 {
            return Err(PackError::new(
                "unsupported_zip",
                Some(name),
                format!(
                    "{name} is encrypted or uses a compression method other than stored or deflate."
                ),
            ));
        }
        if (e.external >> 16) & 0xF000 == 0xA000 {
            return Err(PackError::new(
                "symlink",
                Some(name),
                format!("{name} is a symbolic link; packs may not contain links."),
            ));
        }
        let path = if e.is_dir() {
            &name[..name.len() - 1]
        } else {
            name
        };
        check_path(name, path, e.is_dir(), e.size, &mut seen)?;
    }
    let unpacked: u64 = entries.iter().filter(|e| !e.is_dir()).map(|e| e.size).sum();
    if unpacked > MAX_UNPACKED {
        return Err(PackError::new(
            "too_large_unpacked",
            None,
            format!(
                "The pack unpacks to {unpacked} bytes; packs may unpack to at most 16 MiB (16777216 bytes)."
            ),
        ));
    }
    if !entries.iter().any(|e| e.name == "manifest.toml") {
        return Err(missing_manifest());
    }
    let mut manifest_bytes = Vec::new();
    let mut files = BTreeMap::new();
    let mut oggs = Vec::new();
    for e in entries.iter().filter(|e| !e.is_dir()) {
        let data = read_entry(bytes, e)?;
        if e.name == "manifest.toml" {
            manifest_bytes = data;
        } else {
            if is_ogg(&e.name) {
                oggs.push(e.name.clone());
            }
            files.insert(e.name.clone(), data);
        }
    }
    let mut pack = finish(&manifest_bytes, files, &oggs, api, ext, true)?;
    pack.archive_sha256 = Some(sha256(bytes));
    Ok(pack)
}

fn missing_manifest() -> PackError {
    PackError::new(
        "missing_manifest",
        None,
        "The pack has no manifest.toml at its root.".into(),
    )
}

fn is_ogg(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| e == "ogg")
}

/// Steps 8 to 11 of the archive checks: the manifest, Ogg files in an API 1
/// pack (`oggs` in the zip directory's order), `[files]` (required in an
/// archive, optional in a loose directory) and the entry script.
fn finish(
    manifest_bytes: &[u8],
    files: BTreeMap<String, Vec<u8>>,
    oggs: &[String],
    api: u8,
    ext: u8,
    archive: bool,
) -> Result<Pack, PackError> {
    let text = std::str::from_utf8(manifest_bytes).map_err(|_| {
        PackError::new(
            "toml_syntax",
            Some("manifest.toml"),
            "manifest.toml is not valid TOML.".into(),
        )
    })?;
    let manifest = validate_manifest(text, api, ext)?;
    if manifest.api_version < 2
        && let Some(p) = oggs.first()
    {
        return Err(PackError::new(
            "needs_api_2",
            Some(p),
            format!("{p} is Ogg Vorbis audio, which needs api_version 2 or later."),
        ));
    }
    match &manifest.files {
        None if archive => {
            return Err(PackError::new(
                "missing_files_table",
                Some("files"),
                "manifest.toml has no [files] table; run the pack tool to fill it.".into(),
            ));
        }
        None => {}
        Some(listed) => {
            let paths: BTreeSet<&String> = files.keys().chain(listed.keys()).collect();
            for p in paths {
                match (files.get(p), listed.get(p)) {
                    (Some(_), None) => {
                        return Err(PackError::new(
                            "file_not_listed",
                            Some(p),
                            format!("{p} is in the pack but not listed in [files]."),
                        ));
                    }
                    (None, _) => {
                        return Err(PackError::new(
                            "file_missing",
                            Some(p),
                            format!("{p} is listed in [files] but missing from the pack."),
                        ));
                    }
                    (Some(data), Some(hash)) if hex(&sha256(data)) != *hash => {
                        return Err(PackError::new(
                            "hash_mismatch",
                            Some(p),
                            format!("{p} does not match its hash in [files]."),
                        ));
                    }
                    _ => {}
                }
            }
        }
    }
    let entry = match &manifest.entry {
        Some(e) if !files.contains_key(e) => {
            return Err(PackError::new(
                "missing_entry",
                Some(e),
                format!("{e} is listed as entry but missing from the pack."),
            ));
        }
        Some(e) => Some(e.clone()),
        None => files
            .contains_key("scripts/main.lua")
            .then(|| "scripts/main.lua".to_string()),
    };
    let (content_hash, _) = content_hash(&files);
    Ok(Pack {
        archive_sha256: None,
        content_hash,
        manifest,
        entry,
        files,
    })
}

/// Loads a loose pack directory for development (`--pack <dir>`): the same
/// path, type and size rules as an archive, with `[files]` optional. Links
/// are refused, never followed.
pub fn load_dir(dir: &Path, api: u8, ext: u8) -> Result<Pack, PackError> {
    let io = |what: &Path, e: std::io::Error| {
        PackError::new(
            "io",
            None,
            format!("{} could not be read: {e}.", what.display()),
        )
    };
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).map_err(|e| io(&d, e))? {
            let entry = entry.map_err(|e| io(&d, e))?;
            // Hidden files and folders (`.git`, `.DS_Store`, the editor's
            // `.luarc.json` and `.luals/`) are skipped, as `oss-pack pack`
            // leaves them out of the archive, so a folder loads with the same
            // content hash as the zip made from it.
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            let rel = path
                .strip_prefix(dir)
                .map(|r| {
                    r.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            let kind = entry.file_type().map_err(|e| io(&path, e))?;
            if kind.is_symlink() {
                return Err(PackError::new(
                    "symlink",
                    Some(&rel),
                    format!("{rel} is a symbolic link; packs may not contain links."),
                ));
            }
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                found.push((rel, path));
                // The walk stops as soon as there are too many: a huge tree
                // isn't walked to the end only to be refused.
                if found.len() > MAX_FILES {
                    return Err(PackError::new(
                        "too_many_files",
                        None,
                        "The pack has more than 256 files; packs may have at most 256.".into(),
                    ));
                }
            } else {
                // A pipe, socket or device: reading it could block forever.
                return Err(PackError::new(
                    "not_a_file",
                    Some(&rel),
                    format!("{rel} is not a regular file; packs hold only files and folders."),
                ));
            }
        }
    }
    found.sort();
    // Every path and declared size is checked before anything is read.
    let mut seen = BTreeSet::new();
    let mut unpacked = 0u64;
    for (rel, path) in &found {
        let size = std::fs::metadata(path).map_err(|e| io(path, e))?.len();
        check_path(rel, rel, false, size, &mut seen)?;
        unpacked += size;
    }
    if unpacked > MAX_UNPACKED {
        return Err(PackError::new(
            "too_large_unpacked",
            None,
            format!(
                "The pack unpacks to {unpacked} bytes; packs may unpack to at most 16 MiB (16777216 bytes)."
            ),
        ));
    }
    let mut manifest_bytes = None;
    let mut files = BTreeMap::new();
    for (rel, path) in found {
        let data = std::fs::read(&path).map_err(|e| io(&path, e))?;
        if rel == "manifest.toml" {
            manifest_bytes = Some(data);
        } else {
            files.insert(rel, data);
        }
    }
    let manifest_bytes = manifest_bytes.ok_or_else(missing_manifest)?;
    let oggs: Vec<String> = files.keys().filter(|p| is_ogg(p)).cloned().collect();
    finish(&manifest_bytes, files, &oggs, api, ext, false)
}

/// Loads `--pack <dir|zip>`: a directory as a loose pack, anything else as
/// an archive. An archive's size is checked before it is read, and no more
/// than one byte past [`MAX_ARCHIVE`] is ever read, so an oversized file
/// (or one that grows) is refused without being read whole. Only a regular
/// file is read as an archive: a pipe or a device would never end.
pub fn load_local(path: &Path) -> Result<Pack, PackError> {
    use std::io::Read;
    if path.is_dir() {
        return load_dir(path, API_VERSION, oss_proto::ext::PROTO);
    }
    let io = |e: std::io::Error| {
        PackError::new(
            "io",
            None,
            format!("{} could not be read: {e}.", path.display()),
        )
    };
    let meta = std::fs::metadata(path).map_err(io)?;
    if !meta.is_file() {
        return Err(PackError::new(
            "io",
            None,
            format!("{} is not a regular file.", path.display()),
        ));
    }
    if meta.len() > MAX_ARCHIVE as u64 {
        return Err(too_large(meta.len()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_ARCHIVE as u64 + 1).read_to_end(&mut bytes))
        .map_err(io)?;
    validate_archive(&bytes, API_VERSION, oss_proto::ext::PROTO)
}

// ---- cache ----

/// Downloaded pack archives, one blob per archive hash, named
/// `<sha256 hex>.zip`. One cache serves every zone, so two zones that serve
/// the same bytes share one copy. On the desktop the blobs are files in a
/// folder ([`PackCache::new`]); a browser keeps them elsewhere
/// ([`PackCache::with_store`]).
#[derive(Debug, Clone)]
pub struct PackCache {
    store: Arc<dyn BlobStore>,
}

impl PackCache {
    /// The cache in a folder: `<dir>/<sha256 hex>.zip`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::with_store(Arc::new(FolderStore::new(dir)))
    }

    /// The cache in any store.
    pub fn with_store(store: Arc<dyn BlobStore>) -> Self {
        Self { store }
    }

    /// The name the archive with this hash is kept under. It is the hash in
    /// hex, so nothing from the network names anything in the store.
    pub fn key(sha256: &[u8; 32]) -> String {
        format!("{}.zip", hex(sha256))
    }

    /// The cached pack with this hash, checked again: its bytes must still
    /// hash to `sha256` and pass the archive checks. Anything else is a miss,
    /// and the bad blob is removed so it is fetched afresh.
    /// A hit counts as a use for [`installed`](Self::installed)'s order.
    pub fn load(&self, sha256: &[u8; 32], api: u8, ext: u8) -> Option<Pack> {
        let pack = self.check(sha256, api, ext)?;
        self.store.touch(&Self::key(sha256));
        Some(pack)
    }

    /// [`load`](Self::load) without marking the pack as used.
    fn check(&self, sha256: &[u8; 32], api: u8, ext: u8) -> Option<Pack> {
        let key = Self::key(sha256);
        let bytes = self.store.read(&key)?;
        let valid = (self::sha256(&bytes) == *sha256)
            .then(|| validate_archive(&bytes, api, ext).ok())
            .flatten();
        if valid.is_none() {
            log::warn!("cached pack {key} is damaged; fetching it again");
            let _ = self.store.remove(&key);
        }
        valid
    }

    /// The packs held here, most recently used first, each checked as
    /// [`load`](Self::load) checks it: what a client lists in `CAPS`. Listing
    /// is not a use, so it leaves the order as it was. Lazy, so a caller that
    /// stops early (the frame is full) reads no more archives than it lists.
    pub fn installed(&self, api: u8, ext: u8) -> impl Iterator<Item = InstalledPack> + '_ {
        let mut found: Vec<([u8; 32], u64)> = self
            .archives()
            .map(|(sha, stored)| (sha, stored.used_ms))
            .collect();
        found.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        found.into_iter().filter_map(move |(sha, _)| {
            let pack = self.check(&sha, api, ext)?;
            let version = parse_version(&pack.manifest.version)?;
            Some(InstalledPack {
                pack_id: pack.manifest.pack_id,
                version,
                sha256: sha,
            })
        })
    }

    /// How many archives the cache holds and their bytes, without reading
    /// them. Only blobs named as the cache names them count.
    pub fn usage(&self) -> (usize, u64) {
        self.archives()
            .fold((0, 0), |(n, bytes), (_, s)| (n + 1, bytes + s.len))
    }

    /// Empties the cache: every archive it named is removed, and nothing
    /// else in the store is touched. Packs already loaded keep running;
    /// the next connection downloads what its zone lists. Returns how many
    /// archives were removed.
    pub fn clear(&self) -> usize {
        self.archives()
            .filter(|(_, s)| match self.store.remove(&s.key) {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("couldn't remove cached pack {}: {e}", s.key);
                    false
                }
            })
            .count()
    }

    /// The cache's archives: blobs named `<64 hex digits>.zip`.
    fn archives(&self) -> impl Iterator<Item = ([u8; 32], Stored)> {
        self.store.list().into_iter().filter_map(|s| {
            let sha = parse_hex32(s.key.strip_suffix(".zip")?)?;
            Some((sha, s))
        })
    }

    /// Stores an archive that has already passed its checks. A reader never
    /// sees half of it.
    pub fn store(&self, sha256: &[u8; 32], bytes: &[u8]) -> std::io::Result<()> {
        self.store.write(&Self::key(sha256), bytes)
    }
}

/// A pack in the cache, as `CAPS` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPack {
    pub pack_id: String,
    pub version: [u16; 3],
    pub sha256: [u8; 32],
}

/// `"1.2.3"` as numbers; `None` for anything [`is_version`] refuses.
fn parse_version(v: &str) -> Option<[u16; 3]> {
    if !is_version(v) {
        return None;
    }
    let mut out = [0u16; 3];
    for (o, part) in out.iter_mut().zip(v.split('.')) {
        *o = part.parse().ok()?;
    }
    Some(out)
}

/// 64 lower-case hex digits as 32 bytes (a cache file name).
fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The per-user pack cache: `packs/` under the same root as the map cache
/// ([`crate::map::cache_root`]).
pub fn default_pack_dir() -> PathBuf {
    crate::map::cache_root().join("packs")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oss-pack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An archive over 4 MiB is refused from its size, with that size: a
    /// read stops at 4 MiB and a byte, so the whole size can only come from
    /// the file's metadata, before any read.
    #[test]
    fn an_oversized_local_archive_is_refused_from_its_size() {
        let dir = scratch("big");
        let path = dir.join("big.zip");
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(5 * 1024 * 1024).unwrap();
        let e = load_local(&path).unwrap_err();
        assert_eq!(e.code, "too_large");
        assert!(e.message.contains("5242880 bytes"), "{}", e.message);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder with too many files is refused as soon as the walk passes
    /// the limit.
    #[test]
    fn a_folder_with_too_many_files_is_refused() {
        let dir = scratch("many");
        for i in 0..=MAX_FILES {
            std::fs::write(dir.join(format!("f{i}.txt")), b"").unwrap();
        }
        let e = load_dir(&dir, API_VERSION, 1).unwrap_err();
        assert_eq!(e.code, "too_many_files");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A pipe in a folder pack is refused, never read (a read would block).
    #[cfg(unix)]
    #[test]
    fn a_pipe_in_a_folder_pack_is_refused() {
        let dir = scratch("fifo");
        std::fs::write(dir.join("manifest.toml"), b"").unwrap();
        let fifo = dir.join("pipe.txt");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("no mkfifo here: skipped");
            return;
        }
        let e = load_dir(&dir, API_VERSION, 1).unwrap_err();
        assert_eq!((e.code, e.at.as_deref()), ("not_a_file", Some("pipe.txt")));
        // And as an archive name it is not a regular file either.
        let named = dir.join("pipe.zip");
        std::fs::rename(&fifo, &named).unwrap();
        assert_eq!(load_local(&named).unwrap_err().code, "io");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `game_hud` (game-hud, "Compatibility"): three whole numbers, else
    /// absent, and never a reason to refuse the pack.
    #[test]
    fn game_hud_is_three_whole_numbers_or_absent() {
        let base = "pack_id = \"test.hud\"\nversion = \"1.0.0\"\napi_version = 1\nname = \"Hud\"\ndescription = \"A HUD.\"\n";
        let read = |extra: &str| {
            validate_manifest(&format!("{base}{extra}"), API_VERSION, 1)
                .expect("the pack stays valid")
                .game_hud
        };
        assert_eq!(read(""), None);
        assert_eq!(read("game_hud = \"0.2.0\"\n"), Some([0, 2, 0]));
        assert_eq!(read("game_hud = \"0.4.12\"\n"), Some([0, 4, 12]));
        assert_eq!(read("game_hud = \"1.0.0\"\n"), Some([1, 0, 0]));
        assert_eq!(read("game_hud = \"00.04.0\"\n"), Some([0, 4, 0]));
        assert_eq!(
            read("game_hud = \"0.99999999999.0\"\n"),
            Some([0, u32::MAX, 0])
        );
        for bad in [
            "\"0.4\"",
            "\"0.4.0.1\"",
            "\"0.4.\"",
            "\"v0.4.0\"",
            "\"0.-4.0\"",
            "\"0.+4.0\"",
            "\" 0.4.0\"",
            "\"\"",
            "4",
            "true",
            "[0, 4, 0]",
        ] {
            assert_eq!(read(&format!("game_hud = {bad}\n")), None, "{bad}");
        }
    }

    #[test]
    fn versions_and_paths() {
        assert!(is_version("0.0.0") && is_version("65535.1.10"));
        for bad in [
            "1.0",
            "1.02.0",
            "1.65536.0",
            "01.0.0",
            "1.0.0.0",
            "a.b.c",
            "1..0",
        ] {
            assert!(!is_version(bad), "{bad}");
        }
        assert!(is_pack_path("scripts/main.lua"));
        for bad in ["", "/a", "a//b", "a/../b", "A", "a\\b", "c:/x", "./a"] {
            assert!(!is_pack_path(bad), "{bad}");
        }
    }

    use crate::store::MemoryStore;

    /// A cache in a fresh folder, and one in memory: every cache test runs
    /// on both. The folder is removed when the guard drops.
    fn caches(name: &str) -> Vec<(PackCache, Arc<dyn BlobStore>, Option<Dir>)> {
        let dir = std::env::temp_dir().join(format!("oss-pack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder: Arc<dyn BlobStore> = Arc::new(FolderStore::new(&dir));
        let memory: Arc<dyn BlobStore> = Arc::new(MemoryStore::new());
        vec![
            (
                PackCache::with_store(folder.clone()),
                folder,
                Some(Dir(dir)),
            ),
            (PackCache::with_store(memory.clone()), memory, None),
        ]
    }

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_cache_misses_on_damaged_or_foreign_bytes() {
        for (cache, store, _dir) in caches("damaged") {
            let key = [7; 32];
            assert_eq!(cache.load(&key, 1, 1), None, "nothing there");
            // Bytes that do not hash to the key are a miss, and are removed.
            cache.store(&key, b"not the pack").unwrap();
            assert_eq!(cache.load(&key, 1, 1), None);
            assert_eq!(store.read(&PackCache::key(&key)), None);
            // Bytes that hash right but are not a pack are a miss too.
            let junk = b"junk".to_vec();
            let k = sha256(&junk);
            cache.store(&k, &junk).unwrap();
            assert_eq!(cache.load(&k, 1, 1), None);
            assert_eq!(store.read(&PackCache::key(&k)), None);
        }
    }

    /// The folder cache keeps the names it always had, so a cache from an
    /// earlier version is still read.
    #[test]
    fn the_folder_cache_keeps_its_file_names() {
        let dir = std::env::temp_dir().join(format!("oss-pack-names-{}", std::process::id()));
        let _guard = Dir(dir.clone());
        let cache = PackCache::new(&dir);
        cache.store(&[0xab; 32], b"bytes").unwrap();
        assert!(dir.join(format!("{}.zip", "ab".repeat(32))).is_file());
    }

    /// Clearing takes every archive and leaves everything else in the
    /// store alone; `usage` counts what clearing would take.
    #[test]
    fn clearing_the_cache_removes_only_its_archives() {
        for (cache, store, _dir) in caches("clear") {
            assert_eq!(cache.usage(), (0, 0), "nothing yet");
            assert_eq!(cache.clear(), 0);
            cache.store(&[1; 32], b"first").unwrap();
            cache.store(&[2; 32], b"second!").unwrap();
            store.write("notes.zip", b"mine").unwrap();
            store.write("readme.txt", b"mine").unwrap();
            assert_eq!(cache.usage(), (2, 12));
            assert_eq!(cache.clear(), 2);
            assert_eq!(cache.usage(), (0, 0));
            assert_eq!(store.read(&PackCache::key(&[1; 32])), None);
            assert!(store.read("notes.zip").is_some());
            assert!(store.read("readme.txt").is_some());
        }
    }

    /// `installed` lists the valid archives, most recently used first; a
    /// load counts as a use, and stray or damaged blobs are left out.
    #[test]
    fn installed_lists_valid_packs_most_recent_first() {
        let fixture = |name: &str| {
            std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/vectors/pack-format/fixtures")
                    .join(name),
            )
            .unwrap()
        };
        let voice = fixture("voice-menu.zip");
        let skin = fixture("asset-only.zip");
        let (v, s) = (sha256(&voice), sha256(&skin));
        for (cache, store, dir) in caches("installed") {
            assert_eq!(cache.installed(API_VERSION, 1).count(), 0, "empty");
            // Strays: a damaged archive, a name that is not a hash, a temp file.
            cache.store(&[9; 32], b"damaged").unwrap();
            store.write("notes.zip", b"x").unwrap();
            store.write(&format!("{}.tmp1", hex(&v)), b"x").unwrap();
            // The older use first, then the newer; how a use is recorded is
            // the store's business, so each is set its own way.
            match &dir {
                Some(Dir(dir)) => {
                    cache.store(&v, &voice).unwrap();
                    cache.store(&s, &skin).unwrap();
                    let age = |sha: &[u8; 32], secs: u64| {
                        std::fs::File::options()
                            .append(true)
                            .open(dir.join(PackCache::key(sha)))
                            .unwrap()
                            .set_modified(
                                std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs),
                            )
                            .unwrap();
                    };
                    age(&v, 1_000);
                    age(&s, 2_000);
                }
                None => {
                    cache.store(&v, &voice).unwrap();
                    cache.store(&s, &skin).unwrap();
                }
            }
            let listed: Vec<_> = cache.installed(API_VERSION, 1).collect();
            assert_eq!(
                listed,
                [
                    InstalledPack {
                        pack_id: "example.skin".into(),
                        version: [0, 2, 0],
                        sha256: s,
                    },
                    InstalledPack {
                        pack_id: "example.voice-menu".into(),
                        version: [1, 0, 0],
                        sha256: v,
                    },
                ]
            );
            assert_eq!(
                store.read(&PackCache::key(&[9; 32])),
                None,
                "the damaged one is removed"
            );
            // Listing is not a use: the order holds from one listing to the next.
            assert_eq!(cache.installed(API_VERSION, 1).collect::<Vec<_>>(), listed);
            // Using the older pack moves it to the front.
            assert!(cache.load(&v, API_VERSION, 1).is_some());
            let first = cache.installed(API_VERSION, 1).next().unwrap();
            assert_eq!(first.sha256, v);
        }
    }

    #[test]
    fn hashes_and_versions_parse() {
        let v = [0xab; 32];
        assert_eq!(parse_hex32(&hex(&v)), Some(v));
        assert_eq!(parse_hex32(&hex(&v).to_uppercase()), None);
        assert_eq!(parse_hex32("ab"), None);
        assert_eq!(parse_version("1.2.3"), Some([1, 2, 3]));
        assert_eq!(parse_version("1.02.3"), None);
    }

    /// A loose directory may omit `[files]`, resolves `scripts/main.lua` as
    /// its entry, and is held to the same path rules; a link is refused, not
    /// followed.
    #[test]
    fn a_loose_directory_loads_and_a_link_in_it_is_refused() {
        let dir = std::env::temp_dir().join(format!("oss-pack-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("manifest.toml"),
            "pack_id = \"example.loose\"\nversion = \"0.1.0\"\napi_version = 1\nname = \"Loose\"\ndescription = \"A pack in a folder.\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("scripts/main.lua"), "-- invented\n").unwrap();
        let pack = load_local(&dir).unwrap();
        assert_eq!(pack.manifest.pack_id, "example.loose");
        assert_eq!(pack.entry.as_deref(), Some("scripts/main.lua"));
        assert_eq!(pack.archive_sha256, None);

        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert_eq!(load_local(&dir).unwrap_err().code, "unexpected_path");
        std::fs::remove_file(dir.join("notes.txt")).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hosts", dir.join("scripts/link.lua")).unwrap();
            let e = load_local(&dir).unwrap_err();
            assert_eq!(e.code, "symlink");
            assert_eq!(e.at.as_deref(), Some("scripts/link.lua"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A PNG of only its signature and `IHDR`: no pixel data, so it can't be
    /// decoded, and a check that refuses it never tried to.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut d = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        d.extend(w.to_be_bytes());
        d.extend(h.to_be_bytes());
        d.extend([8, 6, 0, 0, 0]);
        d
    }

    /// A BMP of only its file and info headers.
    fn bmp_header(w: i32, h: i32) -> Vec<u8> {
        let mut d = b"BM".to_vec();
        d.extend([0; 12]);
        d.extend(40u32.to_le_bytes());
        d.extend(w.to_le_bytes());
        d.extend(h.to_le_bytes());
        d
    }

    #[test]
    fn an_over_large_image_is_refused_from_its_header() {
        assert!(oss_assets::decode_image(&png_header(4096, 16)).is_err());
        assert_eq!(
            check_image(&png_header(4096, 16), 0),
            Err(ImageRefusal::TooLarge(4096, 16))
        );
        assert_eq!(
            check_image(&bmp_header(16, -2049), 0),
            Err(ImageRefusal::TooLarge(16, 2049))
        );
        assert_eq!(check_image(&png_header(2048, 2048), 0), Ok(2048 * 2048 * 4));
        assert_eq!(check_image(&bmp_header(10, -20), 0), Ok(800));
        assert_eq!(check_image(b"GIF89a....", 0), Err(ImageRefusal::Unreadable));
        // BITMAPCOREHEADER: 16-bit sizes.
        let mut core = b"BM".to_vec();
        core.extend([0; 12]);
        core.extend(12u32.to_le_bytes());
        core.extend(3000u16.to_le_bytes());
        core.extend(1u16.to_le_bytes());
        assert_eq!(image_size(&core), Some((3000, 1)));
        assert_eq!(check_image(&core, 0), Err(ImageRefusal::TooLarge(3000, 1)));
    }

    #[test]
    fn a_pack_holds_at_most_64_mib_of_decoded_images() {
        let full = png_header(2048, 2048); // 16 MiB decoded
        let mut held = 0;
        for _ in 0..4 {
            held += check_image(&full, held).unwrap();
        }
        assert_eq!(held, MAX_IMAGES_HELD);
        assert_eq!(
            check_image(&png_header(1, 1), held),
            Err(ImageRefusal::OverBudget)
        );
    }

    #[test]
    fn image_sizes_come_from_headers_and_leave_out_over_large_ones() {
        let files = BTreeMap::from([
            ("assets/big.png".to_string(), png_header(2049, 1)),
            ("assets/ok.png".to_string(), png_header(64, 32)),
            ("assets/ok.bm2".to_string(), bmp_header(12, 8)),
            ("assets/UPPER.PNG".to_string(), png_header(5, 6)),
            ("assets/notes.txt".to_string(), png_header(1, 1)),
        ]);
        assert_eq!(
            image_sizes(&files),
            BTreeMap::from([
                ("assets/UPPER.PNG".to_string(), (5, 6)),
                ("assets/ok.bm2".to_string(), (12, 8)),
                ("assets/ok.png".to_string(), (64, 32)),
            ])
        );
    }
}
