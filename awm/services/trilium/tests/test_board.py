"""The board writer and the fence, against a fake vault (queue.md R61-R66, fleet.md R106 item 2)."""

from __future__ import annotations

import json

import pytest

from awm.trilium.board import ids, install, render
from awm.trilium.board.fence import Fence, Refused
from awm.trilium.board.writer import Writer

from .board_stubs import card, make_vault

pytestmark = [pytest.mark.unit]


@pytest.fixture
def world(monkeypatch):
    fake, fence = make_vault(monkeypatch)
    install.ensure_tasks(fence)
    return fake, fence, Writer(fence)


def folder_of(fake, card_id):
    return fake.notes[ids.card_note_id(card_id)]["parents"]


# -- sections -------------------------------------------------------------------------------------------

def test_the_board_has_four_sections(world):
    fake, fence, *_ = world
    titles = [fake.notes[c]["title"] for c in fake.notes[ids.TASKS_ID]["children"]]
    assert titles == ["Needs you", "Working", "Idle", "Ended", "live cards"]


@pytest.mark.parametrize("section,column", [
    ("needs_you", "awmSwarmColNeedsYou"), ("working", "awmSwarmColWorking"),
    ("idle", "awmSwarmColIdle"), ("ended", "awmSwarmColEnded"), ("history", "awmSwarmColIdle")])
def test_a_card_sits_in_its_sections_folder(world, section, column):
    fake, fence, w = world
    w.upsert(card("a", section))
    assert folder_of(fake, "a") == [column]
    assert fake.labels(ids.card_note_id("a"))["section"] == render.section_of({"section": section})


def test_a_card_moves_when_its_section_changes_and_keeps_its_note_id(world):
    fake, fence, w = world
    w.upsert(card("a", "working"))
    w.upsert(card("a", "ended", ended_at=3000))
    assert folder_of(fake, "a") == ["awmSwarmColEnded"]
    assert fake.labels(ids.card_note_id("a"))["endedAt"] == "3000"


def test_labels_carry_the_session_its_node_and_privacy(world):
    fake, fence, w = world
    w.upsert(card("a", "needs_you", status="blocked", node="alcor", private=True, session_id="ccN"))
    labels = fake.labels(ids.card_note_id("a"))
    assert (labels["node"], labels["private"], labels["sessionId"], labels["cardId"]) == ("alcor", "", "ccN", "a")
    w.upsert(card("a", "working"))
    assert "private" not in fake.labels(ids.card_note_id("a")), "a session that leaves private loses the label"


def test_a_card_with_no_name_takes_its_scope_then_its_id(world):
    fake, fence, w = world
    w.upsert(card("a", title="", name=None))
    w.upsert(card("b", title="", name=None, scope=None))
    assert (fake.notes[ids.card_note_id("a")]["title"], fake.notes[ids.card_note_id("b")]["title"]) == ("dev", "b")


# -- no null anywhere ---------------------------------------------------------------------------------------

def test_no_card_body_or_label_says_null(world):
    fake, fence, w = world
    w.upsert(card("a", "working", status=None, node=None, reason=None, todos=None, project=None, scope=None))
    nid = ids.card_note_id("a")
    body = fake.notes[nid]["content"]
    assert "null" not in body.lower() and "none" not in body.lower()
    assert not [v for v in fake.labels(nid).values() if v in ("None", "null")]


# -- the record the panel reads --------------------------------------------------------------------------------

def test_the_record_carries_the_session_link_asks_and_approvals_pending_first(world):
    fake, fence, w = world
    asks = [{"at": 1, "text": "sign in: https://x.test/viewer/vnc.html", "ended_at": 2, "ended_how": "superseded"},
            {"at": 2, "text": "look", "ended_at": None, "ended_how": None}]
    w.upsert(card("a", "needs_you", status="review", reason="look", rc_url="https://claude.ai/code/session_x",
                  open={"kind": "command", "value": "cxh --resume x"}, todos=[{"id": "1", "subject": "s", "status": "pending"}], asks=asks,
                  approvals=[{"request_id": "r1", "state": "approved", "summary": "old", "requested_at": 1},
                             {"request_id": "r2", "state": "pending", "summary": "now", "requested_at": 2},
                             {"request_id": "r3", "state": "rejected", "summary": "mid", "requested_at": 3}]))
    rec = json.loads(fake.notes[ids.record_note_id("a")]["content"])
    assert (rec["rc_url"], rec["reason"], rec["section"]) == ("https://claude.ai/code/session_x", "look", "needs_you")
    assert rec["open"] == {"kind": "command", "value": "cxh --resume x"}
    assert [a["request_id"] for a in rec["approvals"]] == ["r2", "r3", "r1"]
    assert rec["asks"] == asks


def test_a_folded_card_loses_its_note(world):
    fake, fence, w = world
    w.upsert(card("a"))
    w.upsert({"card_id": "a", "deleted": True})
    assert ids.card_note_id("a") not in fake.notes


# -- the note a card was started from ---------------------------------------------------------------------------

@pytest.fixture
def source(world):
    fake, fence, w = world
    fence.c.create_note(parent_note_id="root", title="Paper", type="text", content="body",
                        note_id="srcNote")
    return world


def test_a_card_from_a_note_holds_a_clone_and_the_source_holds_a_marker(source):
    fake, fence, w = source
    w.upsert(card("a", "needs_you", source_note="srcNote"))
    nid = ids.card_note_id("a")
    assert nid in fake.notes["srcNote"]["parents"] and "root" in fake.notes["srcNote"]["parents"]
    marker = ids.marker_note_id("a")
    assert fake.notes[marker]["parents"] == ["srcNote"]
    assert fake.labels(marker)["awmMarker"] == "a"
    assert nid in fake.notes[marker]["content"]
    rel = [x for x in fake.attributes.values() if x["noteId"] == marker and x["type"] == "relation"]
    assert rel[0]["value"] == nid
    before = len(fake.notes)
    w.upsert(card("a", "working", source_note="srcNote"))
    assert len(fake.notes) == before


def test_the_marker_goes_when_the_session_ends_and_the_source_survives(source):
    fake, fence, w = source
    w.upsert(card("a", "working", source_note="srcNote"))
    w.upsert(card("a", "ended", source_note="srcNote", ended_at=5))
    assert ids.marker_note_id("a") not in fake.notes
    assert "srcNote" in fake.notes and fake.notes["srcNote"]["content"] == "body"
    assert fence.note("srcNote")["parentNoteIds"].count("root") == 1


def test_a_missing_source_note_links_nothing(world):
    fake, fence, w = world
    w.upsert(card("a", "working", source_note="gone"))
    assert ids.marker_note_id("a") not in fake.notes


def test_removing_a_clone_removes_only_the_branch(source):
    fake, fence, w = source
    w.upsert(card("a", "working", source_note="srcNote"))
    nid = ids.card_note_id("a")
    assert fence.unclone("srcNote", nid) is True
    assert "srcNote" in fake.notes and fake.notes["srcNote"]["parents"] == ["root"]
    assert fence.unclone("srcNote", nid) is False


def test_a_clone_is_never_removed_when_it_is_the_notes_only_branch(world):
    fake, fence, w = world
    w.upsert(card("a"))
    nid = ids.card_note_id("a")
    fence.c.create_note(parent_note_id=nid, title="only", type="text", content="x", note_id="solo")
    with pytest.raises(Refused):
        fence.unclone("solo", nid)
    assert "solo" in fake.notes


# -- the fence ----------------------------------------------------------------------------------------------------------

def test_a_write_outside_the_roots_is_refused(world):
    fake, fence, w = world
    fence.c.create_note(parent_note_id="root", title="mine", type="text", content="", note_id="mine")
    for call in (lambda: fence.create("mine", "x"), lambda: fence.update("mine", content="y"),
                 lambda: fence.delete("mine"), lambda: fence.move("mine", ids.TASKS_ID),
                 lambda: fence.relation("mine", "r", ids.TASKS_ID),
                 lambda: fence.update("mine", labels={"a": "b"})):
        with pytest.raises(Refused):
            call()
    assert fake.notes["mine"]["content"] == ""


def test_reads_go_anywhere_and_a_root_may_be_made_anywhere(world):
    fake, fence, w = world
    assert fence.note("srcNote") is None and fence.note(ids.BOOK_ID)["title"] == "AWM"
    assert fence.content(ids.BOOK_ID) == ""
    fence.create(ids.BOOK_ID, "Swarm board", "render", note_id=ids.ROOT_ID)
    assert ids.ROOT_ID in fake.notes


def test_a_root_never_moves_or_goes(world):
    fake, fence, w = world
    with pytest.raises(Refused):
        fence.move(ids.TASKS_ID, ids.BOOK_ID)
    with pytest.raises(Refused):
        fence.delete(ids.TASKS_ID)


def test_the_roots_are_this_hosts_setting(world, monkeypatch):
    fake, fence, w = world
    monkeypatch.setenv("AWM_TRILIUM_WRITER_ROOTS", "root")
    with pytest.raises(Refused, match="no writer subtree"):
        Fence()


def test_only_a_labelled_marker_is_deleted(world):
    fake, fence, w = world
    fence.c.create_note(parent_note_id="root", title="imposter", type="text", content="",
                        note_id=ids.marker_note_id("zz"))
    with pytest.raises(Refused):
        fence.drop_marker("zz")
    assert ids.marker_note_id("zz") in fake.notes


# -- the push ----------------------------------------------------------------------------------------------------------------

def test_a_page_applies_from_its_base_and_moves_the_mark(world):
    fake, fence, w = world
    assert w.apply(None, [], None) == {"mark": 0, "applied": 0}
    assert w.apply(0, [card("a", "ended", ended_at=9), card("b", "needs_you")], 3) == {"mark": 3, "applied": 2}
    assert folder_of(fake, "a") == ["awmSwarmColEnded"]
    assert w.mark() == 3


def test_a_page_that_does_not_follow_the_vaults_mark_changes_nothing(world):
    fake, fence, w = world
    w.apply(0, [card("a")], 5)
    assert w.apply(2, [card("b")], 9) == {"mark": 5, "applied": 0}
    assert ids.card_note_id("b") not in fake.notes
    assert w.mark() == 5


def test_a_replay_changes_nothing_in_the_vault(world):
    fake, fence, w = world
    c = card("a", "working", todos=[{"id": "1", "subject": "s", "status": "pending"}])
    w.apply(0, [c], 1)
    fake.calls.clear()
    w.upsert(c)
    writes = [c for c in fake.calls if c[0] in ("PATCH", "PUT", "POST", "DELETE")]
    assert writes == []


def test_one_bad_card_does_not_stop_the_rest(world):
    fake, fence, w = world
    bad_then_good = [{"section": "working"}, {"card_id": "b", "section": "working"}, card("a")]
    assert w.apply(0, bad_then_good, 3) == {"mark": 3, "applied": 2}
    assert ids.card_note_id("b") in fake.notes


# -- the package the panels read -------------------------------------------------------------------------------------

def package(fake):
    return {k: json.loads(v) for k, v in fake.labels(ids.STATE_ID).items() if k.startswith("card_")}


def test_the_package_holds_each_live_cards_display_state(world):
    fake, fence, w = world
    w.apply(0, [card("a", "needs_you", reason="look", private=True, approvals=[{"state": "pending"}],
                     asks=[{"at": 1500.5, "text": "look"}]),
                card("b", "working", status="busy", todos=[{"subject": "build", "status": "in_progress"}])], 1)
    assert package(fake) == {
        ids.state_label("a"): {"title": "Card a", "section": "needs_you", "node": "mizar", "session": "a",
                               "where": "awm/dev", "created": 1000, "active": 1500, "approvals": 1, "private": True},
        ids.state_label("b"): {"title": "Card b", "section": "working", "node": "mizar", "session": "b",
                               "where": "awm/dev", "created": 1000, "active": 1000}}


def test_a_card_leaves_the_package_when_it_ends_or_folds_and_moves_with_its_section(world):
    fake, fence, w = world
    w.apply(0, [card("a", "working"), card("b", "working"), card("c", "idle")], 1)
    w.apply(1, [card("a", "ended", ended_at=9), {"card_id": "b", "deleted": True}, card("c", "needs_you")], 2)
    assert list(package(fake)) == [ids.state_label("c")]
    assert package(fake)[ids.state_label("c")]["section"] == "needs_you"


def test_a_replayed_page_writes_nothing_to_the_package(world):
    fake, fence, w = world
    cards = [card("a"), card("b")]
    w.apply(0, cards, 1)
    fake.calls.clear()
    w.apply(1, cards, 1)
    assert [c for c in fake.calls if c[0] in ("POST", "PATCH", "DELETE") and "attributes" in c[1]] == []


def test_install_resets_the_mark_of_an_empty_board_and_nests_tasks(world):
    fake, fence, w = world
    w.set_mark(7)
    install.install(fence)
    assert w.mark() == 0, "an empty board asks alcor for every card again"
    assert fake.notes[ids.TASKS_ID]["parents"] == [ids.ROOT_ID]
    w.apply(0, [card("a", "working")], 9)
    install.install(fence)
    assert w.mark() == 9, "a board with cards keeps its mark"
    for aid in [k for k, a in fake.attributes.items() if a["noteId"] == ids.STATE_ID and a["name"].startswith("card_")]:
        fence.c.delete_attribute(aid)
    install.install(fence)
    assert w.mark() == 0, "an empty package asks alcor for every card again"
