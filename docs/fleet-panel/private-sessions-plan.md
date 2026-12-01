# Private sessions back on the Trilium board

## Context

This morning's roster-truth change (merge 46085332, 04:16 local today) made a private session leave its node only as a "forget". The alcor roster drops it, operations deletes its cards, and Trilium shows nothing. Tony wants Trilium to see private sessions in full. Every other reader keeps today's privacy exactly.

The roster, operations and the vault push all live on alcor. Trilium lives on deneb, which hosts only singletons (trilium, relay, zotero) and runs no gateway and no agent sessions. Alcor reaches Trilium two ways: the roster's own push of nodes and sessions (the Ops page) and operations' board cards.

## What you said

> recebt change hid private sessions. this was a bad idea. Can we show private sessions on trillium?

> (Answer to "how much should the board show") Full card.

> private still needs to work as is currently. just that trillium becomes privy.

> T4 makes me nervous

## Issues

- I1. The telemetry node part sends a private session to the roster only as a forget, so the roster never holds what Trilium needs.
- I2. The roster answers the forget with a `forget` event, and operations then deletes every card that held only that session.
- I3. Operations drops every card write from a private session, so the session never gets a card.
- I4. A private session's request_human goes to a DM instead of the Needs-you column.
- I5. A node part that reports just after its gateway restarts can send an empty session list, and the roster then empties the node until the next resync up to 5 minutes later. Altair showed this at 11:37 UTC today.
- I6. The plugin contract (Peer calls, item 6) says a private session reaches no reader off its node, which stops being true.

## High-level goals

- G1. Show private sessions in Trilium exactly like any other session.
- G2. Keep privacy working as it does now for every reader except Trilium.
- G3. Stop a gateway restart from blanking a node's sessions in Trilium.

## Acceptance criteria

- A session in a private project gets a Trilium card with its name, needs text, plan, todos and RC link, and appears on the Ops page.
- `telemetry nodes` called by anything other than operations omits it, and the usage counts skip it.
- No `telemetry/sessions` or `telemetry/roster` stream payload names a private session.
- `reflection list_other`, search and every other peer read still hide it, unchanged.
- The cch `private` verb and the `private` flag on cch rows and events stay as they are.
- After a gateway restart on a node, its sessions stay on the board without a gone-then-live flicker.
- `cargo test` passes for the telemetry and operations crates. pytest passes for the trilium board tests.
- The change is live on every node.

## Tasks

- T1. Hold private sessions in the roster behind a Trilium-only view (G1, G2)
- T2. Feed private sessions to the board through that view (G1, G2)
- T3. Let private sessions write cards in operations (G1)
- T4. Stop a node part from reporting an empty session list while its gateway is still starting (G3)
- T5. Build and test on altair (G1, G2, G3)
- T6. Commit a checkpoint (G1)
- T7. Compact
- T8. Ship to every node and check Trilium live (G1, G2, G3)
- T9. Simplify
- T10. Draft the doc updates (G2)
- T11. Debrief

## Approach by task

### T1. Hold private sessions in the roster behind a Trilium-only view

Layer: telemetry, the node part (`node.rs`) and the roster (`roster.rs`, `alcor.rs`). The node part sends a private session in full, with `private: true`, instead of a forget. The roster stores it flagged. `nodes_view` gains an include-private switch. The vault push (`ops_push`) and calls from operations use it. Everything else gets the filtered view. The `sessions` stream emits nothing for a flagged session. The `roster` stream still says `sessions` changed, which names no one. Usage counts skip flagged sessions. A session that turns private mid-life emits one last `forget` on the stream, so other subscribers drop it. `Item::Forget`, `Hello.private`, the `forget` function and its `forgotten` set go.

Removes: `Item::Forget`, `Hello.private`, the `forgotten` set, and the hidden/shown partition in the probe.

Gotchas:
- Operations and telemetry are both singletons on alcor, so the operations call is local. Gate on a local caller whose `Call.plugin` is `operations`. Confirm the gateway stamps `plugin` on a plugin-to-plugin call. Fail closed: an unknown caller gets the filtered view.
- alcor parses `items` as a strict `Vec<Item>`. A node on the old build that sends `Forget` fails its whole report on a new alcor. Ship the nodes before alcor.

### T2. Feed private sessions to the board through that view

Layer: operations (`service.rs`, `store.rs`). Run `reconcile` on each `roster` change that names `sessions`, sharing the one `nodes` call that `join_session_details` already makes. Private sessions then go live, get renamed and go away without a stream event. Drop the `forget` arm in `on_session_event` and `Store::session_forget`. Keep the board writer's `deleted` branch only if `store.rs:834` still produces it.

Removes: `Store::session_forget`, the `forget` arm, and possibly the writer's `deleted` branch and its test row.

Gotchas: `reconcile` only updates sessions already in the store. Check that a private session's first card write creates its row with node and name.

### T3. Let private sessions write cards in operations

Layer: `core/plugins/operations/src/front.rs`. Replace each `card_session` call with the plain `session` call. Delete `hushed`, `hushed_ids`, `PRIVATE`, `Outside::private`, its `HubOutside` implementation and the test stub. Make `card_or_open` return its pair again. Drop the private branch in `request_human`.

Removes: `hushed`, `hushed_ids`, `card_session`, `PRIVATE`, `Outside::private`.

Gotchas: cards the forget already deleted stay deleted. A live private session gets a new card at its next plan or `track_task`. The cch `private` verb loses its only caller and stays.

### T4. Stop a node part from reporting an empty session list while its gateway is still starting

Layer: the telemetry node part's probe (`node.rs`). First confirm the cause from altair's logs: what `list_other` returned at 11:37 UTC. If the session list comes back empty while cch reports itself not ready (`daemon.state` or `pool.loop` not up), the probe returns an error. The send loop then keeps its state dirty and retries, as it already does for a failed hello.

Removes: none. It adds one readiness check to the probe.

Gotchas: a node with genuinely no sessions must still report an empty list. The check keys on cch's readiness, never on the list being empty.

### T5. Build and test on altair

Run `cargo test` for the telemetry and operations crates on altair. Run the trilium board pytest locally. Expect about 10 minutes for the Rust build. Add one roster test row for a flagged session: present in the Trilium view, absent from the plain view, the stream and the usage count.

Gotchas: do not start or wake capella for the build.

### T6. Commit a checkpoint

Commit on `feat/board-private-sessions` with the session attribution lines.

### T7. Compact

Handoff: branch `feat/board-private-sessions` in `projects/awm/board-private-sessions` holds T1 to T4, and tests pass. Record the operations-caller gate T1 used and T4's confirmed cause. Next is T8, nodes before alcor. Execute with `reflection(verb="compact", args={followup:"continue with T8"})`.

### T8. Ship to every node and check Trilium live

Follow the `release-train` skill, with alcor last. Then check:

1. A private session shows on the Trilium board and the Ops page.
2. `awm telemetry nodes` run from a session leaves it out.
3. `reflection list_other` from mizar against its node still hides it.
4. Altair's sessions stay on the board across its gateway restart.

Gotchas: capella is a WSL guest. If it is down, set a temporary mark on a test scope and clear it afterwards.

### T9. Simplify

Run the `simplify` skill over the diff.

### T10. Draft the doc updates

Rewrite the bullets under Peer calls item 6 in `docs/redux/drafts/plugin-contract.md`. A private session reaches the alcor roster flagged. Only the vault push and operations read it, to draw Trilium. Every other read and stream leaves it out. Card writes from a private session reach the board.

### T11. Debrief

Run the `debrief` skill for the `awm/board-private-sessions` scope.

## Callouts

- Operations' own read verbs (task lists, a card's detail) answer any trusted caller. Private cards then show there too, as before roster-truth. Hiding them would be a separate change.
- Deneb is absent from the roster by design. It runs no gateway and hosts no sessions.
