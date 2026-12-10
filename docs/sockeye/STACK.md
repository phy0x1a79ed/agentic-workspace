# sockeye direct: Discussion stack

**Goal.** General outsource tuning (Tony, 2026-12-10: "can this session go to general tuning for outsourcing?"). Started as: offers posted on mizar, capella and lyra can go to a sockeye provider with no relay, and only gated jobs go there ("not all jobs can go to sockeye").

**Decisions.** `docs/sockeye/DECISIONS.md`.

## Current

`usage-review` — which survey findings to fix in this round.

## Waiting on the user

- `usage-review`: which findings to fix now.

## Preferences

- 2026-12-10: Walk the design as a dfs interview before building.

## Stack

- `usage-review` — "review usage patterns to identify inefficiencies". Survey done 2026-12-10 (logs from Nov 23; almost all test traffic). Ranked: (1) deterministic failures re-awarded to every provider (12 offers x 6 = 72 breaks, e.g. 03bbf02d); (2) docker:// pulls Forbidden (25, = egress-proxy); (3) offers fan out to providers that must decline (no apptainer / no source for input / cpus); (4) log ~50-87% spam from stale ~/.outsource/outsource.toml `outsource provider` links and dropped attach links (lyra 140 drops at ~134 s); (5) failed promises never pruned from state.json, work dirs pile up (altair 147 dirs, capella 2.2 GB, lyra 796 MB); (6) bursts cascade re-rounds; (7) time bids near-tie, waste always 0; (8) no staging/transfer timings, no caller identity.
- `lyra-skew` — factorio's report of uneven distribution to lyra (taken over 2026-12-10). 9 undirected offers from mizar 12:30–12:50 local, all to lyra, capella idle (16c/68 GB, link live). ~30 MB kit input, cpus 1, mem 512, default axes, dest mizar, ~357 s each. Tony: lyra is a laptop, should not win ties against capella. Promise ids in factorio's report (first 21afb484). Suspect: lyra holds the kit after the first stage, so later bids skip the fetch.
- `egress-proxy` — provider image pulls go through HTTPS_PROXY=127.0.0.1:34189, which returns Forbidden for docker.io/quay.io on capella, lyra, altair; .env jobs blocked (Tony's call)
- `omit` — "how can we omit providers in an offer?"
- `verify` — gated offer from mizar settles on sockeye; ungated lands on mizar/capella/lyra

## Workers

## Closed

- `gate` — integer `resources.clearance`; providers 0 home, 1 altair+sockeye, 2 DRAC; shogun drops its provider.

- `path` — cluster provider registers an ingress; holders push through its node's ssh master.
