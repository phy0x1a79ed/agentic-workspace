#!/usr/bin/env python3
"""The parity framework: the gateway client, a run's sessions and cleanup, and the table. run.py is the entry point.

The parity script: one scenario, driven through awm's public tools, for one harness at a time.

    run.py --gateway URL --harness cc|cx|ds --model ID [--row NAME]... [--json FILE]
    run.py --gateway URL --harness cx --model ID --pair ds DEEPSEEK_MODEL
    run.py --gateway URL --harness cx --model ID --row identity --row loadout --other-harness ds --other-model ID

A row proves an effect, never an answer: a witness file a session wrote, the next `list_other`, a
command that did not run. Each row answers pass, fail (with what was seen) or skip (with the reason).
A skip is never a pass. Python 3 standard library only. Every session and scope the run made is
removed at the end, also after a failure.
"""
import argparse
import json
import os
import sqlite3
import sys
import time
import traceback
import urllib.error
import urllib.request
import uuid

PLATFORM = {"cc": "cc", "cx": "cx", "ds": "ds"}
ROOT = "/tmp/scratch/cxh-parity"


class Skip(Exception):
    pass


class Fail(Exception):
    pass


def check(cond, what):
    if not cond:
        raise Fail(what)


class Gateway:
    def __init__(self, url):
        self.url = url.rstrip("/")

    def call(self, tool, verb, args=None, timeout=180, headers=None):
        body = json.dumps({"name": tool, "args": {"verb": verb, "args": args or {}}}).encode()
        req = urllib.request.Request(self.url + "/invoke", body, {"Content-Type": "application/json", "X-Awm-Surface": "cli", **(headers or {})})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                text = json.load(r).get("result", "")
        except urllib.error.HTTPError as e:
            detail = e.read().decode(errors="replace")
            return {"ok": False, "error": f"http {e.code}: {detail[:400]}"}
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            return {"ok": False, "error": f"gateway: {e}"}
        try:
            out = json.loads(text)
        except ValueError:
            return {"ok": True, "text": text}
        return out if isinstance(out, dict) else {"ok": True, "value": out}


class Run:
    """One run's state: the gateway, the harness under test, and what must be cleaned up."""

    def __init__(self, gw, harness, model, run_dir, effort=None):
        self.gw, self.harness, self.model, self.effort = gw, harness, model, effort
        self.dir = os.path.join(run_dir, f"{harness}-{int(time.time())}")
        os.makedirs(self.dir, exist_ok=True)
        self.sessions = []
        self.scopes = []
        self.nonce = uuid.uuid4().hex[:8]
        self.project = f"parity{self.nonce}"

    # -- calls ---------------------------------------------------------------------------------
    def r(self, verb, **args):
        return self.gw.call("reflection", verb, args)

    def session_rows(self, **kw):
        out = self.r("list_other", include_stopped=True, **kw)
        return out.get("sessions", []) if out.get("ok", True) else []

    def row(self, sid):
        for s in self.session_rows():
            if s.get("session_id") == sid or s.get("id") == sid:
                return s
        return None

    def state(self, sid):
        s = self.row(sid)
        return (s or {}).get("state")

    # -- scopes and sessions ---------------------------------------------------------------------
    def scope(self, name="main"):
        out = self.gw.call("scope", "create", {"project": self.project, "scope": name, "new_project": True})
        check(out.get("ok", True) is not False, f"scope create failed: {out}")
        self.scopes.append((self.project, name))
        return name

    def start(self, **opts):
        args = {"model": self.model, "platform": self.harness, **opts}
        if self.effort and "effort" not in opts:
            args["effort"] = self.effort
        out = self.r("start_other", **args)
        sid = out.get("session_id") or out.get("id")
        if sid:
            self.sessions.append(sid)
        return out

    def wait_state(self, sid, states, timeout=150, settle=0):
        """Poll `list_other` until the session's state is one of `states`; returns the state seen."""
        end, seen = time.time() + timeout, None
        while time.time() < end:
            seen = self.state(sid)
            if seen in states:
                if settle:
                    time.sleep(settle)
                    if self.state(sid) not in states:
                        continue
                return seen
            time.sleep(2)
        raise Fail(f"{sid} never reached {states}; last state {seen!r}")

    def idle(self, sid, timeout=150):
        # A turn takes a moment to register, so a session that has just been told something reads idle first.
        time.sleep(3)
        return self.wait_state(sid, {"idle"}, timeout, settle=3)

    def send(self, sid, text):
        """Type into a session. `reflection message` is for sessions and plugins, and `channel post` needs a calling
        session, so the script, standing in for Tony, uses the harness plugin's own public `send`."""
        out = self.gw.call(f"harness-{self.harness}", "send", {"session_id": sid, "text": text})
        check(out.get("ok", True) is not False and "error" not in out, f"send refused: {out}")
        return out

    def say(self, sid, text, wait=True, timeout=150):
        out = self.send(sid, text)
        if wait:
            self.idle(sid, timeout)
        return out

    # -- witnesses -----------------------------------------------------------------------------
    def path(self, name):
        return os.path.join(self.dir, name)

    def read(self, name, wait=0):
        end = time.time() + wait
        while True:
            try:
                with open(self.path(name)) as f:
                    text = f.read().strip()
                    if text or time.time() >= end:
                        return text
            except FileNotFoundError:
                if time.time() >= end:
                    return None
            time.sleep(1)

    def cleanup(self):
        for sid in reversed(self.sessions):
            self.r("stop_other", to={"id": sid})
        for project, scope in self.scopes:
            self.gw.call("scope", "delete", {"project": project, "scope": scope, "force": True})


ROWS = {}
# Rows that need the node restarted between two runs, so a plain run leaves them out.
SEPARATE = {"boot_seed", "boot_check"}


def row(name, doc):
    def deco(fn):
        ROWS[name] = (fn, doc)
        return fn
    return deco


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--gateway", required=True)
    ap.add_argument("--harness", required=True, choices=sorted(PLATFORM))
    ap.add_argument("--model", required=True)
    ap.add_argument("--effort")
    ap.add_argument("--row", action="append", default=[])
    ap.add_argument("--json")
    ap.add_argument("--run-dir", default=os.path.join(ROOT, "run"))
    ap.add_argument("--pair", nargs=2, metavar=("HARNESS", "MODEL"), action="append", default=[])
    ap.add_argument("--list", action="store_true")
    a = ap.parse_args()
    if a.list:
        for n, (_, d) in ROWS.items():
            print(f"{n:18} {d}")
        return 0
    run = Run(Gateway(a.gateway), a.harness, a.model, a.run_dir, a.effort)
    run.pairs = a.pair
    names = a.row or [n for n in ROWS if n not in SEPARATE]
    results = []
    try:
        for n in names:
            fn, doc = ROWS[n]
            t0 = time.time()
            try:
                note = fn(run)
                status, detail = "pass", note or ""
            except Skip as e:
                status, detail = "skip", str(e)
            except Fail as e:
                status, detail = "fail", str(e)
            except Exception as e:  # a script fault is reported as one, never as a pass
                status, detail = "fail", f"script error: {type(e).__name__}: {e}\n{traceback.format_exc(limit=3)}"
            results.append({"row": n, "status": status, "detail": detail, "seconds": round(time.time() - t0)})
            print(f"{status.upper():5} {n:18} {detail.splitlines()[0] if detail else ''}", flush=True)
    finally:
        run.cleanup()
    print()
    print(f"{'row':20} {'result':6} what was seen")
    for x in results:
        print(f"{x['row']:20} {x['status']:6} {x['detail'].splitlines()[0] if x['detail'] else ''}")
    if a.json:
        with open(a.json, "w") as f:
            json.dump({"harness": a.harness, "model": a.model, "rows": results}, f, indent=1)
    return 0 if all(x["status"] != "fail" for x in results) else 1


if __name__ == "__main__":
    sys.exit(main())
