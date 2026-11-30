# Fleet panel redesign — discussion stack

Goal: agree the core functions of the Control panel (the Trilium board page), then wireframe it as an artifact and iterate before building.
Decisions: docs/fleet-panel/DECISIONS.md

## Current

build (plan approved 2026-11-29; docs/fleet-panel/PLAN.md; todo list mirrors T1-T22)

## Waiting on the user


## Preferences

- 2026-11-29: Tony wants the mock now, with basic working interactions; remaining topics get defaults in the mock.
- 2026-11-19: talk core functions first, then a wireframe artifact; iterate on it before making it live.

## Stack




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
- private-sessions backend — ships first on its own train (PLAN T2-T3), T4 dropped
- stray-singletons — PLAN T9
- build-plan — PLAN.md approved
- trilium-shell — tab dedupe, nav behind a button, edge-reveal tree, panel as one web-app note
