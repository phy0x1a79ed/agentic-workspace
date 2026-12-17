# T10. Hooks under one table

You own `core/hooks/` (new): `table.json` and the hook files beside it. You also own `deploy-hooks.sh`, wherever it lives, and its callers.

Apply *T10. Hooks* of the plan, with the changes below.

## Decided, and newer than the plan

- **Files run from the deployed checkout**, `<workspace>/core/hooks/<file>`. Nothing copies them into `~/.claude/hooks`, so every node runs the version of its release. The old copies in `~/.claude/hooks` stay: a running session may still call one, and a missing Python file blocks every shell command.
- **The installer is written**: `awm_harness::hooks::install`. `table.json` is a list of its `Hook` rows. A row names `file`, `with` (such as `python3 -S`), `was` (texts that mark an older entry) and `entries` per platform code. The installer guards each command, so an absent file lets the call pass. A retired hook keeps its row with no entries, which removes it everywhere.
- **cch already reads the table.** cch's five own hooks are not rows: name, plan-mode, brief, subagent-cap and report.

## The hooks

The entries in `~/.claude/settings.json` and the files in `~/.claude/hooks/` on mizar are today's truth. Read them and do not edit them. Three facts:

- `runtime-estimate` and `rm-var-guard` are tracked only in the self-improvement project, branch `feat/memory-hygiene`, commit `dc0e4b4`, folder `global/hooks/`. Compare with the live copies and take the live ones where they differ.
- The block on forked subagents and the block on killing the whole tmux server are shell text inside `settings.json`. Make each a file.
- altair calls a compute hook whose file is missing. altair and alcor still run retired hooks.

The plan's table says where each hook applies. In Codex the shell tool is named `Bash` and its input is only `command`, exit code 2 blocks, and `PreToolUse` fires for nested calls too. The time estimate therefore goes in a comment inside the command there. The fork's hook format and its shell tool's fields are in `docs/cxh/PROBES.md` and its source on altair.

## Done when

One test runs every hook file on a real payload from each harness it applies to, and shows it blocks what it should and passes the rest. A run of cch's reconcile on a copy of mizar's `settings.json`, and on copies from altair and alcor, leaves each hook exactly once and lists nothing unknown. Include the three before and after lists in your report.
