#!/usr/bin/env bash
# The install test (install.md R118): a bare container installs awm, then joins a fake
# fleet as a new node over an edge. It also reloads a changed plugin hot (R144) and calls through
# the isolated door (fleet.md R109 item 7). socat on TCP port 7900 stands in for ssh. Run it only when asked; it is never part of the fast smoke.
#
# It builds nothing. It takes the static awm binary at $AWM_TEST_BIN and the images that
# build-images.sh made (or that the registry holds). It touches no real login or node.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
reg="${AWM_TEST_REGISTRY:-quay.io/hallamlab}"
bin="${AWM_TEST_BIN:-$("$repo/scripts/rust-build.sh" --target-dir)/x86_64-unknown-linux-musl/release/awm}"
# The pinned digests, or the images build-images.sh tagged when AWM_TEST_TAG names a tag.
pin() { sed -n "s/^$1=//p" "$here/images.pin"; }
if [ -n "${AWM_TEST_TAG:-}" ]; then
    node_img="$reg/awm-test-node:$AWM_TEST_TAG"
    stub_img="$reg/awm-test-stubs:$AWM_TEST_TAG"
else
    node_img="$(pin node)"
    stub_img="$(pin stubs)"
fi
run="awm-install-$$"
work="$(mktemp -d)"
user=(--user "$(id -u):$(id -g)" -e HOME=/tmp)

[ -x "$bin" ] || { echo "no static awm at $bin: build it or set AWM_TEST_BIN" >&2; exit 2; }
for img in "$node_img" "$stub_img"; do
    docker image inspect "$img" >/dev/null 2>&1 || docker pull "$img" >/dev/null \
        || { echo "no image $img: run $here/build-images.sh" >&2; exit 2; }
done

cleanup() {
    docker rm -f "$run-peer" "$run-node" >/dev/null 2>&1 || true
    docker network rm "$run" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT

step() { printf '\n== %s\n' "$*"; }
fail() { echo "FAIL: $*" >&2; for c in peer node; do echo "--- $c gateway log" >&2; docker exec "$run-$c" sh -c 'cat /state/gateway.log 2>/dev/null' >&2 || true; done; exit 1; }
awm_in() { local c="$1"; shift; docker exec -e AWM_GATEWAY_URL=http://127.0.0.1:7819 "$run-$c" awm "$@"; }
wait_up() {
    for _ in $(seq 100); do
        awm_in "$1" status >/dev/null 2>&1 && return 0
        sleep 0.1
    done
    fail "the $1 gateway did not come up"
}

mkdir -p "$work/peer" "$work/node" "$work/src"
docker network create "$run" >/dev/null

# Each node's key, made here so the edge list can carry its public half: a face call's token
# chain checks against it. The key file holds the base64url seed, as awm writes it.
b64url() { base64 -w0 | tr '+/' '-_' | tr -d '='; }
node_key() {
    mkdir -p "$1/keys"
    openssl genpkey -algorithm ed25519 -outform DER -out "$1/keys/node.der"
    tail -c 32 "$1/keys/node.der" | b64url > "$1/keys/node.key"
    chmod 600 "$1/keys/node.key"
    openssl pkey -inform DER -in "$1/keys/node.der" -pubout -outform DER | tail -c 32 | b64url
}
peer_key="$(node_key "$work/peer")"
node_key_pub="$(node_key "$work/node")"

# Both nodes hold the same edge list: an edge each way, over the test network.
cat > "$work/edges.yml" <<EOF
nodes:
  fake-peer: {role: station, managed: true, key: "$peer_key"}
  new-node: {role: station, managed: true, key: "$node_key_pub"}
edges:
  fake-peer: {new-node: lan}
  new-node: {fake-peer: lan}
EOF
# ssh's stand-in: the node name is the argument before the remote command.
cat > "$work/src/edge-ssh" <<'SH'
#!/bin/bash
for a; do case "$a" in PATH=*) break ;; esac; host="$a"; done
exec socat - TCP:"$host":7900
SH
chmod +x "$work/src/edge-ssh"
# Each node serves its edge on 7900, for the one node the edge list lets in.
edge_serve() { echo "socat TCP-LISTEN:7900,fork,reuseaddr EXEC:'awm edge-serve --from $1' &"; }
edge_env=(-e AWM_DIR=/state -e AWM_GATEWAY_URL=http://127.0.0.1:7819 -e AWM_EDGE_SSH=/src/edge-ssh)

step "the fake peer serves stub 2fa and social"
cat > "$work/peer/config.toml" <<EOF
node = "fake-peer"
listen = "0.0.0.0:7819"
core_roots = ["/opt/awm-test/plugins/peer"]
EOF
cp "$work/edges.yml" "$work/peer/edges.yml"
# 2fa's verbs are private: the host grants them to the new node.
printf '[[grant]]\ntool = "2fa"\nnode = "new-node"\n' > "$work/peer/policy.toml"
docker run -d --name "$run-peer" "${user[@]}" "${edge_env[@]}" -e AWM_NODE_NAME=fake-peer --network "$run" --network-alias fake-peer \
    -v "$bin:/usr/local/bin/awm:ro" -v "$work/peer:/state" -v "$work/src:/src:ro" "$stub_img" \
    sh -c "$(edge_serve new-node) exec awm gateway serve --state /state 2>/state/gateway.log" >/dev/null
wait_up peer

step "a bare container installs awm"
docker run -d --name "$run-node" "${user[@]}" "${edge_env[@]}" -e AWM_NODE_NAME=new-node --network "$run" --network-alias new-node \
    -v "$bin:/usr/local/bin/awm:ro" -v "$work/node:/state" -v "$work/src:/src:ro" "$node_img" sleep infinity >/dev/null
docker exec "$run-node" sh -c 'command -v awm >/dev/null && ! ls /opt/awm-test 2>/dev/null' || fail "the node is not bare"
cat > "$work/node.toml" <<EOF
node = "new-node"
listen = "0.0.0.0:7819"
isolated_listen = "127.0.0.1:7829"
EOF
docker cp "$work/node.toml" "$run-node:/tmp/install-config.toml"
docker exec "$run-node" awm bootstrap --state /state --config /tmp/install-config.toml
cp "$work/edges.yml" "$work/node/edges.yml"
docker exec -d "$run-node" sh -c "$(edge_serve fake-peer) exec awm gateway serve --state /state 2>/state/gateway.log"
wait_up node

step "the new node sees the fleet's tools over its edge"
for _ in $(seq 300); do
    awm_in node gateway table | grep -q '"name": "social"' && break
    sleep 0.1
done
table="$(awm_in node gateway table)"
for t in 2fa social; do
    echo "$table" | grep -q "\"name\": \"$t\"" || fail "the node's table lacks $t: $table"
done
out="$(awm_in node 2fa echo --text "via the fleet")" || fail "2fa from the new node: $out"
echo "$out" | grep -q "via the fleet" || fail "2fa answered $out"

step "the new node installs a plugin from a folder; its needs resolve on the peer"
docker create --name "$run-src" "$stub_img" true >/dev/null
docker cp "$run-src:/opt/awm-test/plugins/install/hello" "$work/src/hello"
docker cp "$run-src:/opt/awm-test/plugins/install/cch" "$work/src/cch"
cp "$here/door.sh" "$work/src/door.sh"
docker rm "$run-src" >/dev/null
awm_in node install /src/hello || fail "install hello"
out="$(awm_in node hello call_needed --verb echo --args '{"text":"hello needs 2fa"}')" || fail "hello's call: $out"
echo "$out" | grep -q "hello needs 2fa" || fail "hello's call to 2fa answered $out"
docker exec "$run-node" grep -q 'name = "hello"' /state/installed.toml || fail "no pin for hello"

step "the peer hears the new node's catalogue change"
for _ in $(seq 300); do
    awm_in peer gateway table | grep -q '"name": "hello"' && break
    sleep 0.1
done
awm_in peer gateway table | grep -q '"name": "hello"' || fail "the peer never learned hello"
out="$(awm_in peer hello echo --text "from the peer")" || fail "hello from the peer: $out"
echo "$out" | grep -q "from the peer" || fail "hello from the peer answered $out"

step "a changed plugin reloads hot, with no gateway restart (R144)"
core_pid() { awm_in node status | grep -o '"core_pid": [0-9]*'; }
before="$(core_pid)"
docker exec "$run-node" sh -c 'echo "# changed" >> /state/installed/hello/run.sh'
out="$(awm_in node reload --restart hello)" || fail "reload: $out"
echo "$out" | tr -d ' \n' | grep -q '"restarted":\["hello"\]' || fail "the reload did not restart hello: $out"
out="$(awm_in node hello echo --text "after the reload")" || fail "hello after the reload: $out"
echo "$out" | grep -q "after the reload" || fail "hello after the reload answered $out"
[ "$(core_pid)" = "$before" ] || fail "the reload restarted the gateway"

step "an isolated session calls through the door with its caller token (R109 item 7)"
awm_in node install /src/cch >/dev/null || fail "install the stub harness"
door() { docker exec "$run-node" bash /src/door.sh "$@"; }
rpc() { printf '{"jsonrpc":"2.0","id":1,"method":"%s","params":%s}' "$1" "$2"; }
door - "$(rpc initialize '{}')" | head -1 | grep -q " 401 " || fail "the door let in a call with no token"
door guess "$(rpc initialize '{}')" | head -1 | grep -q " 401 " || fail "the door let in an unknown token"
out="$(door good "$(rpc initialize '{"protocolVersion":"2025-06-18","capabilities":{}}')")"
echo "$out" | grep -q '"serverInfo"' || fail "initialize through the door: $out"
out="$(door good "$(rpc tools/call '{"name":"hello","arguments":{"verb":"echo","args":{"text":"from the box"}}}')")"
echo "$out" | grep -q "from the box" || fail "hello echo through the door: $out"
out="$(door good "$(rpc tools/call '{"name":"hello","arguments":{"verb":"whoami"}}')")"
echo "$out" | grep -q 'untrusted' || fail "the door's caller is not the untrusted session: $out"
out="$(door good "$(rpc tools/call '{"name":"hello","arguments":{"verb":"add","args":{"a":1,"b":2}}}')")"
echo "$out" | grep -q 'whitelist' || fail "the door ran a verb off the token's whitelist: $out"
awm_in node uninstall cch >/dev/null || fail "uninstall the stub harness"

step "uninstall runs hot on both nodes"
awm_in node uninstall hello >/dev/null || fail "uninstall hello"
for _ in $(seq 300); do
    awm_in peer gateway table | grep -q '"name": "hello"' || break
    sleep 0.1
done
! awm_in peer gateway table | grep -q '"name": "hello"' || fail "the peer still lists hello"

printf '\nPASS: the install test\n'
