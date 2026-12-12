# The `routine` plugin

## Purpose & Contents

This file covers what the `routine` binary runs, the state it keeps, and how to check it on a node. The plugin is one static binary, `routine`, which the deploy places at `<AWM_DIR>/bin/routine`. It needs no install step. The binary serves three things: the `routine` service, node rollout (`routine rollout`, the `awm-rollout` crate that `awm rollout` also runs), and the pre-redux state check (`routine state`). `scripts/rollout.sh` runs `awm rollout`, and falls back to `routine rollout` only on a node whose awm binary predates it.

## State

| Path | Holds |
|---|---|
| `<AWM_DIR>/services/routine/routine.db` | installed routines, their runs and their timer slots |
| `<AWM_DIR>/rollout/` | the rollout's lock, and one log per node and release under `logs/` |
| `<unit dir>/awm-routine-*.{timer,service}` | one systemd user timer per scheduled routine |

The unit dir is `AWM_ROUTINE_UNIT_DIR`, else `$XDG_CONFIG_HOME/systemd/user`. `state.toml` declares this state for `routine state`.

**CAUTION** Never delete `.pre-rust/` by hand: run `routine state prune` with Tony's dated OK.

## Timers

A timer only fires: its unit runs `awm routine trigger --trigger timer`. Every timer is `Persistent`, so a slot missed while the node was down fires at the next boot. With `catchup_s`, a fire more than `catchup_s` after its slot, or a second fire for a slot that already ran, records a `skipped` run. The slot check asks `systemd-analyze calendar --base-time`. Where systemd cannot answer, the fire runs.

## Events

A definition's `[trigger] events = ["<service>.<topic>"]` starts the routine on each event from this node's service. The service holds one subscription per distinct topic across installed routines and reconciles them at start, install and uninstall. An event while the routine has a live run queues one rerun, which later events replace. Events missed while the service is down are not replayed. Steps read the payload from `AWM_ROUTINE_EVENT`, left unset above 64 KiB.

## Verify

1. Run `awm routine list`. It lists the routines installed on this node.
2. Run `<AWM_DIR>/bin/routine state check`. It exits 0 when no pre-redux state was lost.
