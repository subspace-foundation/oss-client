//! Personal packs (pack-format "Personal packs"): packs the player adds,
//! from a folder of their own, not ones a zone offers.
//!
//! [`scan`] reads the folder: each entry is a `.zip` or an unpacked folder,
//! entries whose names start with `.` are skipped, and the rest come back in
//! byte order of their names, each loaded and checked as a `--pack` is
//! ([`crate::pack::load_local`]). They are never downloaded from a zone and
//! never put in the pack cache.
//!
//! [`decide`] is the spec's `personal_packs` operation: which of them run,
//! offline or in a session under the zone's `personal_packs` grant, and why
//! each of the others is off. What a HUD style in `run` does (the player's
//! pick, `HUD_POLICY`) is the caller's.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oss_proto::ext::personal_scope;

use crate::pack::{Pack, PackError, load_local};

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
            let zip = Path::new(&name)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("zip"));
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
            } else if name.trim() != name || name.chars().any(char::is_control) {
                Err(PackError::new(
                    "name",
                    None,
                    format!(
                        "{name:?} starts or ends with a space or holds a control character; \
                         rename it."
                    ),
                ))
            } else {
                load_local(&path)
            },
            name,
            path,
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
