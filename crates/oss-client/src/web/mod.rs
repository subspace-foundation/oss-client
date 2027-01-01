//! The browser build: what the page calls to start the game, the game's
//! datagram link over the page's WebTransport connection to the zone's
//! gateway, and the browser console as the log.
//!
//! The page (`web/` at the top of this repository) loads the wasm, calls
//! [`configure_zone`] once with the zone it was set up for, then [`start`]
//! with the player's name and password. Nothing here knows a zone of its own.
//! A page that only shows a pack calls [`start_preview`] instead: offline,
//! no zone.

pub(crate) mod link;
mod log;
pub(crate) mod storage;

use wasm_bindgen::prelude::*;

pub(crate) use link::open_driver;

/// Gives the game's canvas the keyboard focus without scrolling the page
/// (oss-client#665). winit's own focus on a new window is a plain `focus()`,
/// and the canvas is then still at the end of the page's body, so the page
/// jumped to its end; the window is made inactive instead and focused here
/// with `preventScroll`. The canvas keeps winit's `tabindex`, so a click
/// still focuses it too.
pub(crate) fn focus_canvas(window: &winit::window::Window) {
    use winit::platform::web::WindowExtWebSys;
    let Some(canvas) = window.canvas() else {
        return;
    };
    let canvas: &JsValue = canvas.as_ref();
    let options = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &options,
        &JsValue::from_str("preventScroll"),
        &JsValue::TRUE,
    );
    let focus = js_sys::Reflect::get(canvas, &JsValue::from_str("focus"))
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    if let Some(focus) = focus {
        let _ = focus.call1(canvas, &options);
    }
}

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

/// Starts the game offline on a pack the page hands over, for a preview:
/// no zone, no network. `pack` is the pack's zip, checked like a downloaded
/// pack; `scene` is `"solo"` (the built-in map, the player's ship alone)
/// or `"pair"` (the same, with a second ship parked in view of the player's,
/// on its own freq, turning slowly). The game draws on a canvas it adds to
/// the page and returns at once.
///
/// While it runs, [`reload_pack`] (or [`reload_pack_quiet`]) swaps in a new
/// version of the pack, [`fire`] sends its hooks preview events, [`set_look`]
/// tries look values on it, [`try_skin`] tries its skins on the ships, and
/// about once a second the page's `globalThis.ossPreviewStats(json)`, if
/// there is one, gets what each pack cost: a JSON array of `{pack_id, draws,
/// keyed, particles, area, sounds, errors, overruns, disabled, music,
/// last_sound}`.
/// `music` counts the times it started or stopped music in that second;
/// `last_sound` is the pack path of the last sound it started (kept across
/// seconds and reloads), or `null`.
#[wasm_bindgen]
pub fn start_preview(pack: &[u8], scene: &str) -> Result<(), JsValue> {
    log::install();
    let scene = crate::preview::parse_scene(scene).map_err(|e| JsValue::from_str(&e))?;
    if scene == crate::preview::Scene::Pair {
        crate::preview::push(crate::preview::Command::Pair);
    }
    crate::preview::set_sink(preview_stats);
    crate::preview::set_look_sink(preview_look);
    crate::preview::push(crate::preview::Command::Pack(pack.to_vec()));
    let mut options = crate::options(["--sandbox".to_string()].into_iter())
        .map_err(|error| JsValue::from_str(&error))?
        .ok_or_else(|| JsValue::from_str("the game's options are unavailable"))?;
    options.preview = true;
    crate::run(options).map_err(|error| JsValue::from_str(&error))
}

/// A new version of the previewed pack (or another pack to run beside it),
/// as `--pack-watch` reloads one: if it fails its checks or its script, the
/// running version stays and the packs' console says why.
#[wasm_bindgen]
pub fn reload_pack(pack: &[u8]) {
    crate::preview::push(crate::preview::Command::Pack(pack.to_vec()));
}

/// [`reload_pack`], but a reload that succeeds puts nothing in the packs'
/// console, which the game shows over the top of the screen: for a page
/// that reloads on every edit. A failed reload still says why. A page can
/// test for it with `typeof reload_pack_quiet === "function"`.
#[wasm_bindgen]
pub fn reload_pack_quiet(pack: &[u8]) {
    crate::preview::push(crate::preview::Command::QuietPack(pack.to_vec()));
}

/// A preview event for the running packs' hooks: `kind` is `kill`,
/// `kill.mine`, `death`, `goal` (`arg` the freq), `flag_victory` (`arg`
/// `"<freq> <points>"`) or `arena` (`arg` the message's text).
#[wasm_bindgen]
pub fn fire(kind: &str, arg: &str) -> Result<(), JsValue> {
    let fired = crate::preview::parse(kind, arg).map_err(|e| JsValue::from_str(&e))?;
    crate::preview::push(crate::preview::Command::Fire(fired));
    Ok(())
}

/// Look values to try on the previewed packs, without rebuilding them:
/// `json` is an object of setting keys to values in the same text form as
/// an arena's `look.<key>` settings (`{"team_colors": "#F5D04A;#4AA8F5",
/// "banner": "neon"}`; a number as written, `true`/`false` as `1`/`0`).
/// They replace the last ones tried, and `{}` goes back to the defaults.
/// The packs take them as they take the zone's `look.` keys: `on_look`
/// hears the keys that changed, `oss.look()` returns the resolved values,
/// a variant setting switches `oss.variant_path`, and a reloaded pack keeps
/// them. A key that is not one of a pack's settings, or a value that is
/// not valid for it, is dropped as a bad zone value is, and once the next
/// frame has run the page's `globalThis.ossPreviewLook(json)`, if there is
/// one, gets a JSON array of `{pack_id, dropped}`, `dropped` the keys that
/// pack dropped. Text that is not a JSON object is an error. A page can
/// test for it with `typeof set_look === "function"`.
#[wasm_bindgen]
pub fn set_look(json: &str) -> Result<(), JsValue> {
    let values = crate::preview::parse_look(json).map_err(|e| JsValue::from_str(&e))?;
    crate::preview::push(crate::preview::Command::Look(values));
    Ok(())
}

/// Skins from the previewed pack to try on the ships, without a zone:
/// `json` is `{"me": {"ship": 0-7, "sheet": <id>}, "other": {...}}`, `sheet`
/// the `id` of one of the pack's `[[ship_sheet]]` tables (the first pack
/// [`start_preview`] was handed, and its reloads). `me` is the player's
/// ship, which changes to `ship`; `other` is the `"pair"` scene's second
/// ship, which becomes that ship. Either part may be left out, and `{}`
/// takes every skin off. They replace the last ones tried. Each is drawn as
/// a zone's skin is (spec page `ship-visual`): a sheet that is not a skin
/// for that ship, or not a usable sheet, is drawn stock. A reloaded pack
/// keeps them, drawn from its new sheets. Nothing is sent anywhere. Text
/// that is not JSON, a part that is not an object, or a part without a
/// good `ship` and `sheet`, is an error. A page can test for it with
/// `typeof try_skin === "function"`.
#[wasm_bindgen]
pub fn try_skin(json: &str) -> Result<(), JsValue> {
    let skins = crate::preview::parse_skins(json).map_err(|e| JsValue::from_str(&e))?;
    crate::preview::push(crate::preview::Command::Skins(skins));
    Ok(())
}

fn preview_stats(json: &str) {
    let _ = js_preview_stats(json.to_string());
}

fn preview_look(json: &str) {
    let _ = js_preview_look(json.to_string());
}

/// Tells the page the game has ended (the player left, or the connection
/// was lost), with why if it ended on its own. A page without the hook
/// (`globalThis.ossGameEnded`) is fine: nothing happens.
pub(crate) fn game_ended(reason: Option<&str>) {
    let _ = js_game_ended(reason.map(str::to_owned));
}

/// Tells the page how far the way into the arena has got, for a loading
/// screen of its own over the game's canvas: `stage` is `connect`, `signin`,
/// `enter`, `download`, `prompt` (the zone waits on a question) or `playing`,
/// `detail` the connecting screen's status line, and `percent` the downloads'
/// progress, 0 to 100, or -1 when there is none to give. A page without the
/// hook (`globalThis.ossLoadingStage`) is fine: nothing happens.
pub(crate) fn loading_stage(stage: &str, detail: &str, percent: i32) {
    let _ = js_loading_stage(stage.to_owned(), detail.to_owned(), percent);
}

/// Whether the browser asks for reduced motion (`prefers-reduced-motion`).
/// A browser without `matchMedia` asks for nothing.
pub(crate) fn reduced_motion() -> bool {
    js_match_media("(prefers-reduced-motion: reduce)").is_ok_and(|m| m.matches())
}

#[wasm_bindgen]
extern "C" {
    type MediaQueryList;
    #[wasm_bindgen(js_namespace = globalThis, js_name = matchMedia, catch)]
    fn js_match_media(query: &str) -> Result<MediaQueryList, JsValue>;
    #[wasm_bindgen(method, getter)]
    fn matches(this: &MediaQueryList) -> bool;
    #[wasm_bindgen(js_namespace = globalThis, js_name = ossGameEnded, catch)]
    fn js_game_ended(reason: Option<String>) -> Result<(), JsValue>;
    #[wasm_bindgen(js_namespace = globalThis, js_name = ossLoadingStage, catch)]
    fn js_loading_stage(stage: String, detail: String, percent: i32) -> Result<(), JsValue>;
    #[wasm_bindgen(js_namespace = globalThis, js_name = ossPreviewStats, catch)]
    fn js_preview_stats(json: String) -> Result<(), JsValue>;
    #[wasm_bindgen(js_namespace = globalThis, js_name = ossPreviewLook, catch)]
    fn js_preview_look(json: String) -> Result<(), JsValue>;
}
