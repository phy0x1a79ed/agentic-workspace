"""The page's conversation with a study's room seat, as a guest in the scope's channel room.

channel on this node holds the scope's room seat, named `<project>/<scope>`. The first look
creates the seat; its room's link stays the same after. The relay keeps the room's messages, so
this module keeps only the links it has looked up.
"""
from __future__ import annotations

import httpx

from awm.gatewayclient import call

_links: dict[str, str] = {}
_http = httpx.AsyncClient(timeout=40)


def _seat_link(listing: dict, name: str) -> str | None:
    for row in listing.get("channels") or []:
        if row.get("kind") == "seat" and row.get("name") == name and row.get("link"):
            return row["link"]
    return None


async def room(project: str, scope: str) -> str:
    key = f"{project}/{scope}"
    if key not in _links:
        link = _seat_link(await call("channel", "list", {"kind": "seat"}, timeout=30), key)
        if link is None:
            made = await call("channel", "open", {"kind": "seat", "action": "create", "name": key}, timeout=90)
            link = made.get("link")
        if not link:
            raise LookupError(f"the room of {key} is not up yet; try again shortly")
        _links[key] = link.rstrip("/")
    return _links[key]


async def relay(project: str, scope: str, method: str, path: str, **kw) -> tuple[str, dict]:
    """One call to the room's relay endpoint. A failed call forgets the link, so the next one asks channel again."""
    link = await room(project, scope)
    try:
        r = await _http.request(method, f"{link}/{path}", **kw)
        r.raise_for_status()
    except httpx.HTTPError:
        _links.pop(f"{project}/{scope}", None)
        raise
    return link, r.json()


async def read(project: str, scope: str, after: int, wait: float) -> dict:
    link, body = await relay(project, scope, "GET", "recv", params={"after": after, "wait": int(min(wait, 25))})
    return {"room": link.rsplit("/", 1)[1], **body}


async def say(project: str, scope: str, text: str, context: dict) -> dict:
    about = " ".join(f"{k}={v}" for k, v in context.items() if v)
    return (await relay(project, scope, "POST", "send",
                        json={"from": "scopeview", "text": f"[{about}]\n{text}" if about else text}))[1]
