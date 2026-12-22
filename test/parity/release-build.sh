#!/usr/bin/env bash
# release-build.sh: build the previous release's gateway and the plugins the rollback rehearsal starts,
# into altair:/tmp/scratch/cxh-parity/release-bin. Run from the worktree on mizar.
set -euo pipefail
root="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
sha="$(git -C "$root" rev-parse release)"
there=/tmp/scratch/cxh-parity/release-src
ssh altair "rm -rf '$there' && mkdir -p '$there' /tmp/scratch/cxh-parity/release-bin"
git -C "$root" archive "$sha" core | ssh altair "tar -x -C '$there'"
ssh altair "echo $sha > /tmp/scratch/cxh-parity/release-bin/COMMIT; bash -s" <<INNER
set -eu
[ -f ~/.cargo/env ] && . ~/.cargo/env
export PROTOC=/tmp/scratch/protoc/bin/protoc CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
cd $there/core
while :; do
    for n in 1 2; do
        exec 9>"/tmp/scratch/cxh-target-\$n.lock"
        if flock -n 9; then
            export CARGO_TARGET_DIR=/tmp/scratch/cxh-target-\$n
            cargo build --message-format=json-render-diagnostics -p awm-cli -p awm-plugin-reflection -p awm-plugin-scopes -p awm-plugin-operations -p awm-plugin-dsh -p awm-plugin-kb -p awm-plugin-channel </dev/null >$there/build.json
            python3 - $there/build.json /tmp/scratch/cxh-parity/release-bin <<'PY'
import json, shutil, sys
for line in open(sys.argv[1]):
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("executable"):
        shutil.copy(m["executable"], sys.argv[2])
PY
            exit
        fi
    done
    sleep 5
done
INNER
