// How a browser game ends and returns to its page (play.mjs uses these; leave.test.mjs tests them).
// - The game ends on its own (the player left, or the connection was lost): the page reloads and
//   shows why. A lost connection is an error; leaving is not.
// - The browser's Back while playing ends the game and lands on this same page: the game has a
//   history entry of its own (pushed when it starts), so Back never leaves the site with the game
//   still running behind it.
// - While the zone sends nothing for STALL_MS, the page says so over the game at once, long before
//   the session's own 30 s timeout ends it.

/** No packet from the zone for this long while playing: the page says the zone has stopped answering.
 *  A zone sends several packets a second to a pilot in an arena, and a quiet arena still gets a few
 *  every 4 s at most, so 8 s of silence is a real stall. */
export const STALL_MS = 8000;

/** The history state of the game's own entry. */
export const PLAYING_STATE = Object.freeze({ ossPlaying: true });

/** Whether a history state is the game's own entry. */
export function isPlayingState(state) {
  return !!(state && typeof state === "object" && state.ossPlaying === true);
}

/** What to keep for the page to show after the reload: `{ text, error }`, or null for nothing.
 *  `reason` is the game's (ossGameEnded: null when the player left), `how` is "ended" (the game
 *  ended itself) or "back" (the browser's Back). */
export function endNote(reason, how = "ended") {
  const text = reason == null ? "" : String(reason).trim();
  if (text) return { text, error: true };
  if (how === "back") return { text: "You left the game.", error: false };
  return null;
}

/** The note as kept in sessionStorage, and read back (anything unreadable is nothing). */
export function packNote(note) {
  return note ? JSON.stringify({ text: String(note.text), error: !!note.error }) : "";
}
export function unpackNote(raw) {
  if (raw == null || raw === "") return null;
  try {
    const n = JSON.parse(raw);
    if (n && typeof n.text === "string" && n.text) return { text: n.text, error: !!n.error };
  } catch {
    // an older page kept the reason itself
    return { text: String(raw), error: true };
  }
  return null;
}

/** Whether the page should say the zone has stopped answering: playing, connected (a packet came
 *  once), the page in view (a hidden tab's timers and packets are held back), and nothing for STALL_MS. */
export function stalled({ now, lastPacket, playing, hidden }) {
  if (!playing || hidden || !lastPacket) return false;
  return now - lastPacket >= STALL_MS;
}

/** The line shown over the game while it is stalled, counting the seconds. */
export function stallLine(now, lastPacket) {
  const s = Math.max(0, Math.floor((now - lastPacket) / 1000));
  return `The zone hasn't answered for ${s} s. Waiting for it… If it doesn't come back, the game ends and you return here.`;
}
