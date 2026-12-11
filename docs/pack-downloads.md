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
| **Browser**: `max_datagram` granted, 1024 B, 64 in flight | 40 ms | 1.0 | 2.4 | 3.8 |
| | 100 ms | 2.2 | 5.2 | 8.4 |
| | 200 ms | 4.1 | 9.9 | 15.8 |
| **Classic**: no `max_datagram`, 512 B, 24 in flight | 40 ms | 5.7 | 14.2 | 23.0 |
| | 100 ms | 12.0 | 30.0 | 48.2 |
| | 200 ms | 22.5 | 56.1 | 89.8 |

The rate depends almost entirely on the window and the round trip. The desktop case is about 600 KB/s at 100 ms. That's about 64 slices of 1168 bytes per round trip, plus a few round trips to start and to finish.

## What the datagram size is in each case

- **Desktop** (oss-client, oss-bot): the session offers `max_datagram` 1200 (`MAX_DATAGRAM_OFFER`). A zone that leaves `Extensions:MaxDatagram` at its default grants it, and sends with 1200-byte datagrams, 1168-byte slices and 64 reliables in flight.
- **Browser**: the game offers no more than its WebTransport gateway carries: 1024 bytes (`WEB_MAX_DATAGRAM`, oss-net's `relay::MAX_DATAGRAM`). It always offers it, so a zone that grants `max_datagram` at all grants the browser 1024. The browser therefore always gets the larger window, but slices about 15% smaller than the desktop's.
  - The browser rows were measured natively, with the zone's `MaxDatagram` set to 1024. That is exactly the grant a browser session gets.
  - They don't include the browser's own path: WebTransport to the gateway, the gateway's UDP hop, and the wasm build. On one machine that adds very little, but these rows are the transport's speed, not a browser measured end to end.
  - A browser run needs oss-server's test-zone kit, whose gateway installs `aioquic` from PyPI, and a headless Chrome with WebTransport. That run hasn't been done.
- **Classic**: a zone with `MaxDatagram = 0`, or a client that doesn't offer `max_datagram` (Continuum, `--no-extensions`), gets the core protocol's 512-byte datagrams with 24 in flight. That is about 7 times slower.

## What this means for the recommended pack size

The design (subspace-extensions#173) worked these out at 1400-byte datagrams, about 87 KB per round trip, and recommended at most 2.5 MiB for a required pack or a mode's HUD: "about 3 s at 100 ms". Measured:
- 2.5 MiB at 100 ms takes **4.4 s on the desktop and 5.2 s in the browser**, not 3 s.
- The zone grants 1200 bytes, not 1400: the client offers 1200.
- The browser gets 1024.

To stay near 3 s at 100 ms, a required pack would need to be about **1.7 MiB on the desktop and 1.4 MiB in the browser**. Two other ways to close some of the gap:
- the desktop offering 1400, the most `max_datagram` allows (about 17% more per round trip);
- the gateway carrying 1400.

Cosmetic and optional packs download after the player is flying, so 4 MiB stays reasonable for them: about 7 to 8.5 s at 100 ms.

## How to repeat it

```bash
scripts/pack-download-e2e.sh /tmp/pack-download        # every mode, size and round trip
PACKDL_MODES=browser PACKDL_SIZES=2.5 PACKDL_RTTS="100 150" scripts/pack-download-e2e.sh /tmp/pd
```

- It needs an oss-server checkout beside this repository (or `OSS_SERVER_DIR`) with oss-core beside it, plus cargo and python3.
- The whole table takes about ten minutes, mostly the classic rows.
- It writes `results.tsv` and every log to the work folder.
- Nothing leaves the machine.

CI runs the desktop 1 MiB case at 100 ms and fails over 5 s (`PACKDL_MAX_MS`).

The browser keeps up to 256 MiB of packs and maps across zones (`store::BROWSER_MAX_BYTES`), or less if the browser's quota for the page leaves less room. The page then says so once in the console. So one download per pack version serves every zone that offers it.
