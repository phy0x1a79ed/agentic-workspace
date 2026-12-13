"""Private marks: who counts as a caller from another node, what a mark covers, and how the file fails."""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

import pytest

import awm.config as config
from awm.config import privacy

pytestmark = [pytest.mark.unit]


@pytest.fixture(autouse=True)
def awm_dir(monkeypatch, tmp_path):
    d = tmp_path / ".awm"
    d.mkdir()
    monkeypatch.setattr(config, "AWM_DIR", d)
    monkeypatch.setattr(config, "WORKSPACE_ROOT", tmp_path)
    return d


@pytest.fixture()
def projects(tmp_path):
    root = tmp_path / "projects"
    (root / "avatar" / "Avatar" / "dev").mkdir(parents=True)
    (root / "avatar2").mkdir()
    (root / "awm" / "svc-a").mkdir(parents=True)
    return root


def _mark(projects, project, scope=None):
    path = projects / project / scope if scope else projects / project
    return {"project": project, "scope": scope, "path": str(path)}


EDGE = {"node": "altair", "lane": "edge"}
LOCAL = {"node": "mizar", "lane": "local"}


@pytest.mark.parametrize("caller,edge", [
    (EDGE, True), (LOCAL, False), ({"node": "mizar", "lane": "service"}, False), (None, False), ("peer:x", False),
])
def test_from_edge(caller, edge):
    assert privacy.from_edge(caller) is edge


def test_missing_file_means_no_marks(projects):
    assert privacy.marks() == []
    assert not privacy.hidden("avatar")
    assert not privacy.hidden_path(projects / "avatar")
    rows = [{"project": "avatar"}]
    assert privacy.visible_rows(rows, EDGE) == rows


def test_project_mark_hides_project_and_nested_scopes(projects):
    privacy.write_marks([_mark(projects, "avatar")])
    assert privacy.hidden("avatar")
    assert privacy.hidden("avatar", "Avatar")
    assert privacy.hidden("avatar", "Avatar/dev")
    assert not privacy.hidden("avatar2")
    assert not privacy.hidden("awm", "svc-a")


def test_scope_mark_hides_that_scope_and_nested_ones(projects):
    privacy.write_marks([_mark(projects, "avatar", "Avatar")])
    assert privacy.hidden("avatar", "Avatar")
    assert privacy.hidden("avatar", "Avatar/dev")
    assert not privacy.hidden("avatar", "Avatar2")
    assert not privacy.hidden("avatar")
    assert not privacy.hidden("avatar", "Mate-Engine")


def test_path_prefix_is_component_wise(projects):
    privacy.write_marks([_mark(projects, "avatar")])
    assert privacy.hidden_path(projects / "avatar")
    assert privacy.hidden_path(str(projects / "avatar" / "Mate-Engine" / "x.md"))
    assert privacy.hidden_path(str(projects / "avatar" / "Avatar" / ".." / "PLAN.md"))
    assert not privacy.hidden_path(projects / "avatar2")
    assert not privacy.hidden_path(projects / "avatar2" / "x")
    assert not privacy.hidden_path(projects)
    assert not privacy.hidden_path("")


def test_relative_paths_resolve_against_the_workspace(projects):
    privacy.write_marks([_mark(projects, "avatar")])
    assert privacy.hidden_path("projects/avatar/Avatar")
    assert not privacy.hidden_path("projects/awm")


def test_path_through_a_symlink_is_hidden(projects, tmp_path):
    privacy.write_marks([_mark(projects, "avatar")])
    link = tmp_path / "shortcut"
    link.symlink_to(projects / "avatar")
    assert privacy.hidden_path(link / "Avatar")


def test_slug_rule_matches_claude_code():
    assert privacy.slug("/home/tony/agentic_workspace/projects/awm/svc-scopes") == \
        "-home-tony-agentic-workspace-projects-awm-svc-scopes"
    assert privacy.slug("/home/tony/agentic_workspace/projects/awm/.bare") == \
        "-home-tony-agentic-workspace-projects-awm--bare"


def test_slug_equality_and_prefix(projects):
    privacy.write_marks([_mark(projects, "avatar")])
    base = privacy.slug(projects / "avatar")
    assert privacy.hidden_slug(base)
    assert privacy.hidden_slug(base + "-Avatar-dev")
    assert privacy.hidden_slug(base + "--claude")
    assert not privacy.hidden_slug(privacy.slug(projects / "avatar2"))
    assert not privacy.hidden_slug(base + "2-Avatar")
    assert not privacy.hidden_slug(privacy.slug(projects / "awm"))


def test_visible_rows_filters_only_for_a_caller_from_another_node(projects):
    privacy.write_marks([_mark(projects, "avatar")])
    rows = [
        {"project": "avatar", "scope": "Avatar/dev"},
        {"project": "awm", "scope": "svc-a"},
        {"name": "loose", "cwd": str(projects / "avatar" / "Mate-Engine")},
        {"name": "tree", "worktree": str(projects / "avatar2")},
        {"repo_path": str(projects / "avatar" / ".bare")},
        "not-a-dict",
    ]
    assert privacy.visible_rows(rows, None) is rows
    assert privacy.visible_rows(rows, LOCAL) is rows
    assert privacy.visible_rows(rows, EDGE) == [
        {"project": "awm", "scope": "svc-a"},
        {"name": "tree", "worktree": str(projects / "avatar2")},
        "not-a-dict",
    ]


def test_scope_mark_rows(projects):
    privacy.write_marks([_mark(projects, "avatar", "Avatar")])
    rows = [{"project": "avatar"}, {"project": "avatar", "scope": "Avatar/dev"},
            {"project": "avatar", "scope": "Mate-Engine"}]
    assert privacy.visible_rows(rows, EDGE) == [rows[0], rows[2]]


def test_reloads_when_the_file_changes(projects, awm_dir):
    privacy.write_marks([_mark(projects, "avatar")])
    assert privacy.hidden("avatar")
    privacy.write_marks([_mark(projects, "awm")])
    assert not privacy.hidden("avatar")
    assert privacy.hidden("awm")
    path = awm_dir / "marks" / "private.json"
    doc = json.loads(path.read_text())
    doc["marks"][0]["project"] = "aw"
    path.write_text(json.dumps(doc))
    st = path.stat()
    os.utime(path, ns=(st.st_atime_ns, st.st_mtime_ns + 1_000_000))
    assert privacy.hidden("aw")
    path.unlink()
    assert not privacy.hidden("aw")


@pytest.mark.parametrize("body", [
    "{not json",
    "[]",
    json.dumps({"version": 2, "marks": []}),
    json.dumps({"version": 1, "marks": {}}),
    json.dumps({"version": 1, "marks": [{"project": "p"}]}),
    json.dumps({"version": 1, "marks": [{"project": "p", "scope": None, "path": "rel"}]}),
    json.dumps({"version": 1, "marks": [{"project": "", "scope": None, "path": "/x"}]}),
])
def test_a_broken_file_fails_closed(awm_dir, projects, body):
    (awm_dir / "private.json").write_text(body)
    assert privacy.hidden("anything")
    assert privacy.hidden("anything", "at/all")
    assert privacy.hidden_path("/etc")
    assert privacy.hidden_slug("-home-tony")
    assert privacy.visible_rows([{"project": "awm"}, "x"], EDGE) == []
    assert privacy.visible_rows([{"project": "awm"}], LOCAL) == [{"project": "awm"}]
    assert privacy.refuses({"project": "awm"})
    assert privacy.refuses({"path": "/tmp"})
    assert privacy.refuses({"query": "notes"})
    assert not privacy.refuses(None)
    assert privacy.emit_hidden({"any": 1})
    with pytest.raises(privacy.MarksUnreadable):
        privacy.marks()


def test_refuses(projects):
    privacy.write_marks([_mark(projects, "avatar"), _mark(projects, "awm", "svc-a")])
    assert privacy.refuses({"project": "avatar"})
    assert privacy.refuses({"project": "avatar", "scope": "Mate-Engine"})
    assert privacy.refuses({"project": "awm", "scope": "svc-a"})
    assert privacy.refuses({"project": "awm", "scope": "svc-a/sub"})
    assert not privacy.refuses({"project": "awm"})
    assert not privacy.refuses({"project": "awm", "scope": "svc-b"})
    assert privacy.refuses({"cwd": str(projects / "avatar" / "Avatar")})
    assert privacy.refuses({"scope": str(projects / "awm" / "svc-a")})
    assert privacy.refuses({"worktree": str(projects / "avatar")})
    assert privacy.refuses({"path": str(projects / "avatar" / "x")})
    assert not privacy.refuses({"path": str(projects / "avatar2")})
    assert not privacy.refuses({"scope": "svc-a"})
    assert not privacy.refuses({"query": "avatar"})
    assert not privacy.refuses(None)
    assert not privacy.refuses({"project": 3, "path": 4})
    assert privacy.refuses({"project": "task:avatar"})
    assert privacy.refuses({"scope": "user:proj:avatar"})
    assert privacy.refuses({"projects": ["open", "avatar"]})
    assert privacy.refuses({"deep": {"list": ["projects/avatar/Avatar"]}})
    assert privacy.refuses({"a": {"b": {"c": [str(projects / "avatar")]}}})
    assert not privacy.refuses({"a": {"b": {"c": {"d": [str(projects / "avatar")]}}}}), "deeper than 4 is not searched"
    assert not privacy.refuses({"project": "open", "body": "projects are fun"})


def test_emit_hidden(projects):
    privacy.write_marks([_mark(projects, "avatar")])
    assert privacy.emit_hidden({"project": "x", "post": {"project": "avatar"}})
    assert privacy.emit_hidden({"cwd": str(projects / "avatar" / "Avatar")})
    assert not privacy.emit_hidden({"project": "open", "post": {"body": "hi"}})
    assert not privacy.emit_hidden("text")


def test_write_marks_rejects_bad_entries_and_leaves_no_temp(awm_dir, projects):
    with pytest.raises(privacy.MarksUnreadable):
        privacy.write_marks([{"project": "p", "scope": None, "path": "relative"}])
    written = privacy.write_marks([_mark(projects, "avatar")])
    assert privacy.marks() == written
    assert json.loads((awm_dir / "private.json").read_text())["version"] == 1
    assert sorted(p.name for p in awm_dir.iterdir()) == ["marks", "private.json"]
    assert sorted(p.name for p in (awm_dir / "marks").iterdir()) == ["private.json"]


def test_write_marks_puts_the_file_in_marks_and_links_the_old_path(awm_dir, projects):
    (awm_dir / "private.json").write_text(json.dumps({"version": 1, "marks": []}))
    privacy.write_marks([_mark(projects, "avatar")])
    legacy, file = awm_dir / "private.json", awm_dir / "marks" / "private.json"
    assert legacy.is_symlink() and os.readlink(legacy) == "marks/private.json"
    assert legacy.samefile(file)
    assert file.stat().st_mode & 0o777 == 0o640
    assert (awm_dir / "marks").stat().st_mode & 0o777 == 0o750
    assert privacy.marks_path() == file and privacy.hidden("avatar")


def test_a_node_not_yet_moved_reads_the_old_file(awm_dir, projects):
    (awm_dir / "private.json").write_text(json.dumps({"version": 1, "marks": [_mark(projects, "avatar")]}))
    assert privacy.marks_path() == awm_dir / "private.json"
    assert privacy.hidden("avatar")


def test_an_empty_marks_dir_means_no_marks(awm_dir):
    (awm_dir / "marks").mkdir()
    assert privacy.marks() == []


@pytest.mark.parametrize("where", ["legacy", "marks"])
def test_a_dangling_link_fails_closed(awm_dir, where):
    if where == "marks":
        (awm_dir / "marks").mkdir()
        (awm_dir / "marks" / "private.json").symlink_to(awm_dir / "gone.json")
    else:
        (awm_dir / "private.json").symlink_to("marks/private.json")
    assert privacy.hidden("anything")
    assert privacy.visible_rows([{"project": "awm"}], EDGE) == []
    with pytest.raises(privacy.MarksUnreadable):
        privacy.marks()


def test_a_project_channel_names_the_project(projects):
    privacy.write_marks([_mark(projects, "avatar")])
    assert privacy.hidden("", "project:avatar")
    assert not privacy.hidden("", "project:avatar2")
    assert privacy.visible_rows([{"project": "", "scope": "project:avatar"},
                                 {"project": "", "scope": "workspace"}], EDGE) == [{"project": "", "scope": "workspace"}]
    assert privacy.refuses({"scope": "project:avatar"})
    assert not privacy.refuses({"scope": "dev"})


@pytest.mark.parametrize("project,scope,want", [
    ("task:avatar", None, ("avatar", None)),
    ("", "user:proj:avatar", ("avatar", None)),
    (None, "project:avatar", ("avatar", None)),
    ("", "project:", (None, None)),
    ("awm", "svc-a", ("awm", "svc-a")),
    ("awm", "user:proj:avatar", ("awm", "user:proj:avatar")),
    ("", "dev", (None, "dev")),
])
def test_canonical_names_the_project_a_spelling_means(project, scope, want):
    assert privacy.canonical(project, scope) == want


def test_transcript_entered_reads_every_cwd(projects, tmp_path):
    t = tmp_path / "s.jsonl"
    t.write_text(json.dumps({"cwd": str(projects)}) + "\n" + json.dumps({"cwd": str(projects / "avatar2")}) + "\n")
    privacy.write_marks([_mark(projects, "avatar")])
    assert not privacy.transcript_entered(t)
    with t.open("a") as fh:
        fh.write(json.dumps({"cwd": str(projects / "avatar" / "Avatar" / "dev")}) + "\n")
    assert privacy.transcript_entered(t)
    assert not privacy.transcript_entered(tmp_path / "missing.jsonl")


SCRIPT = Path(__file__).resolve().parents[4] / "scripts" / "marks-dir.sh"


def test_the_deploy_step_moves_the_file_and_is_idempotent(awm_dir, projects):
    legacy = awm_dir / "private.json"
    legacy.write_text(json.dumps({"version": 1, "marks": [_mark(projects, "avatar")]}))
    for _ in range(2):
        subprocess.run([str(SCRIPT), str(awm_dir)], check=True)
        assert legacy.is_symlink() and os.readlink(legacy) == "marks/private.json"
        assert (awm_dir / "marks" / "private.json").stat().st_mode & 0o777 == 0o640
        assert privacy.marks_path() == awm_dir / "marks" / "private.json"
        assert privacy.hidden("avatar")


def test_the_deploy_step_on_a_node_with_no_marks_leaves_no_link(awm_dir):
    subprocess.run([str(SCRIPT), str(awm_dir)], check=True)
    assert (awm_dir / "marks").is_dir() and not os.path.lexists(awm_dir / "private.json")
    assert privacy.marks() == []


def test_the_deploy_step_takes_an_old_writer_s_file_over_a_stale_copy(awm_dir, projects):
    subprocess.run([str(SCRIPT), str(awm_dir)], check=True)
    privacy.write_marks([_mark(projects, "awm")])
    legacy = awm_dir / "private.json"
    legacy.unlink()
    legacy.write_text(json.dumps({"version": 1, "marks": [_mark(projects, "avatar")]}))
    subprocess.run([str(SCRIPT), str(awm_dir)], check=True)
    assert legacy.is_symlink()
    assert privacy.hidden("avatar") and not privacy.hidden("awm")
