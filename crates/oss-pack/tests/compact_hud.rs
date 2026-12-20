//! The `foundation.compact-hud` example pack (`examples/compact-hud`), a HUD
//! style (the places it names are draft H3's, the layout that hands them out
//! draft H4): the folder checks and so does the archive of it, its `[files]` is
//! current, its manifest declares the slots and the stock sheets it names, and
//! it runs offline drawing the energy bar of its own slot.
//!
//! What happens when the layout takes a slot away is checked against the
//! client API in `crates/oss-sandbox/tests/compact_hud.rs`, which can call
//! `on_hud_slot`; an offline run has no way to send it.

use std::path::{Path, PathBuf};

use oss_pack::{Script, run_offline};
use oss_sandbox::client::Player;
use toml::{Table, Value};

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/compact-hud")
}

fn manifest() -> Table {
    let dir = example();
    let text = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
    text.parse::<Table>()
        .unwrap_or_else(|e| panic!("manifest.toml: {e}"))
}

/// Every `[[hud_slot]]` of the manifest, in order.
fn slots(doc: &Table) -> Vec<&Table> {
    let Some(Value::Array(list)) = doc.get("hud_slot") else {
        panic!("the manifest has no [[hud_slot]]");
    };
    list.iter()
        .map(|s| {
            s.as_table()
                .unwrap_or_else(|| panic!("a [[hud_slot]] that is not a table"))
        })
        .collect()
}

/// One `[[hud_slot]]`, by name.
fn slot<'a>(doc: &'a Table, name: &str) -> &'a Table {
    slots(doc)
        .into_iter()
        .find(|s| s.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("no [[hud_slot]] named {name}"))
}

fn given<'a>(v: &'a Table, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The folder checks, and so does the archive `pack` makes of it, with the
/// `[files]` it carries already current.
#[test]
fn the_folder_and_the_archive_of_it_check() {
    let dir = example();
    let loose = oss_pack::validate(&dir).unwrap_or_else(|p| panic!("{p}"));
    let packed = oss_pack::pack_dir(&dir).unwrap_or_else(|p| panic!("{p}"));
    assert!(
        !packed.manifest_changed,
        "[files] does not match the folder's files; run `oss-pack pack examples/compact-hud`"
    );
    assert!(packed.skipped.is_empty(), "{:?}", packed.skipped);
    // `pack_dir` checks the archive exactly as a client checks a download.
    assert_eq!(packed.pack.manifest, loose.manifest, "folder and zip");
    assert_eq!(packed.pack.files, loose.files, "folder and zip");
    assert_eq!(
        packed.pack.content_hash, loose.content_hash,
        "folder and zip"
    );
    assert_eq!(
        packed.pack.entry.as_deref(),
        Some("scripts/main.lua"),
        "the style runs its own script"
    );
    assert_eq!(
        loose.files.keys().collect::<Vec<_>>(),
        vec!["scripts/main.lua"],
        "the style carries no image of its own"
    );
}

/// The manifest says what the pack is: a cosmetic HUD style, with every place
/// the layout offers and the two stock sheets the bar is drawn from.
#[test]
fn the_manifest_declares_the_style() {
    let doc = manifest();
    assert_eq!(
        doc.get("pack_id").and_then(Value::as_str),
        Some("foundation.compact-hud")
    );
    assert_eq!(doc.get("hud_style").and_then(Value::as_bool), Some(true));
    assert_eq!(doc.get("cosmetic").and_then(Value::as_bool), Some(true));

    let names: Vec<&str> = slots(&doc)
        .iter()
        .map(|s| s.get("name").and_then(Value::as_str).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "radar",
            "chat",
            "items",
            "weapons",
            "stat_box",
            "energy",
            "energy_bar"
        ],
        "every place the layout offers, once each"
    );

    // the radar bottom left, with the chat above it
    assert_eq!(given(slot(&doc, "radar"), "corner"), Some("bottom_left"));
    assert_eq!(given(slot(&doc, "chat"), "above"), Some("radar"));
    // items and weapons as rows along the bottom
    assert_eq!(given(slot(&doc, "items"), "corner"), Some("bottom"));
    assert_eq!(given(slot(&doc, "weapons"), "corner"), Some("bottom"));
    assert_eq!(given(slot(&doc, "weapons"), "above"), Some("items"));
    // the stat box top right, and the energy number beside it
    assert_eq!(given(slot(&doc, "stat_box"), "corner"), Some("top_right"));
    assert_eq!(given(slot(&doc, "energy"), "beside"), Some("stat_box"));
    // the energy bar, which the pack draws itself
    assert_eq!(given(slot(&doc, "energy_bar"), "draw"), Some("own"));
    for name in ["radar", "chat", "items", "weapons", "stat_box", "energy"] {
        assert_eq!(
            slot(&doc, name).get("draw"),
            None,
            "{name} is drawn by the client or by whoever holds it"
        );
    }

    // The two sheets the stock bar is drawn from, named and not carried: the
    // pack has no image of its own.
    let sheets = doc
        .get("stock_sheets")
        .and_then(Value::as_table)
        .unwrap_or_else(|| panic!("the manifest has no [stock_sheets]"));
    let mut keys: Vec<&str> = sheets.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["gradient", "hlthbar"], "the two stock sheets");
    for (name, what) in sheets {
        assert!(
            matches!(what, Value::String(s) if !s.is_empty()),
            "{name}: {what}"
        );
    }
}

/// It runs offline, and draws the energy bar of its own slot: 24 segments and
/// the number under them. A run says the first 8 drawing calls and then how
/// many are left, so the bar is 24 rects and the number is the 25th.
#[test]
fn it_runs_offline_and_draws_its_bar() {
    let dir = example();
    let pack = oss_pack::validate(&dir).unwrap_or_else(|p| panic!("{p}"));
    let script = Script {
        me: Some(Player {
            pid: Some(1),
            name: Some("Tester".into()),
            ship: Some(0),
            freq: Some(0),
            x: Some(8192.0),
            y: Some(8192.0),
            energy: Some(750),
            ..Player::default()
        }),
        arena: Some("Arena One".into()),
        duration: Some(0.2),
        ..Default::default()
    };
    let mut lines = Vec::new();
    assert!(
        run_offline(&pack, &script, |_, l| lines.push(l)),
        "{lines:?}"
    );
    let drew = lines
        .iter()
        .find(|l| l.starts_with("on_draw_hud draws rect("))
        .unwrap_or_else(|| panic!("no bar drawn: {lines:?}"));
    assert!(drew.contains("and 17 more"), "{drew}");
    assert!(!lines.iter().any(|l| l.starts_with("error:")), "{lines:?}");
}
