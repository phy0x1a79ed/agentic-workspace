# Fleet panel redesign — discussion stack

Goal: agree the core functions of the Control panel (the Trilium board page), then wireframe it as an artifact and iterate before building.
Decisions: docs/fleet-panel/DECISIONS.md

## Current

private-sessions

## Waiting on the user

- private-sessions: ship the backend first with T4 dropped? (asked 2026-11-29, unanswered)

## Preferences

- 2026-11-29: Tony wants the mock now, with basic working interactions; remaining topics get defaults in the mock.
- 2026-11-19: talk core functions first, then a wireframe artifact; iterate on it before making it live.

## Stack

- private-sessions — backend half. Absorbed from the retired trilium-show-private-sessions session (scope awm/board-private-sessions, no code changes). Its unapproved plan is at docs/fleet-panel/private-sessions-plan.md. Tony: "private still needs to work as is currently. just that trillium becomes privy." and "T4 makes me nervous" (the restart-blank readiness check). Open: whether the fix rides this redesign or ships first.

- stray-singletons — roster shows genai and productivity also running on shogun, though edges.yml hosts them on alcor. Check before build.

- build-plan — break the accepted design into worker tasks

## Workers

- (none)

## Closed

- card-model — one card per session, no tasks, one filtered list
- dedupe-sessions — settled by card-model
- filters — group by status or node, filters narrow
- private-sessions (UI) — subtle reveal control, no trace when hidden
- fleet-status — separate note, problems first, SSH connections, merged plugin grid behind a click
- layout-v3 — sessions-only panel in one column, Rainmeter node widgets on Fleet status, private outline, 60 s auto-hide
- node-telemetry — nodes keep history, page pulls a catch-up only while visible
- header — slim header accepted with the mock
- wireframe — v3.4 accepted ("looks good")
- trilium-shell — tab dedupe, nav behind a button, edge-reveal tree, panel as one web-app note
