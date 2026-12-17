"""PreToolUse hook: deny the shell command that kills every tmux session of the user."""
import re

import hooklib

REASON = "Blocked: tmux kill-server kills ALL tmux sessions for the user. Use tmux kill-session -t <name> instead."

if __name__ == "__main__":
    if re.search(r"tmux\s+kill-server", hooklib.shell_command(hooklib.read_event())):
        hooklib.deny(REASON)
