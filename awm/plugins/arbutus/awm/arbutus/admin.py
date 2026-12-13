"""Every change to Arbutus runs in shogun's admin account (fleet.md R91 item 4).

The login account that runs this backend holds only the read-only cloud. The admin account
holds the member credential and admits only a certificate from an alcor ``admin_ssh`` grant
for shogun, the route arbutus-infra's ``scripts/tf`` applies take. A change runs there as one
``openstack`` command over ``ssh shogun-admin``. With no live grant it refuses and names the
grant, and it never falls back to the login account's credential.
"""

from __future__ import annotations

import asyncio
import json
import shlex
import time
from collections.abc import Awaitable, Callable
from pathlib import Path

from cryptography.hazmat.primitives.serialization import SSHCertificate, load_ssh_public_identity

from awm.arbutus.config import Settings

#: A command's argv in, its exit code, stdout and stderr out.
Runner = Callable[[list[str]], Awaitable[tuple[int, str, str]]]


class GrantMissing(Exception):
    """No live admin_ssh grant for shogun; the message says how to get one."""


class AdminError(RuntimeError):
    """The admin account ran the command and it failed."""


async def run_process(argv: list[str]) -> tuple[int, str, str]:
    proc = await asyncio.create_subprocess_exec(*argv, stdin=asyncio.subprocess.DEVNULL,
                                                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
    out, err = await proc.communicate()
    return proc.returncode or 0, out.decode(errors="replace"), err.decode(errors="replace")


class Admin:
    def __init__(self, settings: Settings, run: Runner = run_process, clock: Callable[[], float] = time.time):
        self.settings = settings
        self.run = run
        self.clock = clock
        self.principal = f"{settings.admin_user}@{settings.host}"

    def grant(self, verb: str) -> str:
        return (f"{verb} on Arbutus runs in {self.settings.host}'s admin account and needs an admin_ssh grant for "
                f"{self.settings.host}: ask operations approval_request with kind credential and payload "
                f"{{mint: ssh_cert, pubkey: <{self.settings.admin_key}.pub>, nodes: [{self.settings.host}]}}, "
                f"have Tony or Ryan approve it, write the certificate to {self.cert_path()}, "
                f"then call {verb} again")

    def cert_path(self) -> Path:
        return Path(self.settings.admin_key + "-cert.pub").expanduser()

    def check(self, verb: str) -> None:
        path = self.cert_path()
        try:
            cert = load_ssh_public_identity(path.read_bytes())
        except FileNotFoundError:
            raise GrantMissing(f"no certificate at {path}. {self.grant(verb)}") from None
        except ValueError as exc:
            raise GrantMissing(f"{path} is no certificate ({exc}). {self.grant(verb)}") from None
        if not isinstance(cert, SSHCertificate):
            raise GrantMissing(f"{path} is a key, not a certificate. {self.grant(verb)}")
        if self.principal.encode() not in cert.valid_principals:
            raise GrantMissing(f"the certificate at {path} does not name {self.principal}. {self.grant(verb)}")
        if not cert.valid_after <= self.clock() < cert.valid_before:
            raise GrantMissing(f"the grant at {path} is not live now. {self.grant(verb)}")

    async def openstack(self, verb: str, *args: str) -> str:
        """Run ``openstack --os-cloud <admin cloud> server <args>`` in the admin account."""
        self.check(verb)
        command = shlex.join(["openstack", "--os-cloud", self.settings.admin_cloud, "server", *args])
        code, out, err = await self.run(["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10",
                                         self.settings.admin_host, command])
        if code == 255 and "Permission denied" in err:
            raise GrantMissing(f"{self.settings.admin_host} refused the certificate: {err.strip()}. {self.grant(verb)}")
        if code != 0:
            raise AdminError(f"openstack server {args[0]} in the admin account: {(err or out).strip()[:300]}")
        return out

    async def start(self, server_id: str) -> None:
        await self.openstack("start", "start", server_id)

    async def stop(self, server_id: str) -> None:
        await self.openstack("stop", "stop", server_id)

    async def delete(self, server_id: str) -> None:
        await self.openstack("destroy", "delete", server_id)

    async def create(self, name: str, image: str, flavor: str, network: str, key_name: str | None,
                     security_groups: list[str], tag: tuple[str, str]) -> str:
        args = ["create", "--image", image, "--flavor", flavor, "--network", network, "--property", "=".join(tag)]
        if key_name:
            args += ["--key-name", key_name]
        for group in security_groups:
            args += ["--security-group", group]
        out = await self.openstack("create", *args, "-f", "json", name)
        return str(json.loads(out)["id"])
