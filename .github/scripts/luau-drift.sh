#!/usr/bin/env bash
# Is the Luau that zone scripts run in current?
#
# Zone scripts run in Luau, built from source by mlua (the `luau` and
# `vendored` features, crates/oss-sandbox) out of the luau0-src crate, at the
# versions Cargo.lock pins. A Luau VM bug is the main way a hostile zone could
# get out of the sandbox, so a new release of any of these has to reach
# players promptly (CONTRIBUTING.md, "Security").
#
# This compares the locked mlua, mlua-sys and luau0-src with the newest
# releases on crates.io, and updates Cargo.lock to the newest each one's
# requirement allows. When that changes the lock, it pushes the change to a
# branch, starts CI on it, and opens a pull request; where the repository does
# not let workflows open pull requests, it opens an issue naming the branch.
# A newer release outside the requirement (a new major or 0.x minor) needs a
# person to raise the requirement, and gets an issue of its own.
#
# Run from the oss-client checkout, with oss-core checked out beside it at the
# commit oss-core.rev names (the path dependencies need it to resolve the
# lock), as .github/workflows/luau-drift.yml does. DRY_RUN=1 reports and
# changes nothing: no branch, no pull request, no issue, and Cargo.lock is put
# back. On GitHub, a run from any ref but main is a dry run: a proposal is
# only ever made from main's lock.

# Needs bash 4 or later (associative arrays), as on the runners.
set -euo pipefail

CRATES=(mlua mlua-sys luau0-src)
DRY_RUN="${DRY_RUN:-}"
if [ -n "${GITHUB_REF:-}" ] && [ "$GITHUB_REF" != "refs/heads/main" ]; then
  DRY_RUN=1
fi
SUMMARY="${GITHUB_STEP_SUMMARY:-/dev/stdout}"

# The version Cargo.lock pins for crate $1: the line after its `name`.
locked() {
  awk -v want="name = \"$1\"" '$0 == want { getline; gsub(/^version = "|"$/, ""); print; exit }' Cargo.lock
}

# The newest stable release of crate $1 on crates.io. crates.io asks every
# client to say who it is.
newest() {
  curl -fsS --retry 3 -A "oss-client luau-drift (https://github.com/subspace-foundation/oss-client)" \
    "https://crates.io/api/v1/crates/$1" | jq -r '.crate.max_stable_version'
}

declare -A before after latest
for c in "${CRATES[@]}"; do
  before[$c]="$(locked "$c")"
  latest[$c]="$(newest "$c")"
done

args=()
for c in "${CRATES[@]}"; do args+=(-p "$c"); done
cargo update --quiet "${args[@]}"

for c in "${CRATES[@]}"; do
  after[$c]="$(locked "$c")"
done

beyond=()
{
  echo "# Luau drift"
  echo
  echo "| Crate | Locked | Newest the requirement allows | Newest on crates.io |"
  echo "|---|---|---|---|"
  for c in "${CRATES[@]}"; do
    echo "| $c | ${before[$c]} | ${after[$c]} | ${latest[$c]} |"
  done
  echo
} >> "$SUMMARY"
for c in "${CRATES[@]}"; do
  [ "${after[$c]}" = "${latest[$c]}" ] || beyond+=("$c ${latest[$c]} (locked ${after[$c]})")
done

# A bump is a move of one of these crates. `cargo update` can rewrite
# other lines of the lock as well (oss-core is taken from its default
# branch), which alone is no reason to propose anything.
changed=""
for c in "${CRATES[@]}"; do
  [ "${before[$c]}" = "${after[$c]}" ] || changed=1
done

if [ -n "$DRY_RUN" ]; then
  [ -n "$changed" ] && echo "Cargo.lock would change (dry run: put back)." >> "$SUMMARY"
  for b in "${beyond[@]+"${beyond[@]}"}"; do
    echo "Needs the requirement raised: $b" >> "$SUMMARY"
  done
  git checkout -- Cargo.lock
  exit 0
fi

# An issue with exactly this title, open or closed, if there is one: a closed
# one was dealt with, and is not opened again.
issue_titled() {
  gh issue list --state all --search "in:title \"$1\"" --json number,title \
    --jq ".[] | select(.title == \"$1\") | .number" | head -n 1
}

# Opens an issue titled $1 with body $2, unless one with that title exists.
issue() {
  local n
  n="$(issue_titled "$1")"
  if [ -n "$n" ]; then
    echo "Already raised: #$n, $1" >> "$SUMMARY"
  else
    gh issue create --title "$1" --body "$2" >> "$SUMMARY"
  fi
}

if [ -n "$changed" ]; then
  name="mlua ${after[mlua]}, mlua-sys ${after[mlua-sys]}, luau0-src ${after[luau0-src]}"
  branch="bot/luau-${after[mlua]}-${after[mlua-sys]}-${after[luau0-src]}"
  title="Update Luau: $name"
  if git ls-remote --exit-code --heads origin "$branch" > /dev/null; then
    echo "Branch $branch is already pushed." >> "$SUMMARY"
  else
    git switch --quiet -c "$branch"
    git -c user.name="github-actions[bot]" \
      -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
      commit --quiet -m "$title" -- Cargo.lock
    git push --quiet origin "$branch"
  fi
  # Whether the branch is new or an earlier run pushed it, the bump is only
  # proposed once a pull request from it (in any state) or an issue naming
  # it exists. A run that pushed the branch and then failed is completed by
  # the next one.
  pr="$(gh pr list --head "$branch" --state all --json number --jq '.[0].number // empty')"
  raised="$(issue_titled "$title")"
  if [ -n "$pr" ] || [ -n "$raised" ]; then
    echo "Already proposed:${pr:+ pull request #$pr}${raised:+ issue #$raised}." >> "$SUMMARY"
  else
    # A push made with the workflow's own token starts no workflow, so CI
    # is started on the branch by hand.
    gh workflow run ci.yml --ref "$branch"
    body="Cargo.lock moves the Luau that zone scripts run in to $name:

$(for c in "${CRATES[@]}"; do echo "- $c ${before[$c]} → ${after[$c]}"; done)

Opened by the weekly Luau drift check (.github/workflows/luau-drift.yml). CI was started on the branch. A Luau security release is merged and released without waiting for other work (CONTRIBUTING.md, \"Security\")."
    if gh pr create --base main --head "$branch" --title "$title" --body "$body" >> "$SUMMARY" 2>&1; then
      echo "Pull request opened." >> "$SUMMARY"
    else
      # The repository does not let workflows open pull requests: say so
      # where a person will see it.
      issue "$title" "The branch \`$branch\` is ready, with CI started on it; open a pull request from it.

$body"
    fi
  fi
fi

for b in "${beyond[@]+"${beyond[@]}"}"; do
  crate="${b%% *}"
  issue "Luau: raise the requirement for ${b% (*}" "A release of $crate is out that Cargo.lock cannot reach under the current requirements: $b. The requirement is mlua's in crates/oss-sandbox/Cargo.toml, and for mlua-sys and luau0-src the one of the mlua release that uses them. Raise it, or wait for an mlua release that takes the new one, and check the sandbox's tests; a security release is released without waiting for other work (CONTRIBUTING.md, \"Security\").

Opened by the weekly Luau drift check (.github/workflows/luau-drift.yml)."
done
