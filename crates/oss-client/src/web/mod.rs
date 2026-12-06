//! The browser build: what the page calls to start the game, the game's
//! datagram link over the page's WebTransport connection to the zone's
//! gateway, and the browser console as the log.
//!
//! The page (`web/` at the top of this repository) loads the wasm, calls
//! [`configure_zone`] once with the zone it was set up for, then [`start`]
//! with the player's name and password. Nothing here knows a zone of its own.

pub(crate) mod link;
mod log;
pub(crate) mod storage;

use wasm_bindgen::prelude::*;

pub(crate) use link::open_driver;

/// The zone a page set up with [`configure_zone`].
#[derive(Debug, Clone)]
struct Zone {
    /// `host:port` as the game names the zone. The gateway decides where the
    /// packets really go; this is the name the session keeps for it.
    server: String,
    /// `--security` for the connection (empty: the game's default).
    security: String,
}

static ZONE: std::sync::Mutex<Option<Zone>> = std::sync::Mutex::new(None);

fn zone() -> Option<Zone> {
    ZONE.lock().ok().and_then(|zone| zone.clone())
}

/// What the game says when a page starts it without naming its zone.
const NO_ZONE: &str = "This page hasn't set its zone: call configure_zone(server, security) first";

/// Sets up the zone the game plays on. Call it once, before [`start`].
///
/// - `server` is the zone as `host:port`. The page's gateway forwards to it;
///   the game refuses any other address (a redirect elsewhere, say), since the
///   browser cannot reach it.
/// - `security` is a `--security` word (`vie`, `opensec`, ...) or empty for
///   the game's default.
#[wasm_bindgen]
pub fn configure_zone(server: &str, security: &str) -> Result<(), JsValue> {
    let server = server.trim();
    let port_ok = server
        .rsplit_once(':')
        .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0));
    if !port_ok {
        return Err(JsValue::from_str("the zone must be written host:port"));
    }
    let zone = Zone {
        server: server.to_ascii_lowercase(),
        security: security.trim().to_ascii_lowercase(),
    };
    *ZONE
        .lock()
        .map_err(|_| JsValue::from_str("zone settings unavailable"))? = Some(zone);
    Ok(())
}

/// Whether the browser may connect to `server`: only the page's zone.
pub(crate) fn allows(server: &str) -> Result<(), String> {
    match zone() {
        None => Err(NO_ZONE.into()),
        Some(zone) if !server.trim().eq_ignore_ascii_case(&zone.server) => {
            Err("The browser reaches only the zone this page was set up for".into())
        }
        Some(_) => Ok(()),
    }
}

/// Starts the game in the page's zone (see [`configure_zone`]) as `name` with
/// `password`, in `arena` (empty for any public one). The game draws on a
/// canvas it adds to the page; it returns at once and runs from the
/// browser's event loop.
#[wasm_bindgen]
pub fn start(name: &str, password: &str, arena: &str) -> Result<(), JsValue> {
    log::install();
    let name = name.trim();
    if name.is_empty() {
        return Err(JsValue::from_str("A name is needed to start in the zone"));
    }
    let zone = zone().ok_or_else(|| JsValue::from_str(NO_ZONE))?;
    let mut args = vec![
        "--server".to_string(),
        zone.server.clone(),
        "--name".to_string(),
        name.to_string(),
        "--password".to_string(),
        password.to_string(),
    ];
    if !zone.security.is_empty() {
        args.push("--security".to_string());
        args.push(zone.security.clone());
    }
    let arena = arena.trim();
    if !arena.is_empty() {
        args.push("--arena".to_string());
        args.push(arena.to_string());
    }
    let options = crate::options(args.into_iter())
        .map_err(|error| JsValue::from_str(&error))?
        .ok_or_else(|| JsValue::from_str("the game's options are unavailable"))?;
    crate::run(options).map_err(|error| JsValue::from_str(&error))
}

/// Tells the page the game has ended (the player left, or the connection
/// was lost), with why if it ended on its own. A page without the hook
/// (`globalThis.ossGameEnded`) is fine: nothing happens.
pub(crate) fn game_ended(reason: Option<&str>) {
    let _ = js_game_ended(reason.map(str::to_owned));
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = globalThis, js_name = ossGameEnded, catch)]
    fn js_game_ended(reason: Option<String>) -> Result<(), JsValue>;
}
