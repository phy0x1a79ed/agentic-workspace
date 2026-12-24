#!/usr/bin/env bash
# Take one feature branch live: feat -> dev -> release-candidate -> release -> nodes.
#
#   train.sh <branch> <merge-message-file>
#
# Run it on mizar from any awm worktree. The merge message's last paragraph holds the `Restart:`
# and `Live-check:` trailers beside any co-author lines.
set -euo pipefail
branch="$1"; message="$(realpath "$2")"
workspace="$HOME/agentic_workspace"; awm="$workspace/projects/awm"
export AWM_DIR="$workspace/.awm"

for key in Restart Live-check; do
    git interpret-trailers --parse "$message" | grep -q "^$key: ." ||
        { echo "error: no $key: trailer in the last paragraph of $message" >&2; exit 1; }
done

set -x
cd "$awm/dev"
test -z "$(git status --porcelain)"
git fetch -q github
git merge --ff-only github/dev
git merge --no-ff "$branch" -F "$message"
git worktree add ../release-candidate -b release-candidate dev
git push -q github dev

cd "$awm/release-candidate"
scripts/remote-pins.sh
PATH="$HOME/miniforge3/envs/dsh/bin:$PATH" scripts/run-tests.sh --smoke --changed release
git add -u scripts
git diff --cached --quiet || git commit -m "release: refresh the pins"

cd "$awm/release"
base="$(git rev-parse HEAD)"
git merge --ff-only release-candidate
git push -q github release
sha="$(git rev-parse HEAD)"

# alcor's protected plugins go in before its gateway reloads. The rollout goes on without a grant.
scripts/protected-install.sh alcor || protected="alcor's protected plugins are BEHIND: get an admin grant, then run scripts/protected-install.sh alcor"

cd "$awm/dev"
git merge --no-ff release-candidate -m "Merge release-candidate into dev"
git push -q github dev
git worktree remove ../release-candidate
git branch -d release-candidate

restart="$(git log "$base..$sha" --format='%(trailers:key=Restart,valueonly)' |
    tr ',' '\n' | awk 'NF && $1 != "none" {print $1}' | sort -u | paste -sd, -)"
scripts/rollout.sh --restart "${restart:-none}" "$sha"
echo "RELEASED $sha${protected:+. $protected}"
