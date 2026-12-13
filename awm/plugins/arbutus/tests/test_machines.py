"""The backend against a fake OpenStack read (Keystone and Nova as one MockTransport) and a
fake admin account, which runs the change commands it is handed over ssh."""

from __future__ import annotations

import json
import os
import shlex
import time
from pathlib import Path

import httpx
import pytest
from cryptography.hazmat.primitives.asymmetric import ed25519
from cryptography.hazmat.primitives.serialization import SSHCertificateBuilder, SSHCertificateType

from awm.arbutus import config
from awm.arbutus.admin import Admin, AdminError, GrantMissing
from awm.arbutus.machines import TAG, Backend, Refused
from awm.arbutus.openstack import Cloud

pytestmark = [pytest.mark.unit, pytest.mark.smoke]

AUTH = "https://identity.example/"
COMPUTE = "https://compute.example/v2.1/p1"
MINE = {TAG[0]: TAG[1]}


class FakeOpenStack:
    def __init__(self):
        self.servers = {
            "s-shogun": {"name": "shogun", "status": "ACTIVE", "metadata": {}},
            "s-w1": {"name": "worker-01", "status": "ACTIVE", "metadata": {},
                     "os-extended-volumes:volumes_attached": [{"id": "v-w1-data"}]},
            "s-box": {"name": "scratch-1", "status": "SHUTOFF", "metadata": dict(MINE)},
            "s-held": {"name": "held-1", "status": "ACTIVE", "metadata": dict(MINE),
                       "os-extended-volumes:volumes_attached": [{"id": "v-x"}]},
            "s-build": {"name": "fresh", "status": "BUILD", "metadata": dict(MINE)},
        }
        self.log: list[tuple[str, str, object]] = []
        self.logins = 0

    def __call__(self, req: httpx.Request) -> httpx.Response:
        body = json.loads(req.content) if req.content else None
        path = req.url.path
        self.log.append((req.method, path, body))
        if path == "/v3/auth/tokens":
            self.logins += 1
            assert body["auth"]["identity"]["application_credential"] == {"id": "cid", "secret": "csecret"}
            catalog = [{"type": t, "endpoints": [{"interface": "public", "region": "RegionOne", "url": u}]}
                       for t, u in [("compute", COMPUTE), ("image", "https://image.example"),
                                    ("network", "https://network.example")]]
            return httpx.Response(201, headers={"X-Subject-Token": f"tok{self.logins}"},
                                  json={"token": {"expires_at": "2099-01-01T00:00:00Z", "catalog": catalog}})
        assert req.headers["X-Auth-Token"] == f"tok{self.logins}"
        if req.method == "GET" and path.endswith("/servers/detail"):
            return httpx.Response(200, json={"servers": [{"id": i, **s} for i, s in self.servers.items()]})
        return httpx.Response(404, text=f"no fake for {req.method} {path}")


class FakeAdmin:
    """The admin account: each ssh call runs one openstack command against the fake's servers."""

    def __init__(self, fake: FakeOpenStack):
        self.fake = fake
        self.commands: list[list[str]] = []
        self.answer: tuple[int, str, str] | None = None

    async def __call__(self, argv: list[str]) -> tuple[int, str, str]:
        assert argv[:6] == ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "shogun-admin"], argv
        command = shlex.split(argv[6])
        assert command[:4] == ["openstack", "--os-cloud", "arbutus", "server"], command
        self.commands.append(command[4:])
        if self.answer:
            return self.answer
        verb, *rest = command[4:]
        if verb in ("start", "stop"):
            self.fake.servers[rest[0]]["status"] = {"start": "ACTIVE", "stop": "SHUTOFF"}[verb]
        elif verb == "delete":
            del self.fake.servers[rest[0]]
        elif verb == "create":
            key, value = rest[rest.index("--property") + 1].split("=")
            self.fake.servers["s-new"] = {"name": rest[-1], "status": "BUILD", "metadata": {key: value}}
            return 0, json.dumps({"id": "s-new", "name": rest[-1]}), ""
        return 0, "", ""


def write_cert(path, principal="admin@shogun", after=None, before=None):
    """An ssh user certificate for the admin key, as an admin_ssh grant writes it."""
    now = int(time.time())
    ca, user = ed25519.Ed25519PrivateKey.generate(), ed25519.Ed25519PrivateKey.generate()
    cert = (SSHCertificateBuilder().public_key(user.public_key()).serial(1).type(SSHCertificateType.USER)
            .key_id(b"grant-1").valid_principals([principal.encode()])
            .valid_after(now - 60 if after is None else after).valid_before(now + 1800 if before is None else before)
            .sign(ca))
    path.write_bytes(cert.public_bytes())


SETTINGS = config.Settings(cloud="arbutus-readonly", host="shogun", image="Ubuntu-24.04-x64-2025-08", flavor="p4-6gb",
                           network="rpp-shallam-network", key_name="arbutus-admin-key",
                           security_groups=("worker-private",), reserved=("worker-03",))


@pytest.fixture()
def fake():
    return FakeOpenStack()


@pytest.fixture()
def settings(tmp_path):
    write_cert(tmp_path / "id_ed25519_admin-cert.pub")
    return config.Settings(**{**SETTINGS.__dict__, "admin_key": str(tmp_path / "id_ed25519_admin")})


@pytest.fixture()
def admin(fake):
    return FakeAdmin(fake)


@pytest.fixture()
def backend(fake, admin, settings):
    cred = config.Credential(auth_url=AUTH, id="cid", secret="csecret", region="RegionOne")
    return Backend(settings, Cloud(cred, transport=httpx.MockTransport(fake)), Admin(settings, run=admin))


def changes(fake):
    """Every call to OpenStack from the login account that is not a read: there must be none."""
    return [(m, p) for m, p, _ in fake.log if m != "GET" and p != "/v3/auth/tokens"]


async def test_list_tells_terraform_servers_from_its_own(backend, fake, admin):
    rows = {r["name"]: r for r in (await backend.list())["machines"]}
    assert rows["shogun"] == {"name": "shogun", "state": "up", "guard": True, "can": [],
                              "note": "the arbutus backend runs here, so it neither starts nor stops it"}
    assert rows["worker-01"]["guard"] is True and rows["worker-01"]["can"] == ["start", "stop"]
    assert "Terraform" in rows["worker-01"]["note"]
    assert rows["scratch-1"] == {"name": "scratch-1", "state": "down", "guard": False, "can": ["start", "stop", "destroy"]}
    assert rows["fresh"]["state"] == "unknown" and rows["fresh"]["note"] == "OpenStack status BUILD"
    assert changes(fake) == [] and fake.logins == 1 and admin.commands == []


async def test_a_terraform_server_starts_and_stops_only_with_confirm(backend, admin):
    with pytest.raises(Refused, match="belongs to arbutus-infra's Terraform: ask Tony before you stop it"):
        await backend.stop("worker-01")
    assert admin.commands == []
    out = await backend.stop("worker-01", confirm=True)
    assert out["note"] == "stop sent" and admin.commands == [["stop", "s-w1"]]


async def test_its_own_server_starts_with_no_confirm(backend, fake, admin):
    await backend.start("scratch-1")
    assert fake.servers["s-box"]["status"] == "ACTIVE"
    await backend.start("scratch-1")
    assert admin.commands == [["start", "s-box"]], "a server already up takes no second start"
    assert changes(fake) == []


async def test_the_host_never_stops(backend, fake):
    with pytest.raises(Refused, match="shogun cannot stop: the arbutus backend runs here"):
        await backend.stop("shogun", confirm=True)


async def test_destroy_never_touches_terraform_or_a_volume(backend, fake, admin):
    with pytest.raises(Refused, match="worker-01 cannot destroy: managed by arbutus-infra's Terraform"):
        await backend.destroy("worker-01", confirm=True)
    with pytest.raises(Refused, match=r"held-1 has volumes attached \(v-x\)"):
        await backend.destroy("held-1")
    assert admin.commands == []
    out = await backend.destroy("scratch-1")
    assert out["state"] == "gone" and "s-box" not in fake.servers
    assert admin.commands == [["delete", "s-box"]] and changes(fake) == []


async def test_create_tags_the_server_and_takes_the_defaults(backend, admin):
    out = await backend.create("scratch-2", {"flavor": "c8-30gb"})
    assert out["can"] == ["start", "stop", "destroy"] and "s-new" in out["note"]
    assert admin.commands == [["create", "--image", "Ubuntu-24.04-x64-2025-08", "--flavor", "c8-30gb",
                               "--network", "rpp-shallam-network", "--property", "awm-machines=arbutus",
                               "--key-name", "arbutus-admin-key", "--security-group", "worker-private",
                               "-f", "json", "scratch-2"]]
    rows = {r["name"]: r for r in (await backend.list())["machines"]}
    assert rows["scratch-2"]["guard"] is False


@pytest.mark.parametrize("name,why", [("worker-03", "reserved for arbutus-infra"), ("worker-01", "exists")])
async def test_create_refuses_a_taken_name(backend, admin, name, why):
    with pytest.raises(Refused, match=why):
        await backend.create(name, {})
    assert admin.commands == []


@pytest.mark.parametrize("cert,why", [
    (None, "no certificate at"),
    ({"principal": "admin@alcor"}, "does not name admin@shogun"),
    ({"before": int(time.time()) - 1}, "not live now"),
])
async def test_a_change_with_no_live_grant_refuses_and_names_the_grant(backend, settings, admin, cert, why):
    path = settings.admin_key + "-cert.pub"
    if cert is None:
        os.remove(path)
    else:
        write_cert(Path(path), **cert)
    with pytest.raises(GrantMissing, match=why) as refused:
        await backend.start("scratch-1")
    assert "needs an admin_ssh grant for shogun" in str(refused.value)
    assert "call start again" in str(refused.value)
    assert admin.commands == [], "no fallback: nothing runs without the grant"


async def test_the_admin_account_refusing_the_certificate_names_the_grant(backend, admin):
    admin.answer = (255, "", "admin@localhost: Permission denied (publickey).")
    with pytest.raises(GrantMissing, match="shogun-admin refused the certificate.*admin_ssh grant for shogun"):
        await backend.start("scratch-1")
    admin.answer = (1, "", "No server with a name or ID of 's-box' exists.")
    with pytest.raises(AdminError, match="openstack server delete in the admin account: No server"):
        await backend.destroy("scratch-1")


def test_the_credential_comes_from_clouds_yaml(tmp_path):
    path = tmp_path / "clouds.yaml"
    path.write_text("clouds:\n  arbutus-readonly:\n    auth_type: v3applicationcredential\n    auth:\n"
                    "      auth_url: https://identity.arbutus.alliancecan.ca/\n      application_credential_id: cid\n"
                    "      application_credential_secret: csecret\n    region_name: RegionOne\n")
    cred = config.credential("arbutus-readonly", [path])
    assert (cred.id, cred.secret, cred.region) == ("cid", "csecret", "RegionOne")
    with pytest.raises(config.ConfigError, match="no cloud 'arbutus'"):
        config.credential("arbutus", [path])
