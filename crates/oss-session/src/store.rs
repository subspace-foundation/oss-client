//! Where the caches keep their bytes: a flat set of named blobs.
//!
//! The pack cache ([`crate::pack::PackCache`]) and the map cache
//! ([`crate::map::MapCache`]) read and write through [`BlobStore`] rather
//! than the file system, so a host without files (a browser) can keep them
//! elsewhere. [`FolderStore`] is the desktop's: one file per blob, exactly as
//! the caches kept them before. [`MemoryStore`] holds them in memory.
//!
//! A store does not judge what it holds. The caches check every blob they
//! read (a pack's hash, a map's CRC), and treat anything wrong or missing as a
//! miss, so a store that loses or damages a blob only costs a download.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One blob in a store, as [`BlobStore::list`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// The name it was written under.
    pub key: String,
    /// Its length in bytes.
    pub len: u64,
    /// When it was last written or [touched](BlobStore::touch), in
    /// milliseconds since 1970; 0 when the store cannot tell.
    pub used_ms: u64,
}

/// A set of blobs by name. Names come from the caches, which make them from
/// hashes or checked map names: a store may rely on them being non-empty,
/// at most 255 bytes, without `/`, `\` or a leading `.`.
///
/// Every call returns at once. A store that writes somewhere slow (a
/// browser's database) keeps its own copy and writes behind.
pub trait BlobStore: Send + Sync + fmt::Debug {
    /// The blob named `key`, if there is one.
    fn read(&self, key: &str) -> Option<Vec<u8>>;
    /// Stores `bytes` as `key`, replacing any blob of that name. A reader
    /// sees the old blob or the new one, never part of either.
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()>;
    /// Removes `key`. Removing what is not there is not an error.
    fn remove(&self, key: &str) -> io::Result<()>;
    /// Every blob held, in no particular order.
    fn list(&self) -> Vec<Stored>;
    /// Marks `key` as just used (its [`Stored::used_ms`]); nothing if it
    /// is not there or the store cannot.
    fn touch(&self, key: &str);
}

/// Milliseconds since 1970 by the wall clock (0 if it is before then).
pub fn now_ms() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The most the browser client keeps of packs and maps, all zones together:
/// room for a player's packs across zones (64 packs at the 4 MiB pack limit).
/// Raised from 64 MiB for oss-client#382.
pub const BROWSER_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// What the browser client may keep of packs and maps: [`BROWSER_MAX_BYTES`],
/// or less when the browser allows the page less. `allowed` is the room the
/// browser leaves for them (its quota for the page, less what the page uses
/// for anything else), or `None` when it doesn't say.
pub fn browser_limit(allowed: Option<u64>) -> u64 {
    allowed.map_or(BROWSER_MAX_BYTES, |a| a.min(BROWSER_MAX_BYTES))
}

/// Which of `entries` to drop so what is left stays within `max_bytes` and
/// holds nothing unused for longer than `max_age_ms`: first everything that
/// old, then the least recently used until the rest fits. Returns indexes
/// into `entries`. A store that cannot shrink on its own (a browser's) runs
/// this as it starts.
pub fn evictions(entries: &[Stored], now_ms: u64, max_bytes: u64, max_age_ms: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (&entries[a], &entries[b]);
        x.used_ms.cmp(&y.used_ms).then_with(|| x.key.cmp(&y.key))
    });
    let mut total: u64 = entries.iter().map(|e| e.len).sum();
    let mut out = Vec::new();
    for i in order {
        let e = &entries[i];
        let stale = now_ms.saturating_sub(e.used_ms) > max_age_ms;
        if stale || total > max_bytes {
            total -= e.len;
            out.push(i);
        }
    }
    out.sort_unstable();
    out
}

/// Blobs as files in one folder, named by their keys. The folder is made on
/// the first write; a missing folder is an empty store.
#[derive(Debug, Clone)]
pub struct FolderStore {
    dir: PathBuf,
}

impl FolderStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file that holds `key`.
    pub fn path(&self, key: &str) -> PathBuf {
        self.dir.join(key)
    }
}

impl BlobStore for FolderStore {
    fn read(&self, key: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(key)).ok()
    }

    /// Written to a temporary name and renamed into place.
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(key);
        let tmp = self
            .dir
            // Never reached in a browser: it has no folders to create above.
            .join(format!("{key}.tmp{}", std::process::id()));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    fn remove(&self, key: &str) -> io::Result<()> {
        match std::fs::remove_file(self.path(key)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// The folder's files (not its subfolders), with their modification
    /// times as their last use.
    fn list(&self) -> Vec<Stored> {
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let key = e.file_name().into_string().ok()?;
                let meta = e.metadata().ok().filter(|m| m.is_file())?;
                let used_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
                Some(Stored {
                    key,
                    len: meta.len(),
                    used_ms,
                })
            })
            .collect()
    }

    /// Sets the file's modification time. A read-only folder still works,
    /// in no particular order.
    fn touch(&self, key: &str) {
        let _ = std::fs::File::options()
            .append(true)
            .open(self.path(key))
            // std's clock, as std::fs wants: a file's time.
            .and_then(|f| f.set_modified(std::time::SystemTime::now()));
    }
}

/// Blobs in memory, gone when the store is dropped. A host that keeps them
/// somewhere else fills one at start ([`MemoryStore::insert`]) and copies
/// each change out.
#[derive(Debug, Default)]
pub struct MemoryStore {
    blobs: Mutex<BTreeMap<String, (Vec<u8>, u64)>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts a blob in as it was found elsewhere, with its last use.
    pub fn insert(&self, key: &str, bytes: Vec<u8>, used_ms: u64) {
        if let Ok(mut blobs) = self.blobs.lock() {
            blobs.insert(key.to_owned(), (bytes, used_ms));
        }
    }

    /// The time for a use now: the clock, but always after every use
    /// already recorded, so two uses in one millisecond keep their order.
    fn next_use(blobs: &BTreeMap<String, (Vec<u8>, u64)>) -> u64 {
        let latest = blobs.values().map(|(_, used)| *used).max().unwrap_or(0);
        now_ms().max(latest.saturating_add(1))
    }

    /// When `key` was last used, as [`list`](BlobStore::list) says.
    pub fn used_ms(&self, key: &str) -> Option<u64> {
        self.blobs.lock().ok()?.get(key).map(|(_, used)| *used)
    }
}

impl BlobStore for MemoryStore {
    fn read(&self, key: &str) -> Option<Vec<u8>> {
        self.blobs.lock().ok()?.get(key).map(|(b, _)| b.clone())
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        let mut blobs = self
            .blobs
            .lock()
            .map_err(|_| io::Error::other("store unavailable"))?;
        let used = Self::next_use(&blobs);
        blobs.insert(key.to_owned(), (bytes.to_vec(), used));
        Ok(())
    }

    fn remove(&self, key: &str) -> io::Result<()> {
        if let Ok(mut blobs) = self.blobs.lock() {
            blobs.remove(key);
        }
        Ok(())
    }

    fn list(&self) -> Vec<Stored> {
        let Ok(blobs) = self.blobs.lock() else {
            return Vec::new();
        };
        blobs
            .iter()
            .map(|(key, (bytes, used))| Stored {
                key: key.clone(),
                len: bytes.len() as u64,
                used_ms: *used,
            })
            .collect()
    }

    fn touch(&self, key: &str) {
        if let Ok(mut blobs) = self.blobs.lock() {
            let used = Self::next_use(&blobs);
            if let Some(entry) = blobs.get_mut(key) {
                entry.1 = used;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What every store must do, whatever it keeps blobs in.
    fn behaves_as_a_store(store: &dyn BlobStore) {
        assert_eq!(store.read("a"), None);
        assert!(store.list().is_empty());
        store.remove("a").expect("removing nothing is fine");
        store.write("a", b"first").unwrap();
        store.write("b", b"second!").unwrap();
        store.write("a", b"again").unwrap();
        assert_eq!(store.read("a").as_deref(), Some(&b"again"[..]));
        let mut listed = store.list();
        listed.sort_by(|x, y| x.key.cmp(&y.key));
        let keys: Vec<_> = listed.iter().map(|s| (s.key.as_str(), s.len)).collect();
        assert_eq!(keys, [("a", 5), ("b", 7)], "no temporary files left");
        store.remove("a").unwrap();
        assert_eq!(store.read("a"), None);
        assert_eq!(store.list().len(), 1);
        store.touch("gone");
        assert_eq!(store.list().len(), 1, "touching nothing makes nothing");
    }

    #[test]
    fn the_folder_store_is_a_store() {
        let dir = std::env::temp_dir().join(format!("oss-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = FolderStore::new(&dir);
        behaves_as_a_store(&store);
        // A subfolder is not a blob.
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        assert_eq!(store.list().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_memory_store_is_a_store() {
        behaves_as_a_store(&MemoryStore::new());
    }

    #[test]
    fn evictions_drop_the_stale_then_the_least_recently_used() {
        let e = |key: &str, len: u64, used_ms: u64| Stored {
            key: key.into(),
            len,
            used_ms,
        };
        let day = 86_400_000;
        let now = 100 * day;
        let entries = [
            e("new", 40, now - day),
            e("old", 10, now - 90 * day),
            e("mid", 30, now - 5 * day),
            e("recent", 30, now - 2 * day),
        ];
        // Nothing to do when all is recent and fits.
        assert!(evictions(&entries[..1], now, 100, 60 * day).is_empty());
        // Unused for 90 days goes, however much room there is.
        assert_eq!(evictions(&entries, now, 1_000, 60 * day), [1]);
        // Over the cap: after the stale one, the least recently used go first
        // until the rest fits (40 + 30 = 70 <= 75).
        assert_eq!(evictions(&entries, now, 75, 60 * day), [1, 2]);
        // A cap smaller than the newest entry drops everything.
        assert_eq!(evictions(&entries, now, 5, 60 * day), [0, 1, 2, 3]);
        // A use in the future (another clock) is simply recent.
        assert!(evictions(&[e("x", 1, now + day)], now, 10, day).is_empty());
    }

    /// The browser keeps 256 MiB of packs and maps: at the bound nothing goes,
    /// one byte over and the least recently used goes. A browser that allows
    /// less is held to what it allows, and one that says nothing gets the bound.
    #[test]
    fn the_browser_keeps_256_mib_or_what_it_allows() {
        const MIB: u64 = 1024 * 1024;
        assert_eq!(BROWSER_MAX_BYTES, 256 * MIB);
        assert_eq!(browser_limit(None), 256 * MIB);
        assert_eq!(browser_limit(Some(10 * 1024 * MIB)), 256 * MIB);
        assert_eq!(browser_limit(Some(100 * MIB)), 100 * MIB);
        assert_eq!(browser_limit(Some(0)), 0);

        let day = 86_400_000;
        let now = 10 * day;
        // 64 packs of 4 MiB, used one minute apart, oldest first: exactly 256 MiB.
        let packs: Vec<Stored> = (0..64u64)
            .map(|i| Stored {
                key: format!("pack{i:02}"),
                len: 4 * MIB,
                used_ms: now - day + i * 60_000,
            })
            .collect();
        let limit = browser_limit(None);
        assert!(
            evictions(&packs, now, limit, 60 * day).is_empty(),
            "256 MiB fits"
        );
        let mut over = packs.clone();
        over.push(Stored {
            key: "map".into(),
            len: 1,
            used_ms: now,
        });
        assert_eq!(
            evictions(&over, now, limit, 60 * day),
            [0],
            "the oldest pack goes"
        );
        // A browser that allows 100 MiB keeps the 25 most recent packs.
        let kept = 64 - evictions(&packs, now, browser_limit(Some(100 * MIB)), 60 * day).len();
        assert_eq!(kept, 25);
        // The old bound would have kept 16.
        assert_eq!(64 - evictions(&packs, now, 64 * MIB, 60 * day).len(), 16);
    }

    /// Uses in quick succession still order: a touch is always the latest.
    #[test]
    fn memory_uses_are_ordered() {
        let store = MemoryStore::new();
        store.insert("old", b"x".to_vec(), 5);
        store.insert("future", b"x".to_vec(), u64::MAX - 10);
        store.touch("old");
        assert!(store.used_ms("old") > store.used_ms("future"));
    }
}
