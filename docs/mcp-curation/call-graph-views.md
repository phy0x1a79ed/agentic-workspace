# Call-graph views

## Purpose & Contents

This file is the design of three views of the mesh: dependencies, placement and force. Wave C builds them, and one worker owns the build and its acceptance criteria. It covers what each view shows, where its data comes from, where it lives, and the read API it needs. No view code exists yet. `mesh-wire.md` holds the catalogue and caller-list shapes this file reads.

## The data

Every view reads data the gateways already write. No view adds a store.

- **Declared calls.** Each catalogue `Entry` carries its plugin's `calls`: `{tool|contract, verbs}`. This is the call graph as the manifests declare it.
- **Placement.** Each `NodeCatalogue` lists the tools a node serves, each verb's level, and each build with `up`. `connected` says whether the link to that node is up.
- **Admission.** `<run>/callers/<service>.json` lists who may call each service. It is the declared graph cut by levels and grants.
- **Traffic.** The usage log counts each call by tool, verb, surface and caller plugin. A plugin-to-plugin call over a socket logs no usage at the gateway today, so the force view needs the SDK to count calls (§ Read API).

## The views

1. **Dependencies.** One node per plugin, one arrow per declared call, labelled with its verbs. A contract call draws an arrow to each provider. A soft call is dashed. A call that resolves nowhere is red, because the plugin is refused for it.
2. **Placement.** One column per node, with the tools it serves inside. A face shows on the node that lists it, linked to its host. A tool on several nodes shows on each. Private verbs show the nodes their host grants.
3. **Force.** The dependency graph laid out by force, edge weight from traffic over a window. It answers which plugins carry the load and which declared calls nobody makes. An arrow with no traffic in 31 days is a candidate to drop from `[[calls]]`.

## Home

The Trilium fleet status page is the proposed home (`awm/services/trilium/awm/trilium/board/`). Telemetry on alcor already pushes the roster and the edges there. The push gains each node's catalogue, cut to what alcor sees, and the board renders the three views beside the roster.

**CAUTION** The board renders edge `tools` and `singletons` from today's push. Both are gone from the edge list. The view build replaces that section of `fleet.js` and `ops.py`.

## Read API

1. `gateway status` on each node already returns `links`, the state of each peer link. The view build adds a `catalogue` verb that returns `catalogue.json` as the node sees it.
2. Telemetry on alcor collects each node's `catalogue` with its roster pull, and pushes the merged set to the vault.
3. For the force view, the SDK counts each call it makes by callee tool and verb, and reports the counts on its control socket's `usage` frame. The gateway folds them into the usage log with the caller plugin.

Gotchas for the build:

- A node sees only the peers it has edges to, and each peer's catalogue cut for it. alcor's merged view is the union, and a private verb shows only where a grant lets alcor see it.
- A sleeping node keeps its last catalogue with `connected:false`. Draw it greyed, never missing.
