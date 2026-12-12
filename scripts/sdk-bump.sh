#!/usr/bin/env bash
# Move plugins to the SDK release <version>: every Rust crate's path into core/sdk/<old>/, and
# every Python plugin's gatewayclient install line and pin. With no folder named, it moves every
# plugin and shared crate; otherwise only those under the folders given.
#   scripts/sdk-bump.sh <version> [folder...]   e.g. scripts/sdk-bump.sh 0.3.0 core/plugins/dvc
# It prints each file it changed. `scripts/sdk-active.sh` lists the releases still pinned.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:?usage: sdk-bump.sh <version> [folder...]}"
shift
[ -d "$root/core/sdk/$version" ] || { echo "error: no core/sdk/$version: cut it with scripts/sdk-release.sh" >&2; exit 1; }
cd "$root"
[ $# -gt 0 ] || set -- core/crates core/plugins awm/services awm/plugins
git ls-files -- "$@" | grep -E '(^|/)(Cargo\.toml|install\.sh|pyproject\.toml)$' | while read -r f; do
    sed -E -i.bak \
        -e "s#(sdk/)[0-9]+\.[0-9]+\.[0-9]+/(awm-plugin-sdk|awm-proto|awm-trust|gatewayclient)#\1$version/\2#g" \
        -e "s#awm-gatewayclient==[0-9]+\.[0-9]+\.[0-9]+#awm-gatewayclient==$version#g" "$f"
    if cmp -s "$f" "$f.bak"; then rm "$f.bak"; else rm "$f.bak"; echo "$f"; fi
done
