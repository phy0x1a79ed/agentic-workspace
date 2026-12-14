# The `cch` plugin

## Purpose & Contents

This file holds what a reader cannot recover from the code about the `cch` plugin: what it serves, which state it reads and writes in place, what its first start changes, and how to check a node. The harness contract itself lives in `docs/redux/drafts/harness-contract.md`. Each knob and its default is documented on its field in `src/paths.rs`.

The plugin is one static binary, `cch`, which the deploy places at `<AWM_DIR>/bin/cch`. It needs no install step. It serves tool `harness-cc` (harness@1 over Claude Code sessions), which is off MCP. reflection is its main caller. The same binary runs the four Claude Code hooks as `cch hook <name>` and the state check as `cch state <cmd>`.

## State

cch keeps no database. It reads Claude Code's own files in place under `$CLAUDE_CONFIG_DIR`, else `~/.claude`: the session records, the daemon roster, the job records and the transcripts. It writes only these:

| Path | What |
|---|---|
| `<AWM_DIR>/services/cch/pending/` | the promise store: one record per session that owes a follow-up, and `unsent.jsonl`, the events reflection did not take |
| `<AWM_DIR>/services/cch/hold.json` | the keeper's holds on the Claude Code daemon |
| `<AWM_DIR>/services/cch/pool.json` | the pool ledger: each session the warm pool made, by canonical session id, as `spare`, `claimed` or `kept`. A session's name carries none of this, so a lost ledger makes every spare look like a person's session. An entry stays until `claude rm` deletes its job dir. The daemon drops a job from its roster when the job's process dies, so the pool also reads the job dirs the roster no longer lists. A seed that comes up after the launch wait expires gets no entry, so before each launch the pool adopts as `spare` every blank seed in the seed directory that the ledger lacks |
| `<AWM_DIR>/services/cch/isolated/` | the isolated sessions' tokens, and one Claude home per session |
| `${AWM_CX_STATE:-~/.claude/cx}/` | lineage records under `starts/`, the warm pool's state and the reboot mark |
| `~/.claude.json` | trust for an awm worktree that a session moves into |
| `~/.claude/settings.json` | the four awm hook entries, the job prefix in `env`, and a restore after a `/model` or `/effort` rewrites the user defaults |
| `~/.local/bin/awm-job`, `~/.config/systemd/user/awm-jobs.slice` | the job wrapper and its slice, see § Memory layout |
| `$XDG_RUNTIME_DIR/awm-job/` | the marks that the wrapper and the job watch share: `.started`, `.done` and `.pressure` for each scope |

`state.toml` names what `awm-statecheck` copies to `.pre-rust/` before the first Rust start.

## First start

Before cch answers any verb, it runs the first four steps in order:

1. It copies reflection's old `pending/` and the keep service's `hold.json` into its own folder, and drops a `MIGRATED` marker in each source. The sources stay for 7 days.
2. It replays the promises it owes.
3. It installs the memory layout. See § Memory layout.
4. It replaces the four awm hook entries in `settings.json` with `cch hook <name>`, and keeps a backup as `~/.claude/backups/settings.json.<ts>.cch`. It touches no other entry. Set `AWM_CCH_HOOKS=off` to skip this step.
5. In the background, it disables the old `awm-isolated-login-sync` user unit when one exists.

**CAUTION** `awm/scripts/deploy-hooks.sh` no longer carries cch's hooks. An older copy of that script adds the Python entries back beside cch's, and every hook then fires twice.

To roll back, revert the code. Copy `services/cch/pending/` back into reflection's `pending/` and remove its `MIGRATED` marker, so reflection's sweep declares no live promise lost.

## Memory layout

The keeper splits each node's memory into two groups. Core holds awm, ssh, and the Claude daemon with its sessions. Jobs is `awm-jobs.slice`, where each Bash command a session runs gets its own scope. A job that outgrows the slice dies alone, and core stays responsive. `src/jobs.rs` sizes the slice from the node's RAM. `AWM_KEEP_JOBS_MAX` sets the size, or turns the layout off.

The keeper installs the layout in this order, so the prefix never names a missing file:

1. It writes the wrapper, `~/.local/bin/awm-job`.
2. It writes the slice unit and reloads the user manager when the running size differs.
3. It points `env.CLAUDE_CODE_SHELL_PREFIX` in `settings.json` at the wrapper. A prefix that names another file stays.

The layout rests on these rules:

- The slice has a hard `MemoryMax` and no `MemoryHigh`. A soft limit throttles every process in its group instead of killing one, and that once stalled every session on a node for 90 minutes. For the same reason the daemon unit gets `MemoryHigh=infinity`.
- The slice gets no swap, so a job over its budget dies at once instead of crawling on swap.
- Each scope sets `memory.oom.group`, so an OOM kills the whole command, not one of its processes. This works on every systemd, unlike `OOMPolicy` on a scope.
- A job can thrash on file pages without running out. The job watch kills the scope that stalls most once the full slice has stalled for three ticks in a row. `AWM_KEEP_JOBS_PRESSURE` sets the stall threshold.
- The wrapper prints one `awm-job: killed:` line when the limit or the job watch ended a command, so the session learns why.

**CAUTION** The wrapper runs a command unwrapped when the slice unit or the user bus is missing. A node in that state has no job limit, and nothing reports it. Run step 7 of § Verify.

**CAUTION** A session reads the prefix when it starts. A session started before the prefix was set runs its commands in the daemon's group until it restarts.

**CAUTION** Only Bash commands and hooks go through the prefix. MCP servers and the daemon's own work stay in core.

## Daemon memory cap

The keeper caps the daemon unit's memory as a backstop against a leak in core. The default leaves the node the larger of 2 GiB and 15% of its RAM. The `AWM_KEEP_MEMORY_*` knobs override it. The keeper sets the cap on the first tick that sees its unit run, live and with no restart. A cap set this way lasts until the next boot, and the keeper sets it again after that boot.

**CAUTION** A daemon that runs in another unit, such as Claude Code's own `claude-daemon.service`, gets no cap. The keeper adopts it as it is. Run `systemctl --user show awm-claude-daemon.service -p MemoryMax` to check a node.

## Session events

cch reports `started`, `stopped`, `renamed` and `remote_control` to reflection `harness_event` as they happen. It sends them only while reflection's `harness_event` describe lists the param `session_kind`. Python reflection lacks that param and would write the events into its ledger. At boot cch reads the current state and sends nothing.

## Verify

1. Run `awm harness-cc platform`. It lists the optional verbs in `capabilities`.
2. Run `awm harness-cc list`. Every live session appears with `session_id`, `alive` and `transcript`.
3. Run `awm harness-cc pending`. It lists the follow-ups cch owes, the migrated ones included.
4. Run `awm harness-cc daemon_status`. The keeper reports the daemon unit.
5. Run `grep -c 'cch hook' ~/.claude/settings.json`. Each of the four hooks has an entry.
6. Run `cch state check`. It exits 0 when nothing in the snapshot is lost.
7. From a session, run `cat /proc/self/cgroup`. The path ends in `awm-jobs.slice/awm-job-<n>.scope`.
