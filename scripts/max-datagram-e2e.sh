#!/usr/bin/env bash
# End-to-end check of max_datagram (spec page extension-packet, "Core transport
# with max_datagram") between oss-bot and a local oss-server, through a UDP
# proxy that drops about 2% of datagrams each way (scripts/lossy-udp-proxy.py):
#
#   1. Clients that offer max_datagram (the default) are granted it, and both
#      ends switch: each client sends with the granted limits, and the zone's
#      datagrams to them are larger than 512 bytes but never larger than the
#      grant. The scf arena's map, about 145 KB, arrives as a sized transfer
#      through the lossy proxy and passes the session's checksum. Ten clients
#      download it at once, each with an empty cache, so that some of the large
#      datagrams are lost and resent: the check requires at least one.
#   2. --no-extensions clients are granted nothing, get the same map, and the
#      zone never sends them a datagram over 512 bytes.
#
# Usage: scripts/max-datagram-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout (default: ../oss-server beside this
#                   repository), with oss-core beside it as it expects
#   MAXDG_E2E_PORT  the zone's port (default 5360); the proxy listens on it + 10
#                   (the zone also uses the port after its own)
#   MAXDG_E2E_LOSS  datagrams dropped each way, percent (default 2)
# Needs cargo and python3. Exits non-zero on the first failed check.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/max-datagram-e2e.XXXXXX")}
port=${MAXDG_E2E_PORT:-5360}
proxy_port=$((port + 10))
loss=${MAXDG_E2E_LOSS:-2}
mkdir -p "$work"
work=$(cd "$work" && pwd)

say() { printf '== %s\n' "$*"; }
fail() {
	printf 'FAIL: %s\n' "$*" >&2
	exit 1
}

say "building oss-bot and oss-server (release)"
(cd "$repo" && cargo build --release -q -p oss-bot)
(cd "$server_src" && cargo build --release -q -p oss-server)
bot=${CARGO_TARGET_DIR:-$repo/target}/release/oss-bot
server=${CARGO_TARGET_DIR:-$server_src/target}/release/oss-server
[ -x "$bot" ] || fail "no oss-bot at $bot"
[ -x "$server" ] || fail "no oss-server at $server"

zone=$work/zone
rm -rf "$zone"
cp -R "$server_src/zone" "$zone"
sed -i.orig -e "s/^Port = 5000$/Port = $port/" "$zone/conf/global.conf"
grep -q "^Port = $port$" "$zone/conf/global.conf" || fail "could not set the zone's port"
printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"
map_bytes=$(wc -c <"$zone/arenas/scf/scf.lvl" | tr -d ' ')

server_pid=
proxy_pid=
stop_all() {
	[ -n "$proxy_pid" ] && kill "$proxy_pid" 2>/dev/null && wait "$proxy_pid" 2>/dev/null || true
	[ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
	proxy_pid= server_pid=
}
trap stop_all EXIT

"$server" --zone "$zone" >"$work/zone.log" 2>&1 &
server_pid=$!
for _ in $(seq 1 100); do
	grep -qi "listening" "$work/zone.log" 2>/dev/null && break
	kill -0 "$server_pid" 2>/dev/null || fail "oss-server exited; see $work/zone.log"
	sleep 0.1
done

# start_proxy <name> <seed>: a fresh proxy, so each step has its own figures.
start_proxy() {
	python3 "$repo/scripts/lossy-udp-proxy.py" "$proxy_port" "127.0.0.1:$port" "$loss" "$2" \
		"$work/$1-proxy.json" >"$work/$1-proxy.log" 2>&1 &
	proxy_pid=$!
	for _ in $(seq 1 50); do
		grep -q "listening" "$work/$1-proxy.log" 2>/dev/null && return 0
		sleep 0.1
	done
	fail "the proxy did not start; see $work/$1-proxy.log"
}
stop_proxy() {
	kill "$proxy_pid" && wait "$proxy_pid" 2>/dev/null || true
	proxy_pid=
	[ -s "$work/$1-proxy.json" ] || fail "$1: the proxy wrote no figures"
}
# stat <name> <direction> <field>
stat() { python3 -c "import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]][sys.argv[3]])" \
	"$work/$1-proxy.json" "$2" "$3"; }

# run_bots <step> <count> <args...>: <count> bots through the proxy at once, each
# with an empty map cache, in the scf arena, until they are done. Bot i logs
# to <step>-<i>.log.
run_bots() {
	local step=$1 count=$2 i
	shift 2
	for i in $(seq 1 "$count"); do
		rm -rf "$work/$step-$i-maps"
		"$bot" --server "127.0.0.1:$proxy_port" --name "MaxDg-$step-$i" --new-user -v \
			--arena scf --map-cache "$work/$step-$i-maps" --duration 12 "$@" \
			>"$work/$step-$i.log" 2>&1 &
	done
	for p in $(jobs -p); do
		[ "$p" = "$server_pid" ] || [ "$p" = "$proxy_pid" ] || wait "$p" || true
	done
}
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
refuse() { if grep -q -- "$2" "$work/$1.log"; then fail "$1: did not expect \"$2\""; fi; }

say "step 1: max_datagram granted, both ends switch, the map arrives through ${loss}% loss"
start_proxy granted 1
run_bots granted 10
stop_proxy granted
for i in $(seq 1 10); do
	b=granted-$i
	expect "$b" "max_datagram 1200 granted"
	expect "$b" "transport: sends datagrams up to 1200 B with 64 reliables in flight; accepts up to 1200 B"
	expect "$b" "map scf.lvl ready ($map_bytes bytes)"
	refuse "$b" "disconnected:"
	refuse "$b" "panicked"
done
down=$(stat granted down largest)
lost=$(stat granted down dropped_over_512)
[ "$down" -gt 512 ] || fail "granted: the zone's largest datagram was $down B; it did not switch"
[ "$down" -le 1200 ] || fail "granted: the zone sent a $down B datagram, over the 1200 B grant"
[ "$lost" -gt 0 ] || fail "granted: no datagram over 512 B was lost, so no large one was resent; run again"
say "   zone's largest datagram $down B; $lost of its datagrams over 512 B were dropped and resent"

say "step 2: --no-extensions clients keep the classic limits"
start_proxy classic 2
run_bots classic 3 --no-extensions
stop_proxy classic
for i in $(seq 1 3); do
	b=classic-$i
	refuse "$b" "max_datagram"
	expect "$b" "transport: sends datagrams up to 512 B with 24 reliables in flight"
	expect "$b" "map scf.lvl ready ($map_bytes bytes)"
	refuse "$b" "disconnected:"
	refuse "$b" "panicked"
done
down=$(stat classic down largest)
[ "$down" -le 512 ] || fail "classic: the zone sent a $down B datagram to a classic client"
say "   zone's largest datagram $down B; $(stat classic down dropped) of its datagrams dropped and resent"

say "all checks passed (logs in $work)"
