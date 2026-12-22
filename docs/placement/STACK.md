# placement: Discussion stack

**Goal.** Review how outsource placed gen3d/buckle-drift's 18-mesh batch (2026-12-20, 27 min where about 10–13 was possible), and scope an update that places jobs on the right machines. This session carries the update to release.

**Decisions.** `docs/placement/DECISIONS.md`.

## Current

`bench`

## Waiting on the user

- `bench`: should each provider benchmark itself on start when its hardware fingerprint is new, clusters through one small Slurm job?

## Preferences

- 2026-12-21: Job runtimes cannot be estimated well; only relative machine speed can, and speed has several axes (Tony).
- 2026-12-22: capella is off overnight; turn it on if the work needs it, and off again when done (Tony).
- 2026-12-21: Word caller-facing hints as "bottlenecked by", not "depends on", so agents do not tick every box (Tony).

## Stack

- `bench`: how the four-axis benchmark runs, where, and when it reruns.
- From the buckle-drift handover (plan /home/tony/.claude/plans/nested-popping-abelson-of-d76d3023-7d2e-4c56-b35d-ea4eefbc5e3e.md, a draft Tony has not approved):
  - `oom-silent`: on sockeye a memory kill in a pool worker leaves the job `started` until its walltime; Slurm's reason never reaches the caller (plan T2, T3).
  - `stage-once`: jobs sharing an input each copy it (`receive` has no in-flight claim, `prep` does); no cap on ssh sessions per host, sockeye refused 8 of 18 (plan T4, T5).
  - `staging-errors`: staging failures read as NoBids; `max_rss_kb` is the largest process, described as the total (plan T6).

## Workers

None.

## Closed

- `idle-while-loaded`: a provider holds an award until its cores and memory are free; a machine with room re-bids on jobs waiting elsewhere, and a job moves only if the new machine can start it now and finishes sooner.
- `memory-reserve`: a machine sums its running jobs' `mem_mb`; a job that does not fit bids with the wait until memory frees.
- `machine-speed`: benchmarked four-axis speed profile; offers name `bottleneck` axes; no learning of speed from job runtimes.
