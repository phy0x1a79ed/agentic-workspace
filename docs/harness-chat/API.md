# Houston: interfaces

## Purpose & Contents

This file fixes the interfaces that Houston's parts are built against: the harness verb `read`, Houston's HTTP and WebSocket API, and the page's message board. The decisions behind them are in `DECISIONS.md`. When a part needs a change here, change this file in the same commit.

## Parts

| Part | Where | Runs on |
|---|---|---|
| Houston's server | `core/plugins/houston/src` | mizar |
| The page and its modules | `core/plugins/houston/pages/app` | the browser |
| `read`, per harness | `core/plugins/{cch,cxh,dsh}/src` | every node |
| The passkey tap for acting | `core/plugins/operations` | alcor |

The server calls other plugins through the SDK's `Hub` (`hub.call_with(tool, verb, args, CallOpts{node, timeout})`), and `hub.nodes_with(tool)` lists the nodes.

## The harness verb `read`

`read` pages a session's conversation from its end and follows it. It is an optional verb of `harness@1`, level `public`. It changes nothing.

Arguments: `session_id` (required, the R9 id), `limit` (default 60, at most 200), `before` (a cursor), `after` (a cursor), `wait_s` (default 0, at most 25). `before` and `after` exclude each other.

- With neither, it returns the last `limit` items.
- With `before`, it returns the `limit` items that end at that cursor.
- With `after`, it returns the items past that cursor, oldest first, at most `limit`. With nothing to return and `wait_s` set, it waits for the first change, of an item, the live text, the state or the queue, and then answers.

Result:

> {ok: true, items: [Item], start: cursor | null, end: cursor, state, queued: [{text, at}], live: [{id, kind, text}], model, effort, context: {used, limit} | null}

- Items are in time order. `start` goes into `before` for the page before this one, and is null at the beginning of the conversation. `end` goes into `after`.
- A cursor is an opaque string. A cursor that no longer fits the file, as after `/clear`, answers `{ok: false, code: "stale_cursor"}`, and the caller reads from the end again.
- `state` is the contract's `idle`, `busy`, `waiting`, `stopped` or `unknown`.
- `queued` lists the messages the session has not taken up yet.
- `live` is the text still being written, for a harness that streams. Each entry replaces the entry with the same `id`, and an item with that `id` replaces both. cch leaves it empty.

An `Item` has `id` (stable, unique in the session), `at` (epoch ms) and `kind`:

| `kind` | Fields |
|---|---|
| `user` | `text`, `from`: `person`, `agent` or `system`, `sender` (for `agent`, as in `from <sender>@<node>:`), `images: [{ref, mime}]` |
| `text` | `text` (markdown, what the agent says) |
| `tool` | `tool`, `title` (one line a person can read, such as the command's description or the file's name), `input` (text, cut at 4,000 characters), `cut` |
| `tool_result` | `for` (the id of its `tool` item), `error` (boolean), `text` (cut at 4,000 characters), `cut`, `images` |
| `file` | `path`, `caption` (a file the agent shows to a person) |
| `notice` | `text` (compaction, interruption, API error) |

Reasoning is left out. A `system` message is text that the harness or a hook put in, not a person or an agent: reminders, command output, task notifications.

## Houston's HTTP API

The server listens on `127.0.0.1:12230`. A TLS front on mizar passes `https://houston.tony-xy-liu.com` to it.

Sign-in: every path but `/__auth/portal` and `/healthz` needs the cookie `__Host-houston`. A page load without it redirects to `https://auth.tony-xy-liu.com/signin?next=<url>`, and an API call answers 401 `{error: "signin", url}`. Alcor sends the browser back to `/__auth/portal?grant=&next=` with a signed grant. The cookie lasts 12 hours.

Acting: each `POST` marked *act* needs an open lock, else it answers 423 `{error: "locked"}`. The page opens the lock with a passkey tap in alcor's frame, and the frame hands it a signed grant. The lock belongs to one signed-in browser and closes one hour after its last action. Every `POST` must name this origin in `Origin` and carry `Content-Type: application/json`.

| Request | Result |
|---|---|
| `GET /` and static files | the page |
| `GET /api/me` | `{subject, signed_in_until, lock: {open, until}, unlock_url}` |
| `POST /api/unlock {grant}` | `{lock}` |
| `POST /api/lock` | `{lock}` |
| `GET /api/sessions` | `{sessions: [Session], nodes: [{node, ok, error}]}` |
| `GET /api/tree?days=30` | `{nodes: [TreeNode], edges: [TreeEdge], at}` |
| `GET /api/models?node=` | `reflection models` of that node, and `nodes` |
| `GET /api/session/<node>/<id>/read?before=&after=&limit=` | the harness's `read` |
| `POST /api/session/<node>/<id>/send {text}` *act* | `{submitted, confirmed}` |
| `POST /api/session/<node>/<id>/interrupt` *act* | `{interrupted}`. Also "force now": it ends the step, and the session takes up its queue |
| `POST /api/start {node, platform, model, effort}` *act* | `{node, session_id, name}` |
| `GET /api/live` (WebSocket) | below |

Errors are `{error: <code>, detail}`. Times in `me`, `lock` and the sessions are epoch milliseconds. `GET .../read` answers 409 `stale_cursor` for a cursor that no longer fits, 404 `gone` for a session that is gone, and 501 `unsupported` for a harness with no `read`.

### The live WebSocket

The browser holds one WebSocket. It sends:

- `{op: "watch", node, id, after}`: follow one conversation from a cursor. A new watch replaces the last one.
- `{op: "unwatch"}`

The server sends:

- `{t: "sessions", sessions, nodes}`: on connect and on each change.
- `{t: "conv", node, id, items, end, state, queued, live, model, effort, context}`: news of the watched conversation.
- `{t: "stale", node, id}`: the cursor no longer fits. The page reads again from the end.
- `{t: "lock", open, until}`: on connect and on each change.
- `{t: "error", node, id, error: "unsupported"}`: the watched session's harness has no `read`. The watch has ended.

After a lost connection the browser connects again and sends its last `end` as `after`.

The types are in `core/plugins/houston/pages/app/src/lib/types.ts`.

## The page

The page is one build. Each module is a folder under `src/modules/` whose `index.ts` exports a `Module` (`src/lib/types.ts`), and the shell loads it with a dynamic import into the slot it names. Modules never import each other. They talk over the board in `src/lib/space.ts`:

| Fact or message | Posted by | Meaning |
|---|---|---|
| `sessions` (fact) | shell | the latest `sessions` push |
| `selected` (fact) | any | `{node, id}` or null: the open session |
| `lock` (fact) | shell | the lock's state |
| `unlock` (message) | any | ask for the passkey tap; `lock` follows |
| `view` (fact) | shell | `home`, `session`, `events`, `machines` |

A front-end update needs no awm release: the server serves `<state>/web/<version>/` when `<state>/web/current` names one, else the build that came with the plugin. A refresh loads it, and the version before stays on disk.
