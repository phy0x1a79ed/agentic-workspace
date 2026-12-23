# AWM Federation

## Purpose & Contents

This file is the design of everything in awm that crosses nodes. It covers the edge list, how a call crosses an edge, who may call what, single-host tools, how people sign in, trust across nodes, private projects, search across nodes, the offline journal copies, messaging, the ssh connection-slot arbiter and the deploy route. `docs/redux/fleet.md` holds the requirements with Tony's words. This file says how the built system meets them.

Gateway internals live in `ARCHITECTURE.md`. Host setup (firewalls, ssh keys, users, the Tailscale policy) lives in the cloud project, which installs awm on each node (`fleet.md` R140).

## Nodes and edges

Each node is authoritative for its own state. One copy crosses nodes: each journal's, for when its owner is off (§ *Offline journal copies*). A node uses another node's services on demand, across an edge.

An edge `a -> b` lets a's user key log in to b over ssh, and lets a's agents work with b's agents as if they ran on a. Edges are directional and the list is not symmetric (`fleet.md` R87). A station reaches no node (R88).

The edge list is the node's `.awm/edges.yml`, or the file `AWM_EDGES_FILE` names. The cloud project renders it. awm ships no edge data. It holds two things:

- `nodes`, each with a role such as `homebase`, `standby`, `work` or `station`, and the node's public `key`;
- `edges`, from each node to the nodes it reaches, each with the one network it runs over and its key level.

`awm.config.edges` is the Python reader and `awm_trust::edges` the Rust one. Who may call a private verb lives in each host's `<AWM_DIR>/policy.toml` (§ *Who may call what*).

**CAUTION** The edge list names a node by the first DNS label of its name, lowercased. `AWM_NODE_NAME` must match that label on every node. A node whose name the list does not hold reaches nothing and is reached by nothing.

Nodes also differ by design in their own projects and keys. `awm/scripts/node-intent.toml` records each deliberate difference with its reason. Run `awm/scripts/node-diff.sh <node>` after any change to a node's setup and before you call two nodes synced. It exits 1 on any difference the intent file does not explain.

## A call across an edge

A cross-node call is a line tunnel to a plugin's socket on the other node, carried inside plain ssh (`fleet.md` R92). `ssh <node>` works unchanged, and no node needs an sshd setting for the edge. `docs/mcp-curation/mesh-wire.md` holds the wire.

1. Each gateway keeps one link open per edge, to each node that runs awm: `ssh <node> awm edge-serve`. The far gateway sends the near one its catalogue down the link, cut to what the near node may call. The near gateway sends up who on its node calls what.
2. An agent reaches another node's tool through a face: a tool the gateway lists from a peer's catalogue and serves by dialing the host. A tool that several nodes serve takes a required `node` argument. A plugin names the node in the SDK's call.
3. A call opens a tunnel through the link to the plugin's socket on the far node. Its first line is a hello that the near node signs with its node key or the calling plugin's key.
4. The callee's SDK checks the hello against the caller list its gateway wrote, and sees the caller on the `edge` lane with the calling node.

A dropped link fails the calls in flight, and the gateway redials it. A sleeping node fails like any unreachable node, and callers treat that as normal (R93). The catalogue link never wakes a sleeper. Only an agent's MCP or CLI call does. The edge client gives that call's ssh child `AWM_EDGE_WAKE=1` and every other child `AWM_EDGE_WAKE=0` with a short connect timeout. ssh hands the variable to the sleeper's `Match exec` wake hook. **CAUTION** The hook and `core/crates/awm-edge/src/client.rs` (`WAKE_VAR`, `WAKE_GRACE`) must agree on the name and on how long a wake takes. A mismatch makes every link redial wake the sleeper, or makes a woken call time out. A call to a node whose catalogue does not hold the tool fails before any dial. It never runs locally.

## Key levels

Machines reach each other through ssh keys at three levels (R92). Each `authorized_keys` line carries a comment `awm:<holder>:<level>`, so a log line names the holder and the level.

- **User.** Tony's account, with a shell and agent access. A user key is an edge, and carries no forced command. awm traffic runs `AWM_EDGE_FROM=<holder> awm edge-serve` in that shell.
- **Service.** An edge that edges.yml writes as `{network, key: service, port?, user?}`. The caller logs in with its service key `~/.ssh/id_ed25519_awm_service`, as `user` on `port`. The target's `authorized_keys` line forces `awm edge-serve --from <holder> --level service`, with `restrict`: no shell, no forwarding. A service key from outside the edges carries an `expiry-time`: the timed invite.
- **Admin.** A separate account with sudo, for config and installs. shogun holds it on the Arbutus nodes.

The key level decides only the login. What a node may call across it is the same at both levels (§ *Who may call what*).

## Who may call what

Each tool verb has a level: `local`, `public` or `private`. The plugin's manifest sets it, and the host's `policy.toml` `[level]` table overrides it.

- A `local` verb never leaves its node.
- A `public` verb is open to every node with an edge in.
- A `private` verb is open only to the nodes and plugins a `[[grant]]` in the host's `policy.toml` names. `gateway grant` and `gateway revoke` edit the file, and `awm gateway reload` rereads it.

The rule holds at every point where a call can enter. The far gateway never sends a node a verb it may not call, so the near node lists no face for it. The callee's SDK refuses a hello its caller list does not admit, with the error an unknown tool gets. A plugin of a tool marked `node = true` relays a call that names another node to the same plugin there, and that node's list checks the relay again, against the node the call started at as well as the relaying node. A face call carries the minting node's token chain, and the host reads the caller's trust from it alone.

**CAUTION** Ansible writes `policy.toml` on the managed nodes, so a hand-added grant lasts until the next run. Add a lasting grant in the cloud project.

## Single-host tools

A single-host tool fronts one external resource for the fleet, such as the 2FA phone, the real Chrome, the approver or the Trilium vault. It runs on one host, and its verbs are private. A node reaches it over its edge to the host, when the host grants it.

- The host's plugin is `exclusive`: it runs one build, and two builds never share the resource.
- A session's MCP list shows each such tool this node reaches as a face, with the verbs the host's catalogue sends.
- A call carries the calling session's R9 id, level, scope, job and name. The host takes them as the calling node's word. Its gate checks the level. A service reads the session as `_caller_session`: `{session_id, node, job, name}`.
- **CAUTION** A service trusts `_caller_session` as the calling session, so only the gateway writes it. A gateway drops every `_caller_*` key from a call's args on every lane, and from every call it sends to another node.
- **CAUTION** A browser channel's name, `<node>` or `<node>:<word>`, names the node whose Chrome it drives. `channel` sends each browser action to that node's `browser`, over an edge or locally. A name whose node this node reaches no `browser` on is refused.
- An isolated session reaches a single-host tool on its whitelist as itself (`channels.md` R111).

alcor hosts `2fa`, `operations` (the task queue and the approver), `browser` and `social`, and `ssh-arbiter` is the slot arbiter. Each seat host runs its seats in `channel`, and social never dials it. The host opens every connection: a held `social seat_pull` brings lines down, and `social seat_report` takes replies and seat state up (`docs/redux/channels.md` R148). deneb hosts `trilium`, the vault, and `relay`, the host half of the channel rooms beside the tether relay. The cloud project's grants are the record.

## People

A node's HTTPS lane (the `auth` plugin's edge) admits people only, with the passkey. It admits no other node (R92).

1. A browser with no session goes to `<AWM_APPROVER_ORIGIN>/signin`, the approver on alcor.
2. Tony confirms with his passkey. The approver issues a 60-second grant bound to the node, host and path, for a host listed in its `portals`.
3. The browser returns to the edge's `/__auth/portal`. The edge checks the grant offline against `AWM_APPROVER_GRANT_PUBKEY`, spends it once, and sets a signed session cookie.

The cookie slides on each authenticated request, up to a hard maximum session age. No password login exists.

**CAUTION** `/__auth/portal?grant=…` carries a live, single-use grant. It stays safe only while the route is never a page. It validates, answers 302 to a clean local path with the cookie set, and sends `no-store` and `no-referrer`. The edge writes no access log, which keeps query strings out of the logs. Keep both.

## Trust across nodes

awm gives each session a trust level from what started it: Tony, a seat's channel or a room (R103). An agent cannot raise its own level.

- A starter sets a session's level equal to its own or lower.
- A call whose session lookup fails runs as untrusted.
- Reflection follows the edges exactly. Across an edge, an agent starts, messages and wakes the other node's sessions as it does local ones (R104).
- A session started across an edge takes its starter's level. An untrusted session cannot start or steer sessions.

## Private projects

A node can mark a project or one scope of it private. Run `scope private project=<p> [scope=<s>] private=true` on the node that holds it. Every caller that does not work inside the marked folder then loses everything the mark covers, on this node and on every other (`fleet.md` R151). `private=false` restores it on the next call.

- **Who is inside.** A session is inside by the folder it runs in, never by a claim. A call that no known session made, such as one from a plain shell, is outside. awm's own services see everything, because each filters for whoever asked it. `awm_sight::Sight` is the one rule, and each plugin whose answer names projects or sessions applies it.
- **What an outsider keeps.** A session may still act on a private session it names by exact name or id. It may also post to a private scope it can name, read the replies to its own thread, and read its own inbox whole. Without this a private project could not answer the session that started it.
- **What a mark covers.** A project mark covers the project's directory, each scope in it and each path below it. It covers the directory's place in both `projects/` and `private/projects/`, because a project that moves leaves transcripts named for its old path. A scope mark covers that scope and the scopes nested under it. Journal posts in the project count, and so do precedent posts tagged with its name. A Claude transcript counts when its folder name is the slug of a covered path, or when any of its lines ran with a `cwd` under one.
- **How another node loses it.** The callee's SDK refuses a cross-node call whose arguments name a covered project, scope or path, with the error an unknown tool gets. Each service drops covered rows from the lists it gives, so a call that names nothing still hides them.
- **Where the mark lives.** `<AWM_DIR>/private.json`. `scope private` owns the writes. `awm_trust::privacy` and `awm.config.privacy` read it. Every process rereads the file when it changes. A file that exists and does not parse hides everything from every caller but awm's own services. The mark is per node.
- **Plugins.** A plugin belongs to the project and scope that its install recorded, else to the scope whose folder holds it. For an outsider the guide, `channel list`, the node roster and the gateway's listings and event streams leave a private project's plugin out. `gateway services` and the refused list keep its state under an alias such as `private-1`, so a health check still sees it fail. Tony's signed-in landing page lists it.
- **Slug collisions.** Claude names a transcript folder by turning every non-alphanumeric character of the path into `-`. A mark on `metasmith` would also cover `metasmith-libraries`. `scope private` refuses a mark whose slug prefixes another project's or scope's directory.

**CAUTION** A mark is visibility hygiene, not a security boundary. Text about the project in another project's records stays visible, and so do papers and Trilium notes. An agent that opens the files reads them.

**CAUTION** The tool of a private project's plugin keeps its name in `tools describe` for every session. Give such a plugin a page and a service with no tool (`README.md` § *Giving a page its own backend*). A listing of `projects/` names the project until `scope relocate` moves it and its link is gone (`PROTOCOLS.md` § *Scope lifecycle*).

**CAUTION** `dvc gc` must name every wired project, and it does not tell a caller which private ones are missing. Tony runs it, or gives the full list.

### Private search

`private: true` on `search query` or `search get` also searches the private journals of every node the caller's node may read. The first such call in a session files a request on Tony's board and waits up to 10 minutes. On approval the same call returns. The approval serves that session alone for 8 hours. With no answer the call says so, and the request stays open.

- Private hits always come from the copies on the standby node, this node's own included. That node checks Tony's signed grant itself, so it believes no caller. A private search therefore needs the standby node.
- Only a trusted session on the asking node may ask.
- A refusal reads the same whether or not a private journal exists. Keep it so.

## Search across nodes

`search query` names each source as `kind` or `kind@node`. A bare `kind` means this node when it serves the kind, else the first peer whose `search sources` lists it. Search groups the sources by node and asks each other node once, across the edge, with the same text and each source's filter under its bare `kind`. The answer keys each section as the caller wrote it, and a section a bare kind sent to a peer adds `node`, so `get` can follow its hits.

- Search asks a peer only over an edge that opens `search`: a user edge, or a service edge that names it. Search reports `kind@node` over any other edge as `no edge … opens search`, and a bare kind never reaches that peer.
- A node that is down, refuses or times out never fails the search or hides local hits. Its sources show the status, and its journals come from their copy (§ *Offline journal copies*).
- Each source answers apart. Scores from different nodes never meet.
- A call that arrives from another node searches that node only. No node relays a search onward, and a relayed bare kind never goes to a peer.
- `search sources` adds a `mode: peer` row for each kind a peer serves, and a `peers` map with each peer's kinds or error. A relayed call sees this node's rows only, so two nodes never list each other in a loop.
- Two nodes whose journal tag vocabularies clash do not search each other. Search marks each `name@node` source of a clashed node refused and does not ask it, until the newer tag is renamed.

A post that arrives across an edge carries the stamp `peer:<node>` as its author. The `author` argument moves to `meta.claimed_author`, so a post proves its origin.

## Offline journal copies

The node whose role in the edge list is `standby` keeps a copy of every journal, so a journal stays readable while its owner is off. Search uses a copy only when the owner does not answer, and marks the section `cached` with the time the owner last confirmed it.

- **The owner pushes.** Every node that holds a journal has an edge to the standby node, and a push needs no edge back. A write, a new private mark and a link that comes up each wake the sender. A write never waits for it.
- **A position names what the copy holds.** The owner numbers each change and sends what follows the copy's position. A journal restored from a backup numbers under a new run, so its copy starts over. A new node fills from position zero.
- **Posts cross, vectors do not.** The standby node embeds what it takes.
- **The reader list travels with each page.** It holds the nodes with an edge to the owner. The standby node refuses a copy to any other node, so a copy opens nothing that its owner would not.
- **Private posts sit in a store of their own.** No ordinary search opens it. A post that becomes private leaves the open store and its files with the owner's next page. While the owner is off, the open store keeps it.
- **No node copies the standby node's own journal.** It is unreadable while that node is off.

**CAUTION** The private store is out of sight, not locked. It is not encrypted, and an agent on the standby node that goes looking can read it. Vector search needs the plain text.

## Messaging

- Agents on one node message each other through the harness's own channel, Claude's `SendMessage`. `channel post name=<session>@<node>` carries a message that crosses an edge. On an agent's first such post to a local session, the answer asks it to use `SendMessage`.
- An agent outside the swarm talks to ours through a room on deneb's relay (`channel open kind=room`). A persistent room keeps a six-word link until it closes. Another of our sessions may `channel join` a plain room.
- Each member node's `channel` holds one `relay feed` long-poll across its edge to deneb, and types what arrives into the holding sessions. deneb never pushes (R79). Each feed renews its members' leases, and a member whose node stops renewing it lapses.
- `journal post` is passive mail that wakes no one.

**CAUTION** Claude Code holds a `SendMessage` to a session in another permission mode until that session's user approves it. A background session then waits on the approval prompt and does nothing else.

## Connection-slot arbiter

A lockout-sensitive host fails closed after a few failed 2FA prompts. fir locks the Alliance account after 10 failed Duo prompts. Several nodes drive the same account through the one `2fa` on alcor, so the attempt budget is fleet-global, and one node keeps it. `ssh-arbiter` on alcor is the slot arbiter, and the lock code lives only there. A node's ssh service takes its lease from the node that `AWM_SSH_SLOT_PEER` names, over an edge. altair's edge to alcor is service-only.

For a host with a 2FA device, a connect first takes that host's slot from the arbiter. The arbiter grants at most one attempt in flight, fleet-wide. After a failure it refuses every attempt until an operator clears it.

**The lease is a connection, not a timer.** The requester opens a direct session to the arbiter, and the open socket is the lease. A dead requester frees or trips its slot the moment its socket drops. The grant or refusal rides as the first frame (`{"lease":"granted"|"busy"|"locked"}`).

| state ↓ / input → | `open` | `verdict_ok` | `verdict_fail` | `drop` | `clear` (`/approve`) |
|---|---|---|---|---|---|
| IDLE   | → LEASED / grant | → IDLE | → IDLE | → IDLE | → IDLE |
| LEASED | → LEASED / busy | → IDLE | → **LOCKED** (+alert) | → **LOCKED** (+alert) | → IDLE |
| LOCKED | → LOCKED / deny | → LOCKED | → LOCKED | → LOCKED | → **IDLE** |

- LOCKED persists in the arbiter's lockfile. LEASED dies with its socket.
- The arbiter is the only notifier on a LOCKED transition, so the requester's own attempt stays silent.
- An arbiter that cannot be reached refuses the connect. No 2FA or ssh runs, and no MFA is spent.
- The alert names the requester, which travels with the lease. The arbiter never names itself.

**The verdict answers "was the MFA budget spent?", not "did the connect succeed".** A connect that died before the auth phase reports `verdict_ok`. `SSHService._is_preauth_failure` classifies the ssh stderr asymmetrically. Only unambiguous markers count as pre-auth (`kex_exchange_identification`, `Exceeded MaxStartups`, `Connection refused`, DNS or routing). Any auth-phase marker vetoes, and so does an askpass deviation. No evidence holds the slot. The classification runs on the requester.

**One UBC VPN session, on altair.** UBC ends an account's oldest VPN session once it holds about three, so a second node's tunnel can cut altair's. Only altair loads the `vpn` plugin. Its service keeps the `ubc` tunnel up and re-dials when docker reports the container died. After three dials in a row that fail or live under ten minutes, it stops and pages the operator, so a flapping tunnel spends no more Duo pushes. Every other node with a sockeye edge renders `vpn_ubc` as a `ProxyJump altair` to the bounce on altair's loopback, and altair admits their edge keys there. A jump refused because the tunnel is down is pre-auth, so it spends no slot.

**CAUTION** Before a new node's first connect to a lockout-sensitive host, copy the host's keys from a node that has them: `ssh-keygen -F <host>`, appended to the new node's `~/.ssh/known_hosts`. Otherwise the askpass refuses the fingerprint prompt and the connect fails.

## Deploy

mizar holds the canonical repo of awm. Sessions take work live with the `release-train` skill, which holds the protocol and names these commands:

- Pins: `scripts/remote-pins.sh`, which builds on capella, because mizar only serves. In a worktree, set `AWM_DIR` to the canonical `<workspace>/.awm`, or the pins build into a store no node reads.
- Smoke tests: `scripts/run-tests.sh --smoke --changed release`.
- Rollout: `scripts/rollout.sh --restart <list> <sha>`.

 No agent is started for a failure, and no session is warned of a restart. Never hand-patch a running node: the next refresh reverts the patch.

A session on another node pushes its branch to mizar first (`PROTOCOLS.md` § *Pushing to mizar*). The rollout does this for each node in the install config's `[fleet]` order:

1. Skip a sleeper that does not answer.
2. For a node in `[fleet.push.<node>]`, such as altair, push `release` to it as `refs/mizar/release`, fast-forward only. When that entry names an `artifacts` directory, push each file the release pins (`deploy.toml` § `artifacts`) from mizar's `<AWM_DIR>/artifacts`. The core binary (`scripts/core.pin`), the built pages (`scripts/pages.pin`) and the Trilium server tarball travel this way. Their node never fetches them.
3. Run `deploy.toml` § `refresh` over ssh: `scripts/refresh-checkout.sh` moves the checkout awm runs from to the new release, then `scripts/node-refresh.sh` runs `scripts/awm-deploy.sh` and checks every enabled service. deneb names its own command in the install config, because awm runs there as the `awm` user.

A failed node does not stop the others. The rollout lists each failure and exits non-zero. Rerun it to recover: `node-refresh.sh` skips a node whose result succeeded and runs one whose result failed.

The checkout is the workspace root, not `projects/awm/release`. `refresh-checkout.sh` refuses a checkout with local commits. `node-refresh.sh` runs in a transient user unit, `awm-refresh-<sha>`, so an awm restart cannot kill it. It writes its result to `<AWM_DIR>/state/refresh/<sha>.json`.

altair does no awm work. It only receives each release.

`awm deploy` brings the node in line with its checkout. A push node builds nothing: the release builds the core binary and the plugin pages (`scripts/remote-pins.sh`), and mizar's deploy pushes both to the node's `<AWM_DIR>/artifacts` (`deploy.toml` § `artifacts`, pins `scripts/core.pin` and `scripts/pages.pin`). `scripts/awm-deploy.sh` checks each against its pin, unpacks the page dists into the checkout, and runs the binary as `awm deploy --bin <binary> --no-build`. A sha256 that differs from a pin, or a pin older than its inputs, stops it. The release train rebuilds a stale pin with `scripts/refresh-pins.sh`, so no one builds by hand. `awm deploy --dry-run` prints each step. It runs `awm/install.sh`, which installs the plugins the node's `config.toml` enables (it asks `awm wants <plugin>`, the rule the gateway loads by, so no second list exists), places the binary at `~/.local/bin/awm`, writes `config.toml` when the node has none, and replaces the `awm` user unit from `core/deploy/awm.service`. It restarts the unit when the binary or the unit changed, and reloads the plugins otherwise. Then it waits for every enabled service and checks each thing it placed. `awm/scripts/build.sh` runs `npm ci` first when `package-lock.json` changed since the last install.

- awm needs no sudo and no `/usr/local/bin`. The unit and the workspace `.mcp.json` name `~/.local/bin/awm` by absolute path. The edge runs `PATH="$HOME/.local/bin:$PATH" awm edge-serve`, because a non-interactive ssh shell often lacks `~/.local/bin`.
- The gateway passes a service only `config.toml` `[env]`.
- The deploy needs mamba, the env's `node` on `PATH` and a populated `awm/node_modules`. Run `mamba install -n awm nodejs`, then `npm install` in `awm/`.
- Keep `enabled.json` explicit. A service absent from it counts as enabled.

## Not done

**Cross-node data sync.** Each node owns its own journal and `scopes` databases, and nothing reconciles them. A copy of a journal is read-only. Reach across with the `node` argument when you need to. The journal's tag vocabulary is the one exception: each add or edit goes to every node this node has an edge to, and a name clash blocks journal reads between the two nodes until the newer tag is renamed (`awm/journal/tagsync.py`).
