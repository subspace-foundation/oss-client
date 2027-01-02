#!/usr/bin/env bash
# End-to-end check of pack settings (spec page `pack-settings`) with Time
# Trial (examples/time-trial.zip) against a local oss-server running the
# `packsettings` module, with headless oss-bot clients that run the pack:
#
#   1. A racer without staff rights is in the arena; it gets the zone's
#      (empty) settings and may not configure them.
#   2. A staff login enters, opens Setup (F9: the course editor has F8), lays
#      two gates (A) and saves (S twice): the zone accepts the change, writes
#      it to disk, and the racer's Time Trial gets the new course at once.
#   3. A player entering afterwards gets the course on entry.
#   4. After a restart the zone still has it.
#
# Usage: scripts/pack-settings-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout (default: ../oss-server beside this
#                   repository) with the packsettings module, and oss-core
#                   beside it as it expects
#   SETTINGS_E2E_PORT  the zone's port (default 5360)
# Needs cargo. Exits non-zero on the first failed check.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/pack-settings-e2e.XXXXXX")}
port=${SETTINGS_E2E_PORT:-5360}
addr=127.0.0.1:$port
arena=trial
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/examples/time-trial/manifest.toml")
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
grep -q "^packsettings$" "$zone/conf/modules.conf" ||
	fail "the zone in $server_src has no packsettings module"
mkdir -p "$zone/packs"
# The zone's port and Time Trial in its catalog.
sed -i.orig -e "s/^Port = 5000$/Port = $port/" \
	-e "s/^; Optional = example.voice-menu 1.0.0$/Optional = foundation.time-trial $version/" \
	"$zone/conf/global.conf"
grep -q "^Optional = foundation.time-trial $version$" "$zone/conf/global.conf" ||
	fail "could not offer the pack in $zone/conf/global.conf"
cp "$repo/examples/time-trial.zip" "$zone/packs/foundation.time-trial-$version.zip"
# Anyone may log in; the invented login `keeper` (password `x`) is staff: an
# smod, whose group may change packs' zone settings.
printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n[Users]\nkeeper = ed2e7ed23c22c5651ce22dffe5a737e2\n' \
	>"$zone/conf/passwd.conf"
printf '[(global)]\nkeeper = smod\n' >"$zone/conf/staff.conf"
# The module escapes "." in file names.
stored=$zone/data/packsettings/$arena/foundation%2etime-trial.settings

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

# run_bot <log> <name> <args...>: one bot in the arena, in the background.
run_bot() {
	local log=$1 name=$2
	shift 2
	"$bot" --server "$addr" --name "$name" --arena "$arena" -v "$@" \
		>"$work/$log.log" 2>&1 &
}
wait_bots() { for p in $(jobs -p); do [ "$p" = "$server_pid" ] || wait "$p" || true; done; }
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
refuse() { if grep -q -- "$2" "$work/$1.log"; then fail "$1: did not expect \"$2\""; fi; }

say "steps 1-2: staff set up a course; the racer in the arena gets it at once"
start_zone 1
rm -rf "$work/cache-racer" "$work/cache-keeper"
run_bot racer Trial-Racer --new-user --pack-cache "$work/cache-racer" --duration 14
sleep 2
run_bot keeper keeper --password x --pack-cache "$work/cache-keeper" \
	--ship 1 --manoeuvre stationary \
	--key 3:F9 --key 3.5:A --key 4:A --key 4.5:S --key 5:S --duration 9
wait_bots
expect racer "pack foundation.time-trial $version ready"
expect racer "pack settings for pack_idx [0-9]*: revision 0, 0 key(s)$"
refuse racer "may configure"
expect keeper "pack settings for pack_idx [0-9]*: revision 0, 0 key(s), may configure"
expect keeper "pack foundation.time-trial configures the zone's settings: course.1"
expect keeper "pack settings change for pack_idx [0-9]*: ok"
expect keeper "Time Trial: zone course saved"
expect racer "pack settings for pack_idx [0-9]*: revision 1, 1 key(s)$"
expect racer "Time Trial: the zone has 1 course(s) here: Course 1, 2 gates"
expect zone-1 "pack settings written"
[ -f "$stored" ] || fail "no settings file at $stored"
grep -q "v1|Course 1|" "$stored" || fail "$stored does not hold the course"
for b in racer keeper; do refuse "$b" "panicked"; done

say "step 3: a player entering afterwards gets the course on entry"
run_bot late Trial-Late --new-user --pack-cache "$work/cache-racer" --duration 5
wait_bots
expect late "pack settings for pack_idx [0-9]*: revision 1, 1 key(s)$"
expect late "Time Trial: the zone has 1 course(s) here: Course 1, 2 gates"
stop_zone

say "step 4: the course survives a restart"
start_zone 2
run_bot after Trial-After --new-user --pack-cache "$work/cache-racer" --duration 5
wait_bots
expect after "pack settings for pack_idx [0-9]*: revision 1, 1 key(s)$"
expect after "Time Trial: the zone has 1 course(s) here: Course 1, 2 gates"
stop_zone

say "all checks passed (logs in $work)"
