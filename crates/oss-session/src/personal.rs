//! Personal packs (pack-format "Personal packs"): packs the player adds,
//! from a folder of their own, not ones a zone offers.
//!
//! [`scan`] reads the folder: each entry is a `.zip` or an unpacked folder,
//! entries whose names start with `.` are skipped, and the rest come back in
//! byte order of their names, each loaded and checked as a `--pack` is
//! ([`crate::pack::load_local`]). They are never downloaded from a zone and
//! never put in the pack cache.
//!
//! A browser has no folder, so it keeps the player's packs in a store of its
//! own instead, one `.zip` archive a blob: [`scan_store`] reads that store
//! as [`scan`] reads the folder, with the same names, order and checks.
//!
//! [`decide`] is the spec's `personal_packs` operation: which of them run,
//! offline or in a session under the zone's `personal_packs` grant, and why
//! each of the others is off. What a HUD style in `run` does (the player's
//! pick, `HUD_POLICY`) is the caller's.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oss_proto::ext::personal_scope;

use crate::pack::{API_VERSION, Pack, PackError, load_local, validate_archive};
use crate::store::BlobStore;

/// The folder's name, in the client's settings folder.
pub const FOLDER: &str = "personal-packs";

/// A `personal_packs` scope a zone granted (extension-packet, capability
/// `0x0A`; pack-format "Scopes").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// `0x01`: every personal pack may run.
    All,
    /// `0x02`: HUD styles only.
    HudStyle,
}

impl Scope {
    /// The scope a `CAPS_ACK`'s `personal_packs` list grants: the server
    /// grants at most one, and an id this client doesn't know grants nothing.
    pub fn granted(ids: &[u8]) -> Option<Self> {
        ids.iter().find_map(|&id| match id {
            personal_scope::ALL => Some(Self::All),
            personal_scope::HUD_STYLE => Some(Self::HudStyle),
            _ => None,
        })
    }
}

/// Why a personal pack is off, in the spec's order: the first that applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Off {
    /// In a session whose zone grants no `personal_packs` (or none yet).
    ZoneOff,
    /// The zone granted `hud_style`, and this pack isn't a HUD style.
    NotStyle,
    /// The zone runs a pack with the same `pack_id`; the zone's wins.
    ZonePack,
    /// An earlier personal pack (by entry name) has the same `pack_id`.
    Duplicate,
}

impl Off {
    /// The spec's reason word (`zone_off`, `not_style`, `zone_pack`,
    /// `duplicate`).
    pub fn word(self) -> &'static str {
        match self {
            Self::ZoneOff => "zone_off",
            Self::NotStyle => "not_style",
            Self::ZonePack => "zone_pack",
            Self::Duplicate => "duplicate",
        }
    }
}

/// One personal pack, as [`decide`] needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate<'a> {
    /// The folder entry's name (`waypoints.zip`, `big-hud`).
    pub name: &'a str,
    pub pack_id: &'a str,
    /// The manifest says `hud_style = true`.
    pub hud_style: bool,
}

/// What [`decide`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decision {
    /// The entry names of the packs that run, in byte order.
    pub run: Vec<String>,
    /// Each other pack's entry name, and why it is off.
    pub off: BTreeMap<String, Off>,
}

/// The `personal_packs` operation. `zone`: in a session (not offline).
/// `granted`: the scope the session's `CAPS_ACK` granted, if any.
/// `zone_packs`: the `pack_id`s of the zone's packs running in it.
/// `personal`: the player's packs, in any order.
///
/// Offline every pack runs, but for duplicates. In a session each is
/// checked in byte order of entry names against, in turn: no grant
/// ([`Off::ZoneOff`]), a `hud_style` grant and not a style
/// ([`Off::NotStyle`]), the zone's packs ([`Off::ZonePack`]) and every
/// earlier entry ([`Off::Duplicate`]), whether that one runs or not.
pub fn decide(
    zone: bool,
    granted: Option<Scope>,
    zone_packs: &[&str],
    personal: &[Candidate<'_>],
) -> Decision {
    let mut order: Vec<&Candidate<'_>> = personal.iter().collect();
    order.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    let zone_ids: BTreeSet<&str> = if zone {
        zone_packs.iter().copied().collect()
    } else {
        BTreeSet::new()
    };
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut out = Decision::default();
    for c in order {
        let off = if zone && granted.is_none() {
            Some(Off::ZoneOff)
        } else if zone && granted == Some(Scope::HudStyle) && !c.hud_style {
            Some(Off::NotStyle)
        } else if zone_ids.contains(c.pack_id) {
            Some(Off::ZonePack)
        } else if seen.contains(c.pack_id) {
            Some(Off::Duplicate)
        } else {
            None
        };
        seen.insert(c.pack_id);
        match off {
            Some(why) => {
                out.off.insert(c.name.to_string(), why);
            }
            None => out.run.push(c.name.to_string()),
        }
    }
    out
}

/// One entry of the folder.
#[derive(Debug)]
pub struct Entry {
    /// The entry's name in the folder.
    pub name: String,
    pub path: PathBuf,
    /// The pack, or why it failed its checks (it is then inactive, and the
    /// player is told why).
    pub pack: Result<Pack, PackError>,
}

/// The folder's entries in byte order of their names: every unpacked folder
/// and every `.zip` file (the extension in any case), loaded and checked.
/// Names starting with `.`, other files, and names that aren't UTF-8 are
/// skipped. A link to a folder or a `.zip` is listed but refused (code
/// `symlink`), never followed, as links inside a pack are. A name that starts
/// or ends with a space, or holds a control character, is listed but refused
/// (code `name`): the client keeps the player's choices by entry name, one a
/// line. A folder that is missing or can't be read has no entries.
pub fn scan(dir: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(String, PathBuf, bool)> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if name.starts_with('.') {
                return None;
            }
            let path = e.path();
            let zip = is_zip(&name);
            let link = e.file_type().ok()?.is_symlink();
            (path.is_dir() || (zip && path.is_file())).then_some((name, path, link))
        })
        .collect();
    found.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    found
        .into_iter()
        .map(|(name, path, link)| Entry {
            pack: if link {
                Err(PackError::new(
                    "symlink",
                    None,
                    format!("{name} is a symbolic link; personal packs may not be links."),
                ))
            } else if let Some(refused) = refused_name(&name) {
                Err(refused)
            } else {
                load_local(&path)
            },
            name,
            path,
        })
        .collect()
}

/// Why an entry named `name` is refused whatever it holds: a name that
/// starts or ends with a space, or holds a control character (code `name`).
/// The client keeps the player's choices by entry name, one a line.
fn refused_name(name: &str) -> Option<PackError> {
    (name.trim() != name || name.chars().any(char::is_control)).then(|| {
        PackError::new(
            "name",
            None,
            format!(
                "{name:?} starts or ends with a space or holds a control character; rename it."
            ),
        )
    })
}

/// Checks a pack the player adds to a store ([`scan_store`]) under `name`,
/// the file's own name, before it is kept: the name must be one a store
/// keeps (not empty, at most 255 bytes, no `/` or `\`, not starting with
/// `.`), end in `.zip` (in any case) and pass the name rule [`scan`]
/// applies; the archive must pass the checks a downloaded one does. Returns
/// the pack, or why it is refused (code `name`, or the archive's own).
pub fn check_added(name: &str, bytes: &[u8]) -> Result<Pack, PackError> {
    let storable = !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\']);
    if !storable || !is_zip(name) {
        return Err(PackError::new(
            "name",
            None,
            format!(
                "{name:?} can't be added: a pack is a .zip file whose name doesn't start with a dot."
            ),
        ));
    }
    if let Some(refused) = refused_name(name) {
        return Err(refused);
    }
    validate_archive(bytes, API_VERSION, oss_proto::ext::PROTO)
}

/// The names of the entries [`scan_store`] reads from `store`, in its
/// order: the `.zip` blobs not starting with `.`, in byte order. What a page
/// lists as the player's packs.
pub fn store_names(store: &dyn BlobStore) -> Vec<String> {
    let mut names: Vec<String> = store
        .list()
        .into_iter()
        .map(|s| s.key)
        .filter(|name| !name.starts_with('.') && is_zip(name))
        .collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names.dedup();
    names
}

/// A pack [`add_to_store`] took: the pack, and whether the store kept it
/// (an error when a store that writes somewhere else could not; a store
/// that keeps a copy in memory still has it for now).
#[derive(Debug)]
pub struct Added {
    pub pack: Pack,
    pub kept: std::io::Result<()>,
}

/// Adds a pack the player picked to `store` under `name`, its file's own
/// name, replacing one of that name, once it passes [`check_added`]. A
/// refused pack is not written.
pub fn add_to_store(store: &dyn BlobStore, name: &str, bytes: &[u8]) -> Result<Added, PackError> {
    let pack = check_added(name, bytes)?;
    let kept = store.write(name, bytes);
    Ok(Added { pack, kept })
}

/// Whether `name` ends in `.zip`, in any case.
fn is_zip(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("zip"))
}

/// The player's packs kept in `store` rather than a folder (a browser's),
/// as [`scan`] reads a folder: every blob whose name ends in `.zip` (in any
/// case), in byte order of the names, each checked as a downloaded archive
/// is ([`crate::pack::validate_archive`]). Names starting with `.` and
/// other blobs are skipped, and a name [`scan`] refuses is refused here too.
/// Each entry's `path` is its name under [`FOLDER`], for messages only: no
/// file is read.
pub fn scan_store(store: &dyn BlobStore) -> Vec<Entry> {
    store_names(store)
        .into_iter()
        .map(|name| Entry {
            pack: match refused_name(&name) {
                Some(refused) => Err(refused),
                None => match store.read(&name) {
                    Some(bytes) => validate_archive(&bytes, API_VERSION, oss_proto::ext::PROTO),
                    None => Err(PackError::new(
                        "io",
                        None,
                        format!("{name} could not be read."),
                    )),
                },
            },
            path: Path::new(FOLDER).join(&name),
            name,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Candidate<'static> = Candidate {
        name: "a",
        pack_id: "player.a",
        hud_style: false,
    };

    #[test]
    fn granted_scope_reads_the_first_known_id() {
        assert_eq!(Scope::granted(&[]), None);
        assert_eq!(Scope::granted(&[0x01]), Some(Scope::All));
        assert_eq!(Scope::granted(&[0x02]), Some(Scope::HudStyle));
        assert_eq!(
            Scope::granted(&[0x7F]),
            None,
            "an id this client doesn't know"
        );
        assert_eq!(
            Scope::granted(&[0x7F, 0x02]),
            Some(Scope::HudStyle),
            "the first id it knows"
        );
    }

    #[test]
    fn offline_ignores_zone_packs_and_any_grant() {
        let d = decide(false, None, &["player.a"], &[A]);
        assert_eq!(d.run, vec!["a"]);
        let d = decide(false, Some(Scope::HudStyle), &[], &[A]);
        assert_eq!(d.run, vec!["a"], "offline there is no session to scope");
    }

    #[test]
    fn scan_reads_folders_and_zips_in_byte_order_and_skips_the_rest() {
        let dir = std::env::temp_dir().join(format!("oss-personal-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        // A valid folder pack and a valid zip pack. "B.ZIP" sorts before
        // "a-folder" only in byte order (B is 0x42, a is 0x61).
        let folder = dir.join("a-folder");
        std::fs::create_dir_all(folder.join("scripts")).unwrap();
        for f in ["manifest.toml", "scripts/main.lua"] {
            std::fs::copy(examples.join("arena-clock").join(f), folder.join(f)).unwrap();
        }
        std::fs::copy(examples.join("name-fx.zip"), dir.join("B.ZIP")).unwrap();
        std::fs::create_dir_all(dir.join("c-empty")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        std::fs::write(dir.join("D.zip"), b"not a zip").unwrap();
        std::fs::write(dir.join("notes.txt"), b"skipped").unwrap();
        std::fs::write(dir.join(".DS_Store"), b"skipped").unwrap();
        let entries = scan(&dir);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["B.ZIP", "D.zip", "a-folder", "c-empty"]);
        let ok: Vec<bool> = entries.iter().map(|e| e.pack.is_ok()).collect();
        assert_eq!(ok, vec![true, false, true, false], "{entries:?}");
        assert_eq!(
            entries[0].pack.as_ref().unwrap().manifest.pack_id,
            "foundation.name-fx"
        );
        assert_eq!(
            entries[2].pack.as_ref().unwrap().manifest.pack_id,
            "example.arena-clock"
        );
        assert!(scan(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #628: a store (the browser's) is read as the folder is: `.zip`
    /// blobs in byte order of their names, each checked as an archive;
    /// names starting with `.` and other blobs skipped; a damaged or
    /// oversized archive, or a name with a space at either end, listed but
    /// refused.
    #[test]
    fn scan_store_reads_zips_in_byte_order_and_skips_the_rest() {
        use crate::store::MemoryStore;
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let zip = std::fs::read(examples.join("name-fx.zip")).unwrap();
        let store = MemoryStore::new();
        // "B.ZIP" sorts before "a.zip" only in byte order (B is 0x42).
        for (name, bytes) in [
            ("a.zip", zip.clone()),
            ("B.ZIP", zip.clone()),
            ("D.zip", b"not a zip".to_vec()),
            ("e-big.zip", vec![0; crate::pack::MAX_ARCHIVE + 1]),
            (" lead.zip", zip.clone()),
            ("in side.zip", zip.clone()),
            (".hidden.zip", zip.clone()),
            ("notes.txt", b"skipped".to_vec()),
            ("folder", b"skipped".to_vec()),
        ] {
            store.insert(name, bytes, 1);
        }
        let entries = scan_store(&store);
        let got: Vec<(&str, Option<&str>)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.pack.as_ref().err().map(|e| e.code)))
            .collect();
        assert_eq!(
            got,
            vec![
                (" lead.zip", Some("name")),
                ("B.ZIP", None),
                ("D.zip", Some("not_zip")),
                ("a.zip", None),
                ("e-big.zip", Some("too_large")),
                ("in side.zip", None),
            ]
        );
        assert_eq!(
            entries[1].pack.as_ref().unwrap().manifest.pack_id,
            "foundation.name-fx"
        );
        assert_eq!(entries[1].path, Path::new(FOLDER).join("B.ZIP"));
        assert!(scan_store(&MemoryStore::new()).is_empty());
    }

    /// #628: a pack is added to the store under its name once it passes its
    /// checks, replacing one of the same name; a refused one is not
    /// written; a store that can't keep it says so and the pack is still
    /// taken; the names listed are those the scan reads, in its order.
    #[test]
    fn add_to_store_keeps_a_checked_pack_and_lists_what_the_scan_reads() {
        use crate::store::{MemoryStore, Stored};
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let zip = std::fs::read(examples.join("name-fx.zip")).unwrap();
        let clock = std::fs::read(examples.join("arena-clock.zip")).unwrap();
        let store = MemoryStore::new();
        let added = add_to_store(&store, "b.zip", &zip).unwrap();
        assert_eq!(added.pack.manifest.pack_id, "foundation.name-fx");
        assert!(added.kept.is_ok());
        assert_eq!(store.read("b.zip").as_deref(), Some(zip.as_slice()));
        // The same name again replaces it.
        add_to_store(&store, "b.zip", &clock).unwrap();
        assert_eq!(store.read("b.zip").as_deref(), Some(clock.as_slice()));
        add_to_store(&store, "A.ZIP", &zip).unwrap();
        // Refused: nothing is written.
        assert_eq!(
            add_to_store(&store, "c.zip", b"nope").unwrap_err().code,
            "not_zip"
        );
        assert_eq!(
            add_to_store(&store, "c.txt", &zip).unwrap_err().code,
            "name"
        );
        assert!(store.read("c.zip").is_none() && store.read("c.txt").is_none());
        // Only what the scan reads is listed, in its order.
        store.insert("notes.txt", b"x".to_vec(), 1);
        store.insert(".hidden.zip", zip.clone(), 1);
        assert_eq!(store_names(&store), vec!["A.ZIP", "b.zip"]);
        let scanned: Vec<String> = scan_store(&store).into_iter().map(|e| e.name).collect();
        assert_eq!(scanned, store_names(&store));

        /// A store whose writes somewhere else are refused.
        #[derive(Debug)]
        struct Refusing;
        impl BlobStore for Refusing {
            fn read(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
            fn write(&self, _: &str, _: &[u8]) -> std::io::Result<()> {
                Err(std::io::Error::other("full"))
            }
            fn remove(&self, _: &str) -> std::io::Result<()> {
                Ok(())
            }
            fn list(&self) -> Vec<Stored> {
                Vec::new()
            }
            fn touch(&self, _: &str) {}
        }
        let added = add_to_store(&Refusing, "b.zip", &zip).unwrap();
        assert_eq!(added.kept.unwrap_err().to_string(), "full");
    }

    /// #628: a pack added to the store is checked first, by its name and as
    /// an archive.
    #[test]
    fn check_added_takes_a_good_zip_and_refuses_the_rest() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let zip = std::fs::read(examples.join("name-fx.zip")).unwrap();
        let pack = check_added("Fancy Names.ZIP", &zip).unwrap();
        assert_eq!(pack.manifest.pack_id, "foundation.name-fx");
        let code = |name: &str, bytes: &[u8]| check_added(name, bytes).unwrap_err().code;
        for name in ["", ".hidden.zip", "a/b.zip", "a\\b.zip", "pack.tar", "pack"] {
            assert_eq!(code(name, &zip), "name", "{name:?}");
        }
        assert_eq!(
            code(&format!("{}.zip", "x".repeat(252)), &zip),
            "name",
            "256 bytes"
        );
        assert!(
            check_added(&format!("{}.zip", "x".repeat(251)), &zip).is_ok(),
            "255 bytes"
        );
        assert_eq!(code(" lead.zip", &zip), "name");
        assert_eq!(code("bad.zip", b"not a zip"), "not_zip");
        assert_eq!(
            code("big.zip", &vec![0; crate::pack::MAX_ARCHIVE + 1]),
            "too_large"
        );
    }

    /// A link to a folder or a zip is listed, refused, and never followed.
    #[cfg(unix)]
    #[test]
    fn scan_refuses_links_to_packs() {
        let dir = std::env::temp_dir().join(format!("oss-personal-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("a-pack")).unwrap();
        std::fs::write(elsewhere.join("b.zip"), b"x").unwrap();
        let folder = dir.join("personal-packs");
        std::fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("a-pack"), folder.join("linked")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("b.zip"), folder.join("linked.zip")).unwrap();
        let entries = scan(&folder);
        let got: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.pack.as_ref().unwrap_err().code))
            .collect();
        assert_eq!(got, vec![("linked", "symlink"), ("linked.zip", "symlink")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A name with a space at either end is refused: the player's choice for
    /// it couldn't be kept by name. A space inside a name is fine. Unix only:
    /// Windows won't make a name that ends in a space.
    #[cfg(unix)]
    #[test]
    fn scan_refuses_names_with_a_space_at_either_end() {
        let dir = std::env::temp_dir().join(format!("oss-personal-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for name in [" lead", "trail ", "in side"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        let entries = scan(&dir);
        let got: Vec<(&str, Option<&str>)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.pack.as_ref().err().map(|e| e.code)))
            .collect();
        // "in side" is an empty folder, so it fails its own checks, not this.
        assert_eq!(
            got,
            vec![
                (" lead", Some("name")),
                ("in side", Some("missing_manifest")),
                ("trail ", Some("name")),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
