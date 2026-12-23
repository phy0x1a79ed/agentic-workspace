# The `telemetry` and `telemetry-node` plugins

## Purpose & Contents

This file covers how to place and enable the two telemetry plugins (`fleet.md` R147 item 1). `telemetry` keeps the swarm's roster on alcor and serves it to plugins. It has no user verbs: agents read the roster through `gateway nodes` and `gateway samples`. `telemetry-node` reports each node's sessions, services and usage to that roster. The verbs and topics are in `src/verbs.rs` and in `docs/trilium-design/CONTRACT.md`.

## Why two plugins

`telemetry` is a singleton on alcor. The loader refuses any plugin on another node that declares the `telemetry` tool, so the part on each node is a plugin of its own with no tool. One library builds both binaries, so a change to it rebuilds and restarts both.

## Placement

1. On alcor, load both plugins.
2. On every other node, add `telemetry` to the install config's `exclude`, beside the other alcor singletons.
3. On alcor, grant each node that reports, stations included, the private verbs it calls. Run `awm gateway grant --tool telemetry --node <node> --verbs '["report", "metrics_sync"]'`.
4. On alcor, grant deneb `nodes` as well, because it reads the roster.

**CAUTION** A node with no grant cannot report. Its reports fail, and the node part logs a warning per failed report.

## WSL nodes

A WSL node reads its CPU and non-NVIDIA GPU temperatures from the Windows host, through LibreHardwareMonitor. Run `install-windows-sensors.ps1` once on the host from an elevated `powershell.exe`. Without it, the node reports no such temperatures.

## Opt-in

Name the swarm in each node's install config:

> ```
> [telemetry]
> swarm = "tony"
> ```

A node part with no swarm reports nothing. A roster with no swarm refuses every report. A report whose swarm differs from the roster's is refused.

## Events, not polling

The node part reads the node's whole state only at connect: reflection `list_other`, `GET /hub/table` and `GET /hub/plugins`. It reads it again when the roster answers `resync`, when a report fails, or when a stream drops. A failed report waits for the node's next event, so a node that stays quiet stays stale on the roster until it reports again.

The roster keeps its state in `<AWM_DIR>/services/telemetry/roster.json`, rewritten whole on each change. The machine history is beside it in `history/`, two small files per node that are only appended to. A retired node's files stay until someone deletes them.
