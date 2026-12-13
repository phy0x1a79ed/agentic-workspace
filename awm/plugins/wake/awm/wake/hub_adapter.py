"""The wake plugin's service: the ``machines@1`` backend for this node's home machines.

Run by ``run.sh`` as ``python -m awm.wake.hub_adapter``.
"""

from __future__ import annotations

import asyncio
import logging
from typing import Any

from awm.gatewayclient import ServiceAdapter
from awm.wake import config, machines

NAME = {"name": "name", "type": "string", "required": True, "description": "The machine."}

API_MANIFEST: dict[str, Any] = {
    "functions": [
        {"name": "list", "tool": "wake_list",
         "description": "machines@1: this node's machines, up or down, with what each can do. Wakes nothing.",
         "params": []},
        {"name": "start", "tool": "wake_start",
         "description": "machines@1: send the machine `name` a Wake-on-LAN packet. A guarded machine takes `confirm`.",
         "params": [NAME, {"name": "confirm", "type": "boolean", "required": False,
                           "description": "Tony said yes to this start."}]},
        {"name": "stop", "tool": "wake_stop",
         "description": "machines@1: suspend the machine `name` over ssh. A guarded machine takes `confirm`.",
         "params": [NAME, {"name": "confirm", "type": "boolean", "required": False,
                           "description": "Tony said yes to this stop."}],
         "timeout": 60},
    ],
    "emitters": [],
    "sessions": [],
}


def _confirmed(args: dict) -> bool:
    return args.get("confirm") in (True, "true")


async def _list(args: dict) -> dict:
    return await machines.list_rows(config.load())


async def _start(args: dict) -> dict:
    return await machines.start(config.load(), str(args["name"]), confirm=_confirmed(args))


async def _stop(args: dict) -> dict:
    return await machines.stop(config.load(), str(args["name"]), confirm=_confirmed(args))


HANDLERS = {"list": _list, "start": _start, "stop": _stop}


async def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s %(message)s")
    await ServiceAdapter("wake", API_MANIFEST, HANDLERS).run()


if __name__ == "__main__":
    asyncio.run(main())
