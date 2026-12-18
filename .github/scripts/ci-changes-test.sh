#!/usr/bin/env bash
# Tests ci-changes.sh --classify: which changes count as documentation only.
set -euo pipefail

script="$(dirname "$0")/ci-changes.sh"
fail=0

check() {
  local want="$1" got
  shift
  got="$(printf '%s\n' "$@" | bash "$script" --classify)"
  if [ "$got" != "$want" ]; then
    echo "FAIL: [$*] gave $got, want $want"
    fail=1
  fi
}

# Documentation only: the Rust steps can be skipped.
check false README.md
check false docs/packs.md docs/images/hud.png
check false LICENSE CONTRIBUTING.md tools/ship-kit/README.md

# Anything else needs them.
check true crates/oss-client/src/app.rs
check true README.md Cargo.lock
check true docs/packs.md oss-core.rev
check true .github/workflows/ci.yml
check true scripts/playtest.sh
check true web/index.html
# Markdown the Rust tests read.
check true packs/bots/README.md
check true examples/shop/README.md
check true crates/oss-pack/luals/spec/client.md
# Nothing at all: run everything.
check true ""

if [ "$fail" -ne 0 ]; then exit 1; fi
echo "ci-changes.sh: all cases pass"
