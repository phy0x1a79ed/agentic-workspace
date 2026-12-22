# Codex and DeepSeek harness probes

## Purpose & Contents

This file records how Codex 0.178.0 and the DeepSeek fork (0dc50ec7) behave where awm depends on it. It holds only what the code and the vendor docs do not say. `probes/` holds the recorded traffic, one JSON message per line, and the scripts that made it. Take test data from the recordings. Do not write message shapes by hand.

## Codex

The server is `codex app-server --listen unix://PATH`. It speaks WebSocket over the Unix socket. `initialize` needs `capabilities.experimentalApi: true`.

| Need | Call | Behaviour |
|---|---|---|
| Identity | `thread/start` with `config.mcp_servers.<name>.env` and `config.shell_environment_policy.set` | Each thread spawns its own tool process with its own environment. Two threads mid-turn each saw only their own key. `thread/resume` needs the same config again. Each MCP call also carries `_meta.threadId`. |
| Full access | `approvalPolicy: "never"`, `sandbox: "danger-full-access"` | The terminal shows "YOLO mode". Writes outside the folder work. |
| Message while busy | `thread/queue/add` | Codex holds the queue and runs it when the turn ends. An ephemeral thread refuses it. awm needs no queue of its own. |
| Compact | `thread/compact/start` | Runs as a turn. It ends with a `contextCompaction` item and `turn/completed`. |
| Folder, model, effort | `thread/settings/update` | Applies to the next turn. The `AGENTS.md` of the new folder loads. |
| Todos | `config.tools.update_plan.enabled: true` | Off by default, and the model then has no todo tool. Emits `turn/plan/updated`. |
| Plan mode | `collaborationMode: {mode: "plan", settings}` on `turn/start` | The finished plan arrives as an item of type `plan`. The mode persists until a turn sets `default`. `thread/settings/update` takes `collaborationMode` during a turn, and it holds from the next turn. An agent in plan mode writes a plan file that its `developerInstructions` name, before the first proposal and after feedback. |
| Waiting | `thread/status/changed` with `waitingOnUserInput` or `waitingOnApproval` | The question arrives as a server request, and the answer is its response. |
| Retire | `thread/archive` | Unloads the thread at once. `thread/resume` refuses an archived thread until `thread/unarchive`. |
| Idle unload | `thread/unsubscribe` | The thread closes about 60 seconds later and its tool processes exit. |
| Terminal | `codex resume <thread> --remote unix://PATH` | Shows turns that another client starts. |
| Allowance | `account/rateLimits/read` | `usedPercent`, `windowDurationMins`, `resetsAt`, `planType`. The plan is OpenAI's record of now. |
| Renew the sign-in | `account/read` with `refreshToken: true` | A running server keeps the token it read at its start, and `account/read` and `model/list` answer for the plan in that token. This call fetches a new token. It ignores an `auth.json` that names another account. |
| Reread `auth.json` | `app/list` with `forceRefetch: true` and a `cursor` that is no number | A signed-in server rereads the file for this request alone. The bad cursor makes it answer at once. Without it the call loads every app, which took 30 seconds. |

Hooks in `$CODEX_HOME/hooks.json` do not fire until each is trusted. **CAUTION** `--dangerously-bypass-hook-trust` has no effect on `app-server`. Read `key` and `currentHash` from `hooks/list`, then write `hooks.state."<key>".trusted_hash` with `config/batchWrite`. The trust is stored in `config.toml` and survives a restart. Trust only awm's own entries.

Hooks fire for nested tool calls too. A `PreToolUse` exit code of 2 blocks the call. `SessionStart` fires again with `source: "compact"`, and its `additionalContext` reaches the model. The shell tool is named `Bash`, and its input is only `command`. Every payload carries `model`.

A subagent is a thread of its own with `parentThreadId`. Filter these from session lists.

On ChatGPT's free plan, `model/list` returns only the two Luna models.

## DeepSeek fork

Calls are `POST /api/<method>`. Events arrive on the WebSocket `/api/events.mux`.

| Need | Call | Behaviour |
|---|---|---|
| Title, todos, plan state | `session.list` | Under `projections.values.title`, `.todos`, `.plan`, `.permissions`. There is no top-level `title`. |
| Busy | `session.list` | `running`. A session that waits for an approval is also `running`. |
| Waiting | mux `approval/requested`, `question/requested` | Answer with `POST /api/respond`, type `client-response`, the same `rpcId`. An approval value is `{sessionId, approvalId, outcome: "allowed-once" or "rejected"}`. Pending requests replay when the mux opens. |
| Commands | `commands/execute` with `{args: {agentId, line, images: []}}` | Returns when the command ends. An unknown command returns null. Failure comes back as `result.kind: "error"` inside a successful reply. |
| Compact | `/compact` through `commands/execute` | Refused unless the session is idle. Emits `compaction/start`, `compaction/summary`, `compaction/end`. |
| Full access | `/permission danger-full-access` | A new session starts in `workspace-write` and stops for approval. `DSH_PERMISSION_MODE` sets it for the process. |
| Plan mode | `/plan on`, `/plan off` | The model leaves through the tool `exit_plan_mode`, which asks a question. |
| Message while busy | `session.prompt` with `mode: "queue"` | The fork holds the queue. |
| History | `session.history` | Rows are `{event, view?}`. `seq` and `type` are inside `event`. |

Three things need a patch to the fork:

1. One tool process serves every session, and calls carry no session. `callToolUncached` in `packages/mcp/mcp-client/src/tools.ts` receives the `ToolExecution`, so it can add the session and its key to `_meta`.
2. No call unloads a session. `workspace.archiveSession` hides it, but `session.list` still returns it and it still accepts prompts.
3. The folder is fixed in the session header, and `session.fork` takes no folder. A move must rewrite the header.

Transcripts are `sessions/<folder slug>/<session>/session.jsonl.zstd`, compressed.
