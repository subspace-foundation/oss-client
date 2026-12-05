#!/usr/bin/env bash
# build.sh - the browser client as a static folder a zone can host next to its gateway.
#
#   web/build.sh <out>
#
# Builds oss-client for the browser (wasm32-unknown-unknown, release, without Lua,
# which does not build for the browser yet), runs wasm-bindgen on it, and puts in <out>:
#   index.html, play.mjs, play.css, setup.mjs, transport.mjs   the page
#   pkg/oss_client.js, pkg/oss_client_bg.wasm                  the game
#   config.json        from config.example.json, only if <out> has none (it is the operator's)
#   build.json         the source commit (for the GPL source offer) and the wasm's size
#   LICENSE.txt, ASSETS.md
#
# Needs: the wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown) and
# wasm-bindgen-cli at the same version as the wasm-bindgen crate in Cargo.lock
# (cargo install wasm-bindgen-cli --version <that version>). The sibling oss-core checkout
# is used as for any build of this repository.
set -euo pipefail

die() { printf 'build: %s\n' "$*" >&2; exit 1; }
[ $# -eq 1 ] || die "usage: $0 <out>"
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)

want=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$repo/Cargo.lock")
have=$(wasm-bindgen --version 2>/dev/null | awk '{ print $2 }') || true
[ -n "$have" ] || die "wasm-bindgen is not installed (cargo install wasm-bindgen-cli --version $want)"
[ "$have" = "$want" ] || die "wasm-bindgen $have does not match the crate's $want (cargo install wasm-bindgen-cli --version $want)"

target=${CARGO_TARGET_DIR:-$repo/target}
(cd "$repo" && cargo rustc -p oss-client --lib --release --no-default-features \
	--target wasm32-unknown-unknown --crate-type cdylib)
rm -rf "$out/pkg"
wasm-bindgen --target web --no-typescript --out-dir "$out/pkg" \
	"$target/wasm32-unknown-unknown/release/oss_client.wasm"

for f in index.html play.mjs play.css setup.mjs transport.mjs; do cp "$here/$f" "$out/$f"; done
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
  "source": "https://github.com/subspace-foundation/oss-client/tree/$commit",
  "wasmBytes": $bytes
}
JSON
printf 'build: %s (%s bytes of wasm, commit %s%s)\n' "$out" "$bytes" "$commit" "$([ "$dirty" = true ] && echo ', modified')"
