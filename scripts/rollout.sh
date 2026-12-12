#!/usr/bin/env bash
# Make each node of the fleet run a release commit: rollout.sh --restart <list> <sha>.
# It runs `awm rollout` from the awm binary this node's deploy placed, ~/.local/bin/awm. The workspace is AWM_WORKSPACE, else the nearest
# directory above the cwd that holds AGENTS.md and projects/: an awm scope worktree holds AGENTS.md too.
set -euo pipefail
ws=${AWM_WORKSPACE:-}
if [ -z "$ws" ]; then
    ws=$PWD
    while [ "$ws" != / ] && ! { [ -e "$ws/AGENTS.md" ] && [ -d "$ws/projects" ]; }; do ws=$(dirname "$ws"); done
    [ "$ws" != / ] || { echo "rollout.sh: no workspace above $PWD. Set AWM_WORKSPACE" >&2; exit 1; }
fi
export AWM_WORKSPACE=$ws
bin=${AWM_BIN:-$HOME/.local/bin/awm}
[ -x "$bin" ] || { echo "rollout.sh: no awm binary at $bin. Set AWM_BIN" >&2; exit 1; }
# A deploy older than `awm rollout` still rolls out through routine. Wave C deletes this with routine.
if ! "$bin" rollout --help >/dev/null 2>&1; then
    exec "${AWM_DIR:-$ws/.awm}/bin/routine" rollout "$@"
fi
exec "$bin" rollout "$@"
