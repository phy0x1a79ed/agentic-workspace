# T6. The Codex plugin, `cxh`

You own `core/plugins/cxh/` and `scripts/plugins/cxh.pin` if one is needed.

Build the plugin from *T6. Codex plugin* in the plan. It serves tool `harness-cx`, platform `cx`, contract `harness@1`. `core/plugins/dsh` is the closest model for shape, and dsh's known faults (issues I5, I6 and I12) are what to avoid.

## Decided

- **Identity.** Each Codex thread starts its own MCP process with its own environment. Sign a key per session with `awm_harness::contract::keys` and pass it as `AWM_SESSION_KEY` in the thread's MCP server environment and shell environment. A thread's id is unknown before `thread/start` answers, so sign a random launch id and keep the launch id to thread id pair in the session's record. Pass the configuration again on resume. Answer `resolve` as the contract's *Who is calling* says.
- **A `codex` that Tony starts by hand** is still a Codex process. Claim it, with no `session_id`.
- **Capabilities** to declare: `models`, `allowance`, `shared_process`, `mcp`, `pending`, `revive_pinned`, `revive_report`, `live_session_ids`. Rows carry `pid: null`.
- **`start_options`**: what real starts pass. The plan's parity table lists them: project, scope, suggest, prompt, system_prompt, name, model, effort, permission (`plan` only), pin, brief, started_by, replaces and tags. Declare no option you do not honour.
- **Hook trust.** The plan says to start the server with the trust check off. That flag has no effect on `app-server`. Trust awm's own hook entries through `config/batchWrite`, as PROBES.md records, and no others.
- **Hooks.** `cxh hook <name>` runs the shared bodies in `awm_harness::hooks`. Install entries with `awm_harness::hooks::install` from `core/hooks/table.json`, which T10 writes, plus your own rows for brief, todos, plan and subagent cap. `core/plugins/cch/src/hooks_reconcile.rs` shows how cch does it.
- **Context.** Call `awm_harness::hooks::start::context` at a start and after a compact, and `sections` on the first prompt after a model change. Every Codex hook payload carries `model`.
- Codex 0.178.0 is at `~/.local/lib/codex/0.178.0` on mizar and altair. Refuse another version with a message that names both.

## Facts from tests

- `thread/resume` fails until the thread's first turn has started.
- A second client can follow, steer, interrupt and answer approvals on a thread another client started. The unified chat interface will rely on that, so keep the server's socket open to a second client of the same user.
- Codex unloads an idle thread about 60 seconds after the last subscriber leaves.
- altair is signed in on a free plan, which offers only `gpt-6-luna` and `gpt-5.6-luna`. mizar is not signed in. Test on altair with a scratch `CODEX_HOME` whose `auth.json` is a copy on that same node, use `gpt-5.6-luna`, and keep live turns few. Remove the scratch home when done.

## Done when

The Codex column of the parity table passes against a live server on altair from a scratch awm folder, or each row that fails is named with its reason. Criteria 4, 5 and 6 hold for Codex. `INSTALL.md` covers the pinned version, sign-in and the `cxh` command.
