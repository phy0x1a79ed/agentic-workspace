# The mesh wire (wave A2)

## Purpose & Contents

This file fixes the wire and the files of the A2 plugin mesh. The Rust SDK, the Python gatewayclient, the gateway and the edge all code against it, so a change here changes all four. It holds the file layout, the socket protocol, caller proof and caller lists, the catalogue, the edge, builds, tokens and file arguments. The identity shape is `identity.md`. The manifest schema is `awm-proto/src/manifest.rs`. Types named here live in `awm-proto/src/mesh.rs` and `awm-trust/src/mesh.rs`.

## Files

The gateway is a directory: it writes files that every plugin reads without a call. Each write is atomic (write then rename). `<run>` is `<AWM_DIR>/run`.

| Path | Writer | What |
|---|---|---|
| `<run>/sock/<service>.<build>.sock` | the service | its socket; `<build>` is `stable` or `experimental` |
| `<run>/edge/<node>.sock` | the gateway | the tunnel into one peer node |
| `<run>/gateway.sock` | the gateway | the gateway's own mesh socket: the `gateway` tool, its topics, tokens |
| `<run>/catalogue.json` | the gateway | `Catalogue`: this node's entries and each peer's |
| `<run>/callers/<service>.json` | the gateway | `CallerList`: who may call that service |
| `<run>/nodes.json` | the gateway | each node's public key, from edges.yml |
| `<AWM_DIR>/keys/node.key` | the gateway | the node key, made at first start |
| `<AWM_DIR>/keys/plugins/<plugin>.key` | install | the plugin key, made at install |
| `<AWM_DIR>/policy.toml` | the host | level overrides and private grants |
| `<AWM_DIR>/builds.json` | install and load | each plugin's stable and experimental build |

A key file is a 32-byte Ed25519 seed, base64url, mode 0600. A public key travels as 32 bytes base64url.

An external service runs as its own user, so it cannot write `<run>/sock`. It listens at `$AWM_SOCKET` when the unit sets it, else at the fixed path under its own `AWM_DIR`. It names that path on register, and the gateway records it in the catalogue.

Every socket has mode 0660, so only its owner and its group reach it. A new socket takes its directory's group when the directory is setgid, else its owner's. On a host whose external services run as other users, give `<run>` and each external socket's directory a group that the gateway's user and those users share, and make the directories setgid. **CAUTION** Without that group, the gateway cannot dial an external service and the service cannot dial `gateway.sock`, so every call between them fails at connect.

## A service's start

The gateway spawns each build of a service with today's environment plus these:

- `AWM_BUILD`: `stable` or `experimental`.
- `AWM_SOCKET`: the path to listen on.
- `AWM_PLUGIN_KEY_FILE`: the plugin's key file.
- `AWM_PLUGIN_DIR`: the plugin folder, which holds `awm-plugin.toml`.
- `AWM_BIN_DIR`: the folder a core plugin's `run.sh` runs its binary from: `<AWM_DIR>/bin`, or a kept stable build's own copy.

The service registers as today, with `socket`, `key` (its public key), `build` and `sdk` (its SDK version) added to the body. It opens the control WebSocket as today and sends `ready` with its api, and it sends `usage` there. A `usage` frame that names a `tool` is the SDK's count of its own calls: `{tool, verb, ok, n}`. It sends `answered {function}` there after each call it serves, which counts toward its build's promotion. The gateway sends `shutdown` and `notify` there. No call travels on the control WebSocket. The service listens on its socket before it registers, and removes a stale socket file first.

## The socket protocol

One connection carries one exchange. Every message is one line of JSON. A line is at most 64 MiB.

1. The caller sends a hello: `{"mesh":1, "node", "plugin", "to", "op", "ts", "nonce", "sig"}`. `to` is the service, `op` is `call`, `emit` or `session`, `ts` is unix seconds, and `nonce` is 16 random bytes base64url.
2. The caller sends the body line.
3. The callee checks the hello (§ Caller proof), then answers.

The body and the answer per `op`:

- `call`: body `{tool, verb, args, face?, stable?, token?, chain?, origin?, caller?, fn?}`. `fn` names a published function in place of `tool` and `verb`, such as the config contract's `config_get`. Only the gateway sends `fn` or `caller`. `face` is `user` for a user verb and absent for a service verb. The answer is `{ok:true, result, experimental?}` or `{ok:false, error, error_class?, status?, experimental?}`. Closing the connection cancels the call, so a caller keeps its write side open until the answer: the callee reads end-of-stream as a close.
- `emit`: body `{topic}`. The answer is `{ok:true}`, then one line per payload, until either side closes. Each build emits only on its own socket, so a subscriber opens an emit to every build that is up, and resubscribes when any of them closes. A subscriber too slow to keep up is dropped.
- `session`: body `{kind, init, token?, chain?, origin?}`. The answer is `{ok:true}` or `{ok:false, error}`. Then each side sends `WsMsg` lines, `{text}`, `{b64}` or `{close}`, until either side closes.

The callee's SDK sets the caller arguments a handler reads:

1. It drops every `_caller_` argument the body carries, unless the hello is this node's gateway's. Another node's gateway is a caller like any other: the callee believes its `caller` frame and arguments never.
2. It sets `_caller_plugin` to the caller's plugin, or keeps the one the gateway sent for a page, and `caller` to `{node, lane, ...}`: lane `local` from the gateway, `service` from a local plugin, `edge` from another node.
3. A plugin caller with no token reads as `trusted`, as the service lane does today. The caller list is its gate. A face call from another node's gateway with no token reads with no trust: the calling gateway sends every face call with a token and its first link, so its trust and session come from the minting node.
4. A call with a token reads trust, scope and session from its identity (§ Tokens).

`status` on a failed call carries the HTTP status the gateway answers an agent with: 400 for bad arguments, 403 for a refusal, 404 for an unknown tool or verb.

`experimental` is true when this build, or any build the call reached, is experimental. A callee ORs the bit of every call it made while serving the call into its answer. `stable:true` makes every SDK in the chain dial stable builds only, and pass `stable` on.

## Caller proof

The caller signs, with its plugin key, the string `awm-mesh/1\n<node>\n<plugin>\n<to>\n<op>\n<ts>\n<nonce>\n<sha256 hex of the body line>`. The gateway signs as plugin `gateway` with the node key.

The callee admits the hello when all of these hold:

1. `ts` is within 120 s of its clock, and it saw no other hello with this nonce in that window.
2. `<run>/callers/<to>.json` lists `node`/`plugin` with this public key.
3. The entry names what the body asks for: the verb of a call (its user verb when `face` is `user`), the topic of an emit, or the kind of a session. `*` names every one.

The callee answers a refused hello `{ok:false, status:403, error}` and closes. The error never names a node the callee has no edge to.

A `CallerList` is `{service, callers:[{node, plugin, key, verbs, user, emits, sessions}], relayed?}`. `verbs` lists service verbs, `user` user verbs, `emits` topics and `sessions` session kinds, each a list of names or `["*"]`. The gateway writes it from three sources:

1. Every local plugin whose `[[calls]]` names this service's tool, or a contract it implements, with the verbs, `emits` and `sessions` it names. A soft call counts.
2. Every peer plugin whose node's catalogue entry declares such a call, when the verb is `public`, or `private` and granted to that node or plugin in `policy.toml`.
3. The gateway itself, with `*` for every list: it admits agents, serves faces and relays `awm listen`.
4. For a tool that declares `node = true`, the same plugin on each peer that holds the tool, since its SDK relays a call that names another node (§ Faces item 3). It gets the verbs, as `verbs` and `user`, that item 2's levels give its node.

A peer's `emits` and `sessions`, and the near gateway's, are the streams `policy.toml` admits for that node. A stream's level is its own `[level]` entry (`"<tool>.<topic>"`), else `local` on a tool with only local verbs, `public` on one whose other verbs are all public, and `private` on any other. A whole-tool grant, or one naming the stream, opens a private stream.

`relayed` serves a tool that declares `node = true`: `[{node, verbs, user}]`, with node `*` for the public verbs and one row per node a grant names for its private verbs. A call the same plugin relays from another node, whose `origin` is a third node, reaches only what that row admits. So a relay never reaches more than its origin node could call directly.

The list carries data and the check is fixed, so a plugin on an older SDK enforces the current rules.

## Policy

`policy.toml` is the host's own file beside its plugins.

> [level]
> "relay.issue" = "private"   # a verb's level, over the manifest
>
> [[grant]]
> tool = "relay"
> verbs = ["issue", "join"]    # absent: every verb
> node = "mizar"
> plugin = "channel"           # absent: every plugin on that node

`gateway grant` and `gateway revoke` edit it. The gateway rewrites the caller lists and resends the catalogue on each change, so a revoked grant refuses the next call.

## The catalogue

`Catalogue` is `{node, nodes:{<node>: NodeCatalogue}}`. `NodeCatalogue` is `{node, connected, key, entries:[Entry]}`. An `Entry` is:

> {tool, plugin, service, sdk, manifest_hash, implements:[...], key,
>  verbs:[{name, level, user?, of?, files?}], calls:[{tool|contract, verbs, soft?}],
>  builds:[{build, version, up, socket?}]}

`key` is the plugin's public key. `socket` appears only in the local node's entries. `user` marks a verb an agent may call, and lists a user verb by its own name.

1. The local entries come from the loaded plugins and their registered services.
2. Over each edge the far gateway sends the near one its catalogue, cut to what the near node may call: public verbs, and private verbs granted to that node. A tool with no verb left is not sent. Local verbs never leave the node.
3. The far side sends the whole cut catalogue first on each connect, then the whole cut catalogue again on every change. The near side replaces that node's entries on each message, so a missed change heals.
4. A dropped edge marks the node `connected:false` and keeps its entries for the `node` enum. A call to it fails at dial.

The SDK reads `catalogue.json` before each dial, cached by its mtime. An unknown tool or verb fails before any dial. The `node` argument offers only nodes whose catalogue holds the tool.

## The edge

An edge is `ssh <node> awm edge-serve`, as today, kept open by the near gateway. It carries newline JSON frames by id: `_ws {path}` opens a stream, `_ws_send` carries one `WsMsg` into it, and `_ws_close` ends it. The far side answers with `more` frames, one `WsMsg` each, and a last frame without `more`.

1. Path `/hub/edge` opens the catalogue link. The far `edge-serve` relays it to its gateway's `/hub/edge/<near>`, with the edge token. The far gateway sends the near node's cut `NodeCatalogue` on open and on each change. The near gateway sends its `PeerCallers` on open and on each change.
2. Path `/mesh/tunnel/<service>.<build>.sock` opens a line tunnel to that socket on the far node. Each line travels as one text `WsMsg`. The far `edge-serve` finds the socket in its own `catalogue.json` and opens it only for a service with a verb above `local`. The callee's caller list admits or refuses the hello.

`<run>/edge/<node>.sock` takes the near end. A client connects, sends `{"tunnel":"<service>.<build>.sock", "wake"?: true}` as its first line, then speaks the socket protocol through it. The near gateway relays the lines and logs nothing per call. The catalogue link never wakes a sleeping node. A tunnel wakes it only when its first line says `wake` and the gateway's own process opened it. The gateway sends `wake` for an MCP or CLI call.

edges.yml keeps the nodes, each node's public `key`, and the edges. An edge is `{network, key: user|service, port?, user?}`. A service edge's forced command is `awm edge-serve --from <node> --level service`, and a user edge runs the same command with the client's own arguments. The `tools` allowlist, `singleton_doors` and `singletons` are gone.

## Faces and the node argument

1. A tool served on no local plugin, whose catalogue on one or more peers lists user verbs, gets a face: a plugin the gateway adds to its load, with `face` set to its hosts. It has no folder and no process. The gateway serves its tool by dialing the host as plugin `gateway`. The face follows each catalogue change and goes when no peer lists the tool.
2. A face of a tool on several peers takes a required `node` argument. A face of a tool on one peer calls that peer.
3. A verb of a tool that declares `node = true` takes an optional `node` argument, listing the nodes whose catalogue holds the tool. The callee's SDK relays a call that names another node to the same tool there, with the call's token chain, and returns its answer.
4. A plugin's call that names no node goes to this node when it serves the tool, else to the one peer whose catalogue holds it. A tool on several peers needs `node`.
5. A plugin fans out with `nodes_with(tool)` and one call per node. It merges the answers itself.
6. `GET /hub/session/...` and `/hub/emit/...` take `?node=`: the gateway opens the stream on that peer's socket. The far side admits the streams its policy gives the near node (§ Caller proof). They take `?stable=true` as a call takes `stable` (§ Builds item 4).

## Builds

An installed plugin, a core plugin with a pin, and an unpinned Python plugin in a git checkout each have up to two builds. Any other plugin runs one build, stable. `builds.json` is `{<plugin>: {stable:{version, ref}, experimental?:{version, ref}, uses:{<function>:n}, answered:[<function>], ok, active, pending?}}`. `ref` is the stable build's snapshot at `<AWM_DIR>/builds/<plugin>/<version>/`. The experimental build runs from the live folder.

1. Only a build with a snapshot is kept. An install takes one of the build it installs. A load takes one of each pinned core build, with the binary at `<AWM_DIR>/bin/<plugin>` when its sha256 matches the pin. It takes one of each unpinned Python plugin (`awm/services`, `awm/plugins`) whose tracked files match HEAD, keyed by the folder's git tree hash. A Rust plugin with no pin keeps none, because its binary lives outside its folder. A pre-mesh build has none, so the cutover starts every plugin with one build.
2. A new build arrives by an install, or by a release that changes a core plugin's pin version or an unpinned Python plugin's tree. It runs as the experimental build when the stable build has a snapshot, even when its tools differ. Otherwise it replaces the stable build, and the plugin runs one build. The stable twin serves only the services and tools its own manifest declares, so a `stable` call to a tool only the new build serves is refused with 503 naming the tool. A build already on trial gives way to the new one, and the stable build stays.
3. The supervisor runs both builds of a plugin that is not `exclusive`, under the instance keys `<service>` and `<service>.experimental`, each on its own socket. An exclusive plugin runs only the build `active` names, and keeps the other stopped. A `stable` call to it while the experimental build is active is refused with 503, and the refusal names `gateway stable`. Only a trusted caller switches it.
4. A call or stream goes to the experimental build when it is up. One that says `stable` goes only to the stable build, and is refused with 503 while only the experimental build is up.
5. Promotion: after 20 answers from the experimental build, covering every function the stable build answered while stable, the experimental build becomes stable and the plugin restarts. An exclusive plugin serves one build, so its promotion is held as `pending:true` and nothing restarts. It lands at the next release, gateway start, reload that restarts the plugin, or `gateway swap`. Each build reports its answers on its control WebSocket, so a call from another plugin or node counts. A verb-level error counts as an answer.
6. `ok:false` holds promotion. A transport failure of a call the gateway dials to the experimental build sets it, and so does an exit of that build the gateway did not ask for. An exit after the supervisor ended it for staying off its control connection does not.
7. The two builds of a plugin that is not `exclusive` share its stored state. A schema change stays readable by the stable build until that build leaves `builds.json`. A plugin whose migration rewrites its store in place is `exclusive`.
8. `gateway swap {name, version}` with the experimental build's version promotes it. With the stable build's version it starts the trial again, which lifts a hold. `gateway stable {name}` holds promotion and runs an exclusive plugin's stable build for every caller. Both are trusted writes that restart the plugin.
9. A snapshot that `builds.json` no longer names is deleted.

## The gateway's socket

`<run>/gateway.sock` speaks the socket protocol, and admits every plugin on the local catalogue by its key. Its tool is `gateway`. Besides the `gateway` tool's own verbs it serves these service verbs:

- `token_resolve {token}` answers the `Identity`, or `ok:false` for an unknown or dead token.
- `token_child {token, to}` answers `{token}`: a child for the local plugin `to`. Only the minting node answers it.
- `token_link {token, chain?, to, to_node}` answers `{chain}`: the chain with a new link to `to` on `to_node`, signed with this node's key. It refuses a chain that does not check against `nodes.json` or does not end at the asking plugin on this node.

Its emit topics are `awm/plugins`, `awm/services` and `awm/usage`, as today, under `to` = `gateway`.

## Tokens

The token and its chain are `identity.md`'s. On the wire:

1. The gateway mints a token for each agent call to a verb that declares `identity = true`, and passes it as `token`. A call or session it opens on another node always carries a token and its first link, and no `caller`. A token ends when its call returns, or at the verb's own timeout. A link lives as long as its call (`identity.md` § Resolution item 6), and a session's token five minutes.
2. A callee resolves a token with no chain through `token_resolve`, and checks that the identity's `holder` is itself: the gateway mints a token for the plugin it calls, and `token_child` for `to`. It caches the answer until its `expires`. A token with a chain is checked against `nodes.json` with `awm_trust::mesh::check_chain`, with no call.
3. While a service serves a call that carried a token, the SDK hands the token on with each call it makes. A call to a local plugin on the minting node takes a `token_child`. Every other call takes a `token_link`.
4. The SDK fills `_caller_trust` and `_caller_scope` from the identity of a call that carries a token, over what the caller sent.
5. While a service serves a call or session from another node, the SDK sends that node as `origin` with each call and session it opens: the served call's own `origin`, else the node its hello came from. The callee takes the token's minting node first, then `origin`, as the node the call started at. A call with either set reads as remote, so private marks and every `remote()` check apply to it. `origin` only ever marks a call as farther away, so the callee trusts it from any listed caller. A plugin hop does not re-check the caller list against `origin`: grants apply per hop.

## File arguments

A verb marks a file argument with `files = [...]` in its manifest. The argument holds one path or a list. The caller's SDK reads each path on its own node and sends `{"$file": {name, b64}}` in its place, up to 24 MiB for the whole call. `name` is the file's base name, and `b64` is standard base64 with padding. A list entry that is no path, such as `{filename, text}`, goes as it is. The callee's SDK writes each file's bytes to a temporary file, which lives until the call returns, and passes its path to the handler. It refuses a path string from another node, because that path names no file here. The handler reads the files itself. A reply never carries file bytes this way. The gateway's reply path for pieced transfers stays as it is.
