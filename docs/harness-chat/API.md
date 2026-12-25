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
- `queued` lists the messages the session has not taken up yet. It leaves out the harness's own notices, such as the end of a background task, because nobody sent them. `from` and `sender` mean the same as on a `user` item. A message from the session's own subagent names `a subagent`.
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

- `Todo` is `{id, text, state}`, with `state` one of `pending`, `in_progress`, `completed`. A finished list stays until the session starts a new one. Claude Code deletes its task files when the last task is done, so `cch` then reads the list from the transcript.
- `Work` is `{id, kind, title, detail, state, started_at, ended_at, can_stop}`. `kind` is `agent` (a subagent) or `task` (a background command). `state` is `running`, `done`, `failed` or `stopped`. All running work is listed, and then the newest 20 that ended.

**`read {session_id, agent: <work id>, …}`** reads a subagent's conversation, with the arguments and the result of `read`.

**`work_output {session_id, id, after?, wait_s?}`** gives `{ok, text, end, done, skipped}`: a task's output. With no `after` it returns the last 64 KB, and `skipped` says that more came before. `end` goes into `after`. `wait_s` (at most 25) waits for new output or the end.

**`work_stop {session_id, id}`** gives `{stopped}`. For work that cannot be stopped from outside, such as a subagent of Claude Code, it gives `{stopped: false, unsupported: true}`, and `can_stop` is false.

**`take_back {session_id}`** gives `{texts}`: the person's waiting messages, taken out of the queue, oldest first. A message from an agent stays. An empty list means that the session took them up first. Claude Code can only pull its whole queue into the terminal's prompt, so cch types the agents' messages again, and refuses while the prompt holds unsent text.

**`account {}`** gives `{ok, service, signed_in, expires_at, detail, default_model, default_effort, can_set_default, credit, engine}`, level `public`, for a plugin only.

- `signed_in` is true, false, or null when the harness cannot tell. `expires_at` (epoch ms) is when the login ends, or null. `detail` is one line on what is wrong, or null. It never holds an account name or an address.
- `default_model` and `default_effort` are the harness's saved default: what a session gets when a person starts it by hand, and what a start form preselects. Of the three `start` verbs only DeepSeek's takes a start that names no model, and it uses this default.
- `credit` is `{left, total, currency}` for a harness that pays per use, else null.
- `engine` is the state of a model that the harness runs itself, else null: `{node, model, state, reason}`. `state` is `stopped`, `starting`, `ready`, `active` (it answers a session now), `busy` (something else holds it, named in `reason`) or `unknown`.

**`default_model {model, effort?}`** sets the default and gives `{default_model, default_effort}`. It answers only the plugin `houston`.

`read` also gives `agents`, the number of subagents that run now, or null when the harness does not say.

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
| `continue` | `session_id`, `node?` | gives the handover of an earlier session, and records it as the parent of the calling session |

### The handover

A handover is markdown of at most 24,000 characters: the last journal, the open tasks, and the newest whole messages of the chat that fit, without the tool calls. `basic continue` and a seeded start use one function. A private session gives no handover to another node.

`basic continue` answers `{ok, node, session_id, title, text, recorded}`, and only a trusted session. `recorded` is false when the parent could not be recorded, and the text is good all the same.

## The tool `exhibits`

Houston's plugin serves a third tool, `exhibits`, with which agents arrange what their project shows. Houston takes the project and the scope from the calling session. It refuses a session of no project and a session that is not trusted. No verb changes or deletes the file that an exhibit shows.

| Verb | Arguments | Does |
|---|---|---|
| `present` | `path`, `title?`, `group?`, `parts?`, `icon?`, `before?`, `after?` | adds an exhibit at the top of its group and exposes it in the scope. The same `path` again updates the exhibit in its place |
| `parts` | `place` | the parts that an exhibit names, each with its link, and the links that lead nowhere, § Parts and links |
| `ls` | `group?`, `all?` | the groups, and the exhibits that the scope shows |
| `find` | `query`, `all?` | the exhibits whose place or path holds every word |
| `grep` | `pattern`, `place?`, `ignore_case?`, `all?` | the lines of the exhibits' files that match, at most 100 |
| `mv` | `place`, `to?`, `icon?`, `before?`, `after?` | renames, regroups or reorders |
| `rm` | `place` | takes an exhibit or an empty group out of the project |
| `expose`, `hide` | `place` | changes what the scope shows. A group stands for all it holds |
| `group` | `group`, `title?`, `icon?`, `before?`, `after?` | makes or changes a group |
| `icons` | `query`, `limit?` | names of Tabler icons, by meaning |

- A place is `group/title`, or the exhibit's id. `all` adds the exhibits that the scope does not show.
- A `path` is absolute on the agent's machine, or `project:group/title` for an exhibit of another project on the same machine.
- A new group needs an `icon` that names a Tabler icon exactly. Houston never picks one.
- A project that is not private refuses a private file and an exhibit of a private project.

## Exhibits

Each checkout holds the project's exhibits in the tracked folder `exhibits/`. Houston writes the files through `houston-node`, and the agent commits them. One file per exhibit and per group lets two branches merge without a conflict.

- `x<8 hex>.json` is `{title, group, pos, at, source, parts?}`. Only a picture has `parts`. The highest `pos` comes first.
- `g<8 hex>.json` is `{title, icon, pos}`. The lowest `pos` comes first.
- `source` is `{scope, path}` for a file of a checkout, `{node, path}` for a file outside the project, `{project, exhibit}`, or `{plugin, page}` for a live site.

After a merge, two groups of one title show as the older one, and two exhibits of one source show as the newer one. A link to either id opens the one that shows.

The path of a scope is looked up in that scope's checkout, then in the reader's own, then in the hub's. An exhibit so follows the live file while its scope exists, and the merged copy after. The hub is the scope `dev` where the project has one, else the default branch.

The mask is the set of ids that a scope exposes. `scopes` keeps it in its database, outside git, and the hidden verb `scope exhibits` answers only the plugin `houston`. A new scope exposes nothing. The mask ends when the scope completes or is deleted.

A link `[text](x:<place>)` in the text of `ask`, `show` or `edit` is stored with the exhibit's id, so a rename does not break it. A place that does not exist refuses the call. A link in code stays as written.

**WARNING** An exhibit's page is a file that an agent wrote, so it never runs as Houston. The route `sealed` answers HTML and SVG with a `Content-Security-Policy` of `sandbox allow-scripts`. The page runs its own scripts, and it reaches neither the cookie, the storage nor the API. The only addresses it reaches are `cdn.plot.ly` and `cdnjs.cloudflare.com`, for scripts, styles and fonts, because both serve nothing but published libraries. A page holds its data and pictures inline. `present` answers `will_not_load` with the addresses in a page of at most 2 MB that the seal refuses, and `fix` with what to do.

The browser keeps the files of `raw` and `sealed`, and asks before each use. Houston checks the sign-in and answers 304 when the file's time and size still match. Sign-out clears the copies.

**WARNING** A 304 carries the same policy as the page. A browser replaces the headers it keeps with those of the 304, so a missing policy would unseal the page.

### Parts and links

An exhibit names its parts, and a link `x:<place>#<part>` leads to one of them. The description of the tool verb `exhibits parts` holds the marks and the forms of a link, because an agent reads it there.

**CAUTION** The server reads the marks from the file in `parts.rs`. Houston's page reads the same marks as it draws, in `lib/markdown.ts` for a document and in `sealed.js` for a page. Change all three together. A part that only a script makes works in the page, and the server calls a link to it broken.

- `present` and `exhibits parts` name each broken link. They refuse nothing, because an agent can write the manuscript before its figures.
- The tool answers links by id, which outlive a rename. A link by place breaks with it.
- A sealed page knows no exhibits. It tells Houston where its links and parts are, and which link was tapped. `houston.open` works only right after a tap, so no page opens a window by itself.

### The space of an exhibit

The open exhibit is the seed of a space, and its links open windows around it. A window belongs to the link that opened it and to the window that holds the link, so two links to one exhibit have a window each. A link is known by its target and its number among the links there to the same target.

- Houston keeps the windows of each exhibit beside its page's values, and no content. Each window shows the live file.
- Only Houston's page writes the windows, and it writes them whole. Two open browsers do not follow each other, and the last change wins.
- A window whose link left the text stays, and says so.
- A page that shows one part runs whole, and its window cuts out the area of the part. Its scripts and styles so work as they do in the open exhibit.
- The chain and the windows are the same on a phone, where each window fills the screen.

### Live sites

A live site is a plugin's page with its files and its own backend, on Houston's node. The plugin's author allows it: `exhibit = ["state", "save"]` in the `[[page]]` names the functions that the page may call as an exhibit. The gateway admits Houston to the plugin's service for those functions alone. An agent then presents the path `/p/<plugin>/<page>`. A page's plugin of a private project shows only in a private project.

The site runs sealed, in an origin of its own that sends no cookie. The path `/live/<ticket>/` stands in for the sign-in. The ticket is a digest of the browser's sign-in and the page's address. It opens this one site, survives a restart of Houston and ends with the sign-in. Its policy names that path as the only address, so a site keeps its libraries in its own folder.

Write a page that works as a site:

- Use relative addresses for files, functions and frames. `/p/<plugin>/<page>/` is out of reach.
- Expect no `localStorage`, no cookies and no service worker. Keep settings in the backend.
- Compare no `location.origin`. The origin of every document is `null`, also between frames of the site.
- Ignore each `message` event that the page does not know. Houston's script posts its own, marked `houston: true`, to the site's window and between its frames.
- Start a worker from a `blob:` address.
- Put a still picture for the gallery at `preview.png`.
- Draw WebGL with `preserveDrawingBuffer`, or a comment on the canvas carries an empty picture.
- A button may copy with `navigator.clipboard.writeText`. A frame inside the site needs `allow="clipboard-write"` for it. Do not rely on reading the clipboard.
- Load large files with a plain `fetch` from the page. Houston answers it from the browser's cache once the server confirms that the file is unchanged. Chrome keeps no other file of a sealed frame between two opens, such as a script, an `<img>`, a file that a worker loads, or a `fetch` with headers of its own.

**WARNING** The ticket is a key. Keep it out of every log. The TLS front, `/etc/awm/houston-tls/nginx.conf` on mizar, gives `/live/` no error log for this reason. It also allows bodies of 65 MB, just over Houston's own limit.

### The state of a page

A sealed page has no storage of its own, so Houston keeps values for it. The page and the agents of the project share them. The description of the tool verb `exhibits state` holds the page's functions, because an agent reads it there.

- The state belongs to an exhibit's id, its project and its node. Every scope of the project shares it. A file that opens from the chat is no exhibit and keeps nothing.
- Each value stands alone, and the last change of it wins. The changes list who made each one, as `tony` or a session's id.
- An agent hears nothing of a change. It reads the state when it needs it.
- A page that needs more than 256 KB, or work done on a server, is a live site.
- Houston's page sets the values for the sealed page, for the open exhibit alone. A page cannot name another exhibit.

**CAUTION** A page can hold any text, also text that a third party wrote. Take its values as data.

## Comments

A person points at a spot of an exhibit, of a file or of Houston itself and writes a comment. One store, one list and one tool serve them all, and only the destination differs. A comment on an exhibit or a file goes to the chat that shows it. A comment on Houston goes to the seat `awm/houston-support`, and `AWM_HOUSTON_SUPPORT_SEAT` names another. `SUPPORT.md` tells the seat's agent how to work.

The agent gets a message: a quote, the person's words, and a note with the spot. Houston keeps the comment before it sends it, and tries again while the agent takes no message. While the session's plan waits for an answer Houston holds the comment, because a message would reject the plan.

- `POST /api/comments {text, dictated, quote, spot, picture?, file?}` makes a comment. `file` is `{chat: {node, id}, exhibit?, title, path}`, and a comment without it is on Houston. `picture` is a PNG or a JPEG in base64. The answer is the comment, with `waits` true while a plan holds it back.
- `GET /api/comments` gives `{comments}`, those on Houston alone. A comment on an exhibit lives in its chat: its agent asks there, and `live` closes it. A comment is `{id, at, changed_at, to, on, text, quote, picture, stage, note, delivered}`. `to` is `{chat: {node, id}}` or `{seat}`. `stage` is `sent`, `fixing`, `live`, `waiting` or `done`.
- `POST /api/comments/{id}` takes `{good: true}`, which closes it at any stage, or `{text}`, which goes to the agent and sets the stage back to `sent`.
- The tool `comments` has the verbs `list`, `stage` and `picture`. An agent reaches only the comments that went to it.
- The push `{t: "comments"}` tells every page to read the list again.
- Houston keeps the newest 300 pictures in its state folder.

An element with `data-spots` handles presses for a comment itself, as an exhibit does. The page's own picker leaves it alone.

### Comments from a screenshot

On a phone, a comment on Houston starts from a screenshot that the person shares to Houston. Android alone offers this to a web page.

- The page keeps a log of what it showed in the last day, in the browser's database `houston.screens`. The time in the picture finds the entry. Only that entry leaves the phone, with the comment.
- `public/sw.js` answers `POST /shared` and no other request. Keep it so: a fault in a service worker can stop the whole page.
- A sign-out clears the log and the picture.

**CAUTION** The page loads this part apart from the rest, inside a boundary of its own. Keep it so: a fault in comments must not stop the chat.

## Houston's notes to the agent

Houston adds a note at the end of a message for what only the agent needs. The form is `\n\n<houston-note kind="dictated">…</houston-note>`. The note comes last, because a message that starts with a tag shows as a system line. Houston writes the notes and takes them out again: every `user` item, waiting message and taken-back text that passes through Houston loses its notes, and so do the names and details that a harness makes from a message. The item gains `dictated: true` or `seeded: {node, id}` instead. A message from an agent keeps its text as it is, so that no agent can hide words from the page. A person's own text that holds such a tag gets a `\` in the tag, which Houston takes out again. A slash command takes no note.

- `dictated` says that the message was dictated, that a misheard word can usually be worked out, and that the agent should ask about one that makes no sense.
- `seed` carries the `text` of a handover, with the attributes `node` and `session`.
- `comment` carries `{id, exhibit, title, path, picture, spot}` as JSON. `spot` depends on what was tapped, such as the words around a sentence, the data row of a figure's mark, or the element of a page. The verbs of the tool `comments` take the `id`, and `picture` says whether there is one.
- `houston` carries `{id, served, picture, spot}` for a comment on Houston. `served` is the build that Houston served. `spot` holds the element's `path` and place, the window, what was open, the browser and the page's build. From a screenshot it also holds `shared`, the facts of the picture, and `shown`, the parts that were on the screen.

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

Sign-in: every path but `/__auth/portal`, `/signed-out` and `/healthz` needs the cookie `__Host-houston`, or the ticket in a path under `/live/`. A page load without it redirects to `https://auth.tony-xy-liu.com/signin?next=<url>`, and an API call answers 401 `{error: "signin", url}`. Alcor sends the browser back to `/__auth/portal?grant=&next=` with a signed grant. The cookie and server session expire 24 hours after sign-in. Activity and restarts leave that deadline unchanged.

Require Houston's own `Origin` for every POST and WebSocket outside `/live/`. Send JSON for POST bodies except file uploads. Close live connections when the browser signs out or its session expires. Keep privileged approvals in alcor's passkey frame.

| Request | Result |
|---|---|
| `GET /` and static files | the page |
| `GET /api/me` | `{subject, signed_in_until, approver_origin}` |
| `POST /api/signout {}` | `{}`. Revoke this browser's Houston session and clear its cookie. Show `/signed-out` so the shared portal waits for an explicit sign-in link. |
| `GET /api/sessions` | `{sessions: [Session], nodes: [{node, ok, error}]}` |
| `GET /api/tree?days=30` | `{nodes: [TreeNode], edges: [TreeEdge], order: {projects: [name], families: [id], hues: {<project>: degrees}}, at}`, below |
| `GET /api/join?from=&to=&kind=` | `{title, text, at}`: what one edge holds, such as the journal or the handover, at most 4,000 characters |
| `GET /api/where/{id}` | `{node}`, the machine that holds the chat of an ended session. 404 `gone` when none does |
| `GET /api/models?node=` | `reflection models` of that node. Each family of models shows once, as its newest version. Its row gains `family`, the name with no version. A session can still run on another version, and a start takes it |
| `GET /api/accounts` | `{accounts: [{node, platform, ok, error, …account}]}`: every harness's `account` |
| `POST /api/accounts/default {node, platform, model, effort?}` | `{default_model, default_effort}` |
| `GET /api/session/<node>/<id>/read?before=&after=&limit=` | the harness's `read` |
| `GET /api/session/<node>/<id>/draft` | Unsent `{text, version}` for this chat. All browsers signed in as the same person share it. |
| `POST /api/session/<node>/<id>/draft {text, version}` | Save against the last version read. Returns `{text, version}` with a new version or 409 `changed`. Empty text clears the draft. |
| `POST /api/session/<node>/<id>/send {text, draft_version?, dictated?}` | `{submitted, confirmed, feedback?, draft_version?}`. Feedback sends a plan back. The returned version identifies the cleared draft. To a seat's agent, below, the text goes to its seat |
| `POST /api/session/<node>/<id>/interrupt` | `{interrupted}`. Also "force now": it ends the step, and the session takes up its queue |
| `POST /api/session/<node>/<id>/take_back {}` | `{texts}`: the person's waiting messages, now out of the queue, oldest first |
| `POST /api/session/<node>/<id>/retire {}` | `{}`. `reflection stop`: the session and its job end, and the chat stays. A later message resumes it. 422 `refused` with the reason. A seat's agent answers `{asleep: true}`: its seat sleeps it |
| `POST /api/start {node, platform, model, effort, text?, dictated?, parent?: {node, id}, project?, scope?}` | `{node, session_id, name}`. `text` is the first message, in the person's own words. `parent` seeds the session with that session's handover and records the parent, and needs a `text`. With a `scope` the session starts in it, and 422 `refused` says that another session holds it. Without one it starts in the lobby. Any effort that the model offers is allowed |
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
| `GET /api/files/<node>/text?path=` | `{path, text, size, mtime}`, for UTF-8 up to 2 MB. Else 415 `not_text` or 413 `too_big` |
| `GET /api/files/<node>/raw?path=&download=` | the bytes. Only png, jpeg, gif, webp and avif come inline. Everything else is a download |
| `GET /api/files/<node>/sealed?path=` | an HTML or SVG file as a sealed page, § Exhibits |
| `GET /api/session/<node>/<id>/exhibits` | `{project, scope, groups: [{id, title, icon}], exhibits: [Exhibit]}`: what the session's scope shows. `icon` is the drawing. An `Exhibit` is `{id, title, group, place, at, node, path, version, size, fresh, site, parts}`. `parts` are those of a picture. `site` is where a live site opens, else null. The file's fields are null when it is gone. `fresh` says that the person has not opened this version |
| `GET /api/session/<node>/<id>/exhibits/one/<id or place>` | one `Exhibit`, for a link, and in `part` the part that the link names. It looks in every checkout of the project. 404 `gone` |
| `GET` and `POST /api/session/<node>/<id>/exhibits/state/<exhibit>` | the values that an exhibit's page keeps. `POST {from, set}` changes some, and `from` names the frame that does not need to hear of it |
| `GET` and `POST /api/session/<node>/<id>/exhibits/space/<exhibit>` | the open windows around an exhibit, at most 200, as `Kept` in the page's `types.ts`. `POST` replaces the list |
| `POST /api/session/<node>/<id>/exhibits/seen {id, version}` | `{}` |
| `GET /live/<ticket>/<path>` | a file of a live site, with no cookie. 403 `ticket` when the sign-in ended |
| `POST /live/<ticket>/<function> {…}` | the function's result, § Live sites. The body is at most 24 MB. 404 `no_function` for one that the manifest does not name |
| `POST /api/files/<node>/upload?dir=&name=` | `{path}`. The body is the file, up to 64 MB, as `application/octet-stream`. A taken name gets a number, and a missing folder is made |
| `GET /api/term/<node>?project=&scope=&cwd=&cols=&rows=` (WebSocket) | below |
| `GET /api/fleet` | Alcor returns `{nodes, services, edges, mesh, quotas}`. Each node gives session counts `{all, need}` without names. The mesh shows declared calls and their counts. |
| `GET /api/history?after=` | `telemetry history` of alcor, below |
| `GET /api/jobs` | `{jobs: [Job], nodes: [{node, ok, error}]}`: the outsourced jobs of every node, below |
| `GET /api/seats` | `{seats: [channel's seat rows], secretary, error}`: `channel list kind=seat`, or its last good answer with the `error` of this read. `secretary` is the seat that Home's Secretary opens, `AWM_HOUSTON_SECRETARY_SEAT`, by default `secretary/main` |
| `POST /api/seats/send {seat, text, dictated?}` | `{submitted, confirmed}`: `channel post` to a seat by name, for one with no conversation yet |
| `POST /api/session/<node>/<id>/rename {name}` | `{}`. `reflection rename`, or the title of the seat whose agent it is. 422 `refused` with the reason |
| `POST /api/seats/rename {seat, title}` | `channel patch action=settings title=`. A bot chat's seat refuses |
| `GET /api/settings` | `{version, groups: {<machine>: personal\|service\|lab\|hpc}, hidden: [service]}` |
| `POST /api/settings {version, groups?, hidden?}` | the settings with a new version, or 409 `changed`. A field that is left out stays. `groups` is empty until Tony moves a machine |
| `GET /api/voice` (WebSocket) | below |
| `GET /api/live` (WebSocket) | below |

Errors are `{error: <code>, detail}`. Times in `me` and the sessions are epoch milliseconds. `GET .../read` answers 409 `stale_cursor` for a cursor that no longer fits, 404 `gone` for a session that is gone, and 501 `unsupported` for a harness with no `read`.

### Seats

Channel's seat engine owns every seat's agent: it starts it, sleeps it and wakes it. Houston never resumes or starts one. A send, an event's answer or a retire for a session that is a seat's agent, or was its last one, goes to the seat: `channel post` and `channel close action=sleep`. Houston knows the seat from the list's `session_id`, `last_session` or `session_name`, read again when it is 30 s old.

Key a seat by its name. Its agent's session changes when the seat starts it afresh, so the page follows the seat's row to the session whose chat it shows.

### Drafts

Send the draft version with the message. Houston clears only that version after the harness accepts the message. If another browser saved newer text, the send can succeed without clearing the draft. Read the draft again in that case. Retrying the send could duplicate the message.

Keep unsent attachments in the browser. The draft carries only text.

### Weekly quotas

Read `quotas` from the fleet response or from `gateway nodes` without a node filter. Use one row per service and weekly limit. The harnesses give no account ID, so this assumes all machines share one subscription per provider. Keep model limits separate from the overall limit.

`rate_24h` and `rate_7d` are in percentage points of the weekly allowance per day. A null means that the history is too short.

`projected_percent` is where the week will end. `ratio` compares the use of the last 24 hours with the median use of the same 24 hours in past weeks, and the usual rest of the week is scaled by it. `basis` names what the forecast rests on: `weeks` for that rule, or `pace` when no past week covers it, where the last 24 hours, or else the time since the reset, simply go on. `ratio` is null with `pace`. `advice` is `slower` when the week would end over 100, `faster` when it would end under 90, else `steady`. `typical_percent` is the median use at this point of past weeks, or null.

### Machine history

Every node sends one coarse sample to alcor every 30 s, watched or not. Alcor keeps the last hour in telemetry's own folder, so the hour of a machine that died stays. `telemetry history {after?}` gives:

> {at, step_s: 30, nodes: {<node>: {samples: [Coarse], seen}}}

- Times are epoch ms. `after` leaves out the samples up to that time. A node on an older build has no entry, which differs from an entry with old samples.
- `Coarse` is `{at, cpu, cpu_temp, mem: {used, total}, net: {down, up}, drives: [{name, label, size, used, read, write}], gpus: [{name, util, mem_used, mem_total, temp}], top: [{name, cpu, mem, platform?, session?}], work: {jobs, agents}}`. `work` is the CPU load of outsourced jobs, and of agents with awm itself. Bytes, bytes per second and percent. CPU percent is of the whole machine. A value that the machine does not give is left out.
- A drive is a physical drive, whatever its partitions are. `label` is a name that a person knows, such as the size and the kind.
- `top` holds the biggest processes by CPU and by memory, at most 8. `name` is only the program. A process below a session's own process names that session, and the parts of one session add up, under the name of the busiest part. A process of a harness whose session nothing proves has a `platform` and no `session`: the servers that Codex and DeepSeek run all their sessions in are such. Command lines never leave the node.

Houston holds the answers of `/api/fleet`, `/api/history`, `/api/accounts` and `/api/jobs` and gives them at once. It reads each again every 15 to 60 s while a browser is connected, and every 5 min otherwise. A failed read is an error until one succeeds.

The live samples of `metrics` use the same `drives` in place of `disks`.

### Connections and backups

Each row of `nodes` in `fleet` gains:

- `links: [{to, key: user|service, network, state, detail, checked_at}]`, the connections that the node itself has. `state` is `up`, `down`, `signed_out` or `off`. `off` is a machine that is silent or being retired, or one that awm keeps no connection to. A check opens no login and prompts nobody: the gateway knows its own links, and `ssh status` the logins that ask a person. When the check itself fails, the last rows stay, with their time. `edges` stays as alcor's own list for the services that use it.
- `backups: [{name, enabled, last_run, ok, error, next_run}]`, times in epoch ms.
- Each row of `providers` gains `load: {share_used, at} | null`, for a cluster account. `share_used` is the group's recent use in percent of its fair share, from Slurm's LevelFS, so it can pass 100. The provider reads it at most once an hour, and only over a login that is already open, so `at` can be older while the login is closed. It is null until the first read.

`fleet` also gains `tailscale: {<machine>: <address>}`, for each machine that `edges.yml` gives a Tailscale address.

### Outsourced jobs

`outsource jobs {}` lists the promises that the node's own market holds: every open one, and those that ended in the last hour. It answers only a plugin. A `Job` is:

> {id, title, node, caller: {node, session} | null, provider, provider_node, phase, asked_at, started_at, ended_at, estimate_s}

`node` holds the market. `phase` is the market's own word: `open`, `awarded`, `started`, `settled` or `failed`. `title` names the files that the job makes and reads, never its command. No provider reports true progress, so the page shows the time since `started_at` against `estimate_s`, which is null until a provider has the job. `asked_at` is null for a job from before this field, and `provider_node` for a provider that has not registered since the market restarted.

### The tree

A `TreeEdge` is `{from, to, kind, main, at, title}`. `from` is the older session. `at` is when the content of the edge was written, and `title` names it, or null.

| `kind` | Means | Can be `main` |
|---|---|---|
| `follows` | someone named the session before it, with `continues_from` | 1st |
| `continued` | an agent called `basic continue` | 2nd |
| `seeded` | Tony started it with "Seed new session" | 2nd |
| `cleared` | the chat was cleared | 3rd |
| `started` | another session started it | 4th |
| `scope` | the session before it in the same scope, not recorded | 5th |
| `cites` | a journal of `to` cites one of `from` | no |
| `opened` | `to` opened a journal of `from` | no |
| `alike` | the two are about the same things. It also has `score`, from 0 to 1 | no |

A session has at most one `main` edge to it, which places it in the tree. The page shows the others only for a selected session. A parent in another project never is `main`, and a scope needs a project, so `scope` never links two sessions of the lobby.

An edge holds the handover, the cited or opened journal, or the last journal that `from` wrote before `to` began. For `alike` it is the last journal of `from`. `title` is null when there is no journal, and when the journal or its title is about something private. `join` then gives an empty `text`. A node whose title names something private has an empty `title`.

`order` places the projects round the circle and the families, by the id of their root, inside them. It is stable between reads: a new one slots in beside its closest match, and a full sort runs once a week at most. The sort runs behind the answer, so what is new comes last until the next read. The sessions with no project are the project `""` in `order`. `node` is empty when no record names the machine.

A node's `project` is null for a session that stands apart from the projects. The rules are in `DECISIONS.md` § tree/parents.

The records come from the journals of every node that answers. `reads`, `lineage` and `vectors` answer another node only when the plugin `houston` asks at the trusted level. Houston records a handover in the journal of its own node, beside the session's start or clear, and only that node gives its text. `journal vectors {sessions}` gives the average vector of each session's journals, `{dim, vectors: {<id>: <base64 of little-endian f32>}}`, for a plugin only. A session with no journal gets the vector of its transcript's first message when the index holds it. `journal fetch {session}` gives the posts that cover one session. `journal session_parent` takes the `how` `continued` and `seeded` beside `start` and `clear`, and `text`, what was handed over. With the `how` `follows` the last call wins, and an empty `parent` takes the link away.

Only `follows` can change. `reflection start_other` takes it as `continues_from`, and `reflection continues_from` sets it on a session that exists, ended ones included. The tree draws it, and trust and reports never read it.

Houston notes the projects that it sees each session work in, in `places.json` in its state folder. No other record says where a session worked before it moved. Without the file, an open in a former project places nothing.

### The live WebSocket

The browser holds one WebSocket. It sends:

- `{op: "watch", node, id, after}`: follow one conversation from a cursor. A new watch replaces the last one.
- `{op: "unwatch"}`

The server sends:

- `{t: "sessions", sessions, nodes}`: on connect and on each change.
- `{t: "conv", node, id, items, end, state, queued, live, model, effort, context, agents}`: news of the watched conversation.
- `{t: "stale", node, id}`: the cursor no longer fits. The page reads again from the end.
- `{t: "error", node, id, error: "unsupported"}`: the watched session's harness has no `read`. The watch has ended.

- `{t: "events", open: [Entry]}`: on connect and on each change of the open entries.
- `{t: "exhibits", node, project, scope}`: an agent changed the project's exhibits. A change of a file's content sends nothing, so the page also reads the versions when it opens the gallery.
- `{t: "state", node, project, id, from, set}`: values that the page of exhibit `id` keeps changed. `from` is the frame that changed them, or empty for an agent.

After a lost connection the browser connects again and sends its last `end` as `after`.

The types are in `core/plugins/houston/pages/app/src/lib/types.ts`.

### The terminal WebSocket

It shows one tmux session per scope, `houston-<project>-<scope>` with every sign of the two names that is no ASCII letter or digit as `_`, or `houston` for the machine when the request names no project. The session starts in `cwd` and stays when the page goes. Houston ends it two minutes after the last agent session of its scope ended. Binary frames carry the terminal's bytes both ways. A text frame from the page is `{op: "resize", cols, rows}`. A text frame to the page is `{t: "end", reason}`, and then the socket closes. The reason is `exit` when the shell ended, and `left` when Ctrl+D came at a shell's prompt, which leaves the shell running.

`GET /api/term/<node>/shell?project=&scope=` gives `{running}`. A `POST` with `{}` ends the shell first.

### The voice WebSocket

The page sends binary frames of audio, 16-bit little-endian mono at 16 kHz, and then `{op: "stop"}`, or `{op: "cancel"}`. Houston passes the frames to `stt`'s direct session `listen` on alcor, and its answers back:

- `{t: "ready"}`: the dictation listens. Audio sent before this is kept, up to 10 s.
- `{t: "partial", text}`: the whole text so far. Each one replaces the last.
- `{t: "final", text}`: the tidied text, and then the socket closes.
- `{t: "error", code, detail}`: `busy`, `signed_out`, `too_long`, `silent` or `failed`, and then the socket closes.

## `stt`

A singleton on alcor. It serves the direct session `listen` as above, and the verb `status` (`{ready, busy, signed_in_until, restarts, last_error}`). One recording runs at a time. It keeps no audio and no text. Only plugins may open `listen`.

## `houston-node`

The plugin runs on every node but alcor and deneb. Its tool `houston-node` has the verbs `list`, `text`, `raw` (pieces of at most 1 MB) `upload` (pieces), `shell {name, end?}`, `folder` (reads and writes a checkout's `exhibits/`) and `stat` (the first file that exists of each set of paths), and its direct session `terminal`. All answer only the plugin `houston`, so no agent reaches them. A refusal is an answer, `{ok: false, code, detail}`, with a code such as `not_found`, `denied`, `not_text`, `too_big` or `busy`. Houston turns each into an HTTP status.
- An upload piece is `{id?, dir, name, offset, b64, last}`. A `raw` call is `{path, offset, len}`.
- The terminal is two direct sessions, because a bridge cannot be read and written at once. Houston opens both with the same `id` in their init: `half: "out"` (with `name`, `cwd`, `cols`, `rows`) starts the shell client and sends its output, and `half: "in"` takes input and `{op: "resize"}` frames. The `out` session sends `{t: "end", reason}` when the shell ends.

- A path is absolute, or starts with `~/`. Links are resolved before any check.
- It refuses the stores of sign-ins and keys in both directions, such as `~/.ssh`, `~/.claude/.credentials.json` and `.codex/auth.json`.
- It hides what `awm_plugin_sdk::privacy::hidden_path` marks private from a call that comes from another node.
- The terminal has no such limits, because it is a shell.

## The switches and the 2FA window

Service switches and the 2FA window keep their own passkey tap on alcor. Houston frames alcor's pages `/modal/service?node=&service=&on=` and `/modal/twofa?count=&device=`, and hears `{type: "awm-approval", ok}` from them. Houston has no route that flips a switch. `/modal/service` signs in on alcor like the Ops page does: a switch outside the device's 5-minute window files a window request that names the node, the service and the state, and the page checks that request before the tap. The verbs `metrics` and `fleet` of `telemetry` are public in the manifest and answer only a plugin of alcor and the plugin `houston`.

## The page

The page is one build, and its parts share the store in `src/lib/state.svelte.ts`. One set of parts serves both widths: the class `desk` puts them side by side from 1100 px. The page's look is `docs/houston-gui/mock/index.html`.

A front-end update needs no awm release: the server serves `<state>/web/<version>/` when `<state>/web/current` names one, else the build that came with the plugin. A refresh loads it, and the version before stays on disk.
