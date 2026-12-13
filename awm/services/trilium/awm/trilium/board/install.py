"""The Control panel, Fleet status and the bot button, as notes in the vault (queue.md R61, fleet.md R147).

``install`` is idempotent and writes only what differs, so the writer runs it at each start and
``awm trilium board_install`` runs it by hand. The page is a code note the vault executes: the
render note names it in a ``renderNote`` relation, the page holds a frontend script, and one
script note with ``#run=frontendStartup`` adds the bot button to every ordinary note.
"""

from __future__ import annotations

import json
import os
from importlib import resources
from typing import Any

from awm.trilium.board import ids
from awm.trilium.board.fence import Fence
from awm.trilium.board.writer import MARK

DEFAULT_ALCOR_ORIGIN = "https://auth.tony-xy-liu.com"
ASSETS = resources.files("awm.trilium.board") / "assets"


def alcor_origin() -> str:
    return (os.environ.get("AWM_TRILIUM_ALCOR_ORIGIN") or DEFAULT_ALCOR_ORIGIN).rstrip("/")


def _asset(name: str, *libs: str) -> str:
    """A page, with the shared CSS in its stylesheet or the shared library, then `libs`, in front of
    its script.

    The overlays, toasts and menus are appended to the document, outside the render note's own
    container, so the script also puts the shared CSS in the document head."""
    text = (ASSETS / name).read_text()
    if name.endswith(".html"):
        return text.replace("/*COMMON*/", (ASSETS / "common.css").read_text())
    css = json.dumps((ASSETS / "common.css").read_text())
    return "\n".join([f"const AWM_COMMON_CSS = {css};", *((ASSETS / n).read_text() for n in ("lib.js", *libs)), text])


def _code(fence: Fence, parent: str, note_id: str, title: str, mime: str, text: str,
          labels: dict[str, str | None] | None = None) -> None:
    if fence.note(note_id) is None:
        fence.create(parent, title, "code", text, note_id=note_id, mime=mime, labels=labels)
    else:
        fence.update(note_id, title=title, mime=mime, content=text, labels=labels)


def _render_note(fence: Fence, parent: str, note_id: str, title: str,
                 labels: dict[str, str | None]) -> None:
    if fence.note(note_id) is None:
        fence.create(parent, title, "render", note_id=note_id, labels=labels)
    else:
        fence.update(note_id, title=title, type_="render", labels=labels)


def ensure_tasks(fence: Fence, parent: str = ids.BOOK_ID) -> None:
    """The tasks book and one folder per section. They are read-only to Tony in the vault."""
    if fence.note(ids.TASKS_ID) is None:
        fence.create(parent, "tasks", "book", note_id=ids.TASKS_ID,
                     labels={**ids.MANAGED, "swarmTasks": ""})
    else:
        fence.place_root(ids.TASKS_ID, parent)
    for section, note_id, title in ids.COLUMNS:
        if fence.note(note_id) is None:
            fence.create(ids.TASKS_ID, title, "book", note_id=note_id,
                         labels={**ids.MANAGED, "swarmColumn": section})
    if fence.note(ids.STATE_ID) is None:
        fence.create(ids.TASKS_ID, "live cards", "code", "{}", note_id=ids.STATE_ID,
                     mime="application/json", labels={**ids.MANAGED, "swarmState": ""})


def _heal_mark(fence: Fence) -> None:
    """With no live card in the package, alcor resends every card from the start, which fills
    the package and any empty card folder."""
    state = fence.note(ids.STATE_ID) or {}
    if not any(a.get("name", "").startswith("card_") for a in state.get("attributes") or []):
        fence.update(ids.TASKS_ID, labels={MARK: "0"})


def install(fence: Fence, parent: str = ids.BOOK_ID) -> dict[str, Any]:
    """Create or update the Control panel, Fleet status, their data folders and the bot button
    and shell scripts."""
    origin = alcor_origin()
    labels = {"alcorOrigin": origin, "approverOrigin": None}
    _render_note(fence, parent, ids.ROOT_ID, "Control panel", {"swarmBoard": "", **labels})
    _code(fence, ids.ROOT_ID, ids.PAGE_ID, "control panel page", "text/html", _asset("board.html"))
    _code(fence, ids.PAGE_ID, ids.SCRIPT_ID, "board.js", ids.FRONTEND_JS, _asset("board.js"))
    fence.relation(ids.ROOT_ID, "renderNote", ids.PAGE_ID)
    _render_note(fence, parent, ids.FLEET_ID, "Fleet status", {"swarmFleet": ""})
    fence.place_root(ids.FLEET_ID, parent)
    _code(fence, ids.FLEET_ID, ids.FLEET_PAGE_ID, "fleet status page", "text/html", _asset("fleet.html"))
    _code(fence, ids.FLEET_PAGE_ID, ids.FLEET_SCRIPT_ID, "fleet.js", ids.FRONTEND_JS, _asset("fleet.js", "callgraph.js"))
    fence.relation(ids.FLEET_ID, "renderNote", ids.FLEET_PAGE_ID)
    _code(fence, ids.ROOT_ID, ids.BOT_SCRIPT_ID, "bot button.js", ids.FRONTEND_JS,
          _asset("bot.js"), labels={"run": "frontendStartup", "swarmBot": ""})
    _code(fence, ids.ROOT_ID, ids.SHELL_SCRIPT_ID, "shell.js", ids.FRONTEND_JS,
          (ASSETS / "shell.js").read_text(), labels={"run": "frontendStartup", "swarmShell": ""})
    if fence.note(ids.OPS_ID) is None:
        fence.create(ids.ROOT_ID, "Ops data", "book", note_id=ids.OPS_ID, labels=ids.MANAGED)
    ensure_tasks(fence, ids.ROOT_ID)
    _heal_mark(fence)
    return {"board": ids.ROOT_ID, "fleet": ids.FLEET_ID, "ops": ids.OPS_ID, "tasks": ids.TASKS_ID,
            "bot": ids.BOT_SCRIPT_ID, "shell": ids.SHELL_SCRIPT_ID, "alcor_origin": origin}
