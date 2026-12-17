# STACK: the follow-ups of cxh

**Goal.** Finish what only Tony can do for the Codex and DeepSeek harnesses: sign-ins, keys, provider choice and deletions. Then check each one live.
**Decisions.** `docs/cxh-followups/DECISIONS.md`
**Background.** Journal d9769aaf-2d81-4c2a-9270-6164c7d9046e, and `~/.local/state/awm-cutover-20261217/HANDOFF.md` on mizar, which also lists the limits.

## Current
board-popup, which waits for the board fix to go live

## Waiting on the user
nothing

## Preferences
- 2026-12-17: plain chat text with lettered options, one topic at a time, bare URLs. Close a topic only when Tony says so.

## Stack
- board-popup: look at the New agent popup, then start one Codex and one DeepSeek session from it. Do it after b057c4e8 is live, because until then the DeepSeek fork on altair stays stopped so that its old conversations stay off the board.
- old-deepseek-sessions: delete three sessions of 2026-08-20 on altair (session-4c2aaa89, session-54a5e634, session-8712e548)? Only on his yes. They are probably among the 55 old conversations, so offer to decide on all 55 together.
- telemetry-retry: found by the worker. When one harness fails, telemetry-node on altair retries its report about every 100 ms. Not fixed.
- security-gaps: decided, worker running. Close it when the worker reports and the fix is live.
- afterwards: after 10:25 on 2026-12-18, check that ds* and cx* transcripts are in `~/.claude/projects-archive` on mizar. Then send one final report to ccf7deac56fa0045eb8a82d9099885f214 (claude-ultra-vs-gpt-split) and retire.

## Workers
- security-fixes (subagent, 2026-12-17): gaps 2 (a token on the DeepSeek fork's port that dsh manages), 4 (the trust check across nodes, and the sender's level in the message prefix when it differs) and 8 (text typed into a running Codex shell passes the hooks), then the release train. Earlier: dsh-phantom-sessions merged to dev as b057c4e8, waiting for a train; after it, run its Live-check, which must print `{"live":0,"no_node":0}`.

## Closed
- (also done, outside topics: the model port on capella takes only the tailnet, altair has mizar's scatter-gather skill, altair already trusted deepseek-harness, mizar's OpenRouter key works, Morph answered on both nodes)
- codex-mizar
- codex-altair
- release-ci
- deepseek-provider
- openrouter-key-mizar
- qwen-scratch
