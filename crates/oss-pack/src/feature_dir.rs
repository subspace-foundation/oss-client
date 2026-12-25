//! `oss-pack feature build` and `check`: a feature's folder made into a
//! bundle, and a bundle checked, with problems located in the folder or the
//! archive.
//!
//! A feature folder holds the bundle's files without the `server/` level:
//!
//! ```text
//! feature.toml            the bundle's manifest
//! module.toml, main.lua   the module, if it has one (server/ in the bundle)
//! scripts/                the module's other scripts (server/scripts/)
//! npcs/, loot/, quests/   an NPC pack's files (server/npcs/ and so on),
//! places.toml, rewards.toml, spawners.toml
//! arena/                  a mode's map and level files
//! graphics/               graphics slots' stock pictures
//! README.md, CHANGELOG.md, media/
//! ```
//!
//! The pack comes from its own folder or zip (`--pack`), and `build` writes
//! its identity into `feature.toml`'s `pack` table. The pack's own signature
//! (`--pack-sig`, feature-bundle 0.13.0) goes in beside it, unchanged, once it
//! verifies against that pack.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oss_session::pack;

use crate::feature::{self, Bad, Bundle};
use crate::{Problem, collect, pack_dir, zip};

/// The codes whose `where` is a field of `feature.toml`, not a bundle path.
const FIELD_CODES: &[&str] = &[
    "missing_field",
    "wrong_type",
    "invalid_id",
    "invalid_version",
    "bad_length",
    "too_many",
    "unknown_key",
    "bad_homepage",
    "bad_module",
    "bad_sha256",
    "bad_range",
    "bad_requirement",
    "self_reference",
    "bad_requires",
    "ledger_not_required",
    "bad_uses",
    "bad_migrate",
    "bad_kind",
    "npc_not_required",
    "module_missing",
    "module_undeclared",
    "no_server_half",
    "bad_graphics_slot",
];

/// `b` as a [`Problem`], with the file it is in: `inside` turns a bundle path
/// into what to show. The message ends with the spec's code.
fn locate(b: &Bad, whole: &str, inside: impl Fn(&str) -> String) -> Problem {
    let file = match b.at.as_deref() {
        None => whole.to_string(),
        Some(_) if FIELD_CODES.contains(&b.code) => inside("feature.toml"),
        Some(p) => inside(p.trim_end_matches('/')),
    };
    let hint = match b.code {
        "pack_hash" | "pack_missing" | "pack_undeclared" | "pack_mismatch" => Some(
            "`oss-pack feature build <folder> --pack <pack>` fills in pack in feature.toml.".into(),
        ),
        "module_undeclared" => Some("Add module = \"server/\" to feature.toml.".into()),
        "npc_files_undeclared" => Some("Add kind = \"npcs\" to feature.toml.".into()),
        _ => None,
    };
    Problem {
        file,
        message: format!("{} [{}]", b.message, b.code),
        hint,
    }
}

/// A bundle problem in the archive at `path`.
pub fn locate_in_zip(path: &Path, b: &Bad) -> Problem {
    let base = path.display().to_string();
    locate(b, &base, |p| format!("{base}:{p}"))
}

/// The tool's own check after the page's: every script in `server/`
/// compiles, as the server's sandbox compiles it (`syntax`, as in the spec's
/// `lua-sandbox` page).
pub fn compile_scripts(files: &BTreeMap<String, Vec<u8>>) -> Result<(), Bad> {
    let lua = oss_sandbox::mlua::Lua::new();
    for (path, src) in files {
        if !(path.starts_with("server/") && path.ends_with(".lua")) {
            continue;
        }
        let err = if src.first() == Some(&0x1B) {
            Some("it is precompiled bytecode, not source".to_string())
        } else {
            lua.load(src.as_slice())
                .set_name(format!("={path}"))
                .set_mode(oss_sandbox::mlua::chunk::ChunkMode::Text)
                .into_function()
                .err()
                .map(|e| e.to_string().lines().next().unwrap_or_default().to_string())
        };
        if let Some(e) = err {
            return Err(Bad {
                code: "syntax",
                at: Some(path.clone()),
                message: format!("{path} does not compile: {e}"),
                inner: None,
            });
        }
    }
    Ok(())
}

/// `oss-pack feature check`: the page's checks, then the scripts compiled.
pub fn check_file(path: &Path) -> Result<Bundle, Problem> {
    let data = std::fs::read(path).map_err(|e| {
        Problem::new(
            path.display().to_string(),
            format!("Could not read it: {e}."),
        )
    })?;
    let bundle = feature::check(&data).map_err(|b| locate_in_zip(path, &b))?;
    compile_scripts(&bundle.files).map_err(|b| locate_in_zip(path, &b))?;
    Ok(bundle)
}

/// What `build` made.
#[derive(Debug)]
pub struct Built {
    /// The bundle archive.
    pub zip: Vec<u8>,
    /// The bundle, as `check` reads it back from `zip`.
    pub bundle: Bundle,
    /// `feature.toml` with `pack` filled in.
    pub feature_toml: String,
    /// Whether that differs from the folder's `feature.toml`.
    pub feature_toml_changed: bool,
    /// Hidden files and folders that were left out.
    pub skipped: Vec<String>,
}

/// Where a file of the folder goes in the bundle, or `None` when it has no
/// place there.
fn bundle_path(rel: &str) -> Option<String> {
    match rel {
        "feature.toml" | "README.md" | "CHANGELOG.md" => Some(rel.to_string()),
        "module.toml" | "main.lua" | "places.toml" | "rewards.toml" | "spawners.toml" => {
            Some(format!("server/{rel}"))
        }
        _ if ["scripts/", "npcs/", "loot/", "quests/"]
            .iter()
            .any(|d| rel.starts_with(d)) =>
        {
            Some(format!("server/{rel}"))
        }
        _ if ["media/", "arena/", "graphics/"]
            .iter()
            .any(|d| rel.starts_with(d)) =>
        {
            Some(rel.to_string())
        }
        _ => None,
    }
}

/// The pack's archive: a folder packed as `oss-pack pack` packs it (without
/// writing anything), or a zip used unchanged.
fn pack_archive(path: &Path) -> Result<Vec<u8>, Problem> {
    if path.is_dir() {
        return Ok(pack_dir(path)?.zip);
    }
    read_pack(path).map(|(bytes, _)| bytes)
}

/// The checked archive's SHA-256 and default detached signature path.
pub fn pack_identity(path: &Path) -> Result<([u8; 32], PathBuf), Problem> {
    let (bytes, p) = read_pack(path)?;
    let sig = path.with_file_name(format!(
        "{}-{}.pack.sig",
        p.manifest.pack_id, p.manifest.version
    ));
    Ok((pack::sha256(&bytes), sig))
}

fn read_pack(path: &Path) -> Result<(Vec<u8>, pack::Pack), Problem> {
    let bytes = std::fs::read(path).map_err(|e| {
        Problem::new(
            path.display().to_string(),
            format!("Could not read it: {e}."),
        )
    })?;
    let p =
        pack::validate_archive(&bytes, u8::MAX, u8::MAX).map_err(|e| crate::locate(path, &e))?;
    Ok((bytes, p))
}

/// `feature.toml` with `pack` set to the pack in `zip_bytes`; unchanged when
/// it already says so.
fn fill_pack(text: &str, at: &str, zip_bytes: &[u8]) -> Result<String, Problem> {
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|_| Problem::new(at, "feature.toml is not valid TOML. [toml_syntax]"))?;
    let p = pack::validate_archive(zip_bytes, u8::MAX, u8::MAX)
        .expect("checked when read")
        .manifest;
    let sha = pack::hex(&pack::sha256(zip_bytes));
    let current = doc.get("pack").and_then(|i| i.as_table_like());
    let same = current.is_some_and(|t| {
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
        s("id").as_deref() == Some(&p.pack_id)
            && s("version").as_deref() == Some(&p.version)
            && s("sha256").as_deref() == Some(&sha)
            && t.get("cosmetic").map_or(Some(false), |v| v.as_bool()) == Some(p.cosmetic)
            && t.len() == 3 + usize::from(t.contains_key("cosmetic"))
    });
    if same {
        return Ok(text.to_string());
    }
    let mut t = toml_edit::InlineTable::new();
    t.insert("id", p.pack_id.as_str().into());
    t.insert("version", p.version.as_str().into());
    t.insert("sha256", sha.as_str().into());
    if p.cosmetic {
        t.insert("cosmetic", true.into());
    }
    doc.insert("pack", toml_edit::value(t));
    Ok(doc.to_string())
}

/// `oss-pack feature build`: the bundle of the feature folder `dir`, with the
/// pack at `pack_from` (a folder or a zip) if given, checked as `check`
/// checks it. Nothing is written; the caller writes `zip` and, if it
/// changed, `feature_toml`.
pub fn build(dir: &Path, pack_from: Option<&Path>) -> Result<Built, Problem> {
    build_with(dir, pack_from, None)
}

/// [`build`], with the pack's signature file at `pack_sig` put into the bundle
/// as `pack/<pack_id>-<version>.pack.sig`, byte for byte (feature-bundle
/// 0.13.0, "The pack's signature"). It must verify against the pack's archive
/// as a zone checks it, with the key it names, or nothing is built
/// (`bad_signature_file` or `bad_signature`). Without one the bundle is what
/// [`build`] makes.
pub fn build_with(
    dir: &Path,
    pack_from: Option<&Path>,
    pack_sig: Option<&Path>,
) -> Result<Built, Problem> {
    let shown = dir.display().to_string();
    if let (Some(sig), None) = (pack_sig, pack_from) {
        return Err(Problem {
            file: sig.display().to_string(),
            message: "A pack signature goes into a bundle only with its pack.".into(),
            hint: Some("Give the pack with --pack.".into()),
        });
    }
    if !dir.is_dir() {
        return Err(Problem::new(shown, "There is no such folder."));
    }
    let pack_zip = pack_from.map(pack_archive).transpose()?;
    // A pack folder inside the feature folder is the pack, not the feature's.
    let pack_inside = pack_from
        .filter(|p| p.is_dir())
        .and_then(|p| p.canonicalize().ok())
        .and_then(|p| Some(p.strip_prefix(dir.canonicalize().ok()?).ok()?.to_path_buf()))
        .map(|p| format!("{}/", p.to_string_lossy().replace('\\', "/")));
    let (found, skipped) = collect(dir)?;
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut toml_old = None;
    for (rel, path) in found {
        if pack_inside.as_deref().is_some_and(|p| rel.starts_with(p)) {
            continue;
        }
        let Some(to) = bundle_path(&rel) else {
            return Err(Problem {
                file: path.display().to_string(),
                message: format!("{rel} has no place in a feature bundle."),
                hint: Some(
                    "A feature folder holds feature.toml, module.toml, main.lua, scripts/, \
                     an NPC pack's npcs/, loot/, quests/, places.toml, rewards.toml and \
                     spawners.toml, a mode's arena/, graphics/, media/, README.md and \
                     CHANGELOG.md; \
                     give the pack with --pack."
                        .into(),
                ),
            });
        };
        let data = std::fs::read(&path).map_err(|e| {
            Problem::new(
                path.display().to_string(),
                format!("Could not read it: {e}."),
            )
        })?;
        if to == "feature.toml" {
            toml_old = Some(data.clone());
        }
        files.insert(to, data);
    }
    let at = dir.join("feature.toml").display().to_string();
    let Some(toml_old) = toml_old else {
        return Err(Problem::new(shown, "The folder has no feature.toml."));
    };
    let text = String::from_utf8(toml_old)
        .map_err(|_| Problem::new(&at, "feature.toml is not valid TOML. [toml_syntax]"))?;
    let feature_toml = match &pack_zip {
        Some(z) => fill_pack(&text, &at, z)?,
        None => text.clone(),
    };
    files.insert("feature.toml".into(), feature_toml.clone().into_bytes());
    if let Some(z) = &pack_zip {
        let p = pack::validate_archive(z, u8::MAX, u8::MAX)
            .expect("checked when read")
            .manifest;
        files.insert(format!("pack/{}-{}.zip", p.pack_id, p.version), z.clone());
        if let Some(sig) = pack_sig {
            let text = pack_signature_for(sig, z)?;
            files.insert(format!("pack/{}-{}.pack.sig", p.pack_id, p.version), text);
        }
    }
    let entries: Vec<(String, Vec<u8>)> = files.into_iter().collect();
    let zip = zip::write(&entries);
    let in_dir = |p: &str| {
        let rel = p.strip_prefix("server/").unwrap_or(p);
        match (p.starts_with("pack/"), pack_from) {
            (true, Some(src)) => src.display().to_string(),
            _ => dir.join(rel).display().to_string(),
        }
    };
    let bundle = feature::check(&zip).map_err(|b| locate(&b, &shown, in_dir))?;
    compile_scripts(&bundle.files).map_err(|b| locate(&b, &shown, in_dir))?;
    Ok(Built {
        feature_toml_changed: feature_toml != text,
        zip,
        bundle,
        feature_toml,
        skipped,
    })
}

/// The pack signature file at `sig`, read and checked against the pack
/// archive `zip` with the key it names: what `--pack-sig` puts in a bundle.
fn pack_signature_for(sig: &Path, zip: &[u8]) -> Result<Vec<u8>, Problem> {
    let shown = sig.display().to_string();
    let text =
        std::fs::read(sig).map_err(|e| Problem::new(&shown, format!("Could not read it: {e}.")))?;
    crate::sign::verify_pack_signature_own(&pack::sha256(zip), &text).map_err(|b| Problem {
        file: shown,
        message: format!("{} [{}]", b.message, b.code),
        hint: Some(
            "--pack-sig takes the pack's own signature, as `oss-pack pack sign` writes it for \
             this pack's zip."
                .into(),
        ),
    })?;
    Ok(text)
}

/// Where `build` writes by default, or inside `out` when it is a folder.
pub fn output_path(out: Option<&Path>, bundle: &Bundle) -> PathBuf {
    let name = bundle.feature.file_name();
    match out {
        Some(o) if o.is_dir() => o.join(name),
        Some(o) => o.to_path_buf(),
        None => PathBuf::from(name),
    }
}

/// The signature file's path for a bundle at `zip`: `.feature.zip` becomes
/// `.feature.sig`.
pub fn sig_path(zip: &Path) -> PathBuf {
    let s = zip.to_string_lossy();
    match s.strip_suffix(".zip") {
        Some(base) => PathBuf::from(format!("{base}.sig")),
        None => PathBuf::from(format!("{s}.sig")),
    }
}
