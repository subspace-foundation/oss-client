// node --test web/tests/
import test from "node:test";
import assert from "node:assert/strict";
import { MAX_PACK_BYTES, PACK_ACCEPT, packsHeading, emptyLine, packRows, addPacks, addedLine } from "../personal.mjs";

// A picked file as the browser hands it over: a name, a size and its bytes.
const file = (name, bytes = [1, 2, 3], size = bytes.length) => ({
  name, size, arrayBuffer: async () => Uint8Array.from(bytes).buffer,
});

test("the picker offers zips, and the limit is the game's 4 MiB", () => {
  assert.equal(PACK_ACCEPT, ".zip");
  assert.equal(MAX_PACK_BYTES, 4194304);
});

test("the list is in the game's order: byte order of the names", () => {
  // "B.ZIP" comes before "a.zip" only in byte order, as on the desktop.
  assert.deepEqual(packRows(["a.zip", "B.ZIP", "c.zip", "Ä.zip", "b.zip"]), ["B.ZIP", "a.zip", "b.zip", "c.zip", "Ä.zip"]);
  assert.deepEqual(packRows(["", "x.zip"]), ["x.zip"]);
  assert.deepEqual(packRows(undefined), []);
});

test("the heading counts the packs, and an empty list says what adding one does", () => {
  assert.equal(packsHeading([]), "Your packs");
  assert.equal(packsHeading(["a.zip", "b.zip"]), "Your packs (2)");
  assert.match(emptyLine([]), /None yet/);
  assert.equal(emptyLine(["a.zip"]), "");
});

test("each file is added under its own name with its bytes", async () => {
  const added = [];
  const notes = await addPacks([file("Fancy Names.zip", [9, 8]), file("b.zip")], (name, bytes) => {
    added.push([name, Array.from(bytes)]);
    return "";
  });
  assert.deepEqual(added, [["Fancy Names.zip", [9, 8]], ["b.zip", [1, 2, 3]]]);
  assert.deepEqual(notes.map((n) => [n.ok, n.text]), [[true, "Added Fancy Names.zip."], [true, "Added b.zip."]]);
  assert.deepEqual(addedLine(notes), { text: "Added Fancy Names.zip. Added b.zip.", error: false });
});

test("a refused pack says why, and the others are still added", async () => {
  const added = [];
  const notes = await addPacks([file("bad.zip"), file("good.zip")], (name) => {
    if (name === "bad.zip") throw new Error("not a zip archive");
    added.push(name);
    return "";
  });
  assert.deepEqual(added, ["good.zip"]);
  assert.deepEqual(notes.map((n) => n.ok), [false, true]);
  assert.equal(notes[0].text, "bad.zip wasn't added: not a zip archive");
  assert.equal(addedLine(notes).error, true);
});

test("a file over the limit is refused without being read or added", async () => {
  let read = false;
  const big = { name: "big.zip", size: MAX_PACK_BYTES + 1, arrayBuffer: async () => { read = true; return new ArrayBuffer(0); } };
  const notes = await addPacks([big, file("edge.zip", [0], MAX_PACK_BYTES)], (name) => name === "edge.zip" ? "" : assert.fail(name));
  assert.equal(read, false);
  assert.deepEqual(notes.map((n) => [n.name, n.ok]), [["big.zip", false], ["edge.zip", true]]);
  assert.match(notes[0].text, /larger than 4 MiB/);
});

test("a pack kept for this visit only says so", async () => {
  const notes = await addPacks([file("a.zip")], () => "Added for this visit only: this browser is not keeping data for this page.");
  assert.equal(notes[0].ok, true);
  assert.equal(notes[0].text, "Added a.zip. Added for this visit only: this browser is not keeping data for this page.");
});
