"""The inbound exchange a handler serves, which every call it makes inherits."""

from __future__ import annotations

import contextvars
from dataclasses import dataclass, field


@dataclass
class Inbound:
    """``caller`` is ``{node, lane, plugin, trust?, scope?, session?, ...}``. ``identity`` is
    what the call's token resolved to. ``experimental`` collects the bit of every answer the
    handler's own calls got, so the reply can carry it."""

    caller: dict
    token: str | None = None
    chain: list = field(default_factory=list)
    identity: dict | None = None
    stable: bool = False
    experimental: bool = False


_current: contextvars.ContextVar[Inbound | None] = contextvars.ContextVar("awm_inbound", default=None)


def current() -> Inbound | None:
    """The exchange this code serves, or None outside one."""
    return _current.get()


def activate(inbound: Inbound | None) -> None:
    _current.set(inbound)
