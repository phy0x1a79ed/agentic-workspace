"""The edge list reader answers from a node's edges.yml (fleet.md R87, R96, R98)."""

from __future__ import annotations

from pathlib import Path

import pytest

from awm.config import edges

pytestmark = [pytest.mark.unit, pytest.mark.smoke]

FIXTURE = Path(__file__).parent / "fixtures" / "edges.yml"


@pytest.fixture(autouse=True)
def fixture_file(monkeypatch):
    monkeypatch.setenv(edges.EDGES_FILE_ENV, str(FIXTURE))


def test_edges_are_directional():
    assert edges.reaches("home", "work")
    assert not edges.reaches("work", "home")
    assert edges.reaches("relay", "relay")
    assert edges.reachable_from("spare") == ["home"]
    assert edges.reached_by("spare") == ["home", "laptop"]


def test_stations_reach_nothing():
    for name, node in edges.nodes().items():
        if node["role"] == "station":
            assert edges.reachable_from(name) == [], name


def test_one_network_per_edge():
    assert edges.network("home", "spare") == "lan"
    assert edges.network("laptop", "home") == "tailscale"
    assert edges.network("work", "backup") == "zerotier"
    assert edges.network("spare", "work") is None



def test_default_path_is_node_config(monkeypatch, tmp_path):
    import awm.config as config
    monkeypatch.delenv(edges.EDGES_FILE_ENV)
    monkeypatch.setattr(config, "AWM_DIR", tmp_path)
    assert edges.edges_file() == tmp_path / "edges.yml"


def test_rejects_unknown_network(tmp_path, monkeypatch):
    bad = tmp_path / "edges.yml"
    bad.write_text("nodes: {a: {role: homebase}, b: {role: station}}\nedges: {a: {b: pigeon}}\n")
    monkeypatch.setenv(edges.EDGES_FILE_ENV, str(bad))
    with pytest.raises(ValueError, match="pigeon"):
        edges.load()


def test_an_edge_is_a_network_name_or_a_map_with_its_key(tmp_path, monkeypatch):
    two = tmp_path / "edges.yml"
    two.write_text("nodes: {a: {role: station}, b: {role: standby}, c: {role: homebase}}\n"
                   "edges: {a: {b: {network: tailscale, key: service}, c: tailscale}, c: {b: {network: lan}}}\n")
    monkeypatch.setenv(edges.EDGES_FILE_ENV, str(two))
    assert (edges.network("a", "b"), edges.key("a", "b")) == ("tailscale", "service")
    assert (edges.network("a", "c"), edges.key("a", "c")) == ("tailscale", "user")
    assert (edges.network("c", "b"), edges.key("c", "b")) == ("lan", "user")
    assert edges.key("b", "a") is None
    assert edges.reachable_from("a") == ["b", "c"]


@pytest.mark.parametrize("edge, error", [
    ("{network: lan, key: admin}", "key 'admin'"),
    ("{key: service}", "network None"),
    ("{network: lan, kee: service}", "takes only"),
    ("{network: lan, key: service, tools: [search]}", "takes only"),
    ("{network: lan, port: http}", "not a port"),
])
def test_rejects_a_bad_edge_map(tmp_path, monkeypatch, edge, error):
    bad = tmp_path / "edges.yml"
    bad.write_text(f"nodes: {{a: {{role: homebase}}, b: {{role: work}}}}\nedges: {{a: {{b: {edge}}}}}\n")
    monkeypatch.setenv(edges.EDGES_FILE_ENV, str(bad))
    with pytest.raises(ValueError, match=error):
        edges.load()


def test_missing_file_is_empty_fleet(tmp_path, monkeypatch):
    monkeypatch.setenv(edges.EDGES_FILE_ENV, str(tmp_path / "none.yml"))
    assert edges.reachable_from("home") == []
    assert not edges.reaches("home", "spare")


def test_role_of_a_listed_and_an_unlisted_node():
    assert edges.role("relay") == "station"
    assert edges.role("nowhere") is None


def test_names_compare_by_first_label(monkeypatch):
    monkeypatch.setenv("AWM_NODE_NAME", "Work.example.org")
    assert edges.here() == "work"
    assert edges.reaches("HOME.lan", "work")


def test_operator_dm_falls_back_to_tonys_dm(monkeypatch):
    import awm.config as config
    for var in ("AWM_OPERATOR_DM_ACCOUNT", "AWM_OPERATOR_DM_CHANNEL"):
        monkeypatch.delenv(var, raising=False)
    assert config.operator_dm() == ("discord-bot", "1522674357762261112")
    monkeypatch.setenv("AWM_OPERATOR_DM_CHANNEL", " dm:1 ")
    monkeypatch.setenv("AWM_OPERATOR_DM_ACCOUNT", "other-bot")
    assert config.operator_dm() == ("other-bot", "dm:1")


def test_a_full_edge_carries_its_port_and_account_and_a_node_its_key():
    assert edges._edge("spare", "home") == {"network": "lan", "key": "service", "port": 2201, "user": "awm"}
    assert edges._edge("home", "spare") == {"network": "lan", "key": "user", "port": None, "user": None}
    assert edges.nodes()["spare"]["key"] == "c3BhcmU"
