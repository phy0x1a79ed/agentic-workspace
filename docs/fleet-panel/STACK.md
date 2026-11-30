# Fleet panel redesign — discussion stack

Goal: agree the core functions of the Control panel (the Trilium board page), then wireframe it as an artifact and iterate before building.
Decisions: docs/fleet-panel/DECISIONS.md

## Current

wireframe

## Waiting on the user

- private-sessions: ship the backend first with T4 dropped? (asked 2026-11-29, unanswered)
- wireframe: Tony's capella screenshot, to tune the widgets
- wireframe: feedback on v3 (https://claude.ai/artifact/4UaCQZj4v18PiffhhH5W1C).

## Preferences

- 2026-11-29: Tony wants the mock now, with basic working interactions; remaining topics get defaults in the mock.
- 2026-11-19: talk core functions first, then a wireframe artifact; iterate on it before making it live.

## Stack

- private-sessions — backend half. Absorbed from the retired trilium-show-private-sessions session (scope awm/board-private-sessions, no code changes). Its unapproved plan is at docs/fleet-panel/private-sessions-plan.md. Tony: "private still needs to work as is currently. just that trillium becomes privy." and "T4 makes me nervous" (the restart-blank readiness check). Open: whether the fix rides this redesign or ships first.
- node-telemetry — "CPU usage, GPU usage if any, disk etc." Reference: capella Rainmeter "Detailed Tech" skins (CPU & RAM + VRAM, Network DL/UL histogram, Disk C: free bar + read/write histogram).
- header — "a search that I never use + a collection of misc functions that dont fit"
- wireframe — artifact of the fleet control panel and Trilium shell. v1 carries default answers for node-telemetry, dedupe-services-plugins and header; Tony iterates on it.

## Workers

- (none)

## Closed

- card-model — one card per session, no tasks, one filtered list
- dedupe-sessions — settled by card-model
- filters — group by status or node, filters narrow
- private-sessions (UI) — subtle reveal control, no trace when hidden
- fleet-status — separate note, problems first, SSH connections, merged plugin grid behind a click
- layout-v3 — sessions-only panel in one column, Rainmeter node widgets on Fleet status, private outline, 60 s auto-hide
- trilium-shell — tab dedupe, nav behind a button, edge-reveal tree, panel as one web-app note
