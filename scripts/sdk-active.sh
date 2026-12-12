#!/usr/bin/env bash
# The active SDK releases: each core/sdk/<version> that some plugin or shared crate pins, one per
# line, oldest first. With --prune, delete each release no file pins (sdk-flat: a version leaves
# the list when no plugin pins it).
#   scripts/sdk-active.sh [--prune]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
pinned="$(git ls-files -- core/crates core/plugins awm/services awm/plugins \
    | grep -E '(^|/)(Cargo\.toml|install\.sh)$' | xargs grep -ohE 'sdk/[0-9]+\.[0-9]+\.[0-9]+/' \
    | sed -E 's#sdk/(.*)/#\1#' | sort -u -V)"
printf '%s\n' "$pinned" | sed '/^$/d'
[ "${1:-}" = --prune ] || exit 0
for dir in core/sdk/*/; do
    [ -d "$dir" ] || continue
    v="$(basename "$dir")"
    grep -qxF "$v" <<<"$pinned" || { git rm -rq -- "$dir"; echo "pruned the SDK $v: no plugin pins it" >&2; }
done
