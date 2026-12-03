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

## placement — 2026-12-02 (rewritten by the later placement topic)

Question: where does the desktop half live, and how does `browser seat_open` reach it?

- First answer: "2 components: some service on capella and lyra, which have desktop envs that I open browsers on. Then, agents on any node with ssh edge to these machines … can operate a tab on lyra or capella".
- Then: "we cant have a provider pattern? where alcor is a provider?" and, choosing between a relay through alcor (A) and gateway routing (B): "B".
- Design: `browser` stays one tool name. alcor's container Chrome is one provider. capella and lyra each run a desktop provider of the same seat verbs. A call that names a desktop, or a seat id a desktop minted, goes from the caller's own gateway over its edge to that desktop's provider, never through alcor's door. This needs a gateway feature: a singleton's call routed to another node by an argument.
- Reach follows the edges: mizar, capella and lyra. alcor's agents cannot open desktop seats.
- Landed: design only.

## release — 2026-12-02

Question: what does clean-up do when the agent is done?

- "do nothing".
- Design: release detaches the debugger. The group and all its tabs stay as they are.
- Landed: design only.

## debug-bar — 2026-12-02 (rewritten after the T1 probe)

Question: can we avoid Chrome's "started debugging this browser" bar?

- "claude chrome extension doesnt have it... want the same." After the probe: "this is mostly cosmetic, but try to make it not visible however I start chrome on lyra and capella. (task bar at the bottom, clicking on links, etc). if fails, just looks ugly but still works as normal".
- Finding: an unpacked extension's `chrome.debugger.attach` shows the bar on lyra's Chrome 158. Chromium's `debugger_api.cc` hides it only for the `--silent-debugger-extension-api` switch or a policy-installed extension. The Claude extension is a plain Web Store install, so it shows the bar too while attached. A throwaway profile launched with the switch showed no bar while attached.
- Design: the desktop provider adds `--silent-debugger-extension-api` to every Chrome launch path it can write on its node: the taskbar and desktop shortcuts, and per-user `ChromeHTML`/`ChromePDF` open commands that shadow the machine ones. It re-applies them at each start. The flag takes effect at Chrome's next start. Seats stay attached for their whole life. Where the flag is missing, the bar shows and seats still work. The machine start-menu shortcut needs admin and stays as it is.
- Landed: design only.

## reach — 2026-12-02

Question: which nodes may call the tool, and which edges does that need?

- "add real edges between capella nd lyra. no new alcor edges. agents on alcor will not be able to us ethis service, that is ok"
- Design: user edges capella → lyra and lyra → capella in the cloud project's `homelab/edges.yml`. mizar keeps its existing edges to both. alcor gets no edge to either and cannot use the tool. The plugin joins capella's and lyra's plugin lists in the cloud inventory.
- Landed: design only.

## name — 2026-12-02

Question: which tool does the user mean by "the browser tool"?

- "I want attach to also work with my browsers as described", then "waht if you load awm browser?"
- Decided: the awm `browser` singleton on alcor. Its "attach" is `seat_open` ("Attach this session to its own browser window"). Desktop seats join it as a second kind of seat beside alcor's container Chrome.
- Decoy: `rlm-browser` (game realms) also has an `attached` mode whose description says it drives "the desktop browser" over a debug port. A code search for "realm" found it first. It is not the tool the user means. Its service is off on every node (profile `gamebot`).
- Landed: design only. How desktop seats route is the topic `placement`.

## verbs — 2026-12-02

Question: which verbs does an agent use on a desktop seat?

- "sure" to reusing `browser`'s verb names with the snapshot loop added.
- Design: desktop seats answer `browser`'s existing seat verbs (`tab_list`, `tab_open`, `tab_close`, `tab_activate`, `navigate`, `screenshot`, `cdp` with the `page_method_allowed` list, `seat_close`). `seat_open` gains `desktop` and `tab`. A verb lists the desktop's live tabs so the agent can confirm the target. `snapshot`, `click`, `type` and `key` join `browser`, implemented once in `awm-cdp` for both kinds of seat. On a desktop seat, `seat_close` only detaches.
- Landed: design only.

## decoy — 2026-12-02

Question: does `rlm-browser`'s `attached` mode need changing?

- "rlm-browser is superceeded right? and no long in operation? no need to modify dead conde"
- Design: leave `rlm-browser` untouched. It is off on every node and nothing calls it. This file names it as a decoy.
- Landed: design only.

## trust — 2026-12-02

Question: which sessions may open a desktop seat on Tony's own profile?

- "same as productivity. trust is open, even across nodes. cooperative is possible with permission like productivity. untrusted doesnt even know its an option"
- Design: a trusted session opens a desktop seat from any node that reaches the desktop, with no grant. A cooperative session asks once through a `SessionGrants` kind, as `productivity_session` does, and gets `pending` until Tony approves that session. The gateway's level list keeps desktop seats out of an untrusted caller's catalog, so it never sees them.
- Landed: design only.

## session-end — 2026-12-02

Question: what happens to a desktop seat whose agent never closes it?

- "yers" to the proposal.
- Design: the desktop provider takes the same `sessions_live` signal alcor's `browser` uses. A seat whose session is gone detaches like `seat_close`, and its group and tabs stay. A Chrome or provider restart ends every seat, and the next call answers that the seat is gone. Nothing reattaches silently. A tab Tony closes leaves the seat, and closing the whole group ends it.
- Landed: design only.

## extension-install — 2026-12-02

Question: how does the extension get into Tony's Chrome and stay current?

- "sure" to the proposal.
- Design: the desktop provider's install copies the extension into `%LOCALAPPDATA%\awm\chrome-extension` on each desktop, and a deploy refreshes it. Tony loads it unpacked once per machine, with Developer mode on. A fixed manifest `key` pins the extension id, and the provider checks that id on connect. On connect the extension compares its version with the provider's and calls `chrome.runtime.reload()` when they differ. Rejected: an unlisted Chrome Web Store listing, which needs a review per change.
- Landed: design only.

## devtools-mcp — 2026-12-02

Question: does the `chrome-devtools` entry in the awm repo's `.mcp.json` stay?

- "yes, it is basically useless now"
- Finding: it points `--browserUrl` at `http://172.25.176.1:19222`, where nothing listens, and loads into every session as a decoy.
- Design: remove the entry in the change that ships desktop seats. Remove capella's `npm:chrome-devtools-mcp` line from `awm/scripts/node-intent.toml` with it.
- Landed: design only.
