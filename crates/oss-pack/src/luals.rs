//! Editor support: stubs for the Lua language server (LuaLS), so an editor
//! with a Lua extension completes and documents the pack API.
//!
//! The stubs are `---@meta` files in `crates/oss-pack/luals/`, written from
//! the extension spec's API pages (vendored beside them) and checked against
//! those pages by `tests/luals.rs`, so they cannot drift from the spec.
//! `oss-pack new` writes them into a new pack's `.luals/` folder with a
//! `.luarc.json` that points the language server at them. Both are hidden
//! files, so `pack` leaves them out of the zip.

use std::path::{Path, PathBuf};

use crate::Problem;

/// The sandbox's own globals (`timer`), for both kinds of script.
pub const SANDBOX: &str = include_str!("../luals/sandbox.lua");
/// The client pack API.
pub const CLIENT: &str = include_str!("../luals/client.lua");
/// The server module API.
pub const SERVER: &str = include_str!("../luals/server.lua");
/// The language server's settings for a pack or module folder.
pub const LUARC: &str = include_str!("../luals/luarc.json");

/// The folder, inside a pack, that holds the stubs.
pub const DIR: &str = ".luals";
/// The settings file, inside a pack.
pub const LUARC_FILE: &str = ".luarc.json";

/// Which API a folder's scripts use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A client pack.
    Client,
    /// A server module.
    Server,
}

/// The stub files for `kind`, by path inside the folder.
pub fn files(kind: Kind) -> [(&'static str, &'static str); 2] {
    match kind {
        Kind::Client => [
            (".luals/sandbox.lua", SANDBOX),
            (".luals/client.lua", CLIENT),
        ],
        Kind::Server => [
            (".luals/sandbox.lua", SANDBOX),
            (".luals/server.lua", SERVER),
        ],
    }
}

/// Writes the stubs for `kind` into `dir/.luals/` (replacing what was there,
/// so an older pack gets the current API), and `dir/.luarc.json` unless the
/// folder already has one, which is left as it is. `dir` must exist. Returns
/// the files written.
pub fn write(dir: &Path, kind: Kind) -> Result<Vec<PathBuf>, Problem> {
    if !dir.is_dir() {
        return Err(Problem::new(
            dir.display().to_string(),
            "This is not a folder.",
        ));
    }
    let stubs = dir.join(DIR);
    if stubs.is_dir() {
        // Only what this module writes: another kind's stubs would offer
        // functions this folder's scripts do not have.
        for name in ["sandbox.lua", "client.lua", "server.lua"] {
            let f = stubs.join(name);
            if f.is_file() {
                std::fs::remove_file(&f).map_err(|e| {
                    Problem::new(
                        f.display().to_string(),
                        format!("Could not replace it: {e}."),
                    )
                })?;
            }
        }
    }
    std::fs::create_dir_all(&stubs).map_err(|e| {
        Problem::new(
            stubs.display().to_string(),
            format!("Could not make it: {e}."),
        )
    })?;
    let mut written = Vec::new();
    let luarc = dir.join(LUARC_FILE);
    let settings = (!luarc.exists()).then_some((LUARC_FILE, LUARC));
    for (path, text) in files(kind).into_iter().chain(settings) {
        let to = path.split('/').fold(dir.to_path_buf(), |p, c| p.join(c));
        std::fs::write(&to, text).map_err(|e| {
            Problem::new(
                to.display().to_string(),
                format!("Could not write it: {e}."),
            )
        })?;
        written.push(to);
    }
    Ok(written)
}
