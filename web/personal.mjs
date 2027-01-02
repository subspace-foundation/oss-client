// The player's own packs on the play page (oss-client#628): the browser's personal-packs folder.
// "Add a pack…" keeps a .zip under its own file name in the page's IndexedDB area
// "personal-packs", beside "packs" and "pack-data" and never in the pack cache; the game reads
// that area as its personal-packs folder, so the order (byte order of the names), packs sharing
// an id, the zone's grant and the Packs menu's "Your packs" are as on the desktop. The game
// checks each pack before it is kept (personal_pack_add); this file only reads the files and
// words what happened, so it runs without a browser for the tests.

/** The most a pack may be, as the game's own limit: a larger file is refused unread. */
export const MAX_PACK_BYTES = 4 * 1024 * 1024;

/** What the file picker offers. */
export const PACK_ACCEPT = ".zip";

/** The list's heading: how many packs this browser keeps. */
export function packsHeading(names) {
  return names.length ? `Your packs (${names.length})` : "Your packs";
}

/** The line under the list when it is empty, or none. */
export function emptyLine(names) {
  return names.length ? "" : "None yet. A pack you add here runs where your packs may: offline, or in a zone that allows them.";
}

// Bytes in the plain order the game uses for the names (code units, as UTF-8 order for these).
function byteOrder(a, b) {
  const x = new TextEncoder().encode(a);
  const y = new TextEncoder().encode(b);
  for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] - y[i];
  return x.length - y.length;
}

/** The names to list, in the order the game reads them. Anything that is not a name is left out. */
export function packRows(names) {
  return Array.from(names ?? [], String).filter((n) => n.length > 0).sort(byteOrder);
}

/**
 * Adds each picked file with `add(name, bytes)` (the game's personal_pack_add: it throws with why
 * a pack is refused, and returns a note when the browser keeps it for this visit only). Returns
 * one `{ name, ok, text }` a file, in the order picked; a file over MAX_PACK_BYTES is refused
 * without being read.
 */
export async function addPacks(files, add) {
  const notes = [];
  for (const file of Array.from(files ?? [])) {
    const name = String(file?.name ?? "");
    if (Number(file?.size) > MAX_PACK_BYTES) {
      notes.push({ name, ok: false, text: `${name} is larger than 4 MiB, the most a pack may be.` });
      continue;
    }
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const note = add(name, bytes);
      notes.push({ name, ok: true, text: note ? `Added ${name}. ${note}` : `Added ${name}.` });
    } catch (error) {
      notes.push({ name, ok: false, text: `${name} wasn't added: ${error?.message ?? error}` });
    }
  }
  return notes;
}

/** The status line for a batch of adds: their notes in turn, an error if any was refused. */
export function addedLine(notes) {
  return { text: notes.map((n) => n.text).join(" "), error: notes.some((n) => !n.ok) };
}
