# outsource: Decisions

One section per closed topic, in closing order.

## adoption (2026-11-22)

**Question.** Which work should go through baitan by default: any heavy agent command, only Nextflow/metasmith workflows, or both?

**Survey.** No agent has ever posted an offer (one test promise, 2026-11-12). Causes: no doc or skill names baitan; a hand-built offer with no example; nf-baitan unmerged. Altair metasmith sessions run ad-hoc R, Python and Apptainer work.

**User's words.** "I want this to be just general compute if possible."

**Decided.** baitan is general compute: any heavy command an agent runs is a candidate. The concrete call shape, how its dependencies move, and how cold nodes get prepared are the child topics `call-walkthrough` and `node-prep`.

**Landed.** This file.

## offer-shape (2026-11-22)

Child of `call-walkthrough`; absorbs `cache-default`.

**Question.** What does an agent's call look like, how do its dependencies move, and how is it identified without content hashing?

**User's words.** "an offer consists of \"materials\" (list of paths, some can be folders) and a \"method\" (a bash command)." "we still want to just model it off of Metasmith, but they stay distinct tools." "The environment should be just another material." "keyless actually works well." "We should get rid of props though." "we can just look for a .git folder and just track the ... commit hash ... we just accept the risk for normal folders." On a dirty repo: "a warning is fine. so we can false hit on a prior cache if changed files not comitted. This is acceptable... need to try for real".

**Decided.**
- The public offer is shaped like a metasmith transform declaration, but outsource and metasmith stay distinct tools, with no data-type registry:
  - `requires`: a keyless list of paths (files or folders) on the caller's node. Each lands in the work dir under its base name.
  - `produces`: a keyless list of paths in the work dir, copied back to the caller's node. No named output slots.
  - `protocol`: one bash command, run in the work dir.
  - `metrics`: what bids are scored on, default `[time]`.
  - `resources`: open, see `resources-model`.
- The environment is a material: a metasmith-style `.env` file (`container: docker://…`). The provider materialises it once, caches it under the file's id, and runs the protocol inside it.
- No props, at job or material level. Revised by `prep-verb`: a material may carry an optional `type`.
- Identity follows metasmith, never content: a file is `{path, mtime, origin}`; a plain folder uses its top-level stat and accepts the risk of a nested edit; a folder holding `.git` is its commit hash. A dirty repo keeps its commit-hash id and returns a warning; a false hit on uncommitted changes is accepted. Agent instructions ask for each repo as its own material. DVC pins need no rule.
- A result's id hashes the protocol and the material ids.
- Dependencies move as today: the winning provider rsyncs each material it lacks and prices the move into its bid; the plugin compiles the offer into the existing `task` plus `place` steps.

**Consequence.** Without props, one reference database at different paths on two providers has two ids. Prepping references on nodes moves to `node-prep`.

**Landed.** Build worker (see STACK).

## resources-model (2026-11-22)

Child of `call-walkthrough`, which closes with it.

**Question.** How should a job declare CPUs and memory, given that memory may grow with cores and not every job speeds up with more cores?

**User's words.** "I feel like the memory and the memory per CPU are runtime statistics. Those should be gathered to inform future choices, but I think fixed size today actually is the best outcome."

**Decided.**
- Keep `resources {cpus, mem_mb}` as a fixed size, as today. The provider meets it or declines.
- Peak memory and CPU use are runtime statistics. Each settle records them, for future choices. Learning from them stays deferred.

**Landed.** Stats recording goes with the deploy build.

## naming (2026-11-22)

The scope moved from `awm/baitan-tune` to `awm/outsource` (branch `feat/outsource`); these docs moved from `docs/baitan-tune` to `docs/outsource`. The session is `outsource-tune`.

## prep-verb (2026-11-22)

Child of `node-prep`.

**Question.** How do other nodes get prepared, so bids do not stay on the one provider that already holds the data (the greedy optimum)?

**User's words.** "I thought we could have prep be a biddable job itself." "we should have offers that ... can be explicitly given to a specific provider, and then a prep would just do the data transfer version of that offer. We don't want count. For the requires version, I think we want to use the type system so that different agent sessions would not duplicate the transfer or something like uniref50." "typed materials and to makes sense".

**Decided.**
- Prep is posted explicitly by the caller (an agent before a batch). The market does not prep on its own yet.
- Any offer may name `to: <provider>`. A directed offer still runs a one-provider bid round: the provider bids an ETA or declines with a reason.
- `prep {requires, to}` is the data-transfer form of a directed offer: no protocol, the provider stages the materials and pulls any `.env` image. No `count`.
- A material may carry a `type`, a property set that replaces its stat or commit identity, e.g. `{path, type: {db=uniref50, release=2024_01}}`. Every copy of it, on any provider and at any path, has one id, so a holder bids "done" and an in-flight transfer bids "done at T"; two sessions never move it twice. This revises `offer-shape`'s "no props" at the material level only.

**Landed.** Pending build, with `remote-fetch` and `globus`.

## remote-fetch (2026-11-22)

Child of `node-prep`.

**Question.** How does an offer download a typed material (uniref50) at the provider instead of moving it from the caller?

**User's words.** "a works. we need some controlled ontology for types or rather properties"

**Decided.**
- A download is an ordinary directed compute offer whose output is typed: `produces: [{path, type: {...}}]`, `to: <provider>`. The provider then holds that type.
- `requires` may name a material by `type` alone, with no path. The market fills its location from its holder records (the settles it already keeps for `dispose`).
- A material carrying its own `source` recipe, so bidders choose between copying from a holder and running the recipe, is deferred until real runs compare downloads with copies.
- Property names and values need a controlled vocabulary: topic `ontology`.

**Landed.** Pending build, with `prep-verb` and `globus`.

## globus (2026-11-22)

Child of `node-prep`, which closes with it.

**Question.** How does Globus fit in as a transfer method between clusters?

**User's words.** "Let's just not worry about Globus, but make it possible where agents can run Globus by themselves as an alternative. Then we can have outsourcing just use rsync by default. Well, I guess with no alternative. At least natively supported." On how an agent registers its own transfer: "a separate import verb, because prep is like do, whereas import is more like check."

**Decided.**
- outsource moves data with rsync only. Globus is not natively supported; agents may run it themselves.
- A new `import {to, materials: [{path, type?}]}` verb registers material that already sits at a provider. It goes straight to that provider, with no bid round (like `dispose`). The provider checks each path exists, records it under its type (or its stat or commit identity), and returns the ids; a missing path is an error. It reuses the provider's existing index-YAML importer. `prep` does; `import` checks.

**Landed.** Pending build, with `prep-verb` and `remote-fetch`.

## ontology (2026-11-22)

**Question.** Where does the controlled vocabulary for material properties live, and how strict is it?

**User's words.** "we need some controlled ontology for types or rather properties" / "a"

**Decided.**
- The market holds the vocabulary: each property key has a description and an optional list of allowed values.
- An offer, prep or import with an unknown key, or a value outside a key's list, is rejected; the error names the closest known keys.
- `property_add(name, description, values?)` adds a key at runtime. The vocabulary is outsource's own (standalone of awm), modelled on awm's shared journal-tag vocabulary.
- Values are case-folded to lowercase before identity.

**Landed.** Build after the prep worker (both touch outsource-proto and the market).

## discovery (2026-11-22)

**Question.** What tells agents to use outsource, and when?

**User's words.** "brief section, maybe 1 sentence in workspace.md? where the other awm protocols live? + an outsource skill / not c"

**Decided.**
- One sentence in the workspace `AGENTS.md`, in the MCP tools list of tools that change how you work: use `outsource` for heavy compute (over about 10 minutes or 4 cores) and load the `outsource` skill.
- An `outsource` skill holds the how: absolute paths, each repo as its own material, the `.env` material, typed materials and the vocabulary, `prep` before a batch, `import` after a self-run transfer, `to`, and worked examples.
- No hook.
- Superseded on mizar by `default` (2026-12-25).

**Landed.** Written at the end, with the deploy, once the verbs settle. The skill must reach every node agents run on (altair included).

## topology — 2026-11-23

**Question.** Where do the market and the providers live, so that an agent on any node can outsource work?

**User's words.** "it is really 1 market, and each node has an entry and supports/runs its own providers. the edges dictate which nodes can offer to which providers"

**Design.**
- Every agent host runs the outsource service. The service is that node's entry to the one market and the host of that node's providers: its own provider, plus any Slurm cluster providers it fronts (altair: fir, sockeye).
- Each node runs one provider process that owns its state. Every entry that reaches the node attaches to it over a socket. Entries never spawn providers.
- An agent posts at its own node's entry. The entry offers to the providers of its own node and of every node its awm edges reach. Data moves along those same edges.
- Shared market state is the same at every entry. Holdings and caches live at the providers. The vocabulary syncs through the providers by union.
- Replaces the single mizar market that started providers over ssh (dex-poc).

**Landed.** Release 4 dfa5a2b9, live 2026-11-23. An altair-entry offer ran on fir and returned. Placement: outsource joined the `core` package in cloud `homelab/inventory/group_vars/all/plugins.yml` (cloud dev a8455a5). The entry's reach comes from the user edges in `edges.yml`. A call with `peer=<node>` reads its paths on that node.

## capella-provider — 2026-11-23

**Question.** Should capella stay a provider when it is awake?

**User's words.** "capella is an opportunistic provider, yes"

**Design.** capella runs an entry and a provider like any agent host. It bids only while it is awake. Nothing wakes it for a job. It gets the service from the `core` package the next time its awm config is applied.

**Landed.** No code. Cloud dev a8455a5 places it.

## slurm-vanilla — 2026-11-23

**Question.** How should the Slurm provider batch and pace its cluster calls, and treat whole-node clusters (dex-poc `arrays`)?

**User's words.** "I think a provider that optimizes against slurm should be pretty vanilla. Nothing fancy here." "lets go to 10s delay for ssh calls per cluster -> should still aim to be much lower, ie when recieving 1000s of jobs, do not submit 1 at a time" "5 should be a soft limit -> it misses bids on efficiency rather than straight reject. use the market system"

**Design.**
- At most one ssh call per cluster per 10 s (was 60 s). metasmith's Slurm preset polls every 10 s and submits at 1 per 5 s.
- Each call does everything due: cancels, one `sbatch` array per (cpus, mem, walltime) group, the queue and exit-file listing, and `sshare` when stale. A failed `sbatch` fails only its own jobs, with Slurm's error text.
- No throttle of our own. Slurm's limits apply, and the queue-wait bid grows with our own pending jobs.
- Walltime is about 2× the job's estimate, capped at the cluster setting.
- Whole-node clusters stay open to every job. Each bid carries a `waste` axis (share of allocated cores left idle), and the default axes score it, so waste loses bids instead of being refused. Packing is out.

**Landed.** Release 5.1 98c26809 (2026-11-23). T14 (releases 5.3 8fa50dde, 5.4 64f6f4ec) added: a Slurm task writes `<workdir>/log` like a local one, a task's image is pulled on the login node before the job (trillium's compute nodes cannot reach a registry), and a directed round waits up to 300 s for its provider. Live: trillium, nibi, fir and sockeye served one Nextflow run together.

## waste-axis — 2026-11-23

**Question.** How does the market keep small jobs off whole-node clusters without refusing them?

**User's words.** "5 should be a soft limit -> it misses bids on efficiency rather than straight reject. use the market system"

**Design.**
- Every bid carries `waste` = 1 − requested cpus ÷ allocated cpus. It is 0 for a provider that allocates what was asked. A cluster with `whole_node = true` allocates `node_cpus`.
- The default axes are `time` (weight 1) and `waste` (weight 0.5, lower is better). An offer that names its own `metrics` keeps them.
- Superseded by `scoring` (2026-12-10): robust-z and the fixed waste weight go; utilization is an axis that each offer weights.

**Landed.** Release 5.1 98c26809. In T11, trillium bid waste 0.99 on 2-cpu shards and lost to altair.

## nextflow-executor — 2026-11-23

**Question.** Can one Nextflow workflow run its tasks across several HPCs and altair at once through the market?

**User's words.** "Can we also POC an outsource executor for nextflow? -> to prove that nextflow can use the market system and be served by multiple HPCs + dedicate compute nodes like altair simulatneously for a single workflow?"

**Design.**
- The `nf-outsource` plugin lives in metasmith (`feat/engine/outsource-executor`, ported from nf-baitan). It sets `process.executor = 'outsource'` and talks to the node's entry through `outsource connect`.
- Each task becomes one offer. Its inputs go as materials, and its outputs come back into the task work dir, so no shared filesystem is needed.
- `ext.outsource = [to: <provider>]`, or a closure over the task, steers a process. With no hint the market picks.
- The plugin builds the offer set itself, because the entry accepts only `{set}`. That copy of the client compile can drift silently (stacked).

**Landed.** metasmith ba2190aa, d513332e (unpushed). T12 on release 5.4: unhinted, 20 tasks spread over altair, nibi and fir in 1 min 2 s. Hinted over five providers, 4 tasks each on altair, fir, nibi, sockeye and trillium in about 1 min.

## path (2026-12-10)

**Question.** How does mizar send a job to a provider that cannot reach it back, such as altair's sockeye cluster provider?

**Tony.** "this is not the market's issue. the sockeye provider lives on altair and uses the infrastructure there to connect. mizar needs to be able to send stuff somehow, and it is the provider's job to make sure it ends up on sockeye, preferably without first having to do disk writes on altair"

**Design.** A cluster provider registers an ingress: the node it runs on and its ssh host (altair, `sockeye`), with no new config. A holder with a route to the ingress node can push to it, streaming through that node's ssh master with no disk write there: `rsync -e 'ssh altair ssh' <src> sockeye:<dest>`, reversed for results. The market only counts a route to the ingress node as inbound and passes the ingress with the transfer. Quote remote paths for the extra shell layer. The same change opens fir, nibi and trillium to mizar.

**Landed.** Built in A0 (36b2ad68): `Ingress` on register and transfer, the hop in `copy_line`. Live with the curation cutover. A0 live check: a mizar input staged on sockeye through altair.

## gate (2026-12-10)

**Question.** How does the market keep jobs off sockeye and the other shared research machines unless the job may use them?

**Tony.** "offers have criteria, we just add an axis there that can disqualify fir, sockeye, nibi, etc. kind of like GPU or other resource requirements"; "academic resource use clearance with my machines at 0 and just integer values going up"; "let's combine 2 and 3. hard to separate."; "lets remove shogun from the list of providers".

**Design.** An offer carries `clearance`, an integer, default 0, at its top level beside `resources` (which counts consumables, mcp-tool-curation `config-driven-submission`). It gates `prep` as well as jobs. A provider's config carries `clearance = N`, default 0. A provider declines an offer whose clearance is below its own ("needs clearance N"). A directed `to` does not bypass it. Levels:

| level | providers | description |
|---|---|---|
| 0 | mizar, capella, lyra, alcor, deneb, and altair since `default` | Any job, research or not, on Tony's own machines. |
| 1 | sockeye | Research, including chasing ideas, on general research accelerators (lab and UBC). |
| 2 | fir, nibi, trillium | The lab's academic research on DRAC HPCs, allocated or opportunistic. |

The descriptions go in the offer verb's schema and the outsource skill. shogun stops hosting a provider.

**Landed.** Built in A0 (36b2ad68): `Facts::admits` and the market pre-filter. The provider configs and shogun's removal ship with the curation cutover.

## retry-reliability (2026-12-10)

**Question.** What does the market do when a job fails, and what does reliability measure?

**Tony.** "there shouldnt be retry behaviour at all"; "even though the task failed, all we care about was that it ran. so the correct response should have been to hand the error back as a successful run"; "Reliability is when the provider itself goes down during a job"; "repost and retry. if job completes (even on error) as in we get a message back, then that is the result we hand back"; "staging is separate. if staging failed, the job was never handed over"; "reliability is a metric that is scaled and tuned, not a hard filter for the next round".

**Design.**
- A job is handed over once staging succeeds. Whatever the provider reports when the job ends (any exit code, an image-pull error) is the result. The promise settles with it, and the caller judges it.
- Only a provider that goes down mid-job (no report back) fails the job. The market then re-posts the offer to a fresh round. The provider that died is not excluded.
- Reliability is not measured. `no-reliability` in `docs/placement/DECISIONS.md` removed it from the score.

**Landed.** Built in A2 (11cf512f): `started` marks the handover, `Outcome::Kept.error` carries a failed run, the market `settle`.

## lyra-skew (2026-12-10)

**Question.** Why did factorio's 9 offers all land on lyra while capella sat idle?

**Finding.** Each was first awarded to capella and exited 1 in 6 s: capella's Python 3.10 has no scipy, and the kit has no scipy wheel. The market counted that as capella breaking the promise, excluded it from the next round, and lyra won. Fixed by `retry-reliability`. factorio-local-play was told to add the scipy wheels.

**Landed.** No outsource code. Reported to factorio-local-play.

## scoring (2026-12-10)

**Question.** How does the market score bids so that each offer decides what it cares about?

**Tony.** "we dont want to hard code this, since different offers will care about different things"; "we should have a bunch of agnostic axes that are scaled to behave nicely ... Then whoever makes the offer can define a scoring function, or maybe pick from a few presets, or make presets"; "a provider can also cancel jobs and these would count as failures, unless it was the original offering agent that requested a cancel"; "default to balanced is fine ... can tune later".

**Design.**
- Providers report raw axis values only. Each axis gets a fixed transform onto log₂ units ("doublings"): log₂ for positive unbounded values (time, queue wait, bytes), log₂ odds for 0–1 values (utilization = 1 − waste). Robust-z, the hard-coded waste weight and the success-rate division of time go.
- Cost = Σ weight × transformed value, lowest wins. An offer gives weights or names a preset.
- Presets live in a shared registry, like the property vocabulary, and anyone can add one. Seed set (time / utilization): `balanced` 1/0.5 (default), `fast` 1/0, `frugal` 0.5/2.
- Reliability was an axis until `no-reliability` in `docs/placement/DECISIONS.md` removed it, with the `safe` preset.

**Landed.** Built in A2 (11cf512f): `score.rs` in the market, presets in the vocabulary (`preset_add`), the ledger in `~/.outsource/market.json`.

## fanout (2026-12-10)

**Question.** Should the market send an offer to providers that can only decline it?

**Tony.** "that is a smart optimization, we can take it and fail fast a provider (from sending offer) if not possible to accept"

**Design.** On register, a provider also reports its fixed facts: clearance, cpu and memory caps, and whether it has apptainer. The market leaves out any provider that cannot qualify before it sends the offer. This is where the clearance gate lives, and a directed `to` cannot bypass it. Declines that depend on the job, such as "no source for input", stay with the provider.

**Landed.** Built in A0 (36b2ad68): facts on register, the pre-filter in `start_round`. A2 adds busy scarce consumables.

## legs-accuracy (2026-12-10)

**Question.** How does the market time a job, and how are bids still checked against what was measured?

**Tony.** "for HPC, queue waits count as run time ... the job was already handed over to the executor"; "we should record transfer time and realistically, add it to the runtime score. we should keep track of each leg so that we can decompose for inspection later"; "the bids were checked against actual measurements ... it must remain the case"; "that can be another axis: bid accuracy"; "or maybe for each score is better rather than a total"; "so the templates dont change".

**Design.**
- Each job has three legs, timed by whoever does them and kept in the settled promise's `stats`: `stage_s` (inputs in), `exec_s` (handed to the executor until the exit is reported, Slurm queue included) and `return_s` (results out). `wall_s` stays, so `exec_s − wall_s` shows the queue when inspected.
- The time axis is stage + exec + return. A bid states each leg.
- Every axis that a bid states and the market measures (time, reviewed quality axes) keeps a bias and a spread of log₂(measured ÷ bid) per provider (exec also per job type). The market adds the bias to the bid; a scoring function may weight the spread as `<axis>.spread`. Exec learns only from exit-0 runs; stage and return learn from every job. The records persist across restarts.
- The presets do not change. Spread terms have weight 0 unless an offer names them.

**Landed.** Built in A2 (11cf512f): legs in `RunStats`, bids by leg, bias and spread in the market ledger. The bias corrects the bid. Superseded for the exec leg by `machine-speed` and `bench` in `docs/placement/DECISIONS.md`: exec keeps no bias or spread, and the provider config keeps only `bandwidth`.

## caller (2026-12-10)

**Question.** Should the market record who posted each offer?

**Tony.** "yes"

**Design.** The entry records the caller (awm session, project and scope, from the gateway's private `_` keys, which are stripped today) on each promise. It shows in the promise record, the award and settle log lines, and `status`. It is for the record only: nothing scores or gates on it.

**Landed.** Built in A2 (11cf512f): the plugin reads the gateway's `Call.caller`.

## scu (2026-12-10)

**Question.** What does a provider bid run time from, given that time varies with the size of the job?

**Tony.** "nodes should instead estimate compute speed and transfer speed ... maybe the offer should include an expected runtime on a standard compute unit"; "est is just time for 1 core, and we should allow convenience for hours, days, etc. default can be 40 core-mins"; "1 core on mizar"; "for the initial parameters, yes measure. just be careful not to have agent callers measure before an outsourcing call ... explicitly forbid measuring runtimes in the tool desc/docs".

**Design.**
- The offer's `est` is the job's runtime alone on one core of mizar: seconds, or a duration string (`90s`, `40m`, `2h`, `1.5d`). It defaults to `40m`. The offer verb exposes it.
- `resources.cpus` takes a number (exact) or `{min, max}`. The provider grants what it can spare in the range and bids on the grant. It exports `OUTSOURCE_CPUS` and the thread-count variables, and a local provider pins the job to its cores with `taskset`.
- A provider's config states `speed` (per core, mizar = 1.0) and `bandwidth`. Run time = est ÷ (speed × granted cores); transfers = bytes ÷ bandwidth, plus the fixed overheads (queue, transfer setup, image pull). The bias correction refines speed and bandwidth from real jobs.
- The starting `speed` of each provider is benchmarked once, when it is set up. Callers estimate `est` from what they know and never run or time the job first. The offer verb's description and the skill say so in one line.

**Landed.** Built in A2 (11cf512f): `est_s`, `Count` ranges, the grant, the thread variables and `taskset`. Superseded for `speed` by `machine-speed` and `bench` in `docs/placement/DECISIONS.md`: each provider benchmarks itself, and the market learns relative speed from batches.

## usage-review (2026-12-10)

**Question.** Which inefficiencies from the usage survey do we fix?

**Tony.** "log spam and state pruning, yes"; "lets review all, dont skip. one at a time"; "prune: 7 days is right".

**Design.** Each survey finding went to a topic: repeated failures to `retry-reliability`, fan-out to `fanout`, timings to `legs-accuracy`, caller identity to `caller`, near-tie bids to `scoring` and `scu`, refused pulls to `egress-proxy`. Burst cascades go away with `retry-reliability`. Two fixes stay here:
- Log spam: find what still dials the old `outsource provider` links (mizar's stale `~/.outsource/outsource.toml`), remove it, and find why the lyra attach link drops every ~134 s.
- Pruning: a provider deletes a finished promise (settled or failed) and its work dir 7 days after it ends. Held materials and pulled images stay.

**Landed.** Built in A2 (11cf512f). The `outsource provider` dialler stopped with release 4 (2026-11-23). Its lyra link was the one that dropped every 134 s. The spam since then was ssh's own stderr on each redial, now kept to one line per change of state. mizar's stale `~/.outsource/outsource.toml` is deleted at the cutover. Pruning runs at start and after each settle.

## egress-proxy (2026-12-11)

**Question.** How does outsource reach the network for image pulls and job downloads, when its manifest has `needs.network = []` and awm's egress proxy refuses them?

**Tony** (decided in awm/mcp-tool-curation, `tool-review/outsource/heavy-compute-route`, commit 87c9079b): "They should get whatever internet is provided by the provider."

**Design.** outsource's manifest takes `network = ["*"]`. Jobs and pulls use the provider's own internet.

**Landed.** Built in A0 (1b9ebc7a).

## omit (2026-12-11)

**Question.** How does an offer leave out providers?

**Tony.** "instead of doing like a black-white list, we have properties that we can then filter on."

**Design.** No provider list in the offer. The offer verb exposes a property filter over provider props: properties a provider must have, and properties it must not have. The market applies it in the `fanout` pre-filter, before it sends the offer. `to` stays, for naming one provider.

**Landed.** Built in A0 (36b2ad68).

## verify (2026-12-11)

**Question.** What shows the build works?

**Tony.** "Right" (to: the mcp-tool-curation acceptance, a rebuild of every plugin from mizar with no `to`, carries clearance 1 so sockeye may take part).

**Design.** The acceptance is mcp-tool-curation's: the all-plugin rebuild, offered from mizar at clearance 1 with no `to`, settles and spreads over altair, capella and sockeye. Add these checks: a clearance-0 offer never reaches sockeye or the DRAC clusters and lands on a home node; capella and lyra still bid; a job that exits non-zero comes back as its result.

**Landed.** Handed to awm/mcp-tool-curation.

## default (2026-12-25)

**Question.** Why do agents send heavy work over ssh, and what makes the market the default?

**Found.** altair refused every job at the default clearance. capella did not offer its GPU. A small job took more typing than ssh, and its output did not come back. The rule sent small jobs to the local machine, so they piled up on mizar.

**Tony.** "What's already installed shouldn't be their concern? ... We should think about inherent portability"; "ok, as long as we can set the altair clearnance back to 1 later".

**Design.**
- On mizar, anything heavier than a quick check goes to the market. This replaces the threshold in `discovery` there. Other nodes keep it.
- altair's own provider sits at clearance 0, which changes the table in `gate`. sockeye stays at 1 and the DRAC clusters at 2. To go back, set `clearance = 1` for altair in its `~/.outsource/provider.toml` and run `awm gateway reload --restart '["outsource"]'` there. The verb and skill texts name no level for altair, so they hold either way.
- `run` posts, waits and prints. It waits 45 s, to stay inside the 60 s that Codex is thought to give a tool call. Nobody measured that limit. It builds the same job as `offer`.
- Every settled job carries its exit code and the end of its log.
- A refusal starts with the one change that would admit the job. The market suggests a change only when it is enough by itself.

**Landed.** Release 70c34c73.

## images (2026-12-25)

**Question.** How does a job run the same on any machine?

**Found.** Agents called programs staged on one machine by full path. Each `.env` file got its own copy of an image, stored twice, never checked and never deleted. A corrupt image on sockeye failed every job that used it.

**Tony.** "We really can't be creating public images every time we need to send something"; "why is image even needed? why cant it just be a plain data? have a look at metasmith for philosophy". On listing what a provider has installed: rejected for portability. On trying the job before its turn: "Check the environment only".

**Design.**
- A job carries its environment as a container. Providers never list installed programs.
- The container is one of the job's inputs, as in metasmith. The job runs in the `.sif`, the `docker save` file (`.oci`) or the `docker://` address among them. It moves, is typed and is reused as any input is. This replaces an `image` option and a list of image names, which made every private image public first.
- The market recognises the file, because a job that names a container by type alone does not know its path. The name of the file decides its kind. Nothing on the sending side knows Docker.
- An address is its own identity, so every project shares one copy per provider. The cost is that a moving tag keeps the first image pulled, so the skill asks for fixed versions.
- The provider pulls the image and starts `bash` in it when it wins the job, before the job waits for room or enters a Slurm queue. The job's own command never runs early, so it runs once.
- A converted or pulled image and a container file that a job brought are deleted 14 days after their last job. Tony chose this over cleaning up by hand. A container staged by `prep` stays, because entries record where it is.
- A failed pull is the job's result, as in `retry-reliability`. The job does not move to another provider.
- Shared containers are typed `{tool, version}` files on altair, with a copy on mizar, which has a route to every node. Their recipes are in `images/`, and `images/publish.sh` builds, tests and registers one. Each entry keeps its own holder records, so the script registers on every node where agents work.

**Landed.** Release 70c34c73, and the container as an input in 68d64a6d.

## shared-hosts (2026-12-25)

**Question.** How can mizar, alcor and capella's GPU take jobs without harm to what else runs there?

**Tony.** "mizar should be able to run containers"; on alcor: "A capped space under a separate user".

**Design.**
- mizar offers 2 of its 4 cores. The sessions keep the rest.
- alcor runs jobs as their own user in a slice of 2 cores and 4 GB, on a 15 GB disk area, with no view of Tony's files, awm's keys, the LAN or the tailnet. The stock services go first. `core/plugins/outsource/capped-space/setup.sh` builds it. `isolated = true` makes the provider copy inputs, because the job user cannot follow a link out of the space.
- capella offers its GPU. Its GPU jobs run through the lock that its other GPU work uses. `wrap` therefore holds one command per resource, and a job takes the wraps of the resources it counts. Every job counts `cpus`.
- **CAUTION** On WSL, `--nv` alone finds no GPU. capella's `apptainer_flags` binds `/usr/lib/wsl` and sets `LD_LIBRARY_PATH`.

**Landed.** Release 70c34c73. The settings are in each node's hand-kept `~/.outsource/provider.toml`.
