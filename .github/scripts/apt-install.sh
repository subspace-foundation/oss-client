#!/usr/bin/env bash
# Installs Ubuntu packages on a CI runner: sudo apt-get install -y "$@".
#
# A runner's `apt-get update` sometimes loads only a third-party list (such as
# packages.microsoft.com) and not the Ubuntu archive's, so the install then
# cannot locate ordinary packages. This retries the update until every package
# asked for has an install candidate, then installs them. If they still have
# none after the last try, or the install fails, the step fails.
set -euo pipefail

[ "$#" -gt 0 ] || { echo "usage: apt-install.sh <package>..." >&2; exit 2; }

tries=3
for i in $(seq 1 "$tries"); do
  missing=()
  if sudo apt-get update; then
    for p in "$@"; do
      c=$(apt-cache policy "$p" 2>/dev/null | awk '/Candidate:/ {print $2}')
      if [ -z "$c" ] || [ "$c" = "(none)" ]; then
        missing+=("$p")
      fi
    done
    [ "${#missing[@]}" -eq 0 ] && break
    echo "::warning::apt-get update try $i of $tries: no candidate for ${missing[*]}"
  else
    missing=("(apt-get update failed)")
    echo "::warning::apt-get update try $i of $tries failed"
  fi
  if [ "$i" -lt "$tries" ]; then
    sleep $((i * 10))
  fi
done

if [ "${#missing[@]}" -gt 0 ]; then
  # Say why when it is the usual cause: an image whose apt sources hold no
  # Ubuntu archive at all, only third-party repositories (#317).
  if ! apt-cache policy 2>/dev/null | grep -q 'o=Ubuntu'; then
    origins=$(apt-cache policy 2>/dev/null | awk '/^ *[0-9]+ https?:/ {print $2}' | sort -u | paste -sd ' ' -)
    echo "::error::no Ubuntu archive in apt sources (only: ${origins:-none}); this runner image cannot install ${missing[*]}"
  fi
  echo "::error::after $tries tries the package lists still lack: ${missing[*]}"
  exit 1
fi
sudo apt-get install -y "$@"
