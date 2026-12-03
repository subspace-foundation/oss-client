#!/usr/bin/env bash
# End-to-end check of zstd compression (spec page compression) between oss-bot
# and a local oss-server:
#
#   1. A bot that offers compress (the default) is granted it. The zone's large
#      reliable packets reach it as COMPRESSED frames (at least the arena
#      settings packet), and they shrink: the frames on the wire must be under
#      half the size of the packets inside. The scf arena's map still arrives
#      whole and passes the session's checksum; maps keep their zlib.
#   2. A --no-extensions bot gets no grant and no COMPRESSED frame, and the
#      same map.
#   3. With Extensions:Compress = 0 in the zone, a bot that offers compress is
#      not granted it and gets no COMPRESSED frame.
#
# Usage: scripts/compress-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout (default: ../oss-server beside this
#                   repository), with oss-core beside it as it expects
#   COMPRESS_E2E_PORT  the zone's port (default 5380; the zone also uses the
#                   port after it)
# Needs cargo. Exits non-zero on the first failed check.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/compress-e2e.XXXXXX")}
port=${COMPRESS_E2E_PORT:-5380}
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

server_pid=
stop_server() {
	[ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
	server_pid=
}
trap stop_server EXIT

# start_zone <name> <extra [Extensions] lines>: a fresh copy of the default
# zone on $port, with the given settings added to its [Extensions].
start_zone() {
	local zone=$work/$1-zone
	rm -rf "$zone"
	cp -R "$server_src/zone" "$zone"
	sed -i.orig -e "s/^Port = 5000$/Port = $port/" "$zone/conf/global.conf"
	grep -q "^Port = $port$" "$zone/conf/global.conf" || fail "could not set the zone's port"
	if [ -n "$2" ]; then
		sed -i.orig2 -e "s/^\[Extensions\]$/[Extensions]\\
$2/" "$zone/conf/global.conf"
		grep -q "^$2$" "$zone/conf/global.conf" || fail "could not set $2"
	fi
	printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"
	map_bytes=$(wc -c <"$zone/arenas/scf/scf.lvl" | tr -d ' ')
	"$server" --zone "$zone" >"$work/$1-zone.log" 2>&1 &
	server_pid=$!
	for _ in $(seq 1 100); do
		grep -qi "listening" "$work/$1-zone.log" 2>/dev/null && return 0
		kill -0 "$server_pid" 2>/dev/null || fail "oss-server exited; see $work/$1-zone.log"
		sleep 0.1
	done
	fail "oss-server did not start; see $work/$1-zone.log"
}

# run_bot <name> <args...>: one bot in the scf arena, with an empty map cache,
# until it is done; it logs to <name>.log.
run_bot() {
	local name=$1
	shift
	rm -rf "$work/$name-maps"
	"$bot" --server "127.0.0.1:$port" --name "Zstd-$name" --new-user -v \
		--arena scf --map-cache "$work/$name-maps" --duration 8 "$@" \
		>"$work/$name.log" 2>&1 || true
}
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
refuse() { if grep -q -- "$2" "$work/$1.log"; then fail "$1: did not expect \"$2\""; fi; }
# figure <name> <n>: the n-th number on the bot's "compressed:" line.
figure() { grep -o 'compressed: .*' "$work/$1.log" | tail -n 1 | grep -o '[0-9][0-9]*' | sed -n "$2p"; }

say "step 1: compress granted; large reliables arrive compressed and smaller"
start_zone granted ""
run_bot granted
stop_server
expect granted "compress zstd granted"
expect granted "map scf.lvl ready ($map_bytes bytes)"
expect granted "compressed: "
refuse granted "disconnected:"
refuse granted "panicked"
frames=$(figure granted 1)
wire=$(figure granted 2)
raw=$(figure granted 3)
[ "${frames:-0}" -ge 1 ] || fail "granted: no COMPRESSED frame arrived"
[ $((wire * 2)) -lt "$raw" ] || fail "granted: $frames frames were $wire B on the wire for $raw B; they did not shrink by half"
say "   $frames COMPRESSED frames: $wire B on the wire for $raw B"

say "step 2: a --no-extensions bot gets nothing compressed"
start_zone classic ""
run_bot classic --no-extensions
stop_server
refuse classic "compress zstd granted"
expect classic "compressed: 0 frames in"
expect classic "map scf.lvl ready ($map_bytes bytes)"
refuse classic "disconnected:"
refuse classic "panicked"

say "step 3: with Extensions:Compress = 0 nothing is granted or compressed"
start_zone off "Compress = 0"
run_bot off
stop_server
refuse off "compress zstd granted"
expect off "compressed: 0 frames in"
expect off "map scf.lvl ready ($map_bytes bytes)"
refuse off "panicked"

say "all checks passed (logs in $work)"
