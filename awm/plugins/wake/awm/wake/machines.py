"""The ``machines@1`` backend (docs/contracts/machines.md): the home machines in this node's
``[machines]`` table, started by Wake-on-LAN and stopped by a suspend over ssh.

The guard lives here: a guarded machine refuses ``start`` and ``stop`` until the caller passes
``confirm``, which the gateway forwards as the agent sent it.
"""

from __future__ import annotations

import asyncio
import base64
from collections.abc import Awaitable, Callable
from typing import Any

from awm.wake import magic
from awm.wake.config import Machine, WakeConfig

POWERSHELL = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"
SUSPEND = ("Add-Type -AssemblyName System.Windows.Forms; "
           "[void][System.Windows.Forms.Application]::SetSuspendState('Suspend', $false, $false)")
SSH_TIMEOUT_S = 30.0

Probe = Callable[[str, int], Awaitable[bool]]
Ssh = Callable[[str, str], Awaitable[tuple[int, str]]]


class Refused(Exception):
    """A verb this machine does not take now; the message tells the agent why."""


def suspend_command() -> str:
    """Suspend the Windows host from its WSL guest. It runs detached and two seconds late, so the
    ssh call returns before the link drops. The script travels encoded, past every quoting layer."""
    encoded = base64.b64encode(SUSPEND.encode("utf-16-le")).decode()
    return (f'setsid -f sh -c "sleep 2; exec {POWERSHELL} -NoProfile -NonInteractive '
            f'-EncodedCommand {encoded}" >/dev/null 2>&1 </dev/null')


async def run_ssh(host: str, command: str) -> tuple[int, str]:
    proc = await asyncio.create_subprocess_exec(
        "ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", host, command,
        stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.DEVNULL,
        stderr=asyncio.subprocess.PIPE)
    try:
        _, err = await asyncio.wait_for(proc.communicate(), SSH_TIMEOUT_S)
    except asyncio.TimeoutError:
        proc.kill()
        return 124, f"no answer from ssh {host} within {SSH_TIMEOUT_S:.0f}s"
    return proc.returncode or 0, err.decode(errors="replace").strip()


def can(cfg: WakeConfig, m: Machine) -> list[str]:
    verbs = ["start"] if cfg.refusal(m.name) is None else []
    return verbs + (["stop"] if m.ssh else [])


def row(cfg: WakeConfig, m: Machine, up: bool | None, note: str | None = None) -> dict[str, Any]:
    out: dict[str, Any] = {"name": m.name, "state": {True: "up", False: "down", None: "unknown"}[up],
                           "guard": m.guard, "can": can(cfg, m)}
    note = note or m.note
    if note:
        out["note"] = note
    return out


async def list_rows(cfg: WakeConfig, probe: Probe = magic.answers) -> dict[str, Any]:
    ms = list(cfg.machines.values())
    ups = await asyncio.gather(*(probe(m.probe_host, m.probe_port) for m in ms))
    return {"machines": [row(cfg, m, up) for m, up in zip(ms, ups)]}


def _checked(cfg: WakeConfig, verb: str, name: str, confirm: bool) -> Machine:
    m = cfg.machines.get(name)
    if m is None:
        known = ", ".join(sorted(cfg.machines)) or "none"
        raise Refused(f"{cfg.node} has no machine {name!r} (known: {known})")
    if verb not in can(cfg, m):
        why = m.note or (cfg.refusal(name) if verb == "start" else f"{name} has no ssh stop")
        raise Refused(f"{name} cannot {verb}: {why}")
    if m.guard and not confirm:
        raise Refused(f"{name} is guarded: ask Tony before you {verb} it, then call {verb} again "
                      f"with confirm: true")
    return m


async def start(cfg: WakeConfig, name: str, confirm: bool = False, probe: Probe = magic.answers,
                sender: Callable = magic.send) -> dict[str, Any]:
    m = _checked(cfg, "start", name, confirm)
    if await probe(m.probe_host, m.probe_port):
        return row(cfg, m, True, "already up")
    target = cfg.target(name)
    sender(target)
    return row(cfg, m, False, f"Wake-on-LAN sent; ssh answers within about {target.wake_budget_s:.0f}s")


async def stop(cfg: WakeConfig, name: str, confirm: bool = False, probe: Probe = magic.answers,
               ssh: Ssh = run_ssh) -> dict[str, Any]:
    m = _checked(cfg, "stop", name, confirm)
    if not await probe(m.probe_host, m.probe_port):
        return row(cfg, m, False, "already down")
    rc, err = await ssh(m.ssh, m.stop_command or suspend_command())
    if rc != 0:
        raise Refused(f"stop {name}: ssh {m.ssh} exited {rc}: {err[:300]}")
    return row(cfg, m, True, "suspend sent; it goes down within seconds")
