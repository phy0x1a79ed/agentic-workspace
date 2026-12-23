# Houston Exhibits

## Purpose & Contents

Track open questions about the information that manuscripts, figures and other products share and how Houston displays them. Record closed topics in `docs/exhibits/DECISIONS.md`.

## Current

**bug-fix / collection** — How the information for each step is collected. Tony: “there should be a protocol, and maybe a lot of that already exists now. And then the protocol should probably be sufficient to build the data structure.” Existing pieces: plan file (issues, goals, tasks, acceptance criteria), `investigate` (hypotheses, tests, evidence), questions, todos, commits, `debrief` journal. Tony: “when the agent has made a decision and is ready to do something, it writes it down somewhere … possibly even just like one more at the end of the investigation stage.” A plan doc is a node that opens the plan doc.

## Waiting on the user

- Accept a decision record at the end of investigation, plus the debrief journal, as the bug-fix protocol?

## Preferences

- 2026-12-23 — Mock UI in the Houston mock artifact (https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp). Add a row per exhibit design and branch out as needed. houston-gui/redesign owns the rest of the board.
- 2026-12-23 — “we should try to capture what information is available and useful without forcing the agent to call explicit tools”
- 2026-12-22 — Work from simple user stories to complex ones before choosing a representation.
- 2026-12-22 — Tony guides the discussion. Ask one short question at a time in chat with a recommendation. Keep the work at design until Tony requests a build.
- 2026-12-22 — Use templates so agents can focus on the work. The template designs belong to dataviz/standard. The surrounding GUI belongs to houston-gui/redesign.

## Stack

- **stories** — “work out what the ideal end state should look like”
  - **bug-fix** — “first can just be a bug fix.” Mock: Exhibit row, Bug fix card, a continuous document (symptom, diagnosis, plan, fix) with folded evidence. Canvas card is a placeholder.
    - **collection** — current.
  - **data-analysis** — “how does this adapt to other use cases like data analysis questions?”
  - **manuscript** — “one of the primary cases is writing a manuscript.” Toggle, tap a sentence, a side panel shows its tree of facts, decisions and deductions. A node opens as a figure (dataviz/standard templates), as data that can generate a figure, or as a document. A node can quote one decision from a document such as a DECISIONS.md.
  - **design-doc** — an itemized list of the exhibits to design, as a design doc that is itself an exhibit.
  - **dex** — “the dex visualizer”. Revisit navigator journal c3a8e5b3-5433-433d-a430-0a9f433a88af for shared selections and dd9fc5fb-c3be-4209-bb1b-7445276ed7d9 for the move to scopeview.
  - **reading** — “pull relavent items near as it is scrolled”
- **artifacts** — Exhibits replaces or unifies the artifact feature in one interface: visual pages and documents such as a plan doc.
- **publish-tree** — “a publish tree. which essentially is just like a workspace folder.” Lay the exhibits out in the sessions ring, a circular phylogenetic tree. Tapping an item opens it for inspection.
- **representation** — “an abstract information representation”. The prose compiler chose ideas smaller than a sentence and Cyc-style triples. Its bottom-up trial grew too fast. Scopeview traces prose and figure marks to exact rows but leaves open what could generate both products.
- **projection** — “projected into useful products like manuscripts, figures, etc.”
- **interaction** — Include jumps from prose to source rows and from edits to affected products.
- **layout** — “what is the general layout?” “it really changes depending what we are doing”. Explore placement on a free canvas and navigation on a phone.

## Workers

None active.

## Closed

None.
