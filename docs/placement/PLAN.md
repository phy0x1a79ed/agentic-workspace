# Place outsource jobs on the right machine, and make failures visible

## Context

gen3d's 18-mesh batch on Dec 20 took 27 minutes where about 10 to 13 was possible. The market sent the four biggest meshes to lyra, the slower machine, and capella sat idle for 23 minutes. The dfs interview settled four placement decisions, recorded in `docs/placement/DECISIONS.md`. A buckle-drift session then handed over a draft plan for silent memory kills on sockeye and duplicate staging (`/home/tony/.claude/plans/nested-popping-abelson-of-d76d3023-7d2e-4c56-b35d-ea4eefbc5e3e.md`). This plan builds both and takes them to release.

## What you said

> we cant really estiamte how long a job will take accurately / what we can really only do is estiamte the relative speed of each machine / and speed has different axis like disk, memory, core parallelism, etc

> should prolly be multi select that just averages between. (careful of wording. something like bottlenecked by rather than depends on so that agents dont jhsut always select eveything)

> I think updates from other providers should be able to rebid opportunistically,if their jobs finish early

> a job is only considered if: fnishes sooner + can start now

> lets just bench once to seed, then continually learn

> capella is off rn since im prepping for sleep, but if you need it dont be afraid to turn it on. just turn it off too when done.

## Issues

- **I1.** No provider sets a speed, so every machine bids as fast as mizar.
- **I2.** The market learns run time as measured over bid per provider, so a caller's bad estimate makes a machine look fast or slow.
- **I3.** A machine prices one core the same whether it is idle or full.
- **I4.** A machine never adds up the memory of its running jobs.
- **I5.** A machine starts every job it wins at once, so nothing waits and nothing can move to a machine that frees up.
- **I6.** A job whose worker is killed for memory on a cluster stays `started` until its time limit, and the caller never learns why.
- **I7.** Jobs that share an input each copy it, and nothing limits ssh sessions per host.
- **I8.** A staging failure reads as `NoBids`, and the peak memory stat is described as a total when it is the largest single process.

## High-level goals

- **G1.** Heavy jobs go to the machine that will finish them soonest.
- **G2.** A busy machine queues work it cannot fit, and an idle machine picks up work that is still waiting.
- **G3.** A job that fails says why, quickly, and a batch that shares inputs stages them once.

## Acceptance criteria

- Every provider bids from a speed profile with `core`, `parallel`, `memory` and `disk`, seeded by one benchmark and kept across restarts.
- The offer verb takes `bottleneck`, a list of `cpu`, `memory` and `disk`, defaulting to `cpu`, described as what the job is bottlenecked by.
- The ledger no longer learns an exec-leg bias. A batch from one caller that settles on two or more providers moves their relative speed toward what CPU time over `est` showed. A batch on one provider changes nothing.
- Replaying the Dec 20 batch's settled stats through the learning step rates lyra slower than capella.
- A shared-host provider with every core or its memory taken holds a new award until room frees, then starts it.
- When a provider frees room, a job still waiting elsewhere moves to it only if it can start now and finishes sooner, shown by a market test.
- A synthetic 18-job batch with mixed `est`, posted with no `to` to capella and lyra, finishes with neither machine idle while the other has jobs waiting.
- The handover's criteria hold: an out-of-memory job on sockeye settles within 60 s naming the cause, ten jobs sharing one new input make one copy, ssh sessions per host stay under the cap, and a staging-only failure reports `StagingFailed`.
- The outsource test suites pass on altair.

## Tasks

- **T1.** Bring the branch up to date with dev (G1, G2, G3)
- **T2.** Probe how sockeye ends a job after a memory kill (G3)
- **T3.** Add the benchmark and seed each provider's speed profile (G1)
- **T4.** Price bids from the profile, with `bottleneck` and the parallel curve (G1)
- **T5.** Learn relative speed from batches, in place of the exec bias (G1)
- **T6.** Count memory and hold awards until there is room (G2)
- **T7.** Move waiting jobs to a provider that frees room (G2)
- **T8.** Commit a checkpoint
- **T9.** Compact
- **T10.** End a job on a memory kill and report the reason (G3)
- **T11.** Stage shared inputs once and cap ssh sessions per host (G3)
- **T12.** Name staging failures and correct the memory wording (G3)
- **T13.** Commit a checkpoint
- **T14.** Compact
- **T15.** Simplify
- **T16.** Draft the doc updates
- **T17.** Release and verify live (G1, G2, G3)
- **T18.** Debrief

## Approach by task

### T1. Bring the branch up to date with dev
`feat/outsource` is fully contained in dev, about 530 commits behind. Fast-forward it to dev. The outsource crates differ from dev only in one plugin Cargo.toml line.

Removes: none.

Gotchas: the docs/placement commits sit on the branch, so this is a merge, not a fast-forward. Check that it is conflict-free before going on.

### T2. Probe how sockeye ends a job after a memory kill
Use the handover's T2 as written. Post one tiny job to sockeye with `--oom-kill-step`: a Python pool whose worker goes over its limit. Record whether the step ends, how fast, and what `sacct` shows. Repeat on fir and nibi. Allow about 5 minutes plus queue. Post the results to the journal at once, because they exist nowhere else.

Removes: none.

Gotchas: sockeye runs cgroup v1, where the option may do nothing. T10 has a fallback for that case.

### T3. Add the benchmark and seed each provider's speed profile
Add a `bench` subcommand to the outsource binary in `core/crates/outsource-provider`. It runs one fixed compute loop on one core, then on every core, a large memory copy, and a write, fsync and read of a 256 MB file in the work dir. It reports each as a ratio to mizar's numbers, which live as constants measured once on mizar. It takes about a minute.

A shared-host provider with no stored profile runs the benchmark at start, before it takes jobs, and writes it to `<state_dir>/speed.json`. A cluster provider stages its own static binary and runs `bench` as one small Slurm job, bidding at 1.0 until the result comes back. The profile replaces `ProviderConfig.speed` (`config.rs`).

Removes: the `speed` field and its default of 1.0.

Gotchas: run the benchmark only when the provider has no jobs. A laptop chip like lyra's throttles under sustained load, so use the second half of each timed loop. Never wake capella or lyra for this: each machine seeds itself the next time its provider starts.

### T4. Price bids from the profile, with `bottleneck` and the parallel curve
Add `bottleneck: Vec<Axis>` to `OfferSet` (`core/crates/outsource-proto/src/lib.rs`), defaulting to `[cpu]`. Expose it on the offer verb with the wording "what the job is bottlenecked by". In `grant` and `load_of` (`provider.rs`), set run time to `est ÷ (speed × cores)`. Speed is the geometric mean of the named axes, with `cpu` read from the parallel curve at the cores in use after this job: linear between `core` alone and the all-cores figure.

Removes: the flat `self.cfg.speed` term in `grant` and `load_of`.

Gotchas: an old provider ignores `bottleneck`, so make the field optional on the wire. Keep the verb text short, and add no example that lists every axis.

### T5. Learn relative speed from batches, in place of the exec bias
In the market (`core/crates/outsource-market/src/lib.rs`, `score.rs`), stop learning the exec leg in `learn` and stop correcting it in `cost`. Keep stage and return learning. Add a per-provider, per-axis speed factor to the `Ledger`, persisted in `market.json`, which scales the exec leg in `cost`.

A batch is the promises from one caller session posted within 10 minutes of each other. When a batch has no promise left open, awarded or started, and it settled cleanly on two or more providers, compute each provider's mean log₂(cpu_s ÷ est) and the batch mean. Move each provider's factor for the batch's `bottleneck` axes a quarter of the way toward the difference. Event-driven: it runs from `settle`, never on a timer.

Removes: the `/contract` exec keys, the exec branch of `learn`, and the old exec entries in `market.json`, dropped on load.

Gotchas: a job with no `cpu_s`, such as a reused result, takes no part. Factors are relative, so pin the mean over all providers at 0 to stop them drifting together. Add a test that replays the Dec 20 stats.

### T6. Count memory and hold awards until there is room
In the provider, add the running jobs' `mem_mb` to `queue_wait` the same way cores are counted, against `local_mem_mb`. In `on_award`, put the award in a waiting list when its granted cores or memory do not fit, and start it from `run_promise` when a job finishes and frees enough. Start the oldest first. A Slurm provider keeps starting every award, because Slurm queues them.

Removes: none. The priced wait stays and now matches what happens.

Gotchas: a held award must survive a provider restart: persist the waiting list in `state.json`. A cancel must remove a held award. The award's `Started` message goes only when it really starts.

### T7. Move waiting jobs to a provider that frees room
Add an optional `Room` message, sent from provider to market when a job finishes and cores free up. The market takes the promises still waiting at other providers, longest first, and runs a directed round for each to the provider with room. It moves a job only if the bid has no queue wait and its total is less than the holder's remaining wait plus run. To move one, it sends the holder a `Release`. The holder answers yes only if the job has not started, then the market awards the new provider.

Removes: none.

Gotchas: a holder on an old build does not answer `Release`, so never move jobs away from it. A job the holder starts while the `Release` is in flight stays with the holder. Re-offer at most the jobs that fit the freed room, not every waiting job at once.

### T8. Commit a checkpoint
Run the outsource crate tests on altair. Commit.

Gotchas: build on altair, never capella.

### T9. Compact
Handoff: the branch head, test status, the T2 probe results (already in the journal), mizar's benchmark constants, and the todo list. Run `reflection(verb="compact", args={followup:"continue with T10"})`.

### T10. End a job on a memory kill and report the reason
Use the handover's T3. Add the T2 option to the default sbatch flags, or use its watcher fallback if T2 showed the option does nothing on cgroup v1. When a tracked job leaves the queue without an exit file, ask `sacct` in the same gated call, and settle at once with the reason for out of memory, time limit, node failure or cancel. Put the reason and the `mem_mb` asked for at the front of the error. Extend `vanished_task_without_exit_is_settled_as_failed` with one row per Slurm state.

Removes: none. Late exit files still need the grace period.

Gotchas: `sacct` lags the queue, so an empty answer means ask again. The reason must survive a provider restart.

### T11. Stage shared inputs once and cap ssh sessions per host
Use the handover's T4 and T5. Share `prep`'s in-flight claim with `receive` (`provider.rs`) through one function for claim, wait and finish. Add a session cap of 4 per destination inside `Host` (`host.rs`), shared by the provider and its Slurm backend, and 2 direct copies per route in `on_transfer`. Extend `a_second_prep_of_a_typed_material_waits_on_the_transfer_in_flight` to two jobs, and count concurrent fake-ssh runs for the cap.

Removes: the claim and finish bookkeeping inside `prep`.

Gotchas: a cancelled copier must release its waiters. A job holds one claim at a time, so two jobs cannot deadlock. No call may take a second session while it holds one.

### T12. Name staging failures and correct the memory wording
Use the handover's T6. In `no_bids`, name a staging-only failure `StagingFailed`. In the verb descriptions, state that `mem_mb` covers every process of the job together and that a cluster ends a job that goes over it. State that `max_rss_kb` is the largest single process. Fix the `RunStats` doc comment.

Removes: none.

Gotchas: the end-to-end test retries on `NoBids`. Search for other callers that match on it.

### T13. Commit a checkpoint
Run the outsource crate tests on altair. Commit.

### T14. Compact
Handoff: the branch head, test status, and which T10 branch was built. Run `reflection(verb="compact", args={followup:"continue with T15"})`.

### T15. Simplify
Run the `simplify` skill on the changed outsource crates.

Gotchas: keep the shared claim function, the shared ssh cap and the speed profile as single points of control.

### T16. Draft the doc updates
In `docs/outsource/DECISIONS.md`, mark the exec parts of `legs-accuracy` and `scu` as superseded by `docs/placement/DECISIONS.md`. Fill in each placement section's **Landed** line. Update `docs/outsource/JOBS.md` for held awards, `Room` and `Release`, shared staging and `StagingFailed`. Add one line on `bottleneck` to the outsource skill (`core/skills/outsource`). Keep the verb descriptions out of the docs.

### T17. Release and verify live
Follow the `release-train` skill, restarting outsource on every node. Before each restart, check for promises still open on that node's provider. Then run the live checks:

1. Capella seeds its profile on its next start. Turn it on through the gateway for the test, and turn it off afterwards.
2. Post a synthetic 18-job CPU batch with mixed `est`, no `to`, clearance 0. Check placement against the profiles and that no machine sat idle while the other had jobs waiting.
3. Run the handover's sockeye checks: the 300 MB out-of-memory job, a time-limit job, and ten jobs sharing one new input.
4. Dispose of the test materials.

Gotchas: a provider on an old build must still work with the new messages. Turn capella off at the end even if a check fails.

### T18. Debrief
Run the `debrief` skill. Tell buckle-drift that the fixes are live, and that its solver's `Pool` should move to `ProcessPoolExecutor` so a dead worker raises an error.

## Callouts

- **Any memory kill on a cluster now ends the job.** A program that could survive losing a worker will fail instead. A silent hang costs more.
- **Your own machines still do not kill a job that goes over `mem_mb`.** They now count it when deciding whether a job fits, but enforcing it would break jobs that work today.
- **Speed learning is slow on purpose.** Each two-machine batch moves a speed a quarter of the way toward what it showed, so one odd batch cannot swing it far.
- **Callers still give `est`.** It now only weighs run time against copying and queues, so a rough guess is enough.

## Autopilot

Guardrails: build and test Rust on altair only (rsync the worktree, cargo there). Never wake lyra. Capella may be woken for T17 only and must be shut down after, even on failure. Tony (2026-12-22 ~05:35): defer benchmarking capella until 9 AM local, so do not wake capella before 09:00 Dec 22. Release only via release-train on mizar. No force-push, no PRs. Kill by PID. Journal T2 results the moment they exist.

Resume handles: worktree `/home/tony/agentic_workspace/projects/awm/outsource`, branch `feat/outsource`. Decisions `docs/placement/DECISIONS.md`. Handover plan `/home/tony/.claude/plans/nested-popping-abelson-of-d76d3023-7d2e-4c56-b35d-ea4eefbc5e3e.md`.

### Live state

T1-T18 done. Tony's follow-up 1 (no reliability in the score) is live, release 86f71025, journal b291aa7f. Lyra is offline and takes it at its next refresh. Capella stays UP (Tony: "Can you start capella? And leave it up").

Follow-up 2 (the market keeps its promises across a restart) is live on all seven nodes, release 59946f83, live check passed. Nothing pending.

### Run log

- 2026-12-22: T1 merged dev into feat/outsource with no conflicts.
- 2026-12-22 05:24: T2 probe. fir cgroup v2 ends OOM job in 2 s with --oom-kill-step; sockeye cgroup v1 ignores it (sbatch and srun). Counter is oom_kill in leaf task_N memory.oom_control. nibi unavailable to automation, skipped. Decision: T10 uses the watcher on every cluster (one path).
- 2026-12-22 05:35: Tony: defer capella's benchmark until 9 AM. Capella seeds only when its provider starts, so T17 wakes it no earlier than 09:00.
- 2026-12-22 05:30: mizar bench constants measured (load ~3): core 4.5e7 loops/s, memory 7.6e9 B/s, disk 6.3e8 B/s. altair came out core ~1.1, parallel ~1.1 x16, memory 0.84, disk 0.69.
- 2026-12-22 ~06:20: T5/T7 landed. Market move test caught that `status` on an awarded promise probes the provider, so the test reads the phase from the lock instead.
- 2026-12-22: T10. Found that cancelling a running job left held jobs waiting (T6 bug); on_cancel now starts them and offers the room.
- 2026-12-22: T11. Scope limit: a job on a provider that has its own pull route to the holder still rsyncs into its own work dir (`locate`), so those copies are not shared. Sharing them would keep every pulled input in `held/`, which is never pruned. Pushed inputs (sockeye and the other clusters) and preps are shared.
- 2026-12-22: T12. An award the provider forgot before starting it also reads StagingFailed, matching the existing "could not stage" message.
- 2026-12-22 06:20: T15. Four review agents. Applied: one `may_bid` for rounds and moves (a move ignored busy GPUs), the grant kept on the promise record (a restart forgot it, and a prep or stored result waited for room), `wait` covers scheduler and in-flight time (the market scaled it as compute), `sh_long` caps every copy and pull at 2 per destination (four slow copies could block all Slurm calls), a fresh work dir per benchmark, `OfferSet::axes`, `End::parse`. Skipped: a `Pool` type for the four `pooled()` checks, the repeated `sacct` query within the grace period, a per-batch member list. All small gains outside the fix.
- 2026-12-22 06:25: T16 docs written: JOBS.md, both DECISIONS.md, the provider example, the outsource skill.
- 2026-12-22 06:45: Adversarial review, 10 findings. Verified and fixed: old state.json would not load (blocker), `room` before `register` panicked the market (blocker), `moving` stuck when the asked provider left, learning from default-est and waiting jobs with no clamp, cpu ranges all moving at once, a cancel racing a start, a release not starting the next held job, benchmark skipped or run beside jobs (it now waits for an idle host and holds every core), `Released` read as a staging failure. Accepted: an offer with `bottleneck` is not understood by a provider on the old build, so that provider sits out until its node updates.
- 2026-12-22 06:25: T17 release 1 live (aa7d622c) on all nodes but capella (asleep). First push attempt was refused (a `release` worktree exists at projects/awm/release; fast-forward THERE with `git merge --ff-only`). All old state.json loaded. lyra was already awake (up 3 days). Backups in ~/.outsource-pre-release on mizar, alcor, altair: delete at the end.
- 2026-12-22 06:27: Live: OOM job on sockeye settled in 22 s with OUT_OF_MEMORY and mem_mb. Ten shared-input jobs settled in under 209 s. Batch of 18 all went to lyra: alcor bid 83 s against lyra's 192 s and lost, because `balanced` scores log2 odds of reliability and a provider with no history starts at 19/20. OPEN for Tony: the reliability term outweighs 2x in time. Not changed (scoring is his decision).
- 2026-12-22 06:32: Live bug: a cancelled job waited out the 150 s grace. `"$n<jobid>"` in the slot script read a variable, so sacct was never asked while another job was queued. Fixed with a test. Also: cluster benchmark retries after a job ends (fir, nibi, trillium had no open login), room is offered when a machine registers, mizar's speed.json holds its reference figures (it had measured 0.4 under its own load).
- 2026-12-22 06:39: Release 2 live (ccf2a8dc). A job cancelled on sockeye settles in 14 s with CANCELLED. The running time-limit job survived the provider restart.
- 2026-12-22 07:32: Time-limit job passed. Slurm ended it at 07:31:58 (1 h limit plus sockeye's 5 min OverTimeLimit), the provider settled it by 07:32:03 with `TIMEOUT (mem_mb asked for: 300)`. Next: the 09:03 cron, capella.
- 2026-12-22 09:05: Woke capella, rolled ccf2a8dc out to it. It seeded core 2.84, parallel 1.34, memory 1.35, disk 1.30 (lyra 2.00 / 1.05 / 1.24 / 0.61).
- 2026-12-22 09:08: Mixed 18-job batch, no `to`: all settled in 118 s, no errors. lyra ran 9, capella 6, alcor 2, mizar 1. Capella registered mid-batch and took four waiting jobs from lyra; seven moves in all, in both directions. Whenever jobs waited, capella's 16 cores were full and lyra had at most 2 free, too few to finish a waiting job sooner. The market then learned capella -0.051 and lyra +0.051 (log2 of time), the direction the CPU seconds showed.
- 2026-12-22 09:10: Test materials removed: live/r, the shared input on sockeye, the samplers and every .outsource-pre-release copy (all made by this session). Provider idle CPU is zero.
- 2026-12-22 12:27: Release 86f71025 live. The restart orphaned three construction/patch3-solver jobs; all three later settled clean and their results were copied to mizar.
- 2026-12-22 19:38: gen3d/buckle-drift posted 18 jobs with `to: sockeye`, clearance 1. `to` keeps them off capella and altair.
- 2026-12-22 20:05: Follow-up 2 F1-F5 committed. Deviations: one file per promise (~/.outsource/promises/), holders.json, all rounds (new ones too) held 30 s after a restart. Found and fixed: any dropped link failed every promise in line (NoBids); a finished round window could close a re-posted promise. Each fix has a test that fails without it.
- 2026-12-22 20:02: F6 review, 7 findings. Fixed: a cancel given while the provider is away was lost; a lost award blamed the provider; redial backoff outlasted the 30 s hold; an unreadable promise file was moved aside; prune forgot held/ and placed results; the open timer started after a step that can fail. Rejected: refusing awards when a save fails (a full disk would stop the market).
- 2026-12-22 20:04: release = 59946f83, pushed, NOT rolled out. $CLAUDE_JOB_DIR/tmp/idle-rollout.sh runs in the background: waits for no live job, places the build, rechecks, restarts outsource. Then F7 live check, debrief journal.
- 2026-12-22 23:09: Release 59946f83 live. The idle waiter missed the idle market from 21:38 to 23:05: it read a blank line as a live job.
- 2026-12-22 23:13: F7 passed. Killed the market process on mizar (SIGKILL) with three jobs running. status answered 1.7 s later, a job on sockeye and one on altair settled with results delivered, a cancel given during the hold stopped its job on altair, and a job posted during the hold waited and then ran on capella.
