"""Seed the dev vault: pages, session cards, a roster. Env awm, AWM_VAULT_PORT=37750."""

from __future__ import annotations

import json
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tests.board_stubs import card  # noqa: E402

from awm.trilium.board import ids, service  # noqa: E402
from awm.trilium.board.fence import Fence  # noqa: E402

now = time.time()
fence = Fence()
svc = lambda name, up=True, enabled=True, plugin=None: {"service": name, "plugin": plugin or name, "up": up, "enabled": enabled}
plugins = lambda *names: [{"name": n, "version": "1.0.0", "core": n in ("auth", "reflection")} for n in names]
nodes = [
    {"node": "mizar", "role": "homebase", "last_seen": now - 30, "sessions_7d": 41,
     "services": [svc("auth"), svc("reflection"), svc("telemetry-node"), svc("scopeview", up=False)],
     "plugins": plugins("auth", "reflection", "telemetry-node", "scopeview", "dashboard"),
     "providers": [{"id": "mizar", "slots": 4, "cpus": 16, "mem_mb": 64000, "running": 1}]},
    {"node": "altair", "role": "work", "last_seen": now - 90, "sessions_7d": 9,
     "services": [svc("auth"), svc("reflection"), svc("telemetry-node"), svc("dsh", up=False, enabled=False)],
     "plugins": plugins("auth", "reflection", "telemetry-node", "dsh"),
     "providers": [{"id": "altair", "slots": 8, "cpus": 64, "mem_mb": 256000, "running": 0},
                   {"id": "sockeye", "ssh": "sockeye.arc.ubc.ca", "slots": 20, "running": 3}]},
    {"node": "lyra", "role": "laptop", "last_seen": now - 4000, "down": now - 3800, "sessions_7d": 3,
     "services": [svc("auth"), svc("reflection")], "plugins": plugins("auth", "reflection")},
    {"node": "alcor", "role": "standby", "last_seen": now - 5, "sessions_7d": 0,
     "services": [svc("auth"), svc("operations"), svc("telemetry")], "plugins": plugins("auth", "operations", "telemetry")},
    {"node": "deneb", "role": "front", "last_seen": now - 2, "sessions_7d": 0, "services": [svc("trilium")], "plugins": plugins("trilium")},
]
edges = {"edges": [{"from": "mizar", "to": "altair", "network": "tailscale", "key": "user", "tools": []},
                   {"from": "altair", "to": "mizar", "network": "tailscale", "key": "user", "tools": []},
                   {"from": "mizar", "to": "alcor", "network": "tailscale", "key": "user", "tools": []},
                   {"from": "alcor", "to": "deneb", "network": "lan", "key": "service", "tools": ["trilium"]},
                   {"from": "lyra", "to": "alcor", "network": "zerotier", "key": "service", "tools": ["operations", "telemetry"]}],
         "singletons": [{"tool": "operations", "host": "alcor", "callers": ["mizar", "altair", "lyra"]},
                        {"tool": "telemetry", "host": "alcor", "callers": ["mizar", "altair", "lyra", "deneb"]},
                        {"tool": "trilium", "host": "deneb", "callers": ["alcor"]}]}
services = [{"tool": "operations", "service": "operations", "host": "alcor", "health": "up"},
            {"tool": "telemetry", "service": "telemetry", "host": "alcor", "health": "up"},
            {"tool": "trilium", "service": "trilium", "host": "deneb", "health": "down"}]
seats = [{"seat": "acct/111", "name": "seat:discord/lab/steward", "state": "occupied", "remote_control": True,
          "model": "opus", "effort": "high", "refresh": False, "rc_url": "https://claude.ai/code/session_seat",
          "node": "altair", "session_id": "seat-session"},
         {"seat": "acct/222", "name": "seat:slack/lab/idle", "state": "empty", "remote_control": False,
          "model": "opus", "effort": "medium", "refresh": False, "node": "altair"},
         {"seat": "acct/333", "name": "seat:slack/lab/held", "state": "empty", "remote_control": False,
          "model": "opus", "effort": "medium", "refresh": False, "node": "altair", "held": "outside:mallory"}]

# One ordinary note to start an agent from: the first grandchild of the AWM book outside the board.
c = fence.c
book = next(k for k in c.note(ids.BOOK_ID)["childNoteIds"] if not k.startswith("awm"))
source = c.note(c.note(book)["childNoteIds"][0])
print("source note:", source["noteId"], "|", source["title"])
shots = Path(os.environ.get("SHOTS", "/tmp/awm-shots"))
shots.mkdir(parents=True, exist_ok=True)
(shots / "seed.json").write_text(json.dumps({"book": book, "source": source["noteId"], "title": source["title"]}))

cards = [
    card("stub-needs", "needs_you", node="mizar", title="board redesign", reason="Which layout do you want?",
         rc_url="https://claude.ai/code/session_aaa", created=now - 3 * 86400, updated=now,
         approvals=[{"request_id": "req-1", "state": "pending", "summary": "ssh to fir\nfor 10 min", "requested_at": now - 60},
                    {"request_id": "req-0", "state": "approved", "summary": "earlier thing", "requested_at": now - 900, "decided_at": now - 800}],
         todos=[{"subject": "survey", "status": "completed"}, {"subject": "draft", "status": "in_progress"}, {"subject": "ship", "status": "pending"}],
         source_note=source["noteId"]),
    card("stub-work", "working", node="altair", title="install loop", status="pass 3 of 5", created=now - 7200, updated=now - 5),
    card("stub-private", "working", node="mizar", title="private thing", private=True, created=now - 600, updated=now - 50),
    card("seat-session", "idle", node="altair", title="steward seat", project="seats", scope="steward", created=now - 6 * 86400, updated=now - 500),
]
for i in range(70):
    cards.append(card(f"stub-ended-{i:02d}", "ended", node="mizar", title=f"ended {i:02d}",
                      ended_at=now - 10000 - i * 60, updated=now - 20000 - i))

# The snapshot carries the live board's cards. Only the synthetic ones stay, so the checks count them alone.
for _, folder, _ in ids.COLUMNS:
    for kid in fence.children(folder):
        fence.delete(kid["noteId"])

board = service.Board(fence)
base = board.apply({})["mark"]
print("applied:", board.apply({"base": base, "cards": cards, "mark": base + len(cards)}))
board.render({"nodes": nodes, "services": services, "seats": seats, "edges": edges, "notices": []})
print("agent_nodes:", board.ops._stored()["agent_nodes"])
print("origin:", [a["value"] for a in fence.note(ids.ROOT_ID)["attributes"] if a["name"] == "alcorOrigin"])
