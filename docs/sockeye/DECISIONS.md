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
