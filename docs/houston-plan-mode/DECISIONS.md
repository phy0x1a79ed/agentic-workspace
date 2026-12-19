# Houston plan mode: decisions

One section per closed topic, in the order they closed. Open topics are in `STACK.md`.

## placement, 2026-12-18

**Question.** Where does a waiting plan appear?

**Tony's words.** "C", for "Events only. The chat gets one line that links to it."

**Design.** The plan is read and answered in the Events module. The chat shows one line that links to its entry.

**Where it landed.** Houston's `modules/events` and the link line in `modules/chat/Thread.svelte`.

## send-back, 2026-12-18

**Question.** What does a chat message do while a plan waits?

**Tony's words.** "treat as a rejection of the plan with additional feedback. This should be the case for all three agents. So essentially, in all three cases, the agents should be editing a persistent markdown as like the plan doc, and then proposing or talking with me to try and get the plan passed." "there should be an explicit approve". "So only that click means approve plan, and then it exits the plan mode."

**Design.**
- In all three harnesses, a chat message while a plan waits rejects the plan, with the message as the feedback. The session stays in plan mode.
- The agent edits one persistent markdown file, the plan doc, through every round. It talks with Tony or proposes again until he approves.
- Events shows the current version of the plan doc in a panel that expands.
- Only the Approve click in Events approves a plan. It ends plan mode. No message approves.

**Where it landed.** `send` in Houston's `http.rs`, and `plan_answer` in cch, cxh and dsh.

## approve-moment, 2026-12-18

**Question.** When does the plan panel appear, and when can Tony press Approve?

**Tony's words.** "Panel shows when first draft is pretty simple, and then it stays like us forever. Approve unlocks when the agent proposes, and then locks again. On reject. So if I message anything back. And it reappears again when the agent proposes." "I don't think the panel needs any more status. It could just be like a scrollable text panel."

**Design.** One state machine for all three harnesses:

| State | Entered when | Panel | Approve |
|---|---|---|---|
| no plan | the session has no plan doc | absent | absent |
| drafting | the first draft is written, or Tony sends a message while a plan is proposed | shows the current doc | absent |
| proposed | the agent proposes the plan | shows the current doc | present |
| approved | Tony presses Approve, which ends plan mode | stays | absent |

- The panel is scrollable text with no status label. The Approve button is the status.
- The panel stays for good, also after approval. A new draft returns the session to drafting.
- Approve counts for the version on the screen. When the doc changed since, Houston shows the new version and approves nothing. (Proposed to Tony, who did not object.)

**Where it landed.** The crate `awm-plan`, which all three harness plugins use.

## plan-space, 2026-12-18

**Question.** How does Events show a large plan?

**Tony's words.** "A, as long as there a way to also view other events".

**Design.**
- Opening a plan fills the whole Events panel: a back arrow at the top, the doc at full height, and Approve fixed at the bottom. The chat stays usable beside it on a desktop, and a swipe away on a phone. A button widens the panel on a desktop.
- The back arrow returns to the list of all events and shows how many others wait. A new event never replaces the open document.

**Where it landed.** `modules/events/Document.svelte`.

## approval-event, 2026-12-18

**Question.** How general is the approval type, and what becomes of products?

**Tony's words.** "this should be like one type of event that's generalizable, like an approval." "some products dont require approval though, and more like reports". "yes" to the split below.

**Design.** A document event is a report or a review, and the agent says which when it files one. With no word it is a report. Both open as a document that fills the Events panel.

| | Report | Review |
|---|---|---|
| For | something to read | something that needs Tony's yes |
| Button | Done | Approve |
| Counts as waiting | no | yes |
| Reply | optional, goes to the agent as a message | not yet, with the feedback |
| Closes | on Done | on Approve |

- A plan is a review whose approval also ends plan mode. A chat message rejects only a plan. The agent of any other review keeps working, so its feedback is given on the review.
- The kind `product` goes. Agents file both through `basic show`, the verb they use now.
- `approval` keeps meaning alcor's passkey approvals.

**Where it landed.** `basic show` with `review`, and Houston's `events.rs`.

## entering, 2026-12-18

**Question.** How does a session enter plan mode, and how does Tony call it off?

**Tony's words.** To Codex: "can we get you able to enter plan mode by yourself? and a request exit?" On the switch: "ok A".

**Design.**
- A Plan switch sits by the chat's message box. It is lit while the session is in plan mode, whoever turned it on.
- Turning it on puts the session in plan mode before the next message. Turning it off leaves plan mode with nothing approved: the agent is told that the plan was dropped and not to start on it, and the plan doc stays.
- A Codex or DeepSeek agent can enter plan mode by itself, when asked or on its own judgment, as Claude can. No agent can leave it.
- Codex takes a mode only at the start of a turn. The agent's turn ends, and awm starts the next one in plan mode.

**Where it landed.** `plan_mode` in the three harness plugins, `reflection enter_plan`, and the switch in `Thread.svelte`.

## plan-file, 2026-12-18 (this session's choice, shown to Tony)

**Question.** Where does each harness keep its plan doc?

**Design.** Each keeps its own folder: `~/.claude/plans/` for Claude, `<cwd>/.dsh/plans/` for DeepSeek, and a new `~/.codex/plans/` for Codex. The harness's `plan` verb gives Houston the path and the current text, so Houston needs no common folder. The file is the plan: a proposal shows what the file holds.

**Evidence.** A Codex agent in plan mode edits its plan doc when told to. See `docs/cxh/PROBES.md`.

**Where it landed.** `plan` in the three harness plugins. The DeepSeek fork's presets name the same file.

## after-approval, 2026-12-18

**Question.** What happens right after Approve?

**Tony's words.** "A", for "Your rule applies to all three".

**Design.** The agent lists its tasks, compacts itself and starts on the plan, as Tony's global instructions say, in all three harnesses. There is one Approve button. `cx.md` and `ds.md` in `core/plugins/loadout/harness/` map the rule about `ExitPlanMode` to the approval of each harness.

**Where it landed.** `core/plugins/loadout/harness/cx.md` and `ds.md`.

## shipping, 2026-12-18

**Question.** Does the Claude fix ship first, or everything together?

**Tony's words.** "we can do B", for one release with everything. "I'm mainly using claude.ai until houston is stable".

**Design.** One release. Answering a plan on claude.ai keeps working, and Houston follows that answer.

**Where it landed.** One release of awm, with the DeepSeek fork's release beside it.
