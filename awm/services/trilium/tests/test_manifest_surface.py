"""What the manifest projects onto the MCP/CLI surface.

Worth a test rather than a comment because the failure is silent and only
visible after a deploy: the gateway folds a projected tool name by splitting on
its **first** underscore, so a name that carries an extra underscore becomes a
domain and a verb that both read as nonsense. Nothing errors; the surface is
simply wrong, and the docs that quote it are wrong with it.
"""

from __future__ import annotations

import pytest

from awm.trilium.hub_adapter import API_MANIFEST, HANDLERS

pytestmark = [pytest.mark.unit, pytest.mark.smoke]

FUNCTIONS = API_MANIFEST["functions"]


def test_every_function_projects_into_a_single_domain():
    for fn in FUNCTIONS:
        domain, _, verb = fn["tool"].partition("_")
        assert domain == "trilium", (fn["name"], fn["tool"])
        assert verb, fn["tool"]


def test_every_declared_function_has_a_handler():
    assert {fn["name"] for fn in FUNCTIONS} == set(HANDLERS)


def test_a_verb_that_needs_an_argument_declares_it_required():
    """Marked required, it reaches the CLI as a required option and the MCP
    schema as a required property. Unmarked, the handler raises instead --
    later, and further from the caller."""
    required = {fn["name"]: {p["name"] for p in fn.get("params", [])
                             if p.get("required")}
                for fn in FUNCTIONS}
    assert required["restore"] == {"snapshot"}
    assert required["note_upsert"] == {"title", "content"}


def test_no_agent_sees_the_live_check_and_there_is_no_url():
    """`status` is the live check channel reads for the Trilium site, and the
    link is channel's: neither is an agent's verb."""
    import tomllib
    from pathlib import Path
    tool = tomllib.loads((Path(__file__).parents[1] / "awm-plugin.toml").read_text())["tool"][0]
    assert "url" not in tool["verbs"]
    assert tool["verb"]["status"]["user"] is False
