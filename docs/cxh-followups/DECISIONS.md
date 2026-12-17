# DECISIONS: the follow-ups of cxh

## codex-mizar, codex-altair (2026-12-17)

**Question.** Which ChatGPT plan does Codex use on mizar and altair, and how does awm learn of a plan change?

**Tony.** He upgraded the account that both nodes share, then chose "B -> subagent to carry release": fix it in awm.

**Decided.** Both nodes use one ChatGPT account, each with its own sign-in. cxh must notice a plan change or a new sign-in without a restart by hand, and must not end a running turn for it.

**Landed.** The plan reads `prolite` on both nodes, with nine models. GPT-6.3-Astra answered once on each. The old Codex servers were restarted by hand. The fix is f3c9e3fe, live on every node in release 7fa081da: each `models` or `allowance` call makes the server reread its sign-in, and a plan that differs in the usage answer renews the token once. It was proven against the real Codex with a mock backend. Whether OpenAI's usage answer names a new plan while the old token is valid is not proven.

## release-ci (2026-12-17)

**Question.** Can the release train run in CI?

**Tony.** "the method is still release train. Nothing new needs to be built here"

**Decided.** Keep the release train as `docs/redux/routines.md` R19 to R32 and the `release-train` skill describe it. Build nothing.
