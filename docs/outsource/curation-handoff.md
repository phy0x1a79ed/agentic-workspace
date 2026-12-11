# outsource handoff to mcp-tool-curation (2026-12-11)

The awm/outsource walk closed these topics and built none of them. Each is a section in `docs/outsource/DECISIONS.md` on branch `feat/outsource`. Build them in one round with your own `tool-review/outsource` decisions. Merge `dev` into the branch first: `dev` is not an ancestor of `feat/outsource`.

| topic | one line |
|---|---|
| `path` | A cluster provider registers an ingress (its host node and ssh alias). A holder streams to it through that node's ssh master, with no disk write on the host node. This is how mizar inputs reach sockeye, fir, nibi and trillium. |
| `gate` | Integer `resources.clearance` on the offer, default 0, and `clearance` on each provider. 0 = home nodes, 1 = altair and sockeye, 2 = DRAC. shogun stops hosting a provider. |
| `retry-reliability` | No retry on a job that ran: any report back, even a failure, is the result. Reliability = reported back ÷ handed over. |
| `scoring` | Raw axes on log₂ units. The offer gives weights or a preset (`balanced` default, `fast`, `safe`, `frugal`). Reliability is persisted. |
| `fanout` | Providers report fixed facts on register. The market skips providers that cannot qualify. The gate lives here, and `to` cannot bypass it. |
| `legs-accuracy` | Record each leg's time (stage, queue, run, return). Queue and transfer count in the time score. Per-axis bid accuracy. |
| `caller` | Record who made each offer. |
| `scu` | The offer gives an estimate in standard compute units (1 core on mizar, hour/day units accepted, default 40 core-minutes). Tool docs forbid callers from measuring runtimes, in one line. |
| `usage-review` | Cut log spam (stale `outsource.toml` links, attach redials). Prune state and work dirs after 7 days. |
| `egress-proxy` | `network = ["*"]`, your decision. |
| `omit` | A property filter on the offer verb (must have, must not have), applied before fanout. No provider lists. |
| `verify` | Your all-plugin rebuild at clearance 1, plus: clearance 0 stays home, capella and lyra still bid, a non-zero exit comes back as the result. |

Interactions with your decisions: your projected-load ETA feeds the `scoring` time axis. Your one-round-at-a-time batch close goes before the `fanout` pre-filter. Neither changes the decisions above.

When it ships, tell session factorio-local-play the final offer shape (clearance, `scu`, filter, preset).
