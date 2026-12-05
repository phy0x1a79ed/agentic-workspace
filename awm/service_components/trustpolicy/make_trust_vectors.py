"""Write core/crates/awm-trust/tests/trust_vectors.json: trustpolicy's answers that awm-trust must match.

Run it with config, trustpolicy and cch on the path (scripts/run-tests.sh sets the
same path).
"""

from __future__ import annotations

import json
from pathlib import Path

import awm.trustpolicy as tp
from awm.cch.lifecycle import Refused, check_effort

OUT = Path(__file__).resolve().parents[3] / "core/crates/awm-trust/tests/trust_vectors.json"
EDGES = {
    "nodes": {"home": {"role": "homebase"}, "laptop": {"role": "laptop"}, "work": {"role": "work"}},
    "edges": {"home": {"laptop": "tailscale", "work": "tailscale"}, "laptop": {"home": "tailscale"}},
}


def reachable(node: str) -> list[str]:
    return sorted(EDGES["edges"].get(node, {}))


def start(starter, requested=None) -> dict:
    case = {"starter": starter, "requested": requested}
    try:
        case["level"] = tp.level_for_start(starter, requested)
    except tp.TrustError as exc:
        case["error"] = str(exc)
    return case


def steer(actor, verb, target=None) -> dict:
    ok, why = tp.may_steer(actor, verb, target_level=target)
    return {"actor": actor, "verb": verb, "target": target, "ok": ok, "why": why}


def bound(level, node, project, scope) -> dict:
    b = tp.journal_bound(level, node=node, project=project, scope=scope, reachable=reachable)
    probes = [(n, p, s) for n in ("home", "work", "elsewhere") for p, s in
              ((project, scope), ("awm", "other"), (None, None), ("", ""))]
    return {"level": level, "node": node, "project": project, "scope": scope,
            "read_nodes": sorted(b.read_nodes) if b.read_nodes is not None else None,
            "read_scope": b.read_scope, "write_scope": b.write_scope,
            "reads": [[n, p, s, b.may_read(n, p, s)] for n, p, s in probes],
            "writes": [[p, s, b.may_write(p, s)] for _, p, s in probes[:4]]}


def effort(e: str) -> dict:
    try:
        check_effort(e)
        return {"effort": e, "error": None}
    except Refused as exc:
        return {"effort": e, "error": str(exc)}


def main() -> None:
    cases = {
        "levels": list(tp.LEVELS),
        "steer_verbs": sorted(tp.STEER_VERBS),
        "first_local_message_hint": tp.FIRST_LOCAL_MESSAGE_HINT,
        "edges": EDGES,
        "starts": [
            start("trusted"),
            start("trusted", "untrusted"),
            start("cooperative", "cooperative"),
            start("untrusted", "cooperative"),
            start("cooperative", "trusted"),
        ],
        "steers": [steer(a, v, t) for a in tp.LEVELS
                   for v in ("message", "stop", "mcp", "start_other", "journal_post")
                   for t in (None, *tp.LEVELS)],
        "bounds": [bound(level, node, p, s) for level in tp.LEVELS
                   for node in ("home", "work") for p, s in (("awm", "x"), (None, None))],
        "efforts": [effort(e) for e in ("low", "medium", "high", "xhigh", "max", "bogus", "")],
    }
    OUT.write_text(json.dumps(cases, indent=1, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
