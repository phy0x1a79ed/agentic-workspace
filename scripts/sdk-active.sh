#!/usr/bin/env bash
# The active SDK releases: each core/sdk/<version> that some plugin, shared crate or the wire test
# crate pins, one per line, oldest first. A plugin of another project counts too: its pins on that
# project's `release` branch, else its `main`, which the nodes install from. With --prune, delete
# each release no file pins (sdk-flat: a version leaves the list when no plugin pins it).
# CAUTION A node that installs from another commit is not counted. Check the `plugin_roots` of
# each node's config.toml before a prune.
#   scripts/sdk-active.sh [--prune]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
ws="${AWM_WORKSPACE:-$HOME/agentic_workspace}"
cd "$root"
pinned="$({
    git ls-files -- core/crates core/plugins awm/services awm/plugins \
        | grep -E '(^|/)(Cargo\.toml|install\.sh)$' | xargs grep -ohE 'sdk/[0-9]+\.[0-9]+\.[0-9]+/' || true
    for bare in "$ws"/projects/*/.bare "$ws"/private/projects/*/.bare; do
        [ -d "$bare" ] || continue
        [ "$bare" -ef "$(git rev-parse --git-common-dir)" ] && continue
        for branch in release main; do
            git --git-dir="$bare" rev-parse -q --verify "refs/heads/$branch" >/dev/null || continue
            git --git-dir="$bare" grep -ohE 'sdk/[0-9]+\.[0-9]+\.[0-9]+/' "$branch" -- '*install.sh' '*Cargo.toml' || true
            break
        done
    done
} | sed -E 's#sdk/(.*)/#\1#' | sort -u -V)"
printf '%s\n' "$pinned" | sed '/^$/d'
[ "${1:-}" = --prune ] || exit 0
for dir in core/sdk/*/; do
    [ -d "$dir" ] || continue
    v="$(basename "$dir")"
    grep -qxF "$v" <<<"$pinned" || { git rm -rq -- "$dir"; echo "pruned the SDK $v: no plugin pins it" >&2; }
done
