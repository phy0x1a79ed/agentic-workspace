# outsource: Discussion stack

**Goal.** Tune the outsource compute market so agents doing heavy compute use it. Widened 2026-12-10 to general tuning (Tony: "can this session go to general tuning for outsourcing?"), starting from direct sockeye access for home nodes with a gate on which jobs may go there.

**Decisions.** `docs/outsource/DECISIONS.md`. **Prior design.** awm `feat/dex-poc`, `docs/dex-poc/DECISIONS.md`.

## Current

`egress-proxy` — outsource's manifest has `needs.network = []`, so awm's per-plugin egress proxy refuses every image pull and every job download (docker.io, quay.io Forbidden on capella, lyra, altair). Options put to Tony: (a) list registries in `needs.network`; (b) providers strip the proxy variables for jobs and pulls, recommended; (c) open the plugin fully.

Decided 2026-12-10 and not built (one build round, then release-train, then `verify`): `path`, `gate`, `retry-reliability`, `scoring`, `fanout`, `legs-accuracy`, `caller`, `scu`, `usage-review` (log spam, 7-day pruning). Each is a section in DECISIONS. Docs and tool descriptions written in the build must forbid callers from measuring runtimes, in one line.

Releases so far: 5.1 98c26809 … 5.5 2186af4c (2026-11-23).

## Waiting on the user

- `egress-proxy`: (a), (b) or (c).
- `deneb-entry` (paged 2026-11-23): deneb carries other scopes' drift, and a provider there breaks fleet R79. Drop, do anyway, or defer; recommended drop or defer. Note: `gate` lists deneb at clearance 0.

## Preferences

- 2026-11-22: The real try posts with no `to`: "it should pick the best node, which prolly wont be the slurm ones given the queue delay".
- 2026-11-22: General compute, not workflow-only.
- 2026-11-22: Deploy once, with the rename plus every change decided in the walkthrough.
- 2026-11-22: Offer = materials (paths, some folders) + method (a bash command) + metrics to bid against.
- dex-poc, carried: no persistent outsource process on HPC; fix broken ssh rather than work around it.
- 2026-11-22: Keep `prep` and `import`: "they cover real steps in the user story". After the solver build and the v26 test-trim run, debrief; Tony reviews the lift in the next session.
- 2026-12-10: Walk designs as a dfs interview before building; one topic at a time, review every finding.

## Stack

- `egress-proxy` — see Current.
- `omit` — "how can we omit providers in an offer?" Today only `to` (one provider); the set's `place` filter is not on the verb.
- `verify` — after the build: from mizar a clearance-1 offer settles on sockeye with no copy kept on altair; a clearance-0 offer is declined by sockeye and lands on a home node; capella and lyra still bid; a non-zero exit comes back as the result. Report the offer shape to factorio-local-play (session factorio-local-play, game-bot/feat-fxdiff).
- `t14-left`: nibi run stats; nf-outsource shared compile (entry accepts the transform shape, or a shared crate) and a time field.
- `deploy`: "I just meant to now apply these changes and try it for real". Shipped release dbec46b1 (2026-11-22); nodes migrated to ~/.outsource; capella refreshed by the rollout but not migrated (still ~/.baitan); lyra asleep. Live check passed. First real job (solver build, rust-musl .env, no `to`) got NoBids: only altair has apptainer and it declines "no source for input": providers pull, and no node can reach mizar. Tony chose push-along-edges (b) over authorizing keys. Release 2 = dex-poc merge + push + provider-fit, then rerun the solver build. Leftover: refresh-pins.sh exited 0 on a cargo --locked failure; market gives up redialing a link whose binary is missing during rollout; e2e `far` needs ssh in the build container.
  Release 2 d45d926d (dex-poc merge e2aba1b1, push 7c56bf47, fit 04445929). Real job 1 SETTLED 2026-11-22 20:59: altair won (49 s bid vs capella 169 s; 4 nodes declined on cpus), wall 60 s, cpu 81 s, rss 412 MB, binary back on mizar. First attempt broke: protocol built inside the staged repo (skill now says outputs go in the work dir, ee1c3d94). altair now hosts fir + sockeye ([[cluster]], routes); nibi/trillium need a Duo master. mizar has no cluster masters. Instance size reported 107 MB for one 1.3 MB file (whole target dir?).
  - `topology`: release 4 dfa5a2b9 live (DECISIONS `topology`). Verified 2026-11-23: mizar offer (cpus 8) → altair; altair-entry offer `to: fir` ran on fir node fc30554 and returned. Cloud: feat/outsource merged to cloud dev a8455a5, pushed github; NOT applied and cloud `release` not promoted. Check-mode showed mizar = reorder only; alcor would lose a hand-added `[telemetry] watch` line (not in inventory: fold it in before applying); deneb carries other scopes' unapplied board/relay drift and gets no outsource (station package). altair is outside site.yml (arbutus.yml `--tags altair` is guarded), hand-enabled stays. capella: entry on next awm_config apply when awake, never woken. lyra asleep. Log noise: entries redial capella/deneb/lyra every 60 s.
    - `deneb-entry`: deneb as a provider ("good for long running tasks that require high up time"): home outsource on deneb in plugins.yml, adjust deneb's plugin-set test (host_vars/deneb.yml), apply once deneb's pending drift is settled by its owner.
  - was: `topology` (release 4): see DECISIONS `topology`. Found 2026-11-23: altair has no edge to mizar, so altair agents could not reach the single mizar market.
  - closed `caller-site` (release 3 898fc1a4, superseded in part by `topology`): the plugin takes the caller's node and cwd from its own process (mizar), so altair callers (test-trim) are read on mizar; use the gateway `_caller_*` stamp and probe identity on the caller node. Bundled: status keeps broken-award reasons (NoBids hid "made none of its outputs"); market redials links forever; refresh-pins exit code.
  - closed `push-edges`, `provider-fit` (deneb stays a provider: "good for long running tasks that require high up time"; uptime axis deferred).
- `test-trim-hpc`: told 2026-11-23 via journal post 9d93cb9b in metasmith/engine/test-trim (its Remote Control session is gone); awaits its run and Tony's approval of its plan.
   "can metasmith v26 bug test trim use outsource to run the metasmith tests in parallel on some other, prolly HPC provider". Session metasmith-v26-bugs-test-trim (altair, metasmith/engine/test-trim) is itself asking Tony how Sockeye fits (its recommendation: release tier, no docker; smoke/merge stay local). Coordinated 2026-11-22 (message sent to that session over Remote Control; read not confirmed): plan its HPC lane as outsource offers, wait for deploy, report breakage to awm/outsource. Second real job after deploy: one offer per test shard, metasmith .env container, repo as material, junit back.
- absorbed from dex-poc (session "dex compute" retired 2026-11-22; its STACK/DECISIONS/FINDINGS at docs/dex-poc/ on feat/dex-poc, merged by the push worker):
  - `test-cases`: "Want to try msm job distributed across hpc clusters, not just 1".
  - `arrays` → closed as `slurm-vanilla` 2026-11-23; was: mock submissions show one array per (cpus, mem) profile per cluster, sized by the burst, no cap or throttle; a second profile waits one gate; trillium's whole_node gives each task a whole node. Open question to Tony: which go in before the live HPC test — pack tasks on trillium, submit all profiles per ssh call, cap arrays with a % throttle.
  - `arbutus-spot`: "we can think about offering spot general compute instances on arbutus as well".
  - `backend-hardening`: no timeout on a hung ssh master freezes that cluster's scheduler; ssh dropping right after a good sbatch marks running jobs failed; failed scancel not retried; one extra ssh per finished job and per import for its listing; unused `awm` feature in the plugin.

## Workers

None.

## Closed

- `usage-review` — findings routed to topics; fix log spam; prune finished promises after 7 days.
- `scu` — est = one mizar core's time (default 40m, duration strings); cpus range with a grant; provider speed benchmarked once at setup; callers never measure.
- `caller` — promises record the awm caller (session, project, scope).
- `legs-accuracy` — stage/exec/return legs, time = their sum; per-axis bias and spread against measurements, persisted; presets unchanged.
- `fanout` — providers register fixed facts (clearance, caps, apptainer); the market filters before sending.
- `scoring` (settles `picker-waste`) — log2 / log2-odds axes; offer weights or presets (balanced default, fast, safe, frugal); persisted reliability.
- `retry-reliability` — any reported exit is the result; only a provider that goes down mid-job is re-posted; reliability = reported ÷ handed over.
- `lyra-skew` — capella lacked scipy and the re-round excluded it; fixed by `retry-reliability`.
- `gate` — integer `resources.clearance`: 0 home, 1 altair and sockeye, 2 DRAC; shogun drops its provider.
- `path` (replaces the `t14-left` relay item) — a cluster provider registers an ingress; holders push through its node's ssh master.
- `slurm-vanilla` (from dex-poc `arrays`): 10 s gate, one call does all due, waste axis soft limit.

- `capella-provider`: opportunistic provider when awake.

- `slurm-test-hang`: mock squeue counted zombies as running under the container's non-reaping init; fixed 441b291c.

- `rename`: baitan → outsource, landed 0385a219, deploys with `deploy`; scope now awm/outsource. e2e `far` failure is pre-existing and environmental.
- `tune`: means apply the changes and try for real; folded into `deploy`.
- `discovery`: one AGENTS.md sentence (MCP tools list) + an `outsource` skill; threshold ~10 min or 4 cores; no hook. Written with deploy.
- `ontology`: market-held vocabulary, descriptions, optional allowed values, unknown keys rejected, `property_add`, lowercase values. Build queued after prep worker.
- `node-prep`: closed through its children.
- `globus`: rsync only natively; agents may run Globus themselves; `import` verb registers material already at a provider.
- `remote-fetch`: download = directed compute offer with typed produces; requires by type alone; `source` recipes deferred.
- `prep-verb`: prep verb = directed transfer offer; `to` runs a one-provider round; materials may carry a `type`.
- `call-walkthrough`: closed through its children.
- `resources-model`: fixed size as today; peak memory and CPU use are runtime statistics to gather.
- `offer-shape` (absorbs `cache-default`): transform-shaped, keyless requires/produces, protocol, .env material, stat/commit identity, no props.
- `adoption`: general compute; any heavy agent command is a candidate.
