# Workspace Protocols

## Purpose & Contents

This file holds the procedures for operating the workspace. Read it by path when a task needs one. It covers the workspace layout, the scope lifecycle, scope naming, hub integration, per-user and shared data, counting use of a plugin, data and backups, retiring a project, pushing to mizar, submodules, and the CLI.

Agent orientation goes in `AGENTS.md`. awm internals go in `ARCHITECTURE.md`. Cross-node behaviour goes in `FEDERATION.md`. What a project is for goes in that project's own files.

Nothing enumerable goes here, with one exception: a table that records a decision this file makes, such as the scope-prefix families or the hub roster. A snapshot of state does not qualify.

## Workspace layout

| Path | Purpose |
|------|---------|
| `AGENTS.md` | Agent orientation, loaded into every session |
| `PROTOCOLS.md` | This file |
| `ARCHITECTURE.md` | awm internals |
| `README.md` | Human setup and usage |
| `awm/` | The awm package tree |
| `data/` | The shared DVC cache and legacy per-project data |
| `projects/` | Project bare repos and their scope worktrees |
| `private/projects/` | The same for private projects moved out of sight |
| `tasks/` | DAG node execution sandboxes, gitignored |
| `.awm/` | Workspace runtime state |
| `.mcp.json` | The canonical MCP server registry |

## Scope lifecycle

1. **Create.** `scope(verb="create")` makes a git worktree on `feat/<scope>`. It refuses an unknown project. Pass `new_project=true` to create the project first, with `clone_url` or `fork_url` to start from a remote. Omit `scope` to create the project alone. A branch that already exists is checked out, not recreated. When several remotes carry it, pass `from_branch="<remote>/<branch>"` to pick the upstream.
2. **Start.** The harness hands the session its scope brief. The agent reads its inbox, as `AGENTS.md` § *Startup ritual* says.
3. **Work.** Code goes in the worktree. Data goes in `data/`.
4. **Debrief.** The agent runs the `debrief` skill. It posts the session trace with `journal(verb="post")` tagged `journal`.
5. **Complete.** `scope(verb="complete")` updates the status and optionally merges the branch. `cleanup=true` removes the worktree. The branch stays unless the caller passes `delete_branch=true`. `scope(verb="delete")` follows the same rule.

`awm scope heal` repairs scopes. It is idempotent. Run it with `--dry-run` first to preview. It drops an untracked `AGENTS.md` or `CLAUDE.md` and brings a DVC project's data view in line with its checkout. It also lists worktrees that no scope row names and live rows whose worktree is gone. It registers and retires neither. Register a listed worktree with `scope repair`, which reads its branch from the worktree. Retire a listed row with `scope complete`.

`scope private` hides a project or scope from every session that does not work inside it. `FEDERATION.md` § *Private projects* covers what it hides.

`awm scope relocate --project <p> --private true` moves a private project's folder to `private/projects/`, so a listing of `projects/` does not show it. `--private false` moves it back.

1. Mark the project private first. The move refuses an unmarked project.
2. Run the move when no session in the project has a command running. It leaves a link at the old path for anything that still uses that path.
3. Move each live session with `reflection(verb="cd")`. Its conversation continues in the new folder.
4. Run the move again with `--link false` once nothing uses the old path. The link shows the project's name until then.

`scope tag` labels a project, a scope or a scope group such as `metasmith/lab`, and `scope search` and the command center filter by it. A scope takes the tags of its nearest tagged level, and a nearer set replaces a farther one. Tag Tony's own work `tony`. Tag work `lab` when it came in through a Slack seat from someone who is not Tony. Pass `tags` to `scope create` or `reflection start_other` when you start such work, because a new project starts with no tags. A seat added to `social.toml` gets no tags from its keeper, so tag its scope by hand.

## Scope naming

New scopes take a prefix that names the kind of work:

| Prefix | Family | What it owns |
|--------|--------|-------------|
| `comp-*` | component | One shared frontend component |
| `svc-*`  | service   | One long-running backend service |
| `feat-*` | feature   | Composition that wires components, services and pages together |
| `infra-*`| infrastructure | Toolchain other scopes consume |

Scopes older than this convention keep their flat names.

A scope name may contain `/` when one project holds several products. A nested name has three consequences:

- The branch defaults to `feat/<group>/<scope>`. A group's hub passes `branch_name` so its branch is the scope name, such as `engine/dev`.
- Git stores refs as paths. A nested branch forbids a bare branch with its first segment, and the reverse. `scope_create` refuses the collision.
- A project name never nests. A slash in a project name puts a second `.bare` one level down.

References stay `project/scope` and split on the first slash.

A standing `feat-*` scope may own the cross-service wiring for one feature family. It runs its own dev sandbox (`core/plugins/dev/sandbox/run.sh`) on a port pinned in a gitignored `core/plugins/dev/sandbox/.env`. `dev` is the release-staging worktree, not a feature scope.

## Hubs and peripherals

A hub scope integrates a set of peripheral scopes with two local git operations. **Gather** merges each peripheral into the hub. **Scatter** merges the hub back out. Both are stateless and take the peripheral list explicitly, so this table is the convention they read. Use the `scatter-gather` skill or `scope(verb="git_gather"|"git_scatter")`.

| Hub | Branch | Peripherals |
|-----|--------|-------------|
| `feat-dag` | `feat/feat-dag` | `svc-events`, `web-ui` |
| `feat-gamebot` | `feat/feat-gamebot` | `svc-effector`, `svc-events`, `rlm-browser`, `rlm-factorio`, `rlm-chess` |
| `dev` | `dev` | all promotable scopes |

## Per-user and shared data

Per-user data is a scope in project `userdata`, at scope `<name>` on branch `user/<name>`. A service that partitions by caller serves every person from one process and resolves the caller per request:

- `awm.config.userroot.resolve(as_)` returns the user, or `None`.
- `userroot.root_for(user)` returns that user's worktree.
- `userroot.state_dir(service, user)` returns the service's index for that user.
- `userroot.wrap_handlers` binds the caller for every verb.
- `awm.config.autocommit` commits the service's subdirectory.

Shared data never goes in `userdata`. `userroot.users()` treats every subdirectory of `projects/userdata/` as a person, so a shared store there becomes a phantom user. Put shared data in a scope of the project whose code serves it, DVC-pinned under `data/`. One path then moves on a deploy instead of two. Give the data a repository of its own when the code's repository is public or tagged for release: commits of data then publish with the code and move every version. The Trilium vault is the worked example: its database and pinned chunks live in `projects/vault/release`, apart from the public fork. A node that runs the service without that checkout gets a plain directory at the same path and pins nothing.

## Counting use of a plugin

The gateway counts each tool call by itself. A project that uses a plugin some other way reports the use, so the plugin's count stays true:

1. Install the library into the project's env: `mamba run -n <env> pip install -e <awm>/service_components/usage`.
2. Call `awm.usage.record_code("<plugin>", "<part>")` each time the project's code calls the plugin's code directly.
3. Wrap a job the project runs for a plugin in `with awm.usage.background_run("<job>", plugin="<plugin>"):`.

The events land in `<AWM_DIR>/usage/<YYYY-MM-DD>.jsonl`. `ARCHITECTURE.md` § *Usage per plugin* has the internals.

## Data

`AGENTS.md` § *Data* has the rules every agent needs. The data verbs are on the `dvc` tool: `mount`, `gc` and `scope_status` for a scope's wiring, beside its transfer and backup verbs. Call `dvc(verb="describe")` for them.

Delete superseded data. An old version stays reachable from the commit that pinned it, so two live copies are never needed.

A project without a tracked `.dvc/config` has no data wiring. Its scopes report mode `none`. A project gets wired the first time a scope is created or healed after its checkout tracks a `.dvc/config`.

### Shared chunks

A large reference chunk that scopes read but rarely re-pin can be shared. List its path, relative to `data/`, in the tracked `data/.awm-shared`. Each scope then holds one symlink to a copy in the project folder's `data/<chunk>/<md5>/`, built once per node per pin. `metasmith` is the worked example.

- After a sync that moves a shared pin, run `scope heal` when `dvc scope_status` reports `missing-copy`. It builds the copy for the new md5.
- **WARNING** Never run `dvc checkout` on a shared chunk whose link and pin disagree. DVC writes through the link into the copy every other scope reads. Run `scope heal` instead.
- To re-pin a shared chunk, delete its link. Run `dvc checkout data/<chunk>` for a private copy. Edit, then `dvc add` and commit. The next `scope heal` moves the new version into the store.

### Off-site backup

The dvc service has two jobs. Only the archive runs on a schedule.

- **The archive** (`cache_sync`) pushes the DVC cache to chinook every night. It is append-only, which makes a local `dvc gc` recoverable.
- **The mirror** (`workspace_backup`) copies the rest of the workspace to a sibling remote root. It is off on every node, because it sent `.awm` and its credentials off-site. Workspace files outside DVC therefore have no off-site copy. When run by hand, it deletes: a file removed here is removed there on the next run. It skips the cache and the materialised checkouts, because the archive holds those bytes and Globus cannot preserve a hardlink.

Every mirror destination sits under `…/workspace/`. A delete-enabled transfer therefore cannot reach the archive, whatever its exclusion logic does.

Keep a regenerable directory out of the mirror with a `CACHEDIR.TAG` file, per the [Cache Directory Tagging spec](https://bford.info/cachedir/). Tag package caches, run scratch and shard pulls that a pinned file already reassembles. The mirror pays per file, not per byte: about a million small files make a run take most of a day.

**WARNING** A `CACHEDIR.TAG` in a project's folder takes the whole project off every remote. The mirror skips it, its DVC cache moves to `.dvc_cache` in that folder where the archive never looks, and `dvc push` and `pull` refuse it. Use it for data that must never leave the machine, such as licensed assets. A lost disk loses that data. Removing the tag sends the next scope provisioning back to the shared cache.

Neither job replaces pushing a branch. `dvc(verb="coverage")` reports what exists on no remote.

A restore does not return two things:

- Symlinks. The jobs do not follow or recreate them.
- A directory deleted at the workspace root. No transfer item covers it, so it stays on the remote.

## Retiring a project

Archive a retired project. Never delete it.

1. Run `git bundle create <file> --all`.
2. Run `git bundle verify <file>`.
3. Check that every live ref tip is an object in the bundle. A local branch that exists on no remote has no other backup.
4. Store the bundle somewhere DVC-pinned, so the archive job carries it off-site.
5. Migrate the data chunks that matter into a live project.
6. Rename the project to `<name>-ARCHIVED-<YYYYMMDD>`.
7. Add an `ARCHIVED.md` at its top that names where the content went and where the bundle is.
8. Run `chmod -R a-w` on it.
9. Run `scope complete` on each of its scopes, without cleanup, so the worktrees stay on disk as a read-only record.

**CAUTION** The shared cache does not know a project is archived. `dvc gc` keeps only what the named projects pin, so a gc that omits the archived project collects its objects. Treat unmigrated chunks as gone.

`scope search` with no `project` lists an archived project twice: under its database name with zero active scopes, and under its new directory name. This is expected.

## Pushing to mizar

mizar holds the canonical repo of every project it deploys. Push a branch there before you deploy it from another node, because the deploy pins a commit that mizar must hold (`FEDERATION.md` § *Deploy*).

A branch that a worktree on mizar has checked out refuses a plain `git push mizar <branch>` with *branch is currently checked out*. Then:

1. Push to a temporary ref on mizar.
2. In the target worktree on mizar, run `git -C <wt> merge --ff-only <tempref>`.
3. Delete the temporary ref.

Use `merge --ff-only`, not `reset --hard`. It refuses when the worktree has uncommitted edits instead of discarding them.

## Submodules

Nothing in the workspace consumes a submodule. If one must, two facts apply that no failure message reveals:

- `git submodule update --remote` follows the `.gitmodules` `branch=` on the default remote. For a local-only sync, run an explicit `fetch` or `push` against the sibling bare.
- `git worktree move` refuses a worktree that contains submodules. Move it by hand:
  1. Move the directory.
  2. Run `git worktree repair`.
  3. Rename the `.bare/worktrees/<name>` admin dir to match.
  4. Fix each submodule's `.git` gitdir pointer and `core.worktree`.

## CLI

The CLI reaches every verb, hidden verbs included. A first word that is not a core command names a tool: `awm <tool> <verb> [--key value]... [--json '{..}'] [--node <node>] [--stable]` runs the verb through the same catalog as the MCP surface. A hyphen in a verb stands for an underscore. Run `awm <tool> --help` for a tool's verbs and `awm <tool> <verb> --help` for one verb's parameters. Run `awm --help` for the core commands.

| Command | Purpose |
|---|---|
| `awm status / plugins / reload` | Gateway health, what the loader loaded and refused, a reload with no restart |
| `awm gateway services / service-start / service-stop / service-restart / enable / disable --name <name>` | Service lifecycle |
| `awm gateway drain / hold-leave` | Stand every service down and end the gateway, or leave hold mode |
| `awm deploy [--dry-run]` | This node's refresh from its checkout, `FEDERATION.md` § *Deploy* |
| `awm scope create --project <name> --new-project` | Create a project |
| `awm scope create / search / complete` | Scope worktree management. `search` with no project lists every project |
| `awm scope heal [--dry-run]` | Idempotent repair |
| `awm dvc scope-status / mount / gc` | A scope's data view, what materialises, cache reclaim |
| `awm dvc sync / pull / coverage` | Push the cache off-site, restore one scope, audit what is uncovered |
| `awm journal post / fetch / render` | Scope posts, and a scope's latest journals as markdown |
