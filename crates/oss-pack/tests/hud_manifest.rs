//! `oss-pack validate` and `oss-pack pack` show a manifest's
//! `[[hud_slot]]` and `[[hud_panel]]` (pack-format 0.13.0): what applies,
//! and a warning for each entry the client skips, without failing.

use std::path::Path;
use std::process::Output;

const MANIFEST: &str = "pack_id = \"example.hud-art\"\n\
version = \"1.0.0\"\n\
api_version = 2\n\
name = \"HUD Art\"\n\
description = \"Moves the radar and adds a panel, with no script.\"\n\
cosmetic = true\n\
\n\
[[hud_slot]]\n\
name = \"radar\"\n\
place = { anchor = \"tl\", dx = 4, dy = 40 }\n\
\n\
[[hud_slot]]\n\
name = \"minimap\"\n\
\n\
[[hud_panel]]\n\
name = \"score\"\n\
w = 160\n\
h = 24\n\
place = { anchor = \"tc\", dy = 32 }\n\
frame = \"box\"\n";

fn oss_pack(dir: &Path, args: &[&str]) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_oss-pack"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{o:?}");
    String::from_utf8(o.stdout.clone()).unwrap()
}

const WARNING: &str = "warning: hud_slot.2.name: hud_slot 2 name \"minimap\" is not a HUD slot. [hud_slot_unknown] The pack stays valid; the client skips this entry.";

#[test]
fn validate_and_pack_show_the_hud_entries_and_what_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("hud-art");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), MANIFEST).unwrap();

    let out = stdout(&oss_pack(tmp.path(), &["validate", "hud-art"]));
    assert!(out.contains("valid pack example.hud-art"), "{out}");
    assert!(out.contains("  HUD slots: radar\n"), "{out}");
    assert!(out.contains("  HUD panels: score\n"), "{out}");
    assert!(out.contains(WARNING), "{out}");

    let out = stdout(&oss_pack(
        tmp.path(),
        &["pack", "hud-art", "-o", "hud-art.zip"],
    ));
    assert!(out.contains(WARNING), "{out}");
    let out = stdout(&oss_pack(tmp.path(), &["validate", "hud-art.zip"]));
    assert!(out.contains("  HUD slots: radar\n"), "the zip: {out}");
}

/// A pack without the tables says nothing of them.
#[test]
fn a_pack_without_hud_tables_says_nothing_of_them() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plain");
    std::fs::create_dir(&dir).unwrap();
    let plain = MANIFEST.split("\n[[hud_slot]]").next().unwrap();
    std::fs::write(dir.join("manifest.toml"), format!("{plain}\n")).unwrap();
    let out = stdout(&oss_pack(tmp.path(), &["validate", "plain"]));
    assert!(
        !out.contains("HUD slots") && !out.contains("HUD panels") && !out.contains("hud_"),
        "{out}"
    );
}
