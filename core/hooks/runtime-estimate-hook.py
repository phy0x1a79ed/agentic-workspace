"""Make the agent state how long a long shell step should take, and confront it when the step overruns.

Checks behaviour only: that an estimate exists and how the run compared with it. Whether the
step is worth running stays the model's call. Any error fails open, so a hook bug never blocks a
shell call.

The estimate sits in the call's description, or in a comment in the command: `# ~4m`. Claude Code
and the DeepSeek fork send a timeout and a background flag, so the hook asks for the estimate
before a long call. Codex sends the command alone, so the hook can ask nothing before the call.
The argument `--late` makes it time every call and flag a long run that stated no estimate.
"""
import json
import os
import re
import sys
import time

import hooklib

LONG_TIMEOUT_MS = 5 * 60 * 1000
LONG_RUN_S = 60
OVERRUN_FACTOR = 2
STATE_DIR = os.path.expanduser("~/.claude/hook-state/runtime-estimate")
STATE_TTL_S = 2 * 86400

UNIT_S = {"s": 1, "m": 60, "h": 3600, "d": 86400}
ESTIMATE = re.compile(
    r"~?\s*(\d+(?:\.\d+)?)(?:\s*[-–]\s*(\d+(?:\.\d+)?))?\s*"
    r"(s|secs?|seconds?|m|mins?|minutes?|h|hrs?|hours?|d|days?)\b",
    re.IGNORECASE,
)
OPEN_ENDED = re.compile(r"\b(open-ended|ongoing|until stopped)\b", re.IGNORECASE)
COMMENT = re.compile(r"(?:^|\s)#([^\n]*)")

DENY_REASON = (
    "This shell call {why}, so state how long you expect it to take before running it. "
    "Add an estimate to the description, e.g. \"Run the crate tests (~4m)\" or \"(90s)\". "
    "Weigh that cost against what the step will tell you: if a cheaper step answers the same "
    "question (one test instead of the suite, a bounded search instead of a recursive scan), "
    "run that instead. Set the timeout to about twice the estimate. For a server or watcher "
    "that runs until stopped, write \"(open-ended)\"."
)
OVERRUN_NOTE = (
    "Runtime check: you estimated {est} for this step and it took {took}, over {factor}x the "
    "estimate. Before running it or anything like it again, say why the estimate was wrong and "
    "whether a cheaper step would answer the same question."
)
LATE_NOTE = (
    "Runtime check: this step took {took} and stated no estimate. Before a step likely to take "
    "more than a minute, state how long it should take, as a comment in the command such as "
    "`# ~4m`, and weigh that cost against what the step tells you: if a cheaper step answers the "
    "same question, run that instead."
)


def estimate_seconds(text):
    """Return the estimate in seconds, 0 for open-ended, or None when the text states none."""
    if OPEN_ENDED.search(text):
        return 0
    match = ESTIMATE.search(text)
    if not match:
        return None
    value = float(match.group(2) or match.group(1))
    return value * UNIT_S[match.group(3)[0].lower()]


def stated_estimate(tool_input):
    """The estimate in the description or in a comment of the command."""
    comments = " ".join(m.group(1) for m in COMMENT.finditer(str(tool_input.get("command") or "")))
    return estimate_seconds(f"{tool_input.get('description') or ''} {comments}")


def human(seconds):
    for unit, size in (("h", 3600), ("m", 60)):
        if seconds >= size:
            return f"{seconds / size:.1f}{unit}"
    return f"{seconds:.0f}s"


def state_path(event):
    return os.path.join(STATE_DIR, re.sub(r"[^\w-]", "_", event.get("tool_use_id", "")) + ".json")


def pre(event, late):
    tool_input = hooklib.tool_input(event)
    background = bool(tool_input.get("run_in_background"))
    timeout = tool_input.get("timeout") or tool_input.get("timeoutMs") or 0
    seconds = stated_estimate(tool_input)
    if seconds is None and (background or timeout > LONG_TIMEOUT_MS):
        why = "runs in the background" if background else f"sets a {human(timeout / 1000)} timeout"
        hooklib.deny(DENY_REASON.format(why=why))
    if (seconds or (late and seconds is None)) and not background and event.get("tool_use_id"):
        os.makedirs(STATE_DIR, exist_ok=True)
        with open(state_path(event), "w") as f:
            json.dump({"estimate_s": seconds, "start": time.time()}, f)


def post(event, late):
    path = state_path(event)
    try:
        with open(path) as f:
            record = json.load(f)
    except (OSError, ValueError):
        return
    os.remove(path)
    took = time.time() - record["start"]
    estimate = record["estimate_s"]
    if estimate is None:
        if late and took > LONG_RUN_S:
            hooklib.add_context("PostToolUse", LATE_NOTE.format(took=human(took)))
    elif took > OVERRUN_FACTOR * estimate:
        hooklib.add_context("PostToolUse", OVERRUN_NOTE.format(est=human(estimate), took=human(took), factor=OVERRUN_FACTOR))


def sweep():
    cutoff = time.time() - STATE_TTL_S
    for name in os.listdir(STATE_DIR):
        path = os.path.join(STATE_DIR, name)
        if os.path.getmtime(path) < cutoff:
            os.remove(path)


if __name__ == "__main__":
    try:
        event = hooklib.read_event()
        late = "--late" in sys.argv[1:]
        if event.get("tool_name") in hooklib.SHELL_TOOLS:
            if event.get("hook_event_name") == "PostToolUse":
                post(event, late)
                if os.path.isdir(STATE_DIR):
                    sweep()
            else:
                pre(event, late)
    except Exception:
        pass
    sys.exit(0)
