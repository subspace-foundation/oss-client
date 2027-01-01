// The browser client's offline pack preview (README.md, "Pack preview"). The first zip picked
// starts the game on it; later ones are swapped in as --pack-watch would. The event buttons call
// fire(), and ossPreviewStats shows what the pack costs, once a second.
const here = (path) => new URL(path, import.meta.url);
const $ = (id) => document.getElementById(id);
const say = (text, isError = false) => { $("status").textContent = text; $("status").classList.toggle("error", isError); };

let game = null;
let started = false;

globalThis.ossPreviewStats = (json) => {
  const rows = JSON.parse(json).map((s) =>
    `${s.pack_id}: ${s.draws} draws, ${s.keyed} keyed, ${s.particles} particles, ${s.area.toFixed(2)} screens, ` +
    `${s.sounds} sounds, ${s.errors} errors, ${s.overruns} overruns${s.disabled ? `, stopped: ${s.disabled}` : ""}`);
  $("stats").textContent = rows.join("\n");
};

async function load() {
  if (!game) {
    const glue = await import(here("pkg/oss_client.js"));
    await glue.default({ module_or_path: here("pkg/oss_client_bg.wasm") });
    game = glue;
  }
  return game;
}

$("pack").addEventListener("change", async (event) => {
  const file = event.target.files?.[0];
  if (!file) return;
  try {
    const bytes = new Uint8Array(await file.arrayBuffer());
    const g = await load();
    if (!started) {
      started = true;
      g.start_preview(bytes, "solo");
    } else {
      g.reload_pack(bytes);
    }
    say(`${file.name} loaded`);
    // without scrolling the page to it (oss-client#665)
    document.querySelector("body > canvas")?.focus({ preventScroll: true });
  } catch (error) {
    say(error?.message ?? String(error), true);
  }
});

for (const button of document.querySelectorAll("[data-fire]")) {
  button.addEventListener("click", () => {
    if (!started) return say("Pick a pack first.", true);
    try {
      game.fire(button.dataset.fire, button.dataset.arg ?? "");
    } catch (error) {
      say(error?.message ?? String(error), true);
    }
  });
}
