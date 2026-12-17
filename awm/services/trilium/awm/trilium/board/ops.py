"""The Ops data folder: telemetry's roster rendered one way into the vault (fleet.md R147 items 3-7).

Telemetry holds the facts and pushes them here at each roster change. operations pushes the
notices the same way. The Control panel reads one JSON note, so the New agent dropdown and the
fleet sections agree on the same roster. A push that moves only the clocks writes nothing, because
each roster write redraws every open Control panel.
"""

from __future__ import annotations

import json
import os
from datetime import datetime
from typing import Any

from awm.trilium.board import ids
from awm.trilium.board.fence import Fence
from awm.trilium.board.render import text

#: Nodes that never take an agent from the New agent button (fleet.md R79, R88).
NEVER_AGENT_NODES = frozenset({"deneb"})
NEVER_AGENT_ROLES = frozenset({"station"})

#: A node's stored ``last_seen`` may lag this far behind its pushes before it is written alone.
SEEN_LAG_S = 300


def portals_from_env() -> dict[str, str]:
    """``AWM_TRILIUM_PORTALS=host=node,host=node``: each box's portal, for nodes whose
    telemetry row names none."""
    out: dict[str, str] = {}
    for pair in os.environ.get("AWM_TRILIUM_PORTALS", "").split(","):
        host, _, node = pair.partition("=")
        if host.strip() and node.strip():
            out[host.strip()] = node.strip()
    return out


def _epoch(v: Any) -> float | None:
    """A clock as epoch seconds: telemetry sends a number or an ISO string."""
    if isinstance(v, (int, float)):
        return float(v)
    try:
        return datetime.fromisoformat(text(v)).timestamp()
    except ValueError:
        return None


def _harnesses(rows: Any) -> list[dict[str, Any]] | None:
    """A node's ``harnesses`` report as the New agent popup reads it. None when the node sent none,
    which an older node does: the popup then offers Claude's four models."""
    if not isinstance(rows, list):
        return None
    return [{"harness": text(h.get("harness")), "platform": text(h.get("platform")), "label": text(h.get("label")),
             "models": [m for m in h.get("models") or [] if isinstance(m, dict)],
             "allowance": [a for a in h.get("allowance") or [] if isinstance(a, dict)],
             "error": text(h.get("error"))}
            for h in rows if isinstance(h, dict)]


def _node(row: dict[str, Any], portals: dict[str, str]) -> dict[str, Any]:
    """One ``telemetry nodes`` row, as the pages read it. Its sessions are cards, so the row leaves
    them out. ``enabled`` is None from an older node."""
    name = text(row.get("node") or row.get("name"))
    portal = text(row.get("portal"))
    if not portal:
        host = next((h for h, n in portals.items() if n == name), "")
        portal = f"https://{host}/" if host else ""
    return {"name": name, "role": text(row.get("role")), "portal": portal,
            "last_seen": _epoch(row.get("last_seen")), "down": bool(row.get("down")),
            "sessions_7d": int(row.get("sessions_7d") or 0),
            "services": [{"service": text(u.get("service")), "plugin": text(u.get("plugin")),
                          "up": bool(u.get("up")), "enabled": u.get("enabled"), "tools": u.get("tools") or []}
                         for u in row.get("services") or [] if isinstance(u, dict)],
            "plugins": [{"name": text(p.get("name")), "version": text(p.get("version")), "core": bool(p.get("core"))}
                        for p in row.get("plugins") or [] if isinstance(p, dict)],
            "providers": [{"id": text(p.get("id")), "ssh": text(p.get("ssh")), "slots": int(p.get("slots") or 0),
                           "cpus": p.get("cpus"), "mem_mb": p.get("mem_mb"), "running": int(p.get("running") or 0)}
                          for p in row.get("providers") or [] if isinstance(p, dict)],
            "harnesses": _harnesses(row.get("harnesses"))}


def _edges(edges: dict[str, Any]) -> dict[str, Any]:
    """The edge list as Fleet status's permissions table reads it."""
    return {"edges": [{"from": text(e.get("from")), "to": text(e.get("to")), "network": text(e.get("network")),
                       "key": text(e.get("key"))}
                      for e in edges.get("edges") or [] if isinstance(e, dict)]}


def _mesh(mesh: dict[str, Any]) -> dict[str, Any]:
    """The catalogues, calls and faces the three call-graph views draw. Each node's catalogue goes
    as telemetry merged it, so the views read the wire's own shape (mesh-wire.md § The catalogue)."""
    return {"nodes": _rows(mesh, "nodes"),
            "calls": [{"node": text(c.get("node")), "caller": text(c.get("caller")), "tool": text(c.get("tool")),
                       "n": int(c.get("n") or 0)} for c in _rows(mesh, "calls")],
            "faces": [{"node": text(f.get("node")), "tool": text(f.get("tool")), "host": text(f.get("host"))}
                      for f in _rows(mesh, "faces")]}


def agent_nodes(nodes: list[dict[str, Any]]) -> list[str]:
    """The nodes the New agent dropdown lists: fewest sessions in 7 days first, no stations,
    no deneb."""
    ok = [n for n in nodes if n["name"] and n["name"] not in NEVER_AGENT_NODES
          and n["role"] not in NEVER_AGENT_ROLES]
    return [n["name"] for n in sorted(ok, key=lambda n: (n["sessions_7d"], n["name"]))]


def build_roster(nodes: list[dict], services: list[dict], seats: list[dict],
                 notices: list[dict], portals: dict[str, str], edges: dict[str, Any] | None = None,
                 mesh: dict[str, Any] | None = None) -> dict[str, Any]:
    cards = [_node(n, portals) for n in nodes]
    return {
        "nodes": sorted(cards, key=lambda n: n["name"]),
        "edges": _edges(edges or {}),
        "mesh": _mesh(mesh or {}),
        "agent_nodes": agent_nodes(cards),
        "services": [{"service": text(s.get("tool") or s.get("service")), "host": text(s.get("host")),
                      "health": text(s.get("health")) or "unknown"}
                     for s in services],
        "seats": [{"seat": text(s.get("seat") or s.get("id")),
                   "label": text(s.get("label") or s.get("name")) or text(s.get("seat") or s.get("id")),
                   "state": text(s.get("state")),
                   "remote_control": bool(s.get("remote_control")),
                   "rc_url": text(s.get("rc_url")), "node": text(s.get("node")),
                   "level": text(s.get("level")), "scope": text(s.get("scope")),
                   "held": text(s.get("held")), "paused": bool(s.get("paused")),
                   "hold_until": float(s.get("hold_until") or 0),
                   "session_id": text(s.get("session_id")),
                   "rc_live": text(s.get("rc_live")), "ts": text(s.get("ts")),
                   "model": text(s.get("model")), "effort": text(s.get("effort")),
                   "refresh": bool(s.get("refresh")), "refresh_live": text(s.get("refresh_live"))}
                  for s in seats],
        "notices": [{"kind": text(n.get("kind")), "node": text(n.get("node")),
                     "title": text(n.get("title")), "body": text(n.get("body")),
                     "ts": n.get("ts")} for n in notices],
    }


def portals_text(portals: dict[str, str], nodes: list[dict]) -> str:
    """The Portals note: one link per box, with no password (fleet.md R81)."""
    links = {n["name"]: n["portal"] for n in nodes if n["portal"]}
    for host, node in portals.items():
        links.setdefault(node, f"https://{host}/")
    rows = [f"- [{node}]({url})" for node, url in sorted(links.items())]
    return ("# Portals\n\nEach box's portal. Sign in there with your passkey.\n\n"
            + ("\n".join(rows) or "No portal is configured.") + "\n")


def _unseen(roster: dict[str, Any]) -> dict[str, Any]:
    return {**roster, "nodes": [{**n, "last_seen": None} for n in roster.get("nodes") or []]}


def _near(was: Any, now: Any) -> bool:
    if was == now:
        return True
    clocks = isinstance(was, (int, float)) and isinstance(now, (int, float))
    return clocks and abs(now - was) <= SEEN_LAG_S


def clocks_only(stored: dict[str, Any], roster: dict[str, Any]) -> bool:
    """Whether the roster differs from the stored one only by node ``last_seen`` clocks that lag
    under ``SEEN_LAG_S``."""
    return _unseen(stored) == _unseen(roster) and all(
        _near(old["last_seen"], new["last_seen"]) for old, new in zip(stored["nodes"], roster["nodes"]))


def _rows(args: dict[str, Any], key: str) -> list[dict[str, Any]]:
    return [r for r in args.get(key) or [] if isinstance(r, dict)]


def _part(args: dict[str, Any], key: str) -> dict[str, Any]:
    return args[key] if isinstance(args.get(key), dict) else {}


class OpsRenderer:
    def __init__(self, fence: Fence, portals: dict[str, str] | None = None) -> None:
        self.fence = fence
        self.portals = dict(portals if portals is not None else portals_from_env())
        self._last: dict[str, Any] | None = None

    def _stored(self) -> dict[str, Any]:
        """The roster as last written. Only this renderer writes it, so the vault is read once."""
        if self._last is None:
            note = self.fence.note(ids.ROSTER_ID)
            self._last = json.loads(text(self.fence.content(ids.ROSTER_ID)) or "{}") if note else {}
        return self._last

    def render(self, args: dict[str, Any]) -> dict[str, Any]:
        """Write one push into the vault: the JSON note, Portals and one note per notice. A push
        carries the roster's rows, the notices, or both. The part it omits stays as stored."""
        stored = self._stored()
        notices = _rows(args, "notices") if "notices" in args else stored.get("notices", [])
        if "nodes" in args or not stored:
            roster = build_roster(_rows(args, "nodes"), _rows(args, "services"), _rows(args, "seats"),
                                  notices, self.portals, _part(args, "edges"), _part(args, "mesh"))
        else:
            roster = {**stored, "notices": build_roster([], [], [], notices, {})["notices"]}
        if stored and clocks_only(stored, roster):
            return stored
        self._upsert(ids.ROSTER_ID, "roster", "application/json",
                     json.dumps(roster, sort_keys=True))
        self._upsert(ids.PORTALS_ID, "Portals", ids.MARKDOWN,
                     portals_text(self.portals, roster["nodes"]))
        self._notices(roster["notices"])
        self._last = roster
        return roster

    def _upsert(self, note_id: str, title: str, mime: str, content: str) -> None:
        if self.fence.note(note_id) is None:
            self.fence.create(ids.OPS_ID, title, "code", content, note_id=note_id, mime=mime)
        else:
            self.fence.update(note_id, title=title, mime=mime, content=content)

    def _notices(self, notices: list[dict]) -> None:
        """One managed note per kind and node, as the first Ops book kept them."""
        fixed = {ids.ROSTER_ID, ids.PORTALS_ID}
        have = {k.get("title"): k.get("noteId") for k in self.fence.children(ids.OPS_ID)
                if k.get("noteId") not in fixed
                and any(a.get("name") == "agentManaged" for a in k.get("attributes") or [])}
        for n in notices:
            title = f"{n['kind']} - {n['node']}"
            body = f"## {n['title']}\n\n{n['body']}\n"
            if title in have:
                self.fence.update(have[title], content=body, mime=ids.MARKDOWN)
            else:
                self.fence.create(ids.OPS_ID, title, "code", body, mime=ids.MARKDOWN,
                                  labels={**ids.MANAGED, "swarmNotice": ""})
