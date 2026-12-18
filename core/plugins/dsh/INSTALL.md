# The `dsh` plugin

## Purpose & Contents

This file holds what a reader cannot recover from the code about the `dsh` plugin: how the DeepSeek harness fork reaches a browser, what dsh tells reflection about the fork's sessions, which harness configuration this repository tracks, where the fork and its node come from, and how to check a node. The harness's own architecture belongs to `projects/deepseek-harness` and its upstream docs.

The plugin is one static binary, `dsh`, which the deploy places at `<AWM_DIR>/bin/dsh`. It needs no install step. It serves tool `dsh` (lifecycle and model route), tool `harness-ds` (harness@1) and page `dsh`. It also runs as `dsh hook <name>` for the fork's hooks.

## How the GUI reaches a browser

The harness is a node web server bound to loopback `12311`. It takes only calls that carry dsh's token (below). dsh parents it in its own process group, so it dies with dsh. Its sessions persist under `$DSH_HOME`, so a dsh restart costs a browser reconnect, not a conversation. dsh does not launch it at boot: it stays down until a `start` (the dsh page's Start button), and a `stop` keeps it down until the next one.

The path from a browser is: the `auth` origin front on port 12130 (TLS and the edge session), then the fork. dsh declares the front in its manifest, and holds no TLS and no mount of its own.

- The fork needs an origin of its own: its frontend builds with an absolute asset base and has no base-path option.
- The fork fences every `/api` call: `Host` must be loopback and a present `Origin` must equal it. The front drops `Host`, so its client sets it from the upstream URL. `rewrite_origin` in the manifest swaps `Origin` for `http://127.0.0.1:12311`.
- The fork also refuses an `/api` call without `x-awm-api-token`. dsh makes the token once in `<state>/api.token` and passes the path as `AWM_API_TOKEN_FILE`. dsh's own calls send it, and so do its hooks. The `auth` front sends it because the file sits in dsh's state folder under the name auth looks for. Nobody else needs it. **CAUTION** With `DSH_STATE_DIR` outside `<AWM_DIR>/services/dsh`, the front cannot find the token and the GUI loads but every call fails with 403.

**CAUTION** The rewrite covers the WebSocket upgrade too. A rewrite on HTTP alone gives a GUI that loads and never streams.

**CAUTION** Keep 12130. A WSL node forwards and firewalls only its awm port range.

The front belongs to `auth`. Until `auth` serves it and its `front` verb, `dsh status` reports `front.serving: false` with the reason, and `dsh url` answers no URL.

The fork's client admits its settings store only on a loopback or an `https:` page. A page through the `auth` front is `https:`. `awm dsh model` steers the model route without the GUI.

## The model routes

dsh declares two providers under `llm-pi-ai` in `$DSH_HOME/settings.yaml`, and `models` offers one model on each.

- `openrouter` serves `deepseek/deepseek-v4.1-flash-1214`. The fork's route points at a loopback proxy in dsh (port 12312, `pin.rs`), because the fork's settings refuse OpenRouter's routing switch. The proxy adds `provider: {order: [deepseek], allow_fallbacks: false}` to every chat request, so a quantized copy at another host can never answer. `DSH_OPENROUTER_PROVIDER` changes the slug. `dsh status` lists the providers that answered the last requests.
- Effort: `reasoningEfforts` low, medium and high on the hosted model, with `thinkingFormat: openrouter`, so the fork sends `reasoning: {effort}`. The fork refuses any other level (`max` answers `model-unavailable`). `models` lists the three with `medium` the default, `start` applies the default when none is asked, and `set` refuses a level the model does not list. OpenRouter accepts each level, but reasoning length on a probe problem did not change with the level, so the setting may do little. The local server honours none, so its model lists none.
- `local` serves T13's model on capella. Its address and key live in `<state>/local-route.yaml` (`address`, `key_file`, optional `model` and `context_window`), never in code. With no file there is no local route. `models` marks it `named_only` and asks `GET <address>/status`: `stopped`, `starting` and `ready` are available, `busy` is not, with its reason, and a server that does not answer within two seconds reads as "capella is off or unreachable". A chat request wakes the server, so dsh never starts it.

**CAUTION** OpenRouter answers 404 to the `deepseek` pin while the account's data policy excludes that endpoint ("Paid model training violation"). Allow the endpoint in the account settings, or set `DSH_OPENROUTER_PROVIDER`. dsh never falls back to another provider.

dsh owns the `baseURL`, `models` and `apiKeyEnv` of both routes and rewrites them on each start. Every other key of a route, and every other section, stays as someone left it. The default selection moves to the hosted model when it names a model the route no longer offers.

The provider names the key's variable, `OPENROUTER_API_KEY`. dsh reads the value from opencode's `auth.json` at spawn and passes it to the harness. The local key goes the same way as `DSH_LOCAL_API_KEY`. No key reaches a settings file. `allowance` reads OpenRouter's key endpoint and reports a credit balance with no reset.

Writes take `settings.yaml.lock`, the lock the fork's `dsh-settings-file` writes under, and never steal it. A write re-renders the document, so comments do not survive.

## Who is calling

The fork runs one MCP client for every session. dsh writes a secret to `<state>/session.secret` and passes its path to the fork as `AWM_SESSION_SECRET_FILE`. The fork signs a key per session, `<session_id>.<hmac>`, into each tool call's `_meta` and into its shell tool's `AWM_SESSION_KEY`. `resolve` names a session only from a valid key whose session is live. A fork process with no valid key is `mine` with no session, which is untrusted. Neither a pid, nor a `DSH_SESSION_ID`, nor "the only running session" names a caller.

## Sessions, context and hooks

dsh keeps one record per session in `<state>/sessions/<session_id>.json`: who started it, whether it is pinned and its phase (live, parked or retired), the worker brief, and whether its next prompt owes context. The record outranks the fork's own flags. `stop` without `keep` cancels, unloads and archives the session and marks it retired. `stop` with `keep` parks it. `resume` marks it live.

The fork starts only when a session starts. It runs with `DSH_PERMISSION_MODE=danger-full-access`, so no approval prompt appears. `respond` answers one that does appear.

The fork loads `$DSH_HOME/hooks.json` through its `hooks-claude-code` bridge, once at start. dsh writes that file before each start from three hooks of its own and the tracked table in `core/hooks/table.json`, entries under `ds`. It replaces an entry in place, leaves an entry it does not know and reports it as `unknown`. The three hooks run as `<AWM_DIR>/bin/dsh hook <name>`:

| Hook | Event | Does |
|---|---|---|
| `context` | `UserPromptSubmit` | on the first prompt after a start or a compact, adds the scope brief, loadout's sections and the worker brief. After a model change it adds the model's sections alone. |
| `report` | `PostToolUse` `todo_write`, `exit_plan_mode` | puts todos and an approved plan on the card |
| `cap` | `PreToolUse` `subagent`, `SubagentStart`, `SubagentStop` | caps subagents, counting a child against its parent. Every hook signs a key for the payload's session into `AWM_SESSION_KEY` when dsh has a record of it, so a trusted session is not capped. |

The fork changes a model only through dsh or its own page, and the page's change reaches the next prompt only after the next compact.

## Session events

dsh sends `started`, `stopped` (with `retired` for a retired session), `renamed` and `state` (working, blocked with `needs`, done) to reflection `harness_event`, with `session_kind` `web`, when its `events.mux` stream or a verb's own `session.list` shows a change. It drops a failed send instead of spooling it to `unsent.jsonl`. At boot dsh reads the current set and sends nothing. Each time the plugin starts it also revives the pinned sessions, because the fork dies with the plugin, starting the fork only when one is pinned, tries up to five times and writes the report with its failures, which the gateway's boot standby waits for. The end of a compact or of a command with a follow-up goes the other way: it is a ticket, spooled and resent.

## Tracked configuration

`config/` holds the hand-authored `$DSH_HOME` content, so every node runs one reviewed configuration. dsh links these entries each time it launches the harness. It keeps a file it finds in the way as `<name>.replaced`.

| `$DSH_HOME` entry | kind | tracked as |
|---|---|---|
| `.agent-presets` | directory symlink | `config/agent-presets/` |
| `profiles/web/cordis.patch.yml` | file symlink | `config/profiles/web/cordis.patch.yml` |
| `profiles/web/plugins` | directory symlink | `config/profiles/web/plugins/` |

`settings.yaml` is a per-node file, because the fork's atomic write replaces a symlink instead of writing through it. dsh seeds the model routes in it.

**CAUTION** The links point into the deployed checkout, which each deploy resets onto `release`. Commit an edit made through a live link before the next deploy.

Credentials live in `$DSH_HOME/.credentials.yaml`, never in `config/`. `sessions/`, `storages/` and the boot output under `profiles/` are per-node state.

## The fork and its node

`projects/deepseek-harness` forks upstream into `master` (an upstream mirror with no worktree), `dev` (our changes) and `release` (what a node serves). No deploy clones or builds it.

Run `bootstrap-fork.sh` to create and build the fork. It takes the steps `layout` (create the project), `build` and `register`, and runs `layout` and `build` with no argument. `build` downloads a pinned node and the pnpm version the fork's `package.json` names into `~/.cache/dsh-toolchain`, then installs and builds one worktree. It writes the build stamp `<fork git-dir>/awm/dsh-build-stamp` as `head=<sha> dirty=<0|1> lock=<lockfile hash>`. `dsh status` compares the stamp with the checkout under `source.built_current`. `register` points `<state>/node-bin` at the pinned node. Its header lists the variables, including `DSH_BUILD_SCOPE`.

dsh launches `<fork>/apps/cli/lib/bin.js` with the node binary in the directory that `<state>/node-bin` names. The service runs under systemd's minimal PATH, which holds no suitable node.

The fork carries awm patches on its `feat/cxh` line: the API token, a session key on tool calls, `archived` in `session.list`, the routes `session.unload` and `session.move`, and a first model request that waits for the SessionStart hook. The key exists only when the harness starts with `AWM_SESSION_SECRET_FILE` set, and only an `mcp-client` row with `sessionKey: true` sends it. **CAUTION** The file's 32 bytes sign every session key. The harness never passes the variable on to a shell tool or an MCP server. dsh counts a key only when the caller runs inside the fork's process tree or sends no pid, so a key held by another process or harness names nothing. The fork starts with `AWM_HARNESS=ds` and only a listed set of the service's environment: `PATH`, `HOME`, the `AWM_*` locators and the `DSH_*` variables (see `inherited` in `supervisor.rs`), never the service's hub token.

**WARNING** The fork's session format carries no compatibility promise. Back up `$DSH_HOME` before moving the fork to a new upstream version.

## Verify

1. Run `awm dsh status`.
2. Read `harness.listening`. False with `running` true means the harness failed to bind. Read `awm dsh logs`.
3. Read `model_route`. `provider_declared`, `key_available` and `default_model_ours` fail alike in the GUI and need three different fixes.
4. Read `source`. `dirty` true means an edit in the serving worktree. `built_current` false means the build is older than the checkout.
5. Open the page at `/p/dsh/dsh/`, then **Open harness**. Send one prompt and watch it stream.

## Environment

| Var | Default | Effect |
|---|---|---|
| `DSH_STATE_DIR` | `<AWM_DIR>/services/dsh` | `home/`, `node-bin`, `dsh.log`, `unsent.jsonl`, `sessions/`, `session.secret`, `api.token`, `local-route.yaml` |
| `DSH_HOME` | `<state>/home` | the harness's own data dir |
| `DSH_FORK_DIR` | `<workspace>/projects/deepseek-harness/release` | the fork worktree dsh serves |
| `DSH_WORKDIR` | the workspace root | the harness's cwd, so any project is pickable |
| `DSH_HEALTH_INTERVAL_S` | `20` | how often a dead, wanted harness is respawned |
| `DSH_START_TIMEOUT_S` | `300` | how long `start` waits for the port to bind |
| `DSH_AUTH_JSON` | `~/.local/share/opencode/auth.json` | where the OpenRouter key is read from |
| `DSH_OPENROUTER_PROVIDER` | `deepseek` | the OpenRouter provider every hosted request is pinned to |

To serve the `dev` worktree in a dev sandbox, set `DSH_FORK_DIR` in the sandbox's `.env` (`core/plugins/dev/INSTALL.md`). The gateway passes a service no variable outside the config's `[env]`.
