# Data visualization interview

**Goal.** Tony hands an agent a table or data product. Through a series of questions the agent works out which figures it should show, then lays them out in the style Tony normally arrives at after several rounds of corrections. Tony calls this a stretch goal.

**Decisions.** `docs/dataviz/DECISIONS.md`, written when the first topic closes.

## Current

`flow`

## Waiting on the user

- `flow`: does the agent question first, or draw candidate figures early and let Tony pick?

## Preferences

- 2026-12-17: interview this, because it needs iteration rather than a spec.

## Stack

- `flow`: what happens between "here is a table" and the first figure
- `form`: how the agent picks bar, stacked bar, scatter, interval, tree and so on
- `style`: the rules Tony keeps correcting toward
  - `style-contexts`: report page versus manuscript figure, where fonts differ
  - `lipidomics`: what made the first page showy and the tree view better
- `code`: shared plotting code or written rules only
- `home`: where it lives. Provisional: awm `core/skills`, not confirmed
- `test`: how to tell it works. Idea: replay past tables and count corrections

## Workers

None.

## Closed

None.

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
