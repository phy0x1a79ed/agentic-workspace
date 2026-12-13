#!/usr/bin/env bash
# Release the plugin SDK as version <version>: freeze the SDK crates (awm-proto, awm-trust,
# awm-plugin-sdk), the shared crates plugins link (awm-harness, awm-chat, awm-cdp) and the Python
# gatewayclient at core/sdk/<version>/ (sdk-flat).
#   scripts/sdk-release.sh <version>     e.g. scripts/sdk-release.sh 0.3.0
#
# A plugin pins a release by path in its Cargo.toml, so its build id covers the frozen copy and
# no later SDK change rebuilds it (scripts/pins.sh plugin_version). A Python plugin installs
# gatewayclient from its release's folder. Commit the release, then tag that commit
# `sdk-v<version>` (local: the release train pushes it). test/sdk fails while the folder differs
# from its tag. `scripts/sdk-active.sh --prune` deletes a release that no plugin pins any more.
# The wire test crate (core/crates/awm-wire-compat) moves to the new release here, so it always
# checks the dev SDK against the newest one, and its pin keeps that release active.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:?usage: sdk-release.sh <version>}"
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "error: $version is not <major>.<minor>.<patch>" >&2; exit 2; }
dest="$root/core/sdk/$version"
[ ! -e "$dest" ] || { echo "error: $dest exists: a release is never rewritten" >&2; exit 1; }
# The SDK crates, and the shared crates plugins link beside it, so each plugin moves alone.
CRATES="awm-proto awm-trust awm-plugin-sdk awm-harness awm-chat awm-cdp"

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
# A dependency on a crate outside the SDK by path is refused: a release builds from itself alone.
normalize() {
    awk -v crates="$CRATES" -v version="$version" -F'\t' '
        function fail(msg) { print "error: " msg > "/dev/stderr"; failed = 1; exit 1 }
        function joined(a, b) { return a == "" ? b : (b == "" ? a : a ", " b) }
        NR == FNR { inh[$1] = $2; next }
        BEGIN { n = split(crates, list, " "); for (i = 1; i <= n; i++) sdk[list[i]] = 1 }
        /^\[/ { sec = $0; skip = (sec == "[dev-dependencies]") }
        skip { next }
        sec == "[package]" && /^[A-Za-z0-9_-]+\.workspace *= *true *$/ {
            k = $0; sub(/\..*/, "", k)
            if (k == "version") { print "version = \"" version "\""; next }
            if (!(("package." k) in inh)) fail("no workspace package key " k)
            print k " = " inh["package." k]; next
        }
        sec ~ /dependencies\]$/ && /^[A-Za-z0-9_-]+(\.workspace *= *true| *= *\{.*\}) *$/ {
            k = $0; sub(/[ .=].*/, "", k)
            body = $0; sub(/^[^{]*\{? */, "", body); sub(/ *\}? *$/, "", body)
            ws = ($0 ~ /workspace *= *true/); bypath = ($0 ~ /path *= */)
            gsub(/(workspace *= *true|path *= *"[^"]*") *,? */, "", body); sub(/ *, *$/, "", body)
            if (k in sdk) { print k " = { " joined("path = \"../" k "\"", body) " }"; next }
            if (bypath) fail(FILENAME ": " k " is a crate outside the SDK: freeze it too, or drop it")
            if (!ws) { print; next }
            if (!(("dep." k) in inh)) fail("no workspace dependency " k)
            spec = inh["dep." k]
            if (spec !~ /^\{/) { print k " = " (body == "" ? spec : "{ " joined("version = " spec, body) " }"); next }
            inner = spec; sub(/^\{ */, "", inner); sub(/ *\}$/, "", inner)
            if (inner ~ /features/ && body ~ /features/) fail(k ": features in the workspace and the crate")
            print k " = { " joined(inner, body) " }"; next
        }
        /workspace *= *true/ { fail("cannot resolve: " $0) }
        { print }
    ' <(inherited) "$1"
}

mkdir -p "$dest"
for crate in $CRATES; do
    src="$root/core/crates/$crate"
    mkdir -p "$dest/$crate"
    (cd "$src" && git ls-files -z -- . ':!:tests' ':!:examples' ':!:benches' ':!:Cargo.toml') | (cd "$src" && xargs -0 cp --parents -t "$dest/$crate")
    normalize "$src/Cargo.toml" > "$dest/$crate/Cargo.toml"
done

py="$root/awm/service_components/gatewayclient"
mkdir -p "$dest/gatewayclient"
(cd "$py" && git ls-files -z -- . ':!:tests') | (cd "$py" && xargs -0 cp --parents -t "$dest/gatewayclient")
sed -i "s/^version = \".*\"/version = \"$version\"/" "$dest/gatewayclient/pyproject.toml"

sed -E -i "s#sdk/[0-9]+\.[0-9]+\.[0-9]+/#sdk/$version/#g" "$root/core/crates/awm-wire-compat/Cargo.toml"

echo "released the SDK $version at core/sdk/$version"
echo "next: scripts/sdk-bump.sh $version, update core/Cargo.lock (cargo metadata), commit, then git tag sdk-v$version"
