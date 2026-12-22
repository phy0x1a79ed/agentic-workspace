"""What the awm hook files share. Standard library only: a hook runs under `python3 -S` on every tool call.

A block is exit code 2 with the reason on stderr, which Claude Code, Codex and the DeepSeek fork
all read the same way. Context for the model is `additionalContext` in the JSON on stdout.
"""
import json
import sys

SHELL_TOOLS = ("Bash", "bash")


def read_event():
    """The hook payload, or an empty one when stdin is not JSON."""
    try:
        event = json.load(sys.stdin)
    except ValueError:
        return {}
    return event if isinstance(event, dict) else {}


def tool_input(event):
    value = event.get("tool_input")
    return value if isinstance(value, dict) else {}


def shell_command(event):
    """The command of a shell tool call, else an empty string."""
    command = tool_input(event).get("command")
    return command if isinstance(command, str) else ""


def deny(reason):
    print(reason, file=sys.stderr)
    sys.exit(2)


def add_context(event_name, text):
    json.dump({"hookSpecificOutput": {"hookEventName": event_name, "additionalContext": text}}, sys.stdout)
