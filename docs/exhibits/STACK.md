# Houston Exhibits

## Purpose & Contents

Track open questions about the information that manuscripts, figures and other products share and how Houston displays them. Record closed topics in `docs/exhibits/DECISIONS.md`.

## Current

**bug-fix** — An agent asks one question, gets approval and completes a simple fix. Tony wants to inspect the original symptoms, diagnosis, plan and implementation even when the agent skips a formal plan.

## Waiting on the user

Should the bug fix read as a continuous document or appear as connected objects on a canvas? The proposed phone view stacks four sections with expandable evidence. Tony asked about Claude Artifacts for UI mocks. No mock exists yet.

## Preferences

- 2026-12-23 — “we should try to capture what information is available and useful without forcing the agent to call explicit tools”
- 2026-12-22 — Work from simple user stories to complex ones before choosing a representation.
- 2026-12-22 — Tony guides the discussion. Ask one short question at a time in chat with a recommendation. Keep the work at design until Tony requests a build.
- 2026-12-22 — Use templates so agents can focus on the work. The template designs belong to dataviz/standard. The surrounding GUI belongs to houston-gui/redesign.

## Stack

- **stories** — “work out what the ideal end state should look like”
  - **bug-fix** — “first can just be a bug fix.”
  - **dex** — “the dex visualizer”. Revisit navigator journal c3a8e5b3-5433-433d-a430-0a9f433a88af for shared selections and dd9fc5fb-c3be-4209-bb1b-7445276ed7d9 for the move to scopeview.
  - **reading** — “pull relavent items near as it is scrolled”
- **representation** — “an abstract information representation”. The prose compiler chose ideas smaller than a sentence and Cyc-style triples. Its bottom-up trial grew too fast. Scopeview traces prose and figure marks to exact rows but leaves open what could generate both products.
- **projection** — “projected into useful products like manuscripts, figures, etc.”
- **interaction** — Include jumps from prose to source rows and from edits to affected products.
- **layout** — “it really changes depending what we are doing”. Explore placement on a free canvas and navigation on a phone.

## Workers

None active.

## Closed

None.
