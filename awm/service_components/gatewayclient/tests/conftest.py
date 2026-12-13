"""A mesh in a temporary AWM_DIR: the gateway's files written by hand, and no gateway."""

from __future__ import annotations

import json
import os

import pytest

from awm.gatewayclient import mesh

NODE = "mizar"


@pytest.fixture(autouse=True)
def awm_dir(tmp_path, monkeypatch):
    """Every test gets its own AWM_DIR, so none touches the node's sockets or keys."""
    d = tmp_path / "awm"
    monkeypatch.setenv("AWM_DIR", str(d))
    for var in ("AWM_PLUGIN_KEY_FILE", "AWM_PLUGIN_DIR", "AWM_SOCKET", "AWM_BUILD", "AWM_SERVICE_NAME"):
        monkeypatch.delenv(var, raising=False)
    monkeypatch.setenv("AWM_PLUGIN", "search")
    return d


def write_json(path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(value))
    os.replace(tmp, path)


class Mesh:
    """The catalogue, caller lists and node keys of one node and its peers."""

    def __init__(self, awm_dir, monkeypatch) -> None:
        self.dir, self.mp = awm_dir, monkeypatch
        self.nodes: dict[str, list[dict]] = {NODE: []}
        self.callers: dict[str, list[dict]] = {}

    def key(self, plugin: str) -> mesh.Key:
        return mesh.Key.load_or_create(self.dir / "keys" / "plugins" / f"{plugin}.key")

    def entry(self, tool: str, verbs, *, node: str = NODE, service: str | None = None,
              builds=(mesh.STABLE,), sockets: dict | None = None, **extra) -> dict:
        service = service or tool
        e = {"tool": tool, "plugin": tool, "service": service, "key": self.key(tool).public(),
             "verbs": [v if isinstance(v, dict) else {"name": v, "level": "local"} for v in verbs],
             "builds": [{"build": b, "version": "1", "up": True,
                         **({"socket": str(sockets[b])} if sockets and b in sockets else {})} for b in builds],
             **extra}
        self.nodes.setdefault(node, []).append(e)
        self.write()
        return e

    def allow(self, service: str, plugin: str = "search", *, node: str = NODE, **lists) -> None:
        """Let ``node/plugin`` call ``service``: ``verbs``, ``user``, ``emits``, ``sessions``."""
        key = self.key(plugin).public() if node == NODE else lists.pop("key")
        self.callers.setdefault(service, []).append(
            {"node": node, "plugin": plugin, "key": key,
             **{k: lists.get(k, []) for k in ("verbs", "user", "emits", "sessions")}})
        write_json(self.dir / "run" / "callers" / f"{service}.json",
                   {"service": service, "callers": self.callers[service]})

    def write(self) -> None:
        write_json(self.dir / "run" / "catalogue.json", {"node": NODE, "nodes": {
            n: {"node": n, "connected": True, "key": "", "entries": es} for n, es in self.nodes.items()}})

    def as_plugin(self, plugin: str) -> None:
        """Make this process sign its calls as ``plugin``."""
        self.mp.setenv("AWM_PLUGIN", plugin)


@pytest.fixture()
def net(awm_dir, monkeypatch) -> Mesh:
    m = Mesh(awm_dir, monkeypatch)
    m.write()
    return m
