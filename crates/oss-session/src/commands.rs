//! [Command discovery](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/commands.md):
//! the zone's list of the commands this player may use, kept for the session,
//! and a copy kept on disk per zone so a later visit can show it before the
//! zone answers.
//!
//! The session asks for the list only when a front end needs it
//! ([`crate::Session::want_commands`]), holds one request at a time, and marks
//! the list stale on `CMD_LIST_CHANGED`. A list that does not decode is
//! dropped whole, and the session does not ask again until the zone says the
//! list changed.

use std::io;
use std::path::{Path, PathBuf};

pub use oss_proto::ext::commands::{CmdList, CommandEntry, MAX_BODY, targets};

/// The copy of one zone's command list kept on disk.
///
/// It holds the entries only, never a revision: a revision is the zone's
/// name for a list in one session, so each session starts holding none.
/// The file is a `CMD_LIST` body, so loading it applies every rule a list
/// from the zone passes.
#[derive(Debug, Clone)]
pub struct CommandCache {
    path: PathBuf,
}

impl CommandCache {
    /// A cache kept in the file `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The file it is kept in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The list last saved, or `None` when there is none or it does not
    /// decode.
    pub fn load(&self) -> Option<Vec<CommandEntry>> {
        let body = std::fs::read(&self.path).ok()?;
        if body.len() > MAX_BODY {
            return None;
        }
        match CmdList::decode(&body) {
            Ok(list) if !list.unchanged => Some(list.commands),
            Ok(_) => None,
            Err(e) => {
                log::debug!("ignored {}: {e}", self.path.display());
                None
            }
        }
    }

    /// Saves `commands`, replacing the copy kept before.
    pub fn save(&self, commands: &[CommandEntry]) -> io::Result<()> {
        let mut body = Vec::new();
        CmdList {
            revision: 1,
            unchanged: false,
            commands: commands.to_vec(),
        }
        .encode(&mut body)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, &body)?;
        std::fs::rename(&tmp, &self.path)
    }
}

/// The per-user file for the command list of `server` ("host:port"), beside
/// its maps: `<cache root>/commands/<server>.cmdlist`.
pub fn default_cache_path(server: &str) -> PathBuf {
    crate::map::cache_root()
        .join("commands")
        .join(format!("{}.cmdlist", crate::map::safe_server(server)))
}

/// What a session holds of the zone's list.
#[derive(Debug, Default)]
pub(crate) struct Held {
    /// The commands, sorted by name.
    pub list: Vec<CommandEntry>,
    /// The revision of `list` in this session; 0 for none (empty, or from the
    /// cache).
    pub revision: u32,
    /// The newest revision the zone has named, in a `CMD_LIST_CHANGED` or a
    /// `CMD_LIST`, or 0.
    pub latest: u32,
    /// A `CMD_LIST_REQ` is unanswered.
    pub asked: bool,
    /// The last answer was dropped: do not ask again until the list changes.
    pub refused: bool,
    pub cache: Option<CommandCache>,
}

impl Held {
    /// `list` is the zone's list as it is now.
    pub fn current(&self) -> bool {
        self.revision != 0 && self.latest == self.revision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> CommandEntry {
        CommandEntry {
            name: name.into(),
            targets: targets::NONE,
            summary: format!("Does {name}."),
            ..Default::default()
        }
    }

    #[test]
    fn a_saved_list_loads_and_a_bad_file_does_not() {
        let dir = std::env::temp_dir().join(format!("oss-cmdcache-{}", std::process::id()));
        let cache = CommandCache::new(dir.join("zone.cmdlist"));
        assert_eq!(cache.load(), None, "nothing saved yet");
        let list = vec![entry("find"), entry("next")];
        cache.save(&list).unwrap();
        assert_eq!(cache.load(), Some(list));
        std::fs::write(cache.path(), [1, 0, 0, 0, 0, 1, 0, 0xff]).unwrap();
        assert_eq!(cache.load(), None, "a truncated list is ignored");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_zone_has_its_own_file() {
        let a = default_cache_path("127.0.0.1:5000");
        let b = default_cache_path("127.0.0.1:5001");
        assert_ne!(a, b);
        assert!(a.ends_with("commands/127.0.0.1_5000.cmdlist"), "{a:?}");
    }
}
