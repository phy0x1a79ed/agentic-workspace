"""The arbutus plugin's service: the machines@1 backend for the Arbutus OpenStack project.

Run by ``run.sh`` as ``python -m awm.arbutus.hub_adapter``.
"""

from __future__ import annotations

import asyncio
import logging
from typing import Any

from awm.arbutus import config
from awm.arbutus.admin import Admin
from awm.arbutus.machines import Backend
from awm.arbutus.openstack import Cloud
from awm.gatewayclient import ServiceAdapter

NAME = {"name": "name", "type": "string", "required": True, "description": "The server's name."}
CONFIRM = {"name": "confirm", "type": "boolean", "required": False,
           "description": "Tony said yes: a Terraform server needs it to start or stop."}


def _opt(name: str, description: str, type_: str = "string") -> dict[str, Any]:
    return {"name": name, "type": type_, "required": False, "description": description}


API_MANIFEST: dict[str, Any] = {
    "functions": [
        {"name": "list", "tool": "arbutus_list",
         "description": "machines@1: every server in the Arbutus project, up or down, with what each can do.",
         "params": []},
        {"name": "start", "tool": "arbutus_start", "description": "machines@1: start the server `name`.",
         "params": [NAME, CONFIRM]},
        {"name": "stop", "tool": "arbutus_stop", "description": "machines@1: stop the server `name`.",
         "params": [NAME, CONFIRM]},
        {"name": "create", "tool": "arbutus_create",
         "description": ("machines@1: create the server `name`, tagged as this backend's, on the "
                         "private network. Defaults come from arbutus.toml."),
         "params": [NAME, _opt("image", "Image name."), _opt("flavor", "Flavor name."),
                    _opt("network", "Network name."), _opt("key_name", "Keypair name."),
                    _opt("security_groups", "Security group names.", "array")]},
        {"name": "destroy", "tool": "arbutus_destroy",
         "description": "machines@1: delete the server `name`. Only a server this backend made, with no volume attached.",
         "params": [NAME, CONFIRM]},
    ],
    "emitters": [],
    "sessions": [],
}

_backend: Backend | None = None


def backend() -> Backend:
    global _backend
    if _backend is None:
        settings = config.load_settings()
        _backend = Backend(settings, Cloud(config.credential(settings.cloud)), Admin(settings))
    return _backend


def _confirmed(args: dict) -> bool:
    return args.get("confirm") in (True, "true")


async def _list(args: dict) -> dict:
    return await backend().list()


async def _start(args: dict) -> dict:
    return await backend().start(str(args["name"]), _confirmed(args))


async def _stop(args: dict) -> dict:
    return await backend().stop(str(args["name"]), _confirmed(args))


async def _create(args: dict) -> dict:
    return await backend().create(str(args["name"]), args)


async def _destroy(args: dict) -> dict:
    return await backend().destroy(str(args["name"]), _confirmed(args))


HANDLERS = {"list": _list, "start": _start, "stop": _stop, "create": _create, "destroy": _destroy}


async def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s %(message)s")
    await ServiceAdapter("arbutus", API_MANIFEST, HANDLERS).run()


if __name__ == "__main__":
    asyncio.run(main())
