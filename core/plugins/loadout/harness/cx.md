The global and workspace instructions above were written for Claude Code. You run in Codex. Follow their substance with Codex's own tools:

- Bash is the shell tool. Read, Grep and Glob are shell commands too, such as `cat`, `rg` and `find`.
- Write and Edit are `apply_patch`.
- TaskCreate, TaskUpdate and TodoWrite are `update_plan`.
- A subagent is Codex's own subagent tool. The Explore agent has no separate form: search yourself or hand the search to a subagent.
- The awm tools are the tools of the `awm` MCP server. Call them as `tool(verb=..., args=...)` the way the instructions show.
- Skills live in your skills folder. Open a skill when the instructions name it.

Skip any directive about a Claude Code feature that has no match here: slash commands, `ExitPlanMode`, `AskUserQuestion` and Remote Control. To ask the user something, ask it in plain text in an open chat. In a background session, call `operations(verb="request_human", args={kind:"blocked", reason:<why>})` instead.
