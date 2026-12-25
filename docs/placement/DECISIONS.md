# placement: Decisions

## machine-speed — 2026-12-21

**Question.** Where does a machine's speed come from, so that the market sends heavy jobs to the faster machine?

**Found.** No provider config set `speed`, so capella and lyra both bid at 1.0. The exec-leg bias, learned as log₂(measured ÷ bid), blamed callers' estimate errors on the machine: going into the batch it rated lyra 1.8x faster than capella. Within the batch, CPU time over estimate put lyra about 3.5x slower.

**Tony.** "we cant really estiamte how long a job will take accurately / what we can really only do is estiamte the relative speed of each machine / and speed has different axis like disk, memory, core parallelism, etc"; "should prolly be multi select that just averages between. (careful of wording. something like bottlenecked by rather than depends on so that agents dont jhsut always select eveything)".

**Design.**
- Each provider has a speed profile, relative to mizar, from one benchmark: `core` (one core alone), `parallel` (per-core speed as the machine fills), `memory` (memory bandwidth), `disk` (work-dir reads and writes).
- An offer may name `bottleneck`: one or more of `cpu`, `memory`, `disk`, default `cpu`. The bid's run-time speed is the average of the named axes (geometric mean, since they are ratios). The parameter text says "what the job is bottlenecked by", never "depends on".
- The `parallel` curve applies to every job: the provider prices a job at the per-core speed it would have with its running jobs plus this one.
- The market no longer learns the exec leg as measured ÷ bid per provider. A wrong `est` scales every bid alike, so the ranking holds; `est` only weighs run time against transfers and queues. Stage and return legs keep their learned bias, because they depend on bytes, not on `est`.
- The profile is seeded by one benchmark and then learned from batches (rewritten by `bench`).
- Supersedes the bias part of `legs-accuracy` and the speed part of `scu` (docs/outsource/DECISIONS.md) for the exec leg.

**Landed.** Built on feat/outsource (313c1af2, 5ee8df4d): `speed.rs` in the provider, `bottleneck` on the offer, `slowdown` in the market ledger.

## memory-reserve — 2026-12-22

**Question.** Should a machine count the memory its running jobs asked for when it bids?

**Found.** `mem_mb` is a per-job cap only. The market's `busy` check skips cpus and mem_mb, and the provider's `queue_wait` sums cores alone. lyra (7.7 GB) took six jobs asking 19.8 GB in total.

**Tony.** On "a machine adds up the memory of the jobs it's already running. If a new job won't fit, it still bids, but includes the wait until enough memory frees up": "sensible".

**Design.** A shared-host provider sums the `mem_mb` of the jobs it runs. When a new job does not fit in its memory, it still bids, and the bid's exec leg includes the wait until enough memory frees, priced as the core wait is. No refusal: the job loses to a machine with room, or waits its turn when none has.

**Landed.** Built on feat/outsource (313c1af2): `queue_wait` and `fits` in the provider count cores and memory.

## idle-while-loaded — 2026-12-22

**Question.** Why did capella sit idle 23 min while lyra still ran five jobs, and what should a machine do with an award it has no room for?

**Found.** A provider starts every award at once. Its queue wait is priced (cores on a shared host, `slots` on a cluster), never enforced. lyra won a sixth job with one core free and ran 15+ solver processes on its 16 hybrid threads. Nothing waited, so nothing could move.

**Tony.** "yes... this was why we had slots?"; "I think updates from other providers should be able to rebid opportunistically, if their jobs finish early"; "a job is only considered if: fnishes sooner + can start now".

**Design.**
- A shared-host provider holds each award until the cores and memory it was granted are free, then starts it, oldest first. The wait it bid is now real. On a cluster, Slurm already holds jobs; `slots` stays a pricing figure there.
- When a provider frees capacity, it tells the market (an event, no polling). The market offers it the awards still waiting at other providers, longest first, and it bids on them as on any offer, staging included.
- A waiting job moves only if the new provider can start it now and its bid finishes sooner than the holder's remaining wait plus run. The holder drops the job before it starts. No other margin: a job that starts at once cannot bounce.

**Landed.** Built on feat/outsource (313c1af2, 5ee8df4d): held awards, `room` and `release`. The message order is in `docs/outsource/JOBS.md`.

## bench — 2026-12-22

**Question.** How does each provider get its speed profile, and how does it stay right?

**Tony.** "lets just bench once to seed, then continually learn"; on learning from within-batch comparisons only: "ok".

**Design.**
- Seed: each provider benchmarks once (core alone, all cores, memory copy, work-dir write and read, mizar = 1.0). A cluster benchmarks through one small Slurm job on a typical compute node.
- Learn: when a batch (one caller, posted close together) settles on two or more providers, the market compares each provider's mean log₂(cpu_s ÷ est) with the batch's mean. A caller's estimate bias cancels. Each batch nudges only the axes the batch named in `bottleneck`, a small step per batch. A batch on one provider teaches nothing about speed. Nor does a job at the default `est`, or one that kept less than half a core busy. One batch shows a provider at most one doubling off.
- On the 2026-12-20 batch this rates lyra about 3.5x slower than capella. The old exec bias rated it 1.8x faster.

**Landed.** Built on feat/outsource (313c1af2, 5ee8df4d): `outsource bench`, kept in `speed.json` in the provider's state dir, and `learn_batch` in the market ledger. A batch moves a speed a quarter of the way toward what it showed.

## no-reliability — 2026-12-22

**Question.** Should a provider's record of reporting jobs back count when bids are scored?

**Found.** alcor bid 83 s against lyra's 192 s and lost. On log₂ odds, a long clean record beat a short clean one by more than a doubling of time.

**Tony.** "Reliability should not factor into the bid I think. We estimate the best value that we can".

**Design.** The score is time, utilization and, when an offer weights it, the spread of measured time. The `reliability` axis, its counts and the `safe` preset are gone. An offer that names either is refused with the valid names. A provider that goes down mid-job still has the job posted again, and it may win it again.

**Landed.** Live in release 86f71025 (697f0bc3): `score.rs` in the market, `scoring` in the proto.

## restart-memory — 2026-12-22

**Question.** Should the market remember open jobs across a restart?

**Found.** A rollout restarted the market 10 s after a session posted three jobs. The jobs ran and delivered, but `status` and `cancel` answered `UnknownPromise`, so their caller could not follow them.

**Tony.** "please do".

**Design.**
- The entry writes one file per promise on each phase change, before it tells the provider or the watchers. One file each keeps the cost of a change constant and the damage of a bad file to one promise.
- After a restart, a promise at a provider uses the re-ask that a dropped link already had. An open promise loses its round and gets a new one.
- Rounds wait 30 s after a restart, because a round that opens before the providers register fails with `NoBids` or picks from too few of them. No event says that the last provider is in.
- An ended promise stays for 7 days, as long as its provider keeps it.
- A promise file that a build cannot read stays in place, so the build that wrote it still can.
- A failed save is logged and the award still goes out. A full disk and then a restart can award a job twice. Refusing awards on a full disk would stop the market.

**Also fixed.** A link that dropped failed every promise still in line, and the window of a finished round could close a re-posted one.

**Landed.** Live in release 59946f83 (b336875b, 600ac2ff). The market process was killed with three jobs running. Two settled with their results, and the third stopped on a cancel given before its provider was back.
