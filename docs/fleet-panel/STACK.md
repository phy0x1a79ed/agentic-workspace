# Fleet panel redesign — discussion stack

Goal: agree the core functions of the Control panel (the Trilium board page), then wireframe it as an artifact and iterate before building.
Decisions: docs/fleet-panel/DECISIONS.md

## Current

filters

## Waiting on the user

- filters: which filters the session list needs, and the default view.

## Preferences

- 2026-11-19: talk core functions first, then a wireframe artifact; iterate on it before making it live.

## Stack

- filters — child of card-model: "one list that is filtered"
- private-sessions — absorbed from the retired trilium-show-private-sessions session (scope awm/board-private-sessions, no code changes). Its unapproved plan is at docs/fleet-panel/private-sessions-plan.md. Tony: "private still needs to work as is currently. just that trillium becomes privy." and "T4 makes me nervous" (the restart-blank readiness check). Open: whether the fix rides this redesign or ships first.
- node-telemetry — "CPU usage, GPU usage if any, disk etc." Reference: capella Rainmeter "Detailed Tech" skins (CPU & RAM + VRAM, Network DL/UL histogram, Disk C: free bar + read/write histogram).
- dedupe-services-plugins — "redundancy between services and plugins"
- header — "a search that I never use + a collection of misc functions that dont fit"
- wireframe — artifact of the fleet control panel

## Workers

- (none)

## Closed

- card-model — one card per session, no tasks, one filtered list
- dedupe-sessions — settled by card-model
