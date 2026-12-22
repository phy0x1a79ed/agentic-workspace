#!/usr/bin/env bash
# rollback.sh: rehearse the written rollback in the sandbox. Run on altair with the sandbox up on the new
# build and with Codex and DeepSeek sessions in it (the boot_seed rows leave them).
#   1 retire every Codex session
#   2 stop the sandbox, clear the Codex records, remove the rendered files and hook entries of Codex and DeepSeek
#   3 start the previous release (release-bin, built by release-build.sh) on the same state, without cxh and loadout
#   4 read the stores with it
set -uo pipefail
ROOT=/tmp/scratch/cxh-parity
S="$ROOT/src/test/parity/sandbox.sh"
AWMD="$ROOT/ws/.awm"
REL="$ROOT/release-bin"
HOMED="$ROOT/home"
say() { echo "[rollback] $*"; }
claude_sum() { find "$HOMED/.claude" "$AWMD/hooks" -type f 2>/dev/null | sort | xargs -r sha256sum | sha256sum; }

[ -x "$REL/awm" ] || { say "no previous release build in $REL: run release-build.sh"; exit 2; }
say "previous release $(cat "$REL/COMMIT")"
claude_before="$(claude_sum)"
if [ "${CONTROL:-}" = 1 ]; then
  say "control: the previous release starts on the stores as they are, with no clearing"
  "$S" stop
else
"$S" exec -- python3 "$ROOT/src/test/parity/rollback.py" before || { say "step 1 failed"; exit 1; }

say "step 2: stop, clear records, remove rendered files and hook entries"
"$S" stop
rm -rf "${AWMD:?}/services/cxh" "${ROOT:?}/codex-home/hooks.json" "${ROOT:?}/codex-home/AGENTS.md"
rm -f "${AWMD:?}/services/dsh/home/hooks.json" "${AWMD:?}/services/dsh/home/global-instructions.md" "${AWMD:?}/services/dsh/revive.json"
python3 - "$AWMD/services/reflection/trust.json" <<'PY'
import json, sys
p = sys.argv[1]
try:
    d = json.load(open(p))
except FileNotFoundError:
    sys.exit(0)
json.dump({k: v for k, v in d.items() if not k.startswith("cx")}, open(p, "w"), indent=1)
PY
fi
for name in $(ls "$AWMD/bin"); do [ -e "$REL/$name" ] || find "$AWMD/bin" -maxdepth 1 -name "$name" -type l -delete; done

say "step 3: start the previous release"
PARITY_BIN="$REL" PARITY_CORE="$ROOT/release-src/core" PARITY_PLUGINS="reflection scopes operations dsh kb channel" "$S" up || { say "the previous release did not start"; tail -20 "$ROOT/gateway.log"; exit 1; }
sleep 15
say "step 4: read the stores"
"$S" exec -- python3 "$ROOT/src/test/parity/rollback.py" after
status=$?
say "gateway log lines that are errors or panics:"
grep -i -E "panic|error|failed|refus" "$ROOT/gateway.log" | grep -v -i "subscription\|social" | tail -15
say "service log lines that name a refusal or a bad id, after the previous release started:"
grep -h -i -E "panic|invalid|unknown session|reject|cannot parse|not a valid|bad id|error" "$AWMD"/logs/reflection.log "$AWMD"/logs/dsh.log "$AWMD"/logs/scopes.log 2>/dev/null | tail -15 | cut -c1-300
if [ "$(claude_sum)" = "$claude_before" ]; then say "Claude's hook and home files are unchanged"; else say "Claude's files changed"; status=1; fi
say "done, status $status"
exit $status
