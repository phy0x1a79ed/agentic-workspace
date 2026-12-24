#!/usr/bin/env bash
# Install the plugins that a node keeps out of its everyday account's reach.
#
#   protected-install.sh [--check] <node>
#
# The node's cloud role makes /opt/awm/<plugin>/, owned by root, for each such plugin, and its
# unit runs the copy there. A deploy as the everyday account cannot write it (scripts/awm-deploy.sh),
# so this runs on mizar from the release worktree, over `<node>-admin`, which needs an admin grant
# from Tony. The files come from this tree and its pins, never from the node's own checkout.
# --check names each plugin whose copy is behind, needs no grant, and exits 3 when one is.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
. "$root/scripts/pins.sh"
check=""; [ "${1:-}" != --check ] || { check=1; shift; }
node="$1" store="${AWM_DIR:?}/artifacts"

behind=()
while read -r name have; do
    pin="$(plugin_pin "$root" "$name")"
    want="$(pin_field "$pin" version)"
    [ "$have" = "$want" ] || { behind+=("$name"); echo "$node: $name runs $have, and this release has $want"; }
done < <(ssh -n "$node" 'cd /opt/awm && for d in */; do [ ! -d "$d" ] || echo "${d%/} $(cat "$d/version" 2>/dev/null || echo none)"; done')
[ "${#behind[@]}" -gt 0 ] || { echo "$node: every protected plugin is current"; exit 0; }
[ -z "$check" ] || exit 3

stage="$(mktemp -d)"; trap 'rm -rf "$stage"' EXIT
for name in "${behind[@]}"; do
    pin="$(plugin_pin "$root" "$name")"
    bin="$(verify_pin "$pin" "$(plugin_version "$root" "$name")" "$store")"
    install -D -m 0755 "$bin" "$stage/$name/$name"
    git -C "$root" show "HEAD:core/plugins/$name/awm-plugin.toml" > "$stage/$name/awm-plugin.toml"
    pin_field "$pin" version > "$stage/$name/version"
done
tar -C "$stage" --owner=0 --group=0 -cz "${behind[@]}" | ssh -o BatchMode=yes "$node-admin" '
    set -e
    new="$(sudo mktemp -d /opt/awm/.new-XXXXXX)"
    sudo tar -xz --no-same-permissions -C "$new"
    sudo chmod -R u=rwX,go=rX "$new"
    for name in $(ls "$new"); do
        sudo rm -rf "/opt/awm/.old-$name"
        [ ! -e "/opt/awm/$name" ] || sudo mv "/opt/awm/$name" "/opt/awm/.old-$name"
        sudo mv "$new/$name" "/opt/awm/$name"
        sudo systemctl try-restart "awm-plugin@$name"
    done
    sudo rmdir "$new"'
"$0" --check "$node"
