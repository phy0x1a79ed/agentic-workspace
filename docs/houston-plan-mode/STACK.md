# Houston plan mode: interview stack

**Goal.** Tony, 2026-12-18: "implement it across the 3 harnesses so that we get unified plan mode, just like Claude Code, but in Houston." Closed topics are in `DECISIONS.md` beside this file.

## Current

The interview is closed and the build is in release. What remains is T15, the live checks, and T16.

## Waiting on the user

Nothing.

## Preferences

- 2026-12-17 (Houston interview): ask in plain text with options A, B, C. Never the question tool.

## Stack (top first)

Empty.

## Build

One release (shipping). The session that held the interview builds it on feat/houston-plan-mode.

- T1. Probe Codex: does an agent in plan mode edit its plan doc, and can awm end its turn and start the next in plan mode. Probe DeepSeek: does the live preset keep `.dsh/plans/`.
- T2. Write the contract in `docs/harness-chat/API.md`: the plan doc from its first draft, proposed or not, with a version. Entering and dropping plan mode. The session's mode.
- T3. Build it in cch, with the empty `ExitPlanMode` input read from the plan doc. An answer given on claude.ai must show in Houston.
- T4. Build it in cxh, with the agent's own entry.
- T5. Build it in dsh, with the agent's own entry.
- T6. Compact.
- T7. Build Houston's server: the state machine, reports and reviews, a chat message that rejects a waiting plan, the Plan switch. Entries of the kind `product` in the stored history must still load.
- T8. Build Houston's page: the document view, the link line in the chat, the Plan switch.
- T9. Correct `cx.md` and `ds.md` in loadout, for plan mode and the compaction on approval.
- T10. Merge dev, and check with the session on feat/harness-chat before touching what it changes. Test on altair, and the page in a browser with mocked answers.
- T11. Compact. T12. Simplify. T13. Docs. T14. Release with `release-train`. T15. Check each harness live, and hand Tony the signed-in checks. T16. Debrief.

## Facts

- `ExitPlanMode` has an empty input in both calls found on Claude Code 2.1.353, so cch `plan` returns an id with no text and no path. Up to 2.1.352 the input nearly always held `plan` and `planFilePath`. The transcript's `plan_mode` attachment holds `planFilePath`.
- `plan` and `plan_answer` exist in cch, cxh and dsh. None was tested through the signed-in page.
- T1, Codex 0.178.0 on gpt-6.3-astra: a thread's `developerInstructions` that name a plan doc make an agent in plan mode write it before the first proposal and revise it after feedback. `thread/settings/update` takes `collaborationMode` during a turn, and the next turn with no mode of its own starts in it. An ephemeral thread refuses `thread/queue/add`, so a queued message after a mid-turn switch is unproven until T15.
- T1, DeepSeek: live sessions run the fork's `standard` preset, whose plan-mode section forbids every file write. Only awm's `plan-first` and `team` presets keep `.dsh/plans/`. T5 changes the fork too: the preset, and a tool to enter plan mode.

## Workers

None.

## Closed

- placement
- send-back
- approve-moment
- plan-space
- approval-event
- entering
- plan-file
- after-approval
- shipping
