# claude-science

Claude Science — Anthropic's local science workbench — supervised by awm, put
on the mesh behind awm's edge session, and wired to a curated slice of awm's own
tool surface.

Upstream is a single self-contained binary that runs a daemon, serves a web UI
on loopback, and runs Claude's Python/R/shell in a bubblewrap sandbox. It is a
desktop application that happens to run on a server. Everything here is about
making that fact survive contact with a fleet.

## Purpose & Contents

This file is for whoever installs, operates or changes this service. It holds
what the code cannot show: why the service has its shape, the upstream
behaviour each part works around, and how to check a node. Per-verb behaviour
belongs in the manifest descriptions and the module docstrings.

## Why `/_signin` sits behind the front

The zero-click `/_signin` route hands workbench ownership to its caller. auth's
front gates it with the edge session, so only a signed-in browser reaches it.

## The contract

**The daemon is adopted, not owned.** Every other awm service parents its child
and lets the gateway's supervision cover the whole stack. This one deliberately
does not: the workbench holds live conversations, sandbox binds, and analysis
runs, and a deploy can restart the gateway. So this service adopts a daemon
that is running, starts one on the first request (a browser hit through the
fronts, or a verb that needs it), stops it after `CLAUDE_SCIENCE_IDLE_S` with
no request and no conversation in flight, and leaves it running when the
service stops. `stop` is an explicit verb. A stopped daemon is a normal state:
`status` reports it as `idle-stopped`.

The practical guarantee: **restarting the gateway does not change the daemon's
pid.** If it does, something is wrong.

**Detaching is not what buys that — the cgroup is.** `serve --detached` already
gives the daemon its own session and `PPID 1`, which defeats every signal-based
teardown. It does nothing about `systemctl restart awm`, which kills by
*control group*, and a cgroup is inherited by every descendant however it
detaches. So a daemon this service spawned died on exactly the deploy action it
was supposed to survive, while one adopted from its own unit sailed through —
the bug was invisible until this service became the thing doing the spawning.
The launch therefore goes through `systemd-run --user` into a transient
`claude-science-daemon.service` under the *user* manager, a cgroup `awm.service`
does not own. `status` reports `daemon.user_unit`; a null there means this node
has no user manager (a container, a bare dev box) and the daemon will not
survive an awm restart. The unit is transient, so a reboot leaves nothing
behind and this service starts a fresh daemon as it would on any cold node.

**Approvals are off; the sandbox is not.** The daemon launches with
`--dangerously-skip-approvals`, unconditionally and on every node. A workbench
awm supervises is unattended by construction, so an approval card is a stall
rather than a check — there is nobody at the browser to click it. The flag is
independent of `--dangerously-no-sandbox`, which we do not pass: bubblewrap, the
egress proxy and the host grants are untouched and remain the actual boundary.
Three things follow. It buys no network: the egress proxy refuses every private
and loopback address as `blocked-by-resolved-ip`, "cannot be granted", which is
not an approval and so not the flag's to auto-grant. It does not answer
questions Claude asks *you* — those still arrive, as frames parked in
`awaiting_user_response` / `awaiting_plan_approval`, and `/api/frames/:id/
resolve-input` and `/approve-plan` are the only things that clear them. And the
binary silently ignores the flag on internal "ant" builds, so read
`skip_approvals` in `science status` — taken from the live daemon's argv — rather
than assuming. Being an argv flag, it also needs an `awm science restart` to
reach an already-adopted daemon, the same way a new allowed origin does.

**Two ports, two origins.** Upstream serves generated-HTML previews from a
second port so a page Claude wrote cannot read the session that wrote it. That
boundary is a browser origin, so it survives only if we keep two of them. Hence
two fronts rather than one, and no path-prefix mount.

**Why not a gateway `kind=url` mount.** The binary has `--base-path` and the
gateway proxies url mounts, so this looks like a one-liner. It is not: the
gateway's url proxy strips `Cookie` on the second hop, forwards *no* headers at
all on WebSocket upgrades (no `Cookie`, no `Origin`, no subprotocol), and
comma-collapses duplicate `Set-Cookie`. The workbench authenticates with
`operon_auth`/`operon_csrf` cookies and origin-checks its upgrades. It would
fail in three places. Don't re-derive this.

**Why not Docker.** The ~6 GB conda tree, the OAuth tokens and the conversation
database all live in the data directory, which has to be a persistent volume
either way — a container relocates that cost rather than removing it. Baking it
into an image breaks the update path: the binary self-updates with sha256
verification and rolls back by version, whereas an in-container update writes to
a layer that vanishes on recreate. And the sandbox is bubblewrap: nested
unprivileged user namespaces inside Docker on WSL2 are fragile, and upstream's
own guidance (`--dangerously-no-sandbox` — "only use in already-isolated
environments (CI, containers)") points at *disabling* the inner sandbox, which
is a downgrade for a tool deliberately pointed at host data. A container would
win for many disposable instances, or a node where `$HOME` is off limits.
Neither applies here.

## Registrations

Two from this process, and two fronts that auth opens:

| kind | name | prefix / port | what |
|---|---|---|---|
| `service` | `claude-science` | — | the verbs, plus supervision |
| front | `gui` | `:12211`, published as `:12201` | the workbench UI, behind `awm_session`. `/_signin` relays to `127.0.0.1:12210` |
| front | `sandbox` | `:12212`, published as `:12202` | generated-HTML previews, separate origin |
| mount | `claude-science` | `/s/claude-science/mcp` | the MCP bridge's loopback listener, the service's mount |

The fronts are `[[service.front]]` tables in `awm-plugin.toml`. auth opens their
TLS listeners and closes them when the service goes away. Tailscale serve
publishes them on the nodes that run the workbench. `auth front` reports their
state. The daemon outlives them.

A fifth thing appears without this process doing anything: the control panel at
`/p/claude-science/claude-science/`, which the gateway serves on any node where
the plugin loads and the page has been *built*. A page has no profile gate, so a
node that loads the plugin without running the service still serves the panel,
with no service of its own behind it.

**The verb surface is `science`, not `claude-science`.** `awm-plugin.toml`
declares the tool `science`, and every function publishes as `science_<verb>`.
The surface is `awm science status`, `mcp__awm__science {verb:"status"}`. The
plugin, the service and the folder keep the full name.

Five verbs are daemon plumbing and are off MCP (`surfaces: ["cli", "http"]`):
`start`, `stop`, `restart`, `logs` and `update_check`. They still answer on the
CLI and over HTTP. An agent sees `status`, `url`, `signin_url`, `connector`,
`grants`, `new`, `message` and `read`. The service is `tier = "on"`.

## Talking to a conversation

`science new` opens a conversation from a first message, `science message`
posts a user turn into a running conversation, and `science read` returns its
transcript from a cursor. awm initiates all three: the workbench's sandbox
cannot reach awm (see below), so nothing can push replies back, and a caller
polls with `read`. Add `peer` to open or follow a conversation in another
node's workbench.

`new` files the conversation under a workbench project, `Agents` unless the
caller names one, and creates the project when it is missing. It returns the
conversation id and cursor 0.

A conversation is a *root frame*. Both verbs name one by id, id prefix, name or
unique part of a name, and default to the most recently updated visible
conversation. An ambiguous reference is refused with its candidates.

```
awm science message --text "rerun it with the stricter filter" --conversation "pipeline"
# -> {"conversation": {...}, "result": {"status": "accepted"}, "cursor": 68}
awm science read --conversation "pipeline" --since 68
# -> {"messages": [{"index": 68, "role": "user", ...}, ...], "cursor": 71,
#     "conversation": {"status": "processing"}, "more": false}
```

`cursor` is a position in the append-only transcript. `message` returns the
length before the send, so a read from it yields the sent turn and what follows.
`conversation.status` of `processing` means a reply is still coming. A read with
no `since` returns the tail. Messages with no text (tool results, tool-only
turns) are dropped unless `include_tools=true`; the cursor still counts them.

The routes were read out of the 0.1.x binary and authenticate as the owner
bearer from `api.py`. Reading and opening were checked live. Posting a turn was
not.

| Method | Path | Auth | Used for | Checked live |
|---|---|---|---|---|
| GET | `/api/frames?root_only=true&limit=N` | owner bearer | list conversations, newest `updated_at` first | yes |
| GET | `/api/frames/:id?shallow=true` | owner bearer | a conversation's `status` and name | yes |
| GET | `/api/frames/:id/messages?from=I&limit=N` | owner bearer | transcript page, with `from` and `total` | yes |
| POST | `/api/frames/:id/message` | owner bearer | send a turn: `{"input_data": {"request": "<text>"}}` | no |
| POST | `/api/projects` | owner bearer | find or create a project: `{"name", "find_or_create": true}` | yes |
| POST | `/api/projects/:pid/request` | owner bearer | open a conversation and run its first turn in the background. Answers `{root_frame_id, status: "accepted"}` | yes |
| DELETE | `/api/frames/:id` | owner bearer | delete a root conversation and its sub-frames. Refuses a sub-frame | yes |

The transcript page counts from 0; `from` past the end clamps to `total`, and an
omitted `from` with a `limit` returns the tail. The post route queues the turn
when the frame is `processing`, dispatches it when `completed`, and answers 4xx
with a `detail` when the frame is awaiting an approval or answer
(`awaiting_user_response`, `awaiting_plan_approval`), `cancelled` or `failed`.
Those stay the user's to clear in the workbench. The body shape comes from the
handler in the binary: `input_data` keys that start with an underscore are
dropped, so there is no idempotency key, and a retried `message` sends twice.
A retried `new` opens a second conversation. So `new` never retries the request,
and a reply lost in flight says to look for the conversation with `read` first.
Re-check the post against a scratch conversation on a new build before relying
on it.

## Install

```
./install.sh
```

Installs the Python bits, writes `.runtime-env`,
and installs the workbench binary via upstream's own installer if it is absent.
It does **not** build the binary and does **not** provision the data directory:
the binary's own `update --to <version>` already downloads, sha256-verifies and
atomically swaps, and the ~6 GB of Python/R environments are provisioned by the
daemon on first run, in the background.

Prerequisites the installer checks for, because the sandbox is not optional —
the daemon refuses to start rather than run code unsandboxed:

```
sudo apt-get install -y bubblewrap socat      # bwrap >= 0.8.0
```

**On Ubuntu 24.04 the package alone is not enough.**
`kernel.apparmor_restrict_unprivileged_userns=1` transitions any unconfined
process that creates a user namespace into the `unprivileged_userns` profile,
which carries `audit deny capability` — so bwrap cannot write its uid map and
every sandbox dies with `setting up uid map: Permission denied`. Grant that one
binary the permission rather than relaxing the sysctl host-wide: an
`/etc/apparmor.d/bwrap` shim of the shape Ubuntu ships for Electron apps
(`/etc/apparmor.d/obsidian` is the model — `flags=(unconfined)` plus a bare
`userns,`), then `apparmor_parser -r`. Prove it before deploying —
`bwrap --ro-bind / / --dev /dev --unshare-all /bin/true` must exit 0 — because
otherwise it surfaces much later as a daemon that will not start.

Then opt this node in, via the profile gate in `awm-plugin.toml`. Deployments are
**per-node and independent**, so every node that wants a workbench does this for
itself:

```
# in <workspace>/.awm/config.toml
profiles = ["claude-science"]

[env]
# every browser-reachable origin besides the one derived from AWM_EDGE_URL —
# capella: https://172.25.181.70:12201 (the WSL interface)
# altair:  https://192.168.100.142:12201,https://127.0.0.1:12201
CLAUDE_SCIENCE_EXTRA_ORIGINS = "..."
```

Run `awm deploy`. It asks the gateway which services are enabled, so it
waits for the workbench too.

## Environment

| Var | Default | Effect |
|---|---|---|
| `CLAUDE_SCIENCE_BIN` | `~/.local/bin/claude-science` | the binary to supervise |
| `CLAUDE_SCIENCE_DATA_DIR` | `~/.claude-science` | the workbench's data dir |
| `CLAUDE_SCIENCE_PUBLIC_HOST` | from `AWM_EDGE_URL` | host a browser reaches this node at |
| `CLAUDE_SCIENCE_EXTRA_ORIGINS` | — | comma-separated extra allowed origins |
| `CLAUDE_SCIENCE_MCP_ALLOW` | built-in list | JSON `{domain: [verb, …]}` for the bridge |
| `CLAUDE_SCIENCE_HEALTH_INTERVAL_S` | `20` | idle-check loop period |
| `CLAUDE_SCIENCE_IDLE_S` | `7200` | seconds with no request before the daemon is stopped |

**The ports are free choices in the code, but not on every node.** capella runs
awm inside WSL, where only specific ports are forwarded by the Windows-side
portproxy — 12100 (the gateway front), 12201 and 12202. Moving a front to an
unforwarded port takes the workbench off the mesh there, and adding one needs an
elevated run on the Windows side. A native-Linux node has no such constraint;
the defaults are then just defaults, and two nodes both on `:12201` are
distinguished by address alone.

**The public host is declared, not enumerated,** for the same reason
`AWM_EDGE_URL` and `.sans` are: on a WSL node the mesh address belongs to the
Windows host and is invisible from inside. It defaults to the host in
`AWM_EDGE_URL`, which is right on every node that declares one.
`--allow-origin` is matched exactly on scheme+host+port and gates WebSocket
upgrades, so a missing origin shows up as a UI that loads and then silently has
no socket. The list is built **once, at daemon launch**, and this service adopts
a running daemon rather than relaunching it — so a newly-added origin needs an
explicit `awm science restart`, not a service or gateway restart.

## The MCP connector — not possible on 0.1.27/Linux

**There is no way to give this workbench awm's tools.** Both connector kinds are
closed, for different reasons, and neither has a setting that opens it. This is
measured on 0.1.27, not inferred; re-measure it on a new build before believing
it still holds.

**Remote is closed by address.** The daemon's URL guard (`safeFetch`) requires
https *and* a public host, rejecting 10/8, 192.168/16, 172.16/12, 100.64/10,
loopback, link-local and any name ending `.local` / `.internal` / `.lan` /
`.home.arpa`. Every address this fleet has is on that list, so a remote
connector cannot point at any node's gateway — TLS on the edge does not help,
and there is no override or allowlist.

**Local is closed by policy, not by routing.** A local (stdio) server does run on
the host rather than in the analysis sandbox, but it gets a bwrap sandbox of its
own with `--unshare-net`, and its only egress is a unix-socket proxy bound in
from `sbx-bind-src/sock-*/`. That proxy is a policy engine, and every private
address dies on it with a considered 403 rather than a routing error — driving it
straight from the host (it is a plain HTTP/SOCKS proxy on a unix socket, so
`socat` plus `curl -x` reaches it) answers `blocked-by-resolved-ip`,
"private/reserved address range; **cannot be granted**". Its filter has a second
door that *does* admit private addresses — `allowedEndpoints`, fed only by the
conda/pypi mirror policy and by registered compute endpoints — and nothing else
opens one: `allowPrivateRanges` is hardcoded off where the analysis proxy is
constructed, so no flag, config key or approval reaches it. Declaring the gateway
a conda mirror is therefore the one supported route to a reachable
`127.0.0.1:7819`, at the price of hijacking package installs; it is untested
here. AF_UNIX is blocked by seccomp (`runtime/*/seccomp/*/unix-block.bpf`), so a
unix-socket relay fails `connect()` with `EPERM` even when the socket is plainly
visible — and `[sandbox.network] allow_unix_sockets` is macOS-only config that
changes nothing here.

Two facts are worth keeping anyway, because both cost a diagnosis to learn:

- Registering a local server and *connecting* it are separate events. A server
  whose command cannot run registers with a clean 200 and reports its failure
  only in `/api/mcp-servers/:id/tool-permissions`, as an `error` string beside
  an empty tool list. `science connector` probes and reports it; a status check
  alone would call it healthy.
- Most of `$HOME` is invisible inside the sandbox, so a server installed there
  fails to exec with a bare `not found`. `[sandbox] user_read_paths` in
  `<data-dir>/config.toml` is the fix. Each path costs a credential scan (see
  § Host file access), so no node keeps one while no local server is registered.

The one channel that does cross is the filesystem: a FIFO pair in a server's own
`workspaces/_mcp-<name>/` directory round-trips fine, which is the same shape
upstream uses for its own proxy (a socat under `sbx-bind-src/` publishing a unix
socket as loopback TCP inside the namespace). Tunnelling awm through one would
work and would deliberately defeat a boundary upstream built on purpose — a
decision, not a workaround, and one a future build can break silently.

**The HTTP bridge stays** at `/s/claude-science/mcp`, and its allowlist still
governs it. Nothing in this fleet can consume it as a *connector*, but it is a
working MCP-over-HTTP endpoint for awm — usable by any MCP client that is not
this workbench.

**The allowlist is a security control.** A caller of this bridge carries no
session mode. It calls with this plugin's service token, and the gateway admits
any verb of any tool from it. The bridge ships an explicit
`{domain: verbs}` list, enforced on `tools/call` and not merely on `tools/list`
(hiding a tool is not refusing it). It defaults to read/query verbs of `scope`,
`journal`, `search` and `dvc`. Widen it in `CLAUDE_SCIENCE_MCP_ALLOW`, deliberately. The allowlist is the only check on what the bridge calls.

## Host file access

Claude sees only what it is granted. Grants are consent rows plus live bind
mounts, persisted and replayed at boot. Each carries a mode, `ro` or `rw`.
`awm science grants` lists, adds, re-modes and removes them. Grants are global
to the daemon, so every conversation on the node sees every grant.

Each node keeps one standing grant: `<workspace>/science-outputs`, `rw`. Create
the folder before you grant it. The workspace `.gitignore` lists it, so a
deploy's `git clean` spares it. The service keeps one folder in it per
conversation, `<project-slug>/<conversation-id8>/`, and deletes the folder with
its conversation. Each project's context carries a line that tells the agent
where its folder is. `outputs.py` says why the layout is shallow. A node
without the folder skips the sync.

**CAUTION** **Every read path costs a credential scan.** At boot and before
sandboxed code runs, the daemon scans each grant and each `[sandbox]
user_read_paths` entry for credential files, read-only included. The scan goes
four levels deep, stops at 5,000 folders, and blocks the daemon's HTTP while it
runs. On altair, standing `projects`, `data` and `miniforge3` read paths kept
the daemon silent for about 8 minutes after boot, far past the 60 s peer-call
timeout. Keep no standing grant besides `science-outputs`.

An outer session hands a conversation files through `science new`:

- `inputs` copies host files or folders into the conversation's `in/`. The
  total is capped at 200 MB (`CLAUDE_SCIENCE_INPUT_BYTES`) and 200 folders.
- `mounts` grants host folders before the first turn, `ro` by default, for data
  too large to copy. A mount is node-wide while it lasts.

**CAUTION** The daemon refuses a mount under `/tmp` with "Directory could not
be accessed". Mount from under `$HOME`. `inputs` copies from anywhere.

Close each conversation when its research ends:

1. Read until the result carries a `cleanup` line. `new` returns one, and
   `read` repeats it once the conversation stops processing.
2. Copy what is worth keeping out of the output folder.
3. Call `science done conversation=<id>`.

`done` deletes the conversation, its folder and each mount `new` added for it
that no other open conversation recorded. `new` records those mounts in
`<AWM_DIR>/claude-science-ledger.json`, outside the sandbox. A grant that
existed before `new` is never recorded, so `done` never revokes a standing
grant. `science status` lists finished conversations left open past
`CLAUDE_SCIENCE_STALE_S` (default 24 h) under `active.stale`. Nothing deletes
them automatically, because the folder can hold the only copy of a result.

Five things that bite:

- **CAUTION** **A writable grant must not overlap a read grant.** Every grant
  is scanned, but only a judged grant can stall a conversation. Every writable
  grant is judged.
  A read grant is judged when it overlaps a writable one, was writable earlier
  in the daemon's life, or has a record in `sandbox-grant-scans.json`. A judged
  grant whose scan stops short raises a `grant_scan` approval that
  `--dangerously-skip-approvals` does not answer, and every conversation hangs
  on its first command. `science grants` refuses an overlapping, oversized or
  `/mnt/` writable grant. A grant added in the UI bypasses that check.
- **A stale judgement outlives the grant.** A record in
  `sandbox-grant-scans.json` outlives its grant, so a removed or downgraded
  grant stays judged. Every stop this service makes (`stop`, `restart`, the
  idle stop) lists the grants while the daemon is up. Once it is down, the
  service drops each record whose grant is no longer `rw`.
  A stop also clears the in-memory "was writable" mark. A stop made outside
  this service prunes nothing.
- **Symlinks do not work.** A grant root must reach the path symlink-free, so a
  curated directory of symlinks into the workspace is refused. Grant real
  directories — which also means `.awm/data` (a symlink) is not grantable; grant
  the real `data/` instead.
- **Order matters.** Granting `ro` under an existing `rw` grant is refused
  rather than silently downgrading the shared bind. Flip or remove the broader
  grant first.
- **This was thought to be browser-only, and is not.** The daemon exposes the
  same loopback API its own UI calls, and this service can already mint the
  owner credential for it — `awm.claude_science.api` does the nonce exchange and
  then authenticates as a **bearer**, which matters: the token works as a cookie
  too, but that path additionally demands an `Origin` the daemon recognises and
  a matching `x-operon-csrf` header, while bearer auth skips the CSRF hook
  entirely. Grants are per-node host state, so they do not travel with a deploy;
  that is why they are a verb rather than a config file.

## Verify

```bash
# the service, from this node
awm gateway services | grep claude-science          # enabled, running, ready
awm science status                        # daemon + install + fronts + bridge +
                                          #   active conversations + last output sync;
                                          #   skip_approvals proves the flag took
awm science grants                        # host file access, as the daemon has it
awm science connector                     # local MCP servers (none is expected)

# the fronts, from anywhere on the mesh
curl -sk -o /dev/null -w '%{http_code}\n' https://<edge-host>:12201/   # 401/login
curl -sk -o /dev/null -w '%{http_code}\n' https://<edge-host>:12202/   # 401/login

# the MCP bridge
curl -s http://127.0.0.1:7819/s/claude-science/mcp                       # bridge status
curl -s -X POST http://127.0.0.1:7819/s/claude-science/mcp \
  -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | head -c 400
curl -s -X POST http://127.0.0.1:7819/s/claude-science/mcp \
  -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call",
       "params":{"name":"awm__ssh__connect","arguments":{}}}'           # refused

# adoption: the deploy-safety guarantee
awm science status | grep pid ; systemctl --user restart awm
awm science status | grep pid                                   # same pid

```

In a browser on the mesh: open `https://<edge-host>:12201/`, log in with the awm
session, land in the workbench, and reload — the session persisting is what
proves `X-Forwarded-Proto` and `X-Forwarded-Host` reached the daemon. Start a
conversation (proves the WebSocket upgrade passed the origin check) and have
Claude render an HTML preview (proves the `:12202` front).

## Scope and caveats

- **One instance per node, and they share nothing.** Each deployment has its own
  binary, data dir, conversations and grants; there is no sync and no notion of
  a primary. The profile gate is the whole opt-in. Conversations move between
  nodes only by `claude-science import <data-dir|.db>`, which merges one way and
  has no dry run and no undo — stop the daemon on *both* ends first (the source
  so its WAL is checkpointed, the target because the merge writes to a database
  it holds open) and copy the org directory aside before starting.
- **Two providers cost a third node its default.** `science` resolves to *local*
  on any node that runs it, but a node running it nowhere and booking two
  providers gets no default at all and must pass `peer=` — the catalog refuses
  to guess. So standing up a second instance is what breaks bare `awm science
  status` on the nodes that have none. Give a node its own instance, or name the
  peer.
- **A stopped daemon comes back on the next request.** A browser hit through
  a front or a verb that needs the daemon starts it. To hold it down — for a
  data-dir merge, say — stop the *service* first
  (`awm gateway service-stop --name claude-science`), which leaves the adopted daemon
  running, then stop the daemon.
- **The binary self-updates by default.** `status` reports the running version;
  `--no-auto-update` is a knob, not our default, and `update --to <version>`
  both pins and rolls back.
- **The fronts do not survive this process.** That is intended — they are
  plumbing. If they are down and the daemon is up, the workbench is still
  reachable on loopback and `status` will say which half is broken.
