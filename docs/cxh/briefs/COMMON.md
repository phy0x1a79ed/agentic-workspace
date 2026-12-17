# What every cxh worker follows

## Purpose & Contents

The rules and facts that the eight workers of `docs/cxh/PLAN.md` share. Each worker also has its own brief in this folder. T18 deletes this folder.

## Read first

1. Your brief in this folder.
2. `docs/cxh/PLAN.md`: the sections *What parity means here*, *Acceptance criteria*, and your task under *Approach by task*. Tony approved it. Where this folder and the plan disagree, this folder is newer.
3. `docs/redux/drafts/harness-contract.md`, if you build or call a harness plugin.
4. `docs/cxh/PROBES.md`, if you touch Codex or the DeepSeek fork. The recordings in `docs/cxh/probes/` are real traffic. Build test data from them, never from a guess.

## Who owns what

Edit only the files your brief lists. The coordinator alone edits `core/crates/`, `core/sdk/`, `core/plugins/reflection`, `core/plugins/cch` and the contract document. When you need a change there, give the coordinator the exact change you want and why.

SDK `0.4.0` is frozen at `core/sdk/0.4.0`. Pin your plugin to it. A fix to a shared crate goes to the coordinator.

## Working

- Work in your scope's worktree on your own branch, which starts from `feat/cxh`. Commit there and push to `github`. Do not merge to `dev`, release or deploy. The coordinator does.
- Build and test Rust with `docs/cxh/build.sh <cargo arguments>`. It runs on altair. Name your packages with `-p`. Do not run the whole workspace.
- Every test you write pins a behaviour from the plan or a recording. Keep the number small.
- Print no secret and commit none. Never copy a sign-in from one node to another.
- **WARNING** Live sessions run on mizar and altair. Do not restart a service, change `~/.claude`, `~/.codex` or a live `.awm` folder, or enable a plugin. Test against scratch folders and scratch ports.
- **WARNING** Never start or wake capella or lyra.

## You are a subagent

- The coordinator is the session that started you, `cxh/codex-harness`. Your final answer is your report to it. Nobody else reads it.
- The shell starts in the coordinator's worktree. Use absolute paths, and change nothing outside your own worktree. When the edit tool refuses a path in your worktree, edit it through the shell.
- The awm tools are the CLI, `/home/tony/.local/bin/awm <tool> <verb>`. A call from it counts as the coordinator's session, so run no `reflection` verb that acts on the calling session.
- Start no agents and no sessions.
- Commit as you go, so that work survives if you stop.

## Finishing

Finish your section before you answer. State the branch and commit, which acceptance rows you tested and how, and what does not work. Say plainly what you did not test. When a choice would change what Tony gets, or you need a change in a file you do not own, finish what does not depend on it and put the question in your answer. The coordinator resumes you with the reply. Decide the rest yourself and name the choice.
