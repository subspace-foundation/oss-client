#!/usr/bin/env bash
# build.sh - the browser client as a static folder a zone can host next to its gateway.
#
#   web/build.sh <out>
#
#   web/build.sh --no-scripts <out>
#
# Builds oss-client for the browser (wasm32-unknown-unknown, release), runs wasm-bindgen on it,
# and puts in <out>:
#   index.html, play.css, *.mjs                    the page (wasi.mjs: the C library's host calls)
#   pkg/oss_client.js, pkg/oss_client_bg.wasm      the game
#   config.json        from config.example.json, only if <out> has none (it is the operator's)
#   build.json         the source commit (for the GPL source offer) and the wasm's size
#   LICENSE.txt, ASSETS.md
#
# Needs: the wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown) and
# wasm-bindgen-cli at the same version as the wasm-bindgen crate in Cargo.lock
# (cargo install wasm-bindgen-cli --version <that version>). The sibling oss-core checkout
# is used as for any build of this repository.
#
# Lua packs (the `scripts` feature) need the WASI SDK, version 34, for the Luau engine's C++:
# set WASI_SDK_PATH to it (see wasi-env.sh and README.md). --no-scripts builds without Lua, as
# before: packs still work, their scripts do not run.
set -euo pipefail

die() { printf 'build: %s\n' "$*" >&2; exit 1; }
scripts=true
if [ "${1:-}" = --no-scripts ]; then scripts=false; shift; fi
[ $# -eq 1 ] || die "usage: $0 [--no-scripts] <out>"
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)

want=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$repo/Cargo.lock")
have=$(wasm-bindgen --version 2>/dev/null | awk '{ print $2 }') || true
[ -n "$have" ] || die "wasm-bindgen is not installed (cargo install wasm-bindgen-cli --version $want)"
[ "$have" = "$want" ] || die "wasm-bindgen $have does not match the crate's $want (cargo install wasm-bindgen-cli --version $want)"

features=(--no-default-features)
if [ "$scripts" = true ]; then
	[ -n "${WASI_SDK_PATH:-}" ] || die "Lua needs the WASI SDK: set WASI_SDK_PATH (README.md), or pass --no-scripts"
	# shellcheck source=web/wasi-env.sh
	. "$here/wasi-env.sh"
	features=()
fi
target=${CARGO_TARGET_DIR:-$repo/target}
(cd "$repo" && cargo rustc -p oss-client --lib --release "${features[@]}" \
	--target wasm32-unknown-unknown --crate-type cdylib)
rm -rf "$out/pkg"
wasm-bindgen --target web --no-typescript --out-dir "$out/pkg" \
	"$target/wasm32-unknown-unknown/release/oss_client.wasm"

# The C library's host calls: wasm-bindgen leaves the game importing "wasi_snapshot_preview1",
# a name a browser cannot load. Each such import becomes the page's own (wasi.mjs), which reads
# the game's memory once it exists.
glue="$out/pkg/oss_client.js"
if grep -q '^import \* as import[0-9]* from "wasi_snapshot_preview1"$' "$glue"; then
	[ "$scripts" = true ] || die "the game imports WASI functions without Lua"
	sed -i.orig -E 's/^import \* as (import[0-9]+) from "wasi_snapshot_preview1"$/const \1 = wasi;/' "$glue"
	rm -f "$glue.orig"
	printf 'import { makeWasi } from "../wasi.mjs";\nconst wasi = makeWasi(() => wasm.memory);\n%s\n' "$(cat "$glue")" >"$glue"
	grep -q 'wasi_snapshot_preview1"$' "$glue" && die "a WASI import in $glue was left unanswered"
elif [ "$scripts" = true ]; then
	die "the game was built with Lua but imports no WASI functions: was the WASI SDK used?"
fi

for f in index.html preview.html play.css "$here"/*.mjs; do cp "$here/$(basename "$f")" "$out/"; done
[ -f "$out/config.json" ] || cp "$here/config.example.json" "$out/config.json"
cp "$repo/LICENSE" "$out/LICENSE.txt"
cp "$repo/assets/classic/README.md" "$out/ASSETS.md"

commit=$(git -C "$repo" rev-parse HEAD 2>/dev/null || echo unknown)
dirty=false
[ -n "$(git -C "$repo" status --porcelain --untracked-files=no 2>/dev/null)" ] && dirty=true
bytes=$(wc -c <"$out/pkg/oss_client_bg.wasm" | tr -d ' ')
cat >"$out/build.json" <<JSON
{
  "client": "oss-client",
  "commit": "$commit",
  "modified": $dirty,
  "scripts": $scripts,
  "source": "https://github.com/subspace-foundation/oss-client/tree/$commit",
  "wasmBytes": $bytes
}
JSON
printf 'build: %s (%s bytes of wasm, commit %s%s)\n' "$out" "$bytes" "$commit" "$([ "$dirty" = true ] && echo ', modified')"
