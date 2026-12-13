"""Calls to other plugins over the mesh (``docs/mcp-curation/mesh-wire.md``).

A call reads ``<run>/catalogue.json`` for where the tool runs, dials that service's socket, or
the edge socket of another node, signs its hello with this plugin's key, and reads one answer.
A call made while serving another hands that call's token on, dials stable builds when it
asked for them, and reports an experimental answer back into it.

Public API
----------
``call(tool, verb, args, *, node=None, stable=False, timeout=30.0)`` and ``call_sync``.
``nodes_with(tool)``: the nodes whose catalogue holds ``tool``, this node first.
``subscribe(service, topic, *, node=None)``: an async generator over an emit topic.
``open_session(service, kind, init, *, node=None)`` and ``acquire_lease``: a direct session.
``provided`` and ``until_provided``: whether a contract has a provider.
``current_call()`` and ``identity()``: the exchange a handler serves and its caller's identity.
``GatewayCallError``: a refused or failed call, with ``status`` and ``body``.
``RefCache``: a short-TTL, positive-only cache over ``call``.

A service calling ITSELF uses its own code, never the mesh.
"""

from __future__ import annotations

import asyncio
import base64
import json
import logging
import os
import time
from pathlib import Path
from typing import Any, AsyncIterator

from awm.gatewayclient import adapter, credentials, mesh
from awm.gatewayclient.adapter import ServiceAdapter, SessionContext
from awm.gatewayclient.context import Inbound, current as current_call
from awm.gatewayclient.subscription import SupervisedSubscription, spawn_supervised

log = logging.getLogger("awm.gatewayclient")

# At import, because a service reads its secrets as it builds itself, before its adapter exists.
credentials.load()

__all__ = [
    "call",
    "call_sync",
    "nodes_with",
    "provided",
    "until_provided",
    "subscribe",
    "open_session",
    "node_env",
    "current_call",
    "identity",
    "SupervisedSubscription",
    "spawn_supervised",
    "acquire_lease",
    "Lease",
    "GatewayCallError",
    "RefCache",
    "hub_base_url",
    "ServiceAdapter",
    "SessionContext",
]

_DEFAULT_HUB_URL = "http://127.0.0.1:7819/"


class GatewayCallError(Exception):
    """A call that was refused or failed: ``status`` is 400, 403, 404, 502, 503 or 504."""

    def __init__(self, status: int, body: str, *, service: str = "", fn: str = "",
                 error_class: str | None = None) -> None:
        self.status = status
        self.body = body
        self.service = service
        self.fn = fn
        self.error_class = error_class
        where = f"{service}/{fn}" if service or fn else "<tool>/<verb>"
        super().__init__(f"call {where} failed: {status}: {body}")


def hub_base_url() -> str:
    """The gateway's HTTP base, ``AWM_HUB_URL``, without a trailing slash."""
    return (os.environ.get("AWM_HUB_URL") or _DEFAULT_HUB_URL).rstrip("/")


def node_env(var: str) -> str | None:
    """A node-selector env var, read fresh; empty or unset is None (this node)."""
    return (os.environ.get(var) or "").strip() or None


def identity() -> dict | None:
    """The identity of the call this code serves, when it carried a token."""
    inbound = current_call()
    return inbound.identity if inbound else None


def nodes_with(tool: str) -> list[str]:
    """The nodes whose catalogue holds ``tool``, this node first."""
    return mesh.nodes_with(mesh.catalogue(), tool)


# -- dialing -------------------------------------------------------------------


async def _exchange(here: str, node: str, to: str, socket: Path | str, op: str, body: dict):
    """Dial, send the hello and the body, and read the answer. The caller closes the writer."""
    where = str(socket) if node == here else str(mesh.edge_path(node))
    try:
        reader, writer = await asyncio.open_unix_connection(where, limit=mesh.MAX_LINE + 1)
    except OSError as exc:
        raise GatewayCallError(503, f"{to} on {node} is not reachable: {exc}", service=to) from exc
    try:
        if node != here:
            mesh.write_line(writer, {"tunnel": socket})
        line = mesh.dumps(body)
        mesh.write_line(writer, mesh.hello(mesh.plugin_key(), here, mesh.plugin_name(), to, op, line))
        mesh.write_line(writer, line)
        await writer.drain()
        answer = await mesh.read_line(reader)
        if answer is None:
            raise GatewayCallError(502, f"{to} on {node} closed without an answer", service=to)
        return reader, writer, json.loads(answer)
    except BaseException:
        writer.close()
        raise


def _target(cat: dict, by: str, name: str, node: str | None) -> tuple[str, dict]:
    """The node and catalogue entry a call reaches: a named node, else this one, else the only
    node that holds it."""
    here = cat.get("node") or ""
    find = lambda n: next((e for e in ((cat.get("nodes") or {}).get(n) or {}).get("entries") or []
                           if e.get(by) == name), None)
    if node is None:
        holders = sorted((n for n in cat.get("nodes") or {} if find(n)), key=lambda n: (n != here, n))
        if here in holders or len(holders) == 1:
            node = holders[0]
        elif holders:
            raise GatewayCallError(404, f"{name} runs on {', '.join(holders)}: name a node", service=name)
        else:
            raise GatewayCallError(404, f"no node serves {name}", service=name)
    e = find(node)
    if e is None:
        raise GatewayCallError(404, f"{node} serves no {name}", service=name)
    return node, e


def _socket(here: str, node: str, e: dict, stable: bool) -> Path | str:
    b = mesh.dial_build(e, stable)
    if b is None:
        raise GatewayCallError(503, f"{e.get('service')} on {node} has no {'stable ' if stable else ''}build up",
                               service=e.get("service", ""))
    if node != here:
        return mesh.socket_name(e["service"], b["build"])
    return Path(b["socket"]) if b.get("socket") else mesh.socket_path(e["service"], b["build"])


async def _gateway(verb: str, args: dict) -> Any:
    """A service verb of the local gateway, on its own socket."""
    here = mesh.catalogue().get("node") or ""
    _, writer, reply = await _exchange(here, here, mesh.GATEWAY_PLUGIN, mesh.gateway_path(), "call",
                                       {"tool": "gateway", "verb": verb, "args": args})
    writer.close()
    return _result(reply, "gateway", verb)


async def _hand_on(inbound: Inbound | None, here: str, node: str, plugin: str) -> dict:
    """The fields a call made while serving one carries on: the node the served call started
    at when that is not this one, and its token."""
    if inbound is None:
        return {}
    c = inbound.caller
    origin = c.get("origin") or (c.get("node") if c.get("node") != here else None)
    out = {"origin": origin} if origin else {}
    if not inbound.token:
        return out
    parts = inbound.token.split(".")
    if node == here and len(parts) > 1 and parts[1] == here:
        child = await _gateway("token_child", {"token": inbound.token, "to": plugin})
        return {**out, "token": child["token"]}
    args = {"token": inbound.token, "to": plugin, "to_node": node}
    if inbound.chain:
        args["chain"] = inbound.chain
    return {**out, "token": inbound.token, "chain": (await _gateway("token_link", args))["chain"]}


def _with_files(args: dict, files: list[str]) -> dict:
    """``args`` with each file argument's path, alone or in a list, replaced by the file's bytes."""

    def upload(name: str, v: Any) -> Any:
        if not isinstance(v, str):
            return v
        path = Path(v).expanduser()
        try:
            raw = path.read_bytes()
        except OSError as exc:
            raise GatewayCallError(400, f"{name}: {exc}") from exc
        if len(raw) > mesh.MAX_FILE_BYTES:
            raise GatewayCallError(400, f"{name}: {path} is over {mesh.MAX_FILE_BYTES >> 20} MiB")
        return {"$file": {"name": path.name, "b64": base64.b64encode(raw).decode()}}

    out = dict(args)
    for name in set(files) & set(out):
        v = out[name]
        out[name] = [upload(name, x) for x in v] if isinstance(v, list) else upload(name, v)
    return out


def _result(reply: dict, tool: str, verb: str) -> Any:
    if not reply.get("ok"):
        raise GatewayCallError(reply.get("status") or 502, reply.get("error") or "", service=tool, fn=verb,
                               error_class=reply.get("error_class"))
    result = reply.get("result")
    return {} if result is None else result


async def call_reply(tool: str, verb: str, args: dict | None = None, *, node: str | None = None,
                     stable: bool = False, user: bool = False, timeout: float | None = 30.0) -> dict:
    """One call's whole answer line, refusals included: what a relay passes back."""
    inbound = current_call()
    stable = stable or bool(inbound and inbound.stable)
    cat = mesh.catalogue()
    here = cat.get("node") or ""
    node, e = _target(cat, "tool", tool, node)
    v = mesh.verb_entry(e, verb, user)
    if v is None:
        raise GatewayCallError(404, f"{tool} on {node} has no {'user ' if user else ''}verb {verb!r}",
                               service=tool, fn=verb)
    socket = _socket(here, node, e, stable)
    body: dict[str, Any] = {"tool": tool, "verb": verb, "args": _with_files(args or {}, v.get("files") or [])}
    if user:
        body["face"] = "user"
    if stable:
        body["stable"] = True
    body.update(await _hand_on(inbound, here, node, e["plugin"]))
    writer, reply = None, {}
    try:
        async with asyncio.timeout(timeout):
            _, writer, reply = await _exchange(here, node, e["service"], socket, "call", body)
    except TimeoutError:
        raise GatewayCallError(504, f"no answer within {timeout:.0f}s", service=tool, fn=verb) from None
    finally:
        if writer is not None:
            writer.close()
        await adapter.count_call(tool, verb, bool(reply.get("ok")))
    if inbound is not None and reply.get("experimental"):
        inbound.experimental = True
    return reply


async def call(tool: str, verb: str, args: dict | None = None, *, node: str | None = None,
               stable: bool = False, timeout: float = 30.0) -> Any:
    """Call ``tool``'s service verb ``verb`` on ``node`` (default: this node, else the only one
    that serves it) and return its result; a null result reads as ``{}``. Cancelling the call
    closes its connection, which cancels it at the callee. Raises :class:`GatewayCallError`."""
    reply = await call_reply(tool, verb, args, node=node, stable=stable, timeout=timeout)
    return _result(reply, tool, verb)


def call_sync(tool: str, verb: str, args: dict | None = None, *, node: str | None = None,
              stable: bool = False, timeout: float = 30.0) -> Any:
    """:func:`call` for sync code, such as a sync handler's worker thread. Not on an event loop."""
    return asyncio.run(call(tool, verb, args, node=node, stable=stable, timeout=timeout))


async def _open(service: str, op: str, body: dict, node: str | None):
    """Open an emit or session exchange with ``service``; the answer must be ``ok``."""
    inbound = current_call()
    stable = bool(inbound and inbound.stable)
    cat = mesh.catalogue()
    here = cat.get("node") or ""
    if service == mesh.GATEWAY_PLUGIN and node in (None, here):
        node, socket = here, mesh.gateway_path()
    else:
        node, e = _target(cat, "service", service, node or here)
        socket = _socket(here, node, e, stable)
        if op == "session":
            body = {**body, **(await _hand_on(inbound, here, node, e["plugin"]))}
    reader, writer, reply = await _exchange(here, node, service, socket, op, body)
    if not reply.get("ok"):
        writer.close()
        raise GatewayCallError(reply.get("status") or 502, reply.get("error") or "", service=service, fn=op)
    return reader, writer


async def subscribe(service: str, topic: str, *, node: str | None = None,
                    on_connect: Any = None) -> AsyncIterator[Any]:
    """Each payload ``service`` emits on ``topic``, until either side closes.

    ``on_connect`` runs once the service accepted the subscription. One connection's worth:
    :class:`SupervisedSubscription` reconnects.
    """
    reader, writer = await _open(service, "emit", {"topic": topic}, node)
    try:
        if on_connect is not None:
            on_connect()
        while (line := await mesh.read_line(reader)) is not None:
            try:
                yield json.loads(line)
            except json.JSONDecodeError:
                yield line
    finally:
        writer.close()


async def open_session(service: str, kind: str, init: Any, *, node: str | None = None) -> mesh.Stream:
    """A direct session of ``kind`` with ``service``: a stream with ``send``, ``recv`` and ``close``."""
    return mesh.Stream(*await _open(service, "session", {"kind": kind, "init": init}, node))


def provided(contract: str, major: int) -> bool:
    """Whether a plugin on this node or a peer implements ``contract`` at ``major``."""
    want = f"{contract}@{major}"
    return any(want in (e.get("implements") or [])
               for n in (mesh.catalogue().get("nodes") or {}).values() for e in n.get("entries") or [])


async def until_provided(contract: str, major: int, *, idle_s: float = 300.0) -> None:
    """Return once ``contract`` at ``major`` has a provider, or there is no catalogue to say."""
    told = False
    while mesh.catalogue() and not provided(contract, major):
        if not told:
            log.info("no plugin provides %s@%s; checking every %.0fs", contract, major, idle_s)
            told = True
        await asyncio.sleep(idle_s)


# -- direct-session leases -------------------------------------------------------
# The open session IS the lease: the holder keeps it for the guarded work, then reports a
# verdict, and the owning service sees a drop at once.


class Lease:
    """A held direct-session slot. Use it as an async context manager::

        async with await acquire_lease("ssh-arbiter", host, node=arbiter) as lease:
            if lease.granted:
                ...  # the guarded work
                await lease.verdict(ok=success)
    """

    def __init__(self, ws: Any, status: str, reason: str | None, *, requester: str | None = None) -> None:
        self._ws = ws
        #: ``granted``, ``busy``, ``locked`` or ``error``: the owning service's first frame.
        self.status = status
        self.reason = reason
        self._requester = requester
        self._closed = False

    @property
    def granted(self) -> bool:
        return self.status == "granted"

    async def verdict(self, *, ok: bool, reason: str = "") -> None:
        """Report the outcome on the held session, then close it (a clean release)."""
        if self._closed:
            return
        frame: dict[str, Any] = {"verdict": "ok" if ok else "fail", "reason": reason}
        if self._requester:
            frame["node"] = self._requester
        try:
            await self._ws.send(json.dumps(frame))
        except Exception:  # noqa: BLE001 — a session already gone counts as a drop
            pass
        await self.aclose()

    async def aclose(self) -> None:
        """Drop the session without a verdict (the owning service sees a drop)."""
        if self._closed:
            return
        self._closed = True
        try:
            await self._ws.close()
        except Exception:  # noqa: BLE001
            pass

    async def __aenter__(self) -> "Lease":
        return self

    async def __aexit__(self, *exc: Any) -> None:
        await self.aclose()


async def _read_grant(ws: Any, requester: str | None = None) -> Lease:
    """Read the owning service's first frame, its grant or denial, into a Lease."""
    try:
        raw = await asyncio.wait_for(ws.recv(), timeout=10.0)
    except Exception as exc:  # noqa: BLE001
        try:
            await ws.close()
        except Exception:  # noqa: BLE001
            pass
        raise GatewayCallError(502, f"lease grant not received: {exc}", service="lease", fn="grant") from exc
    try:
        frame = json.loads(raw) if isinstance(raw, str) else {}
    except json.JSONDecodeError:
        frame = {}
    return Lease(ws, frame.get("lease") or "error", frame.get("reason"), requester=requester)


async def acquire_lease(service: str, host: str, *, kind: str = "lease", node: str | None = None,
                        requester: str | None = None) -> Lease:
    """Open a direct-session lease on ``service`` (on ``node``) for ``host`` and read the grant.

    ``requester`` names the node that holds the lease, sent in the init and the verdict.
    """
    init = {"host": host, "node": requester} if requester else {"host": host}
    return await _read_grant(await open_session(service, kind, init, node=node), requester)


# -- RefCache: validate-by-calling, positive-only, short TTL ------------------------


def _freeze_args(args: dict | None) -> frozenset:
    items: list[tuple[str, Any]] = []
    for k, v in (args or {}).items():
        try:
            hash(v)
            items.append((k, v))
        except TypeError:
            items.append((k, json.dumps(v, sort_keys=True)))
    return frozenset(items)


class RefCache:
    """Short-TTL, positive-only cache over :func:`call`.

    A service validates a cross-service reference by calling its owner and caches a truthy
    result for ``ttl`` seconds. A falsy result ("not found") is returned and not cached. Keyed by
    ``(node, tool, verb, args)``. For one event loop; a concurrent miss is a harmless duplicate.
    """

    def __init__(self, ttl: float = 60.0) -> None:
        self.ttl = ttl
        self._store: dict[tuple[str | None, str, str, frozenset], tuple[float, Any]] = {}

    async def validate(self, tool: str, verb: str, args: dict | None = None, *,
                       node: str | None = None) -> Any:
        """A cached positive result within TTL, else a fresh call, cached when truthy."""
        key = (node, tool, verb, _freeze_args(args))
        now = time.monotonic()
        hit = self._store.get(key)
        if hit is not None and hit[0] > now:
            return hit[1]
        self._store.pop(key, None)
        result = await call(tool, verb, args, node=node)
        if result:
            self._store[key] = (now + self.ttl, result)
        return result

    def invalidate(self, tool: str | None = None, verb: str | None = None, args: dict | None = None, *,
                   node: str | None = None) -> None:
        """Drop everything, a tool's entries, a verb's, or one exact entry."""
        if tool is None:
            self._store.clear()
            return
        if verb is not None and args is not None:
            self._store.pop((node, tool, verb, _freeze_args(args)), None)
            return
        for key in [k for k in self._store if k[1] == tool and (verb is None or k[2] == verb)]:
            self._store.pop(key, None)
