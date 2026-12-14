"""The one OpenStack read the backend makes, straight over HTTP with the login account's
read-only application credential: Keystone's login, then Nova's server list. Every change runs
in the admin account (``admin.py``)."""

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

    async def request(self, method: str, service: str, path: str) -> Any:
        if not self._token or self.clock() >= self._until:
            await self._login()
        base = self._endpoints.get(service)
        if base is None:
            raise OpenStackError(f"the catalog has no {self.cred.interface} {service} endpoint")
        resp = await self.http.request(method, base + path, headers={"X-Auth-Token": self._token or ""})
        if resp.status_code >= 400:
            raise OpenStackError(f"{service} {method} {path}: {resp.status_code} {resp.text[:300]}")
        return resp.json() if resp.content else None

    async def servers(self) -> list[dict]:
        return (await self.request("GET", "compute", "/servers/detail"))["servers"]


def _epoch(stamp: str) -> float:
    return datetime.fromisoformat(stamp.replace("Z", "+00:00")).timestamp()
