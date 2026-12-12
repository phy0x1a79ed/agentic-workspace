"""Calls to other plugins over the mesh, by tool name (install.md R117 items 1 and 2).

A call that names a ``node`` dials that node's plugin through the edge.
"""

from __future__ import annotations

from typing import Any

import httpx

from awm import gatewayclient
from awm.gatewayclient import mesh


REFLECTION = "reflection"
WAKE = "wake"
#: The contract a harness plugin implements; its provider serves ``revive_pinned``.
HARNESS_CONTRACT = "harness@1"


class CallError(RuntimeError):
    pass


class Gateway:
    def __init__(self, hub_url: str | None = None, timeout: float = 60.0):
        self.hub_url = (hub_url or gatewayclient.hub_base_url()).rstrip("/")
        self.timeout = timeout

    async def call(self, name: str, verb: str, args: dict | None = None,
                   node: str | None = None) -> Any:
        try:
            return await gatewayclient.call(name, verb, args, node=node, timeout=self.timeout)
        except gatewayclient.GatewayCallError as exc:
            raise CallError(f"{name}.{verb}: {exc.status}: {exc.body[:300]}") from exc

    async def harness(self) -> str | None:
        """The tool of this node's harness provider, from the catalogue, or None."""
        cat = mesh.catalogue()
        local = ((cat.get("nodes") or {}).get(cat.get("node")) or {}).get("entries") or []
        return next((e["tool"] for e in local if HARNESS_CONTRACT in (e.get("implements") or [])), None)

    async def up(self) -> bool:
        try:
            async with httpx.AsyncClient(timeout=5.0) as cli:
                resp = await cli.get(f"{self.hub_url}/status")
            return resp.status_code // 100 == 2
        except httpx.HTTPError:
            return False
