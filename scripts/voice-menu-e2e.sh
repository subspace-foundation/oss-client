#!/usr/bin/env bash
# End-to-end check of the Voice Menu pack (examples/voice-menu.zip) against a
# local oss-server, with headless oss-bot clients that run the pack's script:
#
#   1. Two clients holding the pack, and a classic client without it, are in
#      one arena. One opens the menu (F3) and asks for clip 2: both pack
#      holders play sounds/clip2.wav; the classic client gets nothing and
#      stays connected.
#   2. An empty pack cache downloads the pack once; a reconnect with the same
#      hash takes it from the cache.
#   3. A version bump (1.0.2) is downloaded again.
#
# An archive that does not match the hash the zone listed stays inactive; a
# zone cannot be made to send one (oss-server keeps the bytes it hashed), so
# that case is tested against a scripted zone in oss-session's login_flow
# tests instead (a_bad_or_missing_pack_is_inactive_and_the_player_flies_on).
#
# Usage: scripts/voice-menu-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout (default: ../oss-server beside this
#                   repository), with oss-core beside it as it expects
#   VOICE_E2E_PORT  the zone's port (default 5350)
# Needs cargo, zip and unzip. Exits non-zero on the first failed check.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/voice-menu-e2e.XXXXXX")}
port=${VOICE_E2E_PORT:-5350}
addr=127.0.0.1:$port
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
mkdir -p "$zone/packs"
# The zone's port, the pack in its catalog, and logins for anyone.
sed -i.orig -e "s/^Port = 5000$/Port = $port/" \
	-e 's/^; Optional = example.voice-menu 1.0.0$/Optional = example.voice-menu 1.0.1/' \
	"$zone/conf/global.conf"
grep -q "^Optional = example.voice-menu 1.0.1$" "$zone/conf/global.conf" ||
	fail "could not offer the pack in $zone/conf/global.conf"
cp "$repo/examples/voice-menu.zip" "$zone/packs/example.voice-menu-1.0.1.zip"
printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"

server_pid=
start_zone() {
	"$server" --zone "$zone" >"$work/zone-$1.log" 2>&1 &
	server_pid=$!
	for _ in $(seq 1 100); do
		grep -qi "listening" "$work/zone-$1.log" 2>/dev/null && return 0
		kill -0 "$server_pid" 2>/dev/null || fail "oss-server exited; see $work/zone-$1.log"
		sleep 0.1
	done
	sleep 2
}
stop_zone() {
	[ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
	server_pid=
}
trap stop_zone EXIT

# run_bot <log> <name> <args...>: one bot, in the background.
run_bot() {
	local log=$1 name=$2
	shift 2
	"$bot" --server "$addr" --name "$name" --new-user -v "$@" \
		>"$work/$log.log" 2>&1 &
}
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
refuse() { if grep -q -- "$2" "$work/$1.log"; then fail "$1: did not expect \"$2\""; fi; }

say "step 1: two pack holders hear clip 2; a classic client is unaffected"
start_zone 1
rm -rf "$work/cache-a" "$work/cache-b"
run_bot listener Voice-Listener --pack-cache "$work/cache-a" --duration 10
run_bot classic Voice-Classic --no-extensions --duration 10
sleep 1
run_bot asker Voice-Asker --pack-cache "$work/cache-b" --key 3:F3 --key 3.5:2 --duration 8
wait_bots() { for p in $(jobs -p); do [ "$p" = "$server_pid" ] || wait "$p" || true; done; }
wait_bots
expect listener "pack example.voice-menu 1.0.1 ready (downloaded)"
# The pack prints no key hint any more (oss-client#423); F3 then 2
# below playing clip 2 shows the key was bound.
refuse asker "Voice Menu: press"
expect asker "pack example.voice-menu plays sounds/clip2.wav"
expect listener "pack example.voice-menu plays sounds/clip2.wav"
refuse listener "plays sounds/clip1.wav"
refuse listener "plays sounds/clip3.wav"
refuse classic "pack example.voice-menu"
refuse classic "disconnected:"
expect classic "time is up"
for b in listener asker classic; do refuse "$b" "panicked"; done

say "step 2: the same hash comes from the cache on a reconnect"
run_bot again Voice-Listener --pack-cache "$work/cache-a" --duration 4
wait_bots
expect again "pack example.voice-menu 1.0.1 ready (from the cache)"
stop_zone

say "step 3: a version bump is downloaded again"
v2=$work/v102
rm -rf "$v2" && mkdir -p "$v2" && (cd "$v2" && unzip -q "$repo/examples/voice-menu.zip")
sed -i.orig 's/^version = "1.0.1"$/version = "1.0.2"/' "$v2/manifest.toml"
rm "$v2/manifest.toml.orig"
(cd "$v2" && zip -q -X -r "$zone/packs/example.voice-menu-1.0.2.zip" manifest.toml scripts sounds)
sed -i.v1 's/^Optional = example.voice-menu 1.0.1$/Optional = example.voice-menu 1.0.2/' \
	"$zone/conf/global.conf"
start_zone 3
run_bot bumped Voice-Listener --pack-cache "$work/cache-a" --duration 4
wait_bots
expect bumped "pack example.voice-menu 1.0.2 ready (downloaded)"
stop_zone

say "all checks passed (logs in $work)"
