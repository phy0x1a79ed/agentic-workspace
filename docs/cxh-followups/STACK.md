# STACK: the follow-ups of cxh

**Goal.** Finish what only Tony can do for the Codex and DeepSeek harnesses: sign-ins, keys, provider choice and deletions. Then check each one live.
**Decisions.** `docs/cxh-followups/DECISIONS.md`
**Background.** Journal d9769aaf-2d81-4c2a-9270-6164c7d9046e, and `~/.local/state/awm-cutover-20261217/HANDOFF.md` on mizar, which also lists the limits.

## Current
openrouter-key-mizar

## Waiting on the user
- deepseek-provider: his word to close it.
- openrouter-key-mizar: the code OpenRouter mailed him, typed into his tab on lyra (channel `lyra:frayed`).

## Preferences
- 2026-12-17: plain chat text with lettered options, one topic at a time, bare URLs. Close a topic only when Tony says so.

## Stack
- deepseek-provider: done, not closed. "morph then": `DSH_OPENROUTER_PROVIDER = "morph/fp8"` on mizar and altair, live and in cloud dev 1a56854, release 578e73b. A DeepSeek session on altair used a file tool and Morph answered. Considered and passed over: a price cap over several providers, which needs a code change.
- openrouter-key-mizar: "connect to my tab on lyra". The form for a key named mizar is submitted and waits for the mailed code. A watcher saves the key on mizar. Then, on his "A": delete the keys awm (004), opencode caw (629), opencode (e95) and openclaw (71e), and the dead copy of e95 in lyra's opencode auth.json. Keep capella (035), which altair and capella use. Hand the tab back with `publish`.
- board-popup: look at the New agent popup, then start one Codex and one DeepSeek session from it
- old-deepseek-sessions: delete three sessions of 2026-08-20 on altair?
- qwen-scratch: delete /mnt/q/qwen-dual-gpu-scratch on capella (47 GB)?
- release-ci: "can we CI this?" Can the release train run in CI? Tony asked on 2026-12-17. Evidence from the train of release 7fa081da, about 10 min: judgement only in the dev merge, its trailers and a wrong Live-check command. The release build took 5 min and the rollout 4 min. Rollout needs ssh to every node, and the pins build on the machine that runs the train. Background: journals e003ea63 (land queue) and 03842927 (its replacement by the train)
- smaller: folder trust on altair, the model port on capella, altair's scatter-gather skill, the security gaps

## Workers
- dsh-phantom-sessions (subagent, 2026-12-17): 55 old DeepSeek conversations on altair counted as live whenever the fork ran. Fix the rule and take it through the release train. Until it lands, the fork on altair is stopped to keep the board clear.

## Closed
- codex-mizar
- codex-altair
