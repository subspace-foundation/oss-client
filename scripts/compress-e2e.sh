#!/usr/bin/env bash
# End-to-end check of compress (spec page compression) between oss-bot and a
# local oss-server:
#
#   1. A bot that offers compress (the default) is granted zstd. The zone's
#      large reliable packets reach it as COMPRESSED frames, each smaller on the
#      wire than the packet it holds, the arena settings (type 0x0F) among them.
#      The scf arena's map still arrives as the original zlib transfer, intact,
#      and is never inside a COMPRESSED frame. No frame is dropped.
#   2. A --no-extensions bot is granted nothing and sees no COMPRESSED frame at
#      all, and gets the same map.
#
# Usage: scripts/compress-e2e.sh [workdir]
#   OSS_SERVER_DIR    an oss-server checkout (default: ../oss-server beside this
#                     repository), with oss-core beside it as it expects
#   COMPRESS_E2E_PORT the zone's port (default 5380; the zone also uses the
#                     port after it)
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

zone=$work/zone
rm -rf "$zone"
cp -R "$server_src/zone" "$zone"
sed -i.orig -e "s/^Port = 5000$/Port = $port/" "$zone/conf/global.conf"
grep -q "^Port = $port$" "$zone/conf/global.conf" || fail "could not set the zone's port"
printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"
map_bytes=$(wc -c <"$zone/arenas/scf/scf.lvl" | tr -d ' ')

server_pid=
stop_all() {
	[ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
	server_pid=
}
trap stop_all EXIT

"$server" --zone "$zone" >"$work/zone.log" 2>&1 &
server_pid=$!
for _ in $(seq 1 100); do
	grep -qi "listening" "$work/zone.log" 2>/dev/null && break
	kill -0 "$server_pid" 2>/dev/null || fail "oss-server exited; see $work/zone.log"
	sleep 0.1
done

# run_bot <name> <args...>: one bot with an empty map cache in the scf arena,
# logging the session's debug lines (each COMPRESSED frame it handles) to
# <name>.log.
run_bot() {
	local name=$1
	shift
	rm -rf "$work/$name-maps"
	RUST_LOG=info,oss_session=debug "$bot" --server "127.0.0.1:$port" --name "Zstd-$name" \
		--new-user -v --arena scf --map-cache "$work/$name-maps" --duration 8 "$@" \
		>"$work/$name.log" 2>&1 || true
}
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
refuse() { if grep -q -- "$2" "$work/$1.log"; then fail "$1: did not expect \"$2\" (see $work/$1.log)"; fi; }

say "step 1: compress granted; large reliables arrive compressed, the map as before"
run_bot granted
expect granted "compress (zstd) granted"
expect granted "COMPRESSED: packet type 0x0f, "
expect granted "map scf.lvl ready ($map_bytes bytes)"
refuse granted "COMPRESSED: packet type 0x2a"
refuse granted "dropped COMPRESSED"
refuse granted "disconnected:"
refuse granted "panicked"
# Every frame is smaller on the wire than the packet inside it.
frames=0
while read -r raw wire; do
	frames=$((frames + 1))
	[ "$wire" -lt "$raw" ] || fail "granted: a COMPRESSED frame of $wire B held only $raw B"
done < <(sed -n 's/.*COMPRESSED: packet type 0x[0-9a-f]*, \([0-9]*\) B in \([0-9]*\) B.*/\1 \2/p' \
	"$work/granted.log")
[ "$frames" -gt 0 ] || fail "granted: no COMPRESSED frame was handled"
counts=$(grep -o "compressed: [0-9]* frame(s) in, [0-9]* B on the wire for [0-9]* B" \
	"$work/granted.log" | tail -n 1)
[ -n "$counts" ] || fail "granted: the bot logged no compression counts"
read -r n wire raw < <(printf '%s\n' "$counts" | sed 's/[^0-9]\{1,\}/ /g')
[ "$n" -eq "$frames" ] || fail "granted: counted $n frames, logged $frames"
[ "$wire" -lt "$raw" ] || fail "granted: $wire B on the wire for $raw B"
say "   $n COMPRESSED frame(s): $wire B on the wire for $raw B"

say "step 2: a --no-extensions bot sees no COMPRESSED"
run_bot classic --no-extensions
refuse classic "compress (zstd) granted"
refuse classic "COMPRESSED"
refuse classic "dropped extension msg 0x06"
expect classic "compressed: 0 frame(s) in, 0 B on the wire for 0 B"
expect classic "map scf.lvl ready ($map_bytes bytes)"
refuse classic "disconnected:"
refuse classic "panicked"

say "all checks passed (logs in $work)"
