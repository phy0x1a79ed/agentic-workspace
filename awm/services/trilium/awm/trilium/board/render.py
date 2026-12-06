"""What the writer puts in a card's notes: labels, the readable body, the record the board reads."""

from __future__ import annotations

import html
import json
from datetime import datetime, timezone
from typing import Any

from awm.trilium.board.ids import COLUMN_IDS, card_note_id

APPROVAL_STATES = ("pending", "approved", "rejected", "expired", "cancelled")


def section_of(card: dict[str, Any]) -> str:
    section = str(card.get("section") or "")
    return section if section in COLUMN_IDS else "idle"


def text(value: Any) -> str:
    """A string for display. An absent value is empty, never the word null."""
    if value is None:
        return ""
    return str(value)


def iso(ts: Any) -> str:
    try:
        return datetime.fromtimestamp(float(ts), timezone.utc).isoformat(timespec="seconds")
    except (TypeError, ValueError, OverflowError):
        return ""


def pending(card: dict[str, Any]) -> list[dict[str, Any]]:
    return [a for a in card.get("approvals") or [] if a.get("state") == "pending"]


def title_of(card: dict[str, Any]) -> str:
    return text(card.get("title")) or text(card.get("scope")) or text(card["card_id"])


def where_of(card: dict[str, Any]) -> str:
    return "/".join(x for x in (text(card.get("project")), text(card.get("scope"))) if x)


def card_labels(card: dict[str, Any]) -> dict[str, str | None]:
    """The labels on a card's note. A None value removes the label."""
    values: dict[str, Any] = {
        "swarmCard": "", "readOnly": "", "cardId": card["card_id"], "sessionId": card.get("session_id"),
        "section": section_of(card), "node": card.get("node"),
        "private": "" if card.get("private") else None,
        "endedAt": int(card["ended_at"]) if card.get("ended_at") else None,
        "sourceNote": card.get("source_note"),
    }
    return {k: None if v is None else str(v) for k, v in values.items()}


def card_body(card: dict[str, Any]) -> str:
    """The card's current state as HTML, so the note reads fresh in the vault."""
    e = html.escape
    head = " · ".join(x for x in (section_of(card).replace("_", " "), text(card.get("status")),
                                  text(card.get("node"))) if x)
    where = where_of(card)
    parts = [f"<h3>{e(head)}</h3>",
             f"<p>Session {e(text(card.get('session_id')))}{' in ' + e(where) if where else ''}, "
             f"updated {e(iso(card.get('updated')))}</p>"]
    if card.get("reason"):
        parts.append(f"<h4>Reason</h4><p>{e(text(card['reason']))}</p>")
    todos = card.get("todos") or []
    if todos:
        rows = "".join(f"<li>[{'x' if t.get('status') == 'completed' else ' '}] "
                       f"{e(text(t.get('subject')))}</li>" for t in todos)
        parts.append(f"<h4>Todos</h4><ul>{rows}</ul>")
    return "".join(parts)


def card_record(card: dict[str, Any]) -> str:
    """The JSON the board's drawer reads: the session's place and link, its asks, newest last,
    and approvals, its plan and todos."""
    approvals = sorted(card.get("approvals") or [],
                       key=lambda a: (a.get("state") != "pending", -float(a.get("requested_at") or 0)))
    keep = ("card_id", "session_id", "node", "name", "status", "state", "reason", "asks", "plan", "todos",
            "rc_url", "project", "scope", "source_note", "created", "ended_at")
    return json.dumps({**{k: card.get(k) for k in keep}, "title": title_of(card), "section": section_of(card),
                       "private": bool(card.get("private")), "approvals": approvals}, sort_keys=True)


def active_of(card: dict[str, Any]) -> int:
    """When the session last did something Tony sorts by: it started or asked. Todo and state
    churn is left out, so working sessions keep their order."""
    return int(max([float(card.get("created") or 0)] + [float(a.get("at") or 0) for a in card.get("asks") or []]))


def card_state(card: dict[str, Any]) -> str:
    """One live card as the panels draw it: the value of its label on the package note."""
    doing = next((t.get("subject") or t.get("content") for t in card.get("todos") or []
                  if t.get("status") == "in_progress"), None) or card.get("status")
    section = section_of(card)
    values = {"title": title_of(card), "section": section, "node": card.get("node"),
              "session": card.get("session_id"), "where": where_of(card),
              "line": (card.get("reason") if section == "needs_you" else None) or doing,
              "created": int(card.get("created") or 0), "active": active_of(card),
              "approvals": len(pending(card)),
              "private": bool(card.get("private"))}
    return json.dumps({k: v for k, v in values.items() if v}, separators=(",", ":"), ensure_ascii=False)


def marker_html(card: dict[str, Any]) -> str:
    """The marker note under a source note: a link to the real card, with no stats."""
    e = html.escape
    nid = card_note_id(card["card_id"])
    node = f" on {e(text(card.get('node')))}" if card.get("node") else ""
    return (f'<p>An agent started from this note{node}: '
            f'<a class="reference-link" href="#root/{nid}">{e(title_of(card))}</a>.</p>')


def marker_title(card: dict[str, Any]) -> str:
    return f"Agent: {title_of(card)}"
