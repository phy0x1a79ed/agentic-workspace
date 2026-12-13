"""Reader of the fleet edge list, a node's ``.awm/edges.yml`` (fleet.md R87, R96, R98).

The Python twin of ``awm-trust/src/edges.rs``: the two must accept and refuse the same files.
An edge ``a -> b`` lets a's key log in to b. It grants no tools: each host's caller lists do.
"""

from __future__ import annotations

import os
from functools import lru_cache
from pathlib import Path
from typing import Any

import yaml

EDGES_FILE_ENV = "AWM_EDGES_FILE"
NETWORKS = ("lan", "tailscale", "zerotier", "internet")
KEYS = ("user", "service")
EDGE_FIELDS = {"network", "key", "port", "user"}
ROLES = ("laptop", "desktop", "homebase", "standby", "retiring", "work",
         "station", "backup", "admin")


def edges_file() -> Path:
    """``AWM_EDGES_FILE``, else ``edges.yml`` in the node's ``.awm`` dir.

    The file is node config. The fleet's own project writes it (fleet.md R140),
    so awm ships no edge data.
    """
    env = (os.environ.get(EDGES_FILE_ENV) or "").strip()
    if env:
        return Path(env)
    import awm.config as config
    return config.AWM_DIR / "edges.yml"


def _check_edge(path: Path, src: str, dst: str, raw: Any) -> None:
    where = f"{path}: edge {src} -> {dst}"
    if isinstance(raw, dict):
        if set(raw) - EDGE_FIELDS:
            raise ValueError(f"{where} takes only {', '.join(sorted(EDGE_FIELDS))}")
        if raw.get("key", "user") not in KEYS:
            raise ValueError(f"{where} key {raw.get('key')!r} not in {KEYS}")
        port = raw.get("port")
        if port is not None and (not isinstance(port, int) or isinstance(port, bool) or not 0 <= port < 65536):
            raise ValueError(f"{where} port {port!r} is not a port")
        if raw.get("user") is not None and not isinstance(raw["user"], str):
            raise ValueError(f"{where} user {raw['user']!r} is not a name")
        raw = raw.get("network")
    if raw not in NETWORKS:
        raise ValueError(f"{where} network {raw!r} not in {NETWORKS}")


def _validate(data: Any, path: Path) -> dict[str, Any]:
    if not isinstance(data, dict):
        raise ValueError(f"{path}: expected a mapping")
    nodes = data.get("nodes") or {}
    for name, node in nodes.items():
        role = (node or {}).get("role")
        if role not in ROLES:
            raise ValueError(f"{path}: node {name} role {role!r} not in {ROLES}")
    for src, targets in (data.get("edges") or {}).items():
        if src not in nodes:
            raise ValueError(f"{path}: edge from unknown node {src}")
        for dst, raw in (targets or {}).items():
            if dst not in nodes:
                raise ValueError(f"{path}: edge {src} -> unknown node {dst}")
            if dst == src:
                raise ValueError(f"{path}: self edge on {src}")
            _check_edge(path, src, dst, raw)
    return data


@lru_cache(maxsize=4)
def _load(path: str, mtime: float) -> dict[str, Any]:
    p = Path(path)
    return _validate(yaml.safe_load(p.read_text()), p)


def load() -> dict[str, Any]:
    """The parsed, validated edge list. A missing file is an empty fleet."""
    path = edges_file()
    try:
        mtime = path.stat().st_mtime
    except FileNotFoundError:
        return {"nodes": {}, "edges": {}}
    return _load(str(path), mtime)


def nodes() -> dict[str, dict[str, Any]]:
    return dict(load().get("nodes") or {})


def label(name: str | None) -> str:
    """A node name as the edge list writes it: the first DNS label, lowercased.

    ``node_name()`` may be an FQDN on one node and a bare name on another.
    """
    return (name or "").strip().split(".")[0].lower()


def reaches(src: str, dst: str) -> bool:
    """Whether ``src`` holds an edge to ``dst``, names compared by :func:`label`.
    A node always reaches itself."""
    src, dst = label(src), label(dst)
    if src == dst:
        return True
    return dst in ((load().get("edges") or {}).get(src) or {})


def reachable_from(src: str) -> list[str]:
    """Every node ``src`` holds an edge to, sorted."""
    return sorted(((load().get("edges") or {}).get(src) or {}).keys())


def reached_by(dst: str) -> list[str]:
    """Every node that holds an edge to ``dst``, sorted."""
    return sorted(s for s, t in (load().get("edges") or {}).items() if dst in (t or {}))


def _edge(src: str, dst: str) -> dict[str, Any] | None:
    """The edge ``src -> dst`` as ``{network, key, port, user}``: edges.yml writes it as the
    bare network name, or as a map whose ``key`` defaults to ``user``."""
    raw = ((load().get("edges") or {}).get(src) or {}).get(dst)
    if raw is None:
        return None
    raw = raw if isinstance(raw, dict) else {"network": raw}
    return {"network": raw["network"], "key": raw.get("key", "user"), "port": raw.get("port"),
            "user": raw.get("user")}


def network(src: str, dst: str) -> str | None:
    """The one network the edge ``src -> dst`` runs over (R96), or ``None`` without an edge."""
    e = _edge(src, dst)
    return e["network"] if e else None


def key(src: str, dst: str) -> str | None:
    """The key the edge ``src -> dst`` logs in with, ``user`` or ``service`` (R92), or ``None``."""
    e = _edge(src, dst)
    return e["key"] if e else None


def is_station(name: str) -> bool:
    return (nodes().get(name) or {}).get("role") == "station"


def role(name: str) -> str | None:
    """``name``'s role in the edge list (R88), or ``None`` for a node it does not list."""
    return (nodes().get(name) or {}).get("role")


def here() -> str:
    """This node's name, as the edge list names it (``awm.config.node_name``)."""
    import awm.config as config
    return label(config.node_name())
