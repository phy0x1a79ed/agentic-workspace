"""PreToolUse hook for Claude Code's Agent tool: deny the forked subagent kind."""
import hooklib

if __name__ == "__main__":
    if hooklib.tool_input(hooklib.read_event()).get("subagent_type") == "fork":
        hooklib.deny("Fork subagent_type is disabled by user settings.")
