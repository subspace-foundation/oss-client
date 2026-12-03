#!/usr/bin/env bash
# The movement and combat latency audit's harness (docs/latency-audit.md).
#
# Runs a local oss-server and two oss-bot ships, each through its own
# latency-proxy.py, for each position encoding and network profile, then
# replays what each bot received through the client's jitter buffer and
# writes the report (scripts/latency-report.py):
#
#   encodings  classic  original 0x28/0x05 (bots send no client features,
#                       so nothing is batched), no extensions granted
#              posext   POS_EXT
#              rate     POS_EXT and position_rate (5 ticks)
#   profiles   each bot's round trip to the zone, split evenly between the
#              two directions: 0 ms; 40 ms +-5; 100 ms +-20 with 1% loss
#              each way; 180 ms +-40 with 3% loss each way
#
# The two ships fly the same 15-second cycle (still, coasting straight,
# turning, thrusting back and forth, weaving), 250 pixels apart, each firing
# its gun twice a second and reporting a death every 7 or 11 seconds.
#
# Usage: scripts/latency-audit.sh [workdir]
#   OSS_SERVER_DIR      an oss-server checkout (default ../oss-server beside
#                       this repository), with oss-core beside it
#   LATENCY_SECONDS     seconds per run (default 75: five cycles)
#   LATENCY_FIRE_EVERY  ticks between each ship's shots (default 50, twice a
#                       second; lower it for more shots in the hit model)
#   LATENCY_PORT        the zone's port; the zone also takes the next one and
#                       the proxies take +10 and +11 (default: a free set,
#                       found at start, so runs side by side do not collide)
#   LATENCY_ENCODINGS   which encodings (default "classic posext rate")
#   LATENCY_PROFILES    which profiles, as name:delay:jitter:loss with one-way
#                       milliseconds and percent (default the four above)
# Needs cargo and python3. Takes about 16 minutes with the defaults.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/latency-audit.XXXXXX")}
seconds=${LATENCY_SECONDS:-75}
fire_every=${LATENCY_FIRE_EVERY:-50}
port=${LATENCY_PORT:-}
encodings=${LATENCY_ENCODINGS:-classic posext rate}
profiles=${LATENCY_PROFILES:-p0:0:0:0 p40:20:2.5:0 p100:50:10:1 p180:90:20:3}
mkdir -p "$work"
work=$(cd "$work" && pwd)

say() { printf '== %s\n' "$*"; }
fail() {
	printf 'FAIL: %s\n' "$*" >&2
	exit 1
}

say "building oss-bot, the playout replay and oss-server (release)"
# Two commands: with --example, cargo builds only the example, not oss-bot.
(cd "$repo" && cargo build --release -q -p oss-bot)
(cd "$repo" && cargo build --release -q -p oss-client --example playout_replay)
(cd "$server_src" && cargo build --release -q -p oss-server)
target=${CARGO_TARGET_DIR:-$repo/target}/release
bot=$target/oss-bot
replay=$target/examples/playout_replay
server=${CARGO_TARGET_DIR:-$server_src/target}/release/oss-server
[ -x "$bot" ] && [ -x "$replay" ] && [ -x "$server" ] || fail "missing a build"

# A port p with p, p+1, p+10 and p+11 free for UDP, unless one was given.
if [ -z "$port" ]; then
	port=$(python3 - <<'EOF'
import random, socket
for _ in range(200):
    p = random.randrange(20000, 60000)
    socks = []
    try:
        for q in (p, p + 1, p + 10, p + 11):
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            socks.append(s)
            s.bind(("0.0.0.0", q))
    except OSError:
        continue
    finally:
        for s in socks:
            s.close()
    print(p)
    break
EOF
)
	[ -n "$port" ] || fail "no free port found; set LATENCY_PORT"
fi
say "zone on port $port, proxies on $((port + 10)) and $((port + 11))"

# An open spot near the middle of the scf map: the centre of the nearest
# 60x60-tile square with no tile in it.
start=$(python3 - "$server_src/zone/arenas/scf/scf.lvl" <<'EOF'
import struct, sys
d = open(sys.argv[1], "rb").read()
off = struct.unpack_from("<I", d, 2)[0] if d[:2] == b"BM" else 0
solid = set()
for i in range(off, len(d) - 3, 4):
    v = struct.unpack_from("<I", d, i)[0]
    solid.add((v & 0xFFF, (v >> 12) & 0xFFF))
best = None
for r in range(0, 400, 10):
    for cx in range(512 - r, 513 + r, 10):
        for cy in range(512 - r, 513 + r, 10):
            if all((x, y) not in solid for x in range(cx - 30, cx + 30) for y in range(cy - 30, cy + 30)):
                best = (cx, cy)
                break
        if best: break
    if best: break
cx, cy = best or (512, 512)
print(f"{cx * 16},{cy * 16}")
EOF
)
sx=${start%,*}
sy=${start#*,}
say "ships start at $sx,$sy and $((sx + 250)),$sy"

pids=()
stop_all() {
	for p in "${pids[@]:-}"; do
		[ -n "$p" ] && kill "$p" 2>/dev/null && wait "$p" 2>/dev/null || true
	done
	pids=()
}
trap stop_all EXIT

for enc in $encodings; do
	case $enc in
	classic) ext="PositionsExt = 0"; rate="PositionDelay = 0"; botflags=(--no-client-features) ;;
	posext) ext="PositionsExt = 1"; rate="PositionDelay = 0"; botflags=() ;;
	rate) ext="PositionsExt = 1"; rate="PositionDelay = 5"; botflags=() ;;
	*) fail "unknown encoding $enc" ;;
	esac
	for prof in $profiles; do
		IFS=: read -r name delay jitter loss <<<"$prof"
		run=$work/$enc/$name
		rm -rf "$run"
		mkdir -p "$run"
		say "$enc / $name: ${delay} ms +-${jitter} one way, ${loss}% loss each way, ${seconds} s"

		zone=$run/zone
		cp -R "$server_src/zone" "$zone"
		sed -i.orig -e "s/^Port = 5000$/Port = $port/" \
			-e "s/^; PositionsExt = 1$/$ext/" \
			-e "s/^; PositionDelay = 5$/$rate/" "$zone/conf/global.conf"
		grep -q "^Port = $port$" "$zone/conf/global.conf" || fail "could not set the port"
		grep -q "^$ext$" "$zone/conf/global.conf" || fail "could not set PositionsExt"
		grep -q "^$rate$" "$zone/conf/global.conf" || fail "could not set PositionDelay"
		printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"

		"$server" --zone "$zone" >"$run/zone.log" 2>&1 &
		pids+=($!)
		for _ in $(seq 100); do
			grep -q "listening" "$run/zone.log" && break
			sleep 0.1
		done
		grep -q "listening" "$run/zone.log" || fail "the zone did not start"

		for side in a b; do
			pport=$((port + 10))
			[ $side = b ] && pport=$((port + 11))
			python3 "$repo/scripts/latency-proxy.py" "$pport" "127.0.0.1:$port" \
				"$delay" "$jitter" "$loss" "$([ $side = a ] && echo 11 || echo 23)" \
				"$run/proxy-$side.csv" >"$run/proxy-$side.log" 2>&1 &
			pids+=($!)
		done
		sleep 0.5

		bpids=()
		for side in a b; do
			pport=$((port + 10)) x=$sx die=7
			[ $side = b ] && pport=$((port + 11)) x=$((sx + 250)) die=11
			"$bot" --server "127.0.0.1:$pport" --name "Lat-$side" --new-user --ship 1 \
				--manoeuvre cycle --fire-every "$fire_every" --start "$x,$sy" --die-every "$die" \
				--poll-ms 1 --duration "$seconds" --map-cache "$work/maps" \
				--trace "$run/$side.csv" "${botflags[@]}" >"$run/bot-$side.log" 2>&1 &
			bpids+=($!)
		done
		for p in "${bpids[@]}"; do wait "$p" || fail "a bot failed: see $run/bot-*.log"; done
		stop_all
		for side in a b; do
			"$replay" "$run/$side.csv" 60 auto >"$run/$side.replay.csv"
		done
		rm -rf "$zone"
	done
done

say "writing the report"
python3 "$repo/scripts/latency-report.py" "$work" | tee "$work/report.md"
say "traces and report in $work"
