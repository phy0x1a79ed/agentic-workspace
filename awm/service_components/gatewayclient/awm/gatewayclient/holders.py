"""Who holds a pushed channel, a social seat or a channel room, and how to tell they are gone (channels.md R69).

The holder is never named by the model: it is the session behind the call, read from the
identity of the call's token (``identity.md``), on whichever node that session runs. A line is
typed into the holder through ``reflection message``, so a holder is a background session or
an isolated session, named by its R9 id (``channels.md`` R111). The verb that takes a holder
declares ``identity = true``, so the gateway mints the token.
"""

from __future__ import annotations

import logging

from awm import gatewayclient

log = logging.getLogger("awm.gatewayclient.holders")

_DEAD_STATES = ("gone", "stopped")

ISOLATED = "isolated"
# Session kinds that run without a terminal and so can hold a lock.
HOLDER_KINDS = ("bg", "web", ISOLATED)


class HolderError(ValueError):
    """The calling session cannot hold a channel. The message says why."""


def caller(*, what: str = "a channel") -> dict:
    """The session behind the call this code serves, as ``{node, session, name}``, or a
    :class:`HolderError`. ``what`` names the held thing in the refusal."""
    ident = gatewayclient.identity() or {}
    if not ident.get("node") or not ident.get("session"):
        raise HolderError(f"no calling session reached {what}: it is held by a "
                          "running agent session, so call this from one")
    if ident.get("kind") not in HOLDER_KINDS:
        raise HolderError(f"only a background session, or an isolated one, can hold {what}: "
                          "each message is typed into the holder's prompt")
    return {"node": ident["node"], "session": str(ident["session"]), "name": str(ident.get("name") or "")}


def _session_rows() -> list[dict] | None:
    """Every session on this node, from ``reflection list_other``, or None.

    None when reflection cannot answer, when a harness plugin errored, or when the rows carry
    no R9 ``session_id``: "could not tell" closes nothing.
    """
    try:
        out = gatewayclient.call_sync("reflection", "list_other", {}, timeout=30.0)
    except Exception as exc:  # noqa: BLE001 — "could not tell" closes nothing
        log.info("reflection list_other failed: %s", exc)
        return None
    if not isinstance(out, dict) or out.get("ok") is False or out.get("errors"):
        return None
    rows = [r for r in out.get("sessions") or [] if isinstance(r, dict)]
    if not rows or not all(r.get("session_id") for r in rows):
        return None
    return rows


def row_live(row: dict) -> bool:
    """Whether a ``reflection list_other`` row is a running session."""
    return (row.get("state") not in _DEAD_STATES and row.get("live") is not False
            and row.get("alive") is not False)


def live_sessions() -> set[str] | None:
    """The R9 ids of the sessions running on this node, or None when it cannot tell.

    Blocking: call it off the event loop.
    """
    rows = _session_rows()
    if rows is None:
        return None
    return {str(r["session_id"]).lower() for r in rows if row_live(r)}
