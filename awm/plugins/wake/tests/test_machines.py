from __future__ import annotations

import base64

import pytest

from awm.wake import config, machines
from tests.conftest import TOML

pytestmark = [pytest.mark.unit, pytest.mark.smoke]

LYRA_NOTE = "lyra is a laptop with no Wake-on-LAN: Tony opens it by hand"


@pytest.fixture()
def cfg():
    return config.parse({**TOML, "machines": {
        "capella": {"ssh": "capella"},
        "lyra": {"ssh": "lyra", "probe_host": "100.85.115.29", "note": LYRA_NOTE},
        "alcor": {"guard": False},
    }})


def probe_of(up: dict):
    async def probe(host, port):
        return up[host]
    return probe


UP = {"172.16.0.21": True, "100.85.115.29": True, "172.16.0.23": False}


async def test_list_rows_name_state_guard_and_verbs(cfg):
    out = await machines.list_rows(cfg, probe=probe_of(UP))
    assert out["machines"] == [
        {"name": "capella", "state": "up", "guard": True, "can": ["start", "stop"]},
        {"name": "lyra", "state": "up", "guard": True, "can": ["stop"], "note": LYRA_NOTE},
        {"name": "alcor", "state": "down", "guard": False, "can": ["start"]},
    ]


async def test_start_lyra_refuses_and_says_why(cfg):
    with pytest.raises(machines.Refused, match="lyra cannot start: lyra is a laptop with no Wake-on-LAN"):
        await machines.start(cfg, "lyra", confirm=True, probe=probe_of(UP))


@pytest.mark.parametrize("verb", ["start", "stop"])
async def test_a_guarded_machine_refuses_until_confirm(cfg, verb):
    with pytest.raises(machines.Refused, match=f"ask Tony before you {verb} it"):
        await getattr(machines, verb)(cfg, "capella", probe=probe_of(UP))


async def test_start_sends_the_packet_only_with_confirm(cfg):
    sent = []
    down = probe_of({**UP, "172.16.0.21": False})
    out = await machines.start(cfg, "capella", confirm=True, probe=down, sender=sent.append)
    assert [t.name for t in sent] == ["capella"]
    assert out["state"] == "down" and "Wake-on-LAN sent" in out["note"]


async def test_an_unguarded_machine_starts_with_no_confirm(cfg):
    sent = []
    out = await machines.start(cfg, "alcor", probe=probe_of(UP), sender=sent.append)
    assert [t.name for t in sent] == ["alcor"] and out["guard"] is False


async def test_stop_suspends_over_ssh(cfg):
    calls = []

    async def ssh(host, command):
        calls.append((host, command))
        return 0, ""

    out = await machines.stop(cfg, "lyra", confirm=True, probe=probe_of(UP), ssh=ssh)
    assert out["note"].startswith("suspend sent")
    (host, command), = calls
    assert host == "lyra" and command.startswith("setsid -f sh -c")
    script = base64.b64decode(command.split("-EncodedCommand ")[1].split('"')[0]).decode("utf-16-le")
    assert "SetSuspendState('Suspend'" in script


async def test_a_failed_ssh_stop_is_an_error(cfg):
    async def ssh(host, command):
        return 255, "ssh: connect to host lyra port 22: Connection refused"

    with pytest.raises(machines.Refused, match="exited 255: ssh: connect"):
        await machines.stop(cfg, "lyra", confirm=True, probe=probe_of(UP), ssh=ssh)


async def test_a_down_machine_needs_no_stop(cfg):
    async def ssh(host, command):
        raise AssertionError("no ssh to a machine that is down")

    out = await machines.stop(cfg, "capella", confirm=True, probe=probe_of({**UP, "172.16.0.21": False}), ssh=ssh)
    assert out == {"name": "capella", "state": "down", "guard": True, "can": ["start", "stop"], "note": "already down"}


async def test_an_unknown_machine_names_the_known_ones(cfg):
    with pytest.raises(machines.Refused, match="no machine 'vega' .known: alcor, capella, lyra"):
        await machines.start(cfg, "vega", confirm=True)


def test_a_machine_needs_a_probe():
    with pytest.raises(config.ConfigError, match="machine lyra needs `probe_host`"):
        config.parse({**TOML, "machines": {"lyra": {"ssh": "lyra"}}})
