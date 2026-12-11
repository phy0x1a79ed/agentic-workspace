# sockeye direct: Discussion stack

**Goal.** General outsource tuning (Tony, 2026-12-10: "can this session go to general tuning for outsourcing?"). Started as: offers posted on mizar, capella and lyra can go to a sockeye provider with no relay, and only gated jobs go there ("not all jobs can go to sockeye").

**Decisions.** `docs/sockeye/DECISIONS.md`.

## Current

`egress-proxy` — refused image pulls.

## Waiting on the user

- Merge `docs/sockeye/` into the scope's own `docs/outsource/` stack?
- `egress-proxy`: fix or leave.

## Preferences

- 2026-12-10: Walk the design as a dfs interview before building.

## Stack

- `egress-proxy` — provider image pulls go through HTTPS_PROXY=127.0.0.1:34189, which returns Forbidden for docker.io/quay.io on capella, lyra, altair; .env jobs blocked (Tony's call)
- `omit` — "how can we omit providers in an offer?"
- `verify` — gated offer from mizar settles on sockeye; ungated lands on mizar/capella/lyra

## Workers

## Closed

- `usage-review` — findings routed to topics; fix log spam; prune finished promises after 7 days.
- `scu` — est = 1 mizar core time (default 40m, duration strings), cpus range, provider speed benchmarked once at setup; callers never measure.
- `caller` — promises record the awm caller (session, project, scope).
- `legs-accuracy` — stage/exec/return legs, time = their sum; per-axis bias + spread vs measured, persisted; presets unchanged.
- `fanout` — providers register fixed facts (clearance, caps, apptainer); market filters before sending.
- `scoring` — log2 / log2-odds axes, offer weights or presets (balanced default, fast, safe, frugal), persisted reliability.
- `retry-reliability` — any reported exit is the result; only a provider that goes down mid-job is re-posted; reliability = reported ÷ handed over.
- `lyra-skew` — capella lacked scipy, re-round excluded it; fixed by retry-reliability.
- `gate` — integer `resources.clearance`; providers 0 home, 1 altair+sockeye, 2 DRAC; shogun drops its provider.
- `path` — cluster provider registers an ingress; holders push through its node's ssh master.
