# Houston Exhibits

## Purpose & Contents

Track open questions about the information that manuscripts, figures and other products share and how Houston displays them. Record closed topics in `docs/exhibits/DECISIONS.md`.

## Current

None. The next choice is the first real manuscript or figure to link.

## Waiting on the user

- Which real manuscript or figure to link first, and his impression of the linked example (Garden manuscript, in the gallery under Design).
- His word on the chat as speech bubbles, and on the page state demo.
- His impressions of the live base view: a comment on a sentence, an image and a figure, the copy button of the reference site (x0327ad0c), and a comment on a 3D view there.

## Preferences

- 2026-12-23 — Mock UI in the Houston mock artifact (https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp). Add a row per exhibit design and branch out as needed. houston-gui/redesign owns the rest of the board.
- 2026-12-23 — “we should try to capture what information is available and useful without forcing the agent to call explicit tools”
- 2026-12-22 — Work from simple user stories to complex ones before choosing a representation.
- 2026-12-22 — Tony guides the discussion. Ask one short question at a time in chat with a recommendation. On 2026-12-24 he asked for a build plan that covers the whole first version.
- 2026-12-22 — Use templates so agents can focus on the work. The template designs belong to dataviz/standard. The surrounding GUI belongs to houston-gui/redesign.

## Stack

- **stories** — “work out what the ideal end state should look like”
  - **data-analysis** — “how does this adapt to other use cases like data analysis questions?” Deferred with the piping: “We can worry about how they're created and how they connect later.” Proposed: an analysis answer is a small manuscript tree.
  - **evidence** — what a manuscript's facts, decisions and deductions look like. A window now shows one marked paragraph. Open: a view of the whole tree under a sentence, and data that can generate a figure.
  - **design-doc** — an itemized list of the exhibits to design, as a design doc that is itself an exhibit.
  - **dex** — “the dex visualizer”. Revisit navigator journal c3a8e5b3-5433-433d-a430-0a9f433a88af for shared selections and dd9fc5fb-c3be-4209-bb1b-7445276ed7d9 for the move to scopeview.
  - **reading** — “pull relavent items near as it is scrolled”
- **rough-edges** — what the first version left weak:
  - A picture or data file beside a page does not load. `present` tells the agent.
  - A comment on an HTML element has no picture unless the element is a drawing.
- **tree-exhibit** — the circular tree of all exhibits, as an exhibit of its own. Later.
- **artifacts** — Exhibits replaces or unifies the artifact feature in one interface: visual pages and documents such as a plan doc.
- **publish-tree** — “a publish tree. which essentially is just like a workspace folder.” Lay the exhibits out in the sessions ring, a circular phylogenetic tree. Tapping an item opens it for inspection.
- **representation** — “an abstract information representation”. The prose compiler chose ideas smaller than a sentence and Cyc-style triples. Its bottom-up trial grew too fast. Scopeview traces prose and figure marks to exact rows but leaves open what could generate both products.
- **projection** — “projected into useful products like manuscripts, figures, etc.”
- **interaction** — Include jumps from prose to source rows and from edits to affected products.
- **layout** — “what is the general layout?” “it really changes depending what we are doing”. The canvas and its phone view are built (**manuscript**). Open, from bug-fix: whether a fix is one document or a space of linked ones.

## Workers

None active.

## Side work

- 2026-12-24 — Another session extends comments to all of Houston. Coordinate the overlap only: “implementation is out of scope. focus our our objectives”.
- 2026-12-23 — Tony's Houston mock comments on the board, Home and Seats were done here: Reset all, frosted search, Seats changes. With Tony's OK, the Seats/Secretary work went to secretary/design as journal post 3dac90ed-b602-47bb-92d0-17edae1f166e in awm/feat-secretary. That session sat at a modal prompt and could not be messaged live. Mock version 1798081726-0885. houston-gui/redesign has retired with no successor.

## Closed

- **bug-fix** — built from plan, debrief or transcript, by what exists. Layout moved to **layout**.
- **feedback** — a tap captures the spot; the agent can ask for an image patch.
- **gallery** — groups of ordered galleries, two zoom levels, a looping group bar. Replaces **overview**.
- **first-version** — the eight answers that open planning: Tabler icons, shared scope gallery, own session's asks, real previews, everything in one build.
- **present** — a project's files, a mask per scope, links with hidden ids.
- **desk-layout** — the exhibit over the middle and right columns, and the chat in a floating panel.
- **polish** — libraries from two hosts, a warning about what will not load, and files that the browser keeps.
- **live-site** — a plugin's page with its backend as an exhibit, allowed by its own manifest.
- **page-state** — Houston keeps the values of an interactive page, and the agent reads them when it looks. The windows of a space are kept beside them.
- **manuscript** — exhibits name their parts, links lead to a part, and windows open on a canvas around the open exhibit.
