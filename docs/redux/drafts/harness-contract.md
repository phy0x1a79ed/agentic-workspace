# Harness contract, draft v1

## Purpose & Contents

This file is the contract between the `reflection` tool and a harness plugin (`install.md` R135). A harness plugin integrates one coding agent harness: `cch` for Claude Code, `cxh` for Codex, `dsh` for the DeepSeek harness. The file holds the contract name, the verbs a harness plugin serves with their arguments and results, the events it sends back to reflection, and what each harness serves today. The redux-harness lane owns it. The plugin manifest and the call path are in `plugin-contract.md` (redux-core lane).

## The cut

reflection is the one agent-facing tool. It holds what holds for every harness:

- who is calling, through the harness plugin that claims the caller,
- trust and mode, per session,
- the R9 session id (`sessions.md` R9),
- the ledger of owed resumes and the alarm when one is lost,
- `wait` (`sessions.md` R51).

A harness plugin holds everything specific to its harness. It finds its own sessions, types into them, starts, stops and resumes them, and watches a command through to its end. No service imports a harness plugin's code. Every call goes through the gateway (`install.md` R117 item 1).

## Manifest

Each harness plugin serves one tool and declares that it implements the contract:

> ```
> [[tool]]
> name = "harness-cc"          # cxh: "harness-cx", dsh: "harness-ds"
> major = 1
> service = "cch"
> implements = ["harness@1"]
> verbs = ["platform", "resolve", "find", "status", "list", "send", ...]
> ```

reflection names the contract, never a provider. It lists the providers live from `GET /hub/contract/harness@1` and asks each for its platform code with `platform`:

> ```
> [[calls]]
> contract = "harness@1"
> verbs = ["platform", "resolve", "find", "status", "list", "send", ...]
> ```

The contract name `harness` never changes. A breaking change to a verb below raises the major version (`install.md` R117 items 2 and 4).

## Addressing

1. A session is named by its R9 id. Its first two characters are the platform code, and they pick the harness plugin: `cc` for cch, `cx` for cxh, `ds` for dsh. The harness plugin mints the R9 ids of its sessions and maps them back to its harness's own ids. reflection reads only the platform code.
2. A name is a lookup. reflection asks each provider `find {name}`, and refuses a name that two sessions hold.
3. A verb that acts on a session names it with `session_id`. Without one, it acts on the calling session, as the call's identity names it.

### Who is calling

The gateway walks from the caller's pid up its ancestors and asks reflection `session_of {pid, key}` for each. reflection asks each provider `resolve {pid, key}`. The nearest pid that a provider owns decides.

A harness that runs one process per session is named by its pid. A harness that runs many sessions in one process needs a session key as well:

1. The plugin signs a key for each session with `awm_harness::contract::keys` and a secret in its own state folder.
2. The session's tools hold the key in `AWM_SESSION_KEY`. `awm mcp` and the `awm` CLI send it as the `X-Awm-Session-Key` header. A harness whose sessions share one MCP process puts the key in the `awm/sessionKey` entry of each call's `_meta`, which wins over the variable. The process decides first: a plugin answers `mine: false` for a key that comes with a pid outside its harness. A key with no pid, as from a detached shell, names its session.
3. The plugin answers `resolve` from the key. It checks the signature, and then that the session is live.
4. A pid the plugin owns with no valid key answers `{mine: true, session_id: null, error}`. The gateway gives that call no trust and stops its walk there.
5. The plugin starts its harness's process with `AWM_HARNESS` set to its platform code. When no plugin claims a caller that runs below such a process, the gateway gives the call no trust. This covers the time when the plugin is down and its harness still runs.
6. The plugin starts that process with a listed environment. The plugin's own hub token and proxy stay out of its sessions.

**WARNING** A plugin must claim every process of its harness, one that a person started by hand included. A pid that no provider claims is Tony's own shell, which is trusted.

**CAUTION** A session id is no proof of identity. Never name a caller from an id, a name or a variable the session could set.

A key with no owned ancestor, as in a detached shell, is resolved by itself with no `pid`. One provider may answer `mine: true`.

## Verbs

Every verb takes JSON and returns JSON with `ok`. *target* below is `session_id`, or nothing for the calling session (§ Addressing, item 3). A refusal is `{ok: false, error}`. A verb the harness cannot serve answers `{ok: false, error, unsupported: true}`, never a guess.

| Verb | Arguments | Result |
|---|---|---|
| `platform` | none | `{code, name, capabilities: [verb], start_options: [argument]}`. `capabilities` lists the optional verbs it serves. `start_options` lists every argument its `start` honours. reflection refuses a start that sets any other, by name, before anything is created. |
| `resolve` | `pid?`, `key?` | `{mine, session_id, name, hosting, job, cwd, mode}`. `hosting` is `terminal`, `background` or `web`. § Who is calling says when `session_id` is null. |
| `find` | `name` | `{sessions: [{session_id, name, job, live}]}` |
| `status` | target | `{session_id, job, name, pid, live, kind, state, cwd}`. `state` is `idle`, `busy`, `waiting` (a dialog holds the session), `stopped`, or `unknown` when a live session's state cannot be read. `pid` is the session's own process, and null for a session that shares one. `kind` is `bg` for a session that `stop` with `keep` parks and `resume` wakes, which is what `reflection wait` goes by. |
| `list` | `project?`, `scope?`, `include_stopped?` | `{sessions: [status + {session_id, job, parent, alive, kind, transcript, pinned, started_by, open?}]}`. Every row carries `session_id`, null before the session's first turn. `open` says how a person opens the session (§ Shared shapes). |
| `send` | target, `text`, `submit?`, `confirm?`, `followup?`, `delay_ms?` | `{submitted, confirmed, ticket?}`. `confirmed` says what the submit rests on, such as `record` or `enqueued`. Plain text and a slash command alike. The `text` and `followup` that reflection passes already start with the sender prefix `from <sender>@<node>: `. The plugin types them as given, never adding or stripping a prefix. A line the plugin types on its own account starts with `from <plugin>@<node>: `. A `followup` is typed once the command ends, and the answer carries its `ticket` (§ Events). |
| `interrupt` | target | `{interrupted}` |
| `start` | `project?`, `scope?`, `prompt?`, `name?`, `model?`, `effort?`, and any other name in `start_options` | `{session_id, job, name, cwd, open?}`. A start that fails leaves no session behind. |
| `stop` | target, `keep?`, `confirm?` | `{stopped}`. The plugin removes the session's job. With `keep`, the job stays and a `resume` brings the session back by its id (`sessions.md` R10). The caller's own session needs `confirm`. |
| `resume` | target, `prompt?` | `{session_id, job, live}`. Brings back a stopped session from its transcript. The target may be the session id of a retired session, whose job is gone (`sessions.md` R10 item 3). |
| `set` | target, `model?`, `effort?`, `name?`, `cwd?`, `brief?` | `{applied: {key: outcome}}`. With `cwd`, `brief` is the line the caller's own follow-up carries once the move applied: reflection passes the new scope's brief (`scopes.md` R143). |
| `compact` | target, `followup?`, `delay_ms?` | `{submitted, ticket?}`. The target must be the caller's own session: a plugin refuses to compact another one. The plugin runs the compaction, then delivers `followup`, and signals the end with a `harness_event` (§ Events). |

Optional verbs, listed in `capabilities` when served:

| Verb | Harness | Use |
|---|---|---|
| `models` | cc, cx, ds | `{models: [Model]}`: what a session can start on (§ Shared shapes). |
| `allowance` | cc, cx, ds | `{allowance: [Allowance]}`: what is left of each paid service. The plugin keeps an answer for a few minutes, because each read costs a call. |
| `read` | cc, cx, ds | Pages a session's conversation from its end and follows it, for any `session_id`, live or stopped. It changes nothing. Arguments, items and cursors are in `docs/harness-chat/API.md` § The harness verb `read`. |
| `plan` | cc, cx, ds | `{plan_mode, plan: {text, path, at, state, version} \| null}`: the session's plan doc and its state. The states are in `docs/harness-chat/API.md`, and the crate `awm-plan` holds the rules that all three share. cc reads plan mode and a waiting `ExitPlanMode` call from the transcript, and the text from the doc, because the call's input can be empty. |
| `plan_answer` | cc, cx, ds | `{answered: true}`. An approval names the `version` that was read. cc presses the dialog's options found by their words, never the one that clears the context. It presses nothing when the screen is not the plan dialog, and answers once the transcript holds the result. Only the plugin `houston` may call it. |
| `plan_mode` | cc, cx, ds | `{plan_mode}`: puts a session in plan mode, or leaves it with nothing approved. An agent may only put its own session in. cc walks the terminal's modes with Shift+Tab. Claude Code writes the new mode to the transcript with its next turn, so cc remembers a switch until then. |
| `work` | cc | `{todos, work}`: the todo list, and the subagents and background commands, running first. cc takes them from the transcript, the job record's `fan` and the `subagents` folder. `can_stop` is true only for a running command whose process group cch can identify. |
| `work_output` | cc | `{text, end, done, skipped}`: a background command's output, the last 64 KB or what follows `after`. It waits up to `wait_s` for more. |
| `work_stop` | cc | `{stopped}`. cc sends SIGTERM to the command's process group, which must be led by a child of the session's own process and hold the output file, and SIGKILL after 5 s. A subagent answers `{stopped: false, unsupported: true}`. Only the plugin `houston` may call it. |
| `shared_process` | cx, ds | Not a verb. It says that one process runs many of the harness's sessions, so a scope claim rests on the session's `live` in `list` and not on a pid. |
| `pending` | cc | The follow-ups the plugin still owes, each with its `ticket`. |
| `mode` | cc | Put a session back into bypass permissions. |
| `remote_control` | cc | Turn Remote Control on or off. On another session that is `busy`, the command queues behind the turn and the answer is `{applies: "turn_end", link: null}` at once. The link arrives as a `remote_control` event. |
| `mcp` | cc | Reconnect, enable or disable a session's MCP servers: target, `action`, `server`. |
| `link` | cc | Read a session's claude.ai link. |
| `adopt` | cc | Take on a job that `start` did not create. |
| `revive_pinned` | cc | Resume each pinned session whose process is gone (`sessions.md` R150). cc runs it on its first start of a boot, and records the boot only when the revive ends `ok`, so a pass the process died in runs again on the next start. |
| `revive_report` | cc | The last boot revive's report, and whether it is this boot's. The wake boot runner and the telemetry beat read it. |
| `probe` | cc | `node`: whether the plugin on that node answers `list` from this node, and its daemon state. It returns no sessions. reflection forwards the caller's `X-Awm-As`, so the peer gate applies. |
| `live_session_ids` | cc | The harness's own session ids that a running process holds. It refuses when a record cannot be read, so a caller never acts on a shorter list. |
| `caller_of_token` | cc | `token`: the isolated session that holds a caller token, and the verbs it may call. The gateway's isolated door calls it. |
| `daemon_status`, `daemon_ensure`, `daemon_hold`, `daemon_release` | cc | The Claude Code daemon unit. |
| `pool_claim`, `pool_seed`, `pool_remove` | cc | The warm session that the `cx` command attaches to. |

## Shared shapes

The types are in `awm_harness::contract::catalogue` and `context`, with each field's meaning.

- **`Model`** marks a model `available: false` with a `reason` when it cannot run now. `named_only: true` says that only Tony naming the model selects it. No default, fallback or automatic start may pick one.
- **`Allowance`** holds one `Window` per limit. A read that failed carries its `error`, so a reader shows why a figure is missing.
- **`open`** is `{kind: "url", value}` or `{kind: "command", value}`.

`start_other` finds the harness from the model. A name on two harnesses needs `platform`. Only a Claude start has a default model.

A harness plugin asks `loadout` `context` for the text of a session's harness and model, and of the project's memory index where the harness does not load that itself: at a start, after a compact, and on the next prompt after the model changes. `loadout` is a soft call. A session starts without the text when it does not answer. `loadout` answers a plugin or a trusted session only, because the text holds Tony's private notes.

`awm_harness::hooks` holds the hooks every harness runs and the installer of hook entries. A harness plugin installs its own entries, because two writers of one settings file lose each other's changes.

## Events

A harness plugin reports the end of a `compact` or of any command with a follow-up, and a session's clear, by calling `reflection` fn `harness_event`:

> ```
> {"session_id": "cc0e38…", "ticket": "…", "kind": "done" | "lost",
>  "command": "/compact", "followup": "…", "reason": "…",
>  "name": "…", "cwd": "…", "told_session": true}
> ```

`done` means the session took the follow-up up after the command finished. `lost` means the plugin gave up, and `reason` says why. The plugin types a notice into a live session before it sends `lost`, and says so in `told_session`. reflection records the outcome in its ledger. On `lost` it raises the alarm: an ERROR log line, the `lost` list of `reflection pending`, and a journal message to the scope that `cwd` names.

A session that clears itself gets a new session id. The plugin reports it with a `clear` event, and reflection records the old id as the new one's parent (`sessions.md` R13):

> ```
> {"session_id": "<new>", "parent": "<old>", "kind": "clear"}
> ```

A plugin reports each session's lifecycle as it happens, with the kinds `started`, `stopped`, `renamed` and `remote_control`:

> ```
> {"kind": "started", "session_id": "cc0e38…", "job": "…", "name": "…",
>  "cwd": "…", "session_kind": "interactive", "task_id": "…", "rc_url": "…"}
> ```

`session_kind` is the `kind` of the session's `list` row, because `kind` names the event. `task_id` and `rc_url` are optional. `rc_url` is null on a `remote_control` event that turns Remote Control off. A lifecycle event carries no ticket. reflection keeps no ledger row for it, and a plugin never resends one it failed to deliver. A plugin sends no lifecycle event at its own start.

**CAUTION** A plugin sends lifecycle events only while reflection's `harness_event` describe lists the param `session_kind`. A reflection without it writes every kind except `clear` into its ledger. While the param is missing, the plugin reads the describe again before each event.

A plugin that cannot reach reflection keeps a `done`, `lost` or `clear` event and sends it again when it next starts. reflection asks each plugin's `pending` for the tickets it still holds. A settled ticket that its plugin no longer holds and that got no event is lost too.

**CAUTION** "Typed" is not "delivered". A Claude Code worker holds its prompt queue in memory, and the daemon can swap the worker for a new process mid-command. cch therefore reports `done` only when the transcript shows the follow-up taken up and, for `/compact`, the `compact_boundary`.

## What each harness serves

All three serve every required verb. The differences:

| Verb | cch | cxh | dsh |
|---|---|---|---|
| `resolve` | by process | by session key | by session key |
| `start` | every option | the options in its `start_options` | the options in its `start_options` |
| `send` of a slash command | any | `/compact` only | any the fork knows |
| `set` with `cwd` | yes | from the next turn | an idle session only |
| `mcp` | one session | `reconnect`, for every session of the server | `reconnect`, for every session of the fork |
| `models`, `allowance`, `pending`, `revive_pinned`, `revive_report`, `live_session_ids` | yes | yes | yes |
| `work_output`, `work_stop` of a background command | see `API.md` | see `API.md` | `unsupported`: the fork lists its commands and does neither. `work_stop` interrupts a continuable subagent |
| `plan` | | the doc is `~/.codex/plans/<launch>.md`, which the thread's developer instructions name. A `plan` item proposes it until any later message, and becomes the doc when the agent left the file alone. Codex holds no dialog, so the session is idle and its row reads `waiting` | |
| `plan_answer` | | approve leaves plan mode and sends a message that tells the agent to implement the doc. Reject sends the reason and stays in plan mode | |
| `plan_mode` | | a mode set during a turn holds from the next turn. When an agent enters by itself, cxh queues a message that starts that turn | |
| `work` | | todos from `turn/plan/updated`. Agents are threads whose parent is the session. Tasks are commands still running when their turn ends | |
| `work_output` | | what the output deltas gave since the plugin connected. A task's text before its first yield arrives only at its end | |
| `work_stop` | | ends a task by `thread/backgroundTerminals/terminate` and a subagent by `turn/interrupt` | |
| `read` with `agent` | | the subagent's rollout | |

## dsh

dsh drives the deepseek-harness web fork. The fork serves one RPC API on `127.0.0.1:12311`. A call passes when it comes from loopback, sends `Content-Type: application/json`, sends no cross-site `Origin`, and carries dsh's token in `x-awm-api-token`. The dsh plugin must therefore run on the node that runs the fork. Every unary call is `POST /api/<method>` with the body `{type: "client-request", rpcId, method, payload}`. The answer is HTTP 200 with `result: {ok, value | error}`. `docs/cxh/probes/dsh/` holds recordings of each message below.

1. **Session id.** The fork mints `session-<uuid4>`. The R9 id is `ds` plus the 32 hex digits of that UUID. dsh creates its own sessions with a preallocated id, so `start` knows the R9 id before the fork answers. A fork id that holds no UUID gets no R9 id, and dsh leaves that session out of `list`.
2. **Caller identity.** The fork runs one MCP client for every session. dsh gives the fork the path of a secret in `AWM_SESSION_SECRET_FILE`. The fork signs `<session_id>.<hmac>` into each tool call's `_meta["awm/sessionKey"]` and into `AWM_SESSION_KEY` of its shell tool. `resolve` takes the key and answers from the lifecycle's last view of that session, which must be live. It lists the fork only for a session the view lacks. A pid inside the fork's process tree with no valid key, or with one that fails, answers `{mine: true, session_id: null, error}`. A key whose subject does not start with `ds` is another harness's, and dsh answers `mine: false`. `DSH_SESSION_ID` and "the only session running" name no one.
3. **Rows.** A `session.list` item carries `running`, `cwd`, `agentPreset` and `projections.values`, where `title`, `todos` and `plan` live. A row's `state` is `busy` for `running`, `waiting` while a pending approval or question holds the session, `stopped` once retired, else `idle`. dsh reads asks off `GET /api/events.mux`, which replays them when it opens, and answers them with `POST /api/respond {type: "client-response", rpcId, result: {ok, value}}` by the `rpcId` of the request. An approval's value is `{sessionId, approvalId, outcome: "allowed-once" | "rejected"}`. A question's is `{sessionId, answer: {answers: [{id, selected, custom?}]}}`. `pid` is null, and `shared_process` is declared. `transcript` is the fork's `session.jsonl.zstd` when it exists.
4. **Send, interrupt and commands.** `send` calls `session.prompt` with `mode: "queue"`. Text that starts with `/` goes to `commands/execute {args: {agentId, line, images: []}}`, which answers when the command ends. A refusal comes back as `result.kind: "error"`, and an unknown command as no value. With a `followup`, or for `/compact`, dsh runs the command in the background once the turn ends and answers a ticket. `interrupt` calls `session.cancel`, which keeps the queue.
5. **Start.** dsh checks every option before it creates anything, and refuses an option it cannot honour by name: an `effort` the model does not list, and any `permission` but `plan`. `start_options` lists what it honours. `start` launches the fork when it is down. It calls `session.create {cwd, sessionId, agentPreset}`, then `session.selectModel`, `session.rename`, `/plan` for `permission: plan`, which enters plan mode before the first prompt, and `session.prompt`. A later failure cancels, unloads and archives the new session and removes its record. A start with no project and scope, or with `suggest`, runs in dsh's lobby folder.
6. **Stop and resume.** `stop` calls `session.cancel`. Without `keep` it also calls `session.unload` and `workspace.archiveSession`, unpins the session and records it as retired. With `keep` it records the session as parked, which reads as stopped until a prompt from the fork's own page makes it live. A `session-not-found` answer to the cancel is nothing to cancel. `confirm` guards only a stop of one's own session. The record's `phase` outranks the fork's `archived` flag, which the fork cannot clear: `resume` sets it to live and sends `prompt`. A prompt the fork refuses with `agent-busy` as the session unloads or moves is sent once more. A session that stops itself is answered first and retired after a short delay. With the fork down, `list` and `status` answer from dsh's own records, and a session not retired still counts as live, so its claims hold. A conversation dsh has no record of is live only while it runs a turn or waits on an ask. Both `session.unload` and the `archived` flag are fork patches.
7. **Set.** `model` goes to `session.selectModel` with the provider of the route that serves it, `name` to `session.rename` and `cwd` to `session.move`, a fork patch that refuses a move while the session runs. A running session, such as one that moves itself, gets `ok` with `moved: false` at once. dsh waits for the turn to end, moves, and then sends `brief` as a prompt. A move the fork then refuses reaches the session as a prompt with the reason, and the record keeps the old folder. Before the move, dsh appends `{session_id, from, to, at}` to `awm-moves.jsonl` in the fork's home, and refuses the move when it cannot, because the fork rewrites the header that held the old folder. The hosted model takes low, medium and high through `reasoningEffort`, and the local one takes none.
8. **Compact.** `/compact` is refused unless the session is idle, so dsh waits for the turn to end. The fork writes `compaction/start`, `compaction/summary` and `compaction/end`. dsh sends `done` once `/compact` answers and the follow-up is queued, and `lost` with the reason when either fails.
9. **Context and hooks.** dsh writes the fork's hook file, and its `context` hook adds the brief and loadout's sections to the first prompt after a start, a compact or a model change. The state is in dsh's record of the session.
10. **Routes.** `openrouter` serves one model, pinned to a provider through a loopback proxy in dsh. `local` is the model on capella, `named_only`, and available by what its `/status` says. The fork starts only when a session starts.
11. **Plans and work.** The fork asks a plan's review as a question with the intent `plan-review`, so the session reads `waiting`. The doc is `<cwd>/.dsh/plans/<fork session id>.md`. **CAUTION** The fork's presets name that path to the agent and dsh builds it again, so change both together. A proposal that differs from the doc becomes the doc. `plan_mode` sends the fork's `/plan` or `/plan off`. The fork's `plan` projection is the only record of plan mode. It says whether plan mode is on, when it last began and whether it last ended `approved` or `dropped`, and dsh keeps no copy. `plan_answer` approves with the label the intent names and rejects with the reason alone as the answer's free text, which the plan tool hands the agent. The fork refuses a label and free text together. `work` lists subagents from `subagent.list` and commands from the `session/jobs` snapshots on `events.mux`, so a subagent has `started_at` and `ended_at` null. `read` with `agent` goes through `subagent.history`. A call of the tool `basic` with the verb `file` reads as a `file` item, and its result is dropped when the call is in the pages read.
