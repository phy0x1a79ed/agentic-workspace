# Houston Exhibits

## Purpose & Contents

Track open questions about the information that manuscripts, figures and other products share and how Houston displays them. Record closed topics in `docs/exhibits/DECISIONS.md`.

## Current

**present** — “just design how I want the system to work now … the agent wants to present additional exhibits beyond just the linear chat.” Exhibits are “anything but they are like things”: questions, documents worked on together, approval requests, images, HTML pages, figures. The agent can pull something from another scope or project: “more like file system based, and it's like it works through a link in the background … here, look at this, for anything arbitrary.” Tony gives feedback on the thing itself: a click opens a comment box, the comment posts into the chat, with telemetry of what he clicked and the text a little before and after. Settled: to present, the agent names a file path in any scope or project plus a title; Houston picks the viewer by file type and keeps the link live (Tony: “Yes, that's sensible”). Settled: awm keeps a virtual exhibit tree, not real paths and no temp folder of links. One exhibits tool: present (source in any scope, place in the tree, title), list, move; a move never touches the source, an edit to the source updates the exhibit (Tony: “Yeah, that's sensible to me”). Verbs: present, ls, find, mv, grep (over the sources' text, answers by place), rm (off the tree, never the file). Tony: “Yeah, looks good.” Tree owner: “the tree should be a project level data structure. And scopes kind of just mask that. Additionally, nodes within that tree may be the same thing across projects. And so like a true render would then be, I guess, a DAG.” Within a project the tree is a strict tree: “within a project, you can't add the same thing twice. You can only move it … a scope within a project is really like a version of the project, because the way the Git branches work.” The DAG forms only across projects. Settled: each project's tree is a tracked file in its repo that awm writes through the exhibits tool; a scope's branch holds its version, a merge carries it, a cross-project share is a `project:place` reference (Tony: “That makes a lot of sense. Let's do that.”). Each scope carries a mask: a new scope starts blank, “nothing gets through the mask until the agent explicitly exposes something”, the agent can also hide, and “the mask should be discarded when the scope is merged in.” Settled: verbs expose and hide; present also exposes in the current scope; the mask lives in awm's scope record, outside git (Tony: “Makes sense.”). Questions and approvals stay out of the tree: “create like a custom view for them, like a chat view. Or notifications … they don't clutter out the tree, but they're kind of reachable in the same space.” Correction: “they do belong in the tree, but they're just grouped into a single node … the tree is kind of the tabs and exhibits.” No second view. References: a markdown-style link to an exhibit, like a GitHub issue reference. Each exhibit has an internal ID the agent never sees; awm parses a link into the ID on send, and Houston shows the latest name, so a rename carries into the question “implicitly”. Link syntax `[text](x:place)` accepted for agent text in Houston, with care: “everywhere is a pretty encompassing change with unknown edge cases.” Start with questions and approvals. Check before widening: links in code blocks, links to a removed exhibit, files on disk that cannot hold a hidden ID. Overview: “some form of tree. Maybe that grows out circularly. And clicking them one kind of full screens that artifact.” Desktop: the exhibit is the main page, the chat narrows to a side column “like Twitch chat”, and a floating message button at the bottom right opens a text box.

## Waiting on the user

- Batch of questions before planning, asked in chat 2026-12-24. Tony: “Is this enough to start planning?”

## Preferences

- 2026-12-23 — Mock UI in the Houston mock artifact (https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp). Add a row per exhibit design and branch out as needed. houston-gui/redesign owns the rest of the board.
- 2026-12-23 — “we should try to capture what information is available and useful without forcing the agent to call explicit tools”
- 2026-12-22 — Work from simple user stories to complex ones before choosing a representation.
- 2026-12-22 — Tony guides the discussion. Ask one short question at a time in chat with a recommendation. Keep the work at design until Tony requests a build.
- 2026-12-22 — Use templates so agents can focus on the work. The template designs belong to dataviz/standard. The surrounding GUI belongs to houston-gui/redesign.

## Stack

- **present** — current.
  - **cross-scope** — current. Pull from another scope or project through a link. Recheck the tree verbs (ls, find, mv) against groups of ordered items (**gallery**).
  - **icons** — “the library of icons. And maybe like a semantic search through that library.”
  - **live** — settled: an exhibit from another scope follows the live file (“I'd like to go for live”).
  - **desk-layout** — exhibit as the main page, Twitch-style chat, floating message button.
- **stories** — “work out what the ideal end state should look like”
  - **data-analysis** — “how does this adapt to other use cases like data analysis questions?” Deferred with the piping: “We can worry about how they're created and how they connect later.” Proposed: an analysis answer is a small manuscript tree.
  - **manuscript** — “one of the primary cases is writing a manuscript.” Toggle, tap a sentence, a side panel shows its tree of facts, decisions and deductions. A node opens as a figure (dataviz/standard templates), as data that can generate a figure, or as a document. A node can quote one decision from a document such as a DECISIONS.md.
  - **design-doc** — an itemized list of the exhibits to design, as a design doc that is itself an exhibit.
  - **dex** — “the dex visualizer”. Revisit navigator journal c3a8e5b3-5433-433d-a430-0a9f433a88af for shared selections and dd9fc5fb-c3be-4209-bb1b-7445276ed7d9 for the move to scopeview.
  - **reading** — “pull relavent items near as it is scrolled”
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

- 2026-12-23 — Tony's Houston mock comments on the board, Home and Seats were done here: Reset all, frosted search, Seats changes. With Tony's OK, the Seats/Secretary work went to secretary/design as journal post 3dac90ed-b602-47bb-92d0-17edae1f166e in awm/feat-secretary. That session sat at a modal prompt and could not be messaged live. Mock version 1798081726-0885. houston-gui/redesign has retired with no successor.

## Closed

- **bug-fix** — built from plan, debrief or transcript, by what exists. Layout moved to **layout**.
- **feedback** — a tap captures the spot; the agent can ask for an image patch.
- **gallery** — groups of ordered galleries, two zoom levels, a looping group bar. Replaces **overview**.
