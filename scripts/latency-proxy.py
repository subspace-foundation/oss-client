#!/usr/bin/env python3
"""A UDP proxy that adds a one-way delay, jitter and loss each way, and logs
when every datagram came in and went out (docs/latency-audit.md).

Usage: latency-proxy.py LISTEN_PORT TARGET_HOST:PORT DELAY_MS JITTER_MS LOSS_PCT SEED LOG

Each datagram, in each direction, is held DELAY_MS plus a uniform random
amount in [-JITTER_MS, +JITTER_MS] (never less than zero), then sent on; or,
with probability LOSS_PCT percent, dropped. Datagrams are not kept in order,
as on a real path with jitter (and as Linux netem does). Each client address
gets its own socket towards the target, so the target tells clients apart.

The log is CSV: dir,len,in_us,out_us; dir is "up" (client to target) or
"down"; times are microseconds since the Unix epoch; out_us is -1 for a
dropped datagram. It is written when the proxy is stopped (SIGTERM or
SIGINT). "listening" is printed once the socket is bound.
"""

import heapq
import random
import select
import signal
import socket
import sys
import time


def main():
    if len(sys.argv) != 8:
        sys.exit(__doc__)
    listen_port = int(sys.argv[1])
    host, port = sys.argv[2].rsplit(":", 1)
    target = (host, int(port))
    delay = float(sys.argv[3]) / 1000.0
    jitter = float(sys.argv[4]) / 1000.0
    loss = float(sys.argv[5]) / 100.0
    rng = random.Random(int(sys.argv[6]))
    log_path = sys.argv[7]

    front = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    front.bind(("127.0.0.1", listen_port))
    upstream = {}  # client addr -> socket towards the target
    clients = {}  # upstream socket fileno -> client addr
    queue = []  # (due, seq, socket, data, dest, log index)
    log = []  # [dir, len, in_us, out_us]
    seq = 0
    stop = []

    def on_signal(*_):
        stop.append(True)

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    print("listening", flush=True)

    def schedule(sock, data, dest, direction):
        nonlocal seq
        now = time.time()
        log.append([direction, len(data), int(now * 1e6), -1])
        if rng.random() < loss:
            return
        hold = max(0.0, delay + rng.uniform(-jitter, jitter))
        seq += 1
        heapq.heappush(queue, (now + hold, seq, sock, data, dest, len(log) - 1))

    while not stop:
        timeout = 0.05
        if queue:
            timeout = max(0.0, min(timeout, queue[0][0] - time.time()))
        socks = [front] + list(upstream.values())
        try:
            ready, _, _ = select.select(socks, [], [], timeout)
        except InterruptedError:
            continue
        for s in ready:
            if s is front:
                data, addr = front.recvfrom(65536)
                up = upstream.get(addr)
                if up is None:
                    up = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                    up.bind(("127.0.0.1", 0))
                    upstream[addr] = up
                    clients[up.fileno()] = addr
                schedule(up, data, target, "up")
            else:
                data, _ = s.recvfrom(65536)
                schedule(front, data, clients[s.fileno()], "down")
        now = time.time()
        while queue and queue[0][0] <= now:
            _, _, sock, data, dest, i = heapq.heappop(queue)
            sock.sendto(data, dest)
            log[i][3] = int(time.time() * 1e6)

    with open(log_path, "w") as f:
        f.write("dir,len,in_us,out_us\n")
        for row in log:
            f.write(",".join(str(v) for v in row) + "\n")


if __name__ == "__main__":
    main()
