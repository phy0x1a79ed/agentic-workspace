# board-asks — decisions

## links-clickable — 2026-12-03

**Question.** How should a URL in an agent's ask show on the Trilium board?

**User.** "links owrk" — the recommended design is accepted.

**Design.**
- Drawer: each URL in the ask text becomes two buttons, **Open ↗** (new tab) and **Copy**.
- A URL to the agent-browser viewer (`/viewer/vnc.html`) is named **Open agent browser**. It also goes at the top of the drawer, beside "Open in claude.ai".
- Card: a small `link` tag shows that the ask holds a link. The card stays a button and opens the drawer.
- Approval summaries get the same link treatment.

**Landed.** d0058fbd on feat/board-asks (`lib.js` rich(), `board.js`, `common.css`, `board.html`).

## approval-fulfils — 2026-12-05

**Question.** What should an approval be, given that some approvals grant nothing (`browser_signin`, `vault_hold`, `trust_raise`, `invite`)?

**User.** "for the gates, we want the type to be open ended and split only on behaviour not by the task, othewise we will have a growing pile of tasks". "remove invite". "lets drop trust raise". "these look right".

**Design.**
- An approval request has a type named for what approving does. The task is free text plus a payload, so a new task never adds a type.
  - **ask:** approving grants nothing and needs no passkey. Tony does the task himself. The card carries the link (for example the agent-browser viewer), and the agent detects that the task is done. Today's kinds: `browser_signin`, `vault_hold`.
  - **window:** approving signs a time-limited grant. The gate checks type `window`, its node and subject, and the payload it expects, never a task name. Today's kinds: `browser_profile`, `productivity_session`, `browser_desktop_session`, `plugin_commits`, `service_window`.
  - **credential:** approving mints a credential and returns it to the requester. A field names what to mint. Today's kinds: `admin_ssh` (ssh cert), `device_enrol` (enrol token).
- Delete `invite` and `trust_raise`: the kinds, the Python helpers `knowledge_invite` and `trust_raise`, and the unwired raise path in awm-trust (`level_for_start`'s `raise`).

**Landed.** 410d4abf (trust_raise path removed), 64d526ae (types, deletions). Gates put `gate` in the payload; credentials put `mint`. An ask becomes the card's own ask (status `ask`), not an approval row. The requester ends it with `approval_cancel`, and a newer ask supersedes it. Not deployed.

## ask-history — 2026-12-05

**Question.** Where does the history of an agent's asks live, and who sees it?

**User.** "per session, of asks"

**Design.**
- Each session's card record keeps a list of its asks. Each entry holds when the ask was made, its text, and when and how it ended: done, superseded by a newer ask, or session ended.
- An ask is a reason the card shows while it is in "needs you", or an approval request of type `ask`.
- The drawer shows the current ask on top, then an **Earlier asks** list, newest first. Links get the Open and Copy buttons.
- There is no feed across sessions.

**Landed.** 64d526ae. Asks that expire after 24 h, or end because the session went back to working, are recorded as `done`. Not deployed.
