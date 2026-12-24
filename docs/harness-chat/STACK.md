# Houston: interview stack

## Purpose & Contents

The depth-first interview for Houston, the one interface to every agent session. Closed topics are in `DECISIONS.md` beside this file.

## Goal

Tony, 2026-12-17: "I can't use the Claude app and Claude like remote control to desktop anymore. That is important because I have multiple machines across the network, then I need like a unified chat for all of them, and Claude provided that by default. But now I guess AWM needs to somehow take over that functionality."

## Preferences

- 2026-12-21, the working mode. Tony: "tehy should dfs interview and accept feature requests/bug reports. they should use subagents to implement in parallel and leverage release trains to CI them live".
- 2026-12-17: depth-first interview, one topic per message.
- 2026-12-17: ask in plain text with options A, B, C and a recommendation. Never the question tool: "I'm on my phone and it blocks me from reading the rest of the chat history".
- Plain, short language. Bare URLs. Local times (UTC-7).
- Start a top-level session only when Tony asks for that one.
- Message another session only with Tony's explicit permission (worker-brief in `DECISIONS.md`).

## Current

The build runs release by release. Tony, 2026-12-17: "just get something up and running. will need to iterate through use anyways".

Topic now: **phone/bars**. Tony, 2026-12-23: "in the mobile scrolling, hides and unhides the top bars for the mobile window. And I'd like for that to not happen somehow", then "For the title and search bars, though, probably need to talk more before taking action." Change nothing before he decides.

- Two bars hide on scroll: Chrome's own toolbar, and Houston's title bar, which hides by decision (`docs/houston-gui/DECISIONS.md`, `app.away` in `Thread.svelte`). He has not said whether the second one bothers him.
- He uses Chrome on Android. It offered no install, and "Add to home screen" made a shortcut that opens in plain Chrome.
- Likely cause, not proven on his phone: `index.html` links the manifest without `crossorigin="use-credentials"`, so Chrome asks for it without the sign-in cookie. Without the cookie, `/manifest.webmanifest` and the icons answer 401. The manifest itself asks for `standalone`.
- Options: serve the manifest and the icons without sign-in, or link the manifest with the cookie, and then install again. An app of our own that wraps the page is the fallback.

The other Events, artifacts and files questions belong to the redesign: "a redesign is underway dont worry about this".

State, 2026-12-22:
- **Live:** awm release 1c790fd8, with messages that go in between steps on Codex and DeepSeek, long agent messages cut to four lines, the sender on waiting messages, a context bar that drops at a compaction, a line per subagent start and end, the task on the working line, take-back, the messages between steps and the multiline scroll fix, server-side chat drafts, weekly quota tracking and the slash menu. Houston runs on mizar as a core plugin at https://houston.tony-xy-liu.com; houston-node runs on mizar, altair, capella and lyra; stt runs on alcor as its own user with its own rootless Docker, signed in, "the dictation is ready". Cloud dev fd74055, release 11e0ca0. altair's plugin list was edited in place (its playbook would drop LOADOUT_WRITE); the copy before is `.awm/config.toml.pre-houston`. lyra's and capella's lists gained `cxh` and `houston-node` in place on 2026-12-20, with `DSH_OPENROUTER_PROVIDER = "morph/fp8"` in `[env]` as on mizar (copies `.awm/config.toml.pre-harnesses-20261220`); the cloud inventory holds neither, so a cloud awm_config run drops them.
- **The train:** page-backends' merge e8c15460 is reverted on release and dev (4c15b561). One test assertion that needs its private plugins (417d5925) returns with their rework.
- **Checked live from an agent:** harness-cc `work` and `read`; `plan_answer` and `work_stop` refuse an agent; houston-node lists no verbs to agents; `basic mine` answers.
- **Not checked live:** anything behind the sign-in: chat, Events, plans, Files, the terminal, voice and Machines through the page. They need Tony's passkey in a browser.
- **Held on its branch:** part/simp-harness, which moves the shared read and work code into awm-harness and needs SDK 0.4.1 (untagged): an SDK release of its own, with small behaviour fixes (cxh work_output past the end refuses instead of hanging; dsh error and stopped states).
- **Later, from the simplify review:** a manifest-level caller list in the SDK instead of the hand-written houston gates; plan asked once per wait; a cheap stat for file cards instead of a 1 MiB read; cch transcript scan caching; refresh only the node whose sessions changed; incremental tree journal pulls; dsh tail by seq.

Run `scripts/train.sh <branch> <merge-message-file>` on mizar in the background. It shipped `bbe9061f` to all seven nodes. If a node fails at rollout, rerun `scripts/rollout.sh --restart <list> <sha>` from `projects/awm/dev`. Two trains cannot run at once.

Run Rust builds and tests on altair. The page's browser checks are in `~/.local/state/houston-tree-mock` on mizar. The previous session left `~/tmp-75d8-test` and `~/.cache/awm-target/tmp-75d8-test` on capella for cleanup when Houston support ends.

## Waiting on the user

- Not confirmed by Tony: the scroll fix on his phone, and Take back on a live Codex or DeepSeek session.
- Not checked live: a message that waits for a Codex session while cxh restarts, and a message to a busy DeepSeek session. A check needs a test session, which needs his OK.
- weekly-quotas/display: where should Houston show the weekly figures?
- The Retire button, live in d7d0a511. Tony: "cant retire session on houston, no button". The button was there but styled as a dim label, and it now has a border. That this was the cause is a guess. If he still sees none, ask which session: the button needs the session to be in Houston's list.
- Whether the tree now shows gen3d/solver hanging off gen3d/topology.
- Not confirmed by Tony: drag and drop, pasting a picture on the phone, Codex `/clear`, Force on a busy Codex session.
- Whether `basic` should leave capella, lyra and alcor. He said "lets just keep this local to mizar".
- altair's Claude sign-in ends between 2026-12-29 and 2027-01-01. mizar's ends 2027-01-17.

## Stack (top first)

- weekly-quotas: the service is live. The display question is open.
  - display: decide where to show usage and pace.
- capella-listing: seen 2026-12-20 from mizar. `reflection list_other` with `node: capella` printed each session three times, labelled capella, lyra and mizar, and answered "node capella is not in the catalogue". `harness-ds list` refused `node` minutes after dsh came up on lyra and capella. Not rechecked. Check that DeepSeek sessions there show in Houston and start from it: the setup was tested on each node, not through Houston.
- inventory: the cloud inventory does not hold the plugin lists that were edited in place on altair, lyra and capella, so a cloud awm_config run drops them.
- stop-comes-back: a Claude session on capella that `reflection stop_other` stopped came back about 15 s later as "resumed-51ebbd93". Cause not found.
- machines-slow: "Machine's page is also dead slow". Reproduced: the page holds one request per machine for 20 s, seven fill the six HTTP/1.1 connections a browser gives a site, and any other request waited 18.8 s. The front on mizar now speaks HTTP/2 (cloud feat/houston). Check with Tony that the page fills.
- tree/session-strip: "a timeline style visualization that just stays like a bottom panel that shows the current slice that the main window is showing. And this is just for the sessions." Ask whether he still wants it, now that the rows scroll.
- chat/look: "Honestly, I wonder if we can just copy the Claude.ai's chat aesthetic". A first pass is in first-use-fixes. Ask what is still off once he has seen it.
- chat/streaming: its own topic, Tony 2026-12-18: "the working with the time count up. It's pretty good. I still would like to have or show a number of tokens streaming in. And also just like streaming of responses in general. That can be like its own thing that we talk about, all of that."
  - Found in source: Codex and DeepSeek pass reply text to Houston as it is written. DeepSeek's reader skips the thinking text. No harness passes a live token count, only how full the context is. Claude passes whole messages. Its terminal screen prints a live count, which cch can read (`lane.rs`), untried.
  - Decided, Tony 2026-12-18: "Yes, A makes sense." While the model thinks, the bar shows the time and the token count ("Working 1m 12s · 2.4k tokens"). A tap opens the live thinking text where the harness gives it. The thinking stays out of the chat. Not built: Tony wants the decisions recorded for now.
- dictation-clear, 2026-12-18: "We probably want a X to clear the current text that was written." "It looks like dictation doesn't stop while or after I send ... it just started appending from the previous message." The message box has an X. X and Send both drop a running recording. stt now keeps its box empty until the late words of a dropped recording have come and gone, and empties it again before each recording. Live in release c5d3b25c. Tony checks it with a real microphone.
- qwen-engine-restarts: fixed on capella 2026-12-18. Strata's saved launch config held `idle_unload_s: 1`, probably left by a test on 2026-12-17, so it unloaded the model one second after each reply and dropped the parked conversations. The start command now passes `--set idle-unload=0`. Tested with a 22,000-token conversation: the first text came within 0.2 to 0.8 s after pauses of 3, 8 and 20 s, with no reload. The copy before is `~/.config/qwen-gate/qwen.env.bak-idle` on capella.
- capella-windows-logs, 2026-12-18: `strata.exe --info`, a short check that Strata runs at each cold start, crashes every time (access violation in ucrtbase.dll), and the engine then starts and works. No display driver error today. The NVIDIA card logged driver errors on 2026-12-11 19:18 and 2026-12-14 21:45 to 21:47. Windows saved a display watchdog dump on 2026-12-17 07:53. At 13:22 on 2026-12-18 Windows ran out of free TCP ports once, cause not looked into.
- ds-move: a DeepSeek session's `reflection cd` failed once at the end of its turn, because `session.list` on 127.0.0.1:12311 did not answer. The same move worked on a second try 10 s later. `move_when_idle` (`core/plugins/dsh/src/sessions.rs`) does not try again.
- slow-start-feedback: Qwen works from Houston (2026-12-18): 63 s to load, 22 s to read about 25,000 tokens of instructions, 1.5 s to write. The page must say "loading the model", "GPU busy" or the error during that wait. The gate's `GET /status` gives the state and the reason.
- voice-conflict (watch, do not chase yet): Tony, 2026-12-18: "there was a bit of a fight between the voice inputs on Claude.ai versus the input from the input tool that we created. Even though it was off". He tells us if it happens again. Then check whether Houston still holds the microphone or a dictation socket while it is off.
- model-serving: a plugin of its own that serves models, after the tree work. Tony, 2026-12-18: "We need like a model serving plugin on Capella." "It could be like a general one because we may want to also have it host on the various like HPC platforms. One would be like a 3-hour allocation or so. Could be good for like defined tasks."
  - Today: Strata on capella's RX 6900 XT behind `core/plugins/dsh/local/gate.py`, a user unit installed by hand, which only dsh is set up to use.
  - Two lifetimes: on demand with an idle stop (capella), and a fixed allocation that ends at a set time (HPC). One address and one status for both.
  - To ask when the walk reaches it: which models and clusters, who may start an allocation, what a session does when its allocation ends.
  - model-serving/up-and-down: Tony, 2026-12-18: "While Strata is up, I think we should make it to where it never unloads. Except for, when another agent swaps in. We almost need like an up or down start or stop for this. Like a separate control to either bring it up or shut it down. And that should probably be it's not the DeepSeek harness because that also has an API call, but we draw the circle around the local LLM on Capella. So that needs to be like dynamic. So something that starts and stops local LLM services on whatever is providing them. That would include Capella and any HPC that we decide to set up later."
    - So: one control that brings a local model up or down on the host that provides it. The list of hosts is open. The control belongs to the model service, not to the DeepSeek harness. A model that is up stays loaded.
    - This replaces the idle stop of `docs/dsh-local/DECISIONS.md` ("the model must not hold the GPU while idle") once the control exists. Until then the gate's 10-minute stop stays, because nothing else frees capella's card.
    - "Another agent swaps in" is another conversation on the same model. Tony: "I didn't want the no unload setting to block multiple conversations from being served on the same GPU."
    - To ask: whether a request to a model that is down starts it or is refused.
  - model-serving/conversations: "even though there's like one model, have it run multiple threads ... it can maybe start a sub-agent, and then the sub-agent can work in its own context, then like the service kind of switches over and handles that and then switches back to the main thread ... we need that option because of like context engineering".
    - Found 2026-12-18: Strata already does this on capella. It parks a conversation and restores it. A test alternated two 7,000-token conversations while a third of 43,000 tokens was in use: each restore took 20 to 45 ms, and only the new tokens were read. One request runs at a time (`--parallel 1`), and the others wait for it. The log shows at most 4 parked in memory, then the oldest is dropped.
    - Not tested: a Qwen session starting its own subagent in dsh, and whether parked conversations survive the idle stop. The plugin must keep this on any other engine it runs.
  - To survey: how a cluster's compute node is reached from mizar, and what `outsource` already does for allocations.
- chat/search: "Some way to search history maybe would be nice".
- private-remote-sessions: a private project's sessions on other nodes do not show in Houston, because each node hides them from a peer. Ask Tony after first use.
- shared-read: cch, cxh and dsh hold close copies of the paging, the cursor and the sender rules. Lift them into `awm-harness` in the simplify task.
- later, after the first version or while it is built:
  - remove the old Trilium pages, once Tony says Houston is stable.
  - provenance tab, pushed by Tony 2026-12-17: "if you find the scope view, I think it shows like provenance and how certain things were generated ... I think the examples with AB48 project where there's like the paragraph and then you can see how each of the lines were traced back to tables. It'd be great if we can just add this as another tab ... Just so it's there and I don't forget about it." He hopes "this doesn't cause a lot of maintenance".
    - Found: awm's `scopeview` service already has this as a Svelte page. Sentences cite down to table rows through question, figure, interpretation, point and prose. The page takes node, project and scope from its address.
    - Proposed: the tab frames that page for the session's scope, so it has one home and Houston follows its changes. Not checked: how it looks on a phone. Its panels sit side by side.
    - The service is switched off on mizar and altair (`.awm/enabled.json`), so it must be switched on again first. Why it is off is not known. The example study is on altair, `projects/cyanoverse/engcyc-visualizer`.

## Facts found

- 2026-12-18, releasing Houston: the Rust tests run from the `core` workspace as `scripts/rust-build.sh test -p awm-plugin-houston -p awm-plugin-stt`. capella ran them in under 4 minutes while altair was busy. The release build took about 5 minutes on mizar and the rollout 8.
- Page checks with no sign-in: render `pages/app/dist` in headless Chromium with the API mocked. Python is `~/miniforge3/envs/awm-queue/bin/python` with `LD_LIBRARY_PATH` at that env's `lib`. The page builds with `awm/node_modules/.bin/vite build --config <worktree>/awm/vite.config.ts` from the page folder.
- A node shows another node no service whose verbs are all local, so its sessions are hidden too. That hid `stt`.
- The fronts' config is cloud `homelab/roles/auth_tunnel`, applied to mizar with `site.yml --tags houston_tunnel --limit mizar`. alcor's front takes HTTP/2 at its next `auth_tunnel` run.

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

- From journal-sync/plan, 2026-12-17: a node's journals can be read while it is off, from alcor's copy (not alcor's own). Private projects are hidden from sessions outside them, and private journals open for 8 hours on Tony's approval. So the session tree's server must be allowed to read the private projects' links, and that approval must appear in Events.

## Workers

- secretary/design (a session, not a subagent) was asked on 2026-12-23, with Tony's OK, to make his Houston lines to the Secretary arrive untagged. That also cures the dictated message that stays as a waiting box. It is to report to Tony or to this session when live.

No implementation workers are running. Browser checks for drafts covered switching devices and retrying an old message after a newer draft arrived.

The Events review found that a review approval covers the text. Changing a linked file leaves that approval valid. Discuss which version a review of an HTML report should cover.

Tony leads the GUI walkthrough with `houston-gui/redesign` in `awm/houston-gui` on mizar. Keep the redesign discussion there and the support queue here.

Release `e2e36b29` shipped weekly quotas on alcor. See `API.md` under Weekly quotas.

Release `bbe9061f` shipped the slash menu. All 18 Houston tests passed. Browser checks with a mock API covered Claude, Codex and DeepSeek. The menu omits project and synced skills. It leaves Claude's `/usage` disabled because only its headless form was verified.

Session journal-sync/plan reported on 2026-12-17: done, live in release 78566fd4 (journal 5704341c-cf6a-4704-8443-fe0a54597f9b).

## Closed

- chat/drafts: save unsent text on the Houston server.

- weekly-quotas/patterns: let the usual weekly pattern shape the daily budget.

- weekly-quotas/target-and-rates: target 100% by reset and show trailing 24-hour and 7-day rates.

- slash-commands: pass commands through and grey out interactive commands.
- chat/multiline-scroll: the chat follows its end as the message box changes height.
- chat/unqueue: one button takes all waiting messages back into the message box.
- chat/missing-narration: Claude's messages between steps show again.
- chat/subagent-lines: a subagent's start and end show outside the fold.
- chat/compact-and-task: `/compact` shows before its compaction, and the working line names the task.
- events/organization, with artifacts and files: handed to the redesign.
- chat/ghost-waiting: a message Claude took out of turn no longer stays waiting.
- chat/mid-turn-delivery: Codex and DeepSeek take a waiting message when a step ends.
- chat/long-agent-messages: an agent's message shows four lines, with Show all.
- chat/waiting-sender: a waiting message from another agent shows as the agent's, and the context bar drops at a compaction.
- browser-attach: a tab keeps its window when an agent joins it.

- scope, front-end (tentative), cases/send-and-read, cases/images-and-files, names, cases/voice, cases/session-tree (first version), cases/files-and-terminal, cases/questions-plans-approvals, cases/subagents-and-status, cases/workspace-view, names/events, cases/model-and-effort, cases/new-session, cases/notification, cases/module-update, migrate-panel, deneb-endpoint, order, harness-side, layout, tree/layout, tree/active, columns, single-sign-in, tree/unlinked, replaced-summary (given in the chat, nothing to record)
- tree/layout, tree/parents, tree/active, tree/unlinked: rows that bend into a ring, placed by cited, opened, started, then same scope.
- worker-brief: a session Tony drives stays open; messaging other sessions needs explicit permission.
