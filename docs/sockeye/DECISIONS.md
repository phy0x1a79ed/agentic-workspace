# sockeye direct: Decisions

## path (2026-12-10)

**Question.** How does mizar send a job to a provider that cannot reach it back, such as altair's sockeye cluster provider?

**Tony.** "this is not the market's issue. the sockeye provider lives on altair and uses the infrastructure there to connect. mizar needs to be able to send stuff somehow, and it is the provider's job to make sure it ends up on sockeye, preferably without first having to do disk writes on altair"

**Design.** A cluster provider registers an ingress: the node it runs on and its ssh host (altair, `sockeye`), with no new config. A holder with a route to the ingress node can push to it, streaming through that node's ssh master with no disk write there: `rsync -e 'ssh altair ssh' <src> sockeye:<dest>`, reversed for results. The market only counts a route to the ingress node as inbound and passes the ingress with the transfer. Quote remote paths for the extra shell layer. The same change opens fir, nibi and trillium to mizar.

**Landed.** Not built yet.

## gate (2026-12-10)

**Question.** How does the market keep jobs off sockeye and the other shared research machines unless the job may use them?

**Tony.** "offers have criteria, we just add an axis there that can disqualify fir, sockeye, nibi, etc. kind of like GPU or other resource requirements"; "academic resource use clearance with my machines at 0 and just integer values going up"; "let's combine 2 and 3. hard to separate."; "lets remove shogun from the list of providers".

**Design.** An offer carries `resources.clearance`, an integer, default 0. A provider's config carries `clearance = N`, default 0. A provider declines an offer whose clearance is below its own ("needs clearance N"). A directed `to` does not bypass it. Levels:

| level | providers | description |
|---|---|---|
| 0 | mizar, capella, lyra, alcor, deneb | Any job, research or not, on Tony's own machines. |
| 1 | altair, sockeye | Research, including chasing ideas, on general research accelerators (lab and UBC). |
| 2 | fir, nibi, trillium | The lab's academic research on DRAC HPCs, allocated or opportunistic. |

The descriptions go in the offer verb's schema and the outsource skill. shogun stops hosting a provider.

**Landed.** Not built yet.

## retry-reliability (2026-12-10)

**Question.** What does the market do when a job fails, and what does reliability measure?

**Tony.** "there shouldnt be retry behaviour at all"; "even though the task failed, all we care about was that it ran. so the correct response should have been to hand the error back as a successful run"; "Reliability is when the provider itself goes down during a job"; "repost and retry. if job completes (even on error) as in we get a message back, then that is the result we hand back"; "staging is separate. if staging failed, the job was never handed over"; "reliability is a metric that is scaled and tuned, not a hard filter for the next round".

**Design.**
- A job is handed over once staging succeeds. Whatever the provider reports when the job ends (any exit code, an image-pull error) is the result. The promise settles with it, and the caller judges it.
- Only a provider that goes down mid-job (no report back) fails the job. The market then re-posts the offer to a fresh round. The provider that died is not excluded. It loses reliability.
- Reliability = jobs reported back ÷ jobs handed over, per provider. It is an axis, not a filter, and it replaces dividing the time bid by a per-contract success rate. Old scores are discarded: on this definition every provider's history is clean (lyra 36/36, capella 76/76, altair 120/120, fir 27/27, nibi 29/29, trillium 16/16, sockeye 10/10).

**Landed.** Not built yet.

## lyra-skew (2026-12-10)

**Question.** Why did factorio's 9 offers all land on lyra while capella sat idle?

**Finding.** Each was first awarded to capella and exited 1 in 6 s: capella's Python 3.10 has no scipy, and the kit has no scipy wheel. The market counted that as capella breaking the promise, excluded it from the next round, and lyra won. Fixed by `retry-reliability`. factorio-local-play was told to add the scipy wheels.

**Landed.** No outsource code. Reported to factorio-local-play.

## scoring (2026-12-10)

**Question.** How does the market score bids so that each offer decides what it cares about?

**Tony.** "we dont want to hard code this, since different offers will care about different things"; "we should have a bunch of agnostic axes that are scaled to behave nicely ... Then whoever makes the offer can define a scoring function, or maybe pick from a few presets, or make presets"; "a provider can also cancel jobs and these would count as failures, unless it was the original offering agent that requested a cancel"; "default to balanced is fine ... can tune later".

**Design.**
- Providers report raw axis values only. Each axis gets a fixed transform onto log₂ units ("doublings"): log₂ for positive unbounded values (time, queue wait, bytes), log₂ odds for 0–1 values (reliability, utilization = 1 − waste). Robust-z, the hard-coded waste weight and the success-rate division of time go.
- Cost = Σ weight × transformed value, lowest wins. An offer gives weights or names a preset.
- Presets live in a shared registry, like the property vocabulary, and anyone can add one. Seed set (time / reliability / utilization): `balanced` 1/1/0.5 (default), `fast` 1/0.5/0, `safe` 1/3/0.5, `frugal` 0.5/1/2.
- Reliability counts (handed over, reported back) persist across restarts, with a prior of 19 in 20. A provider-side cancel counts as a failure. A cancel the offering agent requested does not.

**Landed.** Not built yet.

## fanout (2026-12-10)

**Question.** Should the market send an offer to providers that can only decline it?

**Tony.** "that is a smart optimization, we can take it and fail fast a provider (from sending offer) if not possible to accept"

**Design.** On register, a provider also reports its fixed facts: clearance, cpu and memory caps, and whether it has apptainer. The market leaves out any provider that cannot qualify before it sends the offer. This is where the clearance gate lives, and a directed `to` cannot bypass it. Declines that depend on the job, such as "no source for input", stay with the provider.

**Landed.** Not built yet.

## legs-accuracy (2026-12-10)

**Question.** How does the market time a job, and how are bids still checked against what was measured?

**Tony.** "for HPC, queue waits count as run time ... the job was already handed over to the executor"; "we should record transfer time and realistically, add it to the runtime score. we should keep track of each leg so that we can decompose for inspection later"; "the bids were checked against actual measurements ... it must remain the case"; "that can be another axis: bid accuracy"; "or maybe for each score is better rather than a total"; "so the templates dont change".

**Design.**
- Each job has three legs, timed by whoever does them and kept in the settled promise's `stats`: `stage_s` (inputs in), `exec_s` (handed to the executor until the exit is reported, Slurm queue included) and `return_s` (results out). `wall_s` stays, so `exec_s − wall_s` shows the queue when inspected.
- The time axis is stage + exec + return. A bid states each leg.
- Every axis that a bid states and the market measures (time, reviewed quality axes) keeps a bias and a spread of log₂(measured ÷ bid) per provider (exec also per job type). The market adds the bias to the bid; a scoring function may weight the spread as `<axis>.spread`. Exec learns only from exit-0 runs; stage and return learn from every job. The records persist with the reliability counts.
- The presets do not change. Spread terms have weight 0 unless an offer names them.

**Landed.** Not built yet.

## caller (2026-12-10)

**Question.** Should the market record who posted each offer?

**Tony.** "yes"

**Design.** The entry records the caller (awm session, project and scope, from the gateway's private `_` keys, which are stripped today) on each promise. It shows in the promise record, the award and settle log lines, and `status`. It is for the record only: nothing scores or gates on it.

**Landed.** Not built yet.

## scu (2026-12-10)

**Question.** What does a provider bid run time from, given that time varies with the size of the job?

**Tony.** "nodes should instead estimate compute speed and transfer speed ... maybe the offer should include an expected runtime on a standard compute unit"; "est is just time for 1 core, and we should allow convenience for hours, days, etc. default can be 40 core-mins"; "1 core on mizar"; "for the initial parameters, yes measure. just be careful not to have agent callers measure before an outsourcing call ... explicitly forbid measuring runtimes in the tool desc/docs".

**Design.**
- The offer's `est` is the job's runtime alone on one core of mizar: seconds, or a duration string (`90s`, `40m`, `2h`, `1.5d`). It defaults to `40m`. The offer verb exposes it.
- `resources.cpus` takes a number (exact) or `{min, max}`. The provider grants what it can spare in the range and bids on the grant. It exports `OUTSOURCE_CPUS` and the thread-count variables, and a local provider pins the job to its cores with `taskset`.
- A provider's config states `speed` (per core, mizar = 1.0) and `bandwidth`. Run time = est ÷ (speed × granted cores); transfers = bytes ÷ bandwidth, plus the fixed overheads (queue, transfer setup, image pull). The bias correction refines speed and bandwidth from real jobs.
- The starting `speed` of each provider is benchmarked once, when it is set up. Callers estimate `est` from what they know and never run or time the job first. The offer verb's description and the skill say so in one line.

**Landed.** Not built yet.

## usage-review (2026-12-10)

**Question.** Which inefficiencies from the usage survey do we fix?

**Tony.** "log spam and state pruning, yes"; "lets review all, dont skip. one at a time"; "prune: 7 days is right".

**Design.** Each survey finding went to a topic: repeated failures to `retry-reliability`, fan-out to `fanout`, timings to `legs-accuracy`, caller identity to `caller`, near-tie bids to `scoring` and `scu`, refused pulls to `egress-proxy`. Burst cascades go away with `retry-reliability`. Two fixes stay here:
- Log spam: find what still dials the old `outsource provider` links (mizar's stale `~/.outsource/outsource.toml`), remove it, and find why the lyra attach link drops every ~134 s.
- Pruning: a provider deletes a finished promise (settled or failed) and its work dir 7 days after it ends. Held materials and pulled images stay.

**Landed.** Not built yet.
