#!/usr/bin/env bash
# Measures how long a pack takes to download from a local oss-server, through
# a UDP proxy that adds a round trip (scripts/latency-proxy.py), for
# docs/pack-downloads.md:
#
#   for each datagram mode (large: the zone grants max_datagram, 1200 B, as it
#   does a desktop client by default; max: MaxDatagram = 1400, the most the
#   spec allows, so the zone grants whatever the client offers; browser:
#   MaxDatagram = 1152, what the browser client is granted where the browser
#   carries that much, since it offers no more than its WebTransport gateway
#   carries; classic: MaxDatagram = 0, the
#   512-byte datagrams a session without max_datagram gets), each pack size
#   and each round trip, one oss-bot with an
#   empty pack cache logs in to a zone that offers that one pack, and the
#   session logs the time from PACK_WANT to the checked archive, with the
#   datagram size and window the zone sends with. One pack per run, so no
#   pack waits behind another.
#
# The packs are made here: oss-pack's blank template with a text file of
# random base64, sized so the archive is the size asked for (a 4 MiB pack is
# 8 KiB under the 4 MiB limit). Nothing leaves this machine: the zone, the
# proxy and the bot all run on 127.0.0.1.
#
# Usage: scripts/pack-download-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout (default: ../oss-server beside this
#                   repository), with oss-core beside it as it expects
#   PACKDL_PORT     the zone's port (default 5390; the zone also uses the port
#                   after it); the proxy listens on it + 10
#   PACKDL_MODES    datagram modes, of "large max browser classic" (default
#                   "large browser classic")
#   PACKDL_SIZES    pack sizes in MiB (default "1 2.5 4")
#   PACKDL_RTTS     round trips the proxy adds, in ms (default "40 100 200")
#   PACKDL_LOSS     percent of datagrams the proxy drops, each way (default 0)
#   PACKDL_MTU      the path's MTU, IPv4 (default: none, as on loopback). Set,
#                   a datagram that doesn't fit is dropped or fragmented, by
#   PACKDL_MTU_MODE "drop" (default) or "fragment" (latency-proxy.py's MTU)
#   PACKDL_TIMEOUT  seconds to wait for one download (default 180)
#   PACKDL_MAX_MS   fail if any download takes longer than this (default: no
#                   limit). CI runs 1 MiB, max, 100 ms with 5000, through a
#                   1280-byte drop path with PACKDL_TIMEOUT 30.
# Prints a table and writes it to <workdir>/results.tsv. Needs cargo and
# python3. Exits non-zero if a download fails or is over PACKDL_MAX_MS.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/pack-download-e2e.XXXXXX")}
port=${PACKDL_PORT:-5390}
proxy_port=$((port + 10))
modes=${PACKDL_MODES:-large browser classic}
sizes=${PACKDL_SIZES:-1 2.5 4}
rtts=${PACKDL_RTTS:-40 100 200}
loss=${PACKDL_LOSS:-0}
mtu=${PACKDL_MTU:-}
mtu_mode=${PACKDL_MTU_MODE:-drop}
timeout=${PACKDL_TIMEOUT:-180}
max_ms=${PACKDL_MAX_MS:-}
mkdir -p "$work"
work=$(cd "$work" && pwd)

say() { printf '== %s\n' "$*"; }
fail() {
	printf 'FAIL: %s\n' "$*" >&2
	exit 1
}

say "building oss-bot, oss-pack and oss-server (release)"
(cd "$repo" && cargo build --release -q -p oss-bot -p oss-pack)
(cd "$server_src" && cargo build --release -q -p oss-server)
bot=${CARGO_TARGET_DIR:-$repo/target}/release/oss-bot
packer=${CARGO_TARGET_DIR:-$repo/target}/release/oss-pack
server=${CARGO_TARGET_DIR:-$server_src/target}/release/oss-server
[ -x "$bot" ] || fail "no oss-bot at $bot"
[ -x "$packer" ] || fail "no oss-pack at $packer"
[ -x "$server" ] || fail "no oss-server at $server"

# id <size in MiB>: the pack id for that size ("2.5" -> example.download-2p5m).
id() { printf 'example.download-%sm' "${1/./p}"; }

# make_pack <size in MiB>: a pack whose archive is that size, from a random
# text file scaled until it is (base64 deflates to about three quarters).
make_pack() {
	local size=$1 pid src zip
	pid=$(id "$size")
	src=$work/src/$pid
	zip=$work/zips/$pid-0.1.0.zip
	rm -rf "$src"
	"$packer" new blank "$src" --id "$pid" >/dev/null
	mkdir -p "$src/assets"
	python3 - "$packer" "$src" "$zip" "$size" <<'EOF'
import base64, os, subprocess, sys
packer, src, zip_path, size = sys.argv[1], sys.argv[2], sys.argv[3], float(sys.argv[4])
limit = 4 * 1024 * 1024
want = min(int(size * 1024 * 1024), limit - 8 * 1024)
text = int(want / 0.76)
for _ in range(8):
    with open(os.path.join(src, "assets", "fill.txt"), "w") as f:
        f.write(base64.b64encode(os.urandom(text * 3 // 4)).decode())
    subprocess.run([packer, "pack", src, "-o", zip_path], check=True, capture_output=True)
    got = os.path.getsize(zip_path)
    if abs(got - want) <= 4096 and got <= limit:
        sys.exit(0)
    text = int(text * want / got)
sys.exit(f"could not make a {size} MiB pack (last {got} bytes)")
EOF
}

# make_zone <name> <pack id> <MaxDatagram>: the stock zone on this port,
# offering that one pack, with the given max_datagram ceiling (empty: the
# zone's default, which grants it).
make_zone() {
	local zone=$work/$1
	rm -rf "$zone"
	cp -R "$server_src/zone" "$zone"
	sed -i.orig -e "s/^Port = 5000$/Port = $port/" "$zone/conf/global.conf"
	grep -q "^Port = $port$" "$zone/conf/global.conf" || fail "could not set the zone's port"
	printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"
	rm -rf "$zone/packs"
	mkdir -p "$zone/packs"
	cp "$work/zips/$2-0.1.0.zip" "$zone/packs/"
	sed -i.orig -e "s/^; Optional = example.voice-menu 1.0.0$/Optional = $2 0.1.0/" "$zone/conf/global.conf"
	grep -q "^Optional = $2 0.1.0$" "$zone/conf/global.conf" || fail "could not set the catalog"
	if [ -n "$3" ]; then
		sed -i.orig -e "s/^; MaxDatagram = 1200$/MaxDatagram = $3/" "$zone/conf/global.conf"
		grep -q "^MaxDatagram = $3$" "$zone/conf/global.conf" || fail "could not set MaxDatagram"
	fi
}

server_pid='' proxy_pid=''
stop() {
	[ -n "$proxy_pid" ] && kill "$proxy_pid" 2>/dev/null && wait "$proxy_pid" 2>/dev/null || true
	[ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
	proxy_pid='' server_pid=''
}
trap stop EXIT
start_server() {
	"$server" --zone "$work/$1" >"$work/$1.log" 2>&1 &
	server_pid=$!
	for _ in $(seq 1 100); do
		grep -qi "listening" "$work/$1.log" 2>/dev/null && return 0
		kill -0 "$server_pid" 2>/dev/null || fail "oss-server exited; see $work/$1.log"
		sleep 0.1
	done
	fail "oss-server did not start; see $work/$1.log"
}
# start_proxy <rtt ms> <log>: half the round trip each way, no jitter,
# PACKDL_LOSS percent lost, and PACKDL_MTU if set.
start_proxy() {
	local path=()
	[ -n "$mtu" ] && path=("$mtu" "$mtu_mode")
	python3 "$repo/scripts/latency-proxy.py" "$proxy_port" "127.0.0.1:$port" "$(($1 / 2))" 0 "$loss" 1 "$2.csv" ${path[@]+"${path[@]}"} >"$2" 2>&1 &
	proxy_pid=$!
	for _ in $(seq 1 50); do
		grep -q listening "$2" 2>/dev/null && return 0
		sleep 0.1
	done
	fail "the latency proxy did not start; see $2"
}
# measure <log> <pack id>: one bot through the proxy, stopped once the pack is
# downloaded and checked (or after PACKDL_TIMEOUT s). Prints "<ms> <datagram> <window>".
measure() {
	local log=$1 pid=$2 bot_pid line
	rm -rf "$work/bot-packs"
	"$bot" --server "127.0.0.1:$proxy_port" --name "Download-test" --new-user -v \
		--pack-cache "$work/bot-packs" --duration "$timeout" >"$log" 2>&1 &
	bot_pid=$!
	for _ in $(seq 1 $((timeout * 10))); do
		line=$(grep -m 1 "pack $pid 0.1.0 downloaded: " "$log" 2>/dev/null || true)
		[ -n "$line" ] && break
		grep -q "pack $pid 0.1.0 is inactive" "$log" 2>/dev/null && break
		kill -0 "$bot_pid" 2>/dev/null || break
		sleep 0.1
	done
	kill "$bot_pid" 2>/dev/null || true
	wait "$bot_pid" 2>/dev/null || true
	[ -n "$line" ] || return 1
	sed -n 's/.* in \([0-9]*\) ms from PACK_WANT .*(datagrams up to \([0-9]*\) B, window \([0-9]*\)).*/\1 \2 \3/p' <<<"$line"
}

say "making packs of $sizes MiB"
mkdir -p "$work/src" "$work/zips"
for size in $sizes; do make_pack "$size"; done

results=$work/results.tsv
printf 'mode\tsize_mib\tbytes\trtt_ms\tms\tdatagram\twindow\n' >"$results"
bad=0
for mode in $modes; do
	case $mode in
	large) ceiling='' ;;
	max) ceiling=1400 ;;
	browser) ceiling=1152 ;;
	classic) ceiling=0 ;;
	*) fail "unknown mode $mode (large, max, browser or classic)" ;;
	esac
	for size in $sizes; do
		pid=$(id "$size")
		bytes=$(wc -c <"$work/zips/$pid-0.1.0.zip" | tr -d ' ')
		zone=zone-$mode-$size
		make_zone "$zone" "$pid" "$ceiling"
		start_server "$zone"
		for rtt in $rtts; do
			name=$mode-$size-$rtt
			start_proxy "$rtt" "$work/proxy-$name.log"
			if got=$(measure "$work/bot-$name.log" "$pid") && [ -n "$got" ]; then
				read -r ms dg win <<<"$got"
				printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$mode" "$size" "$bytes" "$rtt" "$ms" "$dg" "$win" >>"$results"
				printf '   %-7s %4s MiB (%s B)  %4s ms round trip: %6s ms  (datagrams up to %s B, window %s)\n' \
					"$mode" "$size" "$bytes" "$rtt" "$ms" "$dg" "$win"
				if [ -n "$max_ms" ] && [ "$ms" -gt "$max_ms" ]; then
					printf 'FAIL: %s: %s ms, over %s ms\n' "$name" "$ms" "$max_ms" >&2
					bad=1
				fi
			else
				printf 'FAIL: %s: the pack did not download (see %s)\n' "$name" "$work/bot-$name.log" >&2
				bad=1
			fi
			kill "$proxy_pid" 2>/dev/null && wait "$proxy_pid" 2>/dev/null || true
			proxy_pid=''
		done
		stop
	done
done
[ "$bad" = 0 ] || fail "not every download passed (logs in $work)"
say "all downloads measured (results in $results)"
