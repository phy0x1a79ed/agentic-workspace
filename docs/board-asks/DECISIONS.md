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
