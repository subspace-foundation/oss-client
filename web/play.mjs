// The browser page for one zone. Everything zone-specific is in config.json beside this file
// (see config.example.json): the zone, the gateway that carries the game's packets to it, and
// the page's wording. The game is pkg/ (from build.sh); transport.mjs is its WebTransport link.
import { setupProblem } from "./setup.mjs";
import { PLAYING_STATE, isPlayingState, endNote, packNote, unpackNote, stalled, stallLine } from "./leave.mjs";
import { PACK_ACCEPT, packsHeading, emptyLine, packRows, addPacks, addedLine } from "./personal.mjs";

const here = (path) => new URL(path, import.meta.url);
const $ = (id) => document.getElementById(id);
const entry = $("entry");
const form = $("login");
const button = $("start");
const label = $("start-label");
const status = $("status");

function say(text, isError = false) {
  status.textContent = text;
  status.classList.toggle("error", isError);
}

// ---- the page's settings --------------------------------------------------------------------
const config = await fetch(here("config.json"), { cache: "no-cache" })
  .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`config.json: ${r.status}`))))
  .catch((error) => { say(`This page isn't set up yet (${error.message}).`, true); throw error; });
const zoneName = String(config.name || "SubSpace");
document.title = `Play ${zoneName}`;
$("zone-name").textContent = zoneName;
if (config.blurb) $("zone-blurb").textContent = config.blurb;
const links = config.links ?? {};
const linkLine = $("links");
for (const [key, text] of [["website", `${zoneName} website`], ["register", "Make an account"], ["forgot", "Forgot your password?"]]) {
  if (!links[key]) continue;
  const a = document.createElement("a");
  a.href = links[key];
  a.textContent = text;
  a.target = "_blank";
  a.rel = "noopener";
  if (linkLine.childNodes.length) linkLine.append(" · ");
  linkLine.append(a);
}
const STORE = `oss-web.${String(config.zone ?? "").toLowerCase()}.`; // per zone, if one origin hosts several

// The exact source of this build, for the footer (build.json comes from build.sh).
const build = await fetch(here("build.json"), { cache: "no-cache" }).then((r) => (r.ok ? r.json() : {})).catch(() => ({}));
if (build.source) $("source").href = build.source;

// ---- the game's link to the zone (WebTransport to the gateway) --------------------------------
// The game calls openGateway() for each connection, and again for a fresh endpoint. Until the
// gateway has said its endpoint, boundPort is 0 and the game waits.
let connectZone = null;
globalThis.openGateway = () => {
  const queue = [];
  let link;
  let closed = false;
  const bridge = {
    serverIp: 0,
    boundPort: 0,
    maxDatagram: 0,
    error: undefined,
    receive: () => queue.shift(),
    send: (packet) => { link?.send(packet); },
    close() {
      closed = true;
      queue.length = 0;
      link?.close();
    },
  };
  const failed = (error) => {
    if (!closed) bridge.error = error?.message ?? String(error ?? "The gateway disconnected.");
  };
  const onPacket = (packet) => {
    lastPacket = performance.now();
    if (!closed && queue.length < 256) queue.push(packet);
  };
  connectZone(config.gateway, onPacket, failed, { certHash: config.certHash || undefined })
    .then((connected) => {
      if (closed) return connected.close();
      link = connected;
      bridge.serverIp = link.serverIp;
      bridge.maxDatagram = link.maxDatagram;
      bridge.boundPort = link.boundPort;
    })
    .catch((error) => failed(error?.name === "LinkTooSmall" ? error : new Error(
      `Couldn't reach the zone's gateway (${error?.message ?? error}). It may be down or full, ` +
      "or not set up to accept this page's address.")));
  return bridge;
};

// The game has ended (the player left, or the connection was lost), or the browser's Back left it:
// back to this page, with why (leave.mjs). The game has a history entry of its own while it runs, so
// Back lands here rather than on whatever page came before this one.
const LEFT_KEY = `${STORE}left`;
let lastPacket = 0;   // when the zone last sent anything (performance.now()), 0 before the first packet
let ending = false;
function endGame(note) {
  if (ending) return;
  ending = true;
  try { sessionStorage.setItem(LEFT_KEY, packNote(note)); } catch {}
  location.reload();
}
globalThis.ossGameEnded = (reason) => {
  const note = endNote(reason);
  // Drop the game's own history entry first, so Back from the page does not land on it again;
  // popstate then reloads.
  if (isPlayingState(history.state)) {
    try { sessionStorage.setItem(LEFT_KEY, packNote(note)); } catch {}
    ending = true;
    history.back();
    setTimeout(() => location.reload(), 1000); // in case popstate never comes
    return;
  }
  endGame(note);
};
addEventListener("popstate", () => {
  if (ending) { location.reload(); return; }
  if (document.body.classList.contains("playing")) endGame(endNote(null, "back"));
});

// While the zone sends nothing, say so over the game at once; the session itself waits 30 s.
const stall = document.createElement("p");
stall.id = "stall";
stall.setAttribute("role", "alert");
stall.hidden = true;
Object.assign(stall.style, {
  position: "fixed", left: "50%", top: "16px", transform: "translateX(-50%)", zIndex: "10", margin: "0",
  maxWidth: "min(90vw, 640px)", padding: "10px 16px", borderRadius: "6px", font: "600 15px/1.4 system-ui, sans-serif",
  color: "#fff", background: "rgba(170, 30, 30, 0.92)", boxShadow: "0 4px 16px rgba(0,0,0,.5)", textAlign: "center",
});
document.body.append(stall);
setInterval(() => {
  const now = performance.now();
  const on = stalled({ now, lastPacket, playing: document.body.classList.contains("playing"), hidden: document.hidden });
  if (on) stall.textContent = stallLine(now, lastPacket);
  stall.hidden = !on;
}, 1000);

// ---- what the game keeps between visits (IndexedDB) ------------------------------------------
// Downloaded packs, maps, the settings (and the Packs menu's choices), packs' own data (saved
// data, window places and look overrides: the "pack-data" area, never evicted) and the player's
// own packs (the "personal-packs" area, never evicted; see personal.mjs). The game works on a copy in memory: as it loads,
// the page hands it what this zone needs (the packs, the settings, packs' data, this zone's maps),
// and the game hands back each change, written here behind it. Two object stores, both keyed
// "area\nkey": blobs holds { area, key, bytes, used }, meta holds { area, key, len, used } so the
// page can see what it keeps without reading it. A use updates meta only, so meta's `used` is the
// one that counts. Before the hand-over the game says what to drop (unused for long, or over its
// size cap; see storage_evictions). Without storage (a private window, a browser that refuses it,
// one too slow to answer) the game still plays; it just downloads again next time.
const DB_NAME = "oss-client";
const BLOBS = "blobs";
const META = "meta";
const HAND_OVER_MS = 3000; // the most the stored data may delay Enter
let storageReady = false; // false until the database is open; writes before then are refused
const database = new Promise((resolve) => {
  try {
    const request = indexedDB.open(DB_NAME, 1);
    request.onupgradeneeded = () => {
      request.result.createObjectStore(BLOBS);
      request.result.createObjectStore(META);
    };
    request.onsuccess = () => { storageReady = true; resolve(request.result); };
    request.onerror = () => resolve(null);
    request.onblocked = () => resolve(null);
  } catch { resolve(null); }
});
const entryKey = (area, key) => `${area}\n${key}`;
const areaRange = (area) => IDBKeyRange.bound(`${area}\n`, `${area}\n\uffff`);
const asked = (request) => new Promise((resolve, reject) => {
  request.onsuccess = () => resolve(request.result);
  request.onerror = () => reject(request.error);
});
function change(what, write) {
  database.then((db) => {
    if (!db) return;
    const failed = (error) => console.warn(`Couldn't keep ${what} in this browser: ${error?.message ?? error ?? "refused"}`);
    try {
      const tx = db.transaction([BLOBS, META], "readwrite");
      write(tx.objectStore(BLOBS), tx.objectStore(META));
      // Any failed request (a full disk, the browser's quota) aborts the whole transaction, so a
      // blob and its meta are written together or not at all; the abort is reported here.
      tx.onabort = () => failed(tx.error);
    } catch (error) { failed(error); }
  });
}
globalThis.ossStorage = {
  // bytes is a view of the game's memory, so it is copied before the game moves on. Throws when
  // this page has no storage, so the game can say it isn't kept.
  put(area, key, bytes, used) {
    if (!storageReady) throw new Error("this browser is not keeping data for this page");
    const id = entryKey(area, key);
    const copy = bytes.slice();
    change(key, (blobs, meta) => {
      blobs.put({ area, key, bytes: copy, used }, id);
      meta.put({ area, key, len: copy.length, used }, id);
    });
  },
  remove(area, key) {
    const id = entryKey(area, key);
    change(key, (blobs, meta) => { blobs.delete(id); meta.delete(id); });
  },
  // A use changes only the meta record: the blob's own `used` is what it was when written, and
  // nothing reads it for ordering.
  touch(area, key, used) {
    const id = entryKey(area, key);
    change(key, (_blobs, meta) => {
      const get = meta.get(id);
      get.onsuccess = () => { if (get.result) meta.put({ ...get.result, used }, id); };
    });
  },
};
const mib = (bytes) => `${Math.floor(bytes / 1048576)} MiB`;
// The room the browser leaves for packs and maps: its quota for this page, less what the page uses
// for anything else (usage less what `kept` holds). -1 when the browser doesn't say. `kept` is what
// the game may drop: the areas it never drops (below) count as the page's other use, so the
// player's own packs and the rest leave less room for the cache rather than more.
const NEVER_DROPPED = new Set(["settings", "pack-data", "personal-packs"]);
async function storageAllowed(kept) {
  try {
    const { quota, usage } = await navigator.storage.estimate();
    if (!Number.isFinite(quota) || !Number.isFinite(usage)) return -1;
    const ours = kept.reduce((n, m) => n + (Number(m.len) || 0), 0);
    return Math.max(0, quota - Math.max(0, usage - ours));
  } catch { return -1; }
}
// Drops what the game says to, then hands it the areas it needs. Bounded by HAND_OVER_MS: storage
// that answers late is ignored for this visit (the game downloads instead).
async function handOverStorage() {
  let late = false;
  const work = (async () => {
    const db = await database;
    if (!db) return;
    const kept = (await asked(db.transaction(META, "readonly").objectStore(META).getAll())) ?? [];
    const valid = kept.filter((m) => typeof m?.area === "string" && typeof m?.key === "string");
    const allowed = await storageAllowed(valid.filter((m) => !NEVER_DROPPED.has(m.area)));
    const limit = game.storage_limit(allowed);
    if (allowed >= 0 && limit < game.storage_limit(-1)) {
      console.info(`This browser lets the page keep ${mib(limit)} of packs and maps, so the game keeps no more than that (it would keep ${mib(game.storage_limit(-1))}).`);
    }
    const drop = game.storage_evictions(
      valid.map((m) => m.area), valid.map((m) => m.key),
      Float64Array.from(valid, (m) => Number(m.len) || 0), Float64Array.from(valid, (m) => Number(m.used) || 0),
      Date.now(), allowed);
    // Past the time limit the game may already be writing what it downloaded; a plan made from
    // the meta read before that must not delete it.
    if (late) return;
    if (drop.length) {
      change(`${drop.length} old entries`, (blobs, meta) => {
        for (const i of drop) { const id = entryKey(valid[i].area, valid[i].key); blobs.delete(id); meta.delete(id); }
      });
    }
    const dropped = new Set(Array.from(drop, (i) => entryKey(valid[i].area, valid[i].key)));
    const lastUse = new Map(valid.map((m) => [entryKey(m.area, m.key), Number(m.used) || 0]));
    for (const area of game.storage_areas()) {
      const entries = (await asked(db.transaction(BLOBS, "readonly").objectStore(BLOBS).getAll(areaRange(area)))) ?? [];
      if (late) return;
      for (const e of entries) {
        if (e?.area === area && typeof e.key === "string" && e.bytes instanceof Uint8Array && !dropped.has(entryKey(area, e.key))) {
          game.stored(area, e.key, e.bytes, lastUse.get(entryKey(area, e.key)) ?? (Number(e.used) || 0));
        }
      }
    }
  })().catch((error) => console.warn(`Couldn't read what this browser kept: ${error?.message ?? error}`));
  let timer;
  const timeout = new Promise((resolve) => {
    timer = setTimeout(() => {
      late = true;
      console.warn("This browser's storage is slow to answer; downloading instead this time.");
      resolve();
    }, HAND_OVER_MS);
  });
  await Promise.race([work, timeout]);
  clearTimeout(timer);
  late = true;
}

// ---- what this browser can do ---------------------------------------------------------------
async function missingFeature() {
  if (typeof WebTransport === "undefined") {
    return "This browser can't reach the zone (it has no WebTransport). Use a recent desktop Chrome, Edge or Firefox.";
  }
  const adapter = navigator.gpu ? await navigator.gpu.requestAdapter().catch(() => null) : null;
  if (adapter) return null;
  const gl = document.createElement("canvas").getContext("webgl2");
  if (gl) return null;
  return "This browser can't draw the game: graphics acceleration (WebGPU or WebGL2) is off or unavailable.";
}

// ---- the download ---------------------------------------------------------------------------
let game = null;
let loading = null;
function progress(value) {
  button.style.setProperty("--p", `${value}%`);
  label.textContent = value < 100 ? `Loading ${value}%` : "Enter";
}
async function download() {
  const response = await fetch(here("pkg/oss_client_bg.wasm"));
  if (!response.ok || !response.body) throw new Error(`The game download failed (${response.status}).`);
  const total = build.wasmBytes ?? 0; // uncompressed: the response's own length may be compressed
  let received = 0;
  const counted = response.body.pipeThrough(new TransformStream({
    transform(chunk, controller) {
      received += chunk.length;
      if (total > 0) progress(Math.min(99, Math.floor((received / total) * 100)));
      controller.enqueue(chunk);
    },
  }));
  return WebAssembly.compileStreaming(new Response(counted, { headers: { "Content-Type": "application/wasm" } }));
}
function loadGame() {
  loading ??= (async () => {
    const [glue, transport, module] = await Promise.all([
      import(here("pkg/oss_client.js")), import(here("transport.mjs")), download(),
    ]);
    connectZone = transport.connectZone;
    await glue.default({ module_or_path: module });
    game = glue;
    game.configure_zone(String(config.zone ?? ""), String(config.security ?? ""));
    await handOverStorage();
    showPacks();
    progress(100);
  })();
  loading.catch(() => { loading = null; });
  return loading;
}

// ---- the player's own packs (personal.mjs) --------------------------------------------------
// Shown once the game is loaded and has what this browser kept: the game checks and keeps each
// pack, and reads the same area as its personal-packs folder when it starts. A build without
// these calls shows nothing.
const packs = $("packs");
const packList = $("pack-list");
const packFile = $("pack-file");
packFile.accept = PACK_ACCEPT;
function showPacks() {
  if (typeof game?.personal_pack_names !== "function") return;
  const names = packRows(game.personal_pack_names());
  $("packs-heading").textContent = packsHeading(names);
  $("packs-empty").textContent = emptyLine(names);
  packList.replaceChildren(...names.map((name) => {
    const item = document.createElement("li");
    const text = document.createElement("span");
    text.textContent = name;
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "remove";
    remove.textContent = "Remove";
    remove.setAttribute("aria-label", `Remove ${name}`);
    remove.addEventListener("click", () => {
      game.personal_pack_remove(name);
      showPacks();
      say(`Removed ${name}.`);
    });
    item.append(text, remove);
    return item;
  }));
  packs.hidden = false;
}
$("pack-add").addEventListener("click", () => packFile.click());
packFile.addEventListener("change", async () => {
  const files = Array.from(packFile.files ?? []);
  packFile.value = "";
  if (!files.length) return;
  // Enter waits for the adds, so a pack is kept before the game reads the area.
  const wasDisabled = button.disabled;
  button.disabled = true;
  try {
    await loadGame();
  } catch (error) {
    button.disabled = wasDisabled;
    say(error?.message ?? String(error), true);
    return;
  }
  const line = addedLine(await addPacks(files, (name, bytes) => game.personal_pack_add(name, bytes)));
  button.disabled = false;
  showPacks();
  say(line.text, line.error);
});

// ---- Enter ----------------------------------------------------------------------------------
const NAME_KEY = `${STORE}name`;
try { $("name").value = localStorage.getItem(NAME_KEY) ?? ""; } catch {}
$("arena").value = new URLSearchParams(location.search).get("arena") ?? config.arena ?? "";

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  const name = $("name").value.trim();
  if (!name) return;
  button.disabled = true;
  say("");
  try {
    await loadGame();
    try { localStorage.setItem(NAME_KEY, name); } catch {}
    entry.hidden = true;
    document.body.classList.add("playing");
    // The game adds its canvas to the page; give it the keyboard, without
    // scrolling the page to it (oss-client#665).
    new MutationObserver((_, observer) => {
      const canvas = document.querySelector("body > canvas");
      if (canvas) { canvas.tabIndex = 0; canvas.focus({ preventScroll: true }); observer.disconnect(); }
    }).observe(document.body, { childList: true });
    const password = $("password").value;
    $("password").value = "";
    if (!isPlayingState(history.state)) history.pushState(PLAYING_STATE, "");
    game.start(name, password, $("arena").value.trim());
  } catch (error) {
    entry.hidden = false;
    document.body.classList.remove("playing");
    if (isPlayingState(history.state)) history.back(); // the game's entry, for a game that never started
    say(error?.message ?? String(error), true);
    button.disabled = false;
  }
});

// ---- start ----------------------------------------------------------------------------------
try {
  const left = unpackNote(sessionStorage.getItem(LEFT_KEY));
  sessionStorage.removeItem(LEFT_KEY);
  if (left) say(left.text, left.error);
} catch {}
const missing = setupProblem(config) || (await missingFeature());
if (missing) {
  say(missing, true);
} else {
  button.disabled = false;
  // Get the game ready while the player types (a failure here is retried on Enter).
  setTimeout(() => loadGame().catch(() => {}), 0);
}
