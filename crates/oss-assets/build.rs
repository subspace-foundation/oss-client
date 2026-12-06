//! For the browser build only (`wasm32-unknown-unknown`, which has no files):
//! builds the repository's bundled graphics into the program, so the game can
//! draw its first frame. The game's own sounds are not built in (they would
//! about double the download); packs bring their own, and those play. Native
//! builds find the same files on disk and get nothing here.
//! The graphics live outside the crate, so this builds only inside the
//! repository, not from a published crate.

use std::{env, fs, path::PathBuf};

fn main() -> std::io::Result<()> {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let table = out.join("bundled_assets.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        return fs::write(table, "&[]\n");
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"))
        .join("../../assets/classic");
    let graphics = root.join("graphics");
    println!("cargo:rerun-if-changed={}", graphics.display());
    let mut entries = fs::read_dir(&graphics)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut assets = String::from("&[\n");
    for entry in entries {
        if entry.file_type()?.is_file() {
            let key = format!(
                "graphics/{}",
                entry.file_name().to_string_lossy().to_ascii_lowercase()
            );
            assets.push_str(&format!(
                "({key:?}, include_bytes!({:?})),\n",
                entry.path().canonicalize()?
            ));
        }
    }
    assets.push_str("]\n");
    fs::write(table, assets)
}
