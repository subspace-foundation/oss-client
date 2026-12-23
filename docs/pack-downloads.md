# How long a pack takes to download

Measured with `scripts/pack-download-e2e.sh` on 11 December 2026, on one Mac (Apple silicon).
The setup:
- oss-client at this branch and oss-server 69fedc2, with oss-core 579d6eb;
- everything on 127.0.0.1, behind `scripts/latency-proxy.py`, which adds half the round trip each way, with no jitter and no loss.

Each run is one `oss-bot` with an empty pack cache, logging in to a zone that offers one pack. The time is what the session logs: from `PACK_WANT` to the archive downloaded, hashed and checked. So the zone sends one transfer and nothing else, and no pack waits behind another.

The packs are random text in `oss-pack`'s blank template, so they barely compress further: 1 MiB, 2.5 MiB, and 4 MiB less 8 KiB (the limit is 4 MiB).

## Results

Seconds from `PACK_WANT` to the checked archive:

| Datagrams the zone sends | Round trip | 1 MiB | 2.5 MiB | 4 MiB |
|---|---|---|---|---|
| **Desktop**: `max_datagram` granted, 1200 B, 64 in flight | 40 ms | 0.8 | 2.0 | 3.2 |
| | 100 ms | 1.7 | 4.4 | 7.1 |
| | 200 ms | 3.2 | 8.3 | 13.2 |
| **Browser**: `max_datagram` granted, 1152 B, 64 in flight | 40 ms | 0.9 | 2.2 | 3.4 |
| | 100 ms | 2.0 | 4.7 | 7.4 |
| | 200 ms | 3.7 | 8.7 | 13.9 |
| **Classic**: no `max_datagram`, 512 B, 24 in flight | 40 ms | 5.7 | 14.2 | 23.0 |
| | 100 ms | 12.0 | 30.0 | 48.2 |
| | 200 ms | 22.5 | 56.1 | 89.8 |

The rate depends almost entirely on the window and the round trip. The desktop case is about 600 KB/s at 100 ms. That's about 64 slices of 1168 bytes per round trip, plus a few round trips to start and to finish.

## What the datagram size is in each case

- **Desktop** (oss-client, oss-bot): the session offers `max_datagram` 1200 (`MAX_DATAGRAM_OFFER`). A zone that leaves `Extensions:MaxDatagram` at its default grants it, and sends with 1200-byte datagrams, 1168-byte slices and 64 reliables in flight.
- **Browser**: the game offers the smallest of three limits:
  - 1152 bytes (`WEB_MAX_DATAGRAM`);
  - the gateway's own limit;
  - the browser's own WebTransport datagram limit (`datagrams.maxDatagramSize`, read once the session is ready; Chrome reports 1211).

  The gateway's limit depends on what its first message says:
  - A gateway that states its limit (an 8-byte endpoint record) is taken at its word.
  - One that doesn't (the 6-byte record every earlier gateway sends) is taken to carry 1024.
  - Below 512 the page refuses the connection and says why.

  So a zone that grants `max_datagram` at all grants the browser 1152 behind a gateway that says it carries 1152, and 1024 behind one that says nothing. Either way the browser gets the larger window, with slices about 4% (1152) or 15% (1024) smaller than the desktop's.
  - The browser rows were remeasured on 17 December 2026 (oss-client #387, with oss-server 66fdd8a and oss-core 9f62468), natively, with the zone's `MaxDatagram` set to 1152. That is exactly the grant a browser session gets. At 1024, the earlier limit, 2.5 MiB at 100 ms took 5.2 s; at 1152 it takes 4.7 s.
  - Through a 1280-byte path that drops what doesn't fit, 2.5 MiB at 100 ms still takes 4.6 s: a 1152-byte datagram is 1180 bytes on the wire in IPv4.
  - They don't include the browser's own path: WebTransport to the gateway, the gateway's UDP hop, and the wasm build. On one machine that adds very little, but these rows are the transport's speed, not a browser measured end to end.
  - A browser run needs oss-server's test-zone kit, whose gateway installs `aioquic` from PyPI, and a headless Chrome with WebTransport. That run hasn't been done.
- **Classic**: a zone with `MaxDatagram = 0`, or a client that doesn't offer `max_datagram` (Continuum, `--no-extensions`), gets the core protocol's 512-byte datagrams with 24 in flight. That is about 7 times slower.

## What this means for the recommended pack size

The design (subspace-extensions#173) worked these out at 1400-byte datagrams, about 87 KB per round trip, and recommended at most 2.5 MiB for a required pack or a mode's HUD: "about 3 s at 100 ms". Measured:
- 2.5 MiB at 100 ms takes **4.4 s on the desktop and 4.7 s in the browser**, not 3 s.
- The zone grants 1200 bytes, not 1400: the client offers 1200.
- The browser gets 1152 behind a gateway that says it carries 1152 (1024 behind one that says nothing), or its own datagram limit if smaller.

To stay near 3 s at 100 ms, a required pack would need to be about **1.7 MiB on the desktop and 1.6 MiB in the browser**. Offering 1400 on the desktop was measured as a way to close some of the gap, and ruled out (next section). The browser's limit was raised from 1024 to 1152 (oss-client #387): the most the test-zone gateway carries with a margin under its QUIC packets.

## When the zone doesn't answer

The session gives up on a `PACK_WANT` (extension-packet 0.14.0, "A `PACK_WANT` with no answer"):
- **After 60 s with no answer and no progress** (`PACK_WANT_QUIET_MS`). Each slice of any sized transfer from the zone, a pack or the map, restarts the 60 s. So a pack that is still arriving, or queued behind another transfer, is never given up on.
- **After 10 minutes with no answer at all** (`PACK_WANT_LIMIT_MS`), whatever else arrives. The slowest case above, 4 MiB over a classic connection at 200 ms, takes about 90 s.
- **What follows:** the pack stays off, and the player sees "Pack … is off: The zone did not answer …". The pack isn't asked for again in that session; the next session asks again.

## Why the desktop offers 1200, not 1400

Measured on 16 December 2026, on the same Mac, with oss-client 32765a3, oss-server 87361ed and oss-core 6359b55. Each cell is a 2.5 MiB pack at 100 ms round trip, the median of 7 runs (with the range when it was wide), with the zone's `MaxDatagram` at 1400 (mode `max`), so the zone grants whatever the client offers. The 1400 column is the same client with `MAX_DATAGRAM_OFFER` set to 1400.

The 1280-byte path is the proxy's MTU model (`scripts/latency-proxy.py`). A 1200-byte datagram is 1228 bytes on the wire in IPv4 and 1248 in IPv6, so it fits. A 1400-byte one is 1428 bytes in IPv4 and 1448 in IPv6, so it doesn't.
- **Not fragmented**: the large datagram is lost. That happens when the sender sets don't-fragment (Linux does for UDP by default) and no ICMP "fragmentation needed" reaches it, and an IPv6 router always does it.
- **Fragmented**: the datagram goes as two IPv4 fragments, and arrives only if both do.

| Path | Offer 1200 | Offer 1400 |
|---|---|---|
| No MTU limit | 4.36 s | 3.78 s |
| 1280-byte path, not fragmented | 4.35 s | **never**: all 960 large datagrams lost, and the zone dropped the player after 26 s |
| 1280-byte path, fragmented | (fits, as above) | 3.76 s |
| No MTU limit, 2% loss each way | 6.1 s (5.2–12.9) | 4.9 s (4.2–5.9) |
| 1280-byte path, fragmented, 2% loss each way | 5.4 s (5.2–13.9) | 8.7 s (5.9–37.1) |

With 2% loss the runs spread widely. The two 1200 cells under loss are the same condition, because 1200 fits and is never fragmented. Their medians differ by 0.7 s, which is noise. Only differences well beyond that mean anything, like the 1400 column's 8.7 s and its 37 s run.

**Decision: the desktop keeps offering 1200.**
- 1400 is faster only on a path that carries 1428-byte packets whole (1448 in IPv6): about 13% with no loss.
- On a 1280-byte path that doesn't fragment, everything stalls from the first large datagram, and the zone drops the player. The transport can't step back from that: a granted limit never shrinks.
- Where the path fragments, losing either fragment loses the datagram. At 2% loss that more than cancels the gain, and the slowest runs get much slower.
- 1200 fits a 1280-byte path in IPv4 and in IPv6 with room to spare. `the_default_offer_fits_a_1280_byte_path` (oss-session) keeps it there.

A zone that knows its players' paths carry more can still grant up to 1400 to a client that offers it. Raising the desktop's own offer would first need a way to find the path's size, or to fall back from a size that stalls.

Cosmetic and optional packs download after the player is flying, so 4 MiB stays reasonable for them: about 7 to 8.5 s at 100 ms.

## How to repeat it

```bash
scripts/pack-download-e2e.sh /tmp/pack-download        # every mode, size and round trip
PACKDL_MODES=browser PACKDL_SIZES=2.5 PACKDL_RTTS="100 150" scripts/pack-download-e2e.sh /tmp/pd
PACKDL_MODES=max PACKDL_SIZES=2.5 PACKDL_RTTS=100 PACKDL_MTU=1280 PACKDL_MTU_MODE=drop PACKDL_TIMEOUT=60 \
  scripts/pack-download-e2e.sh /tmp/pd-mtu    # through a 1280-byte path; PACKDL_LOSS=2 adds loss
```

Mode `max` measures what the client offers, which is 1200 unless `MAX_DATAGRAM_OFFER` is changed. The 1400 column above was measured with a build where it was 1400.

- It needs an oss-server checkout beside this repository (or `OSS_SERVER_DIR`) with oss-core beside it, plus cargo and python3.
- The whole table takes about ten minutes, mostly the classic rows.
- It writes `results.tsv` and every log to the work folder.
- Nothing leaves the machine.

CI runs the desktop 1 MiB case at 100 ms and fails over 5 s (`PACKDL_MAX_MS`). It runs in mode `max` through a 1280-byte path that drops larger packets, so the client's own offer sets the datagram size, and an offer above 1252 fails the download.

The browser keeps up to 256 MiB of packs and maps across zones (`store::BROWSER_MAX_BYTES`), or less if the browser's quota for the page leaves less room. The page then says so once in the console. So one download per pack version serves every zone that offers it.
