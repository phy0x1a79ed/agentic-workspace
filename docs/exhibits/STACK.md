# Houston Exhibits

## Purpose & Contents

Track open questions about the information that manuscripts, figures and other products share and how Houston displays them. Record closed topics in `docs/exhibits/DECISIONS.md`.

## Current

**manuscript**. Tony picked it on 2026-12-24, with figures folded in: “The main thing is now connected exhibits. There are smaller views or maybe an indexed exhibit that the main manuscript one can refernece so that the clicks on sentnces works and the clicks on figures can reference other foigures/tables”. He then set the general form: “soem system for an exhibit to partition itself and index the partitions. THen another exhibit can point to those partiions by its index and that gets displayed somehow”. This replaces the separate evidence index. Proposed: a page marks its parts, awm lists them, a link names one part, and the part opens in a floating window. On the window: “we already have floating windows like the chat, this can become one of those that gets doc'ed. I imagine for manuscript we will ahve margins with room. for figures, im imagining more of an infinite canvas type deal”. An accordion that opens the next exhibit to the right can chain, “but this is awkward for manuscript case”. Then one form for both: “maybe manuscript should be an infinite canvase aswell as a sort of tapestry. then windows can chain to the right. maybe then we can have just a seed exhibit within an exhibit space that can open multiple exhibits”. This replaces the margin and the separate figure canvas. Houston keeps the arrangement of a space, per exhibit. On two windows from one exhibit: “different sentences can open a different figure from the same exhibit, so the exhibit is opened twice”. Proposed: a window belongs to the link that opened it, and names one part. He liked the mock: “This is great.” A window opens on the side its link is nearest to, its line circles the words that opened it, windows stand in the order of their links so that lines do not cross, and a covered window shows a tab.

## Waiting on the user

- When the agent hears of a change he makes in a page: with his next message, at once, or only when it looks.
- His impression of the exhibit space mock (`docs/exhibits/space-mock.html`, in the gallery under Design).
- His word on the chat with no panel: “almost invisible, but somehow still have the text be legible”, as in the game Tera.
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
  - **manuscript** — current. “one of the primary cases is writing a manuscript.” Toggle, tap a sentence, a side panel shows its tree of facts, decisions and deductions. A node opens as a figure (dataviz/standard templates), as data that can generate a figure, or as a document. A node can quote one decision from a document such as a DECISIONS.md.
  - **design-doc** — an itemized list of the exhibits to design, as a design doc that is itself an exhibit.
  - **dex** — “the dex visualizer”. Revisit navigator journal c3a8e5b3-5433-433d-a430-0a9f433a88af for shared selections and dd9fc5fb-c3be-4209-bb1b-7445276ed7d9 for the move to scopeview.
  - **reading** — “pull relavent items near as it is scrolled”
- **page-state** — “exhibits can be interactive, and so there must be some way for a state to be read from the agent … if the agent does something and then I change something within the exhibit or HTML that they built, they should be able to somehow have like an easy to set up stand-up backend”. Proposed: Houston keeps a small state for each exhibit, which the page and the agent both read and write. A page that needs more has a live site. The arrangement of an exhibit space can use the same store.
- **rough-edges** — what the first version left weak:
  - A picture or data file beside a page does not load. `present` tells the agent.
  - A comment on an HTML element has no picture unless the element is a drawing.
- **tree-exhibit** — the circular tree of all exhibits, as an exhibit of its own. Later.
- **artifacts** — Exhibits replaces or unifies the artifact feature in one interface: visual pages and documents such as a plan doc.
- **publish-tree** — “a publish tree. which essentially is just like a workspace folder.” Lay the exhibits out in the sessions ring, a circular phylogenetic tree. Tapping an item opens it for inspection.
- **representation** — “an abstract information representation”. The prose compiler chose ideas smaller than a sentence and Cyc-style triples. Its bottom-up trial grew too fast. Scopeview traces prose and figure marks to exact rows but leaves open what could generate both products.
- **projection** — “projected into useful products like manuscripts, figures, etc.”
- **interaction** — Include jumps from prose to source rows and from edits to affected products.
- **layout** — “what is the general layout?” “it really changes depending what we are doing”. Explore placement on a free canvas and navigation on a phone. From bug-fix: one document or connected objects on a canvas.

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
