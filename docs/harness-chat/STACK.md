# Houston: interview stack

The depth-first interview for Houston, the one interface to every agent session. Closed topics are in `DECISIONS.md` beside this file.

## Goal

Tony, 2026-12-17: "I can't use the Claude app and Claude like remote control to desktop anymore. That is important because I have multiple machines across the network, then I need like a unified chat for all of them, and Claude provided that by default. But now I guess AWM needs to somehow take over that functionality."

## Preferences

- 2026-12-17: exploratory, and it must not block the main session (cxh/codex-harness). "Let's try to develop that in parallel."
- 2026-12-17: depth-first interview.
- 2026-12-17: ask in plain text with options A, B, C. Never the question tool: "I'm on my phone and it blocks me from reading the rest of the chat history".
- 2026-12-17: run experiments during the interview: "you could dispatch Sonnet sub-agents to run these experiments so that we have data instead of waiting for it all at the end".
- 2026-12-17: no real build during the interview: "You're free to now write and do experiments, but please hold on actual implementation unless you want to stand up like proof of concept mocks."

## Current

cases (walk the real cases through the module design)

## Waiting on the user

- voice: whether the topic is closed (asked 2026-12-17)
- session graph: his reaction to the single radial tree, once it is redrawn

## Stack (top first)

- cases: "I want to walk through it more ... by thinking through how the real cases and features would fit". One case per message. It also settles what the first version must do.
  - Tony's framing for this topic: "the basic features that are required and see how they plug into the harness system". For each case, say which module shows it and what each harness must provide.
  - session graph (current): "instead of like a flat list, I think my real work exists as like a DAG ... it should look like the Git history branch ... Metasmith's DAG view renderer also is a good example", with projects as clusters. Doubt: the Git view "kind of forces all of the sessions to still be in a line. And for projects, I think that they do kind of go sideways".
    - Tony's direction, 2026-12-17: a combined view. "map with like an outward branching radial tree, and we can kind of rotate between these like emergent lines as they come up, which can maybe be grouped into like a Git style history". Project columns are out: "I don't think it'll be as clean cut as that".
    - Being mocked: rings are dates and the outer edge is now. Lines come from the links, not from the project field. Turning the tree brings a line to the top, and that line opens as a Git-style history.
    - Chosen 2026-12-17: one single radial view, and no second panel. "I'm really liking the radial tree view". "I really like what you did with the time going outwards radially." Panning turns the tree and moves in and out. "As we zoom in, maybe the tree can become more linear." A slider "groups nodes that are close together", so that a group draws locally as a Git-style graph, "but overall it's still ... almost like a phylogenetic tree". "the horizontal tree branches should be arc segments rather than point to point".
    - ROMA is inspiration only: "I don't want to bring back Roma".
  - files and terminal: "what I'm lacking is some way to manipulate files and run terminal commands through my phone, and I think this Houston should help us with that. That would allow me to do things like log into Codex". Widens what a stolen sign-in can do, so it goes with the sign-in topic.
  - question, plan review, approval. Requirement from Tony's own use: a question never blocks reading the chat history.
  - subagents and background tasks: "this also like huge sub-agent and background task infrastructure that Claude Code has that we also need to somehow copy over"
  - workspace view: "just looking at the workspace". Lift or fork? "I don't know if it would be worth forking something like Visual Studio Code"
  - voice: "some way to stream voice to each of the harnesses that support it. We probably want to forego doing our own speech to text for now" Tony: "we could probably cheat it somehow through like a virtual mic system". To test: a virtual microphone on the node, fed from the phone, while a terminal attached to the Claude session holds the dictation key.
    - Direction, 2026-12-17: one path for all three harnesses. One hidden Claude session turns speech into text, and Houston sends the text to any session on any machine. Tony: "pretty clever", "It'll probably be the best speech to text result we can get though, so probably worth it". His conditions: no real agent run ("we could do Haiku, I guess"), no scope, not visible anywhere. His worry: "May cause leakage or waste".
    - Tony, 2026-12-17: it is a singleton, so "it'll run on Alcor". "we might as well just bring back the speech to text plugin ... in name only, since we're re-implementing it using this clever Claude hack. I probably want it to be hot rather than only there when we need it. I mean, you can even run in a container."
    - Shape: an awm plugin `stt` on alcor, whose one verb takes audio and returns text. The hidden Claude process stays running in a container, with no tools, and restarts when it dies. Houston's voice module records on the phone and calls it. Any other plugin can call it too. The old `stt` was dropped in R134 (2a8fc7ce).
    - alcor, checked 2026-12-17: 4 cores, 14 GB of memory free, docker, Claude Code 2.1.351 with a sign-in on disk. Not tested: voice in a container there.
  - model and effort
  - new session, todos, notification
  - update a module while the page is open
- migrate-panel: "we should probably just migrate all of the fleet view over to this new control panel". Reverses the 2026-11-01 choice to keep the Control panel in Trilium (`docs/redux/queue.md` R61).
- harness-side: "the harnesses somehow need to take over the functionality for remote control". The contract additions, owed to cxh/codex-harness. That session told us its contract update (feat/cxh 9ea57f30) and waits for our verb names. It was told to add nothing yet.
  - Tony, 2026-12-17: files and terminal "needs to be a Houston specific module", because "We don't want to re-implement this for all 3 harnesses". "Sub-agents is telemetry, so we have no way beyond plugging that into each harness". "you need to like partition what goes into each of the harness plugins versus what gets aggregated in Houston".
  - Agreed 2026-12-17 ("The split between Houston and Harness plugins makes sense to me"): what concerns the machine is built once in Houston, and what the agent is doing comes from its harness plugin, in one shared format. Plugins: read and follow, send, force now, stop, questions, plans and approvals, subagents, tasks and todos, model and effort, start and resume. Houston: chat display, files, terminal, voice, session tree, notifications, with a small part on every machine.
  - A new session that has no message yet shows as blank, the same for every harness: "If it's blank, it's blank". Houston takes it from awm's session list, so Codex's missing file does not matter.
- deneb-endpoint: "served on Deneb, so that it's reachable publicly but requires the same login system that Trillium uses"
  - sign-in and who may type into a session
- order: how it ships beside the harness work
- artifacts (later): "in the future we may want to replicate other parts of Claude, like the artifact system"

## Facts found

- `auth.tony-xy-liu.com` already reaches a phone through deneb with no Tailscale. deneb forwards the TLS unopened and alcor serves it (`docs/redux/queue.md` R64).
- alcor's site has a passkey sign-in that lasts 12 hours, a vault API and signed orders to nodes (`core/plugins/operations/src/server.rs`, `core/plugins/reflection/src/orders.rs`).
- alcor calls only mizar. Nodes hold a call open to alcor instead. Fleet status streams this way, only while the page is visible (`core/plugins/telemetry/src/metrics.rs`).
- Standing rule this work changes: "An agent gets instructions only from Tony over Remote Control", and deneb is untrusted (`docs/redux/queue.md` R64 item 5).
- cch refuses to type while a dialog is open, so a question or plan review in a Claude session has no answer path in awm today (`core/plugins/cch/src/sender.rs`).

- Existing multi-harness chat apps (Happy, Hapi, CloudCLI, Paseo, others): each starts its own sessions, and none was found that attaches to sessions awm owns. Hapi's listing names a DeepSeek Harness. Licences are partly AGPL.
- Codex `app-server`: history with paging, text deltas, approvals, questions and steering are all there.
- Codex with a second client, tested on mizar with 0.178.0 against a mock model (evidence in `tmp/codex-probe/`):
  - A second client gets the live deltas and the approval requests of a thread another client started, the terminal UI included (`codex --remote`). It can steer and interrupt. The first answer to an approval wins, and a late one is ignored without an error.
  - Attach is `thread/resume`. It fails until the thread's first turn has started. Missed notifications are not replayed: a reconnect gets a snapshot with the partial text, then the live deltas. One reconnect lost and repeated nothing.
  - Steering during text restarts the model request at once. Steering during a command waits for the command to end.
  - Read from the schema, not tested: audio goes in by `thread/realtime/appendAudio` (experimental, needs a realtime backend), so no virtual microphone is needed. Files (`fs/*`), commands with a resizable terminal (`command/exec`, `process/*`) and background terminals have methods. Subagents have no methods: they arrive as thread items, and `thread/list` filters by parent.
- Claude Code: a `PreToolUse` hook can answer AskUserQuestion with `updatedInput.answers` (documented). ExitPlanMode has no documented example. Untested in a background session. A hook that blocks may hide the dialog from Remote Control while it waits.
- Claude Code: no documented live stream for a second client. The read path is the transcript file, which holds whole messages, not text deltas.

- DeepSeek front end (altair `projects/deepseek-harness/release/packages/client`, MIT, React 18, 40 packages, about 92k lines), read from source, not run:
  - Option A, adapter: `connection/src/client/index.ts` takes a replacement transport, so an adapter that emits the fork's events could show other harnesses in the whole client. It must emulate the fork's calls, projections and unstable version-0 event format.
  - Option B, parts: `ui-primitives` (9k lines, plain React: markdown, math, code, diff, terminal, search and read blocks) lifts out. `ui-conversation` (15k) and `ui-tool` (3k) do not lift out alone.
  - Not built for a phone: the sidebar only shrinks to 56 px, and the centre assumes 640 px or more.
- DeepSeek API: paged history, text deltas, approvals, questions, plan review and todos are all there. The event stream sends every session, with no filter and no resume point.
- Worth copying: a question, approval or plan review replaces the text box; a dock for queued messages; typed tool cards with a generic fallback; collapsed reasoning; load older.

- The 92k lines are product source and styles with tests left out (tests add about 77k more). By part: conversation, tool cards and activity views 28k; plumbing (event store, connection, slots, module loader) 19k; display parts 9k; settings pages 9k; workspace and folder pickers 6k; about 20 small features the rest.
- Architecture worth copying: (1) one numbered event log per session, and the screen is rebuilt from it, so a reconnect is a refetch; (2) named slots that plugins register a component into, with a generic fallback and one error boundary per entry; (3) a new kind of content is one event matcher plus one renderer; (4) session state lives outside the UI components, with stream updates batched per frame.
- Architecture to leave: the browser-side module loader, hot reload, per-plugin runtime bundles and the typed-props machinery. They exist to install plugins into a running page.
- awm today: each plugin ships whole pages through `[[page]]` in its manifest, built once at release (`awm/vite.config.ts`, `scripts/pages.pin`). No plugin can put a part into another plugin's page. The shared Svelte kit is 1.5k lines.

- Real use on mizar, 2026-11-17 to 12-17, 219 sessions (counts from transcripts; the Remote Control mapping is inferred from record fields):
  - About 3,170 prompts through Remote Control, median 96 characters. 136 typed in a terminal, mostly long pastes. Roughly 21% sent while a turn ran (uncertain).
  - Replies to Tony: median 1.3k characters, 13% with a table, 2% with code, math near zero. About 3 tool calls per turn.
  - 371 SendUserFile calls delivered 591 files, 510 of them png, median 0.8 MB. 51 prompts carried images.
  - 102 plan reviews (60 approved, 39 sent back), median 11.5k characters. 77 question calls, about a third answered in free text. About 170 tool approvals. 110 interrupts. 114 request_human.
  - 898 TaskCreate calls in 81 sessions. No slash command came through Remote Control.
  - Transcripts: median 2.7 MB, p90 22 MB, max 319 MB, so history must page from the end.

- The two-version decision is live in the gateway (`core/crates/awm-gateway/src/builds.rs`): each plugin keeps a stable and an experimental build, snapshotted under `<AWM_DIR>/builds/<plugin>/<version>/`. `gateway swap` changes between them. A trial build is promoted after 20 good answers that cover the stable build's verbs, then the old snapshot is pruned. A chat page makes 20 calls in seconds, so that rule alone would drop the old version almost at once.
- The gateway serves a plugin's page from the live folder only (`server.rs` serve_page). The chat's own service must serve its front end for each build to carry its own page.
- A plugin outside the awm repo installs with `awm install <folder>`, pinned to its commit, with Tony's passkey approval (`plugin_commits`).
- Interface plugins without DeepSeek's module loader: each ships one built ES module that exports a mount function. The shell imports the list at page load. A reload picks up a new one.

- Lifting, measured on altair: `ui-primitives` imports only React and public libraries (shiki, katex, micromark, anser), so about 5k of its 9.1k lines (markdown, ansi, terminal, diff, read, search, web) can be copied. `ui-conversation` and `ui-tool` (about 18k lines) depend on about 20 fork packages, mostly `client-runtime`. Copying means the page is React, while awm's pages are Svelte.
- Two versions, proposal: keep the previous build until the next release replaces it, instead of the 20-answer promotion.

- The Dex message board: `projects/dex/navigator`, `docs/dex-navigator/DECISIONS.md` § architecture/engine, code `navigator/web/src/space/space.ts` (227 lines of plain TypeScript, with tests). Components post messages to a shared space, and receivers declare which ones they take. Standing facts stay on the board and replay to a receiver that registers late. Removing a receiver retracts its facts. A trace says who accepted each message. Dex v1 runs on it with six panels.
- Why it allows hot swapping: remove the old module, register the new one, and the board replays the standing facts to it.

- Voice: Claude Code's dictation records on the local machine, sends audio to Anthropic for text, and does not work over SSH. No documented way for another client to send it audio. Codex has an experimental method that takes audio chunks, not tested. The DeepSeek fork has no voice code.
- Subagents and jobs: Claude keeps each subagent's transcript in `<session>/subagents/agent-<id>.jsonl` with a `.meta.json` (type, description, depth, finished). Remote Control shows running subagents and workflows and can stop one. DeepSeek has a job registry and a subagent API, with small UIs (395 and 1,353 lines) that show the pattern: a button with a running count that appears only when the session has jobs.
- The contract draft has no verb for subagents or background tasks.

- Session graph data (mizar and altair, 2026-12-17): 2,671 journals. Citations began in November 2026, and since then 173 of 921 journals cite another. All 306 citations resolve, 29 cross projects and none crosses machines. Since 2026-11-17, 336 of 457 journals stand alone if citations are the only link. `journal lineage` also records which session started which. So the graph needs a third link: the next session in the same scope.
- awm already draws with Metasmith's graph renderer: `awm/services/scopeview/awm/scopeview/layout.py`.
- ROMA: Tony's framework spark (February to March 2026, on capella) had a ROMA-style recursive planner: atomizer, plan or execute, aggregator, verifier (`projects/media/first-video/docs/first-video/TIMELINE.md`). It predates awm's journals, so its record is capella's Claude prompt history and the spark code, not journals.

- Claude Code, tested on mizar with 2.1.351 in scratch sessions (evidence in `tmp/claude-probe/`):
  - Question: a `PreToolUse` hook can hold it and return Tony's answer. No dialog is drawn while the hook waits, so the terminal cannot answer.
  - Approval: a `PermissionRequest` hook runs beside the open dialog, and the first answer wins. "Deny" with a reason is tested, "allow" is not. When the terminal answers first, the hook keeps running and must be cleaned up.
  - Plan: a hook can send a plan back with feedback. A hook cannot approve one. Pressing the option's key in the dialog approves it.
  - Sent while busy: the message goes in after the current tool ends. A long Bash command moves to the background within about a second, so the message gets in at once. "Send now" is the key chord Ctrl+X Ctrl+S, tested: the running command moves to the background and the agent reads the message in the same turn.
  - Subagents and tasks: transcripts and `.meta.json` under `<session>/subagents/`, live output under `/tmp/claude-1000/<project>/<session>/tasks/`, counts in `jobs/<id>/state.json`.
  - Voice works with a stand-in `arecord` first on PATH and an empty `ALSA_CONFIG_PATH`, with no install and no sound device (files in `tmp/claude-probe/voice/`). Claude runs `arecord -f S16_LE -r 16000 -c 1 -t raw -q -` and reads the samples. Two synthetic clips came back right, the text about 0.3 s after the key was released, unsent in the box, readable and clearable. No model request was made. Two sessions at once stayed separate.
  - The hidden session: a plain process in a pseudo-terminal, not a background job, with `--model haiku --safe-mode --tools '' --strict-mcp-config --disable-slash-commands --permission-mode dontAsk`. About 190 MB, ready in about 8 s. It leaves a stub transcript under `~/.claude/projects`, which Houston must delete.
  - Voice limits, from the docs: needs the claude.ai sign-in, 10 minutes a recording, stops after 60 s with no words, no SSH variables set. The audio goes to Anthropic. No words appear while speaking. Feeding it from another program is not a documented use. Not tested: real speech, a phone's audio, awm's session list.
- Session tree mock (`tmp/graph/d-radial.html`, real data, last 14 days): 97 sessions and 36 links. 70 lines, 20 with two or more sessions, the largest with 5. 43 sessions link to nothing. 3 of 20 connected trees mix projects. The tree reads well on a phone with the history open below it. The loose sessions are what spoils it.
- More links from records awm already has, same 97 sessions (`tmp/graph/combine.py`): journals a session read (only when it read at most 3 authors, within 3 days), messages between sessions, and git merges. Links go from 36 to 82, loose sessions from 43 to 25, the largest line from 5 to 7 sessions, lines that mix projects from 2 to 6. Of the 43, 23 are the only session ever in their scope. Messages are matched by name, so a few links may be wrong.
- `journal lineage` misses some sessions started with `start_other`, for example journal-sync/plan. The starts are in the transcripts.
- VS Code, tested on altair with code-server 4.151.0 in an emulated phone (evidence in `tmp/vscode-probe/`):
  - On a phone its layout is unusable: the sidebar and the editor share the width, and code is cut off. On desktop it works well, also inside another page and under a path prefix.
  - It costs about 7.8 MB of script per cold load and 0.7 to 1.5 GB of memory per open client.
  - Monaco, its editor alone, is 850 KB, and its README says mobile browsers are not supported. CodeMirror 6 with its diff view is 177 KB and ready in under a second on the emulated phone.
  - A fork means a patch set on a project that releases every week. code-server carries 29 patches. All of these are MIT. Non-Microsoft builds may not use Microsoft's extension store.
  - Recommendation for the workspace view: no fork. A file and diff module on CodeMirror for phone and desktop, with unmodified code-server as a later desktop extra. Not tested: a real phone's keyboard and touch scrolling.

## Workers

All four have reported, and their findings are above. Running now: graph a5b88ad89b7142562 (fourth round). It reports by itself.

Sonnet subagents of cxh/unified-chat, in scratch folders. Evidence goes to `/home/tony/.claude/jobs/15ae1da2/tmp/<name>/`.

- graph, fourth round: `f-radial.html`. The third round (`e-radial.html`) has the movement, the zoom that straightens, the slider and the tray, and works by touch. Two faults are being fixed: opened groups were drawn upright and ignored the circle, and 22 small trees did not make one tree. Weak relations (same project or scope, reads, messages, time) now join them as faint branches, and the slider cuts that one tree. The branches that crossed the circle were secondary links, now shown only for the selected session.

Session journal-sync/plan (scope awm/journal-sync): readable journals for nodes that are off. Started on Tony's word. It is outside this interview.

## Closed

- scope, front-end (tentative), cases/send-and-read, cases/images-and-files, names
