# Scopes

## Purpose & Contents

This doc holds how a session finds its project and scope, enters it, shares it with other sessions, and how a scope is removed. Threads 1a and 1o produce it.

## Requirements

- **R1.** A new session routes itself. Tony may name a scope, but the session picks the scope and enters it. It creates the scope, or the project, when none fits. Its system prompt tells it to name itself and find its home first.
- **R2.** A session enters a scope only through `reflection cd`. The Claude Code harness blocks `cd` in some cases. The single entry point also lets awm enforce R3.
  - Only `reflection cd` changes the scope a session occupies. R3 reads that record.
  - A plain `cd` to read another folder stays allowed.
  - Instructions carry the rule, with no hook to enforce it. A hook is the next step if sessions break it. Tony agreed on 2026-10-31.
- **R40.** A new session starts in a lobby. The lobby is one fixed folder per node, outside every git worktree. A session in the lobby occupies no scope and cannot commit. It reads its brief, routes itself (R1, R18), then calls `reflection cd`. Tony: "agree with your cd suggestions and lobby" (2026-10-31).
- **R41.** Tony's own terminal sessions count for R3. Tony agreed on 2026-10-31.
  - A terminal session holds its scope like any live session. awm starts no agent into that scope.
  - Tony opening a scope that an agent holds gets a warning. He is not blocked or queued.
  - A terminal opened inside a scope folder skips routing, because Tony chose the scope. One opened in the lobby, or outside every scope, gets the brief and routes itself (R1, R40).
- **R3.** A scope is one git worktree and holds at most one live session. A session is live while it works, while it is blocked on a question, while it waits for review, and while it waits on other sessions (`sessions.md` R51). A waiting session keeps its claim on the scope. Tony: "Waiting sessions  hold scope" (2026-11-03).
  - The worktree lies under `projects/<project>/`, in the project's own repository. `scope ensure` refuses any other path. A record that points into a separate clone falls outside the claim and trust checks, so awm refuses the scope's sessions without naming the cause.
- **R42.** An active agent session holds the claim on a scope. No card or other record holds it. The claim ends when the session ends. Tony: "if you are asking about what actually holds a scope as claimed, it is an active agent session. the claim dies with teh session" (2026-10-31).
  - A card's info panel shows each of its sessions as active or inactive (`queue.md` R62).
- **R4.** An agent may create a project, which is a git repo. Example: "try out this new tool `<github link>`" clones the tool as a project and enters a branch as a scope.
- **R43.** A scope in a cloned project uses a new `feat/<scope>` branch from the upstream default branch. The upstream default branch stays clean for pulls. The project gets `dev` and `release` branches only when it gets a deploy routine (R24). Tony: "sounds reasonable" (2026-10-31).
- **R5.** A scope outlives its sessions. It stays until a session removes it. awm never deletes a scope when a session ends, because the worktree can hold DVC pins and uncommitted files. Tony: "At least Im not organized enough yet to allow this automation."
- **R44.** These conditions block a scope delete. Tony: "ok" (2026-10-31).
  1. A live session holds the claim (R42). `force` never overrides this.
  2. The worktree has uncommitted or untracked files. `force` overrides this.
  3. A `.dvc` pin is uncommitted, or data under a committed pin differs from its pin (`dvc status`). `force` overrides this.
  4. The branch has commits that no other branch or remote holds. This blocks even when the delete keeps the branch. `force` overrides this. Tony: "always, for unmerged commits or dirty files" (2026-11-03).
  - A forced delete lists everything it discarded.
  - A delete fails only where work is lost. A gitignored file is marked as losable, so it never blocks a delete. Secrets are not a scope concern. DVC holds the data. Tony: "basic motivation is that scope delete should fail where work is lost. gitignored items are marked as loosable. secrets are out of the concern for scopes dvc handles data" (2026-11-03).
- **R142.** A scope keeps nothing it cannot lose outside git and DVC. The `.awm/` folder goes. Tony: "agree" (2026-11-03).
  - The scope brief moves into the journal. It is not a file in the branch, because every scope's own copy would conflict at each merge.
  - Notes an agent writes by hand go into the scope's committed `docs/` or into a journal post.
  - `history.md`, `mcp-opencode.json` and the `data` link go. The startup ritual reads the journal directly. DVC holds the data.
  - Local state for the DVC hooks sits in the worktree's git directory.
- **R143.** The scope brief gets an agent going and points it at the right places. It is not comprehensive. Tony: "it shoul get the agent going and looking at the right places. it doesnt need to be comprehensive" (2026-11-03).
  - The journal holds one brief per scope. `brief_read` returns it. `brief_set` writes a new brief, and `brief_edit` replaces one passage of it. Each write supersedes the last.
  - The instructions for the brief live in the descriptions of these verbs, not in the `debrief` skill. Tony: "dont use debrief as in we put the instructions on the tool, not the debrief skill" (2026-11-03).
  - The brief holds nothing the journal already holds, such as session history or decisions. Tony: "this should not be redundant with journals"
  - The brief is at most two sentences. A brief over 400 characters is refused. Tony: "the size should also be capped", "I think 2 sentences max is enough. 400 cap seems good" (2026-11-03).
  - The brief holds only what the scope is for. Rules go into the repo docs. The repo docs, `AGENTS.md` and the journal hold everything else. Tony: "rules go into the repo docs", "please consider that this works in conjunction with repo-level readmes, agents.md and other docs, AND the session specific journals so information is only about the scope." (2026-11-03).
  - The description of `brief_set` and `brief_edit` reads, in full: "The scope brief tells an agent what this scope is for within its project. It informs. It does not instruct: write no steps, commands or rules. Write at most two sentences, such as "for <the work this scope holds>". Name the scope's role: what its branch is for, the part of the project it works on, or whom it serves. When the work lives in a narrower part of the repo than the whole, give that path relative to the worktree. Do not describe the project, the plan or what done looks like. The repo's docs, AGENTS.md and the journal hold those. This is not a log. Change the brief only when the scope's role changes. A brief over 400 characters is refused." A test on 9 of mizar's scopes produced briefs of 80 to 167 characters. Tony: "Need to be more informational. Can use phrasing like for doing this", "These are good, next" (2026-11-03). The goal mentions went with the goal log (`fleet.md` R107 item 10).
  - The harness plugin (R135) gives the brief to a session each time the session enters a scope. A session started in a scope gets it from the harness's start hook. A session that moves with `reflection cd` gets it in the cd's followup message. `brief_read` stays for a reread. Tony: "Reflection cd has a followup message. Natural place to inject" (2026-11-03).
  - The startup ritual in `AGENTS.md` names no brief step. Its `.awm/` steps are rewritten in the same change that ships the injection, so no deployed doc drops a step before its replacement runs. Tony: "Make all changes in 1 go at the end" (2026-11-03).
- **R6.** A hygiene check finds scopes not in use and cleans them up. It triggers infrequently, for example every 10 new scopes, and acts only when action is needed. It is not an agent that churns on each new scope. Tony does not have to remember to run it.
- **R45.** The hygiene check (R6) runs after every 10 new scopes. Tony: "lets keep scope heal manual. otherwise the 10 scopes hygiene stays as proposed" (2026-10-31).
  - It removes a scope's worktree only when R44 needs no `force`, the branch is merged, and no session used the scope for an idle period such as 14 days. It keeps the branch so the scope can be restored.
  - It deletes no other scope. It puts one report on the pending queue that lists each held scope and why.
  - `scope heal`, the repair of scope files, stays a manual command apart from the hygiene check.
  - The count of new scopes is its only trigger. No timer runs it. Tony: "R45 only after 10, not time based" (2026-10-31).
- **R7.** A new session can need a scope that a live session occupies. When the scope clearly fits its task, the new session acts as follows:
  1. It asks Tony on the pending queue.
  2. It waits in a queue for the scope.
  3. awm notifies it when its turn comes. It enters the scope.
  4. It appends to its question that the conflict is now clear. It never withdraws the question. Tony: "these events may cause me to reconsider the scope layout and ask for new scopes."
- **R46.** The queue for a busy scope (R7) is first come, first served, by the time each session asked. Tony: "yes to both" (2026-10-31).
  - A waiting session follows Tony's answer when it arrives before the scope frees.
  - Sent to another scope, it leaves the queue and moves there.
  - Told to wait, it keeps its place.
  - With its task cancelled, it leaves the queue and ends.

## Gap from today

Status at the wave-2 gather (`feat/redux` 16da3979, 2026-11-04). `docs/redux-review/build-survey.md` § 3 holds the row for each requirement.

- **R142.** `scope_awm_sweep` runs once per node at T27. No one-shot moves the hand-written `.awm/` notes.
- **R143.** A T27 one-shot writes each scope's brief.
