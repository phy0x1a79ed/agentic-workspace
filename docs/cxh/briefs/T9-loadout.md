# T9. The context plugin, `loadout`

You own `core/plugins/loadout/`, except its `hooks` rows, and the sync side of the global instructions. A skeleton serves `context` with an empty answer. The shapes are in `awm_harness::contract::context`.

Apply *T9. Context plugin* of the plan.

## Decided

- `cch` and `cxh` already call `context` through `awm_harness::hooks::start`. The answer has 1.5 seconds, so read files that are in memory or on local disk and call nobody.
- `event: "model"` needs the model section alone.
- The correction files live in `core/plugins/loadout/` and ship with the release. Write the format, the rendering and one example test file. Write no real correction yet: T14 finds those.
- **Memory.** Claude's memory index for a project is `~/.claude/projects/<folder>/memory/MEMORY.md`. Give the other harnesses the same index.
- **Skills** come from `~/.claude/skills` and the workspace. Link folders, never copy them. Skip the skills that awm's deploy writes, because they have one writer already.
- Codex stops reading instructions at 32 KB by default. The T6 plugin owns Codex's `config.toml`. Tell the T6 worker, through the coordinator, which limit it must set and which path holds the rendered workspace file.
- mizar is the source. Other nodes report a local edit and keep it.

## Read before you design

- The journal *Global CLAUDE.md: tracked in this scope and deployed to every node that carries one (2026-11-09)*, post `72addb54-48bb-4d26-b1bb-26b6424a8395`. It describes the deploy script that this plugin replaces for these files.
- How each harness finds its instructions today: `docs/cxh/PROBES.md`.

## Limits

Write nothing under the live `~/.claude`, `~/.codex` or the fork's home. Test with a scratch home. The first real run only reports differences, and the coordinator switches writing on at the cutover.

## Done when

On a scratch home, a change to the source shows up where each harness reads it. `check` prints the sources, harness and model sections with checksums for each harness. An edit on a second node survives a sync and is reported.
