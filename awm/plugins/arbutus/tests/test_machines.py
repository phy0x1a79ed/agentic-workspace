"""The backend against a fake OpenStack: Keystone, Nova, Glance and Neutron as one MockTransport."""

from __future__ import annotations

import json

import httpx
import pytest

from awm.arbutus import config
from awm.arbutus.machines import TAG, Backend, Refused
from awm.arbutus.openstack import Cloud, OpenStackError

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
        if req.method == "POST" and path.endswith("/action"):
            sid = path.split("/")[-2]
            self.servers[sid]["status"] = {"os-start": "ACTIVE", "os-stop": "SHUTOFF"}[next(iter(body))]
            return httpx.Response(202)
        if req.method == "DELETE":
            del self.servers[path.split("/")[-1]]
            return httpx.Response(204)
        if req.method == "GET" and path.endswith("/flavors"):
            return httpx.Response(200, json={"flavors": [{"id": "f1", "name": "p4-6gb"}, {"id": "f2", "name": "c8-30gb"}]})
        if path == "/v2/images":
            name = req.url.params["name"]
            return httpx.Response(200, json={"images": [{"id": "i1", "name": name}] if name.startswith("Ubuntu") else []})
        if path == "/v2.0/networks":
            return httpx.Response(200, json={"networks": [{"id": "n1", "name": req.url.params["name"]}]})
        if req.method == "POST" and path.endswith("/servers"):
            self.servers["s-new"] = {"name": body["server"]["name"], "status": "BUILD", "metadata": body["server"]["metadata"]}
            return httpx.Response(202, json={"server": {"id": "s-new"}})
        return httpx.Response(404, text=f"no fake for {req.method} {path}")


SETTINGS = config.Settings(cloud="arbutus", host="shogun", image="Ubuntu-24.04-x64-2025-08", flavor="p4-6gb",
                           network="rpp-shallam-network", key_name="arbutus-admin-key",
                           security_groups=("worker-private",), reserved=("worker-03",))


@pytest.fixture()
def fake():
    return FakeOpenStack()


@pytest.fixture()
def backend(fake):
    cred = config.Credential(auth_url=AUTH, id="cid", secret="csecret", region="RegionOne")
    return Backend(SETTINGS, Cloud(cred, transport=httpx.MockTransport(fake)))


def changes(fake):
    return [(m, p) for m, p, _ in fake.log if m != "GET" and p != "/v3/auth/tokens"]


async def test_list_tells_terraform_servers_from_its_own(backend, fake):
    rows = {r["name"]: r for r in (await backend.list())["machines"]}
    assert rows["shogun"] == {"name": "shogun", "state": "up", "guard": True, "can": [],
                              "note": "the arbutus backend runs here, so it neither starts nor stops it"}
    assert rows["worker-01"]["guard"] is True and rows["worker-01"]["can"] == ["start", "stop"]
    assert "Terraform" in rows["worker-01"]["note"]
    assert rows["scratch-1"] == {"name": "scratch-1", "state": "down", "guard": False, "can": ["start", "stop", "destroy"]}
    assert rows["fresh"]["state"] == "unknown" and rows["fresh"]["note"] == "OpenStack status BUILD"
    assert changes(fake) == [] and fake.logins == 1


async def test_a_terraform_server_starts_and_stops_only_with_confirm(backend, fake):
    with pytest.raises(Refused, match="belongs to arbutus-infra's Terraform: ask Tony before you stop it"):
        await backend.stop("worker-01")
    assert changes(fake) == []
    out = await backend.stop("worker-01", confirm=True)
    assert out["note"] == "stop sent" and changes(fake) == [("POST", "/v2.1/p1/servers/s-w1/action")]


async def test_its_own_server_starts_with_no_confirm(backend, fake):
    await backend.start("scratch-1")
    assert fake.servers["s-box"]["status"] == "ACTIVE"
    await backend.start("scratch-1")
    assert len(changes(fake)) == 1, "a server already up takes no second start"


async def test_the_host_never_stops(backend, fake):
    with pytest.raises(Refused, match="shogun cannot stop: the arbutus backend runs here"):
        await backend.stop("shogun", confirm=True)


async def test_destroy_never_touches_terraform_or_a_volume(backend, fake):
    with pytest.raises(Refused, match="worker-01 cannot destroy: managed by arbutus-infra's Terraform"):
        await backend.destroy("worker-01", confirm=True)
    with pytest.raises(Refused, match=r"held-1 has volumes attached \(v-x\)"):
        await backend.destroy("held-1")
    assert changes(fake) == []
    out = await backend.destroy("scratch-1")
    assert out["state"] == "gone" and "s-box" not in fake.servers
    assert changes(fake) == [("DELETE", "/v2.1/p1/servers/s-box")]


async def test_create_tags_the_server_and_takes_the_defaults(backend, fake):
    out = await backend.create("scratch-2", {"flavor": "c8-30gb"})
    assert out["can"] == ["start", "stop", "destroy"] and "s-new" in out["note"]
    (_, _, body), = [e for e in fake.log if e[0] == "POST" and e[1].endswith("/servers")]
    assert body == {"server": {"name": "scratch-2", "imageRef": "i1", "flavorRef": "f2", "networks": [{"uuid": "n1"}],
                               "metadata": MINE, "key_name": "arbutus-admin-key",
                               "security_groups": [{"name": "worker-private"}]}}
    rows = {r["name"]: r for r in (await backend.list())["machines"]}
    assert rows["scratch-2"]["guard"] is False


@pytest.mark.parametrize("name,why", [("worker-03", "reserved for arbutus-infra"), ("worker-01", "exists")])
async def test_create_refuses_a_taken_name(backend, fake, name, why):
    with pytest.raises(Refused, match=why):
        await backend.create(name, {})
    assert changes(fake) == []


async def test_a_lookup_that_finds_nothing_creates_nothing(backend, fake):
    with pytest.raises(OpenStackError, match="0 images named 'Debian'"):
        await backend.create("scratch-2", {"image": "Debian"})
    assert changes(fake) == []


def test_the_credential_comes_from_clouds_yaml(tmp_path):
    path = tmp_path / "clouds.yaml"
    path.write_text("clouds:\n  arbutus-readonly:\n    auth_type: v3applicationcredential\n    auth:\n"
                    "      auth_url: https://identity.arbutus.alliancecan.ca/\n      application_credential_id: cid\n"
                    "      application_credential_secret: csecret\n    region_name: RegionOne\n")
    cred = config.credential("arbutus-readonly", [path])
    assert (cred.id, cred.secret, cred.region) == ("cid", "csecret", "RegionOne")
    with pytest.raises(config.ConfigError, match="no cloud 'arbutus'"):
        config.credential("arbutus", [path])
