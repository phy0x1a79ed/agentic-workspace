# The `cxh` plugin

## Purpose & Contents

This file holds what a reader cannot recover from the code about the `cxh` plugin: what it serves, which state it writes, what its first connection changes, and how to check a node. The harness contract lives in `docs/redux/drafts/harness-contract.md`. Each path and knob is documented on its field in `src/paths.rs`.

The plugin is one static binary, `cxh`, which the deploy places at `<AWM_DIR>/bin/cxh`. It serves tool `harness-cx` (harness@1 over Codex sessions). The same binary runs the hooks as `cxh hook <name>`, and opens a session in a terminal as `cxh open <session id or name>`.

## The Codex release

cxh drives one Codex release, `0.178.0`, installed at `~/.local/lib/codex/0.178.0/bin/codex`. Part of the app-server interface is experimental, so cxh refuses any other version and the refusal names both versions. To move to a new release, run the probes in `docs/cxh/probes`, change `CODEX_VERSION` in `src/paths.rs`, and deploy.

## Sign-in

Sign in on each node with `codex login`. The sign-in belongs to that node: never copy `auth.json` between nodes. On a node that is not signed in, Codex still lists its built-in models. cxh marks each one unavailable and refuses a `start` with the command to run. A free plan offers only the two Luna models, and `models` reports what the node's account offers.

No change of account needs a server restart. cxh takes up a new `codex login` on the next `models` or `allowance` call. It notices a changed plan within five minutes, the time one allowance answer serves, and then renews the sign-in.

## The server and the `cxh` command

cxh starts one Codex server per node on a private socket, `<AWM_DIR>/services/cxh/app.sock`, when the first verb needs it. The server outlives the plugin: restarting cxh does not end a session. A new plugin process holds no subscription to any thread, so it resumes each pinned session when it starts, and Codex would otherwise unload them about a minute later. An unpinned session lets its thread go when a turn ends and is resumed by the next verb that needs it. A `list` row calls such a session `live` with `loaded: false`.

After a bump of the pinned release, the old server keeps answering until no thread runs a turn. Every verb says so and counts the running turns. The first verb after that replaces the server, which cuts any terminal attached to it. A server this plugin did not start is never replaced. The folder is mode 0700, because Codex refuses a socket whose folder others can write to. On a node signed in to Codex, cxh starts the server when the plugin starts, so the first board start does not wait for it. A server is about 90 to 100 MB resident while idle. A warm `CODEX_HOME` brings it up in about half a second. A fresh one takes 25 to 60 seconds, because Codex builds its databases and fetches its plugin cache then.

Each `start` and `resume` returns `open`, a command that attaches a terminal to the thread:

    codex resume <thread id> --remote unix://<AWM_DIR>/services/cxh/app.sock

`cxh open <session id or name>` runs it. The terminal and awm are two clients of one thread. A person answers a question or an approval there, and cxh never does. A second terminal of the same user may attach to the socket at any time.

## State

| Path | What |
|---|---|
| `<AWM_DIR>/services/cxh/sessions/<thread>.json` | one record per session: its launch id, name, folder, scope, model, instructions, its phase (live, parked or retired) and whether it is pinned |
| `<AWM_DIR>/services/cxh/session.key` | the secret that signs each session's key |
| `<AWM_DIR>/services/cxh/pending/` | one record per compaction that owes a follow-up |
| `<AWM_DIR>/services/cxh/unsent.jsonl` | the events reflection did not take |
| `<AWM_DIR>/services/cxh/hook-state/` | one file per session, written by the hooks, with the model the session last named |
| `<AWM_DIR>/services/cxh/revive.json` | the boot the last revive ran in |
| `<AWM_DIR>/services/cxh/app-server.{log,pid}` | the server's output and its pid |
| `$CODEX_HOME/hooks.json`, `$CODEX_HOME/config.toml` | the hook entries cxh installs, their trust, and the instruction-file limits; `$CODEX_HOME` is `CXH_CODEX_HOME`, else `~/.codex` |
| `~/.local/state/awm/lobby/` | the lobby folder, with its `AGENTS.md`; `AWM_CX_LOBBY` moves it |

## Starting without a prompt

`thread/resume`, which a terminal's `codex resume --remote` and a server restart both need, fails until Codex has written the thread's first record. A start with no prompt writes it with `thread/inject_items`: one short developer message, no model turn, no tokens billed. Without it `open` fails with "no rollout found".

## Plan mode

A session started with `permission: plan` stays in plan mode whatever is sent. It leaves plan mode, and the board gets the plan as approved, only when the person accepts the plan in the terminal (cxh sees the thread's mode go from plan to default) or when `set` is called with `mode: default`. A person who puts the thread in plan mode from a terminal is believed.

## Identity

cxh signs a key for each session and passes it as `AWM_SESSION_KEY` in the thread's MCP server environment and in its shell environment, so two threads in one server are told apart. A Codex process that carries no valid key is claimed and names no session, so the gateway gives its calls no trust. A `codex` a person starts by hand is such a process. The key is in the thread's configuration, so `resume` passes it again.

## First connection

Each time cxh connects to a server, it does these in order:

1. It sets `project_doc_max_bytes` and `project_doc_fallback_filenames` in `config.toml`, because loadout's rendered `AGENTS.md` nears Codex's default 32 KB limit.
2. It installs awm's hook entries in `hooks.json`: its own `brief` and `subagent-cap`, and the `cx` entries of `core/hooks/table.json`, run from the deployed checkout's `core/hooks`. It keeps a backup as `hooks.json.<epoch>.cxh` and touches no other entry.
3. It trusts those entries, and only those, through `config/batchWrite`. Codex's flag that skips the trust check does nothing on `app-server`. An entry cxh did not install stays untrusted and is logged.

A missing hook file blocks nothing. Each verb's timeout in `src/verbs.rs` is the sum of its slowest steps: a cold server, the connection's setup, and its own calls. reflection's `timeout_of` in `providers.rs` is lower for `resume`, `set` and the 60 s default, which a cold node can exceed.

A block by a hook is exit code 2 with the reason on stderr.

## Verify

1. `awm harness-cx platform` answers `code: cx` with its capabilities.
2. `awm harness-cx models` lists the models the node's account offers.
3. `awm harness-cx start --project <p> --scope <s> --model <m> --prompt hi` returns a `session_id` and `open`. Run `open` in a terminal to look at the thread.
4. In that thread, ask for `echo $AWM_SESSION_KEY` and call the `awm` MCP tool `whoami`: the key is the same in both, and differs from another session's.
5. In that thread, ask for `gh pr create`: the tracked hook blocks it.
6. `awm harness-cx stop --session_id <id>` archives the session, and `resume` brings it back.

## Known limits

- Codex unloads an idle thread about a minute after its last subscriber leaves. cxh stays subscribed to pinned sessions and lets an unpinned session go when its turn ends.
- `live_session_ids` lists the threads the server holds and those a terminal resumed by id. A thread a hand-started `codex` created is not visible until it has a turn through the server.
