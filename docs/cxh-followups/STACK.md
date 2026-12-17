# STACK: the follow-ups of cxh

**Goal.** Finish what only Tony can do for the Codex and DeepSeek harnesses: sign-ins, keys, provider choice and deletions. Then check each one live.
**Decisions.** `docs/cxh-followups/DECISIONS.md`
**Background.** Journal d9769aaf-2d81-4c2a-9270-6164c7d9046e, and `~/.local/state/awm-cutover-20261217/HANDOFF.md` on mizar, which also lists the limits.

## Current
codex-mizar

## Waiting on the user
- codex-mizar: approve the device code in a browser.

## Preferences
- 2026-12-17: plain chat text with lettered options, one topic at a time, bare URLs. Close a topic only when Tony says so.

## Stack
- codex-mizar: sign Codex in on mizar, then start one large model once
- codex-altair: sign in again on altair with the paid ChatGPT plan
- deepseek-provider: the default pin `deepseek` answers 404 until https://openrouter.ai/settings/privacy allows it, or pin another provider
- openrouter-key-mizar: make a key and save it with `dsh-openrouter-key`, not `opencode auth login` as the card said
- board-popup: look at the New agent popup, then start one Codex and one DeepSeek session from it
- old-deepseek-sessions: delete three sessions of 2026-08-20 on altair?
- qwen-scratch: delete /mnt/q/qwen-dual-gpu-scratch on capella (47 GB)?
- smaller: folder trust on altair, the model port on capella, altair's scatter-gather skill, the security gaps

## Workers
none

## Closed
none
