//! The `foundation.compact-hud` example pack (`examples/compact-hud`), a HUD
//! style: the folder checks and so does its zip, which is the archive of
//! it; the manifest says it is a cosmetic HUD style; and its energy-bar
//! frame replaces the stock `hlthbar` sheet when it runs as a style.
//!
//! Where it puts each slot, and what it does when it loses one, is checked
//! on the HUD slots board in `crates/oss-sandbox/tests/compact_hud.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oss_session::stock_sheets::{self, Origin, Source};
use toml::{Table, Value};

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/compact-hud")
}

/// The folder checks, its `[files]` is current, and the zip next to it is
/// the archive `pack` makes of it, byte for byte.
#[test]
fn the_folder_and_its_zip_check() {
    let dir = example();
    let loose = oss_pack::validate(&dir).unwrap_or_else(|p| panic!("{p}"));
    let packed = oss_pack::pack_dir(&dir).unwrap_or_else(|p| panic!("{p}"));
    assert!(
        !packed.manifest_changed,
        "[files] does not match the folder's files; run `oss-pack pack examples/compact-hud -o examples/compact-hud.zip`"
    );
    assert!(packed.skipped.is_empty(), "{:?}", packed.skipped);
    assert_eq!(
        packed.pack.content_hash, loose.content_hash,
        "folder and zip"
    );
    assert_eq!(
        loose.entry.as_deref(),
        Some("scripts/main.lua"),
        "the style runs its own script"
    );
    let zip = std::fs::read(dir.with_extension("zip")).expect("examples/compact-hud.zip");
    assert!(
        zip == packed.zip,
        "examples/compact-hud.zip is not the archive of the folder; run `oss-pack pack examples/compact-hud -o examples/compact-hud.zip`"
    );
}

/// The manifest says what the pack is: a cosmetic HUD style.
#[test]
fn the_manifest_declares_a_cosmetic_style() {
    let text = std::fs::read_to_string(example().join("manifest.toml")).unwrap();
    let doc: Table = text
        .parse()
        .unwrap_or_else(|e| panic!("manifest.toml: {e}"));
    assert_eq!(
        doc.get("pack_id").and_then(Value::as_str),
        Some("foundation.compact-hud")
    );
    assert_eq!(doc.get("hud_style").and_then(Value::as_bool), Some(true));
    assert_eq!(doc.get("cosmetic").and_then(Value::as_bool), Some(true));
    assert_eq!(doc.get("api_version").and_then(Value::as_integer), Some(2));
}

/// A PNG's width and height, from its header.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let header = bytes.get(..24)?;
    if &header[..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR" {
        return None;
    }
    let n = |i: usize| u32::from_be_bytes(header[i..i + 4].try_into().unwrap());
    Some((n(16), n(20)))
}

/// Its own `hlthbar` replaces the stock one when it runs as the player's
/// style: a HUD sheet, the sheet's size, and in the pack, so no entry is
/// ignored.
#[test]
fn its_energy_bar_frame_replaces_the_stock_one() {
    let pack = oss_pack::validate(&example()).unwrap_or_else(|p| panic!("{p}"));
    let images: BTreeMap<String, Option<(u32, u32)>> = pack
        .files
        .iter()
        .map(|(path, bytes)| (path.clone(), png_size(bytes)))
        .collect();
    assert_eq!(
        images.get("assets/img/hlthbar.png"),
        Some(&stock_sheets::sheet_size("hlthbar")),
        "the frame is the stock sheet's size"
    );
    let style = Source {
        source: "foundation.compact-hud",
        decl: &pack.manifest.stock_sheets,
        images: &images,
    };
    let chosen = stock_sheets::resolve(&BTreeSet::new(), &[], &[], Some(&style), |_, _, _| false);
    assert!(chosen.ignored.is_empty(), "{:?}", chosen.ignored);
    assert_eq!(
        chosen.sheets.keys().collect::<Vec<_>>(),
        ["hlthbar"],
        "{chosen:?}"
    );
    let hlthbar = &chosen.sheets["hlthbar"];
    assert_eq!(hlthbar.from, Origin::Style);
    assert_eq!(hlthbar.path.as_deref(), Some("assets/img/hlthbar.png"));
}
