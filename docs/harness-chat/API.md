# Houston: interfaces

## Purpose & Contents

This file fixes the interfaces that Houston's parts are built against: the harness verb `read`, Houston's HTTP and WebSocket API, and the page's message board. The decisions behind them are in `DECISIONS.md`. When a part needs a change here, change this file in the same commit.

## Parts

| Part | Where | Runs on |
|---|---|---|
| Houston's server | `core/plugins/houston/src` | mizar |
| The page and its modules | `core/plugins/houston/pages/app` | the browser |
| `read`, per harness | `core/plugins/{cch,cxh,dsh}/src` | every node |
| The passkey tap for acting, and the open approvals | `core/plugins/operations` | alcor |
| `stt`: audio to text | `core/plugins/stt` | alcor |
| `houston-node`: files and terminal | `core/plugins/houston-node` | every node but alcor and deneb |

The server calls other plugins through the SDK's `Hub` (`hub.call_with(tool, verb, args, CallOpts{node, timeout})`), and `hub.nodes_with(tool)` lists the nodes.

## The harness verb `read`

`read` pages a session's conversation from its end and follows it. It is an optional verb of `harness@1`, level `public`. It changes nothing.

Arguments: `session_id` (required, the R9 id), `limit` (default 60, at most 200), `before` (a cursor), `after` (a cursor), `wait_s` (default 0, at most 25). `before` and `after` exclude each other.

- With neither, it returns the last `limit` items.
- With `before`, it returns the `limit` items that end at that cursor.
- With `after`, it returns the items past that cursor, oldest first, at most `limit`. With nothing to return and `wait_s` set, it waits for the first change, of an item, the live text, the state or the queue, and then answers.

Result:

> {ok: true, items: [Item], start: cursor | null, end: cursor, state, queued: [{text, at, from: person|agent, sender?}], live: [{id, kind, text}], model, effort, context: {used, limit} | null, task: string | null}

- Items are in time order. `start` goes into `before` for the page before this one, and is null at the beginning of the conversation. `end` goes into `after`.
- A cursor is an opaque string. A cursor that no longer fits the file, as after `/clear`, answers `{ok: false, code: "stale_cursor"}`, and the caller reads from the end again.
- `state` is the contract's `idle`, `busy`, `waiting`, `stopped` or `unknown`.
- `queued` lists the messages the session has not taken up yet. It leaves out the harness's own notices, such as the end of a background task, because nobody sent them. `from` and `sender` mean the same as on a `user` item.
- `context.used` drops at a compaction, before the next reply. For Claude it is then an estimate: the size Claude Code recorded for what it kept, plus the size of the session's first turn, which stands for the system prompt and the tools.
- `task` is the first task in progress on the session's own list, as its terminal names it.
- `live` is the text still being written, for a harness that streams. Each entry replaces the entry with the same `id`, and an item with that `id` replaces both. cch leaves it empty.

An `Item` has `id` (stable, unique in the session), `at` (epoch ms) and `kind`:

| `kind` | Fields |
|---|---|
| `user` | `text`, `from`: `person`, `agent` or `system`, `sender` (for `agent`, as in `from <sender>@<node>:`), `images: [{ref, mime}]` |
| `text` | `text` (markdown, what the agent says). Claude Code records some of what it says between steps as thinking, and cch gives that as `text` too. Its real thinking is recorded blank |
| `tool` | `tool`, `title` (one line a person can read, such as the command's description or the file's name), `input` (text, cut at 4,000 characters), `cut`, `agent: true` when the call starts a subagent |
| `tool_result` | `for` (the id of its `tool` item), `error` (boolean), `text` (cut at 4,000 characters), `cut`, `images`, `launched: true` when the subagent goes on in the background |
| `file` | `path`, `caption` (a file the agent shows to a person, or a picture that Codex views) |
| `agent` | `title`, `event`: `started`, `finished`, `failed` or `stopped`, `text` (the subagent's report or the reason, else empty). Codex gives `started` here and no report. Claude Code and DeepSeek mark the `tool` item instead |
| `notice` | `text` (compaction, interruption, API error) |

Reasoning is left out. A `system` message is text that the harness or a hook put in, not a person or an agent: reminders, command output, task notifications.

## The harness verbs for plans and background work

All are optional verbs of `harness@1`. A private session refuses another node the same way `read` does. `plan_answer`, `work_stop` and `take_back` act, so they answer only the plugin `houston` (`call.caller_plugin()`), never an agent. Otherwise an agent could approve its own plan.

A session keeps one plan doc, a markdown file that the agent edits through every round. A later plan of the same session reuses it. Each harness has its own folder: `~/.claude/plans/`, `~/.codex/plans/` and `<cwd>/.dsh/plans/`. A row of `list` carries `plan_mode: true` while the session is in plan mode.

**`plan {session_id}`** gives `{ok, plan_mode, plan: {text, path, at, state, version} | null}`. `plan` is null until the doc has text.

- `text` is the doc's whole markdown as it is now. `at` is when it last changed.
- `version` is a hash of `text`.
- `state` is `drafting` in plan mode, `proposed` while the agent waits for the answer, `approved` after an approval, and `dropped` after plan mode ended with nothing approved. The answer can come from any client, such as claude.ai or a terminal.

**`plan_answer {session_id, version, approve, reason?}`** gives `{ok: true, answered: true}`. Approving ends plan mode, continues the work and keeps the context. Rejecting needs a `reason`, which the agent reads, and leaves the session in plan mode. The verb changes nothing when it refuses. `code` is `not_proposed` when no plan waits, and there is only an `error` when the harness's dialog does not read as expected. An approval whose `version` is not the doc's answers `{ok: false, code: "changed", error}`. A rejection needs no `version`.

**`plan_mode {session_id?, on}`** gives `{ok, plan_mode}`. `on: true` puts the session in plan mode before its next message, and an agent may ask it for its own session. `on: false` answers only the plugin `houston`. It leaves plan mode with nothing approved, rejects a proposed plan, tells the agent that the plan was dropped, and keeps the doc. An agent on Codex or DeepSeek calls `reflection enter_plan`, which passes the call on as that agent's own. Claude Code has its own tool for it.

**`work {session_id}`** gives `{ok, todos: [Todo], work: [Work]}`.

- `Todo` is `{id, text, state}`, with `state` one of `pending`, `in_progress`, `completed`.
- `Work` is `{id, kind, title, detail, state, started_at, ended_at, can_stop}`. `kind` is `agent` (a subagent) or `task` (a background command). `state` is `running`, `done`, `failed` or `stopped`. All running work is listed, and then the newest 20 that ended.

**`read {session_id, agent: <work id>, …}`** reads a subagent's conversation, with the arguments and the result of `read`.

**`work_output {session_id, id, after?, wait_s?}`** gives `{ok, text, end, done, skipped}`: a task's output. With no `after` it returns the last 64 KB, and `skipped` says that more came before. `end` goes into `after`. `wait_s` (at most 25) waits for new output or the end.

**`work_stop {session_id, id}`** gives `{stopped}`. For work that cannot be stopped from outside, such as a subagent of Claude Code, it gives `{stopped: false, unsupported: true}`, and `can_stop` is false.

**`take_back {session_id}`** gives `{texts}`: the person's waiting messages, taken out of the queue, oldest first. A message from an agent stays. An empty list means that the session took them up first. Claude Code can only pull its whole queue into the terminal's prompt, so cch types the agents' messages again, and refuses while the prompt holds unsent text.

A harness's `read` gives a `file` item for a call of the awm tool `basic` with the verb `file`, from its `path` and `caption`. The call's own result is left out.

## The tool `basic`

Houston's plugin serves a second tool, `basic`, to the agents of every node. An entry belongs to the calling session (`call.caller_session()`, `call.caller_node()`), and a call that names no session is refused.

| Verb | Arguments | Does |
|---|---|---|
| `ask` | `title`, `text?` (markdown), `options?` (strings) | adds a question, and answers `{id}` at once. The answer arrives in the session as a message. |
| `show` | `title`, `text?` (markdown), `path?`, `review?` | adds a report, which the person reads. With `review: true` it adds a review, which needs the person's approval. |
| `file` | `path` (absolute), `caption?` | shows a file in the chat. Keeps nothing: the chat item is the call itself |
| `edit` | `id`, and any of `title`, `text`, `options`, `path` | changes the session's own open entry |
| `withdraw` | `id` | closes the session's own open entry |
| `mine` | | the session's open entries |

## Events

An `Entry` is `{id, kind, node, session, name, title, text, options, path, frame, version, waiting, state, answer, at, closed_at}`.

- `kind` is `question`, `report`, `review`, `plan` or `approval`. `state` is `open`, `answered`, `dismissed` or `withdrawn`. The stored history can hold `product`, the old name of `report`.
- `waiting` says that the entry needs the person. It is true for an open question, review or approval, and for a plan while it is proposed. The page counts these and no others.
- Questions, reports, reviews and plans are kept in Houston's state folder. The newest 500 closed ones stay as history.
- A session has at most one plan entry, filled from the harness's `plan`. Houston asks each session whose row says `plan_mode`, once more when that ends, and a session whose chat opens. A drafting or proposed plan is open. An approved one is answered and a dropped one is withdrawn. A new draft opens the entry again.
- A message to a session from Houston's chat rejects its proposed plan, with the message as the reason. No message approves a plan. A message answers no review.
- `version` is a hash of the entry's text. A plan's is the harness's. An approval names the version on the screen, and an approval of another version changes nothing and answers `changed`.
- A review closes on its approval. A reply to it goes to the agent and leaves it open. A report closes on Done, with or without a reply.
- Approvals come from alcor's `operations` `open_requests`, a verb for plugins that answers only the plugin `houston`. It gives `{requests: [{request_id, type, node, reason, session_id, session_node, asked_at, expires_at, modal_url}]}`, with times in epoch seconds, and leaves out asks, device enrolments and the Ops page's own switches. `frame` is `modal_url`, the request's own page on alcor, which takes the passkey tap and then tells its parent `{type: "awm-approval", request_id, ok}`. Houston asks alcor at most every 15 s while a browser is connected, and again after `POST /api/events/refresh`. Houston answers no approval itself.
- Any other answer goes to the session with the harness's `send`, and with `resume` when the session has stopped. The text starts with `Answer to "<title>" (<id>): `. A dismissal is sent the same way, as `Answer to "<title>" (<id>): dismissed, no answer needed.` Done on a report with no reply sends nothing. The entry closes only when the message went through.

## Houston's HTTP API

The server listens on `127.0.0.1:12230`. A TLS front on mizar passes `https://houston.tony-xy-liu.com` to it.

Sign-in: every path but `/__auth/portal`, `/signed-out` and `/healthz` needs the cookie `__Host-houston`. A page load without it redirects to `https://auth.tony-xy-liu.com/signin?next=<url>`, and an API call answers 401 `{error: "signin", url}`. Alcor sends the browser back to `/__auth/portal?grant=&next=` with a signed grant. The cookie and server session expire 24 hours after sign-in. Activity and restarts leave that deadline unchanged.

Require Houston's own `Origin` for every POST and WebSocket. Send JSON for POST bodies except file uploads. Close live connections when the browser signs out or its session expires. Keep privileged approvals in alcor's passkey frame.

| Request | Result |
|---|---|
| `GET /` and static files | the page |
| `GET /api/me` | `{subject, signed_in_until, approver_origin}` |
| `POST /api/signout {}` | `{}`. Revoke this browser's Houston session and clear its cookie. Show `/signed-out` so the shared portal waits for an explicit sign-in link. |
| `GET /api/sessions` | `{sessions: [Session], nodes: [{node, ok, error}]}` |
| `GET /api/tree?days=30` | `{nodes: [TreeNode], edges: [TreeEdge], projects: [name], at}`, below |
| `GET /api/where/{id}` | `{node}`, the machine that holds the chat of an ended session. 404 `gone` when none does |
| `GET /api/models?node=` | `reflection models` of that node, and `nodes` |
| `GET /api/session/<node>/<id>/read?before=&after=&limit=` | the harness's `read` |
| `GET /api/session/<node>/<id>/draft` | Unsent `{text, version}` for this chat. All browsers signed in as the same person share it. |
| `POST /api/session/<node>/<id>/draft {text, version}` | Save against the last version read. Returns `{text, version}` with a new version or 409 `changed`. Empty text clears the draft. |
| `POST /api/session/<node>/<id>/send {text, draft_version?}` | `{submitted, confirmed, feedback?, draft_version?}`. Feedback sends a plan back. The returned version identifies the cleared draft. |
| `POST /api/session/<node>/<id>/interrupt` | `{interrupted}`. Also "force now": it ends the step, and the session takes up its queue |
| `POST /api/session/<node>/<id>/take_back {}` | `{texts}`: the person's waiting messages, now out of the queue, oldest first |
| `POST /api/session/<node>/<id>/retire {}` | `{}`. `reflection stop`: the session and its job end, and the chat stays. A later message resumes it. 422 `refused` with the reason |
| `POST /api/start {node, platform, model, effort}` | `{node, session_id, name}` |
| `GET /api/events?closed=50` | `{entries: [Entry]}`: every open entry, then the newest closed ones |
| `GET /api/event/<id>` | `Entry` with its whole `text`. The list cuts `text` at 600 characters and says so with `cut` |
| `POST /api/event/<id>/answer {text?, option?, approve?, version?}` | the `Entry` as it is now. `approve` is for a plan or a review, with `text` as the feedback when false. Approving needs the `version` on the screen. 409 `changed` when the doc differs now, and the entry then holds the new one |
| `POST /api/events/refresh {}` | `{}`. The page says that an approval was decided, and the list asks alcor again |
| `POST /api/event/<id>/dismiss {}` | the closed `Entry`. A plan, a review and an approval answer 409 `cannot_dismiss` |
| `GET /api/session/<node>/<id>/plan` | `{plan_mode, entry}`: the harness's `plan`, asked now, and the plan's `Entry` or null |
| `POST /api/session/<node>/<id>/plan_mode {on}` | `{plan_mode}` |
| `GET /api/session/<node>/<id>/work` | the harness's `work` |
| `GET /api/session/<node>/<id>/work/<work id>/read?before=&after=&limit=&wait_s=` | a subagent's `read`, with its query |
| `GET /api/session/<node>/<id>/work/<work id>/output?after=&wait_s=` | a task's `work_output` |
| `POST /api/session/<node>/<id>/work/<work id>/stop {}` | `{stopped}` |
| `GET /api/files/<node>/list?path=` | `{path, parent, entries: [{name, dir, link, size, mtime}], cut}`. No `path` gives the home folder |
| `GET /api/files/<node>/text?path=` | `{path, text, size, mtime, hash, writable}`, for UTF-8 up to 2 MB. Else 415 `not_text` or 413 `too_big` |
| `GET /api/files/<node>/raw?path=&download=` | the bytes. Only png, jpeg, gif, webp and avif come inline. Everything else is a download |
| `GET /api/files/<node>/changes?path=` | `{root, branch, files: [{path, status}]}`: git's changes of the folder's repository, or `{root: null}` |
| `GET /api/files/<node>/diff?path=` | `{path, before, after}`: one file at HEAD and now |
| `POST /api/files/<node>/write {path, text, hash}` | `{hash, mtime}`. `hash` is of the text that was read, or null for a new file. 409 `changed` when the file on disk differs |
| `POST /api/files/<node>/mkdir {path}`, `rename {path, to}`, `delete {path}` | `{}`. `rename` never replaces a file |
| `POST /api/files/<node>/upload?dir=&name=` | `{path}`. The body is the file, up to 64 MB, as `application/octet-stream`. A taken name gets a number |
| `GET /api/term/<node>?cwd=&cols=&rows=` (WebSocket) | below |
| `GET /api/machines?node=&after=` | `telemetry metrics` of alcor. With `node` it holds until that node sends a sample, at most 20 s |
| `GET /api/fleet` | Alcor returns `{nodes, services, edges, mesh, quotas}`. Each node gives session counts `{all, need}` without names. The mesh shows declared calls and their counts. |
| `GET /api/voice` (WebSocket) | below |
| `GET /api/live` (WebSocket) | below |

Errors are `{error: <code>, detail}`. Times in `me` and the sessions are epoch milliseconds. `GET .../read` answers 409 `stale_cursor` for a cursor that no longer fits, 404 `gone` for a session that is gone, and 501 `unsupported` for a harness with no `read`.

### Drafts

Send the draft version with the message. Houston clears only that version after the harness accepts the message. If another browser saved newer text, the send can succeed without clearing the draft. Read the draft again in that case. Retrying the send could duplicate the message.

Keep unsent attachments in the browser. The draft carries only text.

### Weekly quotas

Read `quotas` from the fleet response or from `gateway nodes` without a node filter. Use one row per service and weekly limit. The harnesses give no account ID, so this assumes all machines share one subscription per provider. Keep model limits separate from the overall limit.

Show `rate_24h` and `rate_7d` in percentage points of the weekly allowance per day. A null means the history is insufficient. A positive `difference_points` means usage exceeds the median for this point in the week. A `projected_percent` above 100 means the current pace would exhaust the allowance before reset.

Use `budget_points` for the period from `at_ms` to `budget_until_ms`. It ends after 24 hours or at reset, whichever comes first. Multiply the rate named by `pace_basis` by `pace_multiplier` to get the recommended rate. When `adaptive` is false, the budget spreads the remaining allowance evenly.

### The tree

A `TreeEdge` is `{from, to, kind, main}`. `from` is the older session. `kind` is `cites`, `opened`, `started` or `continues` (the same scope). A session has at most one `main` edge to it, which places it in the tree. The page shows the others only for the selected session.

`projects` only grows, and the index of a project gives its colour. `node` is empty when no record names the machine.

A node's `project` is null for a session that stands apart from the projects. The rules are in `DECISIONS.md` § tree/parents.

An `opened` edge exists only for a session of Houston's own node. Each node keeps its sessions' reading to itself.

Houston notes the projects that it sees each session work in, in `places.json` in its state folder. No other record says where a session worked before it moved. Without the file, an open in a former project places nothing.

### The live WebSocket

The browser holds one WebSocket. It sends:

- `{op: "watch", node, id, after}`: follow one conversation from a cursor. A new watch replaces the last one.
- `{op: "unwatch"}`

The server sends:

- `{t: "sessions", sessions, nodes}`: on connect and on each change.
- `{t: "conv", node, id, items, end, state, queued, live, model, effort, context}`: news of the watched conversation.
- `{t: "stale", node, id}`: the cursor no longer fits. The page reads again from the end.
- `{t: "error", node, id, error: "unsupported"}`: the watched session's harness has no `read`. The watch has ended.

- `{t: "events", open: [Entry]}`: on connect and on each change of the open entries.

After a lost connection the browser connects again and sends its last `end` as `after`.

The types are in `core/plugins/houston/pages/app/src/lib/types.ts`.

### The terminal WebSocket

It shows the tmux session `houston` of one node, which stays when the page goes. Binary frames carry the terminal's bytes both ways. A text frame from the page is `{op: "resize", cols, rows}`. A text frame to the page is `{t: "end", reason}`, and then the socket closes.

### The voice WebSocket

The page sends binary frames of audio, 16-bit little-endian mono at 16 kHz, and then `{op: "stop"}`, or `{op: "cancel"}`. Houston passes the frames to `stt`'s direct session `listen` on alcor, and its answers back:

- `{t: "ready"}`: the dictation listens. Audio sent before this is kept, up to 10 s.
- `{t: "partial", text}`: the whole text so far. Each one replaces the last.
- `{t: "final", text}`: the tidied text, and then the socket closes.
- `{t: "error", code, detail}`: `busy`, `signed_out`, `too_long`, `silent` or `failed`, and then the socket closes.

## `stt`

A singleton on alcor. It serves the direct session `listen` as above, and the verb `status` (`{ready, busy, signed_in_until, restarts, last_error}`). One recording runs at a time. It keeps no audio and no text. Only plugins may open `listen`.

## `houston-node`

The plugin runs on every node but alcor and deneb. Its tool `houston-node` has the verbs `list`, `text`, `raw` (pieces of at most 1 MB), `changes`, `diff`, `write`, `mkdir`, `rename`, `delete`, `upload` (pieces), and its direct session `terminal`. All answer only the plugin `houston`, so no agent reaches them. A refusal is an answer, `{ok: false, code, detail}`, with the codes `not_found`, `not_repo`, `denied`, `bad_*`, `not_text`, `too_big`, `changed`, `exists`, `busy` and `git`. Houston turns each into an HTTP status.
- An upload piece is `{id?, dir, name, offset, b64, last}`. A `raw` call is `{path, offset, len}`. `mkdir` takes `parents`.
- The terminal is two direct sessions, because a bridge cannot be read and written at once. Houston opens both with the same `id` in their init: `half: "out"` (with `cwd`, `cols`, `rows`) starts the shell client and sends its output, and `half: "in"` takes input and `{op: "resize"}` frames. The `out` session sends `{t: "end", reason}` when the shell ends.

- A path is absolute, or starts with `~/`. Links are resolved before any check.
- It refuses the stores of sign-ins and keys in both directions, such as `~/.ssh`, `~/.claude/.credentials.json` and `.codex/auth.json`.
- It hides what `awm_plugin_sdk::privacy::hidden_path` marks private from a call that comes from another node.
- The terminal has no such limits, because it is a shell.

## The switches and the 2FA window

Service switches and the 2FA window keep their own passkey tap on alcor. Houston frames alcor's pages `/modal/service?node=&service=&on=` and `/modal/twofa?count=&device=`, and hears `{type: "awm-approval", ok}` from them. Houston has no route that flips a switch. `/modal/service` signs in on alcor like the Ops page does: a switch outside the device's 5-minute window files a window request that names the node, the service and the state, and the page checks that request before the tap. The verbs `metrics` and `fleet` of `telemetry` are public in the manifest and answer only a plugin of alcor and the plugin `houston`.

## The page

The page is one build. Each module is a folder under `src/modules/` whose `index.ts` exports a `Module` (`src/lib/types.ts`), and the shell loads it with a dynamic import into the slot it names. Modules never import each other. They talk over the board in `src/lib/space.ts`:

| Fact or message | Posted by | Meaning |
|---|---|---|
| `sessions` (fact) | shell | the latest `sessions` push |
| `selected` (fact) | any | `{node, id}` or null: the open session |
| `events` (fact) | shell | the open entries of the latest `events` push |
| `open_file` (message) | any | `{node, path}`: show this file in the Files module |
| `view` (fact) | shell | `home`, `session`, `events`, `machines` |

A front-end update needs no awm release: the server serves `<state>/web/<version>/` when `<state>/web/current` names one, else the build that came with the plugin. A refresh loads it, and the version before stays on disk.
