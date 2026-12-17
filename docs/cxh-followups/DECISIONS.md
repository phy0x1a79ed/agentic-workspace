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

## deepseek-provider (2026-12-17)

**Question.** Which OpenRouter provider serves the hosted DeepSeek V4.1 Flash?

**Tony.** "want stable price at <$0.10 in", then "morph then".

**Decided.** Morph alone, at its standard tier: 8-bit, $0.10 in and $0.40 out, with no discount in force. DeepSeek itself needs the account to allow training on prompts. DeepInfra's price was a 51% discount. A price cap over several providers works on OpenRouter, but awm can name only one provider. With one provider, requests fail while Morph is down, and nothing caps its price.

**Landed.** `DSH_OPENROUTER_PROVIDER = "morph/fp8"` on mizar and altair, and in the cloud project (dev 1a56854, release 578e73b). A live session on each node was answered by Morph.

## openrouter-key-mizar (2026-12-17)

**Question.** Where does mizar's OpenRouter key come from, and which old keys go?

**Tony.** "connect to my tab on lyra", and "A" to deleting all four old keys.

**Decided.** One key per place: `mizar`, with no expiry and no limit, and `capella`, which altair and capella share. The keys awm, opencode caw, opencode and openclaw are deleted, as is lyra's copy of opencode.

**Landed.** The key is in `~/.local/share/opencode/auth.json` on mizar.

## qwen-scratch (2026-12-17)

**Question.** Delete `/mnt/q/qwen-dual-gpu-scratch` on capella?

**Tony.** "delte capella scratch, sure".

**Landed.** Deleted. It held the test of the RTX 3060 Ti and the RX 6900 XT together. The results are in journal 286636bd. The live server's files in `/mnt/q/qwen` are untouched.

## security-gaps (2026-12-17)

**Question.** Which of the gaps in journal d9769aaf get fixed?

**Tony.** "ds internal port needs some sort of security, but not a password since I will not manage this"; "maybe cross session messaging should prefix with the trust level of sender if they differ?"; "then we can do 2 4 8?"

**Decided.**
- **Fix 2:** the DeepSeek fork's port takes a token that dsh makes and passes on itself.
- **Fix 4:** compare trust levels for a steer from another node too. A message shows the sender's level when it differs from the receiver's.
- **Fix 8:** text typed into a running Codex shell passes the same shell hooks.

**Accepted, and why.**
- **1, session keys:** a key is worked out from a private secret and lives in the session's environment until the session ends.
- **3, a caller's pid:** a caller that sends no pid already counts as the user's shell. Ordinary sessions run as the user's own account, so the real boundary is the isolated container.
- **5, false events:** the harnesses are ours.
- **6, direct harness calls:** only trusted sessions can make them.
- **7, plan mode:** Claude can also step outside plan mode.

**Landed.** Release 4c007601: the fork patch adb5ca6292, and awm 5ca2447e, 994d710c and f26628e4, merged to dev as 798d5233.
- **2:** dsh keeps `api.token`, and the auth front forwards it.
- **4:** a remote caller's level now counts, and the message prefix adds `(level)` when it differs from the receiver's.
- **8:** `features.unified_exec_tty = false`, because Codex 0.178.0 fires no hook for `write_stdin`.
