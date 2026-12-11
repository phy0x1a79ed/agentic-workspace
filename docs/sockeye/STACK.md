# sockeye direct: Discussion stack

**Goal.** General outsource tuning (Tony, 2026-12-10: "can this session go to general tuning for outsourcing?"). Started as: offers posted on mizar, capella and lyra can go to a sockeye provider with no relay, and only gated jobs go there ("not all jobs can go to sockeye").

**Decisions.** `docs/sockeye/DECISIONS.md`.

## Current

`usage-review` — remaining findings, one at a time: transfer/staging timings, caller identity, log spam (agreed), state pruning (agreed; retention open).

## Waiting on the user

- `usage-review`: log spam and state pruning details (retention).

## Preferences

- 2026-12-10: Walk the design as a dfs interview before building.

## Stack

- `usage-review` — "review usage patterns to identify inefficiencies". Survey done 2026-12-10 (logs from Nov 23; almost all test traffic). Ranked: (1) deterministic failures re-awarded to every provider (12 offers x 6 = 72 breaks, e.g. 03bbf02d); (2) docker:// pulls Forbidden (25, = egress-proxy); (3) offers fan out to providers that must decline (no apptainer / no source for input / cpus); (4) log ~50-87% spam from stale ~/.outsource/outsource.toml `outsource provider` links and dropped attach links (lyra 140 drops at ~134 s); (5) failed promises never pruned from state.json, work dirs pile up (altair 147 dirs, capella 2.2 GB, lyra 796 MB); (6) bursts cascade re-rounds; (7) time bids near-tie, waste always 0; (8) no staging/transfer timings, no caller identity.
- `egress-proxy` — provider image pulls go through HTTPS_PROXY=127.0.0.1:34189, which returns Forbidden for docker.io/quay.io on capella, lyra, altair; .env jobs blocked (Tony's call)
- `omit` — "how can we omit providers in an offer?"
- `verify` — gated offer from mizar settles on sockeye; ungated lands on mizar/capella/lyra

## Workers

## Closed

- `scu` — est = 1 mizar core time (default 40m, duration strings), cpus range, provider speed benchmarked once at setup; callers never measure.

- `caller` — promises record the awm caller (session, project, scope).

- `legs-accuracy` — stage/exec/return legs, time = their sum; per-axis bias + spread vs measured, persisted; presets unchanged.

- `fanout` — providers register fixed facts (clearance, caps, apptainer); market filters before sending.

- `scoring` — log2 / log2-odds axes, offer weights or presets (balanced default, fast, safe, frugal), persisted reliability.

- `retry-reliability` — any reported exit is the result; only a provider that goes down mid-job is re-posted; reliability = reported ÷ handed over.
- `lyra-skew` — capella lacked scipy, re-round excluded it; fixed by retry-reliability.

- `gate` — integer `resources.clearance`; providers 0 home, 1 altair+sockeye, 2 DRAC; shogun drops its provider.

- `path` — cluster provider registers an ingress; holders push through its node's ssh master.
