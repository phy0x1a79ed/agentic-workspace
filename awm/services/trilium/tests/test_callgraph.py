"""Fleet status's three call-graph views, rendered under node from the push fixture (call-graph-views.md)."""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

import pytest

from awm.trilium.board import install

pytestmark = [pytest.mark.unit, pytest.mark.skipif(not shutil.which("node"), reason="no node to run the page's script")]

ASSETS = Path(install.__file__).parent / "assets"
FIXTURE = Path(__file__).parent / "mesh_fixture.json"

DRIVER = """
const fs = require("fs"), vm = require("vm");
const page = { module: { exports: {} } };
vm.runInNewContext(fs.readFileSync(process.argv[2], "utf8"), page);
const cg = page.module.exports;
const mesh = JSON.parse(fs.readFileSync(process.argv[3], "utf8"));
const model = cg.callModel(mesh);
const fm = cg.forceModel(model);
const pos = cg.forceLayout(fm);
const inside = [...pos.values()].every((p) => p.x >= 20 && p.x <= 880 && p.y >= 24 && p.y <= 508);
console.log(JSON.stringify({
  arrows: model.arrows.map(({ from, to, soft, missing, n }) => ({ from, to, soft, missing, n })),
  deps: cg.depsSvg(model),
  place: cg.placement(model),
  links: fm.links.map(({ a, b, n }) => ({ a, b, n })),
  force: cg.forceSvg(fm, pos),
  inside,
}));
"""


@pytest.fixture(scope="module")
def views(tmp_path_factory):
    driver = tmp_path_factory.mktemp("cg") / "driver.js"
    driver.write_text(DRIVER)
    out = subprocess.run(["node", str(driver), str(ASSETS / "callgraph.js"), str(FIXTURE)],
                         capture_output=True, text=True, check=True, timeout=60)
    return json.loads(out.stdout)


def test_dependencies_draw_each_declared_call_soft_dashed_and_unresolved_red(views):
    arrows = {(a["from"], a["to"]): a for a in views["arrows"]}
    assert set(arrows) == {("channel", "relay"), ("channel", "ghost"), ("channel", "telemetry"), ("telemetry", "trilium")}
    assert arrows[("channel", "relay")]["n"] == 40, "a contract call reaches its provider, with its traffic"
    assert arrows[("channel", "ghost")]["missing"] and arrows[("telemetry", "trilium")]["soft"]
    deps = views["deps"]
    assert deps.startswith("<svg") and deps.count('class="cg-box') == 5
    assert 'class="cg-arrow cg-missing" data-from="channel" data-to="ghost"' in deps
    assert 'class="cg-arrow cg-soft" data-from="telemetry" data-to="trilium"' in deps
    assert ">nodes, report<" in deps, "an arrow is labelled with its verbs"


def test_placement_keeps_a_sleeping_nodes_last_catalogue(views):
    place = {n["node"]: n for n in views["place"]}
    assert list(place) == ["alcor", "deneb", "mizar"]
    assert place["deneb"]["connected"] is False and [t["tool"] for t in place["deneb"]["tools"]] == ["trilium"]
    assert [t["tool"] for t in place["mizar"]["tools"]] == ["channel", "relay"], "a tool on several nodes shows on each"
    assert place["mizar"]["faces"] == [{"tool": "trilium", "host": "deneb"}]
    assert place["alcor"]["tools"][1]["verbs"] == [{"name": "nodes", "level": "private", "user": False}]


def test_force_weighs_links_by_traffic_and_flags_unused_calls(views):
    links = {(lk["a"], lk["b"]): lk["n"] for lk in views["links"]}
    assert links == {("mizar/channel", "mizar/relay"): 40, ("mizar/channel", "alcor/telemetry"): 0,
                     ("alcor/telemetry", "deneb/trilium"): 3}, "a call stays on its node when the node serves the tool"
    force = views["force"]
    assert force.count('class="cg-dot') == 5 and 'data-group="deneb"' in force
    assert 'class="cg-group cg-off" data-group="deneb"' in force, "a sleeping node is drawn greyed, not missing"
    assert force.count("cg-unused") == 1 and "a candidate to drop" in force
    assert views["inside"], "the layout keeps every point on the canvas"
