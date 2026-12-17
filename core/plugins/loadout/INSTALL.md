# The `loadout` plugin

## Purpose & Contents

This file holds what a reader cannot recover from the code about the `loadout` plugin: what a session carries, which node owns the shared files, how to turn writing on, and how to correct one model. The format of a correction is documented in `src/sections.rs`. The hook table belongs to `core/hooks/`, and each harness plugin installs its own entries from it.

The plugin is one static binary, `loadout`, which the deploy places at `<AWM_DIR>/bin/loadout`. It serves tool `loadout`.

## The three layers

1. **Shared.** The global instructions and the skills. Claude's own files are the source. loadout renders the instructions to `$CODEX_HOME/AGENTS.md` and `$DSH_HOME/global-instructions.md`, and links each skill folder into both homes.
2. **Harness.** `harness/<code>.md` maps Claude's tool names to the harness's own.
3. **Model.** `corrections/<name>.md` corrects one model. Add one only with a parity check that fails without it and passes with it.

The harness plugins fetch the last two layers with `context` at a start, after a compact and after a model change. They never enter the shared files. A session starts with the shared files alone while loadout is down.

## The source node

`LOADOUT_SOURCE` names the node whose `~/.claude` the others follow, `mizar` by default. Edit the global instructions and the skills there. An edit on another node is reported and never overwritten. Take the source's version with `awm loadout sync --adopt <path>`. The replaced copy stays under `<AWM_DIR>/services/loadout/`.

**CAUTION** An edit of `~/.claude/CLAUDE.md` on the source reaches every node and every harness that follows it. Any session on that node can make one.

The skills in `core/skills` have one writer, awm's deploy. loadout skips them.

## Turn writing on

loadout only reports until the node's `[env]` holds `LOADOUT_WRITE=1`.

1. Run `awm loadout sync`. The answer lists each file it would create, change or remove.
2. Adopt or keep each file it reports as `differs` or `edited`.
3. Set `LOADOUT_WRITE = "1"` under `[env]` in `<AWM_DIR>/config.toml`.
4. Restart `loadout`.

## Verify

Run `awm loadout check --cwd <a scope's worktree>`. It lists what each harness loads there with checksums, and each hook that is missing, doubled or unknown. The shared sources carry the same checksum on all three harnesses.

## Remove

1. Remove `loadout` from the node's plugins.
2. Delete `$CODEX_HOME/AGENTS.md`, `$DSH_HOME/global-instructions.md` and the skill links in both homes. Claude's files need no change.
