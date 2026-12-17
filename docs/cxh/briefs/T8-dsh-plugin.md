# T8. The DeepSeek plugin

You own `core/plugins/dsh/`, except `bootstrap-fork.sh` and the fork part of `INSTALL.md`, which T7 edits. You also own the `## dsh` section of `docs/redux/drafts/harness-contract.md`.

Apply *T8. DeepSeek plugin* of the plan.

## Known faults, with their place

- `src/sessions.rs` line 210 sends slash commands in a shape the fork rejects, line 88 reads a `title` the fork does not send, and lines 295 to 338 expect another history shape. The stub tests repeat the same mistakes. Titles, todos and plan state come as `projections.values.*` on `session.list`.
- `resolve` trusts `DSH_SESSION_ID` from a process environment and guesses that the only running session is the caller. Remove both. Answer only from a valid key, as the contract's *Who is calling* says.
- Approval answers go to `POST /api/respond` with `sessionId`, `approvalId` and `allowed-once` or `rejected`. This route was not tested. Test it.

## Decided

- The session key: create a secret with `awm_harness::contract::keys` in dsh's state folder and pass its path to the fork as `AWM_SESSION_SECRET_FILE`. The subject is the awm session id. T7 writes the fork's half.
- Declare `models`, `allowance`, `shared_process`, `pending`, `revive_pinned`, `revive_report`, `live_session_ids` and `mcp`. Rows carry `pid: null`. `start_options` holds exactly what you honour. The plan's parity table lists what real starts pass.
- Full access: `DSH_PERMISSION_MODE` or `/permission danger-full-access`, with no approval prompts.
- **Routes.** `openrouter`: `deepseek/deepseek-v4.1-flash-1214`, provider order `deepseek` only and fallbacks off, context 1,048,576. `local`: T13's server on capella, an address and key from settings, and `named_only: true`. `models` reads whether the local server answers and gives the reason when it does not.
- OpenRouter's allowance comes from its key endpoint. Report it as a credit balance, with no reset.
- Hooks and context work as T6's brief describes for Codex, with the fork's own hook format.
- Tony wants the fork launched only when a session starts. Keep that rule from `feat/dsh-live-agent`. A local model must not hold the GPU when idle.
- The three left-over smoke sessions on altair go away at the cutover. Write the command, and do not run it.

## Depends on others

T7's patches and T13's server arrive later. Build against the recordings and a stand-in, and then test against T7's branch when it reports. Live turns on OpenRouter cost money, so keep them few.

## Done when

The DeepSeek column of the parity table passes on a scratch fork server, or each row that fails is named with its reason. Criteria 4, 5 and 6 hold for DeepSeek.
