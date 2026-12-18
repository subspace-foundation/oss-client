//! `oss-pack`: make, check, zip and try out client packs.
//!
//! The checks are the client's own ([`oss_session::pack`]), which pass the
//! pack-format conformance vectors of the extension spec: a pack `oss-pack`
//! accepts is one the client loads, and a refusal is the same sentence the
//! client would show. This crate adds where the problem is (the file, and the
//! field inside `manifest.toml`), the templates, the archive writer and the
//! offline run.

mod arena_file;
pub mod feature;
pub mod feature_dir;
pub mod luals;
pub mod module_toml;
pub mod sign;
pub mod templates;
pub mod zip;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oss_bot::packs::{BotPacks, LOCAL_PACK_IDX, Out};
use oss_sandbox::client::Player;
use oss_sandbox::{DrawOp, Layer};
use oss_session::pack::{self, API_VERSION, Pack, PackError};
use templates::Template;

/// The extension protocol the client speaks, for the manifest's gates.
const PROTO: u8 = oss_proto::ext::PROTO;

/// What went wrong, and where: one line, `<file>: <sentence>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file the problem is in, or the pack itself when it is about the
    /// whole pack: `my-pack/manifest.toml`, `my-pack.zip:scripts/main.lua`.
    pub file: String,
    /// One sentence. For a manifest field it names the field.
    pub message: String,
    /// What to do about it, when there is one obvious thing.
    pub hint: Option<String>,
}

impl Problem {
    fn new(file: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            message: message.into(),
            hint: None,
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file, self.message)
    }
}

/// The client's codes whose `at` is a file in the pack, not a manifest field.
const FILE_CODES: &[&str] = &[
    "unsafe_path",
    "duplicate_path",
    "unexpected_path",
    "file_type",
    "script_too_large",
    "symlink",
    "unsupported_zip",
    "corrupt",
    "file_not_listed",
    "hash_mismatch",
];

/// The codes that mean `[files]` is out of date, which `oss-pack pack` fixes.
const STALE_CODES: &[&str] = &["file_not_listed", "file_missing", "hash_mismatch"];

/// `e` from the pack at `path` (a folder or a zip), with the file it is in.
pub fn locate(path: &Path, e: &PackError) -> Problem {
    let base = path.display().to_string();
    let inside = |p: &str| {
        if path.is_dir() {
            path.join(p).display().to_string()
        } else {
            format!("{base}:{p}")
        }
    };
    let file = match e.at.as_deref() {
        None => base.clone(),
        Some(at) if FILE_CODES.contains(&e.code) => inside(at),
        // A field, or a path the manifest names (`entry`, `[files]`).
        Some(_) => inside("manifest.toml"),
    };
    let hint = (path.is_dir() && STALE_CODES.contains(&e.code)).then(|| {
        format!(
            "[files] lists the files as they were when the pack was last packed; \
             run `oss-pack pack {base}` to list them again, or delete [files] while you work."
        )
    });
    Problem {
        file,
        message: e.message.clone(),
        hint,
    }
}

/// Checks the pack at `path`, a folder or a zip, as the client does with
/// `--pack`: a zip as a downloaded archive, a folder as a loose pack (whose
/// `[files]` may be left out, but must be right if present).
pub fn validate(path: &Path) -> Result<Pack, Problem> {
    if !path.exists() {
        return Err(Problem::new(
            path.display().to_string(),
            "There is no such folder or file.",
        ));
    }
    pack::load_local(path).map_err(|e| locate(path, &e))
}

/// Ship names for ships 0–7, as `skin_ships` numbers them.
const SHIP_NAMES: [&str; 8] = [
    "Warbird",
    "Javelin",
    "Spider",
    "Leviathan",
    "Terrier",
    "Weasel",
    "Lancaster",
    "Shark",
];

/// One line per `[[ship_sheet]]` (spec page `ship-visual`), in manifest
/// order: what a usable sheet holds, or that a sheet breaks the page's rules.
/// An invalid sheet doesn't make the pack invalid; the client draws the
/// stock ship in its place.
pub fn ship_sheet_notes(pack: &Pack) -> Vec<String> {
    let sheets = pack.ship_sheets();
    let mut valid = sheets.valid.iter();
    (0..pack.manifest.ship_sheets.len())
        .map(|i| {
            let decl = &pack.manifest.ship_sheets[i];
            if sheets.invalid.contains(&i) {
                let skin = if decl.skin_ships.is_some() {
                    "; as a skin (skin_ships), also a list of ships 0 to 7, 36x36 frames, and in every frame at least 200 opaque pixels centred within 5 pixels"
                } else {
                    ""
                };
                format!(
                    "ship sheet {} is invalid and won't be drawn: it needs an id from 1 to 65535 used once, a PNG under assets/ listed in [files], 10 x 4 frames of 8 to 1024 pixels, and a name of 1 to 32 characters if any{skin}",
                    i + 1
                )
            } else {
                valid.next().map_or_else(String::new, |v| {
                    let roll = match (&v.roll_asset, &decl.roll_asset) {
                        (Some(r), _) => format!(", roll image {r}"),
                        (None, Some(r)) if v.skin.is_some() => format!(
                            "; roll image {r} won't be drawn: it needs a PNG under assets/ listed in [files], 10 x 40 frames of the sheet's size, and in every frame at least 200 opaque pixels centred within 5 pixels"
                        ),
                        (None, Some(r)) => format!(
                            "; roll image {r} won't be drawn: it needs a PNG under assets/ listed in [files], 10 x 40 frames of the sheet's size, and frames of at most 64 pixels"
                        ),
                        (None, None) => String::new(),
                    };
                    let name = v
                        .name
                        .as_ref()
                        .map_or_else(String::new, |n| format!(" \"{n}\""));
                    let skin = v.skin.as_ref().map_or_else(String::new, |ships| {
                        let names: Vec<&str> = ships
                            .iter()
                            .map(|&s| SHIP_NAMES[usize::from(s) % 8])
                            .collect();
                        format!(", a skin for {}", names.join(", "))
                    });
                    format!(
                        "ship sheet id {}{name}: {}, 40 frames of {}x{}{skin}{roll}",
                        v.id, v.asset, v.frame_width, v.frame_height
                    )
                })
            }
        })
        .collect()
}

/// A `pack_id` made from a folder's name: lower case, with anything a pack
/// id may not contain turned into `-`. `None` if nothing is left.
pub fn pack_id_for(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_string_lossy().to_lowercase();
    let id: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    let id = id.trim_matches(['-', '.']).to_string();
    (!id.is_empty()).then_some(id)
}

/// `manifest` with `pack_id` set and `[files]` taken out (a folder being
/// worked on does not need it; `pack` fills it in).
fn new_manifest(manifest: &str, pack_id: &str) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = manifest
        .parse()
        .map_err(|_| "the template's manifest.toml is not valid TOML".to_string())?;
    doc["pack_id"] = toml_edit::value(pack_id);
    doc.remove("files");
    Ok(doc.to_string())
}

/// `oss-pack new`: writes `template` into `dir` as pack `pack_id`, with the
/// editor stubs ([`luals`]), and returns the files written. `dir` must not
/// exist yet, or be empty.
pub fn new_pack(template: &Template, dir: &Path, pack_id: &str) -> Result<Vec<PathBuf>, Problem> {
    let shown = dir.display().to_string();
    if dir.exists() && !dir.is_dir() {
        return Err(Problem::new(shown, "This is a file, not a folder."));
    }
    if dir.is_dir()
        && std::fs::read_dir(dir)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
    {
        return Err(Problem::new(
            shown,
            "This folder is not empty; give a new folder, and oss-pack makes it.",
        ));
    }
    let mut written = Vec::new();
    for (path, data) in template.files {
        let data = if *path == "manifest.toml" {
            let text = std::str::from_utf8(data)
                .map_err(|_| Problem::new(&shown, "The template's manifest.toml is not UTF-8."))?;
            let text = new_manifest(text, pack_id).map_err(|e| Problem::new(&shown, e))?;
            // The id is checked here, before anything is written.
            pack::validate_manifest(&text, API_VERSION, PROTO).map_err(|e| {
                let mut p = locate(dir, &e);
                p.file = "--id".into();
                p
            })?;
            text.into_bytes()
        } else {
            data.to_vec()
        };
        let to = path.split('/').fold(dir.to_path_buf(), |p, c| p.join(c));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                Problem::new(
                    parent.display().to_string(),
                    format!("Could not make it: {e}."),
                )
            })?;
        }
        std::fs::write(&to, data).map_err(|e| {
            Problem::new(
                to.display().to_string(),
                format!("Could not write it: {e}."),
            )
        })?;
        written.push(to);
    }
    written.extend(luals::write(dir, luals::Kind::Client)?);
    Ok(written)
}

/// What `pack` made.
#[derive(Debug)]
pub struct Packed {
    /// The archive.
    pub zip: Vec<u8>,
    /// The pack as the client reads it back from `zip`.
    pub pack: Pack,
    /// `manifest.toml` with `[files]` filled in.
    pub manifest: String,
    /// Whether that differs from the folder's `manifest.toml`.
    pub manifest_changed: bool,
    /// Hidden files and folders (names starting with `.`, such as
    /// `.DS_Store`) that were left out.
    pub skipped: Vec<String>,
}

/// Every file under `dir` by pack path, sorted, leaving out hidden ones.
/// What [`collect`] found: the files by pack path, and what it left out.
type Found = (Vec<(String, PathBuf)>, Vec<String>);

fn collect(dir: &Path) -> Result<Found, Problem> {
    let mut found = Vec::new();
    let mut skipped = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, prefix)) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| {
            Problem::new(d.display().to_string(), format!("Could not read it: {e}."))
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                Problem::new(d.display().to_string(), format!("Could not read it: {e}."))
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = format!("{prefix}{name}");
            if name.starts_with('.') {
                skipped.push(rel);
                continue;
            }
            let kind = entry.file_type().map_err(|e| {
                Problem::new(
                    entry.path().display().to_string(),
                    format!("Could not read it: {e}."),
                )
            })?;
            if kind.is_symlink() {
                return Err(Problem::new(
                    entry.path().display().to_string(),
                    format!("{rel} is a symbolic link; packs may not contain links."),
                ));
            }
            if kind.is_dir() {
                stack.push((entry.path(), format!("{rel}/")));
            } else {
                found.push((rel, entry.path()));
            }
        }
    }
    found.sort();
    skipped.sort();
    Ok((found, skipped))
}

/// `oss-pack pack`: the archive of the folder `dir`, with `[files]` in its
/// `manifest.toml` filled in, checked exactly as the client checks a
/// downloaded pack. Nothing is written; the caller writes `zip` and, if it
/// changed, `manifest`.
pub fn pack_dir(dir: &Path) -> Result<Packed, Problem> {
    let shown = dir.display().to_string();
    if !dir.is_dir() {
        return Err(Problem::new(
            shown,
            "There is no such folder; pack takes the pack's folder, not a zip.",
        ));
    }
    let (found, skipped) = collect(dir)?;
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut manifest_old = None;
    for (rel, path) in found {
        let data = std::fs::read(&path).map_err(|e| {
            Problem::new(
                path.display().to_string(),
                format!("Could not read it: {e}."),
            )
        })?;
        if rel == "manifest.toml" {
            manifest_old = Some(data);
        } else {
            files.insert(rel, data);
        }
    }
    let manifest_at = dir.join("manifest.toml").display().to_string();
    let Some(manifest_old) = manifest_old else {
        return Err(Problem::new(
            shown,
            "The pack has no manifest.toml at its root.",
        ));
    };
    let mut doc: toml_edit::DocumentMut = std::str::from_utf8(&manifest_old)
        .ok()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| Problem::new(&manifest_at, "manifest.toml is not valid TOML."))?;
    let mut table = toml_edit::Table::new();
    for (path, data) in &files {
        table.insert(path, toml_edit::value(pack::hex(&pack::sha256(data))));
    }
    doc.remove("files");
    table.decor_mut().set_prefix("\n");
    doc.insert("files", toml_edit::Item::Table(table));
    let manifest = doc.to_string();
    let mut entries: Vec<(String, Vec<u8>)> =
        vec![("manifest.toml".into(), manifest.clone().into_bytes())];
    entries.extend(files);
    entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let zip = zip::write(&entries);
    let pack = pack::validate_archive(&zip, API_VERSION, PROTO).map_err(|e| locate(dir, &e))?;
    Ok(Packed {
        manifest_changed: manifest.as_bytes() != manifest_old.as_slice(),
        zip,
        pack,
        manifest,
        skipped,
    })
}

/// The file name `pack` writes by default: `<pack_id>-<version>.zip`, the
/// name a zone's `packs/` folder expects.
pub fn zip_name(pack: &Pack) -> String {
    format!("{}-{}.zip", pack.manifest.pack_id, pack.manifest.version)
}

/// What to do in an offline run, at seconds after the pack starts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Script {
    /// Keys to press (down, then up).
    pub keys: Vec<(f32, String)>,
    /// `DATA` from the zone to the pack.
    pub ext: Vec<(f32, Vec<u8>)>,
    /// The player, for `oss.me()`; `None` for none.
    pub me: Option<Player>,
    /// Other players in view, for `oss.visible_players()` (which also lists
    /// the player).
    pub players: Vec<Player>,
    /// The arena the run starts in: `on_arena_enter` and `oss.arena_name()`.
    pub arena: Option<String>,
    /// How long to run; `None` for two seconds after the last event, and at
    /// least three.
    pub duration: Option<f32>,
}

impl Script {
    fn duration(&self) -> f32 {
        self.duration.unwrap_or_else(|| {
            let last = self
                .keys
                .iter()
                .map(|k| k.0)
                .chain(self.ext.iter().map(|e| e.0))
                .fold(0.0, f32::max);
            (last + 2.0).max(3.0)
        })
    }
}

/// Bytes as `01 02 ff`.
pub fn hex_bytes(b: &[u8]) -> String {
    b.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `01 02`, `0102` or `01,02` as bytes.
pub fn parse_hex(s: &str) -> Option<Vec<u8>> {
    let digits: String = s
        .chars()
        .filter(|c| !matches!(c, ' ' | ',' | ':'))
        .collect();
    if digits.is_empty() || !digits.len().is_multiple_of(2) {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok())
        .collect()
}

/// How many drawing calls a line shows before "and N more".
const DRAWS_SHOWN: usize = 8;

fn num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v:.1}")
    }
}

/// The options a drawing call was given, as `, {name = value, ...}`, or
/// nothing when it was given none.
fn opts(given: &[(&str, Option<String>)]) -> String {
    let set: Vec<String> = given
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k} = {v}")))
        .collect();
    if set.is_empty() {
        String::new()
    } else {
        format!(", {{{}}}", set.join(", "))
    }
}

/// One drawing call, as the conformance `ui` effects name it.
pub fn describe_draw(op: &DrawOp) -> String {
    let opt = |o: &Option<String>| o.as_ref().map(|t| format!(", {t:?}")).unwrap_or_default();
    match op {
        DrawOp::Panel { x, y, w, h, title } => format!(
            "panel({}, {}, {}, {}{})",
            num(*x),
            num(*y),
            num(*w),
            num(*h),
            opt(title)
        ),
        DrawOp::Text {
            x,
            y,
            text,
            color,
            align,
        } => format!(
            "text({}, {}, {text:?}{})",
            num(*x),
            num(*y),
            opts(&[
                ("color", color.map(|c| format!("{:?}", c.name()))),
                ("align", align.map(|a| format!("{:?}", a.name()))),
            ])
        ),
        DrawOp::Rect {
            x,
            y,
            w,
            h,
            color,
            fill,
        } => format!(
            "rect({}, {}, {}, {}{})",
            num(*x),
            num(*y),
            num(*w),
            num(*h),
            opts(&[
                ("color", color.map(|c| format!("{:?}", c.name()))),
                ("fill", fill.map(|f| f.to_string())),
            ])
        ),
        DrawOp::Line {
            x1,
            y1,
            x2,
            y2,
            color,
        } => format!(
            "line({}, {}, {}, {}{})",
            num(*x1),
            num(*y1),
            num(*x2),
            num(*y2),
            opts(&[("color", color.map(|c| format!("{:?}", c.name())))])
        ),
        DrawOp::Button {
            x,
            y,
            w,
            h,
            label,
            id,
        } => format!(
            "button({}, {}, {}, {}, {label:?}{})",
            num(*x),
            num(*y),
            num(*w),
            num(*h),
            opt(id)
        ),
        DrawOp::Image { asset, x, y, w, h } => {
            let size = match (w, h) {
                (Some(w), Some(h)) => format!(", {}, {}", num(*w), num(*h)),
                _ => String::new(),
            };
            format!("image({asset:?}, {}, {}{size})", num(*x), num(*y))
        }
        DrawOp::Widget(w) => {
            let (x, y) = w.kind.at();
            format!("{}({:?}, {}, {})", w.kind.op(), w.id, num(x), num(y))
        }
    }
}

fn describe(o: &Out) -> String {
    match o {
        Out::Send { payload, .. } => format!("sends the zone DATA {}", hex_bytes(payload)),
        Out::Played { asset, .. } => format!("plays {asset}"),
        Out::Print { line, .. } => format!("prints: {line}"),
        Out::Burst { burst: b, .. } => format!(
            "bursts {} {} at ({}, {}) in the {}",
            b.count,
            b.image.as_deref().unwrap_or("squares"),
            num(b.x),
            num(b.y),
            match b.layer {
                oss_sandbox::Layer::Hud => "HUD",
                oss_sandbox::Layer::World => "world",
                oss_sandbox::Layer::Under => "under layer",
            }
        ),
        Out::ChatLine { text, .. } => format!("fills the chat line: {text}"),
        Out::Configure { changes, .. } => format!(
            "configures the zone's settings: {}",
            changes.keys().cloned().collect::<Vec<_>>().join(" ")
        ),
        Out::Error { message, .. } => format!("error: {message}"),
        Out::Drew { layer, ops, .. } => {
            let hook = match layer {
                Layer::Hud => "on_draw_hud",
                Layer::World => "on_draw_world",
                Layer::Under => "on_draw_under",
            };
            if ops.is_empty() {
                return format!("{hook} draws nothing");
            }
            let mut calls: Vec<String> = ops.iter().take(DRAWS_SHOWN).map(describe_draw).collect();
            if ops.len() > DRAWS_SHOWN {
                calls.push(format!("and {} more", ops.len() - DRAWS_SHOWN));
            }
            format!("{hook} draws {}", calls.join(", "))
        }
    }
}

/// `oss-pack run` without a zone: runs `pack`'s entry script in the client's
/// sandbox, as a bot runs it, pressing `script`'s keys and handing it
/// `script`'s `DATA` at their times, in real time. The pack sees `script`'s
/// player, players and arena, and its draw hooks run 10 times a second.
/// Each thing that happens goes to `say` as one line, with the seconds since
/// the start; a drawing is said when it changes. Returns whether the script
/// ran to the end without an error.
pub fn run_offline(pack: &Pack, script: &Script, mut say: impl FnMut(f32, String)) -> bool {
    let Some(entry) = &pack.entry else {
        say(
            0.0,
            "the pack has no entry script (scripts/main.lua or `entry`), so there is nothing to run"
                .into(),
        );
        return true;
    };
    let mut events: Vec<(f32, Event)> = script
        .keys
        .iter()
        .map(|(t, k)| (*t, Event::Key(k.clone())))
        .chain(script.ext.iter().map(|(t, d)| (*t, Event::Ext(d.clone()))))
        .collect();
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let end = script.duration();
    let mut host = BotPacks::default();
    let visible: Vec<Player> = script
        .me
        .iter()
        .chain(script.players.iter())
        .cloned()
        .collect();
    host.set_view(script.me.clone(), visible);
    let start = Instant::now();
    let mut ok = true;
    let show = |t: f32, out: Vec<Out>, ok: &mut bool, say: &mut dyn FnMut(f32, String)| {
        for o in out {
            if matches!(o, Out::Error { .. }) {
                *ok = false;
            }
            say(t, describe(&o));
        }
    };
    say(0.0, format!("starts {entry}"));
    let out = host.start(pack, LOCAL_PACK_IDX);
    show(0.0, out, &mut ok, &mut say);
    if let Some(arena) = &script.arena {
        say(0.0, format!("enters arena {arena}"));
        let out = host.arena(Some(arena));
        show(0.0, out, &mut ok, &mut say);
    }
    let mut next = 0;
    let mut last = Instant::now();
    let mut drawn: Option<Instant> = None;
    loop {
        let t = start.elapsed().as_secs_f32();
        while let Some((at, ev)) = events.get(next).filter(|(at, _)| *at <= t) {
            next += 1;
            let out = match ev {
                Event::Key(k) => {
                    say(*at, format!("key {k}"));
                    host.key(k)
                }
                Event::Ext(d) => {
                    say(*at, format!("the zone sends DATA {}", hex_bytes(d)));
                    host.ext(LOCAL_PACK_IDX, d)
                }
            };
            show(*at, out, &mut ok, &mut say);
        }
        let dt = last.elapsed().as_secs_f64();
        last = Instant::now();
        if host.any() {
            let out = host.tick(dt);
            show(t, out, &mut ok, &mut say);
            if drawn.is_none_or(|d| d.elapsed() >= Duration::from_millis(100)) {
                drawn = Some(Instant::now());
                let out = host.draw();
                show(t, out, &mut ok, &mut say);
            }
        }
        if t >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    say(end, "done".into());
    ok
}

enum Event {
    Key(String),
    Ext(Vec<u8>),
}

#[cfg(test)]
mod tests;
