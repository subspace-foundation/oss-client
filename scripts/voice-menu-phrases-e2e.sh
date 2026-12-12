#!/usr/bin/env bash
# End-to-end check of the Voice Menu pack (packs/voice-menu.zip) against a
# local oss-server, with headless oss-bot clients that run the pack's script:
#
#   1. A spectator holding the pack presses V G H: everyone in the arena, a
#      classic client included, reads "Hi!" as that player's public chat,
#      and the pack holders play sounds/voice1/gh.wav.
#   2. The same player presses V D B: the other spectator (same team) reads
#      "Defend the base!" as team chat and plays db.wav; a player in a ship
#      (another team) hears nothing.
#   3. V then E (no such menu), and V S then a space ("vs the team": S is
#      the Self menu), send nothing: they were the start of a typed message,
#      and the pack hands "ve" and "vs" back to the chat line.
#
# Usage: scripts/voice-menu-phrases-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout with the voice module's phrases
#                   (default: ../oss-server beside this repository), with
#                   oss-core beside it as it expects
#   VOICE_E2E_PORT  the zone's port (default 5370)
# Needs cargo and zip. Exits non-zero on the first failed check.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/voice-phrases-e2e.XXXXXX")}
port=${VOICE_E2E_PORT:-5370}
addr=127.0.0.1:$port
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
server=${CARGO_TARGET_DIR:-$server_src/target}/release/oss-server
[ -x "$bot" ] || fail "no oss-bot at $bot"
[ -x "$server" ] || fail "no oss-server at $server"

zone=$work/zone
rm -rf "$zone"
cp -R "$server_src/zone" "$zone"
mkdir -p "$zone/packs"
sed -i.orig -e "s/^Port = 5000$/Port = $port/" \
	-e 's/^; Optional = example.voice-menu 1.0.0$/Optional = foundation.voice-menu 1.0.1/' \
	"$zone/conf/global.conf"
grep -q "^Optional = foundation.voice-menu 1.0.1$" "$zone/conf/global.conf" ||
	fail "could not offer the pack in $zone/conf/global.conf"
cp "$repo/packs/voice-menu.zip" "$zone/packs/foundation.voice-menu-1.0.1.zip"
printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"

"$server" --zone "$zone" >"$work/zone.log" 2>&1 &
server_pid=$!
trap 'kill "$server_pid" 2>/dev/null || true' EXIT
for _ in $(seq 1 100); do
	grep -qi "listening" "$work/zone.log" 2>/dev/null && break
	kill -0 "$server_pid" 2>/dev/null || fail "oss-server exited; see $work/zone.log"
	sleep 0.1
done

run_bot() { # run_bot <log> <name> <args...>
	local log=$1 name=$2
	shift 2
	"$bot" --server "$addr" --name "$name" --new-user -v "$@" >"$work/$log.log" 2>&1 &
}
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
refuse() { if grep -q -- "$2" "$work/$1.log"; then fail "$1: did not expect \"$2\""; fi; }

say "a global line, a team line and a typed v"
run_bot mate Voice-Mate --duration 12
run_bot enemy Voice-Enemy --ship 1 --duration 12
run_bot classic Voice-Classic --no-extensions --duration 12
sleep 1
run_bot speaker Voice-Speaker --duration 11 \
	--key 3:V --key 3.2:G --key 3.4:H \
	--key 5:V --key 5.2:D --key 5.4:B \
	--key 7:V --key 7.2:E \
	--key 8:V --key 8.2:S --key 8.4:Space
for p in $(jobs -p); do [ "$p" = "$server_pid" ] || wait "$p" || true; done

# No key hint any more (oss-client#423): V G H working shows V was bound.
refuse speaker "Voice Menu: press"
for b in speaker mate enemy classic; do expect "$b" "Voice-Speaker> Hi!"; done
for b in speaker mate enemy; do expect "$b" "plays sounds/voice1/gh.wav"; done
refuse classic "foundation.voice-menu"
for b in speaker mate; do
	expect "$b" "Voice-Speaker> Defend the base!"
	expect "$b" "plays sounds/voice1/db.wav"
done
refuse enemy "Defend the base!"
refuse enemy "db.wav"
refuse speaker "DATA 04 01 01 65"
expect speaker "fills the chat line: ve"
expect speaker "fills the chat line: vs"
refuse speaker "DATA 04 01 02 73"
for b in speaker mate enemy classic; do refuse "$b" "panicked"; done
say "all checks passed (logs in $work)"
