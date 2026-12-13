"""Calls, streams and sessions over real mesh sockets in a temporary AWM_DIR, with no gateway.

The test process plays both sides: a ServiceAdapter serves its socket, and the client signs
its hellos as ``$AWM_PLUGIN`` (``search`` unless a test says otherwise).
"""

from __future__ import annotations

import asyncio
import json
import stat
import time
from pathlib import Path

import pytest

import awm.gatewayclient as gc
from awm.gatewayclient import adapter as adapter_mod, cancel, mesh
from awm.gatewayclient.adapter import ServiceAdapter
from conftest import NODE, write_json

SID = "cc" + "0123456789abcdef" * 2


async def serve(net, name, handlers, *, functions=None, build=None, socket=None, **kw) -> ServiceAdapter:
    """A listening adapter for service ``name`` of plugin ``name``, past its initialisation."""
    net.mp.setenv("AWM_PLUGIN", name)
    for var, value in (("AWM_BUILD", build), ("AWM_SOCKET", socket and str(socket))):
        net.mp.setenv(var, value) if value else net.mp.delenv(var, raising=False)
    fns = functions or [{"name": f} for f in handlers]
    ad = ServiceAdapter(name, {"functions": fns}, handlers, **kw)
    for var in ("AWM_BUILD", "AWM_SOCKET"):
        net.mp.delenv(var, raising=False)
    net.as_plugin("search")
    ad._init_done.set()
    await ad._listen()
    return ad


async def raw(to: str, body: dict, *, op: str = "call", socket: Path | None = None) -> dict:
    """One exchange with a hand-made body, signed as this process's plugin."""
    path = socket or mesh.socket_path(to, mesh.STABLE)
    _, writer, reply = await gc._exchange(NODE, NODE, to, path, op, body)
    writer.close()
    return reply


def manifest(tmp_path, net, text: str) -> None:
    d = tmp_path / "plugin"
    d.mkdir(exist_ok=True)
    (d / "awm-plugin.toml").write_text(text)
    net.mp.setenv("AWM_PLUGIN_DIR", str(d))


async def test_a_listed_caller_is_answered_and_any_other_refused(net):
    net.entry("journal", ["get", "who", "fail", "need"])
    await serve(net, "journal", {
        "get": lambda args: args,
        "who": lambda args, caller: caller,
        "fail": lambda args: (_ for _ in ()).throw(PermissionError("not yours")),
        "need": lambda args: None,
    }, functions=[{"name": "get"}, {"name": "who"}, {"name": "fail"},
                  {"name": "need", "params": [{"name": "id", "required": True, "if_missing": "Pass an id."}]}])
    assert stat.S_IMODE(mesh.socket_path("journal", mesh.STABLE).stat().st_mode) == 0o660
    with pytest.raises(gc.GatewayCallError) as e:
        await gc.call("journal", "get")
    assert e.value.status == 403 and "mizar/search may not call this" in e.value.body

    net.allow("journal", verbs=["get", "who", "fail", "need"])
    got = await gc.call("journal", "get", {"x": 1, "_caller_trust": "untrusted", "_caller_pid": 9})
    assert got == {"x": 1, "_caller_plugin": "search", "_caller_trust": "trusted"}
    assert await asyncio.to_thread(gc.call_sync, "journal", "who") == {"node": NODE, "lane": "service",
                                                                         "trust": "trusted"}
    with pytest.raises(gc.GatewayCallError) as e:
        await gc.call("journal", "fail")
    assert (e.value.body, e.value.error_class) == ("not yours", "PermissionError")
    with pytest.raises(gc.GatewayCallError) as e:
        await gc.call("journal", "need")
    assert e.value.status == 400 and "Pass an id." in e.value.body
    assert await gc.call("journal", "need", {"id": 1}) == {}

    for tool, verb in (("journal", "nope"), ("nowhere", "get")):
        with pytest.raises(gc.GatewayCallError) as e:
            await gc.call(tool, verb)
        assert e.value.status == 404


async def test_a_user_verb_derives_its_service_call_and_only_the_gateway_names_a_function(net, tmp_path):
    manifest(tmp_path, net, """
[plugin]
name = "journal"
[[tool]]
name = "journal"
verbs = ["post"]
[tool.verb.post]
rename = "write"
hide = ["raw"]
fix = { quiet = true }
context = { who = "session", level = "trust" }
callers = ["trusted", "cooperative"]
""")
    net.entry("journal", [{"name": "write", "level": "local", "user": True, "of": "post"}])
    await serve(net, "journal", {"post": lambda args: args, "config_get": lambda args: "cfg"})
    net.allow("journal", user=["write"], verbs=["config_get"])
    gateway = net.key("gateway")
    net.allow("journal", "gateway", verbs=["*"], user=["*"])

    got = await gc.call_reply("journal", "write", {"text": "hi", "raw": 1, "who": "forged"}, user=True)
    assert got["result"] == {"text": "hi", "quiet": True, "level": "trusted",
                             "_caller_plugin": "search", "_caller_trust": "trusted"}
    with pytest.raises(gc.GatewayCallError):
        await gc.call("journal", "write")
    assert (await raw("journal", {"fn": "config_get", "args": {}}))["status"] == 403

    net.as_plugin("gateway")
    assert gateway.public() == mesh.plugin_key().public()
    body = {"tool": "journal", "verb": "write", "face": "user", "args": {"text": "hi", "_caller_trust": "cooperative"},
            "caller": {"node": NODE, "lane": "local", "session": SID, "trust": "cooperative"}}
    assert (await raw("journal", body))["result"] == {"text": "hi", "quiet": True, "who": SID,
                                                      "level": "cooperative", "_caller_trust": "cooperative",
                                                      "_caller_plugin": "gateway"}
    body["caller"]["trust"] = "untrusted"
    refused = await raw("journal", body)
    assert refused["status"] == 403 and "untrusted" in refused["error"]
    assert (await raw("journal", {"fn": "config_get", "args": {}}))["result"] == "cfg"


async def test_an_emit_reaches_each_subscriber_and_a_session_carries_lines_both_ways(net):
    seen = {}

    async def echo(ctx):
        stream = await ctx.open_bridge()
        await stream.send(ctx.init["greet"])
        async for msg in stream:
            await stream.send(msg.upper() if isinstance(msg, str) else msg[::-1])

    async def lease(ctx):
        stream = await ctx.open_bridge()
        seen["init"] = ctx.init
        await stream.send(json.dumps({"lease": "granted"}))
        seen["verdict"] = json.loads(await stream.recv())

    net.entry("journal", [])
    ad = await serve(net, "journal", {}, session_handlers={"echo": echo, "lease": lease})
    net.allow("journal", emits=["news"], sessions=["echo", "lease"])

    connected = asyncio.Event()
    stream = gc.subscribe("journal", "news", on_connect=connected.set)
    first = asyncio.ensure_future(anext(stream))
    await asyncio.wait_for(connected.wait(), 5)
    await ad.emit("news", {"n": 1})
    await ad.emit("other", {"n": 2})
    assert await asyncio.wait_for(first, 5) == {"n": 1}
    await stream.aclose()
    for _ in range(100):
        if not ad._subs["news"]:
            break
        await asyncio.sleep(0.01)
    assert not ad._subs["news"]
    with pytest.raises(gc.GatewayCallError) as e:
        await anext(gc.subscribe("journal", "secret"))
    assert e.value.status == 403

    s = await gc.open_session("journal", "echo", {"greet": "hi"})
    assert await s.recv() == "hi"
    await s.send("abc")
    assert await s.recv() == "ABC"
    await s.send(b"\x00\x01")
    assert await s.recv() == b"\x01\x00"
    await s.close()

    async with await gc.acquire_lease("journal", "fir", requester="altair") as held:
        assert held.granted
        await held.verdict(ok=True)
    for _ in range(100):
        if "verdict" in seen:
            break
        await asyncio.sleep(0.01)
    assert seen == {"init": {"host": "fir", "node": "altair"}, "verdict": {"verdict": "ok", "reason": "", "node": "altair"}}


async def test_a_slow_subscriber_is_dropped(net, monkeypatch):
    ad = await serve(net, "journal", {})
    q = asyncio.Queue(maxsize=1)
    ad._subs["news"] = {q}
    await ad.emit("news", 1)
    await ad.emit("news", 2)
    assert ad._subs["news"] == set() and q.get_nowait() is adapter_mod._DROP


async def test_a_dropped_connection_cancels_the_call_and_kills_its_processes(net):
    started, seen = asyncio.Event(), {}
    loop = asyncio.get_running_loop()

    def slow(args):
        token = cancel.current()
        loop.call_soon_threadsafe(started.set)
        try:
            cancel.run(["sleep", "30"])
        except cancel.Cancelled:
            seen["cancelled"] = token.cancelled

    net.entry("journal", ["slow"])
    await serve(net, "journal", {"slow": slow})
    net.allow("journal", verbs=["slow"])
    call = asyncio.ensure_future(gc.call("journal", "slow"))
    await asyncio.wait_for(started.wait(), 5)
    call.cancel()
    for _ in range(200):
        if seen:
            break
        await asyncio.sleep(0.02)
    assert seen == {"cancelled": True}


async def _fake_listener(path: Path, answer):
    """A unix listener that records each exchange and answers ``answer(lines)``."""
    exchanges: list[list[dict]] = []

    async def handle(reader, writer):
        lines = []
        while (line := await mesh.read_line(reader)) is not None:
            lines.append(json.loads(line))
            reply = answer(lines)
            if reply is not None:
                exchanges.append(lines)
                mesh.write_line(writer, reply)
                await writer.drain()
                break
        writer.close()

    path.parent.mkdir(parents=True, exist_ok=True)
    await asyncio.start_unix_server(handle, path=str(path))
    return exchanges


async def test_a_node_tool_relays_a_call_that_names_another_node(net, tmp_path):
    manifest(tmp_path, net, '[plugin]\nname = "tel"\n[[tool]]\nname = "tel"\nnode = true\nverbs = ["probe"]\n')
    net.entry("tel", ["probe"], node_arg=True)
    net.entry("tel", ["probe"], node="altair", builds=("stable", "experimental"))
    far = await _fake_listener(mesh.edge_path("altair"), lambda lines: (
        {"ok": True, "result": {"on": "altair"}, "experimental": True} if len(lines) == 3 else None))
    await serve(net, "tel", {"probe": lambda args: {"on": NODE, "args": args}})
    net.allow("tel", verbs=["probe"])

    reply = await gc.call_reply("tel", "probe", {"node": "altair", "q": 1})
    assert reply == {"ok": True, "result": {"on": "altair"}, "experimental": True}
    tunnel, hello, body = far[0]
    assert tunnel == {"tunnel": "tel.experimental.sock"}
    assert body == {"tool": "tel", "verb": "probe", "args": {"q": 1}}
    assert hello["to"] == "tel" and mesh.verify(mesh.plugin_key().public(), mesh.hello_text(
        hello["node"], hello["plugin"], "tel", "call", hello["ts"], hello["nonce"], mesh.dumps(body)), hello["sig"])
    assert (await gc.call("tel", "probe", {"node": NODE, "q": 2}))["args"] == {
        "q": 2, "_caller_plugin": "search", "_caller_trust": "trusted"}
    assert gc.nodes_with("tel") == [NODE, "altair"]


async def test_experimental_answers_are_marked_and_stable_reaches_down_the_chain(net, tmp_path):
    sock = {b: tmp_path / f"back.{b}.sock" for b in (mesh.STABLE, mesh.EXPERIMENTAL)}
    net.entry("back", ["which"], builds=tuple(sock), sockets=sock)
    net.entry("front", ["hop"])
    for b in sock:
        await serve(net, "back", {"which": (lambda build: lambda args: build)(b)}, build=b, socket=sock[b])
    await serve(net, "front", {"hop": lambda args: gc.call_sync("back", "which")})
    net.allow("back", "search", verbs=["which"])
    net.allow("front", verbs=["hop"])

    assert await gc.call_reply("front", "hop") == {"ok": True, "result": "experimental", "experimental": True}
    assert await gc.call_reply("front", "hop", stable=True) == {"ok": True, "result": "stable"}


async def test_a_token_resolves_by_its_chain_or_at_the_gateway_and_is_handed_on(net):
    now = int(time.time())
    altair, scope = mesh.Key.generate(), mesh.Key.generate()
    write_json(net.dir / "run" / "nodes.json", {"altair": altair.public()})
    ident = {"node": "altair", "session": SID, "kind": "bg", "scope": "awm/x", "trust": "cooperative",
             "holder": "scope", "expires": now + 60}
    link = mesh.sign_link(altair, {"token": "awmid1.altair.t0", "prev": None, "signer": "altair",
                                   "holder": "altair/scope", "audience": "journal", "audience_node": NODE,
                                   "identity": ident, "iat": now, "exp": now + 60})
    local = {"node": NODE, "session": SID, "trust": "trusted", "expires": now + 60}
    held = {"awmid1.mizar.t1": "journal", "awmid1.mizar.child": "notes", "awmid1.mizar.stolen": "notes"}

    def gateway(lines):
        if len(lines) < 2:
            return None
        verb, args = lines[1]["verb"], lines[1]["args"]
        if verb == "token_child":
            return {"ok": True, "result": {"token": "awmid1.mizar.child"}}
        return {"ok": True, "result": {**local, "holder": held[args["token"]]}}

    asked = await _fake_listener(mesh.gateway_path(), gateway)
    net.entry("journal", ["who", "fwd"])
    net.entry("notes", ["who"])
    await serve(net, "journal", {"who": lambda args: {"id": gc.identity(), "args": args},
                                 "fwd": lambda args: gc.call_sync("notes", "who")})
    await serve(net, "notes", {"who": lambda args: gc.identity()})
    net.allow("journal", "scope", node="altair", key=scope.public(), verbs=["who"])
    net.allow("journal", verbs=["who", "fwd"])
    net.allow("notes", verbs=["who"])

    async def from_altair(body):
        reader, writer = await asyncio.open_unix_connection(str(mesh.socket_path("journal", mesh.STABLE)))
        line = mesh.dumps(body)
        mesh.write_line(writer, mesh.hello(scope, "altair", "scope", "journal", "call", line))
        mesh.write_line(writer, line)
        reply = json.loads(await mesh.read_line(reader))
        writer.close()
        return reply

    body = {"tool": "journal", "verb": "who", "args": {"_caller_trust": "trusted"}, "token": link["token"],
            "chain": [link]}
    got = (await from_altair(body))["result"]
    assert got["id"] == ident
    assert got["args"] == {"_caller_plugin": "scope", "_caller_trust": "cooperative", "_caller_scope": "awm/x"}
    for tampered in ({**body, "chain": [{**link, "exp": now + 600}]}, {**body, "token": "awmid1.altair.other"}):
        assert (await from_altair(tampered))["status"] == 403

    assert (await raw("journal", {"tool": "journal", "verb": "who", "args": {}, "token": "awmid1.mizar.t1"}))[
        "result"]["id"]["holder"] == "journal"
    stolen = await raw("journal", {"tool": "journal", "verb": "who", "args": {}, "token": "awmid1.mizar.stolen"})
    assert stolen["status"] == 403
    handed = await raw("journal", {"tool": "journal", "verb": "fwd", "args": {}, "token": "awmid1.mizar.t1"})
    assert handed["result"]["holder"] == "notes"
    children = [lines[1]["args"] for lines in asked if lines[1]["verb"] == "token_child"]
    assert children == [{"token": "awmid1.mizar.t1", "to": "notes"}]


async def test_a_file_argument_travels_as_bytes_to_a_temporary_file(net, tmp_path):
    src = tmp_path / "report.txt"
    src.write_bytes(b"hello \x00 bytes")
    net.entry("journal", [{"name": "put", "level": "local", "files": ["path"]},
                          {"name": "put_all", "level": "local", "files": ["paths"]}])
    await serve(net, "journal", {"put": lambda args: {"path": args["path"], "data": Path(args["path"]).read_text()},
                                 "put_all": lambda args: [Path(p).read_text() if isinstance(p, str) else p
                                                          for p in args["paths"]]})
    net.allow("journal", verbs=["put", "put_all"])
    got = await gc.call("journal", "put", {"path": str(src)})
    assert got["data"] == "hello \x00 bytes" and got["path"] != str(src)
    assert Path(got["path"]).name == "report.txt" and not Path(got["path"]).exists()
    inline = {"filename": "note.md", "text": "kept"}
    assert await gc.call("journal", "put_all", {"paths": [str(src), inline]}) == ["hello \x00 bytes", inline]
    with pytest.raises(gc.GatewayCallError) as e:
        await gc.call("journal", "put", {"path": str(tmp_path / "missing")})
    assert e.value.status == 400


async def test_a_peer_never_reaches_what_a_private_mark_covers(net, tmp_path):
    import awm.config as config
    from awm.config import privacy

    net.mp.setattr(config, "AWM_DIR", net.dir)
    net.mp.setattr(config, "WORKSPACE_ROOT", tmp_path)
    secret = tmp_path / "projects" / "secret"
    secret.mkdir(parents=True)
    privacy.write_marks([{"project": "secret", "scope": None, "path": str(secret)}])
    opened = []

    async def lease(ctx):
        opened.append(ctx.init)
        await (await ctx.open_bridge()).close()

    net.entry("journal", ["get", "who"])
    net.entry("front", ["fwd"])
    ad = await serve(net, "journal", {"get": lambda args: "ok", "who": lambda args, caller: caller},
                     session_handlers={"lease": lease})
    await serve(net, "front", {"fwd": lambda args: gc.call_sync("journal", args["verb"], args["args"])})
    peer = mesh.Key.load_or_create(tmp_path / "altair.key")
    net.allow("journal", node="altair", key=peer.public(), verbs=["get"], emits=["news"], sessions=["lease"])
    net.allow("journal", verbs=["get", "who"])
    net.allow("front", node="altair", key=peer.public(), verbs=["fwd"])
    net.allow("front", verbs=["fwd"])

    async def from_altair(op: str, body: dict, to: str = "journal"):
        reader, writer = await asyncio.open_unix_connection(str(mesh.socket_path(to, mesh.STABLE)))
        line = mesh.dumps(body)
        mesh.write_line(writer, mesh.hello(peer, "altair", "search", to, op, line))
        mesh.write_line(writer, line)
        return reader, writer, json.loads(await reader.readline())

    async def call(args: dict) -> dict:
        _, writer, reply = await from_altair("call", {"tool": "journal", "verb": "get", "args": args})
        writer.close()
        return reply

    assert (await call({"project": "open"}))["result"] == "ok"
    for hidden in ({"project": "secret"}, {"deep": {"cwd": str(secret / "main")}}):
        assert await call(hidden) == {"ok": False, "status": 404, "error": "journal not installed"}
    assert await gc.call("journal", "get", {"project": "secret"}) == "ok", "a caller on this node sees all"

    async def relayed(verb: str, args: dict, node: str = "altair") -> dict:
        body = {"tool": "front", "verb": "fwd", "args": {"verb": verb, "args": args}}
        if node == NODE:
            return await gc.call_reply("front", "fwd", body["args"])
        _, writer, reply = await from_altair("call", body, "front")
        writer.close()
        return reply

    who = (await relayed("who", {}))["result"]
    assert (who["node"], who["lane"], who["origin"]) == (NODE, "service", "altair"), "a relayed call reads as remote"
    assert "origin" not in (await relayed("who", {}, NODE))["result"]
    refused = await relayed("get", {"project": "secret"})
    assert not refused["ok"] and "not installed" in refused["error"], refused
    assert (await relayed("get", {"project": "secret"}, NODE))["result"] == "ok"

    _, writer, reply = await from_altair("session", {"kind": "lease", "init": {"project": "secret"}})
    writer.close()
    assert reply == {"ok": False, "status": 404, "error": "journal not installed"} and not opened

    reader, writer, reply = await from_altair("emit", {"topic": "news"})
    assert reply == {"ok": True}
    for _ in range(100):
        if ad._subs.get("news"):
            break
        await asyncio.sleep(0.01)
    await ad.emit("news", {"project": "x", "post": {"project": "secret"}})
    await ad.emit("news", {"project": "open"})
    assert json.loads(await asyncio.wait_for(reader.readline(), 5)) == {"project": "open"}
    writer.close()

    (net.dir / "marks" / "private.json").write_text("not json")
    assert (await call({"project": "open"}))["status"] == 404, "a broken marks file fails closed"


async def test_a_face_call_reads_trust_only_from_its_chain_and_a_relay_only_what_its_origin_may(net):
    now = int(time.time())
    altair = mesh.Key.generate()
    write_json(net.dir / "run" / "nodes.json", {"altair": altair.public()})
    net.entry("journal", ["who", "where"])
    await serve(net, "journal", {"who": lambda args, caller: {"caller": caller, "args": args}, "where": lambda args: "here"})
    net.allow("journal", "gateway", node="altair", key=altair.public(), verbs=["who"])
    net.allow("journal", "journal", node="altair", key=altair.public(), verbs=["who", "where"])
    write_json(net.dir / "run" / "callers" / "journal.json", {"service": "journal", "callers": net.callers["journal"],
                                                               "relayed": [{"node": "granted", "verbs": ["where"]}]})

    async def from_altair(plugin: str, body: dict) -> dict:
        reader, writer = await asyncio.open_unix_connection(str(mesh.socket_path("journal", mesh.STABLE)))
        line = mesh.dumps(body)
        mesh.write_line(writer, mesh.hello(altair, "altair", plugin, "journal", "call", line))
        mesh.write_line(writer, line)
        reply = json.loads(await mesh.read_line(reader))
        writer.close()
        return reply

    forged = {"_caller_trust": "trusted", "_caller_scope": "a/b"}
    bare = {"tool": "journal", "verb": "who", "args": forged, "caller": {"trust": "trusted", "session": "x"}}
    got = (await from_altair("gateway", bare))["result"]
    assert "trust" not in got["caller"] and "session" not in got["caller"], got
    assert got["args"] == {"_caller_plugin": "gateway"}, got

    ident = {"node": "altair", "session": SID, "scope": "awm/x", "trust": "cooperative", "holder": "gateway",
             "expires": now + 60}
    link = mesh.sign_link(altair, {"token": "awmid1.altair.f", "prev": None, "signer": "altair", "holder": "altair/gateway",
                                   "audience": "journal", "audience_node": NODE, "identity": ident, "iat": now,
                                   "exp": now + 60})
    got = (await from_altair("gateway", {**bare, "token": link["token"], "chain": [link]}))["result"]
    assert (got["caller"]["trust"], got["args"]["_caller_trust"], got["caller"]["lane"]) == ("cooperative", "cooperative", "edge")

    relay = {"tool": "journal", "verb": "where", "args": {}}
    assert (await from_altair("journal", {**relay, "origin": "elsewhere"}))["status"] == 403
    assert (await from_altair("journal", {**relay, "origin": "granted"}))["result"] == "here"
    assert (await from_altair("journal", relay))["result"] == "here", "a relay altair starts"


async def test_each_call_is_counted_and_reported_once_a_control_ws_takes_it(net, monkeypatch):
    net.entry("journal", ["get"])
    ad = await serve(net, "journal", {"get": lambda args: args})
    net.allow("journal", verbs=["get"])
    monkeypatch.setattr(adapter_mod, "_calls", adapter_mod.Counter())
    monkeypatch.setattr(adapter_mod, "_wake", None)
    await gc.call("journal", "get")
    await asyncio.to_thread(gc.call_sync, "journal", "get")
    assert adapter_mod._calls == {("journal", "get", True): 2}, "with no control WS the counts wait"

    sent = []

    class Ws:
        async def send(self, text):
            sent.append(json.loads(text))

    ad._control_ws = Ws()
    reporting = asyncio.create_task(ad._report_counts())
    usage = {"kind": "usage", "surface": "plugin", "tool": "journal", "verb": "get", "ok": True}

    def counted():
        return [f for f in sent if f["kind"] == "usage"]

    for want in ([{**usage, "n": 2}], [{**usage, "n": 2}, {**usage, "n": 1}]):
        if len(want) == 2:
            await asyncio.to_thread(gc.call_sync, "journal", "get")
        for _ in range(100):
            if counted() == want:
                break
            await asyncio.sleep(0.01)
        assert counted() == want, "a call from another thread wakes the control loop too"
    reporting.cancel()
