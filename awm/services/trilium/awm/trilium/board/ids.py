"""Fixed note ids, so a re-run of the writer finds the note it made (queue.md R61)."""

from __future__ import annotations

BOOK_ID = "iF0A3SWEGqUx"
ROOT_ID = "awmSwarmBoard"
TASKS_ID = "awmSwarmTasks"
PAGE_ID = "awmSwarmBoardPage"
SCRIPT_ID = "awmSwarmBoardJs"
BOT_SCRIPT_ID = "awmSwarmBotJs"
FLEET_ID = "awmSwarmFleet"
FLEET_PAGE_ID = "awmSwarmFleetPage"
FLEET_SCRIPT_ID = "awmSwarmFleetJs"
SHELL_SCRIPT_ID = "awmSwarmShellJs"
OPS_ID = "awmSwarmOps"
ROSTER_ID = "awmSwarmRoster"
PORTALS_ID = "awmSwarmPortals"
#: The Ops page and its script, before Ops joined the Control panel. Install deletes them.
LEGACY_OPS_PAGE_ID = "awmSwarmOpsPage"
LEGACY_OPS_SCRIPT_ID = "awmSwarmOpsJs"

#: The three subtrees the writer owns. Nothing else is written, bar the two acts of fleet.md R106.
ROOTS = (TASKS_ID, OPS_ID, ROOT_ID)

#: Section folders under tasks, in board order: (card section, folder note id, folder title).
COLUMNS = (("needs_you", "awmSwarmColNeedsYou", "Needs you"),
           ("working", "awmSwarmColWorking", "Working"),
           ("idle", "awmSwarmColIdle", "Idle"),
           ("ended", "awmSwarmColEnded", "Ended"))
COLUMN_IDS = {section: note_id for section, note_id, _ in COLUMNS}

#: The folders of the task board. Install deletes them with the task cards they hold.
LEGACY_COLUMN_IDS = ("awmSwarmColHistory", "awmSwarmColStale")

MANAGED = {"agentManaged": "", "readOnly": ""}
MARKDOWN = "text/x-markdown"
FRONTEND_JS = "application/javascript;env=frontend"


def card_note_id(card_id: str) -> str:
    """A note id that ETAPI accepts for any card id."""
    return "swc" + card_id.encode().hex()


def record_note_id(card_id: str) -> str:
    return "swr" + card_id.encode().hex()


def marker_note_id(card_id: str) -> str:
    return "swk" + card_id.encode().hex()
