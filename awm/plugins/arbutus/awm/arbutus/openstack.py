"""The few OpenStack calls the backend makes, straight over HTTP: Keystone's application
credential login, then Nova servers and the lookups a create needs (Glance, Neutron)."""

from __future__ import annotations

import time
from datetime import datetime
from typing import Any

import httpx

from awm.arbutus.config import Credential

#: Renew the token this long before Keystone says it ends.
TOKEN_MARGIN_S = 300.0


class OpenStackError(RuntimeError):
    pass


class Cloud:
    def __init__(self, cred: Credential, transport: httpx.AsyncBaseTransport | None = None,
                 clock=time.time):
        self.cred = cred
        self.http = httpx.AsyncClient(transport=transport, timeout=30.0)
        self.clock = clock
        self._token: str | None = None
        self._until = 0.0
        self._endpoints: dict[str, str] = {}

    async def _login(self) -> None:
        body = {"auth": {"identity": {"methods": ["application_credential"], "application_credential": {
            "id": self.cred.id, "secret": self.cred.secret}}}}
        resp = await self.http.post(self.cred.auth_url.rstrip("/") + "/v3/auth/tokens", json=body)
        if resp.status_code != 201:
            raise OpenStackError(f"keystone login: {resp.status_code} {resp.text[:200]}")
        token = resp.json()["token"]
        self._token = resp.headers["X-Subject-Token"]
        self._until = _epoch(token["expires_at"]) - TOKEN_MARGIN_S
        self._endpoints = {}
        for svc in token.get("catalog", []):
            for ep in svc.get("endpoints", []):
                if ep.get("interface") == self.cred.interface and (not self.cred.region or ep.get("region") in (None, self.cred.region)):
                    self._endpoints.setdefault(svc["type"], ep["url"].rstrip("/"))

    async def request(self, method: str, service: str, path: str, json: Any = None, params: dict | None = None) -> Any:
        if not self._token or self.clock() >= self._until:
            await self._login()
        base = self._endpoints.get(service)
        if base is None:
            raise OpenStackError(f"the catalog has no {self.cred.interface} {service} endpoint")
        resp = await self.http.request(method, base + path, json=json, params=params, headers={"X-Auth-Token": self._token or ""})
        if resp.status_code >= 400:
            raise OpenStackError(f"{service} {method} {path}: {resp.status_code} {resp.text[:300]}")
        return resp.json() if resp.content else None

    async def servers(self) -> list[dict]:
        return (await self.request("GET", "compute", "/servers/detail"))["servers"]

    async def action(self, server_id: str, action: str) -> None:
        await self.request("POST", "compute", f"/servers/{server_id}/action", {action: None})

    async def delete(self, server_id: str) -> None:
        await self.request("DELETE", "compute", f"/servers/{server_id}")

    async def create(self, server: dict) -> dict:
        return (await self.request("POST", "compute", "/servers", {"server": server}))["server"]

    async def flavor_id(self, name: str) -> str:
        flavors = (await self.request("GET", "compute", "/flavors"))["flavors"]
        return _one(flavors, name, "flavor")

    async def image_id(self, name: str) -> str:
        images = (await self.request("GET", "image", "/v2/images", params={"name": name}))["images"]
        return _one(images, name, "image")

    async def network_id(self, name: str) -> str:
        nets = (await self.request("GET", "network", "/v2.0/networks", params={"name": name}))["networks"]
        return _one(nets, name, "network")


def _one(rows: list[dict], name: str, kind: str) -> str:
    ids = [r["id"] for r in rows if r.get("name") == name]
    if len(ids) != 1:
        raise OpenStackError(f"{len(ids)} {kind}s named {name!r}")
    return ids[0]


def _epoch(stamp: str) -> float:
    return datetime.fromisoformat(stamp.replace("Z", "+00:00")).timestamp()
