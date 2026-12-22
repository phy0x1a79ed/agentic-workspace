#!/usr/bin/env python3
"""The in-sandbox halves of the rollback rehearsal. rollback.sh runs them around its stop and start.

    rollback.py before   list every session, retire the Codex ones, and show that none is left live
    rollback.py after    what the previous release reads from the stores the newer one wrote
"""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from parity import Gateway  # noqa: E402

gw = Gateway("http://127.0.0.1:7861")


def sessions():
    out = gw.call("reflection", "list_other", {"include_stopped": True})
    return out.get("sessions", []) if isinstance(out, dict) else []


def before():
    rows = sessions()
    print("sessions before:", json.dumps([(s["session_id"], s.get("state")) for s in rows]))
    for s in rows:
        if s["session_id"].startswith("cx"):
            out = gw.call("reflection", "stop_other", {"to": {"id": s["session_id"]}})
            print("retired", s["session_id"], out.get("ok"))
    left = [s["session_id"] for s in sessions() if s["session_id"].startswith("cx") and s.get("state") not in ("stopped", None) and s.get("live") is not False]
    print("cx sessions still live:", left)
    return 1 if left else 0


def after():
    bad = 0

    def show(label, out, good):
        nonlocal bad
        if not good:
            bad += 1
        print(("ok   " if good else "FAIL ") + label + ": " + json.dumps(out)[:240])

    out = gw.call("reflection", "list_other", {"include_stopped": True})
    show("reflection list_other reads its store", out, isinstance(out, dict) and "sessions" in out)
    out = gw.call("scope", "search", {})
    show("scopes lists projects", out, isinstance(out, dict) and "error" not in out)
    out = gw.call("scope", "claims", {"project": "bootp", "scope": "bds"})
    show("scopes reads its claims", out, isinstance(out, dict) and "error" not in out)
    out = gw.call("journal", "brief_read", {"project": "bootp", "scope": "bds"})
    show("journal reads", out, isinstance(out, dict) and "error" not in out)
    out = gw.call("harness-ds", "list", {})
    show("dsh lists its sessions", out, isinstance(out, dict) and "error" not in out)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit({"before": before, "after": after}[sys.argv[1]]())
