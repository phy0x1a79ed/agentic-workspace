#!/bin/bash
# images/publish.sh <name>: builds images/<name> on altair, tests it, and registers it there as
# {tool: <name>, version: <the Dockerfile's version label>} for the jobs of every awake node. Run it
# again to register it on a node that was asleep. Raise the label to build a changed Dockerfile.
set -euo pipefail
name=${1:?usage: publish.sh <name>}
here=$(cd "$(dirname "$0")" && pwd)
node=altair
version=$(sed -n 's/.*version="\([^"]*\)".*/\1/p' "$here/$name/Dockerfile")
dir=/tmp/scratch/outsource-image-$name
sif=/mnt/scratch/outsource/shared/$name-$version.sif
if ! ssh "$node" "test -e $sif"; then
    rsync -a --delete "$here/$name/" "$node:$dir/"
    # The test runs as a provider runs a job: in the converted file, with no network and no display.
    ssh "$node" "set -e; mkdir -p ${sif%/*}; cd $dir; docker build -t outsource-$name:$version .
        docker save outsource-$name:$version -o image.oci
        APPTAINER_TMPDIR=$dir APPTAINER_DISABLE_CACHE=1 apptainer pull --force image.sif docker-archive:$dir/image.oci
        apptainer exec --containall --net --network none --bind $dir/test.sh image.sif bash $dir/test.sh
        mv image.sif $sif; rm -r $dir"
fi
materials="[{\"path\":\"$sif\",\"type\":{\"tool\":\"$name\",\"version\":\"$version\"}}]"
for entry in mizar altair capella lyra; do
    { timeout 30 awm outsource import --to "$node" --materials "$materials" --node "$entry" >/dev/null && echo "$entry: registered" || echo "$entry: not registered" >&2; } &
done
wait
