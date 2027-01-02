//! What the game keeps between visits in a browser: downloaded packs, maps
//! and the settings, in the page's IndexedDB database.
//!
//! IndexedDB answers later, and the game asks now. So the page reads
//! everything the game kept before it starts the game, handing each entry in
//! with [`stored`], and the game works on that copy in memory. Each change
//! goes back to the page (`globalThis.ossStorage`, see `play.mjs`), which
//! writes it behind. If the page has no storage (a private window, a browser
//! that refuses it), nothing is handed in and nothing is written: packs and
//! maps are just downloaded again on the next visit. A page with no bridge at
//! all (the offline pack preview) keeps everything in memory for the visit,
//! and writes succeed without a word ([`crate::game::page_store`]).
//!
//! Entries are grouped into areas: `packs` (one for every zone the page
//! reaches), `maps/<zone>`, `settings` (the settings file and the Packs
//! menu's choices), `pack-data` (packs' saved data, window places and the
//! player's look overrides, by zone and pack) and `personal-packs` (the
//! player's own packs, one `.zip` an entry, which the page adds and
//! removes). The caches check every entry they read, so a damaged one is a
//! miss and is downloaded again; a damaged entry of `pack-data` is ignored
//! with a log line, as a damaged file is on the desktop, and a damaged
//! personal pack is listed in the Packs menu as failed, as on the desktop.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use oss_session::store::{BlobStore, Stored};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::game::page_store::{Page, PageStore};

/// One area of the page's storage: a copy in memory, written through to the
/// page's bridge if it has one ([`crate::game::page_store`]).
pub(crate) type WebStore = PageStore;

/// The page's storage bridge, `globalThis.ossStorage`.
#[derive(Debug)]
struct Bridge;

impl Page for Bridge {
    fn put(&self, area: &str, key: &str, bytes: &[u8], used_ms: u64) -> Result<(), String> {
        js_put(area, key, bytes, used_ms as f64).map_err(|e| {
            e.as_string()
                .or_else(|| {
                    e.dyn_ref::<js_sys::Error>()
                        .map(|e| String::from(e.message()))
                })
                .unwrap_or_else(|| "this browser is not keeping data for this page".into())
        })
    }

    fn remove(&self, area: &str, key: &str) {
        let _ = js_remove(area, key);
    }

    fn touch(&self, area: &str, key: &str, used_ms: u64) {
        let _ = js_touch(area, key, used_ms as f64);
    }
}

/// The page's bridge, if the page defines one. The game's own page
/// (`play.mjs`) does before the game starts; a page that only previews a
/// pack (`preview.html`) does not, and its areas are memory alone.
fn bridge() -> Option<Arc<dyn Page>> {
    let defined = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("ossStorage"))
        .is_ok_and(|v| v.is_object());
    defined.then(|| Arc::new(Bridge) as Arc<dyn Page>)
}

static AREAS: Mutex<BTreeMap<String, Arc<WebStore>>> = Mutex::new(BTreeMap::new());

/// The store for `area`, made empty the first time it is asked for.
pub(crate) fn area(name: &str) -> Arc<WebStore> {
    let make = || Arc::new(PageStore::new(name, bridge()));
    match AREAS.lock() {
        Ok(mut areas) => areas.entry(name.to_owned()).or_insert_with(make).clone(),
        // Poisoned: a store that keeps nothing beyond this call.
        Err(_) => make(),
    }
}

/// The pack cache: one for every zone, as on the desktop.
pub(crate) fn packs() -> Arc<WebStore> {
    area("packs")
}

/// The map cache for `server` (`host:port`).
pub(crate) fn maps(server: &str) -> Arc<WebStore> {
    area(&maps_area(server))
}

fn maps_area(server: &str) -> String {
    format!("maps/{}", oss_session::map::safe_server(server))
}

/// Packs' saved data, window places and look overrides: the player's, so
/// never evicted, as the settings are not.
pub(crate) const PACK_DATA: &str = "pack-data";

/// The store for packs' data ([`PACK_DATA`]).
pub(crate) fn pack_data() -> Arc<WebStore> {
    area(PACK_DATA)
}

/// The settings area and the settings file's name in it.
pub(crate) const SETTINGS: (&str, &str) = ("settings", "settings.toml");

/// Where the Packs menu's choices are kept: `packs.txt` in the settings
/// area, beside the settings file as on the desktop.
pub(crate) const PACK_PREFS: (&str, &str) = (SETTINGS.0, "packs.txt");

/// The player's own packs, in place of the desktop's personal-packs folder
/// ([`oss_session::personal::FOLDER`]): the player's, so never evicted, and
/// never the pack cache.
pub(crate) const PERSONAL_PACKS: &str = oss_session::personal::FOLDER;

/// The store for the player's own packs ([`PERSONAL_PACKS`]).
pub(crate) fn personal_packs() -> Arc<WebStore> {
    area(PERSONAL_PACKS)
}

/// Packs and maps unused for this long are dropped.
const MAX_AGE_MS: u64 = 60 * 24 * 60 * 60 * 1000;

/// The areas the page hands in as the game starts: the packs, the settings
/// and the maps of the zone this page plays. Other zones' maps stay in the
/// page's storage until they are used or evicted.
#[wasm_bindgen]
pub fn storage_areas() -> Vec<String> {
    let mut areas = vec![
        "packs".to_owned(),
        SETTINGS.0.to_owned(),
        PACK_DATA.to_owned(),
        PERSONAL_PACKS.to_owned(),
    ];
    if let Some(zone) = super::zone() {
        areas.push(maps_area(&zone.server));
    }
    areas
}

/// The most the page keeps of packs and maps, in bytes, all zones together:
/// 256 MiB ([`oss_session::store::BROWSER_MAX_BYTES`]), or `allowed` when the
/// browser leaves less room than that (a negative or unknown `allowed`: the
/// browser didn't say).
#[wasm_bindgen]
pub fn storage_limit(allowed: f64) -> f64 {
    let allowed = (allowed.is_finite() && allowed >= 0.0).then_some(allowed as u64);
    oss_session::store::browser_limit(allowed) as f64
}

/// What the page should drop before the game starts, given every entry it
/// keeps (`areas[i]`, `keys[i]`, `lens[i]` bytes, last used `used[i]`) and the
/// room the browser leaves for them (`allowed`, see [`storage_limit`]):
/// indexes into those lists. Anything unused for 60 days goes, then the
/// least recently used until packs and maps fit in 256 MiB, or what the
/// browser allows. The settings, packs' data and the player's own packs are
/// never dropped.
#[wasm_bindgen]
pub fn storage_evictions(
    areas: Vec<String>,
    keys: Vec<String>,
    lens: Vec<f64>,
    used: Vec<f64>,
    now_ms: f64,
    allowed: f64,
) -> Vec<u32> {
    let ms = |v: f64| {
        if v.is_finite() && v > 0.0 {
            v as u64
        } else {
            0
        }
    };
    let (mut index, mut entries) = (Vec::new(), Vec::new());
    for (i, (area, key)) in areas.iter().zip(&keys).enumerate() {
        // Never dropped: the player's own. This skip has no test yet, since
        // this module is wasm-only; oss-client#712 moves the plan into
        // native code and tests it.
        if area == SETTINGS.0 || area == PACK_DATA || area == PERSONAL_PACKS {
            continue;
        }
        index.push(i);
        entries.push(Stored {
            key: format!("{area}\n{key}"),
            len: lens.get(i).copied().map_or(0, ms),
            used_ms: used.get(i).copied().map_or(0, ms),
        });
    }
    let max_bytes = storage_limit(allowed) as u64;
    oss_session::store::evictions(&entries, ms(now_ms), max_bytes, MAX_AGE_MS)
        .into_iter()
        .filter_map(|j| u32::try_from(index[j]).ok())
        .collect()
}

/// Adds one of the player's own packs, picked on the page: `bytes` of the
/// file named `name`, kept under that name in [`PERSONAL_PACKS`] (replacing
/// one of the same name) once it passes its checks
/// ([`oss_session::personal::check_added`]). The game reads the area as its
/// personal-packs folder when it starts, and again each time the Packs menu
/// opens. Returns an empty string once it is kept, or a note when this
/// browser keeps it for this visit only; a refused pack is an error saying
/// why. Call it after the stored areas are handed in.
#[wasm_bindgen]
pub fn personal_pack_add(name: &str, bytes: &[u8]) -> Result<String, JsValue> {
    let added = oss_session::personal::add_to_store(personal_packs().as_ref(), name, bytes)
        .map_err(|e| JsValue::from_str(&e.to_string()))?;
    log::info!(
        "your pack {} {} added as {name}",
        added.pack.manifest.name,
        added.pack.manifest.version
    );
    Ok(match added.kept {
        Ok(()) => String::new(),
        Err(e) => format!("Added for this visit only: {e}."),
    })
}

/// Removes the player's pack kept as `name` ([`personal_pack_add`]).
/// Removing one that is not there does nothing.
#[wasm_bindgen]
pub fn personal_pack_remove(name: &str) {
    let _ = personal_packs().remove(name);
}

/// The names of the player's own packs kept in this browser: those the
/// game reads, in its order ([`oss_session::personal::store_names`]).
#[wasm_bindgen]
pub fn personal_pack_names() -> Vec<String> {
    oss_session::personal::store_names(personal_packs().as_ref())
}

/// Hands the game one entry the page kept: `bytes` under `key` in `area`,
/// last used `used_ms` (milliseconds since 1970). Call it for every entry
/// before [`super::start`].
#[wasm_bindgen]
pub fn stored(area: &str, key: &str, bytes: Vec<u8>, used_ms: f64) {
    // Keys came from this game, but the database is the page's: a key no
    // cache would make is left out rather than trusted.
    let plain =
        !key.is_empty() && key.len() <= 255 && !key.starts_with('.') && !key.contains(['/', '\\']);
    if !plain {
        log::warn!("ignored a stored entry with an unusable name in {area}");
        return;
    }
    let used = if used_ms.is_finite() && used_ms > 0.0 {
        used_ms as u64
    } else {
        0
    };
    self::area(area).insert(key, bytes, used);
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ossStorage, js_name = put, catch)]
    fn js_put(area: &str, key: &str, bytes: &[u8], used_ms: f64) -> Result<(), JsValue>;
    #[wasm_bindgen(js_namespace = ossStorage, js_name = remove, catch)]
    fn js_remove(area: &str, key: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(js_namespace = ossStorage, js_name = touch, catch)]
    fn js_touch(area: &str, key: &str, used_ms: f64) -> Result<(), JsValue>;
}
