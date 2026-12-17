#!/usr/bin/env python3
"""A UDP proxy that adds a one-way delay, jitter and loss each way, and logs
when every datagram came in and went out (docs/latency-audit.md).

Usage: latency-proxy.py LISTEN_PORT TARGET_HOST:PORT DELAY_MS JITTER_MS LOSS_PCT SEED LOG [MTU drop|fragment]

Each datagram, in each direction, is held DELAY_MS plus a uniform random
amount in [-JITTER_MS, +JITTER_MS] (never less than zero), then sent on; or,
with probability LOSS_PCT percent, dropped.

With MTU, the path between the two ends carries IPv4 packets of at most MTU
bytes, 28 of them the IPv4 and UDP headers. A datagram that fits is handled as
above. One that does not is, with "drop", always lost: what a path does when
the sender sets don't-fragment (Linux does for UDP by default) and no ICMP
"fragmentation needed" comes back, and what an IPv6 router always does. With
"fragment" it is split into IPv4 fragments, each lost with LOSS_PCT on its own,
and arrives only if every one of them does. Datagrams are not kept in order,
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
    if len(sys.argv) not in (8, 10):
        sys.exit(__doc__)
    listen_port = int(sys.argv[1])
    host, port = sys.argv[2].rsplit(":", 1)
    target = (host, int(port))
    delay = float(sys.argv[3]) / 1000.0
    jitter = float(sys.argv[4]) / 1000.0
    loss = float(sys.argv[5]) / 100.0
    rng = random.Random(int(sys.argv[6]))
    log_path = sys.argv[7]
    mtu, mtu_mode = None, None
    if len(sys.argv) == 10:
        mtu, mtu_mode = int(sys.argv[8]), sys.argv[9]
        if mtu < 68 or mtu_mode not in ("drop", "fragment"):
            sys.exit(__doc__)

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
        pieces = fragments(len(data), mtu)
        if pieces > 1 and mtu_mode == "drop":
            return
        if any(rng.random() < loss for _ in range(pieces)):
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


IP_HEADER = 20
UDP_HEADER = 8


def fragments(length, mtu):
    """How many IPv4 packets a UDP datagram of `length` bytes takes on a path
    with this MTU (1 with no MTU, or when it fits). Every fragment but the last
    carries a multiple of 8 bytes of the UDP datagram, header included."""
    if mtu is None or length + UDP_HEADER + IP_HEADER <= mtu:
        return 1
    per = (mtu - IP_HEADER) // 8 * 8
    return -(-(length + UDP_HEADER) // per)


if __name__ == "__main__":
    main()
