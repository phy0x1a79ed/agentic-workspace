# Houston plan mode: decisions

One section per closed topic, in the order they closed. Open topics are in `STACK.md`.

## placement, 2026-12-18

**Question.** Where does a waiting plan appear?

**Tony's words.** "C", for "Events only. The chat gets one line that links to it."

**Design.** The plan is read and answered in the Events module. The chat shows one line that links to its entry.

**Where it landed.** Not built.

## send-back, 2026-12-18

**Question.** What does a chat message do while a plan waits?

**Tony's words.** "treat as a rejection of the plan with additional feedback. This should be the case for all three agents. So essentially, in all three cases, the agents should be editing a persistent markdown as like the plan doc, and then proposing or talking with me to try and get the plan passed." "there should be an explicit approve". "So only that click means approve plan, and then it exits the plan mode."

**Design.**
- In all three harnesses, a chat message while a plan waits rejects the plan, with the message as the feedback. The session stays in plan mode.
- The agent edits one persistent markdown file, the plan doc, through every round. It talks with Tony or proposes again until he approves.
- Events shows the current version of the plan doc in a panel that expands.
- Only the Approve click in Events approves a plan. It ends plan mode. No message approves.

**Where it landed.** Not built.
