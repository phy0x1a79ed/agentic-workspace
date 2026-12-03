# STACK — desktop Chrome for agents

Goal: settle the design for an awm tool that lets an agent on any edged node drive tabs of Tony's own desktop Chrome on capella or lyra. Decisions: `docs/desktop-browser/DECISIONS.md`.

## Current
none — the discussion is closed; the build plan comes next

## Waiting on the user
none

## Preferences
- 2026-12-02: leave rlm-browser off on capella ("do not enable on capella")
- 2026-12-02: no Chrome DevTools MCP ("large and bloaty")
- 2026-12-02: no yellow debugging bar, same as the Claude extension
- 2026-12-02: one browser tool, not a second tool: "I want attach to also work with my browsers"

## Stack
empty

## Workers
none

## Closed
- approach
- confirm
- release
- debug-bar
- reach
- name — the tool is awm `browser`; `seat_open` is "attach"
- placement — B: the caller's gateway routes desktop seats to a provider on capella or lyra
- verbs — browser's own verb names plus snapshot/click/type/key in awm-cdp
- decoy — rlm-browser is dead code; leave it untouched
- trust — trusted open from any node; cooperative by approved grant; untrusted never sees it
- session-end — a gone session detaches like seat_close; restarts end the seat
- extension-install — unpacked from an awm-synced Windows folder; self-reloads on version mismatch
- devtools-mcp — remove the chrome-devtools entry from .mcp.json with the desktop-seat change
