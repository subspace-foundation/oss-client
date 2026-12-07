#!/usr/bin/env bash
# End-to-end check of pack_list (spec page extension-packet 0.8.0, "PACK_LIST")
# between oss-bot and a local oss-server whose catalog holds 24 packs, far more
# than fit in one CAPS_ACK frame:
#
#   1. A bot that offers pack_list (the default) gets the whole list in
#      PACK_LIST frames, downloads all 24 packs and checks each one, with a
#      granted max_datagram, and again from a zone with MaxDatagram = 0, so
#      the frames are at most 480 bytes.
#   2. A bot that does not offer it (--no-pack-list) still gets the packs that
#      fit in CAPS_ACK, and the zone logs that it left the rest out.
#
# The packs are made here with oss-pack from its blank template, with invented
# ids example.list-01 to example.list-24.
#
# Usage: scripts/pack-list-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout (default: ../oss-server beside this
#                   repository), with oss-core beside it as it expects
#   PACKLIST_E2E_PORT  the zone's port (default 5380; the zone also uses the
#                   port after it)
# Needs cargo. Exits non-zero on the first failed check.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/pack-list-e2e.XXXXXX")}
port=${PACKLIST_E2E_PORT:-5380}
count=24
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

# make_zone <name> <MaxDatagram>: the stock zone, this port, a catalog of
# $count optional packs and nothing else, and the given max_datagram ceiling
# (empty: the zone's default).
make_zone() {
	local zone=$work/$1
	rm -rf "$zone"
	cp -R "$server_src/zone" "$zone"
	sed -i.orig -e "s/^Port = 5000$/Port = $port/" "$zone/conf/global.conf"
	grep -q "^Port = $port$" "$zone/conf/global.conf" || fail "could not set the zone's port"
	printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"
	rm -rf "$zone/packs"
	mkdir -p "$zone/packs"
	local list=
	for i in $(seq -f '%02g' 1 "$count"); do
		cp "$work/zips/example.list-$i-0.1.0.zip" "$zone/packs/"
		list="$list${list:+, }example.list-$i 0.1.0"
	done
	# The stock file has these keys commented out; set them in place.
	sed -i.orig -e "s/^; Optional = example.voice-menu 1.0.0$/Optional = $list/" "$zone/conf/global.conf"
	grep -q "^Optional = example.list-01 " "$zone/conf/global.conf" || fail "could not set the catalog"
	if [ -n "$2" ]; then
		sed -i.orig -e "s/^; MaxDatagram = 1200$/MaxDatagram = $2/" "$zone/conf/global.conf"
		grep -q "^MaxDatagram = $2$" "$zone/conf/global.conf" || fail "could not set MaxDatagram"
	fi
}

say "making $count packs with oss-pack"
rm -rf "$work/src" "$work/zips"
mkdir -p "$work/src" "$work/zips"
for i in $(seq -f '%02g' 1 "$count"); do
	"$packer" new blank "$work/src/list-$i" --id "example.list-$i" >/dev/null
	"$packer" pack "$work/src/list-$i" -o "$work/zips/example.list-$i-0.1.0.zip" >/dev/null
done
[ "$(ls "$work/zips" | wc -l | tr -d ' ')" = "$count" ] || fail "oss-pack did not make $count zips"

server_pid=
stop_server() {
	[ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
	server_pid=
}
trap stop_server EXIT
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
# run_bot <log name> <args...>: one bot with an empty pack cache.
run_bot() {
	local name=$1
	shift
	rm -rf "$work/$name-packs"
	"$bot" --server "127.0.0.1:$port" --name "List-$name" --new-user -v \
		--pack-cache "$work/$name-packs" --duration 10 "$@" >"$work/$name.log" 2>&1 || true
}
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
refuse() { if grep -q -- "$2" "$work/$1.log"; then fail "$1: did not expect \"$2\""; fi; }
ready() { grep -c "pack example.list-[0-9]* 0.1.0 ready (downloaded)" "$work/$1.log" || true; }

say "step 1: pack_list granted with max_datagram: all $count packs listed and downloaded"
make_zone zone-large ""
start_server zone-large
run_bot large
stop_server
expect large "max_datagram 1200 granted"
expect large "$count pack(s) listed"
refuse large "inactive"
refuse large "panicked"
n=$(ready large)
[ "$n" = "$count" ] || fail "large: $n of $count packs ready (see $work/large.log)"
say "   $n packs ready"

say "step 2: pack_list granted without max_datagram: 480-byte frames, all $count packs"
make_zone zone-small 0
start_server zone-small
run_bot small
expect small "max_datagram not granted"
expect small "$count pack(s) listed"
n=$(ready small)
[ "$n" = "$count" ] || fail "small: $n of $count packs ready (see $work/small.log)"
say "   $n packs ready"

say "step 3: a client without pack_list gets the packs that fit in CAPS_ACK"
run_bot old --no-pack-list
stop_server
refuse old "pack(s) listed"
n=$(ready old)
[ "$n" -gt 0 ] && [ "$n" -lt "$count" ] || fail "old: $n packs ready, expected some but not all"
grep -q "did not offer pack_list; pack left out" "$work/zone-small.log" ||
	fail "the zone did not log the packs it left out for the old client"
say "   $n of $count packs offered and ready"

say "all checks passed (logs in $work)"
