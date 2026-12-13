"""Which kinds of caller may call which verbs on the shared vault.

The public edge's allow-list is *not* what enforces this. A mesh node's edge
runs no profile and never consults `policy`, so the gate has to be in the
handler, and these tests are what say so.

Five kinds, told apart by the caller the SDK reads off each call:

- host: a call on this node with no session behind it: the host's shell and services, and
  the auth front's `slice_resolve` lookup. Everything but the push verbs.
- host_session: a session on the vault's own host. Refused the vault, so
  agents work it from other nodes, where their writes are labelled.
- peer_service and peer_agent: a call from another node on the edge lane, without and
  with the calling session's token. The note API and slices, never the lifecycle.
- alcor_service: a peer service on alcor. The push verbs as well.
"""

from __future__ import annotations

import asyncio

import pytest

from awm.trilium import etapi, hub_adapter, instances

pytestmark = [pytest.mark.unit, pytest.mark.smoke]


@pytest.fixture(autouse=True)
def _off_the_real_vault(tmp_path, monkeypatch):
    """Point the singleton at a throwaway path, and refuse the ETAPI client.

    These tests invoke the verbs to prove the *gate*, not the work. Several
    lifecycle verbs create directories before they fail, and against the live
    singleton that scaffolds `live/` where `git worktree add` then refuses.
    Everything past the gate fails the same way on the refused client, which
    `_admitted` tolerates.
    """
    monkeypatch.setattr(instances, "VAULT",
                        instances.Vault(scope=tmp_path / "vault"))

    def _no_vault() -> None:
        raise etapi.EtapiError("no vault in this test")
    monkeypatch.setattr(etapi, "client", _no_vault)


#: The caller of each kind.
CALLERS = {
    "host": {"node": "alcor", "lane": "local"},
    "host_session": {"node": "alcor", "lane": "local", "session": "s"},
    "alcor_service": {"node": "alcor", "lane": "edge"},
    "peer_service": {"node": "mizar", "lane": "edge"},
    "peer_agent": {"node": "mizar", "lane": "edge", "session": "s"},
}

PUBLIC = ["status", "snapshots", "url"]
LIFECYCLE = ["start", "stop", "restart", "init", "logs", "board_install",
             "snapshot", "export", "restore", "slice_resolve"]
VAULT = ["note_upsert", "note_get", "note_children", "note_search",
         "note_create", "note_update", "note_delete", "note_move", "note_clone",
         "note_place", "attrs_get", "attr_set", "attr_delete", "attachment_put",
         "attachment_get", "slice_expose", "slice_list", "slice_revoke"]
PUSH = ["board_apply", "ops_render"]

#: The kinds each group admits. Every other kind is refused.
ADMITS = {
    "public": (PUBLIC, set(CALLERS)),
    "lifecycle": (LIFECYCLE, {"host"}),
    "vault": (VAULT, {"host", "alcor_service", "peer_service", "peer_agent"}),
    "push": (PUSH, {"alcor_service"}),
}


def test_the_groups_are_the_whole_surface():
    """A verb added later fails at import until `ACCESS` names it, and here
    until someone has decided which group it is."""
    assert set(PUBLIC) | set(LIFECYCLE) | set(VAULT) | set(PUSH) == set(hub_adapter.HANDLERS)


def _admitted(verb: str, kind: str) -> bool:
    try:
        asyncio.run(hub_adapter.HANDLERS[verb]({}, CALLERS[kind]))
    except PermissionError as e:
        if " caller: " in str(e):
            return False
    except Exception:  # noqa: BLE001 — no vault here; only the caller gate matters
        pass
    return True


@pytest.mark.parametrize("kind", CALLERS)
@pytest.mark.parametrize("group", ADMITS)
def test_each_kind_of_caller_reaches_its_groups_only(group, kind):
    verbs, admitted = ADMITS[group]
    for verb in verbs:
        assert _admitted(verb, kind) == (kind in admitted), verb


def test_status_sheds_the_operators_half_for_a_caller_on_another_node():
    """Pids, ports and absolute paths are an operator's business. On a public
    host they are gratuitous, and a path is a small map of the machine."""
    through_edge = asyncio.run(hub_adapter.HANDLERS["status"]({}, CALLERS["peer_agent"]))
    from_console = asyncio.run(hub_adapter.HANDLERS["status"]({}, CALLERS["host"]))
    assert "source" not in through_edge and "source" in from_console
    for key in ("pid", "port", "scope", "data_dir", "log"):
        assert key not in through_edge["vault"], key
        assert key in from_console["vault"], key


def test_a_push_verb_admits_alcors_service_through_the_door(monkeypatch):
    class Board:
        def apply(self, args):
            return {"mark": 7}
    monkeypatch.setattr(hub_adapter, "_board", lambda: Board())
    assert asyncio.run(hub_adapter.HANDLERS["board_apply"]({}, CALLERS["alcor_service"])) == {"mark": 7}
