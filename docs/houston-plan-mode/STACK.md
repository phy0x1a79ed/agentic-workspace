# Houston plan mode: interview stack

**Goal.** Tony, 2026-12-18: "implement it across the 3 harnesses so that we get unified plan mode, just like Claude Code, but in Houston." Closed topics are in `DECISIONS.md` beside this file.

## Current

approve-moment

## Waiting on the user

- approve-moment: when the panel appears, and when Approve can be pressed.

## Preferences

- 2026-12-17 (Houston interview): ask in plain text with options A, B, C. Never the question tool.

## Stack (top first)

- approve-moment: "the current version of the plan doc should be visible as like a panel that's maybe expandable". When it appears, and when Approve can be pressed.
- approval-event: "this should be like one type of event that's generalizable, like an approval". Who may file one besides a plan, and its name, because `approval` already means alcor's passkey approvals.
- entering: Tony's switch in Houston, and "can we get you able to enter plan mode by yourself? and a request exit?"
  - Only Tony approves. Claude has `EnterPlanMode`. Codex has `harness-cx set mode=plan`, from the next turn, and `thread/queue/add` carries no mode. DeepSeek has `/plan` and no tool to enter.
- plan-file: every agent edits one persistent markdown (send-back). Open: where Codex and DeepSeek keep it, and whether their plan modes let them edit it. Claude has `~/.claude/plans/`.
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
