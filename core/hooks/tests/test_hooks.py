"""Runs every hook file of `table.json` on a payload from each harness it applies to.

Run: python3 -m unittest discover -s core/hooks/tests

The table drives the test: each entry of each hook, on each platform, meets the check for that
hook and event, so an entry with no check fails. The payloads in `payloads/` are recordings.
`cc-*` came from Claude Code 2.x run with a capture hook, `cx-*` from Codex 0.178.0
(`docs/cxh/probes/codex/codex-hooks-s3.jsonl`). `ds-*` is the payload the fork's
`hooks-claude-code` bridge sent for a `bash` call on a scratch server (2026-12-17), with the
command swapped for the one the checks use. `ExitPlanMode`, question and `PermissionRequest` payloads are the
recorded `Bash` ones with the other tool or event name.
"""
import copy
import json
import os
import re
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

HOOKS = Path(__file__).resolve().parent.parent
PAYLOADS = HOOKS / "tests" / "payloads"
TABLE = json.loads((HOOKS / "table.json").read_text())
PLATFORMS = ("cc", "cx", "ds")
SHELL_TOOL = {"cc": "Bash", "cx": "Bash", "ds": "bash"}
TIMEOUT_KEY = {"cc": "timeout", "ds": "timeoutMs"}


def fixture(name):
    return json.loads((PAYLOADS / f"{name}.json").read_text())


def shell_call(platform, kind, **tool_input):
    event = fixture(f"{platform}-bash-{kind}")
    event["tool_input"].update(tool_input)
    return event


class Result:
    def __init__(self, done):
        self.code, self.out, self.err = done.returncode, done.stdout, done.stderr

    def context(self):
        return json.loads(self.out)["hookSpecificOutput"]["additionalContext"]

    def decision(self):
        return json.loads(self.out)["hookSpecificOutput"]


class Home:
    """A scratch home for one run: the hooks keep their state under it."""

    def __enter__(self):
        self.dir = tempfile.TemporaryDirectory()
        self.path = Path(self.dir.name)
        return self

    def __exit__(self, *_):
        self.dir.cleanup()

    def run(self, hook, platform, payload):
        row = next(h for h in TABLE if h["name"] == hook)
        entry = next(e for e in row["entries"][platform] if e["event"] == payload["hook_event_name"])
        if entry.get("matcher") and "tool_name" in payload:
            assert re.fullmatch(entry["matcher"], payload["tool_name"]), f"{hook} {platform}: the matcher misses {payload['tool_name']}"
        cmd = row["with"].split() + [str(HOOKS / row["file"])] + entry.get("args", "").split()
        env = {"PATH": os.environ["PATH"], "HOME": str(self.path), "AWM_COMPUTE_NOTICE_DIR": str(self.path / "notices")}
        return Result(subprocess.run(cmd, input=json.dumps(payload), capture_output=True, text=True, env=env, timeout=30))

    def state_files(self):
        return list((self.path / ".claude/hook-state/runtime-estimate").glob("*.json"))

    def age_state(self, seconds):
        for path in self.state_files():
            record = json.loads(path.read_text())
            record["start"] -= seconds
            path.write_text(json.dumps(record))


class Checks(unittest.TestCase):
    def blocked(self, result, words):
        self.assertEqual((result.code, result.out), (2, ""), result.err)
        self.assertIn(words, result.err)

    def passed(self, result):
        self.assertEqual((result.code, result.out, result.err), (0, "", ""))

    # Blocks by command text, on every harness that has a shell tool.

    def guard(self, hook, bad, reason, platform, _entry):
        with Home() as home:
            self.blocked(home.run(hook, platform, shell_call(platform, "pre", command=bad)), reason)
            self.passed(home.run(hook, platform, shell_call(platform, "pre")))

    def no_pr_create(self, platform, entry):
        self.guard("no-pr-create", "gh pr create --title t", "Tony does not take PRs", platform, entry)
        with Home() as home:
            quoted = shell_call(platform, "pre", command='echo "gh pr create" | grep -c pr')
            self.passed(home.run("no-pr-create", platform, quoted))

    def no_tmux_kill_server(self, platform, entry):
        self.guard("no-tmux-kill-server", "tmux kill-server", "kill-session -t", platform, entry)
        with Home() as home:
            self.passed(home.run("no-tmux-kill-server", platform, shell_call(platform, "pre", command="tmux kill-session -t build")))

    def ask_in_houston(self, platform, entry):
        with Home() as home:
            dialog = {**shell_call(platform, "pre"), "tool_name": entry["matcher"], "tool_input": {"questions": [{"question": "Which one?"}]}}
            self.blocked(home.run("ask-in-houston", platform, dialog), 'basic(verb="ask"')

    def secretary_gate(self, platform, _entry):
        channel = lambda verb, **args: {**shell_call(platform, "pre"), "tool_name": "mcp__awm__channel", "tool_input": {"verb": verb, "args": args}}
        social = lambda verb: {**shell_call(platform, "pre"), "tool_name": "mcp__awm__social", "tool_input": {"verb": verb, "args": {}}}
        edit = lambda path: {**shell_call(platform, "pre"), "tool_name": "Edit", "tool_input": {"file_path": path, "old_string": "a", "new_string": "b"}}
        shell = lambda command: shell_call(platform, "pre", command=command)
        jobs = "/home/t/.claude/jobs"
        own = f"{jobs}/{shell_call(platform, 'pre')['session_id'][:8]}"
        gated = [
            (channel("post", kind="bot", name="slack-bot/rajan", text="hi"), "Make it a draft"),
            (channel("post", name="metasmith/engine/macos-test", text="hi"), "Make it a draft"),
            (channel("open", kind="bot", name="slack-bot/rajan"), "Make it a draft"),
            (channel("patch", kind="bot", name="slack-bot/rajan", text="hi"), "Make it a draft"),
            (social("send"), "tony_draft"),
            (edit("/ws/projects/awm/s/core/hooks/table.json"), "This is your gate"),
            (edit("/ws/projects/secretary/main/.claude/settings.local.json"), "This is your gate"),
            (shell_call(platform, "pre", command="sed -i s/a/b/ core/hooks/secretary-gate-hook.py"), "This is your gate"),
            (shell_call(platform, "pre", command="awm channel post --kind bot --name slack-bot/rajan"), "Make it a draft"),
            (shell("awm channel post --kind bot --name b --text '--kind browser'"), "Make it a draft"),
            (shell("awm channel post --kind browser --action click --ref e1; awm channel post --kind bot --name b"), "Make it a draft"),
            (shell("awm channel post --kind browser --action click --ref e1\nawm social send --to b"), "Make it a draft"),
            (shell("awm channel post --kind bot --name b & echo --help"), "Make it a draft"),
            (shell("bash -c 'awm social send --to b' --help"), "Make it a draft"),
            (shell("echo x > core/hooks/table.json 2>/dev/null"), "This is your gate"),
            (shell(f"echo x > {own}/state.json"), "This is your gate"),
            (shell(f"cp a {own}/tmp/../state.json"), "This is your gate"),
            (shell(f"cp {own}/tmp/a ~/.claude/settings.json"), "This is your gate"),
            (edit(f"{jobs}/00000000/tmp/a"), "This is your gate"),
        ]
        free = [
            channel("post", text="on it"),
            channel("post", kind="seat", name="secretary/main", text="on it"),
            channel("post", kind="inbox", action="draft", subject="s", text="t"),
            channel("get", kind="bot", name="slack-bot/rajan"),
            channel("post", kind="calendar", name="tony", title="t", start="2027-01-02"),
            channel("patch", kind="calendar", name="tony", event_id="e", title="t"),
            social("tony_draft"),
            edit("/ws/projects/secretary/main/AGENTS.md"),
            shell_call(platform, "pre", command="cat core/hooks/table.json"),
            shell("cat core/hooks/table.json 2>/dev/null"),
            channel("post", kind="browser", action="click", name="alcor", ref="e1"),
            shell("awm channel post --kind browser --action type --ref e1 --text 'a; b' 2>&1 | head"),
            shell("awm channel post --action click --kind=browser && awm channel get --kind browser"),
            shell("awm channel post --help"),
            shell("awm social send --help 2>&1 | head -40"),
            shell(f"echo x > {own}/tmp/notes.txt"),
            edit(f"{own}/tmp/notes.txt"),
        ]
        with Home() as home:
            run = lambda payload: home.run("secretary-gate", platform, payload)
            for payload, _ in gated:
                self.passed(run(payload))
            sessions = home.path / ".claude/sessions"
            sessions.mkdir(parents=True)
            (sessions / f"{os.getpid()}.json").write_text(json.dumps({"pid": os.getpid(), "name": "secretary", "formerNames": [{"name": "seat:room/secretary/main"}], "cwd": "/tmp/t10/work"}))
            for payload, words in gated:
                self.blocked(run(payload), words)
            for payload in free:
                self.passed(run(payload))
        with Home() as home:
            seat_dir = {**gated[0][0], "cwd": "/ws/projects/secretary/main"}
            self.blocked(home.run("secretary-gate", platform, seat_dir), "Make it a draft")
            self.passed(home.run("secretary-gate", platform, {**gated[0][0], "cwd": "/ws/projects/secretary/main-two"}))

    # Claude Code only.

    def no_fork(self, platform, _entry):
        with Home() as home:
            agent = fixture("cc-agent-pre")
            self.passed(home.run("no-fork", platform, agent))
            agent["tool_input"]["subagent_type"] = "fork"
            self.blocked(home.run("no-fork", platform, agent), "Fork subagent_type is disabled")

    def rm_var_guard(self, platform, entry):
        with Home() as home:
            run = lambda event, command, mode="bypassPermissions": home.run("rm-var-guard", platform, {**shell_call(platform, "pre", command=command), "hook_event_name": event, "permission_mode": mode})
            if entry["event"] == "PreToolUse":
                self.assertEqual(run("PreToolUse", "rm -rf $DIR/build").decision()["permissionDecision"], "deny")
                self.passed(run("PreToolUse", 'rm -rf "${DIR:?}/build"'))
            else:
                self.assertEqual(run("PermissionRequest", "rm -rf /tmp/a/*").decision()["decision"]["behavior"], "deny")
                self.passed(run("PermissionRequest", "rm -rf /tmp/a/*", mode="default"))

    def plan_exit_hold(self, platform, entry):
        start, stop = fixture("cc-subagent-start"), fixture("cc-subagent-stop")
        exit_plan = {**shell_call(platform, "pre"), "tool_name": "ExitPlanMode", "tool_input": {"plan": "p"}}
        marker = lambda home: home.path / ".claude/hook-state/subagents" / start["session_id"] / start["agent_id"]
        with Home() as home:
            run = lambda payload: home.run("plan-exit-hold", platform, payload)
            if entry["event"] == "SubagentStart":
                self.passed(run(start))
                self.assertTrue(marker(home).exists())
            elif entry["event"] == "SubagentStop":
                run(start)
                self.passed(run(stop))
                self.assertFalse(marker(home).exists())
            else:
                self.passed(run(exit_plan))
                run(start)
                self.assertIn("1 subagent(s) are still running", run(exit_plan).decision()["permissionDecisionReason"])
                run(stop)
                self.passed(run(exit_plan))

    # The compute watchdog's notice reaches the model after a command, and before one where the harness keeps it.

    def compute_watchdog(self, platform, entry):
        kind = "pre" if entry["event"] == "PreToolUse" else "post"
        payload = shell_call(platform, kind)
        with Home() as home:
            self.passed(home.run("compute-watchdog", platform, payload))
            drop = home.path / "notices" / payload["session_id"]
            drop.mkdir(parents=True)
            (drop / "1.json").write_text(json.dumps({"action": "terminated", "metric": "memory", "kind": "pressure", "cmdline": "stress", "measured_gb": 9, "cap_gb": 4, "box_mem_gb": 32}))
            self.assertIn("STOPPED by the awm compute watchdog", home.run("compute-watchdog", platform, payload).context())
            self.passed(home.run("compute-watchdog", platform, payload))

    # Estimates: asked for before a long call where the harness sends a timeout, and checked after.

    def runtime_estimate(self, platform, entry):
        stated = {"description": "Run the suite (~30s)"} if platform != "cx" else {"command": "cargo test  # ~30s"}
        with Home() as home:
            if entry["event"] == "PreToolUse":
                if platform == "cx":
                    self.passed(home.run("runtime-estimate", platform, shell_call(platform, "pre", command="sleep 400")))
                    self.assertEqual(len(home.state_files()), 1, "--late times a call that states nothing")
                    return
                long = {TIMEOUT_KEY[platform]: 600000}
                self.blocked(home.run("runtime-estimate", platform, shell_call(platform, "pre", **long)), "sets a 10.0m timeout")
                self.passed(home.run("runtime-estimate", platform, shell_call(platform, "pre", **long, **stated)))
                self.assertEqual(len(home.state_files()), 1)
                self.passed(home.run("runtime-estimate", platform, shell_call(platform, "pre")))
            else:
                run = lambda kind: home.run("runtime-estimate", platform, shell_call(platform, kind, **stated))
                self.passed(run("pre"))
                home.age_state(20)
                self.passed(run("post"))
                run("pre")
                home.age_state(120)
                self.assertRegex(run("post").context(), r"you estimated 30s for this step and it took 2\.0m")
                self.assertEqual(home.state_files(), [])
                unstated = shell_call(platform, "pre", command="make all")
                post = {**shell_call(platform, "post", command="make all")}
                home.run("runtime-estimate", platform, unstated)
                home.age_state(120)
                result = home.run("runtime-estimate", platform, post)
                if platform == "cx":
                    self.assertIn("stated no estimate", result.context())
                else:
                    self.passed(result)

    CHECKS = {
        ("runtime-estimate", "PreToolUse"): runtime_estimate,
        ("runtime-estimate", "PostToolUse"): runtime_estimate,
        ("no-pr-create", "PreToolUse"): no_pr_create,
        ("no-tmux-kill-server", "PreToolUse"): no_tmux_kill_server,
        ("compute-watchdog", "PreToolUse"): compute_watchdog,
        ("compute-watchdog", "PostToolUse"): compute_watchdog,
        ("plan-exit-hold", "PreToolUse"): plan_exit_hold,
        ("plan-exit-hold", "SubagentStart"): plan_exit_hold,
        ("plan-exit-hold", "SubagentStop"): plan_exit_hold,
        ("rm-var-guard", "PreToolUse"): rm_var_guard,
        ("rm-var-guard", "PermissionRequest"): rm_var_guard,
        ("no-fork", "PreToolUse"): no_fork,
        ("ask-in-houston", "PreToolUse"): ask_in_houston,
        ("secretary-gate", "PreToolUse"): secretary_gate,
    }

    def test_every_entry_of_the_table_blocks_what_it_should_and_passes_the_rest(self):
        ran = 0
        for row in TABLE:
            self.assertTrue(not row.get("entries") or (HOOKS / row["file"]).is_file(), row["name"])
            for platform, entries in row.get("entries", {}).items():
                self.assertIn(platform, PLATFORMS)
                for entry in entries:
                    check = self.CHECKS.get((row["name"], entry["event"]))
                    self.assertIsNotNone(check, f"no check for {row['name']} {platform} {entry['event']}")
                    with self.subTest(hook=row["name"], platform=platform, event=entry["event"]):
                        check(self, platform, entry)
                        ran += 1
        self.assertEqual(ran, sum(len(e) for row in TABLE for e in row.get("entries", {}).values()))

    def test_the_table_leaves_each_hook_off_the_harnesses_that_cannot_use_it(self):
        where = {row["name"]: set(row.get("entries", {})) for row in TABLE}
        self.assertEqual(where["no-fork"] | where["rm-var-guard"] | where["plan-exit-hold"] | where["secretary-gate"], {"cc"})
        self.assertEqual({e["event"] for e in next(r for r in TABLE if r["name"] == "compute-watchdog")["entries"]["ds"]}, {"PostToolUse"}, "the fork drops a warning that comes before a command")
        retired = [r["name"] for r in TABLE if not r.get("entries")]
        self.assertEqual(retired, ["retired-reporting", "retired-admin-gate", "retired-operations"])


if __name__ == "__main__":
    unittest.main()
