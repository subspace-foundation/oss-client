#!/usr/bin/env bash
# Runs the Lua language server (LuaLS) over every pack script in this
# repository with the editor stubs, laid out as `oss_pack::luals::write` lays
# them out: the stubs in .luals/ and the settings in .luarc.json. A name the
# stubs do not define (an undefined global or field), or a call that does not
# fit them, fails the check. CI's `luals` job runs it; see crates/oss-pack/luals/.
#
#   template and example packs    client stubs
#   crates/oss-pack/luals/check/client   client stubs (calls the whole API)
#   crates/oss-pack/luals/check/server   server stubs (calls the whole API)
#   crates/oss-pack/luals/check/bad      client stubs; must have a problem on
#                                        each line with a `bad:` comment, no other
#
# Usage: scripts/luals-check.sh <lua-language-server>
set -euo pipefail

luals=${1:?usage: scripts/luals-check.sh <lua-language-server>}
repo=$(cd "$(dirname "$0")/.." && pwd)
stubs=$repo/crates/oss-pack/luals
work=$(mktemp -d "${TMPDIR:-/tmp}/luals-check.XXXXXX")
trap 'rm -rf "${work:?}"' EXIT

failed=0
check() { # check <name> <folder> <client|server>
	local name=$1 src=$2 kind=$3 dir=$work/$1
	mkdir -p "$dir/.luals"
	cp -R "$src/scripts" "$dir/"
	cp "$stubs/sandbox.lua" "$stubs/$kind.lua" "$dir/.luals/"
	cp "$stubs/luarc.json" "$dir/.luarc.json"
	local out
	out=$("$luals" --check="$dir" --checklevel=Warning --logpath="$dir/.log" 2>&1) || true
	if grep -q 'no problems found' <<<"$out"; then
		printf 'ok    %s\n' "$name"
	else
		printf 'FAIL  %s\n%s\n' "$name" "$out"
		cat "$dir/.log/check.json" 2>/dev/null || true
		failed=1
	fi
}

for d in "$repo"/crates/oss-pack/templates/*/ "$repo"/examples/*/; do
	[ -f "$d/scripts/main.lua" ] && check "$(basename "$d")" "$d" client
done
check check-client "$stubs/check/client" client
check check-server "$stubs/check/server" server

# And one that must fail, so a check that sees nothing cannot pass.
saved=$failed
failed=0
check check-bad "$stubs/check/bad" client >"$work/bad.txt"
if [ "$failed" = 0 ]; then
	printf 'FAIL  check-bad: the language server found nothing wrong with it\n'
	saved=1
else
	# The lines the language server found a problem on (it colours its
	# output), against the lines marked as bad: the same set, every run.
	found=$(sed $'s/\033\\[[0-9;]*m//g' "$work/bad.txt" |
		sed -n -E 's#^.*/check-bad/scripts/main\.lua:([0-9]+):[0-9]+ \[(Warning|Error)\].*#\1#p' |
		sort -nu | tr '\n' ' ')
	want=$(grep -n -- '-- bad:' "$stubs/check/bad/scripts/main.lua" | cut -d: -f1 |
		sort -nu | tr '\n' ' ')
	if [ "$found" = "$want" ]; then
		printf 'ok    check-bad (fails as it must, on lines %s)\n' "$found"
	else
		printf 'FAIL  check-bad: problems on lines [%s], expected on lines [%s]\n' "$found" "$want"
		cat "$work/bad.txt"
		saved=1
	fi
fi
exit $saved
