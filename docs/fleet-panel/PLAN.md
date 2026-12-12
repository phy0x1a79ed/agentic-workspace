# Fleet panel: backend and frontend build

## Context

Tony and I walked the Control panel redesign as a dfs-interview and settled it in an accepted wireframe (https://claude.ai/artifact/4UaCQZj4v18PiffhhH5W1C, file docs/fleet-panel/wireframe.html). Each decision is in docs/fleet-panel/DECISIONS.md. This plan builds it live: the backend that feeds session cards, private sessions and node metrics, then the two Trilium notes and the Trilium shell tweaks. The scope is awm/fleet-panel on feat/fleet-panel.

## What you said

> I think the abstraction into tasks added extra complexity that is not really needed. ... We could just have one list that is filtered.

> every session gets a card, and then the card has information related to like the session. Then there's multiple ways to like organize and filter cards, which would be like per node or by status.

> I think the show and hide private sessions needs to be somewhat subtle

> private still needs to work as is currently. just that trillium becomes privy.

> I wanted the status cards to be a separate page from the sessions. For the session cards, let's do full width, single column vertical scroll, but with the sections clearly marked.

> For the per node status cards, I wanted them to be in the style of the desktop widgets on Capella.

> loads locally hold record, but only send update (catchup) over network when the page is visible -> prevents constant input/uipdate

> If I click on a note twice, it should go to the previous tab rather than opening a new one. Also, I'd like for the main nav bar to be hidden in like maybe a button, and then for the notes tree to also hide until I mouse over, or mouse gets near the left.

> and maybe a 1-minute auto hide on no activity on the page.

> live ssh connections

## Issues

- I1. A board card is a task that several sessions attach to, so the panel shows sessions twice and needs join, fold and claim machinery.
- I2. Seats and sessions started without a card never appear on the board.
- I3. Private sessions leave their node only as a forget, so the board deletes their cards (roster-truth, 46085332).
- I4. No node collects CPU, RAM, temperature, GPU, disk or network figures.
- I5. Plugins and services render as two near-identical grids that hide the one cell that matters.
- I6. The Control panel header carries a search box Tony never uses and controls that do not fit.
- I7. Trilium opens a duplicate tab when a note that is already open is clicked again.
- I8. The launcher bar and note tree take space from every note.
- I9. The roster reports genai and productivity up on shogun, though edges.yml hosts them on alcor.
- I10. The scope's branch is 229 commits behind dev and lacks roster-truth.

## High-level goals

- G1. Show every session as one card, organized by status or by node.
- G2. Let Trilium see private sessions while every other reader keeps today's privacy.
- G3. Show how the fleet is doing on its own page: problems first, then each node's live machine figures in the style of the capella widgets.
- G4. Send machine figures over the network only while someone is looking.
- G5. Give notes the whole window in Trilium.

## Acceptance criteria

- Every live session on a reporting node, seats included, has exactly one card on the Control panel. A /clear keeps the card. A retire moves it to Ended.
- Sections switch between Needs you / Working / Idle and one section per node. Ended pages in at the bottom.
- A private session's card appears only after the reveal, with a dashed outline. It hides again after 60 s with no page activity or when the page goes hidden. `telemetry nodes` called by anything but operations and the vault push still omits it. `reflection list_other`, search and peer reads still hide it.
- The session drawer carries asking text, approvals with Approve/Reject, seat model/effort/refresh, Remote Control switch, todos, one claude.ai link and a two-press Retire.
- The Fleet status note shows a verdict line, a problems list, one aligned node card per node (CPU, network, disks, accelerators), singletons from edges.yml with health, live SSH connections per HPC host and node, and the merged plugin grid behind a click.
- While the Fleet status note is hidden, no metrics request leaves the browser. On becoming visible, one request returns the backlog since the last sample.
- Opening an already-open note focuses its tab. The launcher folds behind one button. The tree slides in from the left edge and can be pinned.
- The roster no longer reports a singleton up on a node that is not its host.
- `cargo test` passes for operations, telemetry and the gateway loader. pytest passes for the trilium board tests. devcheck browse.py passes on a scratch vault.
- The change is live on every node, and Tony sees it in his browser.

## Tasks

- T1. Merge dev into feat/fleet-panel (G1, G2)
- T2. Hold private sessions in the roster behind a Trilium-only view (G2)
- T3. Ship the private-sessions change on its own train (G2)
- T4. Compact
- T5. Make each card a session in operations (G1)
- T6. Rewrite the vault writer for session cards (G1, G2)
- T7. Sample node figures locally and serve the backlog on request (G3, G4)
- T8. Add the alcor metrics route (G3, G4)
- T9. Stop off-host singleton copies reading as up (G3)
- T10. Build and test the backend on altair (G1, G2, G3, G4)
- T11. Commit a checkpoint
- T12. Compact
- T13. Rebuild the Control panel note (G1, G2)
- T14. Add the Fleet status note (G3, G4)
- T15. Add the Trilium shell tweaks (G5)
- T16. Rewrite the board tests and devcheck for the new pages (G1, G3, G5)
- T17. Commit a checkpoint
- T18. Compact
- T19. Ship to every node and check it live (G1, G2, G3, G4, G5)
- T20. Simplify
- T21. Draft the doc updates
- T22. Debrief

## Approach by task

### T1. Merge dev into feat/fleet-panel

Layer: git. The branch forked from an old release and lacks roster-truth (46085332), which T2 builds on. Merge dev into the scope branch. The branch holds only docs/fleet-panel, so conflicts are unlikely.

Removes: none, merge only.

Gotchas: commit the docs first so the merge never runs over uncommitted work. Confirm 46085332 is an ancestor afterwards.

### T2. Hold private sessions in the roster behind a Trilium-only view

Layer: telemetry node part, roster and alcor push, plus operations. Follow docs/fleet-panel/private-sessions-plan.md T1 to T3. Drop its T4, the restart-blank check, because the 5-minute resync already repairs it. The node part sends a private session in full with `private: true` instead of a forget. The roster stores it flagged. `nodes_view` takes an include-private switch, used only by `ops_push` and by calls from operations. Stream payloads name no private session. Operations stops dropping private card writes and stops sending their requests to a DM.

Removes: the Forget item, the `forget` event and operations' `session_forget` delete path.

Gotchas: deploy nodes first and alcor last, because an old node sending a forget to a new alcor fails its report. Usage counts skip flagged sessions. The telemetry describe baseline in docs/plugin-redux/ports/baseline changes if a verb signature changes.

### T3. Ship the private-sessions change on its own train

Layer: release. Run the `release-train` skill: feat to dev, then the release train with restarts of telemetry-node on every node first, then telemetry and operations on alcor. Check the board shows a private card again.

Removes: none.

Gotchas: the board is still task-shaped here, so a private session appears only once it has a card. That is the old behaviour, and it is enough to prove the data path.

### T4. Compact

Handoff: T1 to T3 landed, with the commit and release shas. The roster now carries private sessions behind the include-private view. Next is T5. The decisions live in docs/fleet-panel/DECISIONS.md. The survey facts that matter for T5: the card-to-session link is `sessions.task_id` in core/plugins/operations/src/store.rs, `hook_session_clear` in front.rs carries a /clear onto the old card, the roster's states are working, blocked and done, and `agent_card` makes a sessionless New-agent card.

### T5. Make each card a session in operations

Layer: the operations store and front (core/plugins/operations/src). A card's key is the first session id of a /clear lineage. `hook_session_clear` keeps carrying the key forward. Every roster session gets a card on first sight, seats included. The section follows the session state: blocked to Needs you, working to Working, done to Idle, gone or retired to Ended. Plan, todos, approvals and needs attach to the card through the session id. New agent and the note bot button stop making a placeholder card. The order passes the source note into the start, and the session's card picks it up. request_human always lands on the card. Migrate the store once, and import the open task cards as session cards, per the build-for-end-state rule.

Removes: the task kinds, `parent_task`, `folded_into`, session roles, `task_join`, `task_attach`, `task_sessions`, `task_session_end`, `claim_task` role logic, `card_or_open`, `agent_card`, the cardless-session DM path, the Stale section and the close-card route.

Gotchas: a resumed retired session starts a new job and so gets a new card, which is intended. Cards for sessions that never report need no handling now that orders make no placeholder. Warm spares stay off the board, as today. The tests in core/plugins/operations/tests/it (board.rs, store.rs, front.rs) pin the old task model, so rewrite them against the new rules rather than patching.

### T6. Rewrite the vault writer for session cards

Layer: the trilium board writer (awm/services/trilium/awm/trilium/board: writer.py, render.py, ids.py, ops.py). One note per card, under section folders for needs, working, idle and ended. Labels carry the card key, node, section, private, seat and timestamps. The record child carries asking text, approvals, plan, todos, seat settings and the Remote Control link. The roster note keeps nodes, services, plugins, seats and singletons, and drops each node's session list.

Removes: the fold and forget branches, the `taskId`, `peer` and `cardKind` labels, the sessions list in the record, and node session lists in the roster note.

Gotchas: the vault already holds task-shaped cards. Re-render them once from the migrated store. tests/test_board.py and test_board_ops.py pin the old labels.

### T7. Sample node figures locally and serve the backlog on request

Layer: telemetry-node (core/plugins/telemetry/src, new metrics module, started from `run_node`). Sample once a second into a ring buffer of a few minutes: CPU, RAM, CPU temperature, each GPU's use, VRAM and temperature, each disk's free, total, read and write, network down and up, the adapter IP, and the node's SSH connection states. Read /proc and /sys/class/hwmon on Linux. Read GPUs with nvidia-smi or rocm-smi when present. On WSL, run one long-lived powershell.exe child that prints Windows performance counters (GPU engine use, adapter memory, Windows drives, disk rates) as JSON lines. Every probe degrades to absent. Serve a new node tool, not named telemetry, with one verb that returns samples after a given time and holds up to about 25 s for the next one when asked.

Removes: none, new code.

Gotchas: a node-side tool cannot share the telemetry manifest, because the loader refuses a plugin whose tool a singleton host owns, so the verb goes on telemetry-node's manifest. The WSL child must die with the service. Sampling is the one timer in the design: CPU has no event source. Keep the sampler cheap: one /proc read per source per second, no subprocess per sample.

### T8. Add the alcor metrics route

Layer: the operations HTTP server (core/plugins/operations/src/server.rs). Add one route shaped like the agent route: it passes the device check, then calls the node tool's verb on the named node and returns its samples. The page calls it once for the backlog, then repeats the call while visible. Each call holds server-side until a sample arrives, so the page runs no timer.

Removes: none.

Gotchas: read the CORS and approval gating in the headers middleware before adding the route. The 130 s singleton door caps a hold, so keep each under 25 s. A node that is down answers with an error the page shows as "no report".

### T9. Stop off-host singleton copies reading as up

Layer: the telemetry node part's service report (`services_and_tools` in node.rs) and shogun's install config. A service whose tool a singleton host holds elsewhere reports as off-host, not up. Read shogun's config.toml and enabled.json. If genai and productivity run there for no reason, exclude them.

Removes: the empty-tools-means-up special case, if the report change covers it.

Gotchas: check which plugins need genai or productivity on shogun before excluding them, because one missing need refuses a cascade. The Fleet status problems list reads this field.

### T10. Build and test the backend on altair

Layer: build. Run cargo test for operations, telemetry and the gateway loader on altair, and pytest for the trilium board tests. Run the operations and telemetry integration tests.

Removes: none.

Gotchas: never start or wake capella for builds. Keep the altair build cache under 100 GB.

### T11. Commit a checkpoint

Commit T5 to T9 on feat/fleet-panel and push.

### T12. Compact

Handoff: the backend is built and tested on the branch, not yet shipped. Next is T13. The page contract: card notes and their labels from T6, the roster note, and the metrics route from T8 with its request and response shape. The wireframe at docs/fleet-panel/wireframe.html is the visual and behavioural reference. The frontend survey facts: assets live in awm/services/trilium/awm/trilium/board/assets, install.py embeds lib.js into every script, a test bans timers in the assets, and browse.py selectors break with the redesign.

### T13. Rebuild the Control panel note

Layer: board.html and board.js, with lib.js kept. Port the wireframe's Control panel: the header (title, live indicator that doubles as the private reveal, 2FA pop-up, New agent pop-up), the section and filter bar, one column of cards under sticky section headers, Ended paging from History paging, and the drawer. Keep the existing approval and 2FA modals, seat flip and refresh, Retire, fitPane and the entitiesReloaded re-render. Auto-hide private cards after 60 s idle and on visibilitychange.

Removes: search and fuzzy matching, the task card code, the node cards with session lists, the services, plugins and seats tables, the divider, the inline spawn panel and the card Close button.

Gotchas: the asset test bans timers. Allow exactly the private auto-hide timeout and name it in the test. Trilium strips CSS animations under its motion setting, so keep transitions optional.

### T14. Add the Fleet status note

Layer: new render note with fleet.html and fleet.js, installed beside the board under its root note, so the writer's fence covers it. It reads the roster note for nodes, services, plugins and singletons. It calls the metrics route for each node while visible. It renders the verdict, the problems list, the aligned node-card grid in the capella widget style, singletons, the SSH table and the plugin grid behind a click. A node card's session count opens the Control panel grouped by that node.

Removes: none, new note.

Gotchas: the pull loop must stop on visibilitychange and on the note leaving its tab. Check whether the roster carries each node's release. If not, add it to the boot item in T7 or drop the release column.

### T15. Add the Trilium shell tweaks

Layer: one frontendStartup script note and one appCss note, installed like the bot button script. Wrap the tab manager's open path so an open note focuses its tab. Fold the launcher bar behind one button. Hide the left pane and slide it in from a thin edge zone, with a pin toggle remembered per browser.

Removes: none.

Gotchas: check each hook against the fork at projects/trilium (v0.105 line) before writing. If the tree click bypasses the tab manager, patch the fork instead. The edge reveal may fight Trilium's pane splitter. Test it on desktop and mobile layouts.

### T16. Rewrite the board tests and devcheck for the new pages

Layer: awm/services/trilium/tests and tests/devcheck. Update the asset-set and route assertions in test_board_ops.py for the new notes. Rewrite browse.py selectors for the new pages. Seed private, seat and multi-disk nodes in seed.py. Stub the metrics route in alcor_stub.py. Run browse.py on a scratch vault.

Removes: assertions about search, Ops grids and task cards.

Gotchas: browse.py runs in the awm-queue env against the fork's dev server on 37750. It must never touch the live vault.

### T17. Commit a checkpoint

Commit T13 to T16 and push.

### T18. Compact

Handoff: backend and frontend are committed on the branch with the shas. Next is the ship. The restart order: telemetry-node on every node, then telemetry and operations on alcor, then the trilium writer and board_install on deneb.

### T19. Ship to every node and check it live

Layer: release. Run the `release-train` skill. Restart in the T18 order. Run board_install so deneb gets the new notes. Ask Tony to hard-reload and check both notes, the reveal and the tab focus in his browser.

Removes: none.

Gotchas: alcor last among the Rust services. The vault migration from T6 runs once on the first writer start.

### T20. Simplify

Run the simplify skill over the code T2 to T15 touched.

### T21. Draft the doc updates

Correct docs/redux/queue.md R61 (cards are sessions), docs/redux/fleet.md (private view, node metrics, singleton report), the plugin contract's privacy item, and awm/services/trilium/INSTALL.md (new notes, shell script). Delete what no longer holds.

### T22. Debrief

Run the debrief skill. Post the fleet-panel discussion's closing journal per dfs-interview.

## Still unsure about

- Should private sessions ship on their own train first (T3), ahead of the rest? I recommend yes.

## Callouts

- T5 is the largest task and rewrites most of the operations store and its tests. It may split into two workers: store and front, then hooks and orders.
- Capella CPU temperature has no Windows performance counter. The WSL probe shows GPU and disk figures. CPU temperature on capella stays absent unless we read Afterburner's shared memory later.
