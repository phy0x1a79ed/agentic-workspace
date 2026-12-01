# Fleet panel redesign — decisions

## card-model — 2026-11-29

**Question.** Should the board show one card per session instead of one card per task?

**Tony's words.**
> I think the abstraction into tasks added extra complexity that is not really needed. The disjoint list is probably also too complicated. We could just have one list that is filtered.

**Design.**
- Drop the task abstraction. A card is a session. Each session has exactly one card.
- Show one list of sessions. Filters narrow it. Node tiles and the seats table no longer list sessions.
- A seat is a session in that list. Its seat settings (model, effort, Remote Control) sit on its card.
- Key the card on the job, so it survives `/clear` and `resume_other`.

**Landed.** Spec item for the wireframe. The filter set is the open child topic `filters`.

## dedupe-sessions — 2026-11-29

**Question.** How do we stop sessions from appearing in task cards and again in node cards?

**Design.** card-model settles it. The single session list is the only place a session appears. A node tile shows a count of its sessions and a link that filters the list to that node.

**Landed.** Spec item for the wireframe.

## filters — 2026-11-29

**Question.** How should the single session list be organized and filtered?

**Tony's words.**
> every session gets a card, and then the card has information related to like the session. Then there's multiple ways to like organize and filter cards, which would be like per node or by status.

**Design.**
- Every session gets a card, including seats.
- Group the cards by status or by node. Filters narrow either view.
- The card holds the session's own information: needs, plan, todos, approvals, Remote Control link, Retire, and the seat settings when it is a seat.

**Landed.** Wireframe v1.

## private-sessions (UI) — 2026-11-29

**Question.** How does the panel show private sessions?

**Tony's words.**
> This would also let us show and hide private sessions. I think the show and hide private sessions needs to be somewhat subtle ... If the hide private session is too obvious, then that's kind of dumb.

**Design.**
- The panel receives private sessions and hides them by default.
- A low-key control reveals them. Hidden private sessions leave no trace in counts or labels.
- The backend half (the roster holding private sessions for Trilium only) follows the absorbed plan in private-sessions-plan.md. Its T4 restart-blank check stays open.

**Landed.** Wireframe v1 for the control. Backend still open.

## trilium-shell — 2026-11-29

**Question.** Which Trilium changes ride along with the panel?

**Tony's words.**
> If I click on a note twice, it should go to the previous tab rather than opening a new one. Also, I'd like for the main nav bar to be hidden in like maybe a button, and then for the notes tree to also hide until I mouse over, or mouse gets near the left. ... Then the control panel is a single node in here, but functions more like a web app.

**Design.**
- Opening a note that already has a tab focuses that tab.
- The launcher bar folds behind one button.
- The note tree hides and slides in when the mouse nears the left edge.
- The Control panel is one note that behaves as a web app.

**Landed.** Wireframe v1 (simulated shell).

## fleet-status — 2026-11-29

**Question.** Where do per-node details, plugins and services go, and what does that page say?

**Tony's words.**
> maybe a separate tab or even a separate page entirely ... that goes over the per node characteristics, and that's the current plugins and services ... This other page should be like a fleet status page, like how are things looking, health, etc.

On the proposed signals: "live ssh connections. otherwise, thats allgood".

**Design.**
- Fleet status is its own Trilium note. The Control panel keeps compact node tiles that link to it.
- Plugins and services merge into one grid behind "Show all plugins". A cell shows the plugin's service on that node: running, stopped, failed, or library.
- The page leads with a verdict line, then a problems list: a node not reporting, a service failed or enabled but down, disk over 85%, a node on an older release.
- Then one row per node (role, release, uptime, last report, CPU, RAM, GPU, disk, network), the singletons with host and health, and live SSH connections per HPC host and node.

**Landed.** Wireframe v2. Supersedes the open dedupe-services-plugins topic.

## layout-v3 — 2026-11-29

**Question.** How are the two notes laid out?

**Tony's words.**
> I wanted the status cards to be a separate page from the sessions. For the session cards, let's do full width, single column vertical scroll, but with the sections clearly marked. ... So for status, sections are status, and for nodes, sections are nodes. For the per node status cards, I wanted them to be in the style of the desktop widgets on Capella.

> For the private sessions, can you also give them an outline so that they're distinguishable? ... and maybe a 1-minute auto hide on no activity on the page.

**Design.**
- The Control panel holds only sessions: one full-width column, sticky section headers. Sections are the statuses (Needs you, Working, Idle) or the nodes. Ended folds at the end.
- Fleet status holds the node cards. Each node card copies capella's own Rainmeter skins (VRAM, HDD 1, Network DL): a dim title, white USE and blue MEM on one line, a 180×45 graph with a grey usage histogram, a blue memory line and a red temperature line. A disk block adds a 2 px used bar and R/W rates. Network shows down as the histogram and up as the blue line.
- A private card has a dashed violet outline.
- Revealed private sessions hide again after 60 s with no page activity, and when the page loses visibility.

**Landed.** Wireframe v3.

## node-telemetry — 2026-11-29

**Question.** How do node metrics reach the Fleet status page?

**Tony's words.**
> loads locally hold record, but only send update (catchup) over network when the page is visible -> prevents constant input/uipdate

**Design.**
- Each node samples CPU, RAM, temperature, GPU, disks and network locally and keeps the history itself.
- Nothing crosses the network while no one is looking. The page pulls only while it is visible.
- When the page becomes visible, it takes the backlog since its last sample in one catch-up, then follows live.
- Metrics stay out of the alcor roster, so they add no roster writes.
- The node cards sit in one horizontal row and scroll sideways. Their blocks align across cards in a shared grid, in group order CPU, Network, Disks, Accelerators (Tony: "we want common cards first, but still sensible grouped"). A node with fewer disks or GPUs leaves those slots blank.

**Landed.** Wireframe v3.2 simulates it. Build item: the node-side sampler and history, and the page's visible-only pull.

## header and wireframe — 2026-11-29

**Question.** Is the mock, including the slimmed header, the design to build?

**Tony's words.** "looks good, in any case"

**Design.**
- The header holds the title, the live indicator (which doubles as the private-session reveal), a 2FA button that opens an arm-1/2/4 pop-up, and "+ New agent", which opens a node/model/effort pop-up. The search box is gone.
- The Singletons list comes from edges.yml: ten on alcor and three on deneb (relay, trilium, zotero). Fleet status flags a singleton copy that runs off its host.
- Wireframe v3.4 is the reference: https://claude.ai/artifact/4UaCQZj4v18PiffhhH5W1C, file docs/fleet-panel/wireframe.html.

**Landed.** Wireframe v3.4.
