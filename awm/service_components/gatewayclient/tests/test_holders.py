"""Who holds a channel or a seat: the session the call's token names, and reflection's rows."""
from __future__ import annotations

import pytest

from awm.gatewayclient import context, holders
from awm.gatewayclient.holders import HolderError

SID = "cc" + "0123456789abcdef" * 2
ISO = "cc" + "abcdef0123456789" * 2


@pytest.fixture()
def serving():
    """Serve a call whose token resolved to an identity, for the length of the test."""
    resets = []
    yield lambda identity: resets.append(context._current.set(context.Inbound(caller={}, identity=identity)))
    for r in reversed(resets):
        context._current.reset(r)


@pytest.mark.parametrize("identity, why", [
    (None, "no calling session reached a seat"),
    ({"node": "altair", "session": None}, "no calling session reached a seat"),
    ({"node": "altair", "session": SID, "kind": "interactive"}, "background session"),
])
def test_a_call_with_no_holding_session_behind_it_holds_nothing(serving, identity, why):
    serving(identity)
    with pytest.raises(HolderError, match=why):
        holders.caller(what="a seat")


@pytest.mark.parametrize("kind", ["bg", "isolated"])
def test_a_background_or_isolated_session_holds_by_its_r9_id_on_its_own_node(serving, kind):
    serving({"node": "altair", "session": SID, "name": "seat:slack/main", "kind": kind})
    assert holders.caller() == {"node": "altair", "session": SID, "name": "seat:slack/main"}


ROWS = {"ok": True, "sessions": [
    {"session_id": SID, "kind": "bg", "harness": "cch", "state": "working"},
    {"session_id": "cc" + "f" * 32, "kind": "bg", "harness": "cch", "state": "gone"},
    {"session_id": ISO, "kind": "isolated", "live": True},
    {"session_id": "cc" + "e" * 32, "kind": "interactive", "live": True},
]}


def _list_other(monkeypatch, answer):
    seen = []

    def call_sync(service, verb, args, timeout):
        seen.append((service, verb, args))
        if isinstance(answer, Exception):
            raise answer
        return answer
    monkeypatch.setattr(holders.gatewayclient, "call_sync", call_sync)
    return seen


def test_live_sessions_are_the_live_rows_of_list_other(monkeypatch):
    seen = _list_other(monkeypatch, ROWS)
    assert holders.live_sessions() == {SID, ISO, "cc" + "e" * 32}
    assert seen == [("reflection", "list_other", {})]


@pytest.mark.parametrize("answer", [
    RuntimeError("reflection is down"),
    {"ok": True, "sessions": [{"kind": "bg", "state": "working"}]},
    {"ok": True, "sessions": ROWS["sessions"], "errors": [{"harness": "dsh"}]},
])
def test_a_list_other_that_cannot_tell_names_nothing_and_closes_nothing(monkeypatch, answer):
    _list_other(monkeypatch, answer)
    assert holders.live_sessions() is None
