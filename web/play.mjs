// The browser page for one zone. Everything zone-specific is in config.json beside this file
// (see config.example.json): the zone, the gateway that carries the game's packets to it, and
// the page's wording. The game is pkg/ (from build.sh); transport.mjs is its WebTransport link.
import { setupProblem } from "./setup.mjs";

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
    if (!closed && queue.length < 256) queue.push(packet);
  };
  connectZone(config.gateway, onPacket, failed, { certHash: config.certHash || undefined })
    .then((connected) => {
      if (closed) return connected.close();
      link = connected;
      bridge.serverIp = link.serverIp;
      bridge.boundPort = link.boundPort;
    })
    .catch((error) => failed(new Error(
      `Couldn't reach the zone's gateway (${error?.message ?? error}). It may be down or full, ` +
      "or not set up to accept this page's address.")));
  return bridge;
};

// The game has ended (the player left, or the connection was lost): back to this page, with why.
const LEFT_KEY = `${STORE}left`;
globalThis.ossGameEnded = (reason) => {
  try { sessionStorage.setItem(LEFT_KEY, reason ? String(reason) : ""); } catch {}
  location.reload();
};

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
    progress(100);
  })();
  loading.catch(() => { loading = null; });
  return loading;
}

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
    // The game adds its canvas to the page; give it the keyboard.
    new MutationObserver((_, observer) => {
      const canvas = document.querySelector("body > canvas");
      if (canvas) { canvas.tabIndex = 0; canvas.focus(); observer.disconnect(); }
    }).observe(document.body, { childList: true });
    const password = $("password").value;
    $("password").value = "";
    game.start(name, password, $("arena").value.trim());
  } catch (error) {
    entry.hidden = false;
    document.body.classList.remove("playing");
    say(error?.message ?? String(error), true);
    button.disabled = false;
  }
});

// ---- start ----------------------------------------------------------------------------------
try {
  const left = sessionStorage.getItem(LEFT_KEY);
  if (left !== null) {
    sessionStorage.removeItem(LEFT_KEY);
    if (left) say(left, true);
  }
} catch {}
const missing = setupProblem(config) || (await missingFeature());
if (missing) {
  say(missing, true);
} else {
  button.disabled = false;
  // Get the game ready while the player types (a failure here is retried on Enter).
  setTimeout(() => loadGame().catch(() => {}), 0);
}
