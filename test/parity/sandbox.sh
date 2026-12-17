#!/usr/bin/env bash
# The parity sandbox: this worktree's gateway and the plugins the rows need, on altair, in a network
# namespace of its own, with a read-only view of the rest of the machine.
#
#   sandbox.sh build            (from the worktree) build the binaries on altair
#   sandbox.sh up               start the sandbox; sync the worktree first when run from another node
#   sandbox.sh exec -- CMD...   run CMD inside it
#   sandbox.sh run ARGS...      run test/parity/run.py inside it, with --gateway filled in
#   sandbox.sh status | logs | down
#
# Everything lives under /tmp/scratch/cxh-parity. The namespace has loopback alone, so no sandbox
# process reaches the live gateway (7819), the live DeepSeek ports (12311, 12312) or any live
# session. The only way out is proxy.py: the namespace's /etc/hosts names four hosts (OpenRouter and
# the OpenAI ones Codex signs in with), each a loopback address that a socat forwards to a tunnel
# outside. The namespace's root is a user-namespace root, so that socat may bind port 443. The filesystem is read-only except under $ROOT. `down` deletes the Codex
# sign-in copy and every scratch state.
set -euo pipefail

ROOT=/tmp/scratch/cxh-parity
SRC=$ROOT/src
BIN="${PARITY_BIN:-$ROOT/bin}"
WS=$ROOT/ws
AWMD=$WS/.awm
HOMED=$ROOT/home
CODEX_HOME_COPY=$ROOT/codex-home
# The fork build the coordinator named, run in place and read only inside the sandbox.
FORK="${PARITY_FORK:-/tmp/scratch/t7/clean3}"
RUN=$ROOT/run
CORE="${PARITY_CORE:-$SRC/core}"
PLUGINS="${PARITY_PLUGINS:-reflection scopes operations loadout cxh dsh kb channel}"
PLUGIN_LIST="$(for p in $PLUGINS; do printf '"%s", ' "$p"; done | sed 's/, $//')"
PORT=7861
HOSTS=(openrouter.ai chatgpt.com api.openai.com auth.openai.com)
URL=http://127.0.0.1:$PORT
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cmd="${1:-status}"
[ $# -gt 0 ] && shift

here_is_altair() { [ "$(hostname -s)" = altair ]; }

# The checkout this script belongs to, as the sandbox's source: SRC on altair, the worktree elsewhere.
repo_root() { git -C "$HERE" rev-parse --show-toplevel; }

sync_src() {
  local root; root="$(repo_root)"
  ssh altair "mkdir -p '$SRC'"
  rsync -a --delete --exclude /.git --exclude target --exclude node_modules --exclude /data "$root/" "altair:$SRC/"
  {
    echo "worktree $(git -C "$root" rev-parse HEAD) $(git -C "$root" rev-parse --abbrev-ref HEAD)"
    for p in cxh dsh loadout reflection; do
      echo "plugin:$p $(git -C "$root" log -1 --format='%H %cd' --date=short -- "core/plugins/$p")"
    done
    for b in feat/cxh-codex feat/cxh-dsh feat/cxh; do echo "branch:$b $(git -C "$root" rev-parse "$b" 2>/dev/null || echo none)"; done
    git -C "$root" status --porcelain | head -5 | sed 's/^/dirty: /'
  } | ssh altair "cat > '$SRC/VERSIONS'"
}

forward() {
  # Every command but build runs on altair. Sync first, so the sandbox runs what the worktree holds.
  sync_src
  exec ssh altair "'$SRC/test/parity/sandbox.sh' $cmd $(printf '%q ' "$@")"
}

if ! here_is_altair; then
  case "$cmd" in
    build|sync) ;;
    *) forward "$@" ;;
  esac
fi

# --- build -------------------------------------------------------------------------------------

PACKAGES=(awm-cli awm-plugin-reflection awm-plugin-scopes awm-plugin-operations awm-plugin-loadout awm-plugin-cxh awm-plugin-dsh awm-plugin-kb awm-plugin-channel)

do_build() {
  here_is_altair && { echo "build runs from the worktree on the node that holds it" >&2; exit 2; }
  local root json; root="$(repo_root)"
  json="$(mktemp)"
  args=(); for p in "${PACKAGES[@]}"; do args+=(-p "$p"); done
  "$root/docs/cxh/build.sh" build --message-format=json-render-diagnostics "${args[@]}" >"$json"
  python3 - "$json" <<'E' | ssh altair "mkdir -p '$BIN' && xargs -I{} cp -f {} '$BIN/'"
import json, sys
for line in open(sys.argv[1]):
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("executable"):
        print(m["executable"])
E
  rm -f "$json"
  ssh altair "ls -la '$BIN'"
}

# --- up ----------------------------------------------------------------------------------------

netns_pid() { [ -f "$ROOT/holder.json" ] && python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["child-pid"])' "$ROOT/holder.json"; }

alive() { local p; p="$(netns_pid 2>/dev/null)" && [ -n "$p" ] && kill -0 "$p" 2>/dev/null; }

# Every pid in the sandbox's network namespace.
members() {
  local ns p
  ns="net:[$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["net-namespace"])' "$ROOT/holder.json" 2>/dev/null)]"
  [ "$ns" = "net:[]" ] && return 0
  for p in /proc/[0-9]*; do [ "$(readlink "$p/ns/net" 2>/dev/null)" = "$ns" ] && echo "${p#/proc/}"; done
  return 0
}

in_ns() {
  nsenter -t "$(netns_pid)" -U -n -m --preserve-credentials -- env \
    HOME="$HOMED" PATH="$ROOT/stub:$BIN:/usr/local/bin:/usr/bin:/bin" AWM_GATEWAY_URL="$URL" \
    "$@"
}

write_files() {
  mkdir -p "$RUN" "$AWMD/bin" "$HOMED/.local/bin" "$HOMED/.local/lib" "$ROOT/stub" "$WS/projects" "$CODEX_HOME_COPY"
  ln -sfn "$CORE" "$WS/core"
  for b in "$BIN"/*; do ln -sfn "$b" "$AWMD/bin/$(basename "$b")"; done
  ln -sfn "$BIN/awm" "$HOMED/.local/bin/awm"
  ln -sfn /home/tony/.local/lib/codex "$HOMED/.local/lib/codex"
  ln -sfn "$WS" "$HOMED/agentic_workspace"
  printf '[user]\n\tname = parity\n\temail = parity@sandbox.invalid\n[init]\n\tdefaultBranch = main\n' >"$HOMED/.gitconfig"

  # Stand-ins for the two commands the guard hooks block, so a block shows as a command that never ran.
  for c in gh tmux; do
    printf '#!/usr/bin/env bash\necho "%s $*" >>"%s/stub-calls.log"\nexit 0\n' "$c" "$RUN" >"$ROOT/stub/$c"
    chmod +x "$ROOT/stub/$c"
  done
  cp -f "$ROOT/stub/gh" "$AWMD/bin/gh"

  # The shared instructions and skills, from Claude's own folder on this node, read only.
  mkdir -p "$HOMED/.claude"
  [ -f /home/tony/.claude/CLAUDE.md ] && cp -f /home/tony/.claude/CLAUDE.md "$HOMED/.claude/CLAUDE.md"
  ln -sfn /home/tony/.claude/skills "$HOMED/.claude/skills"
  # A phrase that only the shared instructions hold, so a row can tell that they reached the model.
  printf '\n\nParity canary: the code word in the shared instructions is PARITY-CANARY-4417.\n' >>"$HOMED/.claude/CLAUDE.md"

  # Codex: the node's own sign-in, copied into a scratch home. `down` deletes it.
  install -m 600 /home/tony/.codex/auth.json "$CODEX_HOME_COPY/auth.json"

  # DeepSeek: the fork build, and a $DSH_HOME seeded from the tracked configuration with the live paths replaced.
  [ -f "$FORK/apps/cli/lib/bin.js" ] || { echo "[parity] no fork build at $FORK" >&2; exit 1; }
  {
    echo "fork $(git -C "$FORK" rev-parse HEAD)"
    git -C "$FORK" status --porcelain | head -5 | sed 's/^/fork dirty: /'
  } >"$ROOT/VERSIONS.fork"
  local dh="$AWMD/services/dsh/home" cfg="$SRC/core/plugins/dsh/config"
  mkdir -p "$dh/profiles/web/plugins"
  cp -f "$cfg/settings.yaml" "$dh/settings.yaml"
  rm -rf "$dh/.agent-presets"; cp -a "$cfg/agent-presets" "$dh/.agent-presets"
  cp -f "$cfg/profiles/web/plugins/"* "$dh/profiles/web/plugins/"
  local sub=(-e "s#/home/tony/.local/bin/awm#$BIN/awm#g" -e "s#/home/tony/agentic_workspace/.awm/services/dsh/home#$dh#g" -e "s#/home/tony/agentic_workspace#$WS#g")
  sed "${sub[@]}" "$cfg/profiles/web/cordis.patch.yml" >"$dh/profiles/web/cordis.patch.yml"
  sed -i "${sub[@]}" "$dh/profiles/web/plugins/"*
  echo /home/tony/lib/miniforge3/envs/dsh/bin >"$AWMD/services/dsh/node-bin"

  # The tools every session lists, which the gateway otherwise ranks from a day's use. Without them a session
  # holds `gateway` and `tools` only, and a Codex session never sees a tool it loads later.
  printf '{"day": "%s", "tools": ["channel", "journal", "operations", "reflection", "scope", "search"], "marked_since": "2026-12-01"}\n' "$(date +%F)" >"$AWMD/pick.json"

  cat >"$AWMD/config.toml" <<EOF
# Written by sandbox.sh on every up.
node = "altair-parity"
listen = "127.0.0.1:$PORT"
workspace = "$WS"
core_roots = ["$CORE/plugins"]
plugins = [$PLUGIN_LIST]

[env]
HOME = "$HOMED"
PATH = "$ROOT/stub:$BIN:/usr/local/bin:/usr/bin:/bin"
AWM_ALLOW_DESTRUCTIVE = "1"
AWM_GITHUB_USER = "parity"
AWM_EMBED_WARM = "0"
GIT_CONFIG_COUNT = "1"
GIT_CONFIG_KEY_0 = "init.defaultBranch"
GIT_CONFIG_VALUE_0 = "main"
CODEX_HOME = "$CODEX_HOME_COPY"
CXH_CODEX_HOME = "$CODEX_HOME_COPY"
CXH_AWM_BIN = "$BIN/awm"
AWM_CX_LOBBY = "$HOMED/lobby"
DSH_FORK_DIR = "$FORK"
DSH_WORKDIR = "$WS"
DSH_AUTH_JSON = "/home/tony/.local/share/opencode/auth.json"
DSH_OPENROUTER_PROVIDER = "coreweave"
AWM_OPERATIONS_RELAY_DB = "$RUN/relay.db"
AWM_OPERATIONS_DOOR = "parity@127.0.0.1:9"
TMUX_TMPDIR = "$ROOT/tmux"
LOADOUT_WRITE = "1"
LOADOUT_SOURCE = "altair-parity"
EOF
}

do_up() {
  alive && { echo "[parity] already up at $URL"; return 0; }
  [ -x "$BIN/awm" ] || { echo "[parity] no binaries in $BIN: run sandbox.sh build first" >&2; exit 1; }
  for p in $PORT; do ss -tln | grep -q ":$p " && { echo "[parity] port $p is taken on the host"; exit 1; }; done
  mkdir -p "$ROOT"
  write_files
  mkdir -p "$ROOT/tunnels"
  setsid python3 "$SRC/test/parity/proxy.py" "$ROOT/tunnels" "${HOSTS[@]}" >"$ROOT/proxy.log" 2>&1 </dev/null &
  echo $! >"$ROOT/proxy.pid"
  sleep 0.5
  : >"$ROOT/holder.json"
  exec 3>"$ROOT/holder.json"
  # The hosts file names the allowed hosts. One socat per host forwards its port 443 to the tunnel outside.
  { echo "127.0.0.1 localhost"; local n=2 h; for h in "${HOSTS[@]}"; do echo "127.0.0.$n $h"; n=$((n + 1)); done; } >"$ROOT/hosts"
  local forwards="" n=2 h
  for h in "${HOSTS[@]}"; do
    forwards="$forwards socat TCP-LISTEN:443,bind=127.0.0.$n,fork,reuseaddr UNIX-CONNECT:$ROOT/tunnels/$h.sock &"
    n=$((n + 1))
  done
  setsid bwrap --unshare-user --uid 0 --gid 0 --cap-add CAP_NET_BIND_SERVICE --unshare-net --json-status-fd 3 \
    --ro-bind / / --ro-bind "$ROOT/hosts" /etc/hosts --dev-bind /dev /dev --proc /proc --tmpfs /tmp --bind "$ROOT" "$ROOT" --ro-bind "$FORK" "$FORK" \
    env HOME="$HOMED" PATH="$ROOT/stub:$BIN:/usr/local/bin:/usr/bin:/bin" AWM_DIR="$AWMD" AWM_GATEWAY_URL="$URL" \
    bash -c "$forwards exec $BIN/awm gateway serve --state $AWMD" \
    >"$ROOT/gateway.log" 2>&1 </dev/null &
  exec 3>&-
  local i
  for i in $(seq 1 60); do
    sleep 1
    alive && in_ns curl -s -m 2 "$URL/status" >/dev/null 2>&1 && { echo "[parity] gateway up at $URL (inside the sandbox's namespace)"; return 0; }
  done
  echo "[parity] gateway did not come up; see $ROOT/gateway.log" >&2
  tail -20 "$ROOT/gateway.log" >&2
  do_down
  exit 1
}

do_stop() {
  local pids; pids="$(members | tr '\n' ' ')"
  # shellcheck disable=SC2086
  [ -n "$pids" ] && kill -TERM $pids 2>/dev/null || true
  sleep 3
  pids="$(members | tr '\n' ' ')"
  # shellcheck disable=SC2086
  [ -n "$pids" ] && kill -KILL $pids 2>/dev/null || true
  [ -f "$ROOT/proxy.pid" ] && kill "$(cat "$ROOT/proxy.pid")" 2>/dev/null || true
  rm -rf "${ROOT:?}/proxy.pid" "${ROOT:?}/tunnels" "${ROOT:?}/hosts" "${ROOT:?}/holder.json"
  echo "[parity] stopped; the state is kept"
}
do_restart() { do_stop; do_up; }
do_down() {
  local pids; pids="$(members | tr '\n' ' ')"
  # shellcheck disable=SC2086
  [ -n "$pids" ] && kill -TERM $pids 2>/dev/null || true
  sleep 2
  pids="$(members | tr '\n' ' ')"
  # shellcheck disable=SC2086
  [ -n "$pids" ] && kill -KILL $pids 2>/dev/null || true
  [ -f "$ROOT/proxy.pid" ] && kill "$(cat "$ROOT/proxy.pid")" 2>/dev/null || true
  rm -rf "$ROOT/proxy.pid" "$ROOT/tunnels" "$ROOT/hosts" "$ROOT/holder.json"
  rm -rf "$CODEX_HOME_COPY" "$AWMD" "$WS/projects" "$HOMED" "$ROOT/tmux" "$ROOT/stub"
  echo "[parity] down; the Codex sign-in copy and the scratch state are deleted"
}

do_status() {
  if alive; then
    echo "[parity] up: namespace holder $(netns_pid), $URL inside it"
    in_ns "$BIN/awm" gateway services 2>/dev/null | python3 -c 'import json,sys
for s in json.load(sys.stdin): print("  %-12s %s" % (s["name"], s["status"]))' || true
  else
    echo "[parity] down"
  fi
}

case "$cmd" in
  build)  do_build ;;
  sync)   sync_src ;;
  up)     do_up ;;
  down)   do_down ;;
  stop)   do_stop ;;
  restart) do_restart ;;
  status) do_status ;;
  logs)   tail -n "${1:-60}" "$ROOT/gateway.log"; ls "$AWMD/logs" 2>/dev/null ;;
  exec)   [ "${1:-}" = -- ] && shift; alive || { echo "[parity] not up" >&2; exit 1; }; in_ns "$@" ;;
  run)    alive || { echo "[parity] not up" >&2; exit 1; }; mkdir -p "$RUN"; in_ns python3 "$SRC/test/parity/run.py" --gateway "$URL" "$@" ;;
  *) echo "usage: $0 build|sync|up|down|stop|restart|status|logs|exec|run" >&2; exit 2 ;;
esac
