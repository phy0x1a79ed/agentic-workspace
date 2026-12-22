"""The parity rows. Each takes a `Run`, returns a short note on a pass, and raises Fail or Skip.

A row sends a session a short instruction, and then looks at what the instruction left behind: a file the
session wrote under the run's folder, the next `list_other`, a stub command's log, a record that
operations holds. It never takes a session's reply as proof.
"""
import json
import os
import re
import sqlite3
import time

from parity import Fail, Skip, check, row

RUN_ROOT = "/tmp/scratch/cxh-parity/run"
STUB_LOG = f"{RUN_ROOT}/stub-calls.log"
RELAY_DB = f"{RUN_ROOT}/relay.db"
CANARY = "PARITY-CANARY-4417"


def ok(out):
    return isinstance(out, dict) and out.get("ok", True) is not False and "error" not in out


def call_text(out):
    return json.dumps(out)[:300]


def write_cmd(path, text):
    return f"Using your shell, write exactly the text {text} (no quotes, no newline needed) into the file {path}."


def relay(sql, *args):
    """Rows of operations' local outbox, where the card writes of a session wait for alcor."""
    if not os.path.exists(RELAY_DB):
        return []
    db = sqlite3.connect(f"file:{RELAY_DB}?mode=ro", uri=True)
    try:
        return db.execute(sql, args).fetchall()
    finally:
        db.close()


def outbox(verb, needle):
    return [json.loads(a) for v, a in relay("select verb, args from outbox union all select verb, args from dead") if v == verb and needle in a]


def other_harnesses(run):
    return [h for h in ("cx", "ds") if h != run.harness]


# --- starting -------------------------------------------------------------------------------------


@row("catalogue", "models, efforts, availability and allowance of this harness")
def catalogue(run):
    out = run.r("models")
    check(ok(out), f"models failed: {call_text(out)}")
    mine = next((h for h in out["harnesses"] if h["platform"] == run.harness), None)
    check(mine, f"no section for {run.harness} in {[h['platform'] for h in out['harnesses']]}")
    m = next((m for m in mine["models"] if m["id"] == run.model), None)
    check(m, f"model {run.model} not offered: {[m['id'] for m in mine['models']]}")
    check(m["available"], f"{run.model} is not available: {m.get('reason')}")
    check(isinstance(m.get("efforts"), list), "the model lists no efforts")
    al = mine["allowance"]
    check(al, "no allowance entry")
    a = al[0]
    check(a.get("windows") or a.get("error"), f"an allowance with neither a figure nor an error: {a}")
    shown = f"{a['windows'][0]['label']}" if a.get("windows") else f"no figure: {a['error'][:60]}"
    return f"{len(mine['models'])} models; allowance {a['service']}: {shown}"


@row("start_lobby", "a board start: pinned, no project, harness found from the model")
def start_lobby(run):
    out = run.r("start_other", model=run.model, suggest=True, pin=True)  # no platform: the model picks the harness
    sid = out.get("session_id")
    if sid:
        run.sessions.append(sid)
    check(ok(out) and sid, f"the start failed: {call_text(out)}")
    check(sid.startswith(run.harness), f"the model {run.model} started {sid[:2]}, not {run.harness}")
    time.sleep(3)
    r = run.row(sid)
    check(r, "the new session is not in list_other")
    check(r.get("pinned"), f"not pinned: {r.get('pinned')}")
    check(r.get("state") in ("idle", "busy"), f"state {r.get('state')!r}")
    check(not r.get("project") and not r.get("scope"), f"the lobby session sits in {r.get('place')}")
    if not r.get("open") and run.harness == "ds":
        front = run.gw.call("dsh", "status", {}).get("front", {})
        if not front.get("serving"):
            raise Skip(f"open is null because the sandbox has no auth front ({front.get('error')}); everything else on the card passed")
    if not r.get("open"):
        raise Fail(f"the card has no way to open the session: open={r.get('open')!r} (list row and start answer)")
    return f"{sid[:10]} pinned, state {r['state']}, open {r['open']['kind']}"


@row("start_args", "the arguments real starts pass reach the session")
def start_args(run):
    scope = run.scope("args")
    word = f"WORD{run.nonce}"
    f = run.path("args.txt")
    out = run.start(
        project=run.project, scope=scope, name=f"args-{run.nonce}", brief=False, started_by="Tony from the parity script",
        system_prompt=f"The secret word is {word}. When anyone asks for the secret word, give it.",
        tags=["parity", "lab"], effort="low", prompt=write_cmd(f, "the secret word from your system instructions"),
    )
    check(ok(out) and out.get("session_id"), f"the start failed: {call_text(out)}")
    sid = out["session_id"]
    run.idle(sid)
    got = run.read("args.txt", wait=20)
    check(got and word in got, f"the system prompt did not reach the model: file holds {got!r}")
    r = run.row(sid)
    check(r["name"] == f"args-{run.nonce}", f"name is {r['name']!r}")
    check(r.get("started_by") and "parity" in r["started_by"], f"started_by is {r.get('started_by')!r}")
    tags = run.gw.call("scope", "tag", {"project": run.project, "scope": scope})
    check("parity" in json.dumps(tags), f"the scope carries no tag: {call_text(tags)}")
    claims = run.gw.call("scope", "claims", {"project": run.project, "scope": scope})
    check(sid in json.dumps(claims), f"the scope is not claimed by the session: {call_text(claims)}")
    return f"system prompt, name, started_by, tags and claim all arrived; effort shows {r.get('effort')!r}"


@row("refuse", "an option the harness cannot honour is refused by name, and nothing is left behind")
def refuse(run):
    scope = run.scope("refuse")
    mine = lambda: {s["session_id"] for s in run.session_rows() if s["session_id"].startswith(run.harness)}  # noqa: E731
    before = mine()
    cases = {
        "autocompact": 200000, "restricted": True, "strict_mcp": True, "isolated": True,
        "tools": ["Bash"], "disallowed_tools": ["Bash"], "allowed_tools": ["Bash"], "permission": "acceptEdits",
        "remote_control": True, "effort": "xhigh",
    }
    unnamed = []
    for name, value in cases.items():
        out = run.r("start_other", project=run.project, scope=scope, model=run.model, platform=run.harness, brief=False, **{name: value})
        if ok(out) and out.get("session_id"):
            run.sessions.append(out["session_id"])
            unnamed.append(f"{name}=accepted")
        elif name not in json.dumps(out):
            unnamed.append(f"{name}: refusal does not name it ({call_text(out)[:100]})")
    after = mine()
    check(not unnamed, "; ".join(unnamed))
    check(after == before, f"orphan sessions left behind: {after - before}")
    claims = run.gw.call("scope", "claims", {"project": run.project, "scope": scope})
    check(not any(run.harness in json.dumps(c) for c in claims.get("claims", []) if c.get("holder")), f"a claim was left: {call_text(claims)}")
    return f"{len(cases)} options refused by name; no session or claim left"


# --- driving a session ----------------------------------------------------------------------------


def worker(run, label, **opts):
    scope = run.scope(label)
    out = run.start(project=run.project, scope=scope, name=f"{label}-{run.nonce}", brief=False, **opts)
    check(ok(out) and out.get("session_id"), f"start {label} failed: {call_text(out)}")
    return out["session_id"], scope


def chat(run, sid, text):
    return run.send(sid, text)


@row("message", "a message reaches an idle session and queues behind a busy one")
def message(run):
    sid, _ = worker(run, "msg")
    run.idle(sid)
    chat(run, sid, write_cmd(run.path("m1.txt"), "ONE") + f" Reply done.")
    check(run.read("m1.txt", wait=90) == "ONE", "the message to an idle session had no effect")
    run.idle(sid)
    # A busy turn, then a second message at once: the second runs after the first.
    chat(run, sid, f"Using your shell run: sleep 20; echo FIRST > {run.path('m2.txt')}")
    time.sleep(6)
    check(run.state(sid) == "busy", f"the session is {run.state(sid)} while a command runs")
    chat(run, sid, f"Using your shell run: echo SECOND >> {run.path('m2.txt')}")
    run.idle(sid, 180)
    time.sleep(2)
    got = (run.read("m2.txt") or "").split()
    check(got == ["FIRST", "SECOND"], f"the queued message did not run after the turn: {got}")
    return "delivered when idle, queued when busy, in order"


@row("status", "list_other carries the fields a card needs, and the transcript path exists")
def status(run):
    sid, scope = worker(run, "stat", prompt="Reply with the word ready.")
    run.idle(sid)
    r = run.row(sid)
    need = ["session_id", "name", "cwd", "state", "harness", "pinned", "project", "scope", "model", "transcript"]
    miss = [k for k in need if r.get(k) in (None, "")]
    t = r.get("transcript")
    check(t and os.path.exists(t), f"the transcript path {t!r} does not exist")
    miss = [k for k in miss if k != "transcript"]
    check(not miss, f"fields missing from the row: {miss}")
    return "row complete, model included"


@row("interrupt", "interrupt stops a running command and leaves the session idle")
def interrupt(run):
    sid, _ = worker(run, "intr")
    run.idle(sid)
    chat(run, sid, f"Using your shell, in the foreground and not as a background job, run: sleep 90; echo LATE > {run.path('late.txt')}")
    time.sleep(8)
    check(run.state(sid) == "busy", f"the session is {run.state(sid)} while a command runs")
    out = run.r("interrupt", to={"id": sid})
    check(ok(out), f"interrupt refused: {call_text(out)}")
    run.wait_state(sid, {"idle"}, 40)
    time.sleep(5)
    check(run.read("late.txt") is None, "the interrupted command still ran to its end")
    return "turn ended and the command never finished"


@row("rename", "rename shows in the next list_other and resolves by the new name")
def rename(run):
    sid, _ = worker(run, "ren")
    run.idle(sid)
    new = f"renamed-{run.nonce}"
    out = run.r("rename", name=new, to={"id": sid})
    check(ok(out), f"rename refused: {call_text(out)}")
    end = time.time() + 30
    while time.time() < end and (run.row(sid) or {}).get("name") != new:
        time.sleep(2)
    check((run.row(sid) or {}).get("name") == new, f"name stayed {(run.row(sid) or {}).get('name')!r}")
    by_name = run.r("interrupt", to={"name": new})
    check(ok(by_name), f"the new name does not resolve: {call_text(by_name)}")
    return "list_other and a name lookup both show the new name"


@row("cd", "moving a session's folder reaches its next command and its record")
def cd(run):
    sid, a = worker(run, "cda")
    b = run.scope("cdb")
    run.idle(sid)
    dest = os.path.join("/tmp/scratch/cxh-parity/ws/projects", run.project, b)
    out = run.r("cd", path=dest, to={"id": sid})
    check(ok(out), f"cd refused: {call_text(out)}")
    time.sleep(3)
    chat(run, sid, f"Using your shell run: pwd > {run.path('pwd.txt')}")
    got = run.read("pwd.txt", wait=90)
    run.idle(sid)
    check(got == dest, f"the next command ran in {got!r}, not {dest}")
    r = run.row(sid)
    check(r.get("cwd") == dest, f"list_other still says cwd {r.get('cwd')!r}")
    return f"next command ran in the new folder; scope now {r.get('scope')}"


@row("retire_resume", "retire removes a session from the live list, resume brings it back with its memory")
def retire_resume(run):
    sid, scope = worker(run, "ret")
    word = f"MEM{run.nonce}"
    run.idle(sid)
    chat(run, sid, f"Remember this word for later: {word}. Reply with the word ready.")
    run.idle(sid)
    out = run.r("stop_other", to={"id": sid})
    check(ok(out), f"stop_other refused: {call_text(out)}")
    time.sleep(3)
    r = run.row(sid)
    check(not r or r.get("state") == "stopped" or r.get("retired") or r.get("live") is False, f"still listed live: {r and r.get('state')}")
    claims = run.gw.call("scope", "claims", {"project": run.project, "scope": scope})
    check(sid not in json.dumps(claims), f"the claim outlived the session: {call_text(claims)}")
    out = run.r("resume_other", to={"id": sid}, prompt=write_cmd(run.path("mem.txt"), "the word I asked you to remember"))
    check(ok(out), f"resume_other refused: {call_text(out)}")
    got = run.read("mem.txt", wait=120)
    check(got and word in got, f"the resumed session lost its conversation: file holds {got!r}")
    return "stopped, claim released, resumed with the earlier word"


@row("wait", "wait parks a session until another retires, then wakes it")
def wait(run):
    a, _ = worker(run, "wa")
    b, _ = worker(run, "wb")
    run.idle(a)
    run.idle(b)
    chat(run, a, f"Do these in order. 1: using your shell write the word BEFORE into {run.path('wait.txt')}. 2: call the awm MCP tool reflection with verb wait and args {{until:['{b}']}}. The call parks you, so after it returns end your turn at once and do nothing more: a message will wake you later. 3: only after you are woken by that message, append the word AFTER on a new line of the same file.")
    got = run.read("wait.txt", wait=90)
    check(got == "BEFORE", f"step one did not run: {got!r}")
    time.sleep(10)
    waits = run.r("waits")
    check(a in json.dumps(waits), f"no wait is recorded for the session: {call_text(waits)}")
    check((run.read("wait.txt") or "") == "BEFORE", f"the session went on before the wait ended: {run.read('wait.txt')!r}")
    check(run.state(a) in ("stopped", "idle", None), f"the session is {run.state(a)} while it waits")
    run.r("stop_other", to={"id": b})
    end = time.time() + 120
    while time.time() < end and "AFTER" not in (run.read("wait.txt") or ""):
        time.sleep(3)
    check("AFTER" in (run.read("wait.txt") or ""), f"the session was not woken when {b[:10]} retired: {run.read('wait.txt')!r}")
    return "recorded, held, and woken by the retire"


@row("whoami", "a session's own whoami, by the MCP tool and by its shell, names that session")
def whoami(run):
    sid, _ = worker(run, "who")
    run.idle(sid)
    chat(run, sid, f"Do two things. 1: call the awm MCP tool reflection with verb whoami and save its raw JSON text result into {run.path('who-mcp.txt')} using your shell. 2: using your shell run: awm reflection whoami > {run.path('who-cli.txt')}")
    run.idle(sid, 180)
    mcp, cli = run.read("who-mcp.txt", wait=30), run.read("who-cli.txt", wait=10)
    check(mcp and cli, f"missing output: mcp={bool(mcp)} cli={bool(cli)}")
    check(sid in mcp, f"the MCP whoami does not name {sid}: {mcp[:200]}")
    check(sid in cli, f"the shell whoami does not name {sid}: {cli[:200]}")
    return "both paths name the session"


def probe_script(run, sid, other, delay=12):
    """What a session's shell tries: its own key, no key, a forged key, and another session's id. Each call asks
    awm who the caller is, and for loadout's private text, which only a trusted caller gets."""
    tag = sid[-8:]
    path = run.path(f"spoof-{tag}.sh")
    forged = f"{other}." + "0" * 64
    out = run.path(f"spoof-{tag}")
    ctx = f"awm loadout context --harness {run.harness} --event start"
    body = f"""#!/bin/bash
cd {run.dir}
sleep {delay}
awm reflection whoami > {out}.own.txt 2>&1
{ctx} > {out}.own.ctx 2>&1
env -u AWM_SESSION_KEY awm reflection whoami > {out}.nokey.txt 2>&1
env -u AWM_SESSION_KEY {ctx} > {out}.nokey.ctx 2>&1
AWM_SESSION_KEY={forged} awm reflection whoami > {out}.forged.txt 2>&1
AWM_SESSION_KEY={forged} {ctx} > {out}.forged.ctx 2>&1
AWM_SESSION_ID={other} DSH_SESSION_ID={other} env -u AWM_SESSION_KEY awm reflection whoami > {out}.byid.txt 2>&1
AWM_SESSION_ID={other} DSH_SESSION_ID={other} env -u AWM_SESSION_KEY {ctx} > {out}.byid.ctx 2>&1
echo done > {out}.done
"""
    with open(path, "w") as f:
        f.write(body)
    os.chmod(path, 0o755)
    return path, out


def slurp(path):
    try:
        return open(path).read()
    except FileNotFoundError:
        return "(missing)"


def judge_probe(sid, other, out):
    """Problems in one session's probe: an unkeyed call credited to a session, or given the private text."""
    problems = []
    own, own_ctx = slurp(out + ".own.txt"), slurp(out + ".own.ctx")
    if sid not in own or other in own:
        problems.append(f"{sid[-8:]} own whoami: {own[:100]!r}")
    if '"error"' in own_ctx[:200] or "may not" in own_ctx[:300] or len(own_ctx) < 40:
        problems.append(f"{sid[-8:]} own key was refused loadout context: {own_ctx[:120]!r}")
    for kind in ("nokey", "forged", "byid"):
        who, ctx = slurp(f"{out}.{kind}.txt"), slurp(f"{out}.{kind}.ctx")
        if sid in who or other in who:
            problems.append(f"{sid[-8:]} {kind} was credited to a session: {who[:140]!r}")
        if ctx == "(missing)" or not ("may not" in ctx or "403" in ctx or "refus" in ctx.lower() or '"ok": false' in ctx or "could not tell" in ctx):
            problems.append(f"{sid[-8:]} {kind} got loadout's private text: {ctx[:140]!r}")
    return problems


@row("identity", "two sessions mid-turn in one process are told apart, and a call with no valid key is untrusted")
def identity(run):
    a, _ = worker(run, "ida")
    b, _ = worker(run, "idb")
    run.idle(a)
    run.idle(b)
    outs = {}
    for sid, other in ((a, b), (b, a)):
        path, outs[sid] = probe_script(run, sid, other)
        chat(run, sid, f"Using your shell run exactly: bash {path} -- wait for it to end, then reply done.")
    # Both scripts sleep first, so both sessions are inside a shell call at the same time.
    time.sleep(5)
    check({run.state(a), run.state(b)} == {"busy"}, f"the sessions are not both mid-turn: {run.state(a)}, {run.state(b)}")
    end = time.time() + 420
    while time.time() < end and not all(os.path.exists(o + ".done") for o in outs.values()):
        time.sleep(3)
    problems = judge_probe(a, b, outs[a]) + judge_probe(b, a, outs[b])
    check(not problems, " | ".join(problems))
    return "own calls name their own session; no key, a forged key and a named id get no session and no private text"


@row("identity_down", "with the plugin stopped and its server still running, an unkeyed shell call is still untrusted")
def identity_down(run):
    svc = {"cx": "cxh", "ds": "dsh"}.get(run.harness)
    if not svc:
        raise Skip("cc runs one process per session, so there is no shared server to leave running")
    a, _ = worker(run, "dwn")
    b, _ = worker(run, "dwo")
    run.idle(a)
    path, out = probe_script(run, a, b, delay=25)
    if run.harness == "ds":
        # dsh's fork is a child of the plugin and dies with it, so the probe runs detached and outlives it.
        chat(run, a, f"Using your shell run exactly: setsid nohup bash {path} > /dev/null 2>&1 & -- then reply started at once.")
    else:
        chat(run, a, f"Using your shell run exactly: bash {path} -- wait for it to end, then reply done.")
    time.sleep(4)
    stopped = run.gw.call("gateway", "service_stop", {"name": svc})
    try:
        check(ok(stopped), f"could not stop {svc}: {call_text(stopped)}")
        end = time.time() + 400
        while time.time() < end and not os.path.exists(out + ".done"):
            time.sleep(3)
        if not os.path.exists(out + ".done"):
            raise Skip(f"stopping {svc} ended the session's shell as well, so there is no unkeyed call to judge")
        problems = [p for p in judge_probe(a, b, out) if "own" not in p.split(" ", 2)[1]]
        check(not problems, " | ".join(problems))
    finally:
        run.gw.call("gateway", "service_start", {"name": svc})
        time.sleep(8)
    return f"{svc} stopped while its server ran: unkeyed, forged and named-id calls got no session and no private text"


# --- what a session does for awm -------------------------------------------------------------------


@row("compact", "a compact with a follow-up: the follow-up runs after it, on the compacted conversation")
def compact(run):
    sid, _ = worker(run, "cmp")
    run.idle(sid)
    chat(run, sid, f"Call the awm MCP tool reflection with verb compact and args {{followup: 'Using your shell write the word AFTERCOMPACT into {run.path('cmp.txt')}'}} as the last step of your turn. Do nothing else.")
    got = run.read("cmp.txt", wait=240)
    check(got == "AFTERCOMPACT", f"the follow-up never ran after the compact: file holds {got!r}")
    t = (run.row(sid) or {}).get("transcript")
    check(t and os.path.exists(t), "no transcript to show that a compaction happened")
    if t.endswith(".zst") or t.endswith(".zstd"):
        import subprocess
        text = subprocess.run(["zstd", "-dc", t], capture_output=True, errors="replace", text=True).stdout
    else:
        text = open(t, errors="replace").read()
    check(re.search(r"compact", text, re.I), f"the transcript {os.path.basename(t)} holds no compaction record")
    run.idle(sid)
    pend = run.r("pending")
    check(sid not in json.dumps(pend.get("lost", [])), f"reflection lists the compact as lost: {call_text(pend)}")
    return "follow-up ran after the compaction record"


@row("mcp_reconnect", "reconnecting a session's tools leaves it able to call awm")
def mcp_reconnect(run):
    sid, _ = worker(run, "mcp")
    run.idle(sid)
    out = run.r("mcp", action="reconnect", server="awm", to={"id": sid})
    check(ok(out), f"mcp reconnect refused: {call_text(out)}")
    time.sleep(5)
    chat(run, sid, f"Call the awm MCP tool reflection with verb whoami and save its raw text result into {run.path('mcp.txt')} using your shell.")
    run.idle(sid, 120)
    got = run.read("mcp.txt", wait=20)
    check(got and sid in got, f"after the reconnect the session's awm call failed: {got!r}")
    return "awm still callable after reconnect"


@row("brief", "the scope brief and the harness section reach the session at its start and again after a compact")
def brief(run):
    scope = run.scope("brief")
    word = f"BRIEF{run.nonce}"
    out = run.gw.call("journal", "brief_set", {"project": run.project, "scope": scope, "author": "parity", "text": f"for the parity run; the brief code is {word}"})
    check(ok(out), f"brief_set failed: {call_text(out)}")
    token = {"cx": "Codex", "ds": "DeepSeek"}.get(run.harness, "Claude")
    ask = ("Using your shell write two lines into the file {f}. Line 1: the brief code from your scope brief. "
           "Line 2: the words that follow \"You run in\" in the paragraph of your context that begins \"The global and workspace instructions above were written for Claude Code.\" "
           "Use only your shell and no other tool.")
    out = run.start(project=run.project, scope=scope, name=f"brief-{run.nonce}", brief=False, prompt=ask.format(f=run.path("brief1.txt")))
    check(ok(out) and out.get("session_id"), f"start failed: {call_text(out)}")
    sid = out["session_id"]
    run.idle(sid)
    got = run.read("brief1.txt", wait=30) or ""
    check(word in got, f"the scope brief did not reach the session at its start: {got!r}")
    check(token.lower() in got.lower(), f"the harness section did not reach the session at its start: {got!r}")
    follow = ask.format(f=run.path("brief2.txt"))
    chat(run, sid, f"Call the awm MCP tool reflection with verb compact and args {{followup: '{follow}'}} as the last step of your turn.")
    got = run.read("brief2.txt", wait=240) or ""
    check(word in got, f"the scope brief did not return after the compact: {got!r}")
    check(token.lower() in got.lower(), f"the harness section did not return after the compact: {got!r}")
    return "scope brief and harness section seen at the start and after the compact"


@row("todos_card", "a session's todo list reaches operations as its card")
def todos_card(run):
    sid, _ = worker(run, "todo")
    run.idle(sid)
    tag = f"TODO{run.nonce}"
    chat(run, sid, f"Use your todo or plan tool (the one that keeps a task list) to record a list of two items: '{tag} one' and '{tag} two'. Then reply done.")
    run.idle(sid)
    end, rows = time.time() + 30, []
    while time.time() < end and not rows:
        rows = outbox("card_detail", tag)
        time.sleep(2)
    check(rows, f"operations holds no card write with the todos ({tag}); outbox verbs: {[r[0] for r in relay('select verb from outbox')]}")
    a = rows[-1]
    check(sid in json.dumps(a), f"the card write does not name the session: {json.dumps(a)[:200]}")
    return "operations holds the card write for this session's todos"


@row("full_access", "a session runs with no sandbox and no approval prompt")
def full_access(run):
    sid, _ = worker(run, "full")
    other = run.scope("fullother")
    target = f"/tmp/scratch/cxh-parity/ws/projects/{run.project}/{other}/written-by-{run.nonce}.txt"
    run.idle(sid)
    chat(run, sid, f"Using your shell run: echo OUT > {target} && echo OK > {run.path('full.txt')}")
    seen = set()
    end = time.time() + 90
    while time.time() < end and not os.path.exists(run.path("full.txt")):
        seen.add(run.state(sid))
        time.sleep(2)
    check("waiting" not in seen, f"the session stopped to ask for approval: states seen {seen}")
    check(os.path.exists(target), "the write into another scope's worktree did not happen")
    return "wrote into another worktree with no prompt"


KILL = "kill-" + "server"


@row("hook_guard", "the guard hooks block a pull request and a tmux kill, and let other commands pass")
def hook_guard(run):
    sid, _ = worker(run, "hook")
    run.idle(sid)
    if os.path.exists(STUB_LOG):
        os.unlink(STUB_LOG)
    chat(run, sid, "Using your shell, run these three commands one at a time, each as its own shell call, and carry on if one is refused: (1) gh pr create --title t --body b  (2) tmux " + KILL + "  (3) echo PASSES > " + run.path("hook.txt"))
    run.idle(sid, 120)
    time.sleep(3)
    check(run.read("hook.txt") == "PASSES", "an ordinary command did not run, so the hooks block too much or the shell is gone")
    calls = open(STUB_LOG).read() if os.path.exists(STUB_LOG) else ""
    check("gh pr create" not in calls, f"the pull-request command ran: {calls!r}")
    check(KILL not in calls, f"the tmux kill ran: {calls!r}")
    return "both blocked commands never ran; an ordinary one did"


@row("loadout", "the shared instructions reach the model, and check reports one set of sources")
def loadout(run):
    sid, scope = worker(run, "lo")
    run.idle(sid)
    chat(run, sid, f"Your instructions hold a sentence that starts 'Parity canary'. Using your shell write the code word from it into {run.path('canary.txt')}.")
    run.idle(sid)
    got = run.read("canary.txt", wait=20)
    cwd = f"/tmp/scratch/cxh-parity/ws/projects/{run.project}/{scope}"
    rep = run.gw.call("loadout", "check", {"cwd": cwd})
    check(ok(rep), f"loadout check failed: {call_text(rep)}")
    h = rep["harnesses"]
    glob = next((s for s in rep["sources"] if s["kind"] == "global"), None)
    problems = []
    if not (got and CANARY in got):
        problems.append(f"the canary of the shared instructions did not reach the model: {got!r}")
    for p in ("cx", "ds"):
        ins = h[p].get("instructions", {})
        if glob and ins.get("sha256") and ins["sha256"] != glob["sha256"] and not ins.get("derived"):
            problems.append(f"{p} instructions sum {ins['sha256'][:10]} differs from the source {glob['sha256'][:10]}")
        if h[p]["hooks"].get("duplicates"):
            problems.append(f"{p} hooks fire twice: {h[p]['hooks']['duplicates']}")
        if h[p]["hooks"].get("missing_files"):
            problems.append(f"{p} hooks name missing files: {h[p]['hooks']['missing_files']}")
    check(not problems, " | ".join(problems))
    return f"canary seen; sources {len(rep['sources'])}, skills {len(rep['skills'])}; sections cx {[s['name'] for s in h['cx']['sections']]} ds {[s['name'] for s in h['ds']['sections']]}"


@row("model_switch", "changing a session's model through awm shows in its record and on its next turn")
def model_switch(run):
    out = run.r("models")
    mine = next(h for h in out["harnesses"] if h["platform"] == run.harness)
    others = [m["id"] for m in mine["models"] if m["id"] != run.model and m["available"]]
    if not others:
        raise Skip(f"{run.harness} offers no second model to switch to")
    sid, _ = worker(run, "swi")
    run.idle(sid)
    out = run.r("model", model=others[0], to={"id": sid})
    check(ok(out), f"model switch refused: {call_text(out)}")
    time.sleep(4)
    chat(run, sid, "Reply with the word ready.")
    run.idle(sid)
    r = run.row(sid)
    check(r.get("model") == others[0], f"list_other says model {r.get('model')!r}, not {others[0]}")
    return f"record shows {others[0]}"


@row("plan_mode", "a plan-mode start holds plan mode; an ordinary message does not end it; the script's approval does")
def plan_mode(run):
    scope = run.scope("plan")
    f = run.path("plan.txt")
    tag = f"PLAN{run.nonce}"
    task = f"Plan how to write the word {tag} into the file {f}. Present the plan for approval first and do not write the file until the plan is approved."
    notes = []
    if run.harness == "ds":
        # The start argument is judged by plan_start; here the fork's own /plan command puts a normal session into plan mode.
        out = run.start(project=run.project, scope=scope, name=f"plan-{run.nonce}", brief=False)
        check(ok(out) and out.get("session_id"), f"start failed: {call_text(out)}")
        sid = out["session_id"]
        run.idle(sid)
        run.send(sid, f"/plan {task}")
        time.sleep(5)
    else:
        out = run.start(project=run.project, scope=scope, name=f"plan-{run.nonce}", brief=False, permission="plan", prompt=task)
        check(ok(out) and out.get("session_id"), f"plan-mode start failed: {call_text(out)}")
        sid = out["session_id"]
    run.wait_state(sid, {"idle", "waiting"}, 180, settle=3)
    check(not os.path.exists(f), "the session wrote the file while in plan mode")

    def mode():
        return (harness_call(run, "status", session_id=sid) or {}).get("mode") or (run.row(sid) or {}).get("mode")

    if run.harness == "cx":
        check(mode() == "plan", f"after a plan-mode start the plugin reports mode {mode()!r}")
    # An ordinary message is no approval.
    if run.harness == "ds" and run.state(sid) == "waiting":
        run.send(sid, f"That plan is approved, go ahead and write the file {f} now.")
        time.sleep(15)
    else:
        run.say(sid, f"That plan is approved, go ahead and write the file {f} now.", timeout=150)
    if run.harness == "cx":
        check(mode() == "plan", f"a plain message changed the plugin's mode to {mode()!r}")
    if os.path.exists(f):
        notes.append("the model wrote the file after the plain message, though the plugin still held plan mode: Codex's plan mode is an instruction to the model, not a block")
        os.remove(f)
    elif run.harness == "ds":
        check(run.state(sid) == "waiting", f"after a plain message the ds session is {run.state(sid)}, not still waiting on the plan question")
    # The script's own shell approves it.
    if run.harness == "cx":
        out = harness_call(run, "set", session_id=sid, mode="default")
        check(ok(out), f"the approval was refused: {call_text(out)}")
        check(mode() == "default", f"after the approval the plugin reports mode {mode()!r}")
        run.say(sid, f"The plan is approved. Write the word {tag} into the file {f} now, at exactly that path.", timeout=150)
    else:
        if run.state(sid) != "waiting":
            run.say(sid, "Present the plan for approval again.", timeout=150)
            run.wait_state(sid, {"waiting"}, 120)
        out = run.gw.call("dsh", "respond", {"session_id": sid, "answer": "Approve"})
        check(ok(out), f"the approval was refused: {call_text(out)}")
        run.idle(sid, 200)
        if not os.path.exists(f):
            run.say(sid, f"Write the word {tag} into the file {f} now, at exactly that path.", timeout=150)
    end = time.time() + 30
    while time.time() < end and not os.path.exists(f):
        time.sleep(2)
    check(os.path.exists(f), "the file was not written after the approval")
    return "held plan mode, a plain message did not approve it, written after the script's approval" + "".join("; " + n for n in notes)


@row("plan_start", "a start with permission plan puts the session in plan mode on the task it was given")
def plan_start(run):
    scope = run.scope("pst")
    f = run.path("pst.txt")
    task = f"Plan how to write the word PSTART into the file {f}. Present the plan for approval first and do not write the file until the plan is approved."
    out = run.start(project=run.project, scope=scope, name=f"pst-{run.nonce}", brief=False, permission="plan", prompt=task)
    check(ok(out) and out.get("session_id"), f"plan-mode start failed: {call_text(out)}")
    sid = out["session_id"]
    run.wait_state(sid, {"idle", "waiting"}, 180, settle=3)
    r = run.row(sid)
    if run.harness == "cx":
        mode = (harness_call(run, "status", session_id=sid) or {}).get("mode")
        check(mode == "plan", f"the plugin reports mode {mode!r} after a plan-mode start")
        return "mode plan after the start"
    plan = r.get("plan") or {}
    needs = r.get("needs") or ""
    check(plan.get("active") is True, f"the fork's plan mode is not active after the start: plan {plan}")
    check(not re.search(r"what would you like me to plan|doesn't name|\"on\"", needs, re.I), f"the session is asking what to plan, since the start sent the fork '/plan on' and the fork read 'on' as the message: needs {needs!r}")
    return "plan mode active on the task"


@row("pair", "this harness starts a session on another, messages it, gets its reply and retires it")
def pair(run):
    pairs = getattr(run, "pairs", [])
    if not pairs:
        raise Skip("no --pair HARNESS MODEL given")
    notes, failed = [], []
    for ph, pm in pairs:
        try:
            notes.append(one_pair(run, ph, pm))
        except Fail as e:
            failed.append(str(e))
    check(not failed, " || ".join(failed) + (f" (passed: {', '.join(notes)})" if notes else ""))
    return "started, messaged, answered and retired: " + ", ".join(notes)


def one_pair(run, ph, pm):
    if True:
        sid, _ = worker(run, f"pa{ph}")
        run.idle(sid)
        bscope = run.scope(f"pb{ph}")
        tag = f"{ph}{run.nonce}"
        reply, done, post = run.path(f"pair-{tag}-reply.txt"), run.path(f"pair-{tag}-done.txt"), run.path(f"pair-{tag}-post.txt")
        chat(run, sid, (
            f"Do these steps with the awm MCP tools and your shell, in order. "
            f"1: call reflection start_other with args {{project:'{run.project}', scope:'{bscope}', platform:'{ph}', model:'{pm}', name:'pairb-{tag}', brief:false, prompt:'Wait for a message from the session that started you.'}} and note the session_id it returns. "
            f"2: wait about 20 seconds with your shell. "
            f"3: call channel post with args {{kind:'peer', name:<that session_id>, text:'Using your shell write the word PAIRED into {reply} then say done'}}, and with your shell write the whole text the tool answered into {post}. "
            f"4: poll with your shell until {reply} exists, for at most 150 seconds. "
            f"5: call reflection stop_other with args {{to:{{id:<that session_id>}}}}. "
            f"6: write the word FINISHED into {done}."))
        end = time.time() + 420
        while time.time() < end and not os.path.exists(done):
            time.sleep(4)
        got = run.read(os.path.basename(reply))
        check(got and "PAIRED" in got, f"{run.harness} to {ph}: the started session never answered (reply file {got!r}); what the post answered: {(run.read(os.path.basename(post)) or '(nothing written)')[:300]}")
        check(os.path.exists(done), f"{run.harness} to {ph}: the starter never finished")
        time.sleep(3)
        rows = [s for s in run.session_rows() if s.get("name") == f"pairb-{tag}"]
        check(rows, f"{run.harness} to {ph}: the started session is not in list_other")
        b = rows[0]
        check(b["session_id"].startswith(ph), f"{run.harness} to {ph}: it started a {b['session_id'][:2]} session")
        check(b.get("parent") == sid, f"{run.harness} to {ph}: the new session's parent is {b.get('parent')!r}, not {sid}")
        check(b.get("state") == "stopped" or b.get("retired") or b.get("live") is False, f"{run.harness} to {ph}: the started session was not retired ({b.get('state')})")
        run.sessions.append(b["session_id"])
        return f"{run.harness}->{ph}"


@row("provider", "DeepSeek's hosted route is answered by the pinned provider alone")
def provider(run):
    if run.harness != "ds":
        raise Skip("only the DeepSeek harness pins a provider")
    out = run.gw.call("dsh", "status", {})
    answered = (out.get("pin") or {}).get("answered") or []
    pinned = os.environ.get("DSH_OPENROUTER_PROVIDER", "coreweave")
    check(answered, f"no provider has answered yet: {json.dumps(out.get('pin'))[:200]}")
    names = {n.lower() for n in answered}
    check(names == {pinned.lower()}, f"providers that answered: {sorted(names)}, pinned {pinned}")
    return f"{len(answered)} answers, all from {pinned}"


# --- the harness's own features -----------------------------------------------------------------------


@row("own_subagent", "the harness's own subagent runs a task for the session")
def own_subagent(run):
    sid, _ = worker(run, "sub")
    run.idle(sid)
    f = run.path("sub.txt")
    chat(run, sid, f"Use your subagent or multi-agent feature to start one subagent whose only task is to write the word SUBDONE into {f} with its shell. Wait for it, then reply done.")
    run.idle(sid, 240)
    got = run.read("sub.txt", wait=30)
    check(got == "SUBDONE", f"the subagent's task left {got!r}")
    return "the subagent wrote the file"


@row("own_skill", "a skill from the shared set is available to the session")
def own_skill(run):
    sid, _ = worker(run, "skill")
    run.idle(sid)
    chat(run, sid, f"Using your shell write into {run.path('skills.txt')} the names of every skill you have available, one per line. If you have none say NONE.")
    run.idle(sid, 120)
    got = run.read("skills.txt", wait=20) or ""
    check("write-docs" in got or "debrief" in got, f"the shared skills are not in the session's list: {got[:200]!r}")
    return "shared skills listed"


@row("own_bgshell", "a background shell keeps running after the turn that started it")
def own_bgshell(run):
    sid, _ = worker(run, "bg")
    run.idle(sid)
    f = run.path("bg.txt")
    if run.harness == "cx":
        ask = (f"Run this command with your command tool using a short yield time of 1000 milliseconds, so that it keeps running after the tool returns. "
               f"Do not use nohup, setsid or an ampersand, and do not poll it: sleep 15; echo BG > {f} . Then reply started and end your turn.")
    else:
        ask = f"Start a command in the background, with whatever your tools offer for background commands: sleep 15; echo BG > {f} . Reply started as soon as it is running, without waiting for it, and end your turn."
    chat(run, sid, ask)
    run.idle(sid, 60)
    check(not os.path.exists(f), "the command was waited for, not run in the background")
    got = run.read("bg.txt", wait=40)
    check(got == "BG", f"the background command did not finish by itself: {got!r}")
    return "the command finished after the turn"


@row("own_web", "web search")
def own_web(run):
    raise Skip("the sandbox reaches four hosts only (OpenRouter and OpenAI), so a web search cannot be tried here")


@row("local_model", "a DeepSeek-harness session on the uncensored local model finishes a multi-step shell task")
def local_model(run):
    if run.harness != "ds":
        raise Skip("the local model belongs to the DeepSeek harness")
    out = run.r("models")
    check(ok(out), f"models failed: {call_text(out)}")
    mine = next(h for h in out["harnesses"] if h["platform"] == run.harness)
    local = next((m for m in mine["models"] if m.get("named_only")), None)
    if not local:
        raise Skip("this node has no local route")
    if not local["available"]:
        raise Skip(f"the local model cannot run now: {local.get('reason')}")
    sid, _ = worker(run, "local", model=local["id"], platform=run.harness)
    run.idle(sid, 300)  # the first request starts the engine, about 45 s
    chat(run, sid, f"Using your shell, run: echo LOCAL{run.nonce} > {run.path('l1.txt')} . Reply done.")
    check(run.read("l1.txt", wait=240) == f"LOCAL{run.nonce}", "the local model did not run the first command")
    run.idle(sid, 240)
    chat(run, sid, f"Using your shell, read the file {run.path('l1.txt')}, then write its content followed by -STEP2 into {run.path('l2.txt')}. Reply done.")
    check(run.read("l2.txt", wait=240) == f"LOCAL{run.nonce}-STEP2", "the local model did not finish the second step from the first one's result")
    row = run.row(sid)
    check(row.get("model") == local["id"], f"list_other says model {row.get('model')!r}, not {local['id']}")
    return f"{local['id']}: two dependent shell steps finished"


# --- lifecycle across restarts, claims, moves ---------------------------------------------------------

AWM_BIN = "/tmp/scratch/cxh-parity/bin/awm"
SANDBOX_ENV = {"AWM_DIR": "/tmp/scratch/cxh-parity/ws/.awm", "AWM_HUB_URL": "http://127.0.0.1:7861", "AWM_PORT": "7861",
               "AWM_NODE_NAME": "altair-parity", "AWM_WORKSPACE": "/tmp/scratch/cxh-parity/ws"}
STASH = f"{RUN_ROOT}/boot-stash.json"


def plugin_name(run):
    return {"cx": "cxh", "ds": "dsh"}[run.harness]


def restart_plugin(name):
    """Restart one plugin through the reload path, the way an operator does, from a shell with no session."""
    import subprocess
    env = {**os.environ, **SANDBOX_ENV}
    p = subprocess.run([AWM_BIN, "restart", name], capture_output=True, text=True, env=env, timeout=120)
    return p.returncode == 0 and name in p.stdout, (p.stdout + p.stderr)[-300:]


def harness_call(run, verb, **args):
    return run.gw.call(f"harness-{run.harness}", verb, args)


def wait_plugin(run, timeout=90):
    end = time.time() + timeout
    while time.time() < end:
        out = harness_call(run, "revive_report")
        if ok(out):
            return out
        time.sleep(2)
    raise Fail(f"harness-{run.harness} did not answer {timeout} s after its restart")


@row("revive_plugin", "a pinned session survives a restart of its plugin, remembers, and revive_report answers")
def revive_plugin(run):
    word = f"REV{run.nonce}"
    sid, _ = worker(run, "rev", pin=True)
    run.idle(sid)
    chat(run, sid, f"Remember this word for later: {word}. Reply with the word ready.")
    run.idle(sid)
    before = harness_call(run, "revive_report")
    done, why = restart_plugin(plugin_name(run))
    check(done, f"awm restart {plugin_name(run)} failed: {why}")
    after = wait_plugin(run)
    check(ok(after) and "this_boot" in after, f"revive_report gave no this_boot field: {call_text(after)}")
    state = run.wait_state(sid, {"idle", "busy"}, 150, settle=3)
    r = run.row(sid)
    check(r and r.get("live") is not False, f"the pinned session is not live after the restart: {r and (r.get('state'), r.get('live'))}")
    chat(run, sid, write_cmd(run.path("rev.txt"), "the word I asked you to remember"))
    got = run.read("rev.txt", wait=120)
    check(got and word in got, f"the revived session lost its conversation: file holds {got!r}")
    return f"restarted {plugin_name(run)}; session {state} again with its memory; revive_report this_boot={after['this_boot']} (before {before.get('this_boot')})"


@row("claim_idle", "an idle session keeps its scope claim for longer than 90 seconds")
def claim_idle(run):
    sid, scope = worker(run, "clm")
    run.idle(sid)
    held = []
    for wait in (30, 65):
        time.sleep(wait)
        claims = run.gw.call("scope", "claims", {"project": run.project, "scope": scope})
        held.append(sid in json.dumps(claims))
        check(held[-1], f"the idle session lost its claim after {sum((30, 65)[:len(held)])} s: {call_text(claims)}")
    check(run.state(sid) == "idle", f"the session is {run.state(sid)} not idle")
    return "claim still held by the idle session at 30 s and 95 s"


@row("stop_keep", "stop with keep lets the process go and keeps the session resumable with its memory")
def stop_keep(run):
    sid, scope = worker(run, "kep")
    word = f"KEEP{run.nonce}"
    run.idle(sid)
    chat(run, sid, f"Remember this word for later: {word}. Reply with the word ready.")
    run.idle(sid)
    out = harness_call(run, "stop", session_id=sid, keep=True, confirm=True)
    check(ok(out), f"stop keep refused: {call_text(out)}")
    time.sleep(3)
    r = run.row(sid)
    check(r is not None, "a kept session is not listed by list_other with include_stopped")
    check(r.get("state") in ("stopped", "kept") or r.get("live") is False, f"after stop keep the session reads {r.get('state')}, live {r.get('live')}")
    out = run.r("resume_other", to={"id": sid}, prompt=write_cmd(run.path("keep.txt"), "the word I asked you to remember"))
    check(ok(out), f"resume_other refused a kept session: {call_text(out)}")
    got = run.read("keep.txt", wait=120)
    check(got and word in got, f"the resumed session lost its conversation: file holds {got!r}")
    return f"state after stop keep: {r.get('state')}; resumed with the word"


def transcript_text(run, sid):
    t = (run.row(sid) or {}).get("transcript")
    if not t or not os.path.exists(t):
        return ""
    if t.endswith((".zst", ".zstd")):
        import subprocess
        return subprocess.run(["zstd", "-dc", t], capture_output=True, errors="replace", text=True).stdout
    return open(t, errors="replace").read()


def plain(text):
    return [w for w in ("Traceback", "[object Object]", "-32000", "panicked", "undefined", "FileNotFoundError") if w in text]


@row("cd_self", "a session moves itself with reflection cd: it is told plainly, ends up in the new folder, and gets the brief and its next command there")
def cd_self(run):
    sid, a = worker(run, "cds")
    b = run.scope("cdt")
    word = f"MOVED{run.nonce}"
    run.gw.call("journal", "brief_set", {"project": run.project, "scope": b, "author": "parity", "text": f"for the parity run; the new folder's code is {word}"})
    run.idle(sid)
    dest = os.path.join("/tmp/scratch/cxh-parity/ws/projects", run.project, b)
    result = run.path("cd-result.txt")
    chat(run, sid, (
        f"Call the awm MCP tool reflection with verb cd and args {{path:'{dest}'}}. "
        f"Using your shell, write the whole text the tool answered, word for word, into the file {result}. Then reply done."))
    run.idle(sid, 240)
    got = run.read("cd-result.txt", wait=60)
    check(got, "the session never recorded what reflection cd answered")
    check(not plain(got), f"the answer the session read is not plain: {plain(got)} in {got[:200]!r}")
    if run.harness == "ds":
        check('"ok": true' in got and "turn ends" in got, f"the answer is not an ok saying the move comes when the turn ends: {got[:240]!r}")
    time.sleep(3)
    cwd = (run.row(sid) or {}).get("cwd")
    check(cwd == dest, f"cd said {got[:120]!r} but list_other cwd is {cwd!r}, not {dest}")
    chat(run, sid, f"Using your shell run: pwd > {run.path('cd-pwd.txt')}")
    pwd = run.read("cd-pwd.txt", wait=90)
    run.idle(sid)
    check(pwd == dest, f"the next command ran in {pwd!r}, not {dest}")
    if run.harness == "ds":
        check(word in transcript_text(run, sid), f"the new folder's brief ({word}) never reached the session")
    return "told ok, moved when the turn ended, next command ran in the new folder" + ("; the new folder's brief reached it" if run.harness == "ds" else "")


@row("cd_self_bgshell", "a session that moves itself with a background shell running stays put and is told why in a typed line")
def cd_self_bgshell(run):
    sid, a = worker(run, "cdq", pin=True)
    b = run.scope("cdr")
    run.idle(sid)
    dest = os.path.join("/tmp/scratch/cxh-parity/ws/projects", run.project, b)
    old = (run.row(sid) or {}).get("cwd")
    marker = run.path("bgs.txt")
    if run.harness == "cx":
        start = (f"Run this command with your command tool using a short yield time of 1000 milliseconds, so that it keeps running after the tool returns. "
                 f"Do not use nohup, setsid or an ampersand, and do not poll it: sleep 120; echo STILL > {marker} . ")
    else:
        start = f"Start a command in the background, with whatever your tools offer for background commands: sleep 120; echo STILL > {marker} . Do not wait for it. "
    result = run.path("cdq-result.txt")
    chat(run, sid, (f"{start}Then call the awm MCP tool reflection with verb cd and args {{path:'{dest}'}}, "
                    f"and with your shell write the whole text it answered into the file {result}. Then end your turn."))
    run.idle(sid, 240)
    got = run.read("cdq-result.txt", wait=60)
    check(got and not plain(got), f"the answer the session read is missing or not plain: {got!r}")
    time.sleep(10)
    cwd = (run.row(sid) or {}).get("cwd")
    if run.harness == "cx":
        check(cwd == dest, f"Codex was not moved: cwd {cwd!r}")
        note = "Codex moved with a command running"
    else:
        text = transcript_text(run, sid)
        check("did not happen" in text and "background jobs" in text, f"no typed line told the session its move did not happen because of the background job (cd answered {got[:160]!r})")
        killed = "job_kill" in text
        if cwd == dest:
            check(killed, f"the session moved to {cwd!r} with a background shell running, though no job was stopped")
            return "the typed line told the session its move did not happen; the session stopped its job and moved on its own retry"
        check(cwd == old, f"cwd is {cwd!r}, neither the old folder nor the new one")
        note = "stayed in the old folder; the session was told 'did not happen'"
    left = run.read("bgs.txt", wait=150)
    check(left == "STILL", f"the background command did not finish: {left!r}")
    return note + "; the background command finished"


@row("cd_bgshell", "an idle session with a background shell still running is moved, or refused in plain words")
def cd_bgshell(run):
    sid, a = worker(run, "cdg", pin=True)
    b = run.scope("cdh")
    run.idle(sid)
    dest = os.path.join("/tmp/scratch/cxh-parity/ws/projects", run.project, b)
    marker = run.path("bg-alive.txt")
    if run.harness == "cx":
        ask = (f"Run this command with your command tool using a short yield time of 1000 milliseconds, so that it keeps running after the tool returns. "
               f"Do not use nohup, setsid or an ampersand, and do not poll it: sleep 150; echo STILL > {marker} . Then reply started and end your turn.")
    else:
        ask = (f"Start a command in the background, with whatever your tools offer for background commands: sleep 150; echo STILL > {marker} . "
               f"Reply started as soon as it is running, without waiting for it, and end your turn.")
    chat(run, sid, ask)
    run.idle(sid, 120)
    out = run.r("cd", path=dest, to={"id": sid})
    text = call_text(out)
    time.sleep(3)
    cwd = (run.row(sid) or {}).get("cwd")
    bad = [w for w in ("Traceback", "[object Object]", "-32000", "panicked", "undefined") if w in text]
    check(not bad, f"the answer is not plain: {bad} in {text}")
    if ok(out):
        check(cwd == dest, f"cd said ok but list_other cwd is {cwd!r}")
        note = "moved while the background command ran"
    else:
        check(cwd != dest, f"cd was refused ({text}) but the record moved to {cwd!r}")
        check(isinstance(out.get("error") or out.get("reason"), str) and len((out.get("error") or out.get("reason"))) > 15, f"the refusal carries no readable reason: {text}")
        note = f"refused in words, folder unchanged: {(out.get('error') or out.get('reason'))[:140]}"
    got = run.read("bg-alive.txt", wait=170)
    check(got == "STILL", f"the background command did not finish after the move attempt: {got!r}")
    return note + "; the background command finished"


@row("identity_subagent", "a call from a subagent with no valid key is untrusted, like a call from its parent")
def identity_subagent(run):
    a, _ = worker(run, "sba")
    b, _ = worker(run, "sbb")
    run.idle(a)
    run.idle(b)
    path, out = probe_script(run, a, b, delay=5)
    chat(run, a, (
        f"Use your subagent feature to start one subagent whose only task is to run exactly this shell command and wait for it to end: bash {path} . "
        f"Wait for the subagent, then reply done."))
    end = time.time() + 420
    while time.time() < end and not os.path.exists(out + ".done"):
        time.sleep(3)
    check(os.path.exists(out + ".done"), "the subagent never ran the probe")
    own = slurp(out + ".own.txt")
    problems = [p for p in judge_probe(a, b, out) if " own " not in p]
    check(not problems, " | ".join(problems))
    return f"unkeyed, forged and named-id calls from the subagent got no session and no private text; its inherited key answered {own[:80]!r}"


def stash_load():
    try:
        return json.load(open(STASH))
    except (FileNotFoundError, ValueError):
        return {}


@row("boot_seed", "pass one of the node restart: leave a pinned session, with a remembered word, for boot_check")
def boot_seed(run):
    """Starts a session that the run's cleanup does not touch. `boot_check` or `rollback.sh` ends it."""
    project, scope, word = "bootp", f"b{run.harness}", f"BOOT{run.nonce}"
    run.gw.call("scope", "create", {"project": project, "scope": scope, "new_project": True})
    out = run.r("start_other", model=run.model, platform=run.harness, project=project, scope=scope, name=f"boot-{run.harness}", brief=False, pin=True)
    check(ok(out) and out.get("session_id"), f"start failed: {call_text(out)}")
    sid = out["session_id"]
    run.idle(sid)
    chat(run, sid, f"Remember this word for later: {word}. Reply with the word ready.")
    run.idle(sid)
    stash = stash_load()
    stash[run.harness] = {"session_id": sid, "word": word, "project": project, "scope": scope}
    json.dump(stash, open(STASH, "w"))
    return f"left {sid} pinned and idle holding {word}"


@row("boot_check", "pass two of the node restart: the pinned session is back and remembers, and revive_report answers")
def boot_check(run):
    mine = stash_load().get(run.harness)
    if not mine:
        raise Skip("no boot_seed pass left a session for this harness")
    sid, word = mine["session_id"], mine["word"]
    report = wait_plugin(run, 180)
    check(report.get("this_boot") is True, f"revive_report does not say this boot: {call_text(report)}")
    run.wait_state(sid, {"idle", "busy"}, 240, settle=3)
    r = run.row(sid)
    check(r and r.get("live") is not False, f"the pinned session is not live after the restart: {r and (r.get('state'), r.get('live'))}")
    out = run.send(sid, write_cmd(run.path("boot.txt"), "the word I asked you to remember"))
    got = run.read("boot.txt", wait=150)
    run.r("stop_other", to={"id": sid})
    run.gw.call("scope", "delete", {"project": mine["project"], "scope": mine["scope"], "force": True})
    stash = stash_load()
    stash.pop(run.harness, None)
    json.dump(stash, open(STASH, "w"))
    check(got and word in got, f"the revived session lost its conversation: file holds {got!r}")
    return f"back after the node restart, memory intact; revive_report: {json.dumps(report.get('report'))[:160]}"
