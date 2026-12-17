// node --test web/tests/
import test from "node:test";
import assert from "node:assert/strict";
import { MAX_DATAGRAM, UNSAID_DATAGRAM, datagramLimit } from "../transport.mjs";

test("the limit is the gateway's, or the browser's own when smaller", () => {
  assert.equal(MAX_DATAGRAM, 1152);
  // Chrome after the handshake
  assert.equal(datagramLimit(1211), 1152);
  assert.equal(datagramLimit(1100), 1100);
  // before the handshake browsers report 1024
  assert.equal(datagramLimit(1024), 1024);
  assert.equal(datagramLimit(1100.7), 1100);
});

test("a browser that says nothing usable is taken to carry 1024", () => {
  for (const said of [undefined, null, NaN, 0, -5, Infinity, "1200"]) {
    assert.equal(datagramLimit(said), UNSAID_DATAGRAM, String(said));
  }
});
