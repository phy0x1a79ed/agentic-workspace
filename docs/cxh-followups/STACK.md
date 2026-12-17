# STACK: the follow-ups of cxh

**Goal.** Finish what only Tony can do for the Codex and DeepSeek harnesses: sign-ins, keys, provider choice and deletions. Then check each one live.
**Decisions.** `docs/cxh-followups/DECISIONS.md`
**Background.** Journal d9769aaf-2d81-4c2a-9270-6164c7d9046e, and `~/.local/state/awm-cutover-20261217/HANDOFF.md` on mizar, which also lists the limits.

## Current
deepseek-provider

## Waiting on the user
- deepseek-provider: which provider serves the hosted model.

## Preferences
- 2026-12-17: plain chat text with lettered options, one topic at a time, bare URLs. Close a topic only when Tony says so.

## Stack
- deepseek-provider: the default pin `deepseek` answers 404 until https://openrouter.ai/settings/privacy allows it, or pin another provider. CoreWeave answered nothing on 2026-12-17 (OpenRouter status -5). Tony wants a stable price of at most $0.10 in, and proposed a max price over a fixed provider. Tested: it works. Open: 8-bit only (suggested) or any precision. Needs a change to `core/plugins/dsh/src/pin.rs`.
- openrouter-key-mizar: make a key and save it with `dsh-openrouter-key`, not `opencode auth login` as the card said
- board-popup: look at the New agent popup, then start one Codex and one DeepSeek session from it
- old-deepseek-sessions: delete three sessions of 2026-08-20 on altair?
- qwen-scratch: delete /mnt/q/qwen-dual-gpu-scratch on capella (47 GB)?
- release-ci: "can we CI this?" Can the release train run in CI? Tony asked on 2026-12-17. Evidence from the train of release 7fa081da, about 10 min: judgement only in the dev merge, its trailers and a wrong Live-check command. The release build took 5 min and the rollout 4 min. Rollout needs ssh to every node, and the pins build on the machine that runs the train. Background: journals e003ea63 (land queue) and 03842927 (its replacement by the train)
- smaller: folder trust on altair, the model port on capella, altair's scatter-gather skill, the security gaps

## Workers
none

## Closed
- codex-mizar
- codex-altair
