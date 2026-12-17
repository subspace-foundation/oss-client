//! One area of what a web page keeps for the game between visits: a copy in
//! memory that the game reads and writes now, written through to the page.
//!
//! The page is [`Page`]: in a browser, the page's storage bridge
//! (`globalThis.ossStorage`, see `web/play.mjs` and `web::storage`). A page
//! with no bridge (the offline pack preview, or any page that embeds the
//! game without handing storage over) keeps nothing past the visit, so the
//! area is then memory alone: writes succeed and nothing is logged for
//! them, as on a desktop run with no data folder. A bridge that refuses a
//! write (a private window, a full disk) is a failure the game reports.
//!
//! Here rather than in `web` so the rules are tested natively.

use std::io;
use std::sync::Arc;

use oss_session::store::{BlobStore, MemoryStore, Stored};

/// What the page keeps for the next visit, entry by entry.
pub(crate) trait Page: Send + Sync + std::fmt::Debug {
    /// Keeps `bytes` under `key` in `area`, last used `used_ms`; an error
    /// says why the page could not.
    fn put(&self, area: &str, key: &str, bytes: &[u8], used_ms: u64) -> Result<(), String>;
    fn remove(&self, area: &str, key: &str);
    fn touch(&self, area: &str, key: &str, used_ms: u64);
}

/// One area: a copy in memory, written through to the page if there is one.
#[derive(Debug)]
pub(crate) struct PageStore {
    area: String,
    copy: MemoryStore,
    page: Option<Arc<dyn Page>>,
}

impl PageStore {
    /// An empty area named `area`, kept by `page` (`None`: memory alone).
    pub(crate) fn new(area: &str, page: Option<Arc<dyn Page>>) -> Self {
        Self {
            area: area.to_owned(),
            copy: MemoryStore::new(),
            page,
        }
    }

    /// Hands in an entry the page kept from an earlier visit.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn insert(&self, key: &str, bytes: Vec<u8>, used_ms: u64) {
        self.copy.insert(key, bytes, used_ms);
    }
}

impl BlobStore for PageStore {
    fn read(&self, key: &str) -> Option<Vec<u8>> {
        self.copy.read(key)
    }

    /// Kept in memory for this visit either way; an error says the page
    /// could not take it to keep for the next one. With no page there is
    /// nothing to keep it for, and no error.
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.copy.write(key, bytes)?;
        let Some(page) = &self.page else {
            return Ok(());
        };
        let used = self.copy.used_ms(key).unwrap_or(0);
        page.put(&self.area, key, bytes, used)
            .map_err(io::Error::other)
    }

    fn remove(&self, key: &str) -> io::Result<()> {
        self.copy.remove(key)?;
        if let Some(page) = &self.page {
            page.remove(&self.area, key);
        }
        Ok(())
    }

    fn list(&self) -> Vec<Stored> {
        self.copy.list()
    }

    fn touch(&self, key: &str) {
        self.copy.touch(key);
        if let (Some(page), Some(used)) = (&self.page, self.copy.used_ms(key)) {
            page.touch(&self.area, key, used);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use oss_session::look::Toml;

    use super::*;
    use crate::game::packs::Packs;

    /// A page that keeps what it is given, or refuses every write.
    #[derive(Debug, Default)]
    struct FakePage {
        refuse: bool,
        kept: Mutex<Vec<(String, String, Vec<u8>)>>,
    }

    impl Page for FakePage {
        fn put(&self, area: &str, key: &str, bytes: &[u8], _used: u64) -> Result<(), String> {
            if self.refuse {
                return Err("this browser is not keeping data for this page".into());
            }
            self.kept
                .lock()
                .unwrap()
                .push((area.into(), key.into(), bytes.to_vec()));
            Ok(())
        }
        fn remove(&self, _area: &str, key: &str) {
            self.kept.lock().unwrap().retain(|(_, k, _)| k != key);
        }
        fn touch(&self, _area: &str, _key: &str, _used: u64) {}
    }

    /// #490: with no page (the offline preview), a write succeeds, so the
    /// game logs nothing, and is read back for the rest of the visit.
    #[test]
    fn with_no_page_writes_succeed_and_read_back() {
        let store = PageStore::new("pack-data", None);
        store.write("k", b"one").unwrap();
        assert_eq!(store.read("k").as_deref(), Some(&b"one"[..]));
        store.remove("k").unwrap();
        assert_eq!(store.read("k"), None);
    }

    /// A page that keeps data gets each write; one that refuses is an error
    /// the game reports, and the visit still reads the value back.
    #[test]
    fn a_page_keeps_writes_and_a_refusal_is_an_error() {
        let page = Arc::new(FakePage::default());
        let store = PageStore::new("pack-data", Some(page.clone()));
        store.write("k", b"one").unwrap();
        assert_eq!(
            *page.kept.lock().unwrap(),
            [("pack-data".to_string(), "k".to_string(), b"one".to_vec())]
        );
        store.remove("k").unwrap();
        assert!(page.kept.lock().unwrap().is_empty());

        let refusing = PageStore::new(
            "pack-data",
            Some(Arc::new(FakePage {
                refuse: true,
                ..FakePage::default()
            })),
        );
        let e = refusing.write("k", b"two").unwrap_err();
        assert!(e.to_string().contains("not keeping"), "{e}");
        assert_eq!(refusing.read("k").as_deref(), Some(&b"two"[..]));
    }

    /// #490: in preview mode (no page), a look override the Look page sets
    /// is kept and read back for the visit, as the Packs menu reads it.
    #[test]
    fn preview_mode_keeps_a_look_override_for_the_visit() {
        let store = Arc::new(PageStore::new("pack-data", None));
        let mut packs = Packs::default();
        packs.set_data_store(store.clone());
        packs.set_zone(None);
        packs.set_look_override("example.hud", "arrows", Some(Toml::Bool(false)));
        assert_eq!(
            packs.look_overrides("example.hud").0.get("arrows"),
            Some(&Toml::Bool(false))
        );
        assert!(
            store.list().iter().any(|s| s.key.ends_with(".look")),
            "{:?}",
            store.list()
        );

        // Another reader of the same store (the Packs menu after the pack
        // restarts) sees it too.
        let mut again = Packs::default();
        again.set_data_store(store);
        again.set_zone(None);
        assert_eq!(
            again.look_overrides("example.hud").0.get("arrows"),
            Some(&Toml::Bool(false))
        );
    }
}
