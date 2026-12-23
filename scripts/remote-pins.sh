#!/usr/bin/env bash
# Rebuild the stale pins of this tree on another node, and bring the pins and their files back.
# mizar serves and never builds: scripts/train.sh runs this in the release-candidate worktree.
#   AWM_BUILD_NODE   the node that builds, default capella. altair works too.
#   AWM_DIR          this node's canonical awm dir, which a worktree must set
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
. "$root/scripts/pins.sh"
node="${AWM_BUILD_NODE:-capella}"
store="${AWM_DIR:?}/artifacts"
sha="$(git -C "$root" rev-parse HEAD)"
toolchain="${AWM_CONDA_ROOT:-$HOME/miniforge3}"

ssh -o ConnectTimeout=10 "$node" 'mkdir -p ~/.cache/awm-release/conda'
git -C "$root" push -q "$node:agentic_workspace" "$sha:refs/build/$sha"
# The page build needs node and npm, which a node that only runs awm lacks.
libs="$(ldd "$toolchain/envs/dsh/bin/node" | awk '$3 ~ "/envs/dsh/" {print $3}' | xargs realpath -s --relative-to="$toolchain")"
rsync -a --relative "$toolchain"/./envs/dsh/{bin/node,bin/npm,lib/node_modules/npm} "$node:.cache/awm-release/conda/"
rsync -aL --files-from=- "$toolchain/" "$node:.cache/awm-release/conda/" <<<"$libs"

ssh "$node" bash -s "$sha" <<'REMOTE'
set -euo pipefail
tree="$HOME/.cache/awm-release/tree"
cd "$HOME/agentic_workspace"
[ -e "$tree/.git" ] || git worktree add --detach "$tree" "$1"
git -C "$tree" checkout -qf --detach "$1"
git update-ref -d "refs/build/$1"
AWM_DIR="$HOME/agentic_workspace/.awm" AWM_CONDA_ROOT="$HOME/.cache/awm-release/conda" \
    "$tree/scripts/refresh-pins.sh" </dev/null
REMOTE

rsync -a --relative "$node:.cache/awm-release/tree/./scripts/*.pin" "$node:.cache/awm-release/tree/./scripts/plugins/*.pin" "$root/"
for pin in "$root"/scripts/*.pin "$root"/scripts/plugins/*.pin; do pin_field "$pin" file; done |
    rsync -a --ignore-existing --files-from=- "$node:agentic_workspace/.awm/artifacts/" "$store/"

verify_pin "$root/scripts/models.pin" "$(models_version "$root")" "$store"
verify_pin "$root/scripts/core.pin" "$(core_version "$root")" "$store"
verify_pin "$root/scripts/pages.pin" "$(pages_version "$root")" "$store"
for name in $(core_plugins "$root"); do
    verify_pin "$(plugin_pin "$root" "$name")" "$(plugin_version "$root" "$name")" "$store"
done
