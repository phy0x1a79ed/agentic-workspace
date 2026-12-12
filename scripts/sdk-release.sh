#!/usr/bin/env bash
# Release the plugin SDK as version <version>: freeze the SDK crates (awm-proto, awm-trust,
# awm-plugin-sdk) and the Python gatewayclient at core/sdk/<version>/ (sdk-flat).
#   scripts/sdk-release.sh <version>     e.g. scripts/sdk-release.sh 0.3.0
#
# A plugin pins a release by path in its Cargo.toml, so its build id covers the frozen copy and
# no later SDK change rebuilds it (scripts/pins.sh plugin_version). A Python plugin installs
# gatewayclient from its release's folder. The release train tags the dev commit that adds a
# release `sdk-v<version>`, and deletes a release that no plugin pins any more.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:?usage: sdk-release.sh <version>}"
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "error: $version is not <major>.<minor>.<patch>" >&2; exit 2; }
dest="$root/core/sdk/$version"
[ ! -e "$dest" ] || { echo "error: $dest exists: a release is never rewritten" >&2; exit 1; }
CRATES="awm-proto awm-trust awm-plugin-sdk"

# The [workspace] values a crate inherits, as `key<TAB>value` lines: package keys, then each
# [workspace.dependencies] entry.
inherited() {
    awk '
        /^\[/ { sec = $0; next }
        sec == "[workspace.package]" && /=/ { k = $1; v = $0; sub(/^[^=]*= */, "", v); print "package." k "\t" v }
        sec == "[workspace.dependencies]" && /=/ { k = $1; v = $0; sub(/^[^=]*= */, "", v); print "dep." k "\t" v }
    ' "$root/core/Cargo.toml"
}

# normalize <Cargo.toml>: the crate's manifest with every workspace key resolved, its SDK
# dependencies pointed at their frozen siblings, and no dev-dependencies, which no dependent builds.
normalize() {
    awk -v crates="$CRATES" -v version="$version" -F'\t' '
        NR == FNR { inh[$1] = $2; next }
        BEGIN { n = split(crates, list, " "); for (i = 1; i <= n; i++) sdk[list[i]] = 1 }
        /^\[/ { sec = $0; if (sec == "[dev-dependencies]") skip = 1; else skip = 0 }
        skip { next }
        /^[A-Za-z0-9_-]+\.workspace *= *true *$/ {
            k = $0; sub(/\..*/, "", k)
            if (sec == "[package]") {
                if (k == "version") { print "version = \"" version "\""; next }
                if (!(("package." k) in inh)) { print "error: no workspace package key " k > "/dev/stderr"; exit 1 }
                print k " = " inh["package." k]; next
            }
            if (k in sdk) { print k " = { path = \"../" k "\" }"; next }
            if (!(("dep." k) in inh)) { print "error: no workspace dependency " k > "/dev/stderr"; exit 1 }
            print k " = " inh["dep." k]; next
        }
        /workspace *= *true/ { print "error: cannot resolve: " $0 > "/dev/stderr"; exit 1 }
        { print }
    ' <(inherited) "$1"
}

mkdir -p "$dest"
for crate in $CRATES; do
    src="$root/core/crates/$crate"
    mkdir -p "$dest/$crate"
    (cd "$src" && git ls-files -z -- . ':!:tests' ':!:Cargo.toml') | (cd "$src" && xargs -0 cp --parents -t "$dest/$crate")
    normalize "$src/Cargo.toml" > "$dest/$crate/Cargo.toml"
done

py="$root/awm/service_components/gatewayclient"
mkdir -p "$dest/gatewayclient"
(cd "$py" && git ls-files -z -- . ':!:tests') | (cd "$py" && xargs -0 cp --parents -t "$dest/gatewayclient")
sed -i "s/^version = \".*\"/version = \"$version\"/" "$dest/gatewayclient/pyproject.toml"

echo "released the SDK $version at core/sdk/$version"
echo "next: point each plugin's SDK paths at it, update core/Cargo.lock (cargo metadata), commit"
