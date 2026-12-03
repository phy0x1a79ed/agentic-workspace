# DECISIONS — desktop Chrome for agents

## Purpose & Contents

This file holds each closed topic of the desktop-browser design discussion, in the order the topics closed. `STACK.md` beside it holds the open state.

## approach — 2026-12-02

Question: how does an agent drive Tony's own desktop Chrome, with its own tab group?

- "chrome dev mcp is large and bloaty". The user story: an agent connects to a named tab, the tab joins a group, the agent opens and drives tabs in that group, "this can be my chrome profile".
- Design: a small Chrome extension of our own in Tony's everyday profile. It drives tabs through `chrome.debugger` and groups them through `chrome.tabGroups`. It dials out to an awm service in WSL on the same node over `ws://127.0.0.1:<port>`. WSL forwards Windows localhost to WSL by default.
- Rejected: `--remote-debugging-port`. Chrome 136+ refuses it on the default profile, and the protocol has no tab groups. Rejected: `claude --chrome`, which does not run in WSL and routes through Anthropic's relay.
- Landed: design only.

## confirm — 2026-12-02

Question: how does the agent confirm it has the right tab?

- "just an ask: \"to confirm, you mean the tab opened to https://claude.ai/code/session_…, correc?\""
- Design: the agent asks in text before it connects. No prompt in Chrome.
- Landed: design only.

## placement — 2026-12-02

Question: where does the tool live?

- "2 components: some service on capella and lyra, which have desktop envs that I open browsers on. Then, agents on any node with ssh edge to these machines … can operate a tab on lyra or capella".
- Design: a plugin that runs on capella and lyra only. Callers on other nodes name the node with `peer=`. The alcor `browser` singleton stays unchanged.
- Landed: design only. Which edges to add is the topic `reach`.

## release — 2026-12-02

Question: what does clean-up do when the agent is done?

- "do nothing".
- Design: release detaches the debugger. The group and all its tabs stay as they are.
- Landed: design only.

## debug-bar — 2026-12-02

Question: can we avoid Chrome's "started debugging this browser" bar?

- "claude chrome extension doesnt have it... want the same."
- Finding: the Claude extension 1.0.109 on capella calls `chrome.debugger.attach({tabId})` and sends `Input.dispatch*` and `Page.captureScreenshot`, the same mechanism as our design.
- Design: use the same mechanism. The first build step attaches to a tab on capella's Chrome 158 and screenshots the Windows desktop to prove no bar shows.
- Landed: design only.

## reach — 2026-12-02

Question: which nodes may call the tool, and which edges does that need?

- "add real edges between capella nd lyra. no new alcor edges. agents on alcor will not be able to us ethis service, that is ok"
- Design: user edges capella → lyra and lyra → capella in the cloud project's `homelab/edges.yml`. mizar keeps its existing edges to both. alcor gets no edge to either and cannot use the tool. The plugin joins capella's and lyra's plugin lists in the cloud inventory.
- Landed: design only.

## name — 2026-12-02

Question: which tool does the user mean by "the browser tool"?

- "right now there is an attach option, among other types of browser realms available. I want attach to also work with my browsers as described"
- Finding: the tool is `rlm-browser`. Its `acquire` takes `mode` `headless`, `rendered` or `attached`. `attached` drives an existing Chrome over a debug port (`RLM_ATTACH_CDP_URL`), allows one attached session at a time, and can forward to the owning node (`AWM_RLM_BROWSER_ATTACH_PEER`). Its service runs only under the `gamebot` profile, which no node sets today.
- Design: extend `rlm-browser` rather than add a tool or change alcor's `browser` singleton. This reopens `placement`.
- Landed: design only.
