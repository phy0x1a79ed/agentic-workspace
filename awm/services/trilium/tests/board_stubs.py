"""Fixtures for the board tests: a card in the shape operations pushes, and a fake vault."""

from __future__ import annotations

from typing import Any

from awm.trilium import etapi
from awm.trilium.board import ids
from awm.trilium.board.fence import Fence

from .fake_vault import FakeVault


def card(card_id: str = "t1", section: str = "working", **kw: Any) -> dict[str, Any]:
    base = {"card_id": card_id, "session_id": card_id, "node": "mizar", "title": f"Card {card_id}",
            "name": f"Card {card_id}", "section": section, "status": None, "reason": None, "state": None,
            "plan": None, "todos": None, "rc_url": None, "project": "awm", "scope": "dev", "private": False,
            "source_note": None, "created": 1000.0, "updated": 2000.0, "ended_at": None, "asks": [], "approvals": []}
    base.update(kw)
    return base


def make_vault(monkeypatch) -> tuple[FakeVault, Fence]:
    fake = FakeVault()
    monkeypatch.setattr(etapi.httpx, "request", fake.request)
    fence = Fence()
    fence.c.create_note(parent_note_id="root", title="AWM", type="book", content="",
                        note_id=ids.BOOK_ID)
    return fake, fence
