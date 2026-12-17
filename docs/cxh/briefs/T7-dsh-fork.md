# T7. The DeepSeek fork

You run on altair, because the fork lives only there. You own the project `deepseek-harness`, scope `cxh`, branched from `release`. From the awm repository you own `core/plugins/dsh/bootstrap-fork.sh` and the fork part of `core/plugins/dsh/INSTALL.md`. Commit those on branch `feat/cxh-fork-install`, cut from `github/feat/cxh`.

Apply *T7. DeepSeek fork* of the plan.

## Decided

- **Session key.** The fork runs one MCP client for all sessions. Sign a key per session and put it in the call's `_meta["awm/sessionKey"]`. `callToolUncached` in `packages/mcp/mcp-client/src/tools.ts` receives the execution that names the session. Put the same key in `AWM_SESSION_KEY` of the session's shell tool.
- **Key format.** `<subject>.<lowercase hex HMAC-SHA256 of subject>`. The subject is awm's session id: `ds` and the 32 hex digits of the fork's session UUID. The secret is the 32 raw bytes of the file that `AWM_SESSION_SECRET_FILE` names at server start. `core/crates/awm-harness/src/contract/keys.rs` holds a golden vector: match it in a TypeScript test. Without the variable, send no key. Never log the secret, and do not pass the variable on to a shell tool.
- **Unload.** PROBES.md found no route that unloads a session. Add one that stops its turn, frees the agent and keeps the conversation on disk.
- **Archived sessions** still list and still accept prompts. Make the archive flag readable in `session.list`, so dsh can tell a retired session.
- **Folder move.** A session's folder is fixed in its header, and `session.fork` takes no folder. Add a route that changes the folder of an idle session, and make its instruction files reload from the new folder on the next turn.
- **Start hook.** It must finish before the first model request.
- **`CLAUDE.md`** is a tracked link to `AGENTS.md` that is deleted in the `release` worktree without a commit. Find out whether anything needs it deleted. Do not discard the deletion before you know.
- `release` is two commits ahead of `origin`. Push those two first, as they are.

## Limits

- Four patches at most beyond the archive flag, each small. When one grows large, stop and report its parity row.
- Take no new upstream version. Back up the fork's data folder before any run on it, and test on a copy.
- Do not touch the live fork folder `release`. The coordinator switches it at the cutover.

## Done when

A clean checkout builds on altair with one script, with the Node version pinned, and the same script is ready to run on mizar. A scratch server shows each patch working, with the traffic recorded into `docs/cxh/probes/dsh/` in the format already there, with no secret in it.
