# Data visualization interview

**Goal.** Tony hands an agent a table or data product. Through a series of questions the agent works out which figures it should show, then lays them out in the style Tony normally arrives at after several rounds of corrections. Tony calls this a stretch goal.

**Decisions.** `docs/dataviz/DECISIONS.md`. **Findings from past sessions.** `docs/dataviz/FINDINGS.md`.

## Current

`cases`, under `form`

## Waiting on the user

- `cases`: asked 2026-12-23, not answered: is "default chart plus switching conditions" the way to choose within a case, or should the agent offer the viable charts and let Tony pick? Recommendation given: default plus conditions; conditions come from his past choices, the agent asks when no condition fits, and each correction becomes a new condition.
- `form`: which of the 17 candidate templates to keep, merge, cut or add (asked, not answered). Gallery: https://claude.ai/artifact/Tjt87JMnHg6dFh753FegpP (private). Tony commented "pies are good", so packed pies became template 15; its key points are the agent's reading and that comment thread is still open.

## Preferences

- 2026-12-17: interview this, because it needs iteration rather than a spec.

## Stack

- `form`: stage 1, how the agent identifies the visualization
  - Tony, 2026-12-20: no explicit ask condition. The skill is a guide and the agent asks when unsure. The guide is compositional, in the order the agent works: decompose (how many panels), a catalogue of templates (rough layout and key points), implementation style (no grid lines, Arial, palettes, a starter HTML template with a light/dark toggle at the top right, shared axes), then review pointers curated from what he looked at and questioned.
  - Tony, 2026-12-20: a draft of the skill is "too eager" and not one-shottable. First gather the visualization sessions and curate a set of figure templates.
  - `cases`: Tony, 2026-12-23: "differnet charts may satisfy the same case and a case may have multiple different charts that are viable". A case is what the reader should see in the data; cases and charts are many-to-many. Draft cases, with charts from his figures: sizes and spread across groups (totals over distributions, bars with replicates); many items, one number each (ranked bars, row table); what each item is made of (stacked bars, packed pies, row table); how sets overlap (Venn, nested intervals, bars with a shared solid centre); kept or lost at each step (flow, nested intervals); which samples are alike (PCA or UMAP, dendrogram, heatmap); how one measure follows another (scatter with a fit, density with margins, model curve); change over time (shared timeline, density over time). Examples of switching conditions: bars with replicates for few groups and three replicates, violin and box when there are enough points; Venn up to three sets, shared-centre bars when per sample; PCA with a dendrogram, because he trusted the tree over UMAP.
  - `tuning`: how a correction feeds back so the next request needs less specification
- `style`: stage 2, the style template
  - `style-contexts`: report page versus manuscript figure, where fonts differ
  - `lipidomics`: what made the first page showy and the tree view better
- `code`: shared plotting code or written rules only
- `home`: where it lives. Provisional: awm `core/skills`, not confirmed
  - `name`: "use dataviz" collides with the bundled `dataviz` skill
- `test`: how to tell it works. Idea: replay past tables and count corrections
- `exhibits`: widen from charts to templates for every kind of exhibit (manuscript, doc, diagram, figure, image, 3D model, page mock). Relayed by houston-gui/redesign on 2026-12-22; Tony takes the details up himself. Tony: "agents should only use templates", "the agent can focus on the task at hand rather than constantly have to build visualizations". This scope owns each exhibit: which templates, when to use each, its data, how it looks inside. Layout between exhibits belongs to awm/exhibits. Possible later need: report what is in view or selected, and highlight a part on request. Bears on `code`: shared template code over written rules.
- `story-arc`: an outer skill that draws a series of figures as a story. Tony: "later"

## Workers

None.

## Closed

- `flow`: two stages, identify then implement; ask only when stage 1 cannot decide

## Evidence

Tony's corrections come from past sessions, on altair unless noted.

| Work | Artifact | Sessions |
|---|---|---|
| Growth forms for Matt | 7984ba80 | 0c0a9bd4 (mizar) |
| Purify Spirulina | 1d17deb3 | ce9c34c4, b5b34fcb (mizar) |
| Fosmid sequencing | 4c860984, c4c72ec2 | 612dde20, c1feeb7c, e560ed0e, df595d21 |
| SCADC lipidomics | 2a63b769, then d88de960 | 1d539bb3, 7e6110da, 34ffb80a, 0d32d21a, then 8a134afb |
| Metasmith manuscript | 779a5f92, 04afbe46, 6a6246e5, 46fa433f | 3533eea2, 0d033019, 1a344a9d, 2192322f, 78d95cd5 |
| Mining literature | 6412a688, b298de67 | f9170b56, 2a1d6d82, 78e7abd1 |

Older sessions are gzipped under `~/.claude/projects-archive` on altair.

On 2026-10-04 Tony called 779a5f92 "a finished figure" that "should set the basis for theme".
