# placement: Discussion stack

**Goal.** Review how outsource placed gen3d/buckle-drift's 18-mesh batch (2026-12-20, 27 min where about 10–13 was possible), and scope an update that places jobs on the right machines. This session carries the update to release.

**Decisions.** `docs/placement/DECISIONS.md`.

## Current

None: the stack is empty. The build is live (release ccf2a8dc). Its plan and run log are in `docs/placement/PLAN.md`.

## Waiting on the user

None.

## Preferences

- 2026-12-21: Job runtimes cannot be estimated well; only relative machine speed can, and speed has several axes (Tony).
- 2026-12-22: capella is off overnight; turn it on if the work needs it, and off again when done (Tony).
- 2026-12-21: Word caller-facing hints as "bottlenecked by", not "depends on", so agents do not tick every box (Tony).

## Stack

Empty.

## Workers

None.

## Closed

- `no-reliability`: reliability does not count in the score.
- `oom-silent`, `stage-once`, `staging-errors`: taken into the build plan as the buckle-drift handover drafted them (plan /home/tony/.claude/plans/nested-popping-abelson-of-d76d3023-7d2e-4c56-b35d-ea4eefbc5e3e.md); Tony approves them with the plan.
- `bench`: benchmark once to seed each profile, then learn relative speed from batches that ran on two or more machines.
- `idle-while-loaded`: a provider holds an award until its cores and memory are free; a machine with room re-bids on jobs waiting elsewhere, and a job moves only if the new machine can start it now and finishes sooner.
- `memory-reserve`: a machine sums its running jobs' `mem_mb`; a job that does not fit bids with the wait until memory frees.
- `machine-speed`: benchmarked four-axis speed profile; offers name `bottleneck` axes; no learning of speed from job runtimes.
