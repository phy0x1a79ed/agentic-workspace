# Codex and DeepSeek as drop-in harnesses beside Claude Code

## Context

Tony runs nearly all awm work through Claude Code. The DeepSeek harness fell behind and is switched off, and Codex has no integration. This plan brings both to the level where a session on either one works like a Claude session, measured by what real sessions use. It also adds an uncensored local model, one set of instructions for all three, and model chips on the Trilium board.

## What you said

> Keyword here is feature parity. You can take a look at the actual calls and usage from previous sessions. Essentially, I just want to be able to swap in either of the others and just, use them as is.

> there may be vestigial options that aren't actually used that we don't need to port over. So just base it on actual usage from my actual sessions with the latest AWM version.

> through reflection and start other, they should be able to start agents from other coding harnesses.

> I want to expand that to have all the other models as well. [...] Just add the chips for now. Section them off by each of the harnesses.

> ensuring that it has two models. One is an API against Open Router. [...] it should be hitting one of the DeepSeek endpoints. I'll let you know which one.

> The objective is to get the uncensored version.

> We may want a new plugin for that, like just to maintain the config across the three harnesses. [...] making sure that the models load the same context on each harness. That's like the global Claude.md, the local Claude, as well as skills.

> Usage limits would be great to have.

> we probably want something to deal with model quirks. Like that's probably in the form of hooks or separate swappable sections as part of the context, just to harmonize behavior across models.

> I think it would need to manage the existing hooks that we've installed into Claude Code. I think there's one that asks for timer estimation or time estimation for bash.

On the uncensored local model's access:

> Full. It plugs in just like any other model. If I hook it up as trusted to an outside channel, that's prolly on me. Just make sure this doesn't happen automatically.

> dispatching chunked, sectionized pieces of work to Sonnet agents.

## What parity means here

The basis is every transcript and gateway call on mizar from 2026-11-17 to 2026-12-17: 1,023 transcript files. Other nodes were not counted.

| Feature | Use in 30 days | Codex and DeepSeek |
|---|---|---|
| Start from the board or the vault, pinned, with no project yet | about 65% of session starts | build |
| Start from another session, with the arguments sessions really pass, an added system prompt and a plan-mode start included | 30 calls | build |
| Compact with a follow-up | 311 | build |
| Rename, move folder, retire | 154, 83, 104 | build |
| Message, list, status, resume, interrupt, whoami, wait | 1 to 124 each | build |
| Reconnect a session's tools | 74 typed by hand | build |
| Scope brief at start and after a compact | 516 | build |
| Todos and approved plans on the board card | 1,924 and 54 | build |
| Plan mode | 101 plan exits | build |
| Run with no sandbox and no approval prompts | 5,183 prompts, against 81 in plan mode | build |
| Guard hooks on shell commands, the block on killing tmux, cap on subagents | configured on every session | build |
| Subagents with a chosen model, skills, background shells, web search | 818, 506, 1,162, 1,586 | use the harness's own feature, and check it |
| Messages between Claude sessions, agent listing | 648 | map to awm's own message and list verbs |
| Transcript archive and search, journal lineage, scope claims, revival of pinned sessions after a reboot | run in the background | build |
| Remote Control, its link, files sent to the phone | on nearly every session, 371 files | `cxh/unified-chat` owns this |
| Warm pool, daemon control, isolated sessions, adopt, probe | 0 calls | leave out |
| Tool limits, restricted mode, own compact window, permission modes other than plan | 0 calls | leave out, and refuse them by name |

## Issues

- **I1.** A DeepSeek session is refused almost every awm call, because the fix of 2026-11-30 never landed and a later deploy restored the old program.
- **I2.** The DeepSeek plugin is switched off on mizar and altair, and the harness itself is installed only on altair.
- **I3.** Codex has no plugin, no session id in awm, and no installed program on mizar.
- **I4.** An agent cannot start a session on another harness, because the published arguments of `start_other` omit the choice.
- **I5.** Board and vault starts fail on DeepSeek, because its plugin refuses pinned starts and starts with no project. Every such start also asks for Remote Control, which neither new harness has.
- **I6.** The DeepSeek plugin drops options it does not know and still reports success.
- **I7.** awm identifies a caller by process, and both new harnesses run many sessions in one process, so a call can be credited to nobody and pass as Tony's own shell.
- **I8.** DeepSeek sessions lack the brief, todos on the card, scope claims that last, real retirement, transcripts and revival after a reboot.
- **I9.** The board and the approval service hold fixed lists of Claude model names.
- **I10.** Global instructions and skills are copied by hand, reach only Claude's folders, and already differ between mizar and the other nodes.
- **I11.** No harness reports how much of its allowance is left.
- **I12.** The DeepSeek plugin misreads its own harness: every slash command, compact included, is sent in a shape the harness rejects, the end of a compact never registers, and session names always come back empty. Its tests repeat the same mistakes, so they pass.
- **I13.** No local model is served, and the uncensored Qwen4 35B is untested on capella.
- **I14.** Models behave differently on the same instructions, and awm has no place to correct one model without changing what the others read.
- **I15.** The hooks installed in Claude Code differ between nodes: altair calls a compute check whose file is missing, and altair and alcor still run retired hooks. Two are tracked only on an unmerged branch, and three were in none of the repositories searched (awm, self-improvement, cloud). Nothing installs or checks them as a set.

## High-level goals

- **G1.** Any of the three harnesses can do the job a Claude session does today.
- **G2.** Sessions on any harness can start, message and manage sessions on the others.
- **G3.** Every harness loads the same instructions and skills, from one source, with small corrections per model so they behave alike.
- **G4.** Tony picks any model from the board, grouped by harness.
- **G5.** The DeepSeek harness offers a hosted DeepSeek model and an uncensored local one.
- **G6.** Tony can see how much allowance is left on each paid service.
- **G7.** Nothing that works for Claude sessions today gets worse or less safe.

## Acceptance criteria

1. One parity script runs the same scenario on Claude Code, Codex, DeepSeek over OpenRouter and DeepSeek on the local model. Every row marked *build* above passes on all four, and every row marked *use the harness's own feature* passes or is listed as a known difference with its reason.
2. A session on each harness starts one on each of the other two with `start_other`, messages it, gets a reply and retires it.
3. A start from the board on each new harness produces a pinned session whose card shows its state, todos and how to open it.
4. With two sessions mid-turn in one Codex or DeepSeek process, each is identified correctly. Session A cannot act as live session B by naming B's id. A call from a harness process that carries no valid session key is untrusted, never Tony's shell.
5. An option a harness cannot honour is refused by name. No start leaves an orphan session behind.
6. Asked to list their loaded instructions and skills in the same folder, all three report the same shared sources with the same checksums. The harness and model sections differ only as their tracked files say, and changing a session's model through awm switches its model section by the next prompt.
   Each hook that applies to a harness fires exactly once there, is the same version on every node. A missing hook file is reported and blocks nothing.
7. The New agent popup shows one section per harness, and each chip starts the model it names. A model that cannot run now is greyed out with the reason.
8. The board shows the used share and reset time for the Claude, ChatGPT and OpenRouter allowances, or says why a figure is missing.
9. The uncensored Qwen4 35B on capella completes a real tool-using task, with measured prompt and generation speed at 32k context or more.
10. The uncensored model starts with the same access as any other model when it is named. No default, fallback or outside-channel agent picks it without Tony naming it.
11. The written rollback works in the sandbox: the previous release starts and reads its stores after Codex sessions existed.
12. The existing cch test suite and the Claude row of the parity script pass after the cutover.

## Tasks

- **T1.** Settle the unknowns with live probes of Codex, the DeepSeek fork and capella (G1, G5).
- **T2.** Land the stranded DeepSeek fixes on the hub branch (G1).
- **T3.** Build the shared foundation: ids, caller identity, contract and reflection (G1, G2, G7).
- **T4.** Commit a checkpoint, then compact.
- **T5.** Dispatch eight Sonnet workers, one per section below (G1 to G6).
- **T6.** Build the Codex plugin. Worker `cxh/codex-plugin`, scope `awm/cxh-codex` (G1, G2, G6).
- **T7.** Patch and install the DeepSeek fork. Worker `cxh/dsh-fork`, scope `deepseek-harness/cxh` (G1, G5).
- **T8.** Bring the DeepSeek plugin to parity. Worker `cxh/dsh-plugin`, scope `awm/cxh-dsh` (G1, G2, G5, G6).
- **T9.** Build the context plugin, `loadout`. Worker `cxh/loadout`, scope `awm/cxh-loadout` (G1, G3).
- **T10.** Put every hook under one table. Worker `cxh/hooks`, scope `awm/cxh-hooks` (G1, G3, G7).
- **T11.** Put every model and allowance on the board. Worker `cxh/board-models`, scope `awm/cxh-board` (G4, G6).
- **T12.** Teach the surrounding services about non-Claude sessions. Worker `cxh/services`, scope `awm/cxh-services` (G1, G6, G7).
- **T13.** Serve the uncensored Qwen4 35B on capella. Worker `cxh/local-model`, scope `awm/cxh-local-model` (G5).
- **T14.** Merge the branches and pass the parity script in a sandbox (G1 to G7).
- **T15.** Compact.
- **T16.** Review the merged work for security and regressions (G7).
- **T17.** Simplify.
- **T18.** Draft the doc updates.
- **T19.** Release in one cutover and verify live (G1 to G7).
- **T20.** Debrief.

## Approach by task

### T1. Live probes

Install a pinned Codex on altair and mizar. Tony signs in on each with a ChatGPT plan. Record real traffic from Codex's server for a start, a queued message, a compact, an approval, a question, a folder move and two sessions at once. The recordings become the test data for T6 and T8. Confirm that a Codex session with no sandbox and no approvals can reach awm and write across worktrees, as a Claude session can. Confirm that each session can carry its own key to awm (T3). On the fork, record the same scenarios, because the plugin's current test data does not match what the fork sends. Confirm how a tool call can carry its session id, and whether a session can be moved. The fork's source already names a session close, so check whether the plugin can call it. Take the server setup from `qwen-local/dual-gpu`'s verdict.

Removes: none. This task writes only recordings and notes.

Gotchas: Copying a sign-in between nodes can log one of them out, so each node signs in itself. Codex skips hooks it has not been told to trust, so the probe starts its server with that check off and confirms that the hooks fire there. If a session cannot carry its own key, criterion 4 fails for Codex and the choice goes to Tony. Without a Codex sign-in, T6 can be built against the recordings' format but not accepted.

### T2. Stranded DeepSeek fixes

Merge `feat/dsh-live-agent` into this scope's branch. It holds three commits. One restores awm access. One keeps the harness off until it is wanted, which Tony asked for on 2026-12-01, so keep that rule and let a session start launch the harness by itself. The third records Tony's decision of 2026-12-04 that the DeepSeek harness uses no local model. Today's brief replaces that decision. Update the record, and keep its condition that a local model must not hold the GPU when idle.

Removes: the retired `stealth/ox-alpha` model route.

Gotchas: The tests for the old launch-at-boot behaviour change with it.

### T3. Shared foundation

This is the layer every worker builds on, so the coordinator builds it first, in `core/crates` and `core/plugins/reflection`.

- **Ids.** Add a third platform code for Codex, `cx`, in the Rust ids, their Python mirror and the shared test vectors. Cut one new plugin SDK release and move every plugin to it here, so no worker touches that.
- **Caller identity.** Give each Codex and DeepSeek session its own secret key when it starts, the way isolated Claude sessions already work. The session's awm calls carry the key, and the plugin that issued it names the session. A call from a process that a harness owns, with no valid key, is untrusted. A session id alone never counts as proof.
- **Model catalogue and allowance.** Fix the shape of both reports, so the plugins, the status reports and the board can be built side by side. Each harness lists its models, their effort levels, whether each can run now, and why not. `start_other` finds the harness from the model name. It keeps today's Claude default, and a start that names another harness without a model is refused with the list of choices.
- **Board and vault starts.** Build each order from what the harness supports, so a missing Remote Control no longer blocks a start. The start reports how to open the session in its place.
- **Never by default.** A model can be marked as chosen only by name. No default, fallback or automatic start ever picks it, and an agent that answers an outside channel gets it only when Tony names it in that channel's settings. Its trust works like any other model's.
- **Refusals.** An option outside a harness's declared list is refused by name before anything is created.
- **Scope claims.** Rest a claim on the session and no longer on a process id.
- **Shared hooks.** Move the bodies of the brief, todo, plan and subagent-cap hooks out of cch into the shared harness crate. Leave cch's follow-up queue where it is. Add one installer that puts a harness's hook entries in place from a shared table, and have cch use it for Claude's settings in place of its built-in list.
- **Context call.** Fix the shape of the one call that returns the text a session needs for its harness, model and folder, so T6, T8 and T9 can be built side by side.
- **Contract.** Bring the contract document in line with the code. Add the catalogue, the allowance, how to open a session, and the additions `cxh/unified-chat` asks for.

Removes: cch's private copies of the hook bodies, its built-in hook list, reflection's hard-coded Claude platform default, and the contract's stale `ref` and `pid` targets.

Gotchas: A plugin built on an older SDK rejects the new ids, so every plugin that reads ids ships together. The gateway remembers callers by process alone today and would mix up sessions. A harness process with no valid key must end as untrusted and must not fall through to the shell case. All of Tony's sessions share one Unix account, so a key stops mistakes and injected calls that name another session, and does not stop a program built to read other processes. cch is in daily use, so its tests run after each move.

### T4. Commit and compact

Handoff: the hub branch `feat/cxh` with the SDK release, the probe recordings, the contract document and one brief per worker. State which probes failed and which parity rows changed because of them.

### T5. Dispatch

Start eight top-level sessions on Sonnet at high effort, named as in the task list. Each gets its section of this plan, the files it owns, its acceptance rows and the recordings. Each works on its own branch cut from the hub, runs Rust builds on altair, and reports once when done. The coordinator answers questions, keeps the shared crates to itself, and brings product choices to Tony. The coordinator takes over a section that fails review twice.

Gotchas: Two workers must not edit one file. After T3, T6 and T8 own their plugins, T7 owns the fork, T9 owns the context plugin, T10 owns the hook files and their table, T11 owns the board and the approval service, and T12 owns the status reports, the transcript code and the gateway's standby code. The coordinator alone edits ids, reflection, cch and the contract. T8 tests against T1's recordings and a stand-in for T13's server until both are live. Eight Rust builds at once would swamp altair, so builds share one cache and run at most two at a time.

### T6. Codex plugin

New plugin `core/plugins/cxh`, serving `harness-cx`, shaped like dsh. It runs one Codex server per node on a private socket, starts it on demand, and drives it through its documented interface. A `cxh` command opens a managed session in the normal Codex terminal. A message to a busy session waits in the plugin's queue until the turn ends. Sessions run with no sandbox and no approval prompts. Retiring a session unloads and archives it, and a resume brings it back. Compact, rename, plan mode and the allowance figure map to documented Codex calls. A folder move takes effect with the next turn. Tool reconnect reloads the tools of every Codex session on the node, because Codex has no per-session call. It revives pinned sessions after a reboot. It fetches a session's harness and model sections through T3's context call and installs its own hooks.

Removes: none, because the plugin is new.

Gotchas: Codex unloads an idle session after a minute, so the plugin stays subscribed to pinned ones. A plain `codex` that Tony starts by hand runs outside the server. The plugin must still claim that process, or it passes as Tony's shell. Part of the interface is marked experimental, so the version stays pinned and the plugin refuses an unknown one with a clear message.

### T7. DeepSeek fork

Add up to four small patches: the session key on tool calls, a route that unloads a session unless T1 finds one already there, a route that moves one to another folder, and a start hook that finishes before the first request. Install the fork on mizar too, with a build script in place of today's manual steps. Push the two commits that exist only on altair. The fork's serving folder there also has a deleted `CLAUDE.md`, so find out whether that was meant before the build script runs.

Removes: the manual build steps in dsh's install guide.

Gotchas: The fork's stored-session format has no compatibility promise, so back up its data folder first and do not take a new upstream version here. If a patch turns out large, the parity row goes back to Tony and the worker does not improvise.

### T8. DeepSeek plugin

Replace the test data with T1's recordings and fix the three misread messages they expose (I12). Then close the other gaps in the Issues: pinned and project-less starts, follow-ups, real retirement, folder moves, waiting state, full session rows and transcript paths. Fetch a session's harness and model sections through T3's context call, and install the fork's hooks. Set up two model routes. OpenRouter uses the model Tony chose, `deepseek/deepseek-v4.1-flash-1214`, pinned to DeepSeek's own endpoint with fallbacks to other providers off. The local route points at T13's server.

Removes: the fork's separate instruction loader settings, the hand-written test messages in dsh, its guess that the only running session is the caller, and the three left-over smoke sessions.

Gotchas: The other providers of this model serve it at reduced precision, so a lost pin changes quality silently. The parity script checks which provider answered.

### T9. Context plugin

New plugin `core/plugins/loadout`. It decides what a session carries, in three layers:

- **Shared.** The instructions and skills, the same for every harness and model.
- **Harness.** A short section that maps Claude's tool names to the harness's own.
- **Model.** The corrections for one model's quirks, as a text section, a hook from T10's table or both. It follows the model, because one harness can run several.

Claude's own files on mizar stay the source for the shared layer. On each node the plugin reacts to a file change and renders the same content where Codex and DeepSeek read it. It links skill folders and does not copy them. The workspace and project instruction files, under either of their two names, load on all three. The index of Claude's memory notes loads the same way. Other nodes follow mizar. A file that someone edited on another node is reported and never overwritten.

The harness and model sections reach a session when it starts, after a compact, and on the next prompt after a model change. They never enter the shared files. Each model correction is one tracked file that names the model and version, the behaviour seen, the correction and the parity check that shows it helps. The first ones come from failures in T14, so this task builds only the file format and the rendering. A `check` verb reports, with checksums, the context and the hooks that each harness really loads.

Removes: the hand-run deploy script's list for these files. The awm deploy script keeps its skill step, because a node without this plugin still needs it.

Gotchas: Claude raises no event when Tony types `/model`, so that change is picked up after the next compact or restart. Codex names the model on every prompt, so a change there is always seen. DeepSeek changes are seen when awm makes them. Codex stops reading instructions at 32 KB by default, and the global and workspace files alone use 26 KB, so raise the limit. Codex does not look above a project's own folder, so the workspace file must be supplied another way. The skills deployed by awm releases must keep a single writer, so the sync skips them. Any session on mizar can edit the global instructions, and a sync spreads that edit to every node, so each sync keeps the previous copy and logs the difference. Credentials and other settings stay out of the sync. If this plugin is down, a session starts with the shared files alone and `check` says so. The first run shows the current differences before it writes.

### T10. Hooks

Bring every hook now installed in Claude Code into git beside `loadout`, with one tracked table that says where each applies. Hooks are programs, so they ship with each release and never sync live. Each harness plugin installs its own harness's entries from the table with T3's installer, so no settings file has two awm writers and a node without `loadout` keeps its hooks.

| Hook | Claude Code | Codex | DeepSeek |
|---|---|---|---|
| Time estimate for a long shell command, and a check when it overruns | keep | rebuild: the hook sees only the command, so the estimate goes in a comment there and a long run without one is flagged afterwards | adapt to its shell tool's fields |
| Pull-request block, block on killing tmux | keep | same rule | same rule |
| Compute watchdog notices | keep | same rule | notices after a command only, because its harness drops the warning before one |
| Plan exit held while subagents still run | keep | leave out, because Codex has no plan-exit event | adapt if its plan exit can be hooked |
| Guard on removals with an unset variable | keep | leave out unless the harness stops to ask about removals | same as Codex |
| Block on forked subagents | keep | leave out, because it has no such kind | leave out |
| awm's brief, todo, plan and subagent-cap hooks | keep | shared code from T3 | shared code from T3 |
| cch's session-name and bypass-restore hooks | keep | leave out, because they serve Claude's own features | leave out |

Removes: the empty `deploy-hooks.sh`, the table entries of the retired reporting and admin-gate hooks, and the commands written straight into Claude's settings.

Gotchas: **WARNING** Three of today's entries block every shell command when their file is missing, because Python's exit code for a missing file means "block" to the harness. Live sessions keep the entries they read at start. Keep the files at their present path, let each command pass when its file is absent, keep retired files for seven days as cch does now, and leave the files in place on a rollback. Two entries for one hook fire it twice, so entries are replaced and never added beside. An entry the table does not know is reported and left alone. Codex runs only hooks it trusts, so the plugin starts Codex's server with its hook-trust check off, and T1 proves that works.

### T11. Board and allowances

The New agent popup draws one section per harness from the catalogue that each node reports, and effort chips follow the chosen model. The approval service checks a start against the same report in place of its fixed list. A card shows how to open a session on its harness. Allowance bars sit beside the harness names.

Removes: the fixed model lists in the board script and the approval service.

Gotchas: A model name from the board reaches a signed start order, so the check stays strict: an exact match in the reporting node's catalogue. An older node that sends no report must still offer its Claude models. The seat rows keep Claude models only.

### T12. Surrounding services

- Transcripts of all three harnesses reach the archive and search.
- Each node's status report carries its model catalogue and allowance figures.
- The boot revival and node standby checks ask every harness and no longer the first one found.
- The status reports keep the states of all harnesses.
- The board's chat notice prints the right way to open a session.
- `wait` parks background sessions again. Code reading suggests it treats every session as a terminal one today, so confirm that first.

Removes: the direct calls to `harness-cc` by name in the transcript and status code.

Gotchas: The transcript sweep deletes old files after archiving, so a wrong answer about live sessions loses data. Test that path first.

### T13. Local model

Serve `OS-Software/Qwen4-35B-A3B-Uncensored-Heretic-v3` from capella, with the build, context size, cards and engine that `qwen-local/dual-gpu` recommends. The starting point is the 3-bit IQ3_XXS build on the RX 6900 XT alone. Start the server on demand, stop it when idle, require a key, and make it reachable only from Tony's own nodes. Its sessions get the same access as any other model, and it carries the mark that it is chosen only by name (T3). Check it on a tool-using task before it gets a chip. If no uncensored build passes, drop the local model and tell Tony.

Removes: none, because nothing serves a model on capella today.

Gotchas: Tony allowed turning capella on if it is still off at 07:45, and only then. The card is shared with image and game work, so the server gives way when the card is busy and the chip greys out. Tony's record of 2026-12-04 found a different model slow to read long prompts on capella's other, 8 GB card, so measure reading speed at real prompt sizes first. A published test found uncensored builds far more open to instructions hidden in web pages and files. Codex cannot use this server today, so the model belongs to the DeepSeek harness only.

### T14. Merge and parity script

Merge the branches into the hub one at a time, foundation users first. The parity script drives each harness through the rows of the parity table in an awm sandbox on altair and prints one table. It extends the existing sandbox tests. Where a model fails a row that its harness supports, add a correction in `loadout` and run the row again with and without it.

Removes: any per-harness test that the shared script now covers.

Gotchas: The script spends real allowance on paid models, so it uses each service's cheapest model except for one final pass.

### T15. Compact

Handoff: the merged hub branch, the parity table with its failures, open worker questions, and the list of nodes and plugins to restart.

### T16. Review

Run the code review skill at high effort over the merged change. Give one fresh reviewer the caller-identity and trust code alone, with the task of getting a session credited to someone else. Fix what they confirm.

Removes: whatever the review shows to be unused.

Gotchas: Review the fork patches too, because they live in another repository.

### T17. Simplify

Run the `simplify` skill over the shared crate and the two harness plugins together, because that is where duplicate code will collect.

### T18. Docs

Update the harness contract, the install guides of dsh, cch and reflection, and the model and harness lines of `AGENTS.md`. Write install guides for the two new plugins. Update the two memory notes this work makes wrong.

### T19. Cutover

Follow the `release-train` skill. Build everything first and place it on every node, then restart once. Enable Codex and DeepSeek on mizar and altair, the two agent nodes that stay on. The other nodes get the new ids and follow by switching the plugins on. Agree the order with `cxh/unified-chat`. Verify every acceptance criterion live, the Claude rows first.

Removes: the hand-built DeepSeek program backups on altair.

Gotchas: Reflection and the gateway restart under live Claude sessions, so check that they reconnect before anything else. Keep the previous release ready to restore. The old programs reject the new ids, so a rollback first retires every Codex session and clears its records. It also removes the rendered files and hook entries of Codex and DeepSeek, and leaves Claude's hook files where they are, and T14 rehearses that in the sandbox.

### T20. Debrief

Run the `debrief` skill, close the worker scopes, and report to the session that started this one.

## Callouts

- **Opening a session from the phone.** Until `cxh/unified-chat` ships, a Codex session started from the board opens in a terminal, and a DeepSeek one in its own web page. Today Tony types the first prompt of most board sessions through Claude's link, so those two starts stay awkward until then.
- **Questions from a session.** When a Codex or DeepSeek session stops to ask something, its card shows that it waits. Answering happens in that harness's own interface until `cxh/unified-chat` ships. Calls to Tony through awm's `request_human` work from all three.
- **Cost of the workers.** Eight Sonnet sessions and the parity runs draw on the same Claude allowance Tony is weighing up.
- **Uncensored model with full access.** Its sessions can use every awm tool and a shell, like any other. It is more likely to obey hostile text in a web page or file it reads, outside channels or not.
- **No sandbox on the new harnesses.** They run without approval prompts, as Claude does today. The guard hooks and the trust level are what limit them.
- **A gap that stays open.** A local request that names no process at all still passes as Tony's shell. That is true for Claude sessions today, and closing it is a separate change to the gateway.
- **What will still differ.** The models, their prompts and their built-in tools are not the same. Parity covers what awm and Tony's workflow depend on.
- **Codex name.** The plugin is `cxh` and its tool `harness-cx`. The existing `cx` command and `~/.claude/cx` folder still belong to Claude Code.
