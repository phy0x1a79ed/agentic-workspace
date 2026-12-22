# Houston plan mode: interview stack

**Goal.** Tony, 2026-12-18: "implement it across the 3 harnesses so that we get unified plan mode, just like Claude Code, but in Houston." Closed topics are in `DECISIONS.md` beside this file.

## Current

Closed. Plan mode is live on every node for the three harnesses. Nothing is open.

## Waiting on the user

Nothing.

## Preferences

- 2026-12-17 (Houston interview): ask in plain text with options A, B, C. Never the question tool.

## Stack (top first)

Empty.

## Live checks, 2026-12-19

| Check | Claude Code 2.1.353 | Codex | DeepSeek |
|---|---|---|---|
| Enter plan mode | the Plan switch | the agent itself | the agent itself |
| Propose a plan | passed | passed | passed |
| Reject with feedback, then a revised plan | passed | passed, from Houston | the rejection reached the agent, no revised plan was asked for |
| Approve | passed | passed, from Houston | tested only in the suites |
| Switch off | passed | tested only in the suites | passed, from Houston |

## Facts

- `ExitPlanMode` has an empty input on Claude Code 2.1.353, so cch reads the plan from the plan doc. The transcript's `plan_mode` attachment holds the path.
- The DeepSeek fork takes a label or free text for a single-select question, never both. A rejection sends the reason alone.
- The DeepSeek fork stops when the dsh plugin restarts. A plan that waits for an answer becomes a draft again, and the agent must propose it again. An approval is lost when the fork stops before the agent's next step.

## Deferred

- Each harness's `read` turns plan feedback into a message from a person. Today the page parses it in `fold.ts`.
- One rule decides when a proposal becomes the plan doc.
- The DeepSeek fork owns the plan path. Today the path is written in six places.
- The page reads one plan from one source. Today it merges two.
- The fork's `docs/subsystems/plan.md`, `docs/persistence-catalog.md`, `README.zh.md` and their Chinese copies are stale.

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
