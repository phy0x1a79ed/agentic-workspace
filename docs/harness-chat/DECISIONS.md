# Houston: decisions

## Purpose & Contents

One section per closed topic, in the order they closed. Open topics are in `STACK.md`.

## scope, 2026-12-17

**Question.** What does the chat take over from Remote Control, and for which sessions?

**Tony's words.** "Yeah, the idea is full replacement." and "if we can just get like a web view on a website, that's good enough. Sorry, that's a mobile view."

**Design.** One chat for every session on every node, for all three harnesses, Claude Code included. It is a website with a mobile view, and no native app. Remote Control stays on for Claude sessions as a fallback until Tony says to turn it off (recommended, and he did not object).

## front-end, 2026-12-17 (tentative: "expect refinements and changes")

**Question.** Adapt the DeepSeek front end, lift parts of it, or build our own, and in what shape?

**Tony's words.** "you've really struggled with React ... That's why everything is in Svelte. So maybe that's another point towards greenfielding." "this plugin that we are designing is itself a hub of plugins ... These are not AWM plugins. We do not want an AWM release on each update." On the name: "Houston after the NASA mission control centre".

**Design.**
- A new awm plugin, `houston`, in Svelte, with its own release. Nothing of the DeepSeek client is adapted. A few hundred lines of its plain TypeScript (terminal colours, streaming markdown) may be copied under MIT.
- Houston is a hub of its own modules. First modules: session tree, chat, voice, Events, status, files, terminal, machines, and new session (changed by the later topics).
- Modules never call each other. They post to a shared message board, started from Dex's `space.ts`. Standing facts replay to a module that arrives late.
- A module updates on its own, with no awm release, and its previous version is kept. An open page gets the new version when it is refreshed (changed by cases/module-update).

## cases/send-and-read, 2026-12-17

**Question.** How do replies appear, and what does a message sent mid-turn do?

**Tony's words.** "we can just do whatever the harness supports, right?" "for the other ones that can actually stream, we should let them stream." On a message sent mid-turn: "like A, but maybe a smarter A. Like if we can't do smarter, then just like next turn or next step is fine. We probably don't want B." "we also do want like a force now button that Claude also has."

**Design.**
- Houston shows what each harness gives. Codex and DeepSeek stream word by word. Claude's messages appear whole, and streaming them is later work.
- A message sent while the agent is busy goes in at the harness's own next good point, without stopping the agent. Houston does not hold it to the end of the turn.
- A waiting message has a "force now" button. Stop is a separate button. Both end the turn, and the waiting messages go in at once. Codex and DeepSeek hold their queue after an interrupt, so cxh and dsh start it again. Tony, 2026-12-19: "force didnt work", "the old message is still there".
- The session tree posts "selected" to the board, and chat loads the latest page from that machine. A sent message shows sending, then received. One "working" line folds the steps. A reconnect asks only for what it missed.

## chat/waiting-messages, 2026-12-19

**Tony's words.** "if I send 2 messages waiting, they should both send on next end turn."

- Waiting messages go in when a step ends (chat/mid-turn-delivery).
- When no step ends first, Codex starts one turn per waiting message. The plugin joins a person's new message to the person's message that waits last, so all of them go in with the next turn. The DeepSeek harness takes them all at once.
- A message from another agent waits apart, because its first line names its sender.

**Where it landed.** `cxh/src/control.rs` `enqueue`.

## tree/lobby-sessions, 2026-12-20

**Tony's words.** "gen3d/solver still has no project.... that cant be right. we have no signal from it?"

- A Claude session with no project shows under the last project folder its shell worked in. It holds no claim there. Its own project wins as soon as it moves with `reflection cd`.
- The name of another session in a prompt makes no link. Tony: "keep now is fine".

**Where it landed.** `cch/src/lifecycle.rs` `worked_in`, `houston/src/sessions.rs` `session_of`.

## chat/clear, 2026-12-19

**Tony's words.** "a codex session tried awm clear but it got rejected"

- A Codex session clears itself with `/clear`, as a Claude session does. `confirm` is required.
- Codex cannot empty a thread. cxh starts a new thread with the same name, folder, model and instructions. The new session takes the scope and the board card, and the old one is its parent in the tree.
- The clear waits for the turn and for every waiting message.

**Where it landed.** `cxh/src/control.rs` `clear_steps`.

## chat/retire, 2026-12-19

**Tony's words.** "houston has no way to retire sessions"

- The chat's header has Retire, with one confirmation. It calls `reflection stop`, which also wakes the sessions that wait on this one.
- The chat stays readable. A message to a session that has stopped resumes it, once Reopen in Houston brings the message box back.

## basic-listed, 2026-12-19

Every session on every harness lists the tool `basic`, beside `gateway` and `tools`. Tony: "ok -> delegate to subagent". The gateway's daily pick keeps the 10 tools used most on a node, so a new tool never got in. `basic` is not ranked and takes no place in the pick. altair and shogun have no edge to mizar, where `basic` runs, and they get no grant for it. Tony: "lets just keep this local to mizar".

**Where it landed.** `core/crates/awm-gateway/src/pick.rs` and `session_list`.

## files/zoom, 2026-12-19

An image zooms by pinch, wheel or double tap, and pans with one finger or a drag. Fit brings the whole image back. `panel/Picture.svelte`.

## chat/attachments and chat/phone, 2026-12-19

**Tony's words.** "I cant paste a screen shot into chat. And the phone view is cluttered vertically". "The paste just places a local path into chat".

- A file added to a message shows as a thumbnail or a name above the box, and the sent message shows it. The message itself carries one `Attached: <path>` line per file (`lib/attached.ts`). The agent opens the file from that path.
- Chrome on Android pastes no image into a text box. On a phone the + menu holds Paste image, Attach file and Plan mode.
- On a phone the header holds the name, state, context, model and machine in two lines. The Plan bar shows only while planning or while a plan waits. The home screens have no title bar.

## cases/images-and-files, 2026-12-17

**Question.** How do files go both ways, and does the chat keep a copy or a link?

**Tony's words.** "I think Houston's tool should be called basic. And it should replace these functionalities in the specific harnesses. We can just like soft block that and just say, please use basic instead of your normal tools." "instead of temp folder, it links like a real file path, and then if it changes, it changes. If it's gone, it's gone." "I do want option B".

**Design.**
- Houston gives agents one tool, `basic`, in all three harnesses. It replaces the harness's own version of each thing it covers, starting with showing a file. A harness's own tool is soft-blocked: the call is refused with a line that says to use `basic`.
- A shown file is a link to its real path on its machine. No copy is kept. The chat shows the file as it is now, and says so when it is gone.
- A file from Tony lands as a real file on the session's machine, and the agent gets its path.
- Images show in the chat. Other files show as a card.
- A picture that Codex views shows in the chat too, because Codex shares pictures that way.

## names, 2026-12-17

**Question.** What are Houston's parts called, so that they are not confused with awm plugins?

**Tony's words.** "let's lock in Houston modules and they fill slots." "AWM has plugins that offer services while Houston has modules that fill slots."

**Design.** awm has plugins that offer services. Houston has modules that fill slots. Where the slot does not matter, say only "module".

## cases/voice, 2026-12-17

**Question.** How does Tony talk to an agent of any harness from his phone?

**Tony's words.** "Using Claude to run the speech to text is pretty clever." "looks like a singleton pattern. And so it'll run on Alcor. So we might as well just bring back the speech to text plugin ... in name only, since we're re-implementing it using this clever Claude hack. I probably want it to be hot rather than only there when we need it. I mean, you can even run in a container."

**Design.**
- An awm plugin `stt`, a singleton on alcor, takes audio and returns text. Any plugin can call it. Nothing of the old `stt` comes back but the name.
- It keeps one Claude Code process running in a container and uses its dictation. A stand-in `arecord` feeds it the audio. The process has no tools, saves nothing that stays, shows in no session list, and restarts when it dies. The text is read from the input box and never submitted, so no model runs.
- Houston's voice module records on the phone, calls `stt`, and puts the text in the message box, where Tony checks it before he sends it.
- The phone keyboard's dictation is the fallback, because feeding Claude's dictation from a program is not a documented use and an update can break it.

**Evidence.** Two synthetic clips came back right on mizar, about 0.3 s after the key was released. Facts and limits are in `STACK.md`. The container on alcor has a sign-in of its own since 2026-12-17, valid until 2027-01-15. Tested there the same day with a limit of 1 CPU and 1 GB: six synthetic clips in one process came back right, about 0.35 s after the key was released, with nothing left over between clips. It idles at about 343 MB and under 1% CPU.

**Added 2026-12-17, when Tony reopened the topic.**
- Live text: "it would be great if the in progress dictation gets streamed back, and so that I can see what I've said". `stt` sends the words on as they appear, and the message box replaces them with the final text. Tested with a synthetic clip on mizar: the words run about a second behind the speech.
- Sign-ins: every claude.ai sign-in ends after about a month, and use does not extend it. Tony chose to build nothing for this. He renews in a terminal. When the sign-in of `stt` on alcor has ended, the voice module says so, and the phone keyboard's dictation is the fallback.

## cases/session-tree, 2026-12-17 (first version, "We can iterate on the tree later")

Replaced by `sessions-wheel` in `docs/houston-gui/DECISIONS.md`.

## cases/files-and-terminal, 2026-12-17

**Question.** How does Tony change files and run commands on his machines from his phone?

**Tony's words.** "what I'm lacking is some way to manipulate files and run terminal commands through my phone, and I think this Houston should help us with that. That would allow me to do things like log into Codex". "We don't want to re-implement this for all 3 harnesses. That needs to be a Houston specific module." "option A for security makes sense. We may just want to have the page show like a tmux terminal."

**Design.**
- The terminal and the files that an agent shows have a small part on every machine. The harness plugins provide nothing here.
- The terminal shows a tmux session on the machine, one per scope. It stays when the page closes, and a computer can attach to the same one. A row of keys gives what a phone lacks: Esc, Tab, Ctrl and the arrows.
- Houston has no file browser and no editor. `exhibits-screen` in `docs/houston-gui/DECISIONS.md` dropped them.
- Both work on every machine that is on, except alcor, which holds the sign-ins and approvals, and deneb, which is public.
- A signed-in browser can send messages, use the terminal and upload files. See § single-sign-in.

## cases/questions-plans-approvals, 2026-12-17

**Question.** How does an agent get an answer from Tony without blocking him from reading, or itself from working?

**Tony's words.** "something like an async question would be fine. And so in addition to chat, some other window, which is a slot filled by a new module." "the question shows up in like a history, and I can answer it there, and once it answers it gets closed". "I don't want like a separate chat." Plans "work more like attachments than anything. It's like the agent producing something and then ... handing it out here as like a product". "if the harness has plan mode, we should just try to link the plan mode into the Houston format". "we want this to be intentional, so the agent needs to literally call something for it to be added to this list. And I guess this should be editable and removable."

**Design.**
- One Houston module shows one list of entries from all sessions. An entry opens, Tony answers in it, and the answer closes it. Closed entries stay in the history.
- An entry is a question, a report, a review, a plan or an approval. A question takes an option or free text. A report is something to read. A review needs Tony's yes (changed by approval-event in `docs/houston-plan-mode/DECISIONS.md`).
- The agent adds a question, a report or a review by a deliberate call to a verb of `basic`, and goes on working. It can change or withdraw its own open entry. The answer reaches the session as a message and wakes it. Tony can dismiss an entry, and the agent is told. `request_human` stays as it is beside it (changed by cases/notification).
- The harnesses' own question dialogs are soft-blocked with a line that says to use `basic`.
- Plans come from the harness's own plan mode, which keeps its safeguards. The entry opens the plan's full markdown. Only the Approve button approves it, and a chat message sends it back. The agent compacts itself before it starts. `docs/houston-plan-mode/DECISIONS.md` holds the whole design. For Claude, the plugin finds that option in the dialog by its words and presses its number, and it presses nothing when the words do not match.
- Approvals are awm's existing ones. Each keeps its own passkey tap in alcor's frame.
- Plans and approvals enter the list by themselves and cannot be dismissed. "Drop the plan" beside Approve drops one.
- Files that need no answer stay in the chat, as cases/images-and-files says.

**Evidence.** Sending a plan back through a hook and approving one by key press each worked on mizar. Picking the option by its words worked in five of five approvals, kept the context, and pressed nothing in three mismatch tests. Details are in `STACK.md`. Codex's plan mode is read from its schema only.

## cases/subagents-and-status, 2026-12-17

**Question.** What does Tony see and control of a session's background work?

**Tony's words.** "a separate status window for the session itself, which should list its current context limits. You know, if the agent is working or waiting, how many background tasks are running, how many background agents are running, stuff like that. Like a separate panel. Right, and this is per session." "I haven't had to talk to a sub-agent directly, and I don't think that's really needed." On the list below: "if it's just a text description, yeah, that looks right."

**Design.**
- A status module per session shows: working, waiting or idle; how full the context is; the running subagents and background tasks, with counts; the agent's to-do list; the model and effort, as text only, because the model is fixed for a session.
- Opening a subagent shows its transcript, read only. Opening a task shows its output live. Each has its own stop button. Tony does not write to a subagent.
- Subagents do not appear in the session tree.
- The session view holds four elements: chat, the question and show-me list, status, and files with the terminal. "We can work out like how the tabbing and layout looks later."

**Not tested.** Stopping one subagent or task from outside, on any harness. How DeepSeek reports its context use.

## cases/workspace-view, 2026-12-17

Replaced by `exhibits-screen` in `docs/houston-gui/DECISIONS.md`, which drops the file viewer. Before that, Tony chose a light viewer over a fork of VS Code. code-server at phone size was unusable, and cost 0.7 to 1.5 GB of memory per open window.

## names/events, 2026-12-17

**Question.** What is the shared space for questions, plans, reports, reviews and approvals called?

**Tony's words.** "It's really like a space to share things." "instead of desk, which is pretty close, let's call it just events."

**Design.** The screen is called Exhibits since `exhibits-screen` in `docs/houston-gui/DECISIONS.md`, and it shows the open session's own entries. The routes and the code keep the name events. It is not the event stream of a harness, so in code and docs write "Events module" where the two could be confused.

## cases/model-and-effort, 2026-12-17

**Question.** Can Tony change a session's model, or move its work to another harness, from Houston?

**Tony's words.** "I don't think I've ever, maybe rarely, actually changed models in the middle of a session. I think that that's better handled through like a handoff. So we should probably not even be able to choose or change the model mid-session on Houston." On a handoff button: "we dont need a mechanism for this. agents can already do this with start other and retire".

**Design.**
- Houston has no model switch and no handoff action. Status shows the model and effort as text.
- To move work to another model or harness, Tony tells the agent in the chat. The agent starts the new session with `start_other` and closes itself with `retire`.

## cases/new-session, 2026-12-17

Replaced by `new-session` in `docs/houston-gui/DECISIONS.md`.

## cases/notification, 2026-12-17

**Question.** How does Tony learn that an agent needs him while Houston is closed?

**Tony's words.** "no, but agents can still use request_human. no change vs now".

**Design.**
- Houston sends no notifications, and a new entry in Events does not send one.
- An agent that needs Tony's attention calls `request_human`, which sends the Discord or Slack message as it does now.

## cases/module-update, 2026-12-17

**Question.** What happens to an open page when a module is updated?

**Tony's words.** "swap on refresh is fine".

**Design.**
- An open page keeps the modules it loaded. A refresh loads the new ones. Houston needs no mark, no prompt and no swapping inside a running page.
- A refresh keeps the place in the chat and the unsent text.
- The previous version stays installed, so a broken module can go back to it.

## migrate-panel, 2026-12-17

**Question.** What happens to the two awm pages in Trilium?

**Tony's words.** "The Trillium page is being remodeled into Houston, so that means we'll need like all the telemetry stuff. We could just like port it over as is, maybe. Okay, that's dangerous." "Each of those can maybe become their own page or be ported over as a panel." On removing the old pages in the same release: "A".

**Design.**
- The status page is rebuilt as three Houston panels on one page. Machines: load, memory, disk, problems, SSH connections and outsourcing. Services: what runs where, with the on/off switches, each under its own passkey tap. Connections: how the machines link, and which service calls which. The data stays alcor's `/api/metrics`.
- The sessions page goes. The home page takes its place, with the session tree, Events from all sessions and New. The button that arms 2FA approvals moves there.
- The old Trilium pages stay, unchanged, beside the Houston ones until Tony says the new ones are stable. "i would feel more comfortable if the existing trillium pages stayed until new mechanisms are stable" (2026-12-17, replaces his earlier choice to remove them in the same release). Their removal is a small release of its own.
- This replaces the 2026-11-01 choice to keep the Control panel in Trilium (`docs/redux/queue.md` R61).

## deneb-endpoint, 2026-12-17

**Question.** How does Tony's phone reach Houston, and who may use it?

**Tony's words.** "served on Deneb, so that it's reachable publicly but requires the same login system that Trillium uses". On running it on mizar behind deneb: "A".

**Design.**
- Houston's server runs on mizar, which reaches every node but macpro. When mizar is down, Houston is down.
- It has an address of its own, proposed as `houston.tony-xy-liu.com`. The address points at deneb, and deneb forwards the encrypted traffic to mizar unopened, as it does for alcor's address. Only mizar holds that address's private key. Tony adds the DNS record.
- Use alcor's portal sign-in, as Trilium does. See § single-sign-in.

## order, 2026-12-17

**Question.** How does Houston ship beside the harness work, and in how many releases?

**Tony's words.** "B since the old pages are being folded in and cut over, this means we need the new mechanism for starting sessions. prolly one go." On the build: "can use sonnet agents to imlpemnet in parts and in parallel".

**Design.**
- feat/cxh releases first, with SDK 0.4.0 and the contract changes. Houston builds on the released contract, and its contract additions come in its own release.
- Houston ships its first usable version early and grows release by release: "just get something up and running. will need to iterate through use anyways" (2026-12-17, replaces one release with everything). `STACK.md` § Current has the order. The old Trilium pages keep working beside it and go later, on Tony's word (see migrate-panel).
- Sonnet subagents of this session build the parts in parallel.

## harness-side, 2026-12-17

**Question.** What must each harness plugin add, so that Houston works the same over all three?

**Tony's words.** "you need to like partition what goes into each of the harness plugins versus what gets aggregated in Houston." "Sub-agents is telemetry, so we have no way beyond plugging that into each harness". "The split between Houston and Harness plugins makes sense to me".

**Design.** What concerns the machine is built once in Houston. What the agent is doing comes from its harness plugin, in one shared format. The harness plugins add these to the contract, and the plan names the verbs:
- Read a session's conversation in pages from the end, and follow it live, with word-by-word text where the harness gives it.
- Send with "force now". Plain send, stop and start exist already.
- Report the session's plan doc and its state, approve it or reject it with a reason, and switch plan mode.
- List the subagents and background tasks, read one's transcript or live output, and stop one.
- Report how full the context is, the to-do list, and the model and effort.
- Refuse the harness's own question and show-file tools with a line that says to use `basic`.

## layout, 2026-12-17

Replaced by `docs/houston-gui/DECISIONS.md`: the bottom bars of `systems` and `status-view`, and `desktop`.

## tree/layout, 2026-12-18

Replaced by `sessions-wheel` in `docs/houston-gui/DECISIONS.md`.

## tree/active, 2026-12-18

**Question.** What does a tap on a session do?

**Tony's words.** "Opens the chat straight away. I think the chat should just be open persistently."

**Design.**
- A tap opens the session's chat at once. The details of the selected session stay below the tree. Hovering with a mouse shows the name, the project and the status.
- One tap opens the chat everywhere, also in the tight ring. Tony, 2026-12-19, on the two taps of the first version: "clicking on a dot or label doesnt just open the chat".
- An ended session opens too. Houston finds the machine that holds its chat, and says so when none does.
- The chat is always on screen. It starts with the last session that was open.

**Where it landed.** `pages/app/src/home/`.

## columns, 2026-12-18

Replaced by `desktop` in `docs/houston-gui/DECISIONS.md`.

## single-sign-in, 2026-12-18

**Question.** What does a Houston sign-in authorize?

**Tony's words.** "if logged in, that's full access except approvals" and "the button should be removed."

**Design.**
- Give each browser 24 hours from sign-in. Keep that deadline across restarts. Settings lets the user sign out of Houston on that browser.
- Discard previous sessions at the changeover. A cookie issued for reading alone must never gain write access.
- Keep privileged approvals on alcor. Answer agent questions and plans within the Houston session.

## tree/unlinked, 2026-12-18

**Question.** Where does a session with no link to another go?

**Tony's words.** "It looks like the 2 test sessions I started on DeepSeek Harness and Codex didn't show up in the tree view."

**Design.** Every session has a row, under its project or under "No project". There is no separate list of loose sessions.

**Where it landed.** § tree/layout. The Codex and DeepSeek session rows also gained their start and last-activity times.

## worker-brief (2026-12-18)

**Question.** What is a session that another agent started told about closing, about reaching Tony and about messaging other sessions?

**Tony.** "I think it's better if we don't have that explicit shutdown, or at least put it as a conditional." On messages: "let's make it to where it can message other sessions when given permission to do so. Given explicit permission to do so."

**Design.**
- No line follows the task. The old one ("sign off ... Do not wait idle") beat a task that said to stay available.
- Tony drives a session when he has messaged it, or when its task says that he will guide it or that it stays available. It asks him in the chat, and stays open until he or its starter tells it to close.
- Any other session works alone. It asks with `request_human`, and reports and closes itself when the work is done.
- A session messages another one only with explicit permission, from Tony or from a line in its task. The session that started it needs none. Tony: "that way it doesn't rest on a judgment call by the agent itself."
- `start_other` gains no parameter.

**Where.** The three copies of the text must agree: `core/plugins/cch/src/lifecycle.rs`, `core/plugins/cxh/src/brief.rs` and `core/plugins/dsh/src/brief.rs`.

## tree/parents (2026-12-18)

**Question.** A session can have several parents. Which one places it in the tree, and what makes a parent?

**Tony.** "we need to differentiate read vs search hit" and "then cited > opened > started > same scope". On the confounders: "there are cases of cross misc opens. have a look at teh misc session and also find the plans for a general secretary agent... these will confound the opened by metric". On sessions with no project: "A".

**Design.**
- The main parent follows `sessions-wheel` in `docs/houston-gui/DECISIONS.md`: the one `continues_from` names, continued or seeded, cleared, started, then same scope. Cited and opened are links only.
- Opened means that the session fetched that one journal in full. A search hit or a list does not count. A list once gave one session 88 parents.
- A main parent is in the project where the session works. Tony, 2026-12-19: "the gen3d sessions are listed under awm project, despite working in avatar". A session once sat under its oldest ancestor's project. A link to another project shows for the selected session and places nothing, a citation included.
- A session with no project, such as misc or the secretary, stands apart in its own group. The sessions it starts sit in their own projects. Selecting one shows the link. Between two sessions with no project, only a citation makes a main parent.
- "No project" is where the session itself is, not where it posted a journal.
- A parent is always the older session.
- A cleared session begins at its clear, not at the start of its job. It follows the session before it. Where that one wrote no journal and is not in the tree, it follows the one before that.
- A session that only reads another session's files gets no link. The Codex fork of gen3d/topology showed this on 2026-12-19.
- A scope branched from another scope remembers that scope's last session. The first session to claim the new scope gets it as its parent. Tony, 2026-12-19: "sure A". The session that started it wins over this link. A branch from the project's default branch links nothing. Forks made before this have no link.
- Lines to the other parents show only for the selected session. Tony: "I can go with A."

**Evidence.** Last 30 days, 100 sessions, with a lone fetch standing in for an open: of 55 opens with no citation, 41 stay and 14 cross projects. 46 sessions get a parent from a citation or an open, and 14 have two or more.

**Where it landed.** `core/plugins/houston/src/tree.rs`. The journal service tells an opened journal from a listed one in `core/crates/awm-kb-journals`.

## claude-question, 2026-12-20

**Question.** What happens when Claude opens its own question dialog, which Houston cannot show?

**Tony's words.** "it didnt show the question and offered no way foreward".

**Design.** The block that cases/questions-plans-approvals decided is built. The tracked hook `ask-in-houston` refuses `AskUserQuestion` in Claude and `ask_user_question` in DeepSeek, in every session. The refusal names `basic ask`, and tells the agent to ask in plain text where the node has no `basic`. Codex offers its dialog only in plan mode and keeps it.

## lyra-capella-harnesses, 2026-12-20

Question: make the DeepSeek and Codex harnesses usable on lyra and capella, signed in.

Tony: "can you also setup dsh and codex on lyra and capella too? with logins please".

Done on both nodes:
- Codex 0.178.0 copied to `~/.local/lib/codex/0.178.0`; `cxh` added to the plugin list. capella was signed in; lyra signed in by Tony with `codex login --device-auth`.
- The DeepSeek fork built with `core/plugins/dsh/bootstrap-fork.sh layout build register` (it needs `AWM_DIR` set for `register`), and the `dsh` service enabled.
- OpenRouter key: mizar's `openrouter` entry merged into opencode's `auth.json` (lyra had none. capella's own key was replaced while every request failed, before the missing provider setting below was found, so that key may be fine). Backups `auth.json.bak-20261220`.
- `DSH_OPENROUTER_PROVIDER = "morph/fp8"` in `[env]`, as on mizar: without it every request answers "No endpoints found". A changed `[env]` needs `gateway reload` with `restart: ["dsh"]`.
- `houston-node` added, so the files tab works there.

Checked: a test prompt answered "ready" on each harness on each node.

## slash-commands, 2026-12-20

Which commands should Houston show when Tony types `/` in the message box?

Tony said "I just want a passthrough of the harness' slash commands" and "lets leave interactive commands greyed out for now".

Show the current harness's own commands. Pass the chosen command and arguments through unchanged. Grey out commands that open terminal dialogs or that the harness cannot accept from chat. Keep confirmation for commands that discard context.

Commit `632ec1f5` adds the menu. The adapters have no common way to list commands. Check the built-in lists when a harness changes version. Houston also reads the session host's Claude skills folder.

## weekly-quotas/target-and-rates, 2026-12-21

How much weekly quota should the pacing advice aim to use, and which rates should it show?

Tony chose "A" for 100% by reset. He added "Then using the last day and last 7 day rates would prolly be good."

Use the full allowance by each subscription's own reset. Show the trailing 24-hour and 7-day rates. Count consumption across resets without treating a reset as negative usage. Mark incomplete history until enough readings arrive.

This sets the calculation for the proposed alcor service.

## weekly-quotas/patterns, 2026-12-21

Should the usual weekly pattern also guide the daily budget?

Tony said "Like typically I'd be at x usage now and so we are above or below etc." He chose "B" to adapt the budget.

Compare current usage with typical usage at the same point in past weeks. Give busier days a larger share of the remaining quota. Keep the target at 100% by each reset. Use an even pace while the history builds.

Alcor's telemetry service provides this calculation to both readers. See `API.md` under Weekly quotas.

## chat/drafts, 2026-12-21

Where should Houston keep unfinished messages?

Tony asked for "text entered into a chat gets persisted somehow? server side".

Keep unsent text in Houston on mizar. Each chat has a separate draft. If two browsers edit the same draft, let Tony choose which text to keep. Clear the sent version when the message goes through. Keep attached files local to the browser until send.

See `API.md` under Drafts.

## chat/multiline-scroll, 2026-12-22

What should the chat do when the message box changes height?

Tony: "I cant see the last lines in chat. the scroll doesnt go to and stay and the bottom."

A reader at the end stays at the end as the message box grows, shrinks or clears. A reader who scrolled up keeps their place.

**Where it landed.** fa9c4aff, release e04d65b1. The browser check is `grow_act.py` in `~/.local/state/houston-tree-mock`.

## chat/unqueue, 2026-12-22

How does a person take back messages that wait in the queue?

Tony: "Id like for a way to take back message(s) that are queued but not sent yet." He chose one button for all of them.

"Take back" sits beside "Force now". It takes all of the person's waiting messages out of the queue and puts their text in the message box, above what is typed there. Messages from other agents stay. When the session took them up first, the page says so.

The harness's own notices never show as waiting. Tony, 2026-12-22: "the only thing now is the "<notification>" blocks that appear as if I had sent them where I can take back, but I never sent this".

**Where it landed.** The verb `take_back` in cch, cxh and dsh. The browser check is `takeback_act.py` in `~/.local/state/houston-tree-mock`.

## chat/missing-narration, 2026-12-22

Why did Claude's short messages between steps go missing?

Tony: "where did the small diagnostic messages inbetween go?"

Claude Code records some of them as thinking, which Houston hid. The terminal marks them "summary". Houston shows thinking that has text as a normal message. Real thinking is recorded blank, so it stays out of the chat.

**Where it landed.** `cch/src/read.rs` `assistant_items`.

## chat/subagent-lines, 2026-12-23

Should the start and end of a subagent show outside the folded tool calls?

Tony: "A yes, subagents finishing are core".

Each start and each end is one line of its own, "Agent finished: Build the hip form". A tap opens the task or the report. A background command's end stays in the fold. So does an agent that only waits on its own work, because it has not ended. All three harnesses do this. DeepSeek's reader had dropped the ends as setup text.

**Where it landed.** The `agent` item in API.md, from the `read.rs` of cch, cxh and dsh. The page draws it in `AgentLine.svelte`. The browser check is `agents_act.py` in `~/.local/state/houston-tree-mock`.

## chat/compact-and-task, 2026-12-23

How should the chat show a compaction, and what should the working line name?

Tony: "ok, have a go at fixing all 3, but for the attach bug, yuou have to try and identify the problem." and "dont make changes to fix bugs that are not supported by evidence".

- `/compact` shows before the compaction it caused. Claude Code records it after.
- A `/compact` that the session sent itself is left out of the chat and of the waiting messages. The session's own compact call, since the last compaction, is the sign. 160 of 177 recent compactions had one. Without it, the `/compact` shows as the person's.
- The working line names the task in progress. With no task, it names the latest step.

**Where it landed.** `settleCompactions` in `fold.ts`, and `task` in API.md. The browser check is `compact_act.py` in `~/.local/state/houston-tree-mock`.

## browser-attach, 2026-12-23

Why did a tab leave its window when an agent joined it?

Tony: "you've closed my browser window".

Chrome makes a new tab group in the current window unless the call names one, and moves the tab there. A window left with no tab closes. The extension now names the tab's own window. `attach_act.py` in `~/.local/state/houston-tree-mock` reproduces it: the old extension closes the window and the new one keeps it.

**Where it landed.** The `group` operation in `core/plugins/browser/extension/background.js`.

## chat/waiting-sender, 2026-12-23

How does Tony tell his own waiting messages from those of other agents, and when does the context bar follow a compaction?

Tony: "somehow distinguish my messages vs system? this should be easy since all injected messages has a "from" prefix?" and "context bar also doesnt update after compact and needs an agent output..."

- A waiting message carries who sent it, read from the same prefix as a delivered one. An agent's shows on the left under its name, with a dashed line until the session takes it up.
- Take back shows only when a message of Tony's waits.
- A peer's line sent through channel now names the peer. It named only channel before.
- The readers also know a prefix that carries a trust level. Without that, such a message showed as Tony's even after delivery.
- The context bar drops at the compaction. API.md says how each figure is made.

**Where it landed.** `queued_item` in each harness reader, `signed` in channel's `peer.rs`, and `Peer.svelte`. The browser check is `peer_act.py` in `~/.local/state/houston-tree-mock`.

## chat/long-agent-messages, 2026-12-23

How much of another agent's message shows?

Tony: "some agent messages are long... can we not show the whole block?"

The first four lines show, waiting or delivered, with **Show all** under them. It opens in place. A message that fits has no button.

**Where it landed.** `Peer.svelte`. The browser check is `peer_long_act.py` in `~/.local/state/houston-tree-mock`.

## chat/mid-turn-delivery, 2026-12-23

Why could a message to a busy Codex session wait for hours?

Tony: "it looks like codex doesnt have "breaks" and a queued message can wait "forever"".

cases/send-and-read had already decided that Houston does not hold a message to the end of the turn. The Codex and DeepSeek plugins did, because they used each harness's end-of-turn queue.

- Codex: the message waits in the server's queue, so Take back works. When a step ends, the plugin hands a copy to the running turn (`turn/steer`). The queued one goes only when the message shows in the conversation, because an interrupt drops what a turn was handed. This was tested against Codex 0.178.0.
- The Codex plugin reads the server's queue when it attaches to a session, so a message that waited through a plugin restart still goes in.
- DeepSeek: the message goes on the harness's own next-step list.
- A step that runs one long command still holds the message until the command ends. Force now does not wait.

**Where it landed.** `steer_waiting` and `drop_copy` in `cxh/src/control.rs`, and `prompt` in `dsh/src/sessions.rs`.

## chat/ghost-waiting, 2026-12-23

Why did an agent's message stay "Waiting" after the session had taken it, and why did Tony's later message seem to pass it?

Claude Code records that a message left its queue, but not which one, and it does not always take the oldest. The reader assumed the oldest, so a delivered message could stay on the page for good. The reader now tells the message by the prompt that follows. Only when no prompt tells it does the reader guess: a slash command first, then the oldest. Over 95 recent transcripts, the ones left with waiting messages went from 35 to 24. Most of those 24 hold messages from other sessions and ended soon after.

A message from a session's own subagent now shows as "From a subagent". It showed as Tony's.

**Where it landed.** `Queue` and `cross_session` in `cch/src/read.rs`.

## phone/bars, 2026-12-23

How do the browser's bars stop hiding and showing while Tony scrolls on his phone?

Tony: "Current behaviour is fine. Only the chrome bars are annoying." So Houston's own title bar keeps hiding on scroll. Houston opens as an installed app, which has no Chrome toolbar.

Chrome offered him only a shortcut. It reads the web manifest without cookies, and Houston answered 401. The manifest and the three icons now need no sign-in. They hold the name, the colours and the icon. Every other file still needs the sign-in. With them open, Houston installed from Chrome on his phone (Tony, 2026-12-24), so no app of our own is needed.

**Where it landed.** `OPEN` in `houston/src/web.rs`.

## chat/false-dialog, 2026-12-24

Why did Houston refuse a message because of a dialog when the session showed none?

Tony: "I try sending a message, but Houston says that it's showing a modal prompt."

Before it types, the Claude reader looks for dialog words below the prompt box. Claude Code's daemon hands a new connection only the latest output. After enough small redraws that output no longer holds the lines of the box, so the reader searched the agent's own words. An agent's question with "do you want to" was enough. On 2026-12-24, 7 of 15 live sessions had lost their box this way.

- When the words show, the reader has the session redraw its whole screen and looks again. It refuses only when the redrawn screen still shows them.
- The session's own `waiting` status still refuses first.
- The word list stays, because `waiting` alone was never proven to cover every dialog.
- A refusal quotes the line that was taken for a dialog.

**Where it landed.** `Screen::dialog` in `cch/src/control.rs`, `modal_on_screen` in `cch/src/guards.rs`.

## seats/wake, 2026-12-24

Why did the Secretary's chat hang after a long sleep, and Tony's messages arrive late at a new Secretary?

Tony: "The secretary's chat doesn't behave well when paused. It just hangs and my messages get dropped". He picked "A": the Secretary wakes from a summary.

Claude Code asks how to resume an old, large conversation: from a summary, or in full. No page showed that question, and it held every message back. After two minutes the seat replaced the agent, and the conversation was gone.

- When a message goes to a session that shows this question with the cursor on the summary, the Claude harness picks the summary and then types the message. This holds for every Claude session, because none shows the question to anyone. No other question is answered.
- A Houston seat never replaces its agent because of an open question. It holds the lines, tries again every 15 seconds, and shows the question in the chat. Discord and Slack seats still replace the agent, because nobody there can answer it.
- The chat shows each line that the agent has not taken, with the reason, also after a reload.
- A resume of a stopped Claude session now types the message that came with it. `claude respawn` takes no prompt, so that message was lost before.

**Where it landed.** `answer_resume` and `wake_message` in `cch/src/control.rs`, `pump` in `channel/src/seat/engine.rs`, `holdOf` in the page's `home/seats.ts`.

## status/todos, 2026-12-24

Tony: "Todo list is no longer showing under status for mobile". On a phone the page read the session's work only when Status opened. When the conversation changed or loaded later, the list stayed empty. It now reads the work again then. A list whose items are all done still goes away, because Claude Code deletes it.

**Where it landed.** `select` in the page's `lib/state.svelte.ts`.

## page/plan-and-question, 2026-12-24

Tony: "Plan indicator poorly placed" and "Full question is not readable -> should be part of content rather than the banner. It doesn't have to stay as a frozen header".

- On a phone, Planning and Plan ready stand in a row of their own under the bars. The title and the model keep the whole line. The desktop bar keeps them beside the title.
- The page of a question, plan or review names its kind and time in the bar. The whole title opens the text and scrolls with it, unless the text already starts with it.

**Where it landed.** `TopBar.svelte`, `SubPanel.svelte` and `Doc.svelte`.

## comments-on-houston, 2026-12-24

How does Tony point at something wrong in Houston and get it fixed?

Tony: "I want houston to have a feature where I can click on a spot, write a comment and that goes to an agent that gets fixed." On the agent: "need a constant houston support seat", with the session harness-chat/houston-support-opus as the example of how it works. On the machinery of exhibits: "you will use the same system for the live houston page."

The first version went live before Tony agreed to its design. He settled the design on 2026-12-25:

- One system holds the comments on exhibits and on Houston. Only the destination differs: the chat that shows the exhibit, or the support seat.
- One agent on the support seat takes every comment on Houston and groups those that belong together. The example session stays as it is.
- "if it udnerstands, tehn full send". The agent fixes and releases each comment that it understands, also when that changes how something works. It asks about one that it does not understand.
- On a phone a comment on Houston starts from a screenshot, and no tab stands on the screen. "screenshot starts the support system, but doesnt necessasriyl send a ticket". He draws on the picture and writes, or taps outside it to drop it.
- The picture comes through Android's Share menu, because Android tells a web page nothing of a screenshot. A Houston app that opens the picture by itself can come later: "Let me just go with B. That's fine for now."
- On a desktop a button appears when the mouse comes near the top left corner, so that it is there with the sessions panel hidden too. Alt and a click stays with exhibits: "commetns for houston must require the explicit click or screnshot if on mobile".
- That button and the entry Comments show a crossed wrench and screwdriver, "the typical fix icon". The button takes a comment on itself, like any other spot. Comments lists those on Houston alone: "the comments is explicitly for Houston". New comment stands in that list, and on a phone it needs no screenshot. A comment on a file or an exhibit keeps the speech bubble, because it goes to the chat.

**Where it landed.** `comments.rs`, the page's `point/`, `public/sw.js`, and `SUPPORT.md`.

## page/names-and-pending, 2026-12-25

Tony: "I'd like for a way to edit the agent's name myself", and on a message that shows twice after it was sent: "We need to make that more transactional".

- A tap on the name renames the agent, on a phone's Status page and in the desktop's bar. A seat's name is its title.
- A sent message shows in one place alone: the transcript, else the session's queue, else the page's own copy. The page's copy goes as soon as the queue or the transcript has the message, and does not wait for the answer to the send. A seat lets go of a line some time after its agent has it, so the page leaves out a line that the chat shows.
- A waiting slash command says "Runs when this turn ends", because Claude Code runs it only between turns.
- In Seats, the rooms stand second, after the Secretary.

**Where it landed.** `chat/pending.ts`, `chat/TopBar.svelte` and `rename` in `http.rs`.

## page/commands-and-clear, 2026-12-25

Tony, on the tiles under the phone's message box: "Possible to add 1 for a list if slash commands?" On the X in the message box: "too easy to click. Can it be moved to a hold and drag up to confirm mechanic?"

- The tile Commands lists what typing `/` offers. A chosen command goes into the box and is not sent. Words already in the box become its argument.
- With a finger, the X clears only when it is held, dragged up and released there. A tap says how. A mouse still clears with one click.
- The X shows for text and dictation. Each attached file has its own.

**Where it landed.** `chat/Box.svelte`, `chat/Clear.svelte` and `chat/slash.ts`.

## page/slide-to-secretary, 2026-12-25

Tony: "Can I get a similar drag up mechanic to reach the secretary? rather than the current 2 tap system?"

- The slide up from the Sessions tab existed, but the Secretary lay farthest from the thumb. On a phone the list now runs upward from the tab: Secretary, Seats, Comments. A short slide and a release open the Secretary.
- Only the height of the finger counts. Sliding back to the tab, or past the list, opens nothing.
- The two taps still work.

**Where it landed.** `home/Home.svelte`.
