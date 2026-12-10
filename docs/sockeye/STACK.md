# sockeye direct: Discussion stack

**Goal.** Offers posted on mizar, capella and lyra can go to a sockeye provider with no relay, and only gated jobs go there ("not all jobs can go to sockeye").

**Decisions.** `docs/sockeye/DECISIONS.md`.

## Current

`gate` — which jobs may go to sockeye.

## Waiting on the user

- `gate`: the gate's key and value, and where an offer carries it.

## Preferences

- 2026-12-10: Walk the design as a dfs interview before building.

## Stack

- `gate` — "not all jobs can go to sockeye"
- `omit` — "how can we omit providers in an offer?"
- `verify` — gated offer from mizar settles on sockeye; ungated lands on mizar/capella/lyra

## Workers

## Closed

- `path` — cluster provider registers an ingress; holders push through its node's ssh master.
