# STACK — desktop Chrome for agents

Goal: settle the design for an awm tool that lets an agent on any edged node drive tabs of Tony's own desktop Chrome on capella or lyra. Decisions: `docs/desktop-browser/DECISIONS.md`.

## Current
placement (reopened): extend rlm-browser attached mode

## Waiting on the user
- placement: confirm extending rlm-browser `acquire(mode="attached")`, called with peer=capella|lyra

## Preferences
- 2026-12-02: no Chrome DevTools MCP ("large and bloaty")
- 2026-12-02: no yellow debugging bar, same as the Claude extension
- 2026-12-02: one browser tool with realms, not a second tool: "I want attach to also work with my browsers"

## Stack
- verbs — "operate the tabs in its group freely and easily"
- trust — which sessions may drive Tony's own profile
- session-end — what happens when an agent never releases
- extension-install — how the extension gets into Tony's Chrome and stays current
- devtools-mcp — the workspace `.mcp.json` registers chrome-devtools-mcp on the same Chrome; keep or drop

## Workers
none

## Closed
- approach
- confirm
- placement
- release
- debug-bar
- reach
- name — the tool is `rlm-browser`
