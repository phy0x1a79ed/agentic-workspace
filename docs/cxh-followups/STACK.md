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
- qwen-scratch: delete /mnt/q/qwen-dual-gpu-scratch on capella? Its maker, session 35c93e91 of awm/qwen-dual-gpu, retired on 2026-12-17 at 09:15 and left nothing to do there. The live server uses /mnt/q/qwen. The big files are hard links to that folder, so a delete frees about 5 GB, not 47.
- telemetry-retry: found by the worker. When one harness fails, telemetry-node on altair retries its report about every 100 ms. Not fixed.
- security-gaps: which of the gaps in journal d9769aaf to fix. "can you do all from 9". Done on 2026-12-17: the model port on capella takes only the tailnet, altair has mizar's scatter-gather skill, and altair already trusted deepseek-harness.

## Workers
- none running. dsh-phantom-sessions finished on 2026-12-17: dsh c428dde6 and reflection 4f69c4f1, merged to `dev` as b057c4e8, wait for the next release train, because feat/page-backends holds release-candidate. After it, run the merge's Live-check, which must print `{"live":0,"no_node":0}`. Until then, leave the fork on altair stopped.

## Closed
- codex-mizar
- codex-altair
- release-ci
