# STACK — desktop Chrome for agents

Goal: settle the design for an awm tool that lets an agent on any edged node drive tabs of Tony's own desktop Chrome on capella or lyra. Decisions: `docs/desktop-browser/DECISIONS.md`.

## Current
reach

## Waiting on the user
- reach: all four service-only edges (alcor → capella, alcor → lyra, capella ↔ lyra), or only alcor's two?

## Preferences
- 2026-12-02: no Chrome DevTools MCP ("large and bloaty")
- 2026-12-02: no yellow debugging bar, same as the Claude extension

## Stack
- reach — "agents on any node with ssh edge to these machines (lyra, capella, mizar, alcor)"
- verbs — "operate the tabs in its group freely and easily"
- trust — which sessions may drive Tony's own profile
- session-end — what happens when an agent never releases
- extension-install — how the extension gets into Tony's Chrome and stays current
- name — the tool's name (`chrome`?)

## Workers
none

## Closed
- approach
- confirm
- placement
- release
- debug-bar
