"""The mesh's signatures and checks agree with awm-trust's, by the shared golden vectors."""

from __future__ import annotations

import json
import os
import stat
from pathlib import Path

import pytest

from awm.gatewayclient import mesh

GOLDEN = json.loads((Path(__file__).parents[4] / "core/crates/awm-trust/testdata/mesh_golden.json").read_text())


def test_the_golden_hello_signs_as_awm_trust_does():
    key = mesh.Key.from_seed(GOLDEN["key"]["seed"])
    assert key.public() == GOLDEN["key"]["public"]
    h = GOLDEN["hello"]
    text = mesh.hello_text(h["node"], h["plugin"], h["to"], h["op"], h["ts"], h["nonce"], h["body"])
    assert text == h["signed_text"]
    assert key.sign(text) == h["sig"] and mesh.verify(key.public(), text, h["sig"])
    assert not mesh.verify(key.public(), text + "x", h["sig"])


def test_the_golden_chain_signs_hashes_and_checks_as_awm_trust_does():
    c = GOLDEN["chain"]
    for i, link in enumerate(c["links"]):
        signer = mesh.Key.from_seed(c["seeds"][link["signer"]])
        assert mesh.sign_link(signer, {k: v for k, v in link.items() if k != "sig"})["sig"] == link["sig"]
        assert mesh.link_hash(link) == c["hashes"][i]
    ident = mesh.check_chain(c["links"], c["nodes"], c["from_node"], c["caller"], c["callee"], c["now"])
    assert ident == c["links"][1]["identity"]
    with pytest.raises(mesh.ChainError, match="does not end"):
        mesh.check_chain(c["links"], c["nodes"], "mizar", c["caller"], c["callee"], c["now"])
    with pytest.raises(mesh.ChainError, match="expired"):
        mesh.check_chain(c["links"], c["nodes"], c["from_node"], c["caller"], c["callee"], c["now"] + 10**6)
    forged = [c["links"][0], {**c["links"][1], "exp": c["links"][0]["exp"] + 1}]
    with pytest.raises(mesh.ChainError):
        mesh.check_chain(forged, c["nodes"], c["from_node"], c["caller"], c["callee"], c["now"])
    last = {k: v for k, v in c["links"][1].items() if k != "sig"}
    swapped = {**last, "identity": {**last["identity"], "trust": "untrusted"}}
    resigned = mesh.sign_link(mesh.Key.from_seed(c["seeds"][last["signer"]]), swapped)
    with pytest.raises(mesh.ChainError, match="link 1 breaks"):
        mesh.check_chain([c["links"][0], resigned], c["nodes"], c["from_node"], c["caller"], c["callee"], c["now"])


def test_a_key_file_is_made_once_with_mode_0600(tmp_path):
    path = tmp_path / "k" / "p.key"
    a, b = mesh.Key.load_or_create(path), mesh.Key.load_or_create(path)
    assert a.public() == b.public()
    assert stat.S_IMODE(os.stat(path).st_mode) == 0o600
    assert mesh.Key.from_seed(path.read_text()).public() == a.public()


def test_a_hello_is_admitted_once_for_what_its_entry_names():
    key = mesh.Key.generate()
    callers = {"callers": [{"node": "mizar", "plugin": "search", "key": key.public(), "verbs": ["get"]}]}
    body = '{"tool":"journal","verb":"get"}'
    h = mesh.hello(key, "mizar", "search", "journal", "call", body)
    nonces = mesh.Nonces()
    mesh.admit(h, body, "journal", callers, ("verbs", "get"), nonces)
    with pytest.raises(mesh.Refused, match="already used"):
        mesh.admit(h, body, "journal", callers, ("verbs", "get"), nonces)
    h = mesh.hello(key, "mizar", "search", "journal", "call", body)
    for args in [(body, "journal", callers, ("verbs", "put")), ("{}", "journal", callers, ("verbs", "get")),
                 (body, "search", callers, ("verbs", "get"))]:
        with pytest.raises(mesh.Refused):
            mesh.admit(h, *args, mesh.Nonces())
    stale = {**h, "ts": h["ts"] - mesh.HELLO_WINDOW_S - 5}
    with pytest.raises(mesh.Refused, match="clock"):
        mesh.admit(stale, body, "journal", callers, ("verbs", "get"), mesh.Nonces())
