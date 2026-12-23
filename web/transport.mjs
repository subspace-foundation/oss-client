// WebTransport datagrams to the zone's gateway, for the game's link (src/web/link.rs).
// The gateway sends the endpoint the login reports, and from newer gateways the largest datagram
// it carries, on its first stream (6 or 8 bytes), then carries one game datagram per WebTransport
// datagram (oss-core docs/protocol/webtransport-gateway.md).
// `certHash` (optional) is the hex SHA-256 of a short-lived self-signed gateway
// certificate (gateway.py --self-signed), for a gateway without a CA-signed one.
// The largest datagram the game asks the zone for in a browser (WEB_MAX_DATAGRAM in
// src/game/online.rs): what the test-zone gateway carries (oss-server deploy/test-zone/gateway,
// MAX_PACKET).
export const MAX_DATAGRAM = 1152;
// What a browser or gateway that doesn't say its own limit is taken to carry: what WebTransport
// browsers report before the handshake, and what every gateway carried before it said.
export const UNSAID_DATAGRAM = 1024;
// The least max_datagram the extension spec allows. Below it the game would offer none and send
// the classic 512-byte datagrams, which such a link would drop: that session can't play.
export const LEAST_DATAGRAM = 512;

// The gateway was reached, but the connection carries datagrams too small for the game.
export class LinkTooSmall extends Error {
  name = "LinkTooSmall";
}

// The largest datagram this session sends and asks the zone for: MAX_DATAGRAM, or the gateway's
// limit or the browser's own (`datagrams.maxDatagramSize`, read once the session is ready) when
// smaller. A gateway's limit is taken as it said it (0 included); only a gateway that said none
// (`undefined`, the 6-byte record) is taken to carry UNSAID_DATAGRAM. A browser that says nothing
// usable is taken to carry UNSAID_DATAGRAM too. Throws LinkTooSmall below LEAST_DATAGRAM, and
// "Invalid UDP endpoint." for a gateway limit that isn't a whole number.
export function datagramLimit(maxDatagramSize, gatewayLimit = UNSAID_DATAGRAM) {
  const browser = Number.isFinite(maxDatagramSize) && maxDatagramSize > 0 ? Math.floor(maxDatagramSize) : UNSAID_DATAGRAM;
  if (!Number.isInteger(gatewayLimit)) throw new Error("Invalid UDP endpoint.");
  const limit = Math.min(MAX_DATAGRAM, browser, gatewayLimit);
  if (limit < LEAST_DATAGRAM) {
    throw new LinkTooSmall(`This connection carries datagrams of only ${limit} bytes; the game needs ${LEAST_DATAGRAM}.`);
  }
  return limit;
}

// The gateway's first-stream record: the zone's IPv4 address and the gateway's port towards it
// (u32, u16, big-endian), and from a gateway that says it, the largest datagram it carries (u16).
export function parseRecord(bytes) {
  if (bytes.length !== 6 && bytes.length !== 8) {
    throw new Error(bytes.length < 6 ? "Incomplete UDP endpoint." : "Invalid UDP endpoint.");
  }
  const fields = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  return {
    serverIp: fields.getUint32(0),
    boundPort: fields.getUint16(4),
    gatewayLimit: bytes.length === 8 ? fields.getUint16(6) : UNSAID_DATAGRAM,
  };
}

export async function connectZone(endpoint, onDatagram, onDisconnect, { certHash } = {}) {
  if (typeof WebTransport === "undefined") {
    throw new Error("This browser does not support WebTransport.");
  }

  const options = { requireUnreliable: true };
  if (certHash) {
    const hex = String(certHash).replace(/[^0-9a-f]/gi, "");
    if (hex.length !== 64) throw new Error("certHash must be 64 hex digits (a SHA-256)");
    const value = new Uint8Array(hex.match(/../g).map((byte) => parseInt(byte, 16)));
    options.serverCertificateHashes = [{ algorithm: "sha-256", value }];
  }
  const transport = new WebTransport(endpoint, options);
  void transport.closed.catch(() => {});
  let serverIp;
  let boundPort;
  let maxDatagram;

  try {
    await transport.ready;
    const streams = transport.incomingUnidirectionalStreams.getReader();
    try {
      const { value: stream, done } = await streams.read();
      if (done) throw new Error("The gateway did not send its UDP endpoint.");
      const reader = stream.getReader();
      try {
        const bytes = new Uint8Array(8);
        let offset = 0;
        while (true) {
          const { value, done: finished } = await reader.read();
          if (finished) break;
          if (offset + value.length > bytes.length) throw new Error("Invalid UDP endpoint.");
          bytes.set(value, offset);
          offset += value.length;
        }
        const record = parseRecord(bytes.subarray(0, offset));
        serverIp = record.serverIp;
        boundPort = record.boundPort;
        // After the handshake: browsers report a smaller size before it.
        maxDatagram = datagramLimit(transport.datagrams.maxDatagramSize, record.gatewayLimit);
      } finally {
        reader.releaseLock();
      }
    } finally {
      streams.releaseLock();
    }
  } catch (error) {
    transport.close();
    throw error;
  }

  const reader = transport.datagrams.readable.getReader();
  const writer = transport.datagrams.writable.getWriter();
  let closed = false;
  let pending = 0;

  function disconnect(error) {
    if (closed) return;
    close();
    onDisconnect(error);
  }

  function close() {
    if (closed) return;
    closed = true;
    writer.releaseLock();
    transport.close();
  }

  async function receive() {
    try {
      while (!closed) {
        const { value, done } = await reader.read();
        if (done) break;
        onDatagram(value);
      }
    } catch (error) {
      disconnect(error);
      return;
    } finally {
      reader.releaseLock();
    }
    disconnect();
  }
  void receive();

  return {
    serverIp,
    boundPort,
    // The game offers the zone no larger max_datagram (src/web/link.rs).
    maxDatagram,
    // Bound the write backlog: the game's reliable layer resends what is dropped.
    send(datagram) {
      if (closed || pending >= 16) return false;
      if (datagram.byteLength === 0 || datagram.byteLength > maxDatagram) return false;
      pending++;
      void writer.write(datagram.slice()).catch(disconnect).finally(() => pending--);
      return true;
    },
    close,
  };
}
