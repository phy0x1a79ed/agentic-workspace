# placement: Discussion stack

**Goal.** Review how outsource placed gen3d/buckle-drift's 18-mesh batch (2026-12-20, 27 min where about 10–13 was possible), and scope an update that places jobs on the right machines. This session carries the update to release.

**Decisions.** `docs/placement/DECISIONS.md`.

## Current

`memory-reserve`

## Waiting on the user

- `memory-reserve`: should a machine reserve each running job's `mem_mb` and decline or queue past its RAM?

## Preferences

- 2026-12-21: Job runtimes cannot be estimated well; only relative machine speed can, and speed has several axes (Tony).
- 2026-12-21: Word caller-facing hints as "bottlenecked by", not "depends on", so agents do not tick every box (Tony).

## Stack

- `memory-reserve`: lyra took 6 jobs asking 19.8 GB on a 7.7 GB machine; memory is a per-job cap, never summed over running jobs.
- `idle-while-loaded`: capella sat idle 23 min while lyra still ran 5 jobs; a provider starts every award at once, so nothing is left to move.
- `bench`: how the four-axis benchmark runs, where, and when it reruns.

## Workers

None.

## Closed

- `machine-speed`: benchmarked four-axis speed profile; offers name `bottleneck` axes; no learning of speed from job runtimes.
