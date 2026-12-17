# DECISIONS: the follow-ups of cxh

## codex-mizar, codex-altair (2026-12-17)

**Question.** Which ChatGPT plan does Codex use on mizar and altair, and how does awm learn of a plan change?

**Tony.** He upgraded the account that both nodes share, then chose "B -> subagent to carry release": fix it in awm.

**Decided.** Both nodes use one ChatGPT account, each with its own sign-in. cxh must notice a plan change or a new sign-in without a restart by hand, and must not end a running turn for it.

**Landed.** The plan reads `prolite` on both nodes, with nine models. GPT-6.3-Astra answered once on each. The old Codex servers were restarted by hand. The worker codex-plan-refresh carries the fix and its release.
