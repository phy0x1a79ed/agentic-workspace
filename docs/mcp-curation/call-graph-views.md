# Call-graph views

## Purpose & Contents

This file is the design of three views of the mesh: dependencies, placement and force. Wave C builds them, and one worker owns the build and its acceptance criteria. It covers what each view shows, where its data comes from, where it lives, and the read API it needs. The views are `awm/services/trilium/awm/trilium/board/assets/callgraph.js`. `mesh-wire.md` holds the catalogue and caller-list shapes this file reads.

## The data

Every view reads data the gateways already write. No view adds a store.

- **Declared calls.** Each catalogue `Entry` carries its plugin's `calls`: `{tool|contract, verbs}`. This is the call graph as the manifests declare it.
- **Placement.** Each `NodeCatalogue` lists the tools a node serves, each verb's level, and each build with `up`. `connected` says whether the link to that node is up.
- **Admission.** `<run>/callers/<service>.json` lists who may call each service. It is the declared graph cut by levels and grants.
- **Traffic.** The usage log counts each call by tool, verb, surface and caller plugin. A plugin-to-plugin call over a socket bypasses the gateway, so the caller's SDK counts it (§ Read API).

## The views

1. **Dependencies.** One node per plugin, one arrow per declared call, labelled with its verbs. A contract call draws an arrow to each provider. A soft call is dashed. A call that resolves nowhere is red, because the plugin is refused for it.
2. **Placement.** One column per node, with the tools it serves inside. A face shows on the node that lists it, linked to its host. A tool on several nodes shows on each. Private verbs show the nodes their host grants.
3. **Force.** The dependency graph laid out by force, edge weight from traffic over a window. It answers which plugins carry the load and which declared calls nobody makes. An arrow with no traffic in 31 days is a candidate to drop from `[[calls]]`.

## Home

The Trilium fleet status page holds the three views (`awm/services/trilium/awm/trilium/board/`). Telemetry on alcor pushes the roster, the edges and the `mesh` there: each node's catalogue cut to what alcor sees, the calls between plugins, and the faces each node reaches. The page draws static SVG from the push. **CAUTION** The page runs no timer, so the force view relaxes only on a drag.

## Read API

1. `gateway catalogue`, a plugin-facing verb, returns `catalogue.json` as the node sees it.
2. Each node's telemetry part reads it with each hello and tools read. It reports its own entries with public verbs only and no socket paths, beside `gateway usage`'s `calls` over 31 days. The roster keeps each node's last report and merges them with alcor's own catalogue for the push.
3. The SDK (0.3.2 on, Rust and Python) counts each call it makes by callee tool, verb and outcome, and sends the counts as `usage` frames on its control connection. The gateway logs each under the callee's plugin, with the caller plugin as `name`. A plugin pinned to an older SDK sends no counts, so its calls show as unused.

Gotchas for the build:

- A node sees only the peers it has edges to, and each peer's catalogue cut for it. alcor's merged view is the union, and a private verb shows only where a grant lets alcor see it.
- A sleeping node keeps its last catalogue with `connected:false`. Draw it greyed, never missing.
