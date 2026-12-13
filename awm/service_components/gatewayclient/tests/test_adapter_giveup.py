"""Service-side give-up tests for ``ServiceAdapter`` (lifecycle plan T2).

The adapter's run loop must exit cleanly (``return`` → process exits 0, no
retry) on three stand-down signals — a 409 register reject, a terminal control
WS close (4409 lease-held / 4404 unknown), and an in-band ``shutdown`` frame —
and must also give up after the reconnect deadline once the gateway is gone for
good. A bare transient blip must keep retrying.

These drive the real ``_register`` / ``_serve`` / ``run`` against fakes (no
gateway, no sockets), so they stay sync (the dist carries no pytest-asyncio
config — async work is driven via ``asyncio.run``).
"""

from __future__ import annotations

import asyncio

import httpx
import pytest
from websockets.exceptions import ConnectionClosed, InvalidStatus
from websockets.frames import Close

from awm.gatewayclient import adapter as adapter_mod
from awm.gatewayclient.adapter import GiveUp, ServiceAdapter


# ---------------------------------------------------------------------------
# Fakes
# ---------------------------------------------------------------------------


class FakeWS:
    """Minimal async-iterable WS. Yields ``frames`` then either raises
    ``raise_on_end`` (e.g. a ConnectionClosed) or stops iteration."""

    def __init__(self, frames=None, raise_on_end=None):
        self._frames = list(frames or [])
        self._raise_on_end = raise_on_end
        self.sent: list[str] = []

    async def send(self, data):
        self.sent.append(data)

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self._frames:
            return self._frames.pop(0)
        if self._raise_on_end is not None:
            raise self._raise_on_end
        raise StopAsyncIteration


class FakeConnect:
    """Async context manager standing in for ``websockets.connect(...)``.
    If ``raise_on_enter`` is set, raises it on ``__aenter__`` (upgrade fail)."""

    def __init__(self, ws=None, raise_on_enter=None):
        self._ws = ws
        self._raise_on_enter = raise_on_enter

    async def __aenter__(self):
        if self._raise_on_enter is not None:
            raise self._raise_on_enter
        return self._ws

    async def __aexit__(self, *exc):
        return False


class FakeResp:
    def __init__(self, status_code, text="", payload=None):
        self.status_code = status_code
        self.text = text
        self._payload = payload

    def json(self):
        return self._payload

    def raise_for_status(self):
        if self.status_code >= 400:
            raise httpx.HTTPStatusError(
                "err", request=httpx.Request("POST", "http://x"),
                response=httpx.Response(self.status_code),
            )


class FakeClient:
    def __init__(self, resp):
        self._resp = resp

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        return False

    async def post(self, url, json=None, headers=None):
        self.headers = headers or {}
        self.payload = json
        return self._resp


def _adapter() -> ServiceAdapter:
    return ServiceAdapter("svc-x", {"functions": []}, {})


def _register(a: ServiceAdapter, hub_url: str):
    return a._register(hub_url)


# ---------------------------------------------------------------------------
# _register: 409 → GiveUp; 2xx → service_id; other 4xx → retryable
# ---------------------------------------------------------------------------


def test_register_409_raises_giveup(monkeypatch):
    monkeypatch.setattr(adapter_mod.httpx, "AsyncClient",
                        lambda *a, **k: FakeClient(FakeResp(409, text="dup")))
    with pytest.raises(GiveUp):
        asyncio.run(_register(_adapter(), "http://hub"))


def test_register_2xx_returns_service_id(monkeypatch):
    monkeypatch.setattr(
        adapter_mod.httpx, "AsyncClient",
        lambda *a, **k: FakeClient(FakeResp(200, payload={"service_id": "sid-7"})))
    sid = asyncio.run(_register(_adapter(), "http://hub"))
    assert sid == "sid-7"


def test_register_sends_the_service_token(monkeypatch, tmp_path):
    client = FakeClient(FakeResp(200, payload={"service_id": "sid-8"}))
    monkeypatch.setattr(adapter_mod.httpx, "AsyncClient", lambda *a, **k: client)
    token = tmp_path / "svc.token"
    token.write_text("s3cret\n")
    monkeypatch.setenv("AWM_HUB_TOKEN_FILE", str(token))
    assert asyncio.run(_register(_adapter(), "http://hub")) == "sid-8"
    assert client.headers == {"X-Awm-Service-Token": "s3cret"}


def test_register_carries_the_mount_only_when_set(monkeypatch):
    client = FakeClient(FakeResp(200, payload={"service_id": "sid-9"}))
    monkeypatch.setattr(adapter_mod.httpx, "AsyncClient", lambda *a, **k: client)
    asyncio.run(_register(_adapter(), "http://hub"))
    assert "mount" not in client.payload and "overlay" not in client.payload
    mounted = ServiceAdapter("svc-x", {"functions": []}, {}, mount="http://127.0.0.1:4321")
    asyncio.run(_register(mounted, "http://hub"))
    assert client.payload["mount"] == "http://127.0.0.1:4321"


def test_register_names_the_socket_key_build_and_sdk(monkeypatch, awm_dir):
    client = FakeClient(FakeResp(200, payload={"service_id": "sid-9"}))
    monkeypatch.setattr(adapter_mod.httpx, "AsyncClient", lambda *a, **k: client)
    monkeypatch.setenv("AWM_BUILD", "experimental")
    monkeypatch.setenv("AWM_PLUGIN_KEY_FILE", str(awm_dir / "k.key"))
    asyncio.run(_register(_adapter(), "http://hub"))
    p = client.payload
    assert p["socket"] == str(awm_dir / "run" / "sock" / "svc-x.experimental.sock")
    assert p["build"] == "experimental" and p["sdk"]
    assert p["key"] == adapter_mod.mesh.Key.load_or_create(awm_dir / "k.key").public()


def test_register_500_is_retryable_not_giveup(monkeypatch):
    monkeypatch.setattr(adapter_mod.httpx, "AsyncClient",
                        lambda *a, **k: FakeClient(FakeResp(500)))
    # Not a GiveUp — raise_for_status surfaces a transient HTTP error instead.
    with pytest.raises(httpx.HTTPStatusError):
        asyncio.run(_register(_adapter(), "http://hub"))


# ---------------------------------------------------------------------------
# _serve: terminal closes → GiveUp; transient close → re-raise; shutdown frame
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("code", [4409, 4404])
def test_serve_terminal_close_raises_giveup(monkeypatch, code):
    ws = FakeWS(raise_on_end=ConnectionClosed(Close(code, ""), None))
    monkeypatch.setattr(adapter_mod.websockets, "connect",
                        lambda *a, **k: FakeConnect(ws=ws))
    with pytest.raises(GiveUp):
        asyncio.run(_adapter()._serve("http://hub", "sid"))


def test_serve_transient_close_reraises(monkeypatch):
    # 1006 abnormal closure is transient — _serve must NOT swallow it as GiveUp.
    ws = FakeWS(raise_on_end=ConnectionClosed(Close(1006, ""), None))
    monkeypatch.setattr(adapter_mod.websockets, "connect",
                        lambda *a, **k: FakeConnect(ws=ws))
    with pytest.raises(ConnectionClosed):
        asyncio.run(_adapter()._serve("http://hub", "sid"))


def test_serve_upgrade_409_raises_giveup(monkeypatch):
    resp = httpx.Response(409)
    monkeypatch.setattr(
        adapter_mod.websockets, "connect",
        lambda *a, **k: FakeConnect(raise_on_enter=InvalidStatus(resp)))
    with pytest.raises(GiveUp):
        asyncio.run(_adapter()._serve("http://hub", "sid"))


def test_serve_upgrade_403_raises_giveup(monkeypatch):
    # The gateway closes an unknown service_id pre-accept (close 4404), which
    # the websockets client surfaces as an HTTP 403 on the upgrade. A base
    # reconnecting by a stale sid must treat that as a stand-down, not a blip.
    resp = httpx.Response(403)
    monkeypatch.setattr(
        adapter_mod.websockets, "connect",
        lambda *a, **k: FakeConnect(raise_on_enter=InvalidStatus(resp)))
    with pytest.raises(GiveUp):
        asyncio.run(_adapter()._serve("http://hub", "sid"))


def test_serve_upgrade_other_status_reraises(monkeypatch):
    # A non-terminal upgrade status (e.g. 503 service-unavailable while the
    # gateway is still booting) is transient — must NOT be swallowed as GiveUp.
    resp = httpx.Response(503)
    monkeypatch.setattr(
        adapter_mod.websockets, "connect",
        lambda *a, **k: FakeConnect(raise_on_enter=InvalidStatus(resp)))
    with pytest.raises(InvalidStatus):
        asyncio.run(_adapter()._serve("http://hub", "sid"))


# ---------------------------------------------------------------------------
# _serve: _last_up is refreshed only by a confirmed inbound frame
# ---------------------------------------------------------------------------


def test_serve_bare_connect_does_not_refresh_last_up(monkeypatch):
    # Gateway accepted then immediately closed with no frames (flap / replaced
    # mid-handshake). The per-loop state["last_up"] must NOT be refreshed, so the
    # give-up deadline keeps counting down rather than resetting on every flap.
    ws = FakeWS(raise_on_end=ConnectionClosed(Close(1006, ""), None))
    monkeypatch.setattr(adapter_mod.websockets, "connect",
                        lambda *a, **k: FakeConnect(ws=ws))
    monkeypatch.setattr(adapter_mod, "monotonic", lambda: 1000.0)
    state = {"last_up": -999.0}
    with pytest.raises(ConnectionClosed):
        asyncio.run(_adapter()._serve("http://hub", "sid", state=state))
    assert state["last_up"] == -999.0  # untouched by a frameless connect


def test_serve_inbound_frame_refreshes_last_up(monkeypatch):
    # A real inbound frame confirms the handshake → state["last_up"] advances.
    ws = FakeWS(frames=['{"kind": "noop"}'],
                raise_on_end=ConnectionClosed(Close(1006, ""), None))
    monkeypatch.setattr(adapter_mod.websockets, "connect",
                        lambda *a, **k: FakeConnect(ws=ws))
    monkeypatch.setattr(adapter_mod, "monotonic", lambda: 1000.0)
    state = {"last_up": -999.0}
    with pytest.raises(ConnectionClosed):
        asyncio.run(_adapter()._serve("http://hub", "sid", state=state))
    assert state["last_up"] == 1000.0  # advanced by the confirmed frame


def test_serve_shutdown_frame_raises_giveup(monkeypatch):
    ws = FakeWS(frames=['{"kind": "shutdown"}'])
    monkeypatch.setattr(adapter_mod.websockets, "connect",
                        lambda *a, **k: FakeConnect(ws=ws))
    with pytest.raises(GiveUp):
        asyncio.run(_adapter()._serve("http://hub", "sid"))


# ---------------------------------------------------------------------------
# run(): returns on GiveUp; returns after the reconnect deadline
# ---------------------------------------------------------------------------


def test_run_returns_on_giveup(monkeypatch):
    monkeypatch.setenv("AWM_HUB_URL", "http://hub")
    monkeypatch.setenv("AWM_SERVICE_ID", "sid-preset")  # skip _register

    a = _adapter()

    async def _serve_giveup(hub_url, sid, **kw):
        raise GiveUp("stand down")

    monkeypatch.setattr(a, "_serve", _serve_giveup)
    # Should return promptly, not loop.
    asyncio.run(asyncio.wait_for(a.run(), timeout=2))


def test_run_returns_after_deadline_of_transient_failures(monkeypatch):
    monkeypatch.setenv("AWM_HUB_URL", "http://hub")
    monkeypatch.setenv("AWM_SERVICE_ID", "sid-preset")
    monkeypatch.setattr(adapter_mod, "_RECONNECT_DEADLINE_S", 10.0)

    # Fake clock: 0 (init), 6 (1st failure starts the outage → retry), 12 (6s
    # down → retry), 99 (93s down → give up). Demonstrates the deadline counts
    # repeated transient failures from the first one.
    ticks = iter([0.0, 6.0, 12.0, 99.0, 99.0])
    monkeypatch.setattr(adapter_mod, "monotonic", lambda: next(ticks))

    async def _no_sleep(_):
        return None

    monkeypatch.setattr(adapter_mod.asyncio, "sleep", _no_sleep)

    a = _adapter()
    calls = {"n": 0}

    async def _serve_transient(hub_url, sid, **kw):
        calls["n"] += 1
        raise RuntimeError("blip")

    monkeypatch.setattr(a, "_serve", _serve_transient)
    asyncio.run(asyncio.wait_for(a.run(), timeout=2))
    # Retried before the deadline tripped.
    assert calls["n"] == 3


def test_run_idle_link_blip_retries_instead_of_exiting(monkeypatch):
    # A service idle for longer than the deadline (no inbound frames, so
    # last_up is stale) loses its WS once. That is the start of an outage, not
    # the end of one: it must retry, not exit on the first failure.
    monkeypatch.setenv("AWM_HUB_URL", "http://hub")
    monkeypatch.setenv("AWM_SERVICE_ID", "sid-preset")
    monkeypatch.setattr(adapter_mod, "_RECONNECT_DEADLINE_S", 10.0)
    ticks = iter([0.0, 1000.0, 1001.0])
    monkeypatch.setattr(adapter_mod, "monotonic", lambda: next(ticks))

    async def _no_sleep(_):
        return None

    monkeypatch.setattr(adapter_mod.asyncio, "sleep", _no_sleep)

    a = _adapter()
    calls = {"n": 0}

    async def _serve(hub_url, sid, **kw):
        calls["n"] += 1
        if calls["n"] == 1:
            raise RuntimeError("keepalive ping timeout")
        raise GiveUp("done")

    monkeypatch.setattr(a, "_serve", _serve)
    asyncio.run(asyncio.wait_for(a.run(), timeout=2))
    assert calls["n"] == 2


def test_run_frame_after_outage_starts_a_fresh_deadline(monkeypatch):
    # Outage 1 runs 8s, the link recovers (a frame lands), then outage 2 starts
    # at t=500: its deadline counts from 500, not from outage 1's start.
    monkeypatch.setenv("AWM_HUB_URL", "http://hub")
    monkeypatch.setenv("AWM_SERVICE_ID", "sid-preset")
    monkeypatch.setattr(adapter_mod, "_RECONNECT_DEADLINE_S", 10.0)
    ticks = iter([0.0, 100.0, 108.0, 500.0, 505.0])
    monkeypatch.setattr(adapter_mod, "monotonic", lambda: next(ticks))

    async def _no_sleep(_):
        return None

    monkeypatch.setattr(adapter_mod.asyncio, "sleep", _no_sleep)

    a = _adapter()
    calls = {"n": 0}

    async def _serve(hub_url, sid, *, state, **kw):
        calls["n"] += 1
        if calls["n"] == 3:
            state["last_up"] = 200.0  # a confirmed frame between outages
        if calls["n"] == 5:
            raise GiveUp("done")
        raise RuntimeError("blip")

    monkeypatch.setattr(a, "_serve", _serve)
    asyncio.run(asyncio.wait_for(a.run(), timeout=2))
    assert calls["n"] == 5


# ---------------------------------------------------------------------------
# run(): self-minted sid is re-validated on disconnect; hub-assigned sid is not
# ---------------------------------------------------------------------------


def test_run_self_minted_sid_reregisters_on_disconnect(monkeypatch):
    # No AWM_SERVICE_ID in env → the sid is self-minted via _register. On a
    # transient disconnect the next loop must RE-REGISTER (re-validating against
    # the current gateway), not silently reconnect by the stale sid forever.
    monkeypatch.setenv("AWM_HUB_URL", "http://hub")
    monkeypatch.delenv("AWM_SERVICE_ID", raising=False)

    async def _no_sleep(_):
        return None

    monkeypatch.setattr(adapter_mod.asyncio, "sleep", _no_sleep)

    a = _adapter()
    registers = {"n": 0}
    seen_sids: list[str] = []

    async def _fake_register(hub_url, **kw):
        registers["n"] += 1
        return f"sid-{registers['n']}"

    async def _fake_serve(hub_url, sid, **kw):
        seen_sids.append(sid)
        if registers["n"] >= 2:
            raise GiveUp("replacement incumbent holds the name")
        raise RuntimeError("blip")  # transient disconnect → retry

    monkeypatch.setattr(a, "_register", _fake_register)
    monkeypatch.setattr(a, "_serve", _fake_serve)
    asyncio.run(asyncio.wait_for(a.run(), timeout=2))
    # Registered twice (sid cleared after the first disconnect) → fresh sids.
    assert registers["n"] == 2
    assert seen_sids == ["sid-1", "sid-2"]


def test_run_hub_assigned_sid_kept_on_disconnect(monkeypatch):
    # AWM_SERVICE_ID set (supervisor respawn-by-sid) → the sid must be reused on
    # reconnect and _register must never be called.
    monkeypatch.setenv("AWM_HUB_URL", "http://hub")
    monkeypatch.setenv("AWM_SERVICE_ID", "sid-env")

    async def _no_sleep(_):
        return None

    monkeypatch.setattr(adapter_mod.asyncio, "sleep", _no_sleep)

    a = _adapter()
    seen_sids: list[str] = []

    async def _must_not_register(hub_url, **kw):
        raise AssertionError("hub-assigned sid must not re-register")

    async def _fake_serve(hub_url, sid, **kw):
        seen_sids.append(sid)
        if len(seen_sids) >= 2:
            raise GiveUp("done")
        raise RuntimeError("blip")  # transient disconnect → retry by same sid

    monkeypatch.setattr(a, "_register", _must_not_register)
    monkeypatch.setattr(a, "_serve", _fake_serve)
    asyncio.run(asyncio.wait_for(a.run(), timeout=2))
    assert seen_sids == ["sid-env", "sid-env"]


def test_default_deadline_matches_the_gateways_adoption_window(monkeypatch):
    import importlib

    monkeypatch.delenv("AWM_RECONNECT_DEADLINE_S", raising=False)
    fresh = importlib.reload(adapter_mod)
    try:
        assert fresh._RECONNECT_DEADLINE_S == 60.0
    finally:
        importlib.reload(adapter_mod)


class _FakeWS:
    """A control socket that sends nothing and closes cleanly."""

    async def send(self, _):
        return None

    def __aiter__(self):
        return self

    async def __anext__(self):
        raise StopAsyncIteration


class _FakeConnect:
    async def __aenter__(self):
        return _FakeWS()

    async def __aexit__(self, *exc):
        return False


@pytest.mark.parametrize("lived,confirmed", [(6.0, True), (0.5, False)])
def test_an_idle_socket_that_stayed_up_confirms_the_link(monkeypatch, lived, confirmed):
    monkeypatch.setattr(adapter_mod.websockets, "connect", lambda *a, **k: _FakeConnect())
    ticks = iter([100.0, 100.0 + lived, 100.0 + lived])
    monkeypatch.setattr(adapter_mod, "monotonic", lambda: next(ticks))
    state = {"last_up": 1.0, "down_since": 2.0}
    a = _adapter()
    asyncio.run(a._serve("http://hub", "sid", state=state))
    assert (state["last_up"] > 2.0) is confirmed
