"""The loop every feature service runs: listen on its mesh socket, register, serve.

The service listens on ``AWM_SOCKET`` (``mesh-wire.md`` § The socket protocol) and answers
each connection's ``call``, ``emit`` or ``session`` after it admits the caller's hello. It then
POSTs ``/hub/service/register`` and holds the control WebSocket, which carries ``ready``,
``usage``, ``notify`` and ``shutdown`` and never a call.

Example
-------
    MANIFEST = {"functions": [{"name": "add_operator", "params": [
        {"name": "awm_user", "type": "string", "required": True}]}]}
    HANDLERS = {"add_operator": lambda args: dao.add_operator(args["awm_user"])}

    async def main():
        await ServiceAdapter("discord", MANIFEST, HANDLERS, on_start=dao.init).run()
"""

from __future__ import annotations

import asyncio
import base64
import inspect
import json
import logging
import os
import shutil
import ssl
import tempfile
import time
from dataclasses import dataclass, field
from functools import partial
from pathlib import Path
from time import monotonic
from collections import Counter
from typing import Any, Awaitable, Callable

import httpx
import websockets
from websockets.exceptions import ConnectionClosed, InvalidStatus

from awm.config import privacy
from awm.gatewayclient import cancel, context, mesh

log = logging.getLogger("awm.gatewayclient.adapter")

#: The calls this process made and has not reported, by callee tool, verb and outcome.
_calls: Counter[tuple[str, str, bool]] = Counter()
#: Wakes the reporting adapter's control loop, from any thread.
_wake: Callable[[], None] | None = None


def count_call(tool: str, verb: str, ok: bool) -> None:
    _calls[(tool, verb, ok)] += 1
    if _wake is not None:
        _wake()

#: The calling plugin, which the SDK sets from the caller's signed hello.
PLUGIN_KEY = "_caller_plugin"
TRUST_KEY = "_caller_trust"
SCOPE_KEY = "_caller_scope"

# How long the run loop keeps redialing a lost control WS before it concludes the gateway is
# gone for good. Matches the gateway's ``adopt_window_s``.
_RECONNECT_DEADLINE_S = float(os.environ.get("AWM_RECONNECT_DEADLINE_S", "60.0"))

# How long a control WS must stay open to count as a confirmed link when no frame arrived on it.
_STABLE_LINK_S = 5.0

# How long an inbound exchange waits for ``on_start`` before it fails with "still initialising".
_INIT_WAIT_S = float(os.environ.get("AWM_INIT_WAIT_S", "60.0"))

# Payloads queued for one subscriber before it counts as slow and is dropped.
_EMIT_QUEUE = 1024
_DROP = object()


class GiveUp(Exception):
    """The service was told to stand down, or the gateway is gone for good: ``run()`` returns."""


# A handler takes the call's ``args`` and, when it declares a second positional parameter, the
# caller ``{node, lane, trust?, scope?, session?, name?, kind?}``. Sync handlers run in a thread.
Handler = Callable[..., Any]


def _ssl_ctx() -> ssl.SSLContext:
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    return ctx


def _ws_base(hub_url: str) -> str:
    return hub_url.replace("https://", "wss://").replace("http://", "ws://")


def _sdk_version() -> str:
    from importlib.metadata import PackageNotFoundError, version

    try:
        return version("awm-gatewayclient")
    except PackageNotFoundError:
        return "0.0.0"


@dataclass
class SessionContext:
    """A direct session a ``session_handlers`` entry serves: its ``init``, its ``caller``, and
    the stream of its lines, which ``open_bridge()`` returns."""

    init: dict[str, Any]
    caller: dict[str, Any]
    stream: mesh.Stream = field(repr=False)

    async def open_bridge(self) -> mesh.Stream:
        return self.stream


def derive(decl: dict, name: str, args: dict, caller: dict) -> tuple[str, dict]:
    """The service verb and arguments of a call to the user verb ``name`` of tool ``decl``."""
    tables = decl.get("verb") or {}
    for verb in decl.get("verbs") or []:
        d = tables.get(verb) or {}
        if d.get("user", decl.get("user", True)) and d.get("rename", verb) == name:
            break
    else:
        raise mesh.Refused(f"{decl.get('name')} has no user verb {name!r}", 404)
    if d.get("callers") and caller.get("trust") not in d["callers"]:
        raise mesh.Refused(f"{name} is not open to a {caller.get('trust') or 'unknown'} caller")
    out = {k: v for k, v in args.items() if k not in (d.get("hide") or [])}
    out.update(d.get("fix") or {})
    for arg, fact in (d.get("context") or {}).items():
        out.pop(arg, None)
        if caller.get(fact) is not None:
            out[arg] = caller[fact]
    return verb, out


def _marks_hide(test: str, value: Any, caller: dict) -> bool:
    """Whether the node's private marks keep ``value`` from a caller on another node: over an
    edge, or relayed by a plugin here."""
    if caller.get("lane") != "edge" and not caller.get("origin"):
        return False
    return getattr(privacy, test)(value)


def _files_in(args: dict) -> tuple[dict, list[str]]:
    """``args`` with each ``$file`` argument, alone or in a list, written to a temporary file and
    named by its path."""
    dirs: list[str] = []

    def local(v: Any) -> Any:
        if not (isinstance(v, dict) and set(v) == {"$file"} and isinstance(v["$file"], dict)):
            return v
        d = tempfile.mkdtemp(prefix="awm-file-")
        dirs.append(d)
        path = Path(d) / (Path(str(v["$file"].get("name") or "file")).name or "file")
        path.write_bytes(base64.b64decode(v["$file"].get("b64") or ""))
        return str(path)

    out = {k: [local(x) for x in v] if isinstance(v, list) else local(v) for k, v in args.items()}
    return out, dirs


class ServiceAdapter:
    """Drives one service's listen → register → ready → serve → reconnect lifecycle.

    ``name``: the service, overridden by ``AWM_SERVICE_NAME``. ``manifest``: the ``ready.api``,
    ``{"functions": [...], "emitters": [...], "sessions": [...]}``; a function binds to the
    tool and verb ``<tool>_<verb>`` its ``tool`` or ``<service>_<name>`` spells. ``handlers``:
    ``{function: callable}``. ``session_handlers``: ``{kind: async callable(SessionContext)}``.
    ``on_start`` runs once, concurrently with registration; inbound exchanges wait for it up to
    ``AWM_INIT_WAIT_S``. ``start_cmd`` is the argv the gateway respawns with. ``mount`` is the
    loopback URL of an HTTP server the gateway proxies at ``/s/<name>/``.
    """

    #: The adapter whose ``run()`` serves this process, for ``awm.usage``.
    current: "ServiceAdapter | None" = None

    def __init__(
        self,
        name: str,
        manifest: dict[str, Any],
        handlers: dict[str, Handler],
        *,
        session_handlers: dict[str, Callable[[SessionContext], Awaitable[None]]] | None = None,
        on_start: Callable[[], Any] | None = None,
        start_cmd: list[str] | None = None,
        mount: str | None = None,
    ) -> None:
        self.name = os.environ.get("AWM_SERVICE_NAME") or name
        self.manifest = manifest
        self.handlers = handlers
        self.session_handlers = session_handlers or {}
        self.on_start = on_start
        self.start_cmd = start_cmd or ["bash", "run.sh"]
        self.mount = mount
        self.build = os.environ.get("AWM_BUILD") or mesh.STABLE
        self.plugin = mesh.plugin_name() or self.name
        self.socket = Path(os.environ.get("AWM_SOCKET") or mesh.socket_path(self.name, self.build))
        self._control_ws: Any | None = None
        #: The event loop ``run()`` serves on, so another thread can schedule onto it.
        self.loop: asyncio.AbstractEventLoop | None = None
        self._init_done = asyncio.Event()
        self._init_error: BaseException | None = None
        # False until ``run()`` schedules initialisation: an adapter driven directly has no
        # init to wait for.
        self._init_started = False
        self._server: asyncio.AbstractServer | None = None
        self._nonces = mesh.Nonces()
        self._tokens: dict[str, dict] = {}
        self._subs: dict[str, set[asyncio.Queue]] = {}
        self._functions: dict[tuple[str, str], str] | None = None

    # -- initialisation gate -----------------------------------------------

    async def _run_init(self) -> None:
        """Run ``on_start`` once and open the gate. A failure is recorded for buffered callers
        and re-raised, so ``run()`` returns and the supervisor sees the process die."""
        try:
            res = self.on_start()
            if inspect.isawaitable(res):
                await res
        except BaseException as exc:
            self._init_error = exc
            self._init_done.set()
            log.error("%s: initialisation FAILED: %s", self.name, exc)
            raise
        self._init_done.set()
        log.info("%s: initialisation complete", self.name)

    async def _await_init(self, what: str) -> None:
        if not self._init_done.is_set() and self._init_started:
            log.info("%s: %s arrived during initialisation; buffering", self.name, what)
            try:
                await asyncio.wait_for(self._init_done.wait(), _INIT_WAIT_S)
            except (asyncio.TimeoutError, TimeoutError):
                raise RuntimeError(f"{self.name} is still initialising after {_INIT_WAIT_S:.0f}s") from None
        if self._init_error is not None:
            raise RuntimeError(f"{self.name} failed to initialise: {self._init_error}")

    # -- what the service sends ----------------------------------------------

    async def emit(self, topic: str, payload: Any) -> None:
        """Send ``payload`` to every subscriber of ``topic``. A subscriber too slow to keep up
        is dropped; it reconnects and misses what it could not read."""
        for q in list(self._subs.get(topic, ())):
            try:
                q.put_nowait(payload)
            except asyncio.QueueFull:
                self._subs[topic].discard(q)
                while not q.empty():
                    q.get_nowait()
                q.put_nowait(_DROP)
                log.info("%s: dropped a slow subscriber of %s", self.name, topic)

    async def send_usage(self, name: str, ok: bool | None = None, ms: float | None = None) -> bool:
        """Report one background run on the control WS. False when none is connected."""
        return await self._control({"kind": "usage", "surface": "background", "name": name, "ok": ok, "ms": ms})

    async def _report_calls(self) -> None:
        """Send each counted call as a ``usage`` frame, which the gateway logs under this plugin as
        the caller. While the control WS is down the counts wait."""
        while _calls:
            (tool, verb, ok), n = _calls.popitem()
            frame = {"kind": "usage", "surface": "plugin", "tool": tool, "verb": verb, "ok": ok, "n": n}
            if not await self._control(frame):
                _calls[(tool, verb, ok)] += n
                return

    async def _report_counts(self) -> None:
        """Report the counted calls each time a call wakes this loop, the waiting ones first."""
        global _wake
        loop, ready = asyncio.get_running_loop(), asyncio.Event()
        _wake = partial(loop.call_soon_threadsafe, ready.set)
        ready.set()
        while True:
            await ready.wait()
            ready.clear()
            await self._report_calls()

    async def _control(self, frame: dict) -> bool:
        ws = self._control_ws
        if ws is None:
            return False
        try:
            await ws.send(json.dumps(frame))
        except Exception as exc:  # noqa: BLE001
            log.debug("%s: %s frame dropped: %s", self.name, frame["kind"], exc)
            return False
        return True

    # -- dispatch ----------------------------------------------------------

    def _params(self, fn: str) -> list[dict[str, Any]]:
        for entry in self.manifest.get("functions", []) or []:
            if entry.get("name") == fn:
                return entry.get("params", []) or []
        return []

    def _missing_error(self, fn: str, args: dict[str, Any]) -> str | None:
        """The usage error for absent required params, with each one's ``if_missing`` text."""
        params = self._params(fn)
        missing = [p["name"] for p in params if p.get("required") and p["name"] not in args]
        if not missing:
            return None
        hints = [p["if_missing"] for p in params if p["name"] in missing and p.get("if_missing")]
        return " ".join([f"{fn}: missing required argument(s): {', '.join(missing)}.", *hints])

    async def _dispatch(self, fn: str, args: dict, caller: dict) -> Any:
        handler = self.handlers.get(fn)
        if handler is None:
            raise mesh.Refused(f"unknown function {fn!r}", 404)
        await self._await_init(f"call {fn!r}")
        if missing := self._missing_error(fn, args):
            raise mesh.Refused(missing, 400)
        try:
            nparams = len(inspect.signature(handler).parameters)
        except (TypeError, ValueError):
            nparams = 1
        call_args = (args, caller) if nparams >= 2 else (args,)
        if inspect.iscoroutinefunction(handler):
            return await handler(*call_args)
        result = await asyncio.to_thread(handler, *call_args)
        if inspect.isawaitable(result):
            result = await result
        return result

    def _function(self, tool: str, verb: str) -> str:
        """The handler a tool's service verb names: the function published as ``<tool>_<verb>``."""
        if self._functions is None:
            tools = {t.get("name") for t in mesh.manifest().get("tool") or []} | {self.name}
            self._functions = {}
            for f in self.manifest.get("functions") or []:
                published = f.get("tool") or f"{self.name}_{f['name']}"
                bound = max((t for t in tools if published.startswith(f"{t}_")), key=len, default=None)
                if bound:
                    self._functions[(bound, published[len(bound) + 1:])] = f["name"]
        fn = self._functions.get((tool, verb))
        if fn is None:
            raise mesh.Refused(f"{self.name} serves no verb {tool} {verb}", 404)
        return fn

    def _tool(self, tool: str) -> dict:
        return next((t for t in mesh.manifest().get("tool") or [] if t.get("name") == tool), {"name": tool})

    # -- the mesh socket ------------------------------------------------------

    async def _listen(self) -> None:
        self.socket.parent.mkdir(parents=True, exist_ok=True)
        self.socket.unlink(missing_ok=True)
        self._server = await asyncio.start_unix_server(self._connection, path=str(self.socket),
                                                       limit=mesh.MAX_LINE + 1)
        os.chmod(self.socket, mesh.SOCKET_MODE)
        log.info("%s: listening on %s", self.name, self.socket)

    async def _connection(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            hello_line = await mesh.read_line(reader)
            body_line = await mesh.read_line(reader) if hello_line is not None else None
            if body_line is None:
                return
            try:
                hello, body = json.loads(hello_line), json.loads(body_line)
                if not isinstance(hello, dict) or not isinstance(body, dict):
                    raise ValueError("not an object")
                inbound, args = await self._admit(hello, body, body_line)
            except (ValueError, mesh.Refused) as exc:
                mesh.write_line(writer, {"ok": False, "status": getattr(exc, "status", 400), "error": str(exc)})
                await writer.drain()
                return
            serve = {"call": self._serve_call, "emit": self._serve_emit, "session": self._serve_session}[hello["op"]]
            await serve(inbound, body, args, reader, writer)
        except (ConnectionError, ValueError) as exc:
            log.debug("%s: connection ended: %s", self.name, exc)
        finally:
            writer.close()

    async def _admit(self, hello: dict, body: dict, body_line: str) -> tuple[context.Inbound, dict]:
        """Admit the hello, then build the caller a handler reads and the call's arguments."""
        here = mesh.catalogue().get("node") or ""
        gateway = hello.get("plugin") == mesh.GATEWAY_PLUGIN and hello.get("node") == here
        op = hello.get("op")
        if op == "call" and "fn" in body:
            if not gateway:
                raise mesh.Refused("only the gateway calls a function by name")
            asked = ("verbs", str(body["fn"]))
        elif op == "call":
            asked = ("user" if body.get("face") == "user" else "verbs", str(body.get("verb")))
        elif op == "emit":
            asked = ("emits", str(body.get("topic")))
        elif op == "session":
            asked = ("sessions", str(body.get("kind")))
        else:
            raise mesh.Refused(f"unknown op {op!r}", 400)
        callers = mesh.callers(self.name)
        mesh.admit(hello, body_line, self.name, callers, asked, self._nonces)
        args = body.get("args") if isinstance(body.get("args"), dict) else {}
        if gateway:
            caller = {"node": here, "lane": "local", **(body.get("caller") or {})}
            # The gateway names a page's plugin, else it is the caller itself.
            args.setdefault(PLUGIN_KEY, hello["plugin"])
        else:
            # A plugin is trusted code. Another node's gateway, serving a face, is believed only
            # through its token's chain.
            trust = None if hello["plugin"] == mesh.GATEWAY_PLUGIN else "trusted"
            args = {k: v for k, v in args.items() if not k.startswith("_caller_")}
            caller = {"node": hello["node"], "lane": "service" if hello["node"] == here else "edge"}
            args[PLUGIN_KEY] = hello["plugin"]
            if trust:
                caller["trust"] = args[TRUST_KEY] = trust
        inbound = context.Inbound(caller=caller, token=body.get("token"), chain=body.get("chain") or [],
                                  stable=bool(body.get("stable")))
        if inbound.token:
            inbound.identity = ident = await self._identity(hello, inbound, here)
            caller.update({k: ident[k] for k in ("session", "name", "kind", "scope", "trust") if ident.get(k)})
            for key, fact in ((TRUST_KEY, "trust"), (SCOPE_KEY, "scope")):
                if ident.get(fact):
                    args[key] = ident[fact]
        # The call started at its token's minting node, else at the origin the sender names.
        origin = (inbound.identity or {}).get("node") or body.get("origin") or caller.pop("origin", None)
        if origin and origin != caller["node"]:
            caller["origin"] = origin
        # A node tool's relay reaches only what the node it started at may call here directly.
        relayed = hello["plugin"] == self.plugin and hello["node"] != here
        if relayed and caller.get("origin") not in (None, here) and not mesh.admits_relayed(callers, caller["origin"], asked):
            raise mesh.Refused(f"a call from {caller['origin']} may not reach {asked[1]} here")
        return inbound, args

    async def _identity(self, hello: dict, inbound: context.Inbound, here: str) -> dict:
        """The identity of the call's token: its chain checked against the node keys, or the
        gateway's answer for a local token, which this plugin must hold."""
        now = int(time.time())
        if inbound.chain:
            ident = mesh.check_chain(inbound.chain, mesh.node_keys(), hello["node"],
                                     f"{hello['node']}/{hello['plugin']}", f"{here}/{self.plugin}", now)
            if inbound.chain[0]["token"] != inbound.token:
                raise mesh.Refused("the call's chain is another token's")
        else:
            ident = self._tokens.get(inbound.token)
            if ident is None or ident.get("expires", 0) < now:
                from awm import gatewayclient

                try:
                    ident = await gatewayclient._gateway("token_resolve", {"token": inbound.token})
                except gatewayclient.GatewayCallError:
                    raise mesh.Refused("the call's token is unknown or dead") from None
                self._tokens = {t: i for t, i in self._tokens.items() if i.get("expires", 0) >= now}
                self._tokens[inbound.token] = ident
            if ident.get("holder") != self.plugin:
                raise mesh.Refused("the call's token is held by another plugin")
        if ident.get("expires", 0) < now:
            raise mesh.Refused("the call's token expired")
        return ident

    async def _serve_call(self, inbound: context.Inbound, body: dict, args: dict, reader, writer) -> None:
        token = cancel.CancelToken()
        task = asyncio.create_task(self._answer(inbound, body, args, token))
        gone = asyncio.ensure_future(reader.read(1))
        done, _ = await asyncio.wait({task, gone}, return_when=asyncio.FIRST_COMPLETED)
        if task not in done:
            log.info("%s: a call to %s was cancelled by its caller", self.name, body.get("verb") or body.get("fn"))
            token.cancel()
            task.cancel()
            return
        gone.cancel()
        mesh.write_line(writer, task.result())
        await writer.drain()

    async def _answer(self, inbound: context.Inbound, body: dict, args: dict, token: cancel.CancelToken) -> dict:
        context.activate(inbound)
        cancel.activate(token)
        dirs: list[str] = []
        try:
            if "fn" in body:
                fn = str(body["fn"])
            else:
                tool, verb, user = str(body.get("tool")), str(body.get("verb")), body.get("face") == "user"
                if _marks_hide("refuses", args, inbound.caller):
                    raise mesh.Refused(f"{tool} not installed", 404)
                decl = self._tool(tool)
                if decl.get("node") and "node" in args:
                    node = args.pop("node")
                    if node and node != (mesh.catalogue().get("node") or ""):
                        sent = {k: v for k, v in args.items() if not k.startswith("_caller_")}
                        return self._stamped(inbound, await self._relay(tool, verb, sent, node, user))
                if user:
                    verb, args = derive(decl, verb, args, inbound.caller)
                fn = self._function(tool, verb)
            args, dirs = _files_in(args)
            try:
                reply = {"ok": True, "result": await self._dispatch(fn, args, inbound.caller)}
            finally:
                await self._control({"kind": "answered", "function": fn})
        except mesh.Refused as exc:
            reply = {"ok": False, "error": str(exc), "status": exc.status}
        except Exception as exc:  # noqa: BLE001 — the error goes back to the caller
            log.warning("%s: call %s failed: %s", self.name, body.get("verb") or body.get("fn"), exc)
            reply = {"ok": False, "error": str(exc), "error_class": type(exc).__name__}
        finally:
            for d in dirs:
                shutil.rmtree(d, ignore_errors=True)
        return self._stamped(inbound, reply)

    def _stamped(self, inbound: context.Inbound, reply: dict) -> dict:
        if self.build == mesh.EXPERIMENTAL or inbound.experimental or reply.get("experimental"):
            reply = {**reply, "experimental": True}
        return reply

    async def _relay(self, tool: str, verb: str, args: dict, node: str, user: bool) -> dict:
        """A call that names another node, passed to the same tool there."""
        from awm import gatewayclient

        try:
            return await gatewayclient.call_reply(tool, verb, args, node=node, user=user, timeout=None)
        except gatewayclient.GatewayCallError as exc:
            return {"ok": False, "error": exc.body, "status": exc.status}

    async def _serve_emit(self, inbound: context.Inbound, body: dict, args: dict, reader, writer) -> None:
        topic = str(body.get("topic"))
        q: asyncio.Queue = asyncio.Queue(maxsize=_EMIT_QUEUE)
        self._subs.setdefault(topic, set()).add(q)
        gone = asyncio.ensure_future(reader.read(1))
        try:
            mesh.write_line(writer, {"ok": True})
            await writer.drain()
            while True:
                get = asyncio.ensure_future(q.get())
                done, _ = await asyncio.wait({get, gone}, return_when=asyncio.FIRST_COMPLETED)
                if get not in done:
                    get.cancel()
                    return
                payload = get.result()
                if payload is _DROP:
                    return
                if _marks_hide("emit_hidden", payload, inbound.caller):
                    continue
                mesh.write_line(writer, payload)
                await writer.drain()
        finally:
            gone.cancel()
            self._subs.get(topic, set()).discard(q)

    async def _serve_session(self, inbound: context.Inbound, body: dict, args: dict, reader, writer) -> None:
        context.activate(inbound)
        kind = str(body.get("kind"))
        handler = self.session_handlers.get(kind)
        try:
            if _marks_hide("refuses", body.get("init") or {}, inbound.caller):
                raise mesh.Refused(f"{self.name} not installed", 404)
            if handler is None:
                raise mesh.Refused(f"no session handler for kind {kind!r}", 404)
            await self._await_init(f"session {kind!r}")
        except Exception as exc:  # noqa: BLE001
            mesh.write_line(writer, {"ok": False, "error": str(exc), "status": getattr(exc, "status", 502)})
            await writer.drain()
            return
        mesh.write_line(writer, {"ok": True})
        await writer.drain()
        stream = mesh.Stream(reader, writer)
        try:
            await handler(SessionContext(init=body.get("init") or {}, caller=inbound.caller, stream=stream))
        except Exception as exc:  # noqa: BLE001
            log.warning("%s: session %s failed: %s", self.name, kind, exc)
        finally:
            await stream.close()

    # -- the control WebSocket ---------------------------------------------

    async def _serve(self, hub_url: str, sid: str, *, name: str | None = None,
                     state: dict[str, float] | None = None) -> None:
        name = name or self.name
        ws_base = _ws_base(hub_url)
        try:
            async with websockets.connect(f"{ws_base}/hub/service/control/{sid}",
                                          ssl=_ssl_ctx() if ws_base.startswith("wss://") else None,
                                          max_size=None, open_timeout=10) as ws:
                await ws.send(json.dumps({"kind": "ready", "api": self.manifest}))
                log.info("%s: control WS open, ready sent", name)
                self._control_ws = ws
                reporting = asyncio.create_task(self._report_counts())
                opened = monotonic()
                try:
                    async for raw in ws:
                        # A frame confirms the link. A socket the gateway accepts and closes at
                        # once must not refresh the give-up clock, so this is per frame.
                        if state is not None:
                            state["last_up"] = monotonic()
                        try:
                            env = json.loads(raw) if isinstance(raw, str) else None
                        except json.JSONDecodeError:
                            continue
                        kind = (env or {}).get("kind")
                        if kind == "notify":
                            asyncio.create_task(self._handle_notify(env))
                        elif kind == "shutdown":
                            log.info("%s: shutdown frame received; standing down", self.name)
                            raise GiveUp("gateway requested shutdown")
                        elif kind:
                            log.debug("%s: ignored inbound kind=%s", self.name, kind)
                finally:
                    reporting.cancel()
                    if self._control_ws is ws:
                        self._control_ws = None
                    # An idle socket that stayed up is a confirmed link even with no frame.
                    if state is not None and monotonic() - opened >= _STABLE_LINK_S:
                        state["last_up"] = monotonic()
        except ConnectionClosed as exc:
            # 4409: a live incumbent holds the lease. 4404: the service id is unknown.
            code = exc.rcvd.code if exc.rcvd is not None else None
            if code in (4409, 4404):
                raise GiveUp(f"control WS closed with code {code}") from exc
            raise
        except InvalidStatus as exc:
            # An unknown id is refused before accept, which the client sees as 403; a live
            # incumbent as 409.
            status_code = getattr(exc.response, "status_code", None)
            if status_code in (403, 409):
                raise GiveUp(f"control WS upgrade rejected ({status_code})") from exc
            raise

    async def _handle_notify(self, env: dict[str, Any]) -> None:
        try:
            await self._dispatch(str(env.get("fn")), env.get("args") or {}, env.get("caller") or {})
        except Exception as exc:  # noqa: BLE001
            log.warning("%s: notify %s failed: %s", self.name, env.get("fn"), exc)

    # -- registration + reconnect loop ------------------------------------

    async def _register(self, hub_url: str) -> str:
        payload: dict[str, Any] = {
            "name": self.name,
            "pid": os.getpid(),
            "start": self.start_cmd,
            "cwd": os.getcwd(),
            "socket": str(self.socket),
            "key": mesh.plugin_key().public(),
            "build": self.build,
            "sdk": _sdk_version(),
        }
        if self.mount:
            payload["mount"] = self.mount
        # A service the gateway does not spawn proves itself with a token file (R99).
        headers = {}
        if token_file := os.environ.get("AWM_HUB_TOKEN_FILE"):
            with open(token_file) as f:
                headers["X-Awm-Service-Token"] = f.read().strip()
        async with httpx.AsyncClient(verify=False, timeout=15) as cli:
            r = await cli.post(f"{hub_url}/hub/service/register", json=payload, headers=headers)
            if r.status_code == 409:
                raise GiveUp(f"register rejected (409): {r.text}")
            r.raise_for_status()
        data = r.json()
        try:
            from awm import config as _config

            _config.set_canonical_workspace(data.get("canonical_workspace"))
        except Exception:  # noqa: BLE001
            pass
        return data["service_id"]

    async def _run_target(self, hub_url: str, sid: str) -> None:
        """Register and serve forever, redialing with backoff until the give-up deadline.

        A self-minted sid (empty at start) is dropped on every disconnect so the next loop
        re-registers and meets a live incumbent's 409; a gateway-assigned sid is kept.
        The deadline counts from the first failure of the current outage.
        """
        name = self.name
        backoff = 1.0
        self_minted = not sid
        state: dict[str, float | None] = {"last_up": monotonic(), "down_since": None}
        while True:
            try:
                if not sid:
                    sid = await self._register(hub_url)
                    log.info("%s: registered service_id=%s", name, sid)
                await self._serve(hub_url, sid, name=name, state=state)
                state["last_up"] = monotonic()
                backoff = 1.0
            except GiveUp as exc:
                log.info("%s: giving up: %s", name, exc)
                return
            except Exception as exc:
                now = monotonic()
                down_since = state["down_since"]
                if down_since is None or state["last_up"] > down_since:
                    state["down_since"] = down_since = now
                    backoff = 1.0
                if now - down_since > _RECONNECT_DEADLINE_S:
                    log.warning("%s: gateway unreachable for >%.0fs; exiting", name, _RECONNECT_DEADLINE_S)
                    return
                log.warning("%s: control WS lost (%s); retry in %.1fs", name, exc, backoff)
                await asyncio.sleep(backoff)
                backoff = min(backoff * 2, 30.0)
            finally:
                if self_minted:
                    sid = ""

    async def run(self) -> None:
        """Listen, then register and serve until told to stand down. Reads ``AWM_HUB_URL``
        (required) and ``AWM_SERVICE_ID`` (set by the gateway on respawn)."""
        ServiceAdapter.current = self
        self.loop = asyncio.get_running_loop()
        hub_url = os.environ.get("AWM_HUB_URL", "").rstrip("/")
        if not hub_url:
            raise RuntimeError("AWM_HUB_URL not set; cannot reach the gateway")
        await self._listen()
        loops = [self._run_target(hub_url, os.environ.get("AWM_SERVICE_ID", ""))]
        # Initialisation runs alongside registration, never before it: "not ready" must mean
        # broken, and inbound exchanges buffer on ``_await_init``.
        self._init_started = True
        if self.on_start is not None:
            loops.append(self._run_init())
        else:
            self._init_done.set()
        try:
            await asyncio.gather(*loops)
        finally:
            self._server.close()
            self.socket.unlink(missing_ok=True)
