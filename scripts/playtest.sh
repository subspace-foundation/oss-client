#!/usr/bin/env bash
# A local play test: a zone of your own with seven example packs on offer
# (Voice Menu, Arena Clock, Chimes, Kill Streak, Zone Commands, Lighting and
# Time Trial, all optional) and extended positions on, two bots flying in it,
# and the graphical client joined to it, so the new pieces can be tried by
# hand.
#
#   1. builds oss-server and oss-bot, and oss-client unless --no-client
#      (release);
#   2. copies oss-server's sample zone into the work directory, offers
#      the zips in examples/ in its catalog and turns on positions_ext;
#   3. starts the zone and two bots that fly and shoot at random (one of them
#      asks the Voice Menu for a clip every half minute), then the client;
#   4. prints what to try and where things are;
#   5. stops the zone and the bots when the client is closed.
#
# Usage: scripts/playtest.sh [options] [workdir] [-- <client options>]
#   --classic            Start the client with --no-extensions: the zone's
#                        original protocol, to compare with (F12's net graph
#                        shows which position encoding arrives)
#   --pack-dev           Also load a copy of examples/voice-menu into the
#                        client with --pack-watch: edit its Lua in the work
#                        directory and the client reloads it as you save
#   --pack-version <v>   Serve the Voice Menu as version <v> (default 1.0.1);
#                        a new version is downloaded again, the same one comes
#                        from the cache
#   --no-client          No window: run the zone and the bots for --seconds,
#                        check they are up, and stop (the CI smoke)
#   --seconds <n>        How long --no-client runs (default 20)
#   -h, --help           This text
#
#   workdir              Where the zone, logs and caches go (default
#                        $TMPDIR/oss-playtest, kept between runs)
#   -- <client options>  Passed on to oss-client, e.g. -- --fullscreen
#   OSS_SERVER_DIR       an oss-server checkout (default: ../oss-server beside
#                        this repository), with oss-core beside it as it expects
#   PLAYTEST_PORT        the zone's port (default 5360)
#   PLAYTEST_NAME        your name in the zone (default Playtester)
#
# Exits non-zero, naming the log to read, if a build fails or the zone or a
# bot stops before the client is closed.
set -euo pipefail

usage() { sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'; }

classic=
pack_dev=
pack_version=1.0.1
no_client=
seconds=20
work=
extra=()
while [ $# -gt 0 ]; do
	case $1 in
	--)
		shift
		extra=("$@")
		break
		;;
	--classic) classic=1 ;;
	--pack-dev) pack_dev=1 ;;
	--pack-version)
		[ $# -ge 2 ] || { echo "--pack-version needs a version" >&2; exit 2; }
		pack_version=$2
		shift
		;;
	--no-client) no_client=1 ;;
	--seconds)
		[ $# -ge 2 ] || { echo "--seconds needs a number" >&2; exit 2; }
		seconds=$2
		shift
		;;
	-h | --help)
		usage
		exit 0
		;;
	-*)
		echo "unknown option $1 (see --help)" >&2
		exit 2
		;;
	*) work=$1 ;;
	esac
	shift
done
case $pack_version in
[0-9]*.[0-9]*.[0-9]*) ;;
*)
	echo "--pack-version: expected a version like 1.0.2, not $pack_version" >&2
	exit 2
	;;
esac
case $seconds in
'' | *[!0-9]*)
	echo "--seconds: expected a whole number, not $seconds" >&2
	exit 2
	;;
esac

repo=$(cd "$(dirname "$0")/.." && pwd)
server_dir=${OSS_SERVER_DIR:-$repo/../oss-server}
[ -d "$server_dir/zone" ] || {
	echo "no oss-server checkout at $server_dir (set OSS_SERVER_DIR)" >&2
	exit 1
}
server_src=$(cd "$server_dir" && pwd)
work=${work:-${TMPDIR:-/tmp}/oss-playtest}
port=${PLAYTEST_PORT:-5360}
name=${PLAYTEST_NAME:-Playtester}
addr=127.0.0.1:$port
mkdir -p "$work"
work=$(cd "$work" && pwd)

say() { printf '== %s\n' "$*"; }
fail() {
	printf 'FAIL: %s\n' "$*" >&2
	exit 1
}

# build <dir> <log> <packages...>: a release build, its output in the log.
build() {
	local dir=$1 log=$2
	shift 2
	local args=()
	for p in "$@"; do args+=(-p "$p"); done
	if ! (cd "$dir" && cargo build --release "${args[@]}") >"$work/$log" 2>&1; then
		tail -n 15 "$work/$log" >&2
		fail "building $* in $dir failed (see $work/$log). Both checkouts build against the oss-core beside them: is it up to date (git -C $(dirname "$dir")/oss-core pull)?"
	fi
}

say "building (release; the first build takes a few minutes, logs in $work)"
if [ -n "$no_client" ]; then
	build "$repo" build-client.log oss-bot
else
	build "$repo" build-client.log oss-bot oss-client
fi
build "$server_src" build-server.log oss-server
bot=${CARGO_TARGET_DIR:-$repo/target}/release/oss-bot
client=${CARGO_TARGET_DIR:-$repo/target}/release/oss-client
server=${CARGO_TARGET_DIR:-$server_src/target}/release/oss-server
[ -x "$bot" ] || fail "no oss-bot at $bot"
[ -x "$server" ] || fail "no oss-server at $server"
[ -n "$no_client" ] || [ -x "$client" ] || fail "no oss-client at $client"

say "setting up the zone in $work/zone (port $port)"
zone=$work/zone
# A fresh copy of the sample zone each run, but its data folder (the zone's
# OpenSec key among it) is kept: a client that pinned the key last run would
# refuse a new one.
rm -rf "$work/zone-data"
[ ! -d "$zone/data" ] || mv "$zone/data" "$work/zone-data"
rm -rf "$zone"
cp -R "$server_src/zone" "$zone"
[ ! -d "$work/zone-data" ] || mv "$work/zone-data" "$zone/data"
mkdir -p "$zone/packs"
# The other example packs, at the version their folder says: each is copied
# into the zone's packs/ under the name the zone looks for.
others=(arena-clock chimes kill-streak zone-commands lighting time-trial)
offered="example.voice-menu $pack_version"
for p in "${others[@]}"; do
	id=$(sed -n 's/^pack_id = "\(.*\)"$/\1/p' "$repo/examples/$p/manifest.toml")
	ver=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/examples/$p/manifest.toml")
	[ -n "$id" ] && [ -n "$ver" ] || fail "no pack_id or version in examples/$p/manifest.toml"
	cp "$repo/examples/$p.zip" "$zone/packs/$id-$ver.zip"
	offered="$offered, $id $ver"
done
sed -i.orig -e "s/^Port = 5000$/Port = $port/" \
	-e "s/^; Optional = example.voice-menu 1.0.0$/Optional = $offered/" \
	-e 's/^; PositionsExt = 1$/PositionsExt = 1/' \
	"$zone/conf/global.conf"
grep -q "^Port = $port$" "$zone/conf/global.conf" ||
	fail "could not set the port in $zone/conf/global.conf"
grep -q "^Optional = $offered$" "$zone/conf/global.conf" ||
	fail "could not offer the packs in $zone/conf/global.conf"
grep -q "^PositionsExt = 1$" "$zone/conf/global.conf" ||
	fail "could not turn on positions_ext in $zone/conf/global.conf"
pack_zip=$zone/packs/example.voice-menu-$pack_version.zip
if [ "$pack_version" = 1.0.1 ]; then
	cp "$repo/examples/voice-menu.zip" "$pack_zip"
else
	# The same pack under another version: unzip, change the manifest, zip.
	if ! command -v zip >/dev/null || ! command -v unzip >/dev/null; then
		fail "--pack-version needs zip and unzip"
	fi
	v=$work/voice-menu-$pack_version
	rm -rf "$v" && mkdir -p "$v" && (cd "$v" && unzip -q "$repo/examples/voice-menu.zip")
	sed -i.orig "s/^version = \"1.0.1\"$/version = \"$pack_version\"/" "$v/manifest.toml"
	rm "$v/manifest.toml.orig"
	grep -q "^version = \"$pack_version\"$" "$v/manifest.toml" ||
		fail "could not set the version in $v/manifest.toml"
	(cd "$v" && zip -q -X -r "$pack_zip" manifest.toml scripts sounds)
fi
printf '[General]\nAllowUnknown = yes\nAllowAnyLogin = yes\n' >"$zone/conf/passwd.conf"

pids=()
cleanup() {
	for p in "${pids[@]+"${pids[@]}"}"; do kill "$p" 2>/dev/null || true; done
	for p in "${pids[@]+"${pids[@]}"}"; do wait "$p" 2>/dev/null || true; done
}
trap cleanup EXIT
trap 'exit 130' INT TERM

say "starting the zone"
"$server" --zone "$zone" >"$work/zone.log" 2>&1 &
server_pid=$!
pids+=("$server_pid")
up=
for _ in $(seq 1 100); do
	grep -qi "listening" "$work/zone.log" 2>/dev/null && { up=1; break; }
	kill -0 "$server_pid" 2>/dev/null || fail "the zone stopped at start (see $work/zone.log)"
	sleep 0.1
done
[ -n "$up" ] || sleep 2

# The bots: both fly, one asks for a Voice Menu clip every 30 seconds for an hour.
keys=()
for t in $(seq 15 30 3600); do
	keys+=(--key "$t:F3" --key "$((t + 1)):$((t / 30 % 3 + 1))")
done
say "starting two bots (logs in $work)"
"$bot" --server "$addr" --name Bot-Alpha --ship 1 --fly --new-user -v \
	--pack-cache "$work/bot-packs" --chat "hello from Bot-Alpha" "${keys[@]}" \
	>"$work/bot-alpha.log" 2>&1 &
alpha_pid=$!
"$bot" --server "$addr" --name Bot-Beta --ship 3 --fly --new-user -v \
	--pack-cache "$work/bot-packs" >"$work/bot-beta.log" 2>&1 &
beta_pid=$!
pids+=("$alpha_pid" "$beta_pid")

# check_up: fail, naming the log, if the zone or a bot has stopped.
check_up() {
	kill -0 "$server_pid" 2>/dev/null || fail "the zone stopped (see $work/zone.log)"
	kill -0 "$alpha_pid" 2>/dev/null || fail "Bot-Alpha stopped (see $work/bot-alpha.log)"
	kill -0 "$beta_pid" 2>/dev/null || fail "Bot-Beta stopped (see $work/bot-beta.log)"
}

if [ -n "$no_client" ]; then
	say "running for $seconds s with no client"
	sleep "$seconds"
	check_up
	for b in alpha beta; do
		grep -q "in the arena" "$work/bot-$b.log" ||
			fail "Bot-$b never reached the arena (see $work/bot-$b.log)"
		grep -q "pack example.voice-menu $pack_version ready" "$work/bot-$b.log" ||
			fail "Bot-$b has no Voice Menu pack (see $work/bot-$b.log)"
		for id in example.arena-clock example.chimes example.kill-streak example.zone-commands example.lighting foundation.time-trial; do
			grep -q "pack $id [0-9.]* ready" "$work/bot-$b.log" ||
				fail "Bot-$b has no $id pack (see $work/bot-$b.log)"
		done
		if grep -q "panicked" "$work/bot-$b.log"; then fail "Bot-$b panicked (see $work/bot-$b.log)"; fi
	done
	if grep -q "panicked" "$work/zone.log"; then fail "the zone panicked (see $work/zone.log)"; fi
	say "zone and bots ran $seconds s and stayed up (logs in $work)"
	exit 0
fi

# The client's caches (maps and packs) and its settings folder go in the work
# directory, so a run starts from what the last run left and nothing touches
# the usual ones: the zone's key is pinned, and an identity made for it, in the
# play test's own known_servers.txt and identities.txt. The settings start as a
# copy of yours (key bindings and all), made on the first run.
export XDG_CACHE_HOME=$work/cache
user_settings=${XDG_CONFIG_HOME:-$HOME/.config}/open-subspace/oss-client.ini
export XDG_CONFIG_HOME=$work/config
settings=$XDG_CONFIG_HOME/open-subspace/oss-client.ini
if [ ! -f "$settings" ]; then
	mkdir -p "$(dirname "$settings")"
	[ ! -f "$user_settings" ] || cp "$user_settings" "$settings"
fi
# A client built into a CARGO_TARGET_DIR outside this checkout cannot find the
# checkout's graphics by walking up from itself; name them instead.
if [ -n "${CARGO_TARGET_DIR:-}" ] && [ -z "${OSS_ASSETS_DIR:-}" ]; then
	export OSS_ASSETS_DIR=$repo/assets/classic
fi
pack_cache=$XDG_CACHE_HOME/open-subspace/packs
client_args=(--server "$addr" --name "$name" --password "" --new-user --ship 1)
[ -z "$classic" ] || client_args+=(--no-extensions)
if [ -n "$pack_dev" ]; then
	dev=$work/voice-menu-dev
	if [ ! -d "$dev" ]; then
		cp -R "$repo/examples/voice-menu" "$dev"
		# A pack folder may leave out the [files] hashes, and must here: with
		# them, an edited file no longer matches and is refused.
		sed -i.orig '/^\[files\]/,$d' "$dev/manifest.toml"
		rm "$dev/manifest.toml.orig"
	fi
	client_args+=(--pack "$dev" --pack-watch)
fi
client_args+=("${extra[@]+"${extra[@]}"}")

cat <<EOF

Play test: zone $addr, you are $name, Bot-Alpha and Bot-Beta are flying.
$([ -n "$classic" ] && echo "Classic run: the client offers no extensions, so it gets no pack and no POS_EXT.")
  Voice Menu   the pack names its key in chat as it starts: F8 with the
               default keys (it prefers F3, which fires rockets). Press it,
               then 1-3 plays a clip to everyone holding the pack.
               Bot-Alpha asks for one every 30 s, so you hear them too.
  Arena Clock  a panel at the top: time in this arena, players in view.
               F9 (or the first free of F9-F11) hides and shows it.
  Chimes       tones on entering the arena, changing ship (Esc, then 1-8)
               and a player coming into view. Their volume is Pack sounds
               in the settings (Esc, then O).
  Kill Streak  a banner and a tone from your second kill without dying;
               type !streak in chat to see who is on a streak.
  Zone Commands the zone's commands on a key (F10, or the first free of
               F10-F8), if the zone sends its list. In chat, ? then Tab
               completes a command name.
  Lighting     no key: shots, mines, explosions, thrust, portals and ships
               light the walls and map objects round them.
  Time Trial   a race against the clock through gates drawn in the arena:
               fly through START, then each gate in order to the finish.
               F8 (or F9, F10) opens its course editor: A adds a gate
               where you are, D takes one off, S twice saves; two gates
               or more.
  Packs menu   Esc, then P: every pack, what it is doing, and a switch to
               turn each one off (all seven are optional here) or mute it.
  Net graph    F12 three times: ping, jitter, loss, traffic, and the
               packets carrying positions by encoding. With extensions they
               arrive as POS_EXT; with --classic as the original packets.
  Chat         Enter, type, Enter. :Bot-Alpha:hi sends privately.
  Pack cache   $pack_cache
               (this run's own; a re-run takes the pack from it)
  New version  scripts/playtest.sh --pack-version 1.0.2
               the zone serves 1.0.2 and the client downloads it again.
EOF
if [ -n "$pack_dev" ]; then
	cat <<EOF
  Pack Lua     edit $dev/scripts/
               the client reloads it when you save. It is your copy only:
               the zone still serves examples/voice-menu.zip to the bots.
EOF
else
	cat <<EOF
  Pack Lua     scripts/playtest.sh --pack-dev
               loads a copy you can edit; the client reloads it on save.
EOF
fi
cat <<EOF
  Settings     $settings
               (a copy of yours; what you save here stays here)
  Logs         $work/zone.log, bot-alpha.log, bot-beta.log, client.log
Close the client window to stop the zone and the bots.

EOF

say "starting the client"
client_status=0
"$client" "${client_args[@]}" >"$work/client.log" 2>&1 || client_status=$?
check_up
[ "$client_status" -eq 0 ] || fail "the client exited with status $client_status (see $work/client.log)"
say "client closed; stopping the zone and the bots (logs in $work)"
