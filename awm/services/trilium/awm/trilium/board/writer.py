"""The board writer: mirror operations' session cards into the vault (queue.md R61, R63 item 3, R66).

It runs inside the trilium service on the node that holds the vault. operations pushes each page
of changed cards with the mark the page follows, and the writer upserts one note per card. A
card sits in the folder of its section under ``tasks`` and moves when the section changes. The
board is write-only from here: the writer never reads a card's section back.

Each live card also has one label on the package note (``ids.STATE_ID``) holding what the panels
draw. Trilium sends a changed label to every open page over its websocket, so the panels load the
package once and patch it from those rows. A page's labels go in one write after its cards.

A card started from a note (``source_note``) gets a clone of that note under it and a marker
note under the source that links back; the marker goes when the session ends (fleet.md R106 item 2).
"""

from __future__ import annotations

import logging
from typing import Any

from awm.trilium.board import ids, render
from awm.trilium.board.fence import Fence, Refused

log = logging.getLogger("awm.trilium.board.writer")

MARK = "boardMark"


class Writer:
    def __init__(self, fence: Fence) -> None:
        self.fence = fence

    # -- the mark -----------------------------------------------------------------

    def mark(self) -> int:
        tasks = self.fence.note(ids.TASKS_ID) or {}
        for a in tasks.get("attributes") or []:
            if a.get("type") == "label" and a.get("name") == MARK and a.get("noteId") == ids.TASKS_ID:
                return int(a.get("value") or 0)
        return 0

    def set_mark(self, value: int) -> None:
        self.fence.update(ids.TASKS_ID, labels={MARK: str(int(value))})

    def set_pushed(self, ts: float) -> None:
        """When alcor last pushed a card, for the board's header."""
        self.fence.update(ids.ROOT_ID, labels={"queueChangedAt": str(int(ts))})

    # -- one card -------------------------------------------------------------------

    def upsert(self, card: dict[str, Any]) -> str | None:
        """Write the card's notes. Returns its package label value, None when it is not live."""
        cid = card["card_id"]
        nid = ids.card_note_id(cid)
        if card.get("deleted"):
            self._forget(cid, nid)
            return None
        section = render.section_of(card)
        column = ids.COLUMN_IDS[section]
        labels = render.card_labels(card)
        title = render.title_of(card)
        note = self.fence.note(nid)
        if note is None:
            self.fence.create(column, title, "text", render.card_body(card), note_id=nid, labels=labels)
        else:
            self.fence.update(nid, title=title, content=render.card_body(card), labels=labels)
            if note.get("parentNoteIds") != [column]:
                self.fence.move(nid, column)
        rid = ids.record_note_id(cid)
        record = render.card_record(card)
        if self.fence.note(rid) is None:
            self.fence.create(nid, "record", "code", record, note_id=rid, mime="application/json")
        else:
            self.fence.update(rid, content=record)
        self._source(card, nid, ended=section == "ended")
        return None if section == "ended" else render.card_state(card)

    def _source(self, card: dict[str, Any], nid: str, *, ended: bool) -> None:
        src = card.get("source_note")
        if not src:
            return
        cid = card["card_id"]
        try:
            if ended:
                self.fence.drop_marker(cid)
                return
            if self.fence.clone_under(src, nid):
                self.fence.add_marker(src, cid, render.marker_title(card),
                                      render.marker_html(card), relation_to=nid)
        except Refused:
            log.exception("card %s: the source note %s was not linked", cid, src)

    def _forget(self, cid: str, nid: str) -> None:
        """A card that folded into its session's earlier card after a /clear: its note, its
        marker and its clone go."""
        self.fence.delete(nid)
        try:
            self.fence.drop_marker(cid)
        except Refused:
            log.exception("card %s: marker not removed", cid)

    # -- the push --------------------------------------------------------------------

    def apply(self, base: int | None, cards: list[dict[str, Any]], mark: int | None) -> dict[str, Any]:
        """Apply one page that follows mark ``base``. A page that follows any other mark changes
        nothing, and the answer's ``mark`` says where the next page starts. No ``base`` only asks."""
        current = self.mark()
        if base is None or int(base) != current:
            return {"mark": current, "applied": 0}
        applied = 0
        state: dict[str, str | None] = {}
        for card in cards:
            try:
                state[ids.state_label(card["card_id"])] = self.upsert(card)
                applied += 1
            except Exception:  # noqa: BLE001 - one card never stops the rest
                log.exception("card %s was not written", card.get("card_id"))
        if state:
            self.fence.update(ids.STATE_ID, labels=state)
        target = int(mark if mark is not None else current)
        if target > current:
            self.set_mark(target)
        return {"mark": max(target, current), "applied": applied}
