# Houston plan mode: interview stack

**Goal.** Tony, 2026-12-18: "implement it across the 3 harnesses so that we get unified plan mode, just like Claude Code, but in Houston." Closed topics are in `DECISIONS.md` beside this file.

## Current

after-approval

## Waiting on the user

- after-approval: whether an approval compacts first in all three harnesses. The plan-file choice was shown to him with it, and he can object.

## Preferences

- 2026-12-17 (Houston interview): ask in plain text with options A, B, C. Never the question tool.

## Stack (top first)

- after-approval: carry on directly, or compact first.
- shipping: the Claude fix first, or everything together.

## Facts

- `ExitPlanMode` has an empty input in both calls found on Claude Code 2.1.353, so cch `plan` returns an id with no text and no path. Up to 2.1.352 the input nearly always held `plan` and `planFilePath`. The transcript's `plan_mode` attachment holds `planFilePath`.
- `plan` and `plan_answer` exist in cch, cxh and dsh. None was tested through the signed-in page.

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
