"""Trust per session: start, steer, cross-edge and journal bounds."""

from __future__ import annotations

import pytest

import awm.trustpolicy as tp

pytestmark = [pytest.mark.unit, pytest.mark.smoke]

def test_a_starter_sets_equal_or_lower():
    assert tp.level_for_start("trusted") == "trusted"
    assert tp.level_for_start("trusted", "untrusted") == "untrusted"
    assert tp.level_for_start("cooperative", "cooperative") == "cooperative"


def test_a_starter_never_raises():
    with pytest.raises(tp.TrustError, match="a cooperative session cannot start a trusted session"):
        tp.level_for_start("cooperative", "trusted")


def test_untrusted_steers_and_messages_nobody():
    for verb in ("start_other", "message", "stop", "interrupt", "cd"):
        ok, why = tp.may_steer("untrusted", verb)
        assert not ok and "untrusted" in why


def test_nobody_steers_above_its_level():
    assert tp.may_steer("cooperative", "stop", target_level="trusted")[0] is False
    assert tp.may_steer("cooperative", "mcp", target_level="trusted")[0] is False
    assert tp.may_steer("cooperative", "stop", target_level="cooperative")[0] is True
    assert tp.may_steer("trusted", "interrupt", target_level="trusted")[0] is True


def test_a_message_may_go_up():
    assert tp.may_steer("cooperative", "message", target_level="trusted") == (True, "")


def test_cross_edge_follows_the_edges():
    edges = {("home", "work")}
    reaches = lambda a, b: (a, b) in edges  # noqa: E731
    assert tp.cross_edge("home", "work", "cooperative", reaches) == (True, "cooperative")
    ok, why = tp.cross_edge("work", "home", "trusted", reaches)
    assert not ok and "no edge" in why
    assert tp.cross_edge("home", "work", "untrusted", reaches)[0] is False


def test_journal_bounds_by_level():
    reachable = lambda n: ["work"] if n == "home" else []  # noqa: E731
    t = tp.journal_bound("trusted", node="home", project="awm", scope="x", reachable=reachable)
    assert t.may_read("work", "cloud", "y") and t.may_write("cloud", "y")
    assert not t.may_read("relay", "awm", "x")
    c = tp.journal_bound("cooperative", node="home", project="awm", scope="x")
    assert c.may_read("home", "cloud", "y") and not c.may_read("work", "awm", "x")
    assert c.may_write("awm", "x") and not c.may_write("awm", "y")
    u = tp.journal_bound("untrusted", node="home", project="awm", scope="x")
    assert u.may_read("home", "awm", "x") and not u.may_read("home", "awm", "y")
    assert not u.may_write("cloud", "y")


def test_unknown_level_is_an_error():
    with pytest.raises(ValueError):
        tp.level_for_start("root")
