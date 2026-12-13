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

**Landed.** 410d4abf (trust_raise path removed), 64d526ae (types, deletions). Gates put `gate` in the payload; credentials put `mint`. An ask becomes the card's own ask (status `ask`), not an approval row. The requester ends it with `approval_cancel`, and a newer ask supersedes it.

## ask-history — 2026-12-05

**Question.** Where does the history of an agent's asks live, and who sees it?

**User.** "per session, of asks"

**Design.**
- Each session's card record keeps a list of its asks. Each entry holds when the ask was made, its text, and when and how it ended: done, superseded by a newer ask, or session ended.
- An ask is a reason the card shows while it is in "needs you", or an approval request of type `ask`.
- The drawer shows the current ask on top, then an **Earlier asks** list, newest first. Links get the Open and Copy buttons.
- There is no feed across sessions.

**Landed.** 64d526ae. cutover-decisions added `expired` and closes an ask when its session ends.

## cutover-decisions — 2026-12-05

**Question.** What remains to decide before cutover: two gaps in how asks end, the build worker's follow-ups, and the cutover itself.

**User.** "1, close with session". "2, yes add expired". The other items were offered with a recommendation and Tony changed none of them.

**Design.**
1. A pending ask closes when its session ends. Its history entry reads `session_ended`.
2. An ask's history gets an `expired` outcome for the 24 h timeout. An ask ended by the agent going back to working stays `done`.
3. Delete the Python `admin_cert` helper (no caller; a comma-joined node is refused).
4. Drop the dead `awm.cch` import from `make_trust_vectors.py` and the check that needs it. Regenerate `trust_vectors.json`.
5. Change the grantlib sample kind from `trust_raise` to `window` with a `gate` payload. Regenerate the shared vectors.
6. Update `docs/redux/fleet.md` and `docs/plugin-redux/ports/awm-trust.md`. Add one paragraph on the three approval types to `ARCHITECTURE.md`. Leave `docs/redux/drafts` and `docs/redux-review` as history.
7. Build 1–6, then run one release train that takes operations, the gateway, the three gate plugins and the Trilium board live together.
8. Old window grants stop verifying at cutover, so their holders are asked again. No migration code.
9. After cutover, check the drawer live in Trilium, journal the work, and close the discussion.

**Landed.** 810f9a5c (items 1–5), b905c3c5 (item 6), release ba0e5f9b rolled out to every node on 2026-12-05 (item 7). The live check passed: an ask with the agent-browser link showed **Open agent browser ↗** and **Copy**, and its cancel listed it under Earlier asks as `done`. The board also gained a Sort toggle (activity or name). Activity is a session's start or its latest ask.
