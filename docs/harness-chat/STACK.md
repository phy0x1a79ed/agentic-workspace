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

- model and effort: whether the old session stops after a handoff (asked 2026-12-17).
- voice: how to renew sign-ins that end (asked 2026-12-17).
- mizar's own Claude sign-in ends between 2026-12-19 and 2026-12-22. altair's ends between 2026-12-29 and 2027-01-01. Tony was told on 2026-12-17.

## Stack (top first)

- cases: "I want to walk through it more ... by thinking through how the real cases and features would fit". One case per message. It also settles what the first version must do.
  - Tony's framing for this topic: "the basic features that are required and see how they plug into the harness system". For each case, say which module shows it and what each harness must provide.
  - model and effort (current)
    - Tony, 2026-12-17: "I don't think I've ever, maybe rarely, actually changed models in the middle of a session. I think that that's better handled through like a handoff. So we should probably not even be able to choose or change the model mid-session on Houston."
    - So Houston has no model switch. Status shows the model and effort as text. A "hand off" action starts a new session in the same workspace on any model of any harness, with a short handover from the old one.
    - Open: whether the old session stops after the handoff (recommended, because one session holds a scope at a time). Assumed unless Tony objects: effort is also fixed at the start.
  - new session, todos, notification
  - layout of the session view: "We can work out like how the tabbing and layout looks later." Proposed: swipe between the four on a phone, side by side on a desktop.
  - provenance tab, pushed by Tony 2026-12-17: "if you find the scope view, I think it shows like provenance and how certain things were generated ... I think the examples with AB48 project where there's like the paragraph and then you can see how each of the lines were traced back to tables. It'd be great if we can just add this as another tab ... Just so it's there and I don't forget about it." He hopes "this doesn't cause a lot of maintenance".
    - Found: awm's `scopeview` service already has this as a Svelte page. Sentences cite down to table rows through question, figure, interpretation, point and prose. The page takes node, project and scope from its address.
    - Proposed: the tab frames that page for the session's scope, so it has one home and Houston follows its changes. Not checked: how it looks on a phone. Its panels sit side by side.
    - The service is switched off on mizar and altair (`.awm/enabled.json`), so it must be switched on again first. Why it is off is not known. The example study is on altair, `projects/cyanoverse/engcyc-visualizer`.
  - update a module while the page is open
  - voice, reopened by Tony 2026-12-17 for two points:
    - live text: "it would be great if the in progress dictation gets streamed back, and so that I can see what I've said". Possible, tested: `stt` sends the words on as they appear, and Houston replaces them with the final text.
    - sign-in renewal: "Why can't it just be like a normal sign-in from the other ones?" It is one. Every claude.ai sign-in ends after about a month, and use does not extend it. The docs give no reason and no setting. Proposed: Houston watches the end dates of all machines, reminds Tony some days before, and runs the renewal as a link to open and a code to paste. The one-year token is the other choice, untested for dictation, and it cannot do Remote Control.
- migrate-panel: "we should probably just migrate all of the fleet view over to this new control panel". Reverses the 2026-11-01 choice to keep the Control panel in Trilium (`docs/redux/queue.md` R61).
  - Tony, 2026-12-17: the Trilium page "is being remodeled into Houston, so that means we'll need like all the telemetry stuff". The page with stats on the nodes, the services and the node edges: "Each of those can maybe become their own page or be ported over as a panel." The page that starts and lists sessions, with needs-you and approvals, is replaced by the chat, the session tree and the question list.
- harness-side: "the harnesses somehow need to take over the functionality for remote control". The contract additions, owed to cxh/codex-harness. That session told us its contract update (feat/cxh 9ea57f30) and waits for our verb names. It was told to add nothing yet.
  - Tony, 2026-12-17: files and terminal "needs to be a Houston specific module", because "We don't want to re-implement this for all 3 harnesses". "Sub-agents is telemetry, so we have no way beyond plugging that into each harness". "you need to like partition what goes into each of the harness plugins versus what gets aggregated in Houston".
  - Agreed 2026-12-17 ("The split between Houston and Harness plugins makes sense to me"): what concerns the machine is built once in Houston, and what the agent is doing comes from its harness plugin, in one shared format. Plugins: read and follow, send, force now, stop, questions, plans and approvals, subagents, tasks and todos, model and effort, start and resume. Houston: chat display, files, terminal, voice, session tree, notifications, with a small part on every machine.
  - A new session that has no message yet shows as blank, the same for every harness: "If it's blank, it's blank". Houston takes it from awm's session list, so Codex's missing file does not matter.
- deneb-endpoint: "served on Deneb, so that it's reachable publicly but requires the same login system that Trillium uses"
  - sign-in and who may type into a session
- order: how it ships beside the harness work
  - Agreed with cxh/codex-harness 2026-12-17: feat/cxh releases first, with SDK 0.4.0 and the contract changes. Houston builds on the released contract, and its additions come in its own release.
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
  - Plan dialog, tested (evidence in `tmp/claude-probe/plan/`): the option numbers change with the mode and the settings, so match on the words. In a session started with bypass permissions, "keep the context" is "Yes, and switch to BYPASS PERMISSIONS", and the session stays in that mode. In a default session it is "manually approve edits" or "use auto mode". Read numbered lines only below "Would you like to proceed?", because a plan can hold numbered lists.
  - Plan reject, tested: the key for "Tell Claude what to change", then the reason, then Enter. The model gets the reason.
  - Plan text: the hook input carries the whole plan and its file path (15,956 characters, identical to the file). The hook fires when the dialog opens, and `PostToolUse` fires on approval. No hooked event fired on a rejection (`PostToolUseFailure` not tried), so the plugin must watch the transcript or the screen for that.
  - Sent while busy: the message goes in after the current tool ends. A long Bash command moves to the background within about a second, so the message gets in at once. "Send now" is the key chord Ctrl+X Ctrl+S, tested: the running command moves to the background and the agent reads the message in the same turn.
  - Subagents and tasks: transcripts and `.meta.json` under `<session>/subagents/`, live output under `/tmp/claude-1000/<project>/<session>/tasks/`, counts in `jobs/<id>/state.json`.
  - Voice works with a stand-in `arecord` first on PATH and an empty `ALSA_CONFIG_PATH`, with no install and no sound device (files in `tmp/claude-probe/voice/`). Claude runs `arecord -f S16_LE -r 16000 -c 1 -t raw -q -` and reads the samples. Two synthetic clips came back right, the text about 0.3 s after the key was released, unsent in the box, readable and clearable. No model request was made. Two sessions at once stayed separate.
  - The hidden session: a plain process in a pseudo-terminal, not a background job, with `--model haiku --safe-mode --tools '' --strict-mcp-config --disable-slash-commands --permission-mode dontAsk`. About 190 MB, ready in about 8 s. It leaves a stub transcript under `~/.claude/projects`, which Houston must delete.
  - Voice limits, from the docs: needs the claude.ai sign-in, 10 minutes a recording, stops after 60 s with no words, no SSH variables set. The audio goes to Anthropic. Words do appear while speaking (tested on mizar with a 51 s synthetic clip): one by one, the first about 1 s after the audio starts and later ones roughly 1 s behind the speech (estimated). The final text settles about 0.3 s after release, with numbers, commas and spelling tidied. An earlier note here said the opposite, from a flawed test. The service must read the whole input box, because long text wraps and scrolls. Feeding it from another program is not a documented use. Not tested: real speech, a phone's audio, awm's session list.
- Session tree mock (`tmp/graph/d-radial.html`, real data, last 14 days): 97 sessions and 36 links. 70 lines, 20 with two or more sessions, the largest with 5. 43 sessions link to nothing. 3 of 20 connected trees mix projects. The tree reads well on a phone with the history open below it. The loose sessions are what spoils it.
- More links from records awm already has, same 97 sessions (`tmp/graph/combine.py`): journals a session read (only when it read at most 3 authors, within 3 days), messages between sessions, and git merges. Links go from 36 to 82, loose sessions from 43 to 25, the largest line from 5 to 7 sessions, lines that mix projects from 2 to 6. Of the 43, 23 are the only session ever in their scope. Messages are matched by name, so a few links may be wrong.
- Session tree, first version (`tmp/graph/f-radial.html`, sent to Tony 2026-12-17): one circular tree with only outward lines and ring arcs, checked in 12 views. 95 of 97 sessions are in it and 2 are loose. For the later iteration: count bubbles overlap near the centre on a phone, and sessions started minutes apart sit on top of each other, so a tap can pick the neighbour.
  - Tony, 2026-12-17: "the tree is good enough for now. We can just use that to start with." For the later iteration: "Collapse is maybe too aggressive though, and also as we zoom in, the left and right radial distance I think is too much. Like nodes need to come in closer together." So fold less by default, and narrow the sideways gaps between branches as the view zooms in.
- `journal lineage` misses some sessions started with `start_other`, for example journal-sync/plan. The starts are in the transcripts.
- VS Code, tested on altair with code-server 4.151.0 in an emulated phone (evidence in `tmp/vscode-probe/`):
  - On a phone its layout is unusable: the sidebar and the editor share the width, and code is cut off. On desktop it works well, also inside another page and under a path prefix.
  - It costs about 7.8 MB of script per cold load and 0.7 to 1.5 GB of memory per open client.
  - Monaco, its editor alone, is 850 KB, and its README says mobile browsers are not supported. CodeMirror 6 with its diff view is 177 KB and ready in under a second on the emulated phone.
  - A fork means a patch set on a project that releases every week. code-server carries 29 patches. All of these are MIT. Non-Microsoft builds may not use Microsoft's extension store.
  - Recommendation for the workspace view: no fork. A file and diff module on CodeMirror for phone and desktop, with unmodified code-server as a later desktop extra. Not tested: a real phone's keyboard and touch scrolling.
- The stt container's Claude sign-in on alcor is in `~/.local/state/awm/stt/claude`, its own config folder, because a shared `~/.claude` made the container write to alcor's files. `auth status` says it ends 2027-01-15. Use does not renew it: the docs say "Using Claude Code doesn't extend the login", and the date did not move in the test. `claude setup-token` gives a one-year token, but whether dictation works with it is neither documented nor tested. Not tested in the container: real speech, a phone's audio, hours of idling. That no model request was made there rests on the missing transcript, not on network traffic.

- Asking Tony today, read from source (`core/plugins/operations/src/`): `request_human` stores one open ask per session in alcor's `asks` table with how it ended, shows it as "Needs you", and sends a Discord or Slack DM. A reply to the DM is typed into the session as a line (`front.rs` `dm_reply`, `service.rs` `tell`). The panel has no answer box. A newer ask supersedes the older one, so a session cannot hold two.
- Approvals today: `approval_request` has the types ask, window and credential, in the `requests` table, for 24 h. Windows and credentials need a passkey in alcor's frame and return a signed grant. Plugin commits, browser profiles, SSH certificates and service switches go this way. Claude tool permissions do not exist here, because the sessions run in bypass mode.
- The Trilium pages are plain scripts in code notes, not Svelte and not frames: Control panel 669 lines, Fleet status 773 lines (nodes, services, edges, call graph, plugins). The nodes, services and edges come from alcor's `/api/metrics`, pulled while the page is visible. The session cards come from vault notes. A port needs the same alcor sign-in, alcor's passkey frame, and new styling on `@awm/primitives`.

## Workers

All four have reported, and their findings are above. Their evidence is in `/home/tony/.claude/jobs/15ae1da2/tmp/<name>/`.

None is running.

Session journal-sync/plan (scope awm/journal-sync): readable journals for nodes that are off. Started on Tony's word. It is outside this interview.

## Closed

- scope, front-end (tentative), cases/send-and-read, cases/images-and-files, names, cases/voice, cases/session-tree (first version), cases/files-and-terminal, cases/questions-plans-approvals, cases/subagents-and-status, cases/workspace-view, names/events
