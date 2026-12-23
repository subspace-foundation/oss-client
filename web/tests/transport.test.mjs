// node --test web/tests/
import test from "node:test";
import assert from "node:assert/strict";
import {
  MAX_DATAGRAM, UNSAID_DATAGRAM, LEAST_DATAGRAM, LinkTooSmall, datagramLimit, parseRecord,
} from "../transport.mjs";

test("the limit is 1152, or the browser's or the gateway's own when smaller", () => {
  assert.equal(MAX_DATAGRAM, 1152);
  // Chrome after the handshake, behind a gateway that says 1152
  assert.equal(datagramLimit(1211, 1152), 1152);
  assert.equal(datagramLimit(1100, 1152), 1100);
  assert.equal(datagramLimit(1211, 1100), 1100);
  // a gateway that carries more is still asked for no more than 1152
  assert.equal(datagramLimit(1211, 1400), 1152);
  // before the handshake browsers report 1024
  assert.equal(datagramLimit(1024, 1152), 1024);
  assert.equal(datagramLimit(1100.7, 1152), 1100);
});

test("a gateway that doesn't say is taken to carry 1024, as every earlier one did", () => {
  assert.equal(datagramLimit(1211), UNSAID_DATAGRAM);
  assert.equal(datagramLimit(1211, undefined), 1024);
});

test("a browser that says nothing usable is taken to carry 1024", () => {
  for (const said of [undefined, null, NaN, 0, -5, Infinity, "1200"]) {
    assert.equal(datagramLimit(said, 1152), UNSAID_DATAGRAM, String(said));
  }
});

test("below 512 the session can't play, and says so", () => {
  assert.equal(datagramLimit(1211, LEAST_DATAGRAM), 512);
  assert.throws(() => datagramLimit(1211, 511), /only 511 bytes; the game needs 512/);
  assert.throws(() => datagramLimit(400, 1152), /only 400 bytes/);
  // a gateway limit that isn't a whole number is no limit at all
  assert.throws(() => datagramLimit(1211, NaN), /Invalid UDP endpoint/);
  assert.throws(() => datagramLimit(1211, 1100.5), /Invalid UDP endpoint/);
  // a gateway that says 0 has said it, and carries nothing
  assert.throws(() => datagramLimit(1211, 0), /only 0 bytes/);
  const zero = Uint8Array.of(127, 0, 0, 1, 0x13, 0x88, 0, 0);
  assert.equal(parseRecord(zero).gatewayLimit, 0);
  // its own error, which the page shows as it is (not as an unreachable gateway)
  assert.throws(() => datagramLimit(400, 1152), (e) => e instanceof LinkTooSmall && e.name === "LinkTooSmall");
});

test("the record is 6 bytes from an earlier gateway, 8 with the gateway's limit", () => {
  const six = Uint8Array.of(127, 0, 0, 1, 0x13, 0x88);
  assert.deepEqual(parseRecord(six), { serverIp: 0x7f000001, boundPort: 5000, gatewayLimit: 1024 });
  const eight = Uint8Array.of(127, 0, 0, 1, 0x13, 0x88, 0x04, 0x80);
  assert.deepEqual(parseRecord(eight), { serverIp: 0x7f000001, boundPort: 5000, gatewayLimit: 1152 });
  // a view into a larger buffer reads from its own start
  const buf = new Uint8Array(10);
  buf.set(eight, 2);
  assert.equal(parseRecord(buf.subarray(2)).gatewayLimit, 1152);
  assert.throws(() => parseRecord(six.subarray(0, 5)), /Incomplete UDP endpoint/);
  assert.throws(() => parseRecord(new Uint8Array(7)), /Invalid UDP endpoint/);
  assert.throws(() => parseRecord(new Uint8Array(9)), /Invalid UDP endpoint/);
});
