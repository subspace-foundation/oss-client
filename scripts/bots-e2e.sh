#!/usr/bin/env bash
# End-to-end check of the Bots pack (packs/bots.zip) against a local
# oss-server with the `bots` module (bots 0.2.0), which starts real oss-bot bots:
#
#   1. A staff player holding the pack opens the window (B) and adds two
#      bots with its keys, both on team 1: a roaming Spider the zone names,
#      and an idle Spider. Both bot programs log in on their one-time passes,
#      enter the arena, and the staff player's window lists them playing.
#   1b. (#540) The staff player gives team 1 a size of 1 (M): the zone
#      places the bots again, one steps aside, and the window says so. A
#      size of 0 then removes it, and the window says all its bots can play.
#   2. A player without the managebots capability opens the window and
#      presses A and D: its window is read only, so nothing is added. (The
#      zone's own refusal of such a request is tested in oss-server.)
#   3. The staff player removes them all (X, Y): the zone stops both bot
#      programs and the window's list is empty again.
#
# Usage: scripts/bots-e2e.sh [workdir]
#   OSS_SERVER_DIR  an oss-server checkout with the bots module (default:
#                   ../oss-server beside this repository), with oss-core
#                   beside it as it expects
#   BOTS_E2E_PORT   the zone's port (default 5380)
# Needs cargo. Exits non-zero on the first failed check.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
server_src=$(cd "${OSS_SERVER_DIR:-$repo/../oss-server}" && pwd)
work=${1:-$(mktemp -d "${TMPDIR:-/tmp}/bots-e2e.XXXXXX")}
port=${BOTS_E2E_PORT:-5380}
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
grep -q "^bots$" "$zone/conf/modules.conf" || fail "the zone does not load the bots module"
sed -i.orig -e "s/^Port = 5000$/Port = $port/" \
	-e 's/^; Optional = example.voice-menu 1.0.0$/Optional = foundation.bots 2.4.2/' \
	-e "s|^; Program = /path/to/oss-bot$|Program = $bot|" \
	"$zone/conf/global.conf"
grep -q "^Optional = foundation.bots 2.4.2$" "$zone/conf/global.conf" ||
	fail "could not offer the pack in $zone/conf/global.conf"
grep -q "^Program = $bot$" "$zone/conf/global.conf" || fail "could not set Bots:Program"
cp "$repo/packs/bots.zip" "$zone/packs/foundation.bots-2.4.2.zip"
# The staff player logs in with a password the zone checks, and staff.conf
# puts it in smod, which has managebots. Anyone else gets in unchecked, in
# the default group, which has not. (The hash is auth_file's: MD5 of the
# lower-case name and the password in a 56-byte record.)
staff_pw=e2e-staff-password
staff_hash=$(python3 -c 'import hashlib,sys
m=bytearray(56); n=sys.argv[1].lower().encode("latin-1")[:23]; p=sys.argv[2].encode("latin-1")[:31]
m[:len(n)]=n; m[24:24+len(p)]=p; print(hashlib.md5(m).hexdigest())' Bots-Staff "$staff_pw")
printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n[Users]\nBots-Staff = %s\n' "$staff_hash" >"$zone/conf/passwd.conf"
printf '[(global)]\nBots-Staff = smod\n' >>"$zone/conf/staff.conf"

"$server" --zone "$zone" >"$work/zone.log" 2>&1 &
server_pid=$!
trap 'kill "$server_pid" 2>/dev/null || true; pkill -f -- "--server $addr" 2>/dev/null || true' EXIT
for _ in $(seq 1 100); do
	grep -qi "listening" "$work/zone.log" 2>/dev/null && break
	kill -0 "$server_pid" 2>/dev/null || fail "oss-server exited; see $work/zone.log"
	sleep 0.1
done

run_bot() { # run_bot <log> <name> <args...>
	local log=$1 name=$2
	shift 2
	"$bot" --server "$addr" --name "$name" -v "$@" >"$work/$log.log" 2>&1 &
}
expect() { grep -q -- "$2" "$work/$1.log" || fail "$1: expected \"$2\" (see $work/$1.log)"; }
count() { grep -c -- "$2" "$work/$1.log" || true; }

say "staff add two bots from the window, then remove them all"
# B opens the window. A, 3, T, 1, T, D: a Spider (roam, the default) on
# team 1, named by the zone. A, R four times (roam, chase, patrol, guard,
# idle), D: an idle Spider (the ship and team stay picked) on team 1.
# M, T, 1, T, S, 1, S, D gives team 1 a size of 1; M, T, 1, T, S, 0, S, D
# removes it. Then X, Y removes every bot. (oss-bot holds a pack's key capture until it
# is released; the game client gives the keys back after four idle seconds,
# and B or a click takes them again.)
run_bot staff Bots-Staff --password "$staff_pw" --duration 26 \
	--key 2:B --key 2.4:A --key 2.6:3 --key 2.7:T --key 2.8:1 --key 2.9:T --key 3:D \
	--key 3.4:A --key 3.5:R --key 3.6:R --key 3.7:R --key 3.8:R --key 4:D \
	--key 14:M --key 14.2:T --key 14.4:1 --key 14.6:T --key 14.8:S --key 15:1 --key 15.2:S --key 15.4:D \
	--key 18:M --key 18.2:T --key 18.4:1 --key 18.6:T --key 18.8:S --key 19:0 --key 19.2:S --key 19.4:D \
	--key 22:X --key 22.3:Y
sleep 11
expect zone "bot added"
expect zone "bot logged in"
[ "$(count zone "bot logged in")" -ge 2 ] || fail "two bots should have logged in (see $work/zone.log)"
pgrep -f -- "--server $addr --name Kestrel" >/dev/null || fail "the Kestrel bot program is not running"
pgrep -f -- "--server $addr --name Sparrow" >/dev/null || fail "the Sparrow bot program is not running"
# The zone hands a bot its one-time pass in OSS_BOT_PASSWORD: no bot's
# command line, which any local user can list, carries it.
if pgrep -f -- "--server $addr --name (Kestrel|Sparrow) .*--password" >/dev/null; then
	fail "a bot's pass is on its command line"
fi

say "a player without the right is refused"
run_bot plain Bots-Plain --duration 6 --key 2:B --key 2.4:A --key 2.6:D
sleep 7
[ "$(count zone "bot added")" -eq 2 ] || fail "only the staff player's two bots should be added"
[ "$(pgrep -f -- "--server $addr --name" | wc -l | tr -d ' ')" -eq 3 ] ||
	{ pgrep -fl -- "--server $addr --name" >&2; fail "expected the staff player and two bots running"; }

expect staff "Bots: Adding a bot..."

say "a team size of 1 puts one of team 1's two bots aside, and 0 removes it"
expect staff "Bots: Team 1 fields 1 player now."
expect staff "Bots: Team 1, size 1: 1 bot plays, 1 steps aside"

sleep 6
expect staff "Bots: Team 1 has no size now: all its bots can play."
expect staff "Bots: All bots removed."
expect zone "bot removed"
[ "$(count zone "bot removed")" -ge 2 ] || fail "both bots should be removed (see $work/zone.log)"
sleep 1
if pgrep -f -- "--server $addr --name Kestrel" >/dev/null; then fail "Kestrel still runs"; fi
if pgrep -f -- "--server $addr --name Sparrow" >/dev/null; then fail "Sparrow still runs"; fi
say "ok ($work)"
