// node --test web/tests/
import test from "node:test";
import assert from "node:assert/strict";
import {
  STALL_MS, PLAYING_STATE, isPlayingState, endNote, packNote, unpackNote, stalled, stallLine,
} from "../leave.mjs";

test("the game's own history entry is recognised, and nothing else", () => {
  assert.equal(isPlayingState(PLAYING_STATE), true);
  assert.equal(isPlayingState({ ...PLAYING_STATE }), true);
  for (const s of [null, undefined, {}, { ossPlaying: "yes" }, "ossPlaying", 1]) assert.equal(isPlayingState(s), false);
});

test("a lost connection is said as an error; leaving is quiet; Back says you left", () => {
  assert.deepEqual(endNote("The connection to the zone was lost: Disconnected (Timeout)."),
    { text: "The connection to the zone was lost: Disconnected (Timeout).", error: true });
  assert.equal(endNote(null), null);
  assert.equal(endNote(""), null);
  assert.equal(endNote("   "), null);
  assert.deepEqual(endNote(null, "back"), { text: "You left the game.", error: false });
  // a reason wins over Back: the game ended first
  assert.deepEqual(endNote("Kicked", "back"), { text: "Kicked", error: true });
});

test("notes survive the reload, and an older page's plain reason still shows", () => {
  for (const n of [{ text: "You left the game.", error: false }, { text: "Lost", error: true }]) {
    assert.deepEqual(unpackNote(packNote(n)), n);
  }
  assert.equal(packNote(null), "");
  assert.equal(unpackNote(null), null);
  assert.equal(unpackNote(""), null);
  assert.equal(unpackNote(JSON.stringify({ text: "" })), null);
  assert.deepEqual(unpackNote("Disconnected (Timeout)"), { text: "Disconnected (Timeout)", error: true });
});

test("a stall is said only while playing, connected, in view, after STALL_MS", () => {
  const base = { now: 100_000, lastPacket: 100_000 - STALL_MS, playing: true, hidden: false };
  assert.equal(stalled(base), true);
  assert.equal(stalled({ ...base, lastPacket: base.now - STALL_MS + 1 }), false);
  assert.equal(stalled({ ...base, playing: false }), false);
  assert.equal(stalled({ ...base, hidden: true }), false);
  assert.equal(stalled({ ...base, lastPacket: 0 }), false, "not before the first packet");
  assert.ok(STALL_MS > 4000, "above the longest quiet gap a zone leaves");
});

test("the stall line counts whole seconds", () => {
  assert.match(stallLine(20_500, 10_000), /hasn't answered for 10 s/);
  assert.match(stallLine(10_000, 10_000), /for 0 s/);
});
