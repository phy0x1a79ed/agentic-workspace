"""The ``machines@1`` backend for the Arbutus project's servers (docs/contracts/machines.md).

Two kinds of server share the project. One this backend made carries its tag in the server
metadata: it starts, stops and is destroyed here. Every other one belongs to arbutus-infra's
Terraform, which keeps its data volume: it starts and stops only with Tony's word, and is never
destroyed here. A destroy also refuses a server with any volume attached, so no data volume
goes with it.
"""

from __future__ import annotations

from typing import Any

from awm.arbutus.config import Settings
from awm.arbutus.openstack import Cloud

TAG = ("awm-machines", "arbutus")
UP = {"ACTIVE"}
DOWN = {"SHUTOFF", "SUSPENDED", "PAUSED", "SHELVED", "SHELVED_OFFLOADED"}
TERRAFORM = "managed by arbutus-infra's Terraform: destroy it there"


class Refused(Exception):
    """A verb this machine does not take; the message tells the agent why."""


def owned(server: dict) -> bool:
    return (server.get("metadata") or {}).get(TAG[0]) == TAG[1]


def volumes(server: dict) -> list[str]:
    return [v["id"] for v in server.get("os-extended-volumes:volumes_attached") or []]


def can(settings: Settings, server: dict) -> list[str]:
    if server["name"] == settings.host:
        return []
    return ["start", "stop"] + (["destroy"] if owned(server) else [])


def note(settings: Settings, server: dict) -> str | None:
    if server["name"] == settings.host:
        return "the arbutus backend runs here, so it neither starts nor stops it"
    status = server.get("status", "")
    if status not in UP | DOWN:
        return f"OpenStack status {status}"
    return None if owned(server) else TERRAFORM


def row(settings: Settings, server: dict) -> dict[str, Any]:
    status = server.get("status", "")
    out: dict[str, Any] = {"name": server["name"], "state": "up" if status in UP else "down" if status in DOWN else "unknown",
                           "guard": not owned(server), "can": can(settings, server)}
    if (n := note(settings, server)) is not None:
        out["note"] = n
    return out


class Backend:
    def __init__(self, settings: Settings, cloud: Cloud):
        self.settings = settings
        self.cloud = cloud

    async def list(self) -> dict[str, Any]:
        return {"machines": [row(self.settings, s) for s in await self.cloud.servers()]}

    async def _named(self, verb: str, name: str, confirm: bool) -> dict:
        servers = [s for s in await self.cloud.servers() if s["name"] == name]
        if len(servers) != 1:
            raise Refused(f"{len(servers)} Arbutus servers are named {name!r}")
        server = servers[0]
        if verb not in can(self.settings, server):
            raise Refused(f"{name} cannot {verb}: {note(self.settings, server)}")
        if not owned(server) and not confirm:
            raise Refused(f"{name} belongs to arbutus-infra's Terraform: ask Tony before you {verb} it, "
                          f"then call {verb} again with confirm: true")
        return server

    async def start(self, name: str, confirm: bool = False) -> dict[str, Any]:
        server = await self._named("start", name, confirm)
        if server.get("status") in UP:
            return {**row(self.settings, server), "note": "already up"}
        await self.cloud.action(server["id"], "os-start")
        return {**row(self.settings, server), "note": "start sent"}

    async def stop(self, name: str, confirm: bool = False) -> dict[str, Any]:
        server = await self._named("stop", name, confirm)
        if server.get("status") in DOWN:
            return {**row(self.settings, server), "note": "already down"}
        await self.cloud.action(server["id"], "os-stop")
        return {**row(self.settings, server), "note": "stop sent"}

    async def destroy(self, name: str, confirm: bool = False) -> dict[str, Any]:
        server = await self._named("destroy", name, confirm)
        if attached := volumes(server):
            raise Refused(f"{name} has volumes attached ({', '.join(attached)}): detach them first, "
                          "so no data volume goes with the server")
        await self.cloud.delete(server["id"])
        return {**row(self.settings, server), "state": "gone", "can": []}

    async def create(self, name: str, args: dict) -> dict[str, Any]:
        if name in self.settings.reserved:
            raise Refused(f"{name!r} is reserved for arbutus-infra's Terraform")
        if any(s["name"] == name for s in await self.cloud.servers()):
            raise Refused(f"an Arbutus server named {name!r} exists")
        pick = {k: args.get(k) or getattr(self.settings, k) for k in ("image", "flavor", "network", "key_name")}
        if missing := [k for k in ("image", "flavor", "network") if not pick[k]]:
            raise Refused(f"create needs {', '.join(missing)}: pass it, or set it in arbutus.toml")
        server: dict[str, Any] = {
            "name": name, "imageRef": await self.cloud.image_id(pick["image"]),
            "flavorRef": await self.cloud.flavor_id(pick["flavor"]),
            "networks": [{"uuid": await self.cloud.network_id(pick["network"])}],
            "metadata": {TAG[0]: TAG[1]},
        }
        if pick["key_name"]:
            server["key_name"] = pick["key_name"]
        groups = args.get("security_groups") or list(self.settings.security_groups)
        if groups:
            server["security_groups"] = [{"name": g} for g in groups]
        made = await self.cloud.create(server)
        return {"name": name, "state": "unknown", "guard": False, "can": ["start", "stop", "destroy"],
                "note": f"building: server {made['id']}"}
