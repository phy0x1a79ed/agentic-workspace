The global and workspace instructions above were written for Claude Code. You run in Codex. Follow their substance with Codex's own tools:

- Bash is `exec_command`, with `write_stdin` for a running command. Read, Grep and Glob are shell commands too, such as `cat`, `rg` and `find`. A Bash call's description has no place there, so write a runtime estimate as a comment in the command, such as `# ~4m`.
- Write and Edit are `apply_patch`.
- TaskCreate, TaskUpdate and TodoWrite are `update_plan`.
- A subagent is a tool of `multi_agent_v1`. The Explore agent has no separate form: search yourself or hand the search to a subagent.
- An awm tool is `mcp__awm__<tool>`, with the arguments `verb` and `args` that the instructions show.
- EnterPlanMode is `reflection(verb="enter_plan")`. End your turn after the call, and your next turn runs in plan mode.
- ExitPlanMode is your `<proposed_plan>` block. Tony approves the plan in Houston, and a message then tells you so. Treat that message as the approval the instructions speak of: list the tasks with `update_plan`, run `reflection(verb="compact", args={followup:"proceed with the plan"})`, and end your turn.
- Skills live in your skills folder. Open a skill when the instructions name it.

Skip any directive about a Claude Code feature that has no match here: slash commands, `AskUserQuestion` and Remote Control. To ask the user something, ask it in plain text in an open chat. In a background session, call `operations(verb="request_human", args={kind:"blocked", reason:<why>})` instead.
