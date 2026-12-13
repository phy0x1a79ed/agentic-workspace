"""Wake-on-LAN: build the magic packet and send it, and probe whether a machine answers."""

from __future__ import annotations

import asyncio
import socket
from collections.abc import Callable
from typing import Any

from awm.wake.config import Target

PORT = 9
#: Sent to the subnet broadcast and the limited broadcast, as the hand script did.
LIMITED_BROADCAST = "255.255.255.255"


def packet(mac: str) -> bytes:
    raw = bytes.fromhex(mac.replace(":", "").replace("-", ""))
    if len(raw) != 6:
        raise ValueError(f"`{mac}` is not a MAC address")
    return b"\xff" * 6 + raw * 16


def send(target: Target, sock_factory: Callable[[], Any] | None = None) -> list[str]:
    """Send the packet to every broadcast address of ``target``. Needs no root."""
    make = sock_factory or (lambda: socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
    data = packet(target.mac)
    sent = []
    with make() as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        for addr in dict.fromkeys((target.broadcast, LIMITED_BROADCAST)):
            sock.sendto(data, (addr, PORT))
            sent.append(addr)
    return sent


async def answers(host: str, port: int, timeout: float = 3.0) -> bool:
    try:
        _, writer = await asyncio.wait_for(asyncio.open_connection(host, port), timeout)
    except (OSError, asyncio.TimeoutError):
        return False
    writer.close()
    try:
        await writer.wait_closed()
    except OSError:
        pass
    return True
