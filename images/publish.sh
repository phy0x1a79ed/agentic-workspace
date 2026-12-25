#!/bin/bash
# images/publish.sh <name>: builds images/<name> on altair, tests it, publishes it to quay.io and
# names it in the market. Raise the Dockerfile's version label first: a provider keeps the first
# image it pulled under an address.
set -euo pipefail
name=${1:?usage: publish.sh <name>}
here=$(cd "$(dirname "$0")" && pwd)
node=${IMAGE_BUILD_NODE:-altair}
dir=/tmp/scratch/outsource-image-$name
label() { sed -n "s/.*$1=\"\([^\"]*\)\".*/\1/p" "$here/$name/Dockerfile"; }
repo=hallamlab/outsource-$name
tag=$(label version)
manifest() {
    token=$(curl -fsS "https://quay.io/v2/auth?service=quay.io&scope=repository:$repo:pull" | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')
    curl -fsS -o /dev/null -H "Authorization: Bearer $token" -H "Accept: application/vnd.docker.distribution.manifest.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.oci.image.index.v1+json" "https://quay.io/v2/$repo/manifests/$tag"
}
if manifest 2>/dev/null; then
    echo "quay.io/$repo:$tag is already published. Raise the version label to build it again." >&2
else
    rsync -a --delete "$here/$name/" "$node:$dir/"
    # The test runs as a provider runs a job: not as root, with no network and no display.
    ssh "$node" "set -e; docker build -t quay.io/$repo:$tag $dir
        docker run --rm --network none --user 1000:1000 -e HOME=/tmp -v $dir/test.sh:/test.sh:ro quay.io/$repo:$tag bash /test.sh
        docker push -q quay.io/$repo:$tag; rm -r $dir"
    manifest || { echo "quay.io/$repo is private. Make it public, then run this again to name it." >&2; exit 1; }
fi
awm outsource image_add --name "$name" --description "$(label description)" --container "docker://quay.io/$repo:$tag"
