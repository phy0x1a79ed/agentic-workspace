"""The Python SDK of the newest release and the dev one sign and check the mesh alike, on the
vectors the Rust wire test (core/crates/awm-wire-compat) reads."""
import importlib.util
import json
import re
from pathlib import Path

import pytest

from awm.gatewayclient import mesh as dev

ROOT = Path(__file__).resolve().parents[2]
CRATE = ROOT / "core/crates/awm-wire-compat"
G = json.loads((CRATE / "vectors.json").read_text())
VERSION = re.search(r"sdk/(\d+\.\d+\.\d+)/", (CRATE / "Cargo.toml").read_text())[1]


def _load(path: Path):
    spec = importlib.util.spec_from_file_location("prev_mesh", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


prev = _load(ROOT / f"core/sdk/{VERSION}/gatewayclient/awm/gatewayclient/mesh.py")
PAIRS = [(dev, dev), (dev, prev), (prev, dev), (prev, prev)]
NAMES = ["dev-dev", "dev-prev", "prev-dev", "prev-prev"]


@pytest.mark.smoke
@pytest.mark.parametrize("signer, checker", PAIRS, ids=NAMES)
def test_a_hello_one_sdk_signs_the_other_admits(signer, checker):
    h, seed = G["hello"], G["keys"]["plugin"]
    key = signer.Key.from_seed(seed)
    assert key.public() == checker.Key.from_seed(seed).public()
    args = (h["node"], h["plugin"], h["to"], h["op"], h["ts"], h["nonce"], h["body"])
    assert signer.hello_text(*args) == checker.hello_text(*args)
    assert checker.verify(key.public(), checker.hello_text(*args), key.sign(signer.hello_text(*args)))
    callers = {"callers": [{"node": h["node"], "plugin": h["plugin"], "key": key.public(), "verbs": ["get"]}]}
    hello = signer.hello(key, h["node"], h["plugin"], h["to"], "call", h["body"])
    checker.admit(hello, h["body"], h["to"], callers, ("verbs", "get"), checker.Nonces())


@pytest.mark.smoke
@pytest.mark.parametrize("first, second", PAIRS, ids=NAMES)
def test_a_chain_signed_by_either_sdk_checks_with_both(first, second):
    c = G["chain"]
    links = [dict(link) for link in c["links"]]
    for i, sdk in enumerate([first, second]):
        if i:
            links[i]["prev"] = sdk.link_hash(links[i - 1])
        links[i] = sdk.sign_link(sdk.Key.from_seed(G["keys"][links[i]["signer"]]), links[i])
    keys = {n: dev.Key.from_seed(G["keys"][n]).public() for n in ("mizar", "altair")}
    for checker in (dev, prev):
        assert [checker.link_text(link) for link in links] == [dev.link_text(link) for link in links]
        ident = checker.check_chain(links, keys, c["from_node"], c["caller"], c["callee"], c["now"])
        assert ident == c["links"][1]["identity"]
        with pytest.raises(checker.ChainError, match="expired"):
            checker.check_chain(links, keys, c["from_node"], c["caller"], c["callee"], c["now"] + 1000)


@pytest.mark.smoke
def test_both_sdks_name_sockets_alike():
    for service in G["sockets"]["services"]:
        for build in (dev.STABLE, dev.EXPERIMENTAL):
            assert prev.socket_name(service, build) == dev.socket_name(service, build)
