"""The data view calls dvc on this node, naming the scope the way each dvc verb takes it; the
page's chat finds the scope's room seat in channel, and creates it the first time."""
from __future__ import annotations

import asyncio

import pytest

from awm.scopeview import chat, data

pytestmark = [pytest.mark.unit, pytest.mark.smoke]


@pytest.mark.parametrize("verb,want", [
    ("pull", {"scope": "projects/fabfos/dev", "dry_run": True}),
    ("status", {"scope": "projects/fabfos/dev"}),
    ("mount", {"project": "fabfos", "scope": "dev", "chunks": ["data/a"]}),
    ("scope_status", {"project": "fabfos", "scope": "dev"}),
])
def test_each_verb_names_the_scope_as_dvc_takes_it(monkeypatch, verb, want):
    sent = []

    async def call(tool, v, args, timeout):
        sent.append((tool, v, args))
        return {"ok": True}

    monkeypatch.setattr(data, "call", call)
    extra = {"dry_run": True} if verb == "pull" else {"chunks": ["data/a"]} if verb == "mount" else {}
    asyncio.run(data.ask(verb, {"project": "fabfos", "scope": "dev", **extra}))
    assert sent == [("dvc", verb, want)]


def test_chat_creates_the_seat_once_then_reads_its_link(monkeypatch):
    calls = []
    rows = []

    async def call(tool, verb, args, timeout):
        calls.append((tool, verb, args))
        if verb == "open":
            rows.append({"kind": "seat", "name": args["name"], "link": "https://relay/r7/"})
            return rows[-1]
        return {"channels": [{"kind": "room", "name": "fabfos/dev", "link": "https://relay/other"}, *rows]}

    monkeypatch.setattr(chat, "call", call)
    chat._links.clear()
    assert asyncio.run(chat.room("fabfos", "dev")) == "https://relay/r7"
    chat._links.clear()
    assert asyncio.run(chat.room("fabfos", "dev")) == "https://relay/r7"
    assert [c[1] for c in calls] == ["list", "open", "list"]
    assert calls[1][2] == {"kind": "seat", "action": "create", "name": "fabfos/dev"}
