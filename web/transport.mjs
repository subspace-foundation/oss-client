// WebTransport datagrams to the zone's gateway, for the game's link (src/web/link.rs).
// The gateway sends the endpoint the login reports (6 bytes on its first stream), then
// carries one game datagram per WebTransport datagram (oss-core docs/protocol/webtransport-gateway.md).
// `certHash` (optional) is the hex SHA-256 of a short-lived self-signed gateway
// certificate (gateway.py --self-signed), for a gateway without a CA-signed one.
// The largest datagram the gateway carries each way (oss-server deploy/test-zone/gateway,
// MAX_PACKET; WEB_MAX_DATAGRAM in src/game/online.rs).
export const MAX_DATAGRAM = 1152;
// What a browser that doesn't say its own limit is taken to carry: what WebTransport browsers
// report before the handshake, and what the gateway carried before 1152.
export const UNSAID_DATAGRAM = 1024;

// The largest datagram this session sends and asks the zone for: the gateway's limit, or the
// browser's own (`datagrams.maxDatagramSize`, read once the session is ready) when smaller.
export function datagramLimit(maxDatagramSize) {
  const said = Number.isFinite(maxDatagramSize) && maxDatagramSize > 0 ? maxDatagramSize : UNSAID_DATAGRAM;
  return Math.min(MAX_DATAGRAM, Math.floor(said));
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

  try {
    await transport.ready;
    const streams = transport.incomingUnidirectionalStreams.getReader();
    try {
      const { value: stream, done } = await streams.read();
      if (done) throw new Error("The gateway did not send its UDP endpoint.");
      const reader = stream.getReader();
      try {
        const bytes = new Uint8Array(6);
        let offset = 0;
        while (true) {
          const { value, done: finished } = await reader.read();
          if (finished) break;
          if (offset + value.length > bytes.length) throw new Error("Invalid UDP endpoint.");
          bytes.set(value, offset);
          offset += value.length;
        }
        if (offset !== bytes.length) throw new Error("Incomplete UDP endpoint.");
        const fields = new DataView(bytes.buffer);
        serverIp = fields.getUint32(0);
        boundPort = fields.getUint16(4);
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

  // After the handshake: browsers report a smaller size before it.
  const maxDatagram = datagramLimit(transport.datagrams.maxDatagramSize);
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
