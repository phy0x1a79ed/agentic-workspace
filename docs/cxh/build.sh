#!/usr/bin/env bash
# build.sh <cargo arguments...>: sync this worktree to altair and run cargo there, in core/.
# The cxh workers share two build caches, so at most two builds run at once and a third waits.
#   docs/cxh/build.sh test -p awm-plugin-dsh
# Cargo.lock comes back when the build changed it.
set -euo pipefail
root="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
name="$(basename "$root")"
there="/tmp/scratch/cxh-src/$name"
args="$(printf '%q ' "$@")"
ssh altair "mkdir -p '$there'"
rsync -a --delete --exclude /.git --exclude target --exclude node_modules --exclude /data "$root/" "altair:$there/"
status=0
ssh altair "bash -s" <<EOF || status=$?
set -u
[ -f ~/.cargo/env ] && . ~/.cargo/env
export PROTOC=/tmp/scratch/protoc/bin/protoc CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
cd "$there/core"
while :; do
    for n in 1 2; do
        exec 9>"/tmp/scratch/cxh-target-\$n.lock"
        if flock -n 9; then
            export CARGO_TARGET_DIR=/tmp/scratch/cxh-target-\$n
            cargo $args </dev/null
            exit
        fi
    done
    sleep 5
done
EOF
rsync -a "altair:$there/core/Cargo.lock" "$root/core/Cargo.lock"
exit $status
