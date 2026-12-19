The global and workspace instructions above were written for Claude Code. You run in the DeepSeek harness. Follow their substance with this harness's own tools:

- Bash is `bash`. Read, Write and Edit are `read`, `write` and `edit`.
- TaskCreate, TaskUpdate and TodoWrite are `todo_write`.
- The Explore agent and the Task tool are `subagent`.
- EnterPlanMode is `reflection(verb="enter_plan")`. End your turn after the call, and your next turn runs in plan mode.
- ExitPlanMode is `exit_plan_mode`. Its approval is the one the instructions speak of: list the tasks with `todo_write`, run `reflection(verb="compact", args={followup:"proceed with the plan"})`, and end your turn.
- The awm tools are the tools of the `awm` MCP server. Call them as `tool(verb=..., args=...)` the way the instructions show.
- Skills live in your skills folder. Open a skill when the instructions name it.

Skip any directive about a Claude Code feature that has no match here: slash commands, IDE integrations, Remote Control and tool listings of Claude Code. To ask the user something, ask it in plain text in an open chat. In a background session, call `operations(verb="request_human", args={kind:"blocked", reason:<why>})` instead.
