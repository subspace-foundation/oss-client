#!/usr/bin/env python3
"""A UDP proxy that drops a share of datagrams each way, for end-to-end tests.

    lossy-udp-proxy.py LISTEN_PORT TARGET_HOST:PORT LOSS_PCT SEED STATS_FILE

Clients send to 127.0.0.1:LISTEN_PORT; each client address gets its own socket
towards the target, so the target sees one peer per client. Every datagram, in
either direction, is dropped with probability LOSS_PCT/100 from a generator
seeded with SEED. On SIGTERM or SIGINT it writes one JSON object to STATS_FILE:
datagrams passed and dropped, how many of the dropped ones were over 512
bytes, and the largest datagram seen each way ("up" is client to target,
"down" target to client).
"""

import json
import random
import select
import signal
import socket
import sys


def main() -> int:
    if len(sys.argv) != 6:
        print(__doc__, file=sys.stderr)
        return 2
    listen_port = int(sys.argv[1])
    host, port = sys.argv[2].rsplit(":", 1)
    target = (host, int(port))
    loss = float(sys.argv[3]) / 100.0
    rng = random.Random(int(sys.argv[4]))
    stats_file = sys.argv[5]

    front = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    front.bind(("127.0.0.1", listen_port))
    upstream = {}  # client address -> socket towards the target
    clients = {}  # upstream socket -> client address
    stats = {
        "up": {"passed": 0, "dropped": 0, "dropped_over_512": 0, "largest": 0},
        "down": {"passed": 0, "dropped": 0, "dropped_over_512": 0, "largest": 0},
    }

    def write_stats(*_):
        with open(stats_file, "w") as f:
            json.dump(stats, f)
        sys.exit(0)

    signal.signal(signal.SIGTERM, write_stats)
    signal.signal(signal.SIGINT, write_stats)
    print(f"proxy listening on 127.0.0.1:{listen_port}", flush=True)

    def forward(direction, data, send):
        s = stats[direction]
        s["largest"] = max(s["largest"], len(data))
        if rng.random() < loss:
            s["dropped"] += 1
            if len(data) > 512:
                s["dropped_over_512"] += 1
        else:
            s["passed"] += 1
            send(data)

    while True:
        ready, _, _ = select.select([front, *clients], [], [])
        for sock in ready:
            if sock is front:
                data, client = front.recvfrom(65536)
                up = upstream.get(client)
                if up is None:
                    up = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                    up.connect(target)
                    upstream[client] = up
                    clients[up] = client
                forward("up", data, up.send)
            else:
                try:
                    data = sock.recv(65536)
                except ConnectionRefusedError:
                    continue
                client = clients[sock]
                forward("down", data, lambda d: front.sendto(d, client))


if __name__ == "__main__":
    sys.exit(main())
