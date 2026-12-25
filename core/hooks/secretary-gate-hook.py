"""PreToolUse hook that keeps the secretary seat to drafts and off its own gate.

The secretary is the session whose Claude Code session record, or an ancestor process's, is or
was named `seat:room/secretary/main`, or that started or runs in the seat's folder. Every other
session passes untouched.
"""
import json
import os
import re
import shlex
from pathlib import Path

import hooklib

SEAT = "secretary/main"
SESSION_NAME = "seat:room/" + SEAT
SEAT_DIR = re.compile(r"/projects/secretary/main(/|$)")

DRAFTS = (
    "Make it a draft: Gmail via social tony_draft (channel post kind=inbox action=draft), "
    "other channels as a Report with basic show. Tony sends it himself. "
    "A browser action passes when it names kind=browser."
)
GATE = "This is your gate. Ask Tony."

# Where each verb may still reach beyond the secretary's own seat: drafts, sessions, a browser, Tony's drive
# and the events of his own calendar, which take no guests.
REACHES = {"post": {"inbox", "peer", "browser", "calendar"}, "patch": {"drive", "calendar"}}
OPENS_TO_PEOPLE = {"bot", "room", "site", "machine"}
SOCIAL_SENDS = {"send", "react", "forward", "chat_patch"}

GATE_PATHS = re.compile(
    r"core/hooks/(secretary-gate|hooklib\.py|table\.json)"
    r"|hooks_reconcile\.rs"
    r"|\.claude/(settings[^/\s]*\.json|sessions/|jobs/)"
)
SHELL_WRITES = re.compile(
    r">|\b(sed|perl)\s+(-\w+\s+)*-i|\b(tee|mv|cp|rm|ln|chmod|truncate|dd|install|patch|python3?|jq)\b"
    r"|\bgit\s+(checkout|restore|apply|mv|rm|reset|merge|rebase|cherry-pick|stash)\b"
)
SHELL_SENDS = re.compile(r"\bawm\s+(channel\s+(post|patch|open)|social\s+(send|react|forward|chat_patch))\b|/invoke\b")
DISCARDS = re.compile(r"(\d|&)?>>?\s*/dev/null\b|\d?>&\d")


def ancestors():
    pid = os.getppid()
    for _ in range(12):
        if pid <= 1:
            return
        yield pid
        try:
            pid = int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            return


def is_secretary(event):
    if SEAT_DIR.search(str(event.get("cwd", ""))):
        return True
    sessions = Path(os.environ.get("CLAUDE_CONFIG_DIR") or Path.home() / ".claude") / "sessions"
    for pid in ancestors():
        try:
            record = json.loads((sessions / f"{pid}.json").read_text())
        except (OSError, ValueError):
            continue
        names = [record.get("name")] + [f.get("name") for f in record.get("formerNames") or [] if isinstance(f, dict)]
        if SESSION_NAME in names or SEAT_DIR.search(str(record.get("cwd", ""))):
            return True
    return False


def call_args(tool_input):
    args = tool_input.get("args")
    if isinstance(args, str):
        try:
            args = json.loads(args)
        except ValueError:
            args = {}
    return args if isinstance(args, dict) else {}


def channel_sends(tool_input):
    verb, args = tool_input.get("verb"), call_args(tool_input)
    kind, name = args.get("kind") or None, args.get("name") or None
    if verb == "open":
        return kind in OPENS_TO_PEOPLE
    if verb not in REACHES:
        return False
    if kind in (None, "seat") and name in (None, SEAT):
        return False
    return kind not in REACHES[verb]


def touches_gate(event, text):
    """Whether the text names a gate path, other than the temp folder of the session's own job."""
    job = re.escape(str(event.get("session_id", ""))[:8])
    if job and ".." not in text:
        text = re.sub(rf"\.claude/jobs/{job}/tmp(?![\w.-])", "", text)
    return bool(GATE_PATHS.search(text))


def shell_sends(command):
    """Whether the command sends: every send verb in it counts, except a help page or a browser post."""
    lex = shlex.shlex(command.replace("\\\n", " "), posix=True, punctuation_chars=";&|()\n")
    lex.whitespace, lex.whitespace_split, lex.commenters = " \t\r", True, ""
    calls = [[]]
    try:
        for word in lex:
            if set(word) <= set(";&|()\n"):
                calls.append([])
            else:
                calls[-1].append(word)
    except ValueError:
        calls = []
    harmless = 0
    for call in calls:
        if not SHELL_SENDS.match(" ".join(call[:3])):
            continue
        kinds = {value for flag, value in zip(call, call[1:]) if flag == "--kind"}
        kinds |= {word[len("--kind="):] for word in call if word.startswith("--kind=")}
        browses = call[1:3] == ["channel", "post"] and kinds == {"browser"}
        harmless += browses or "--help" in call or "-h" in call
    return len(SHELL_SENDS.findall(command)) > harmless


def verdict(event):
    tool, tool_input = event.get("tool_name", ""), hooklib.tool_input(event)
    if tool == "mcp__awm__channel":
        return DRAFTS if channel_sends(tool_input) else None
    if tool == "mcp__awm__social":
        return DRAFTS if tool_input.get("verb") in SOCIAL_SENDS else None
    if tool in hooklib.SHELL_TOOLS:
        command = hooklib.shell_command(event)
        if touches_gate(event, command) and SHELL_WRITES.search(DISCARDS.sub("", command)):
            return GATE
        return DRAFTS if shell_sends(DISCARDS.sub("", command)) else None
    path = tool_input.get("file_path") or tool_input.get("notebook_path") or ""
    return GATE if touches_gate(event, str(path)) else None


if __name__ == "__main__":
    event = hooklib.read_event()
    reason = verdict(event)
    if reason and is_secretary(event):
        hooklib.deny(reason)
