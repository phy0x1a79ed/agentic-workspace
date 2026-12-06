"""Write test_vectors.json: fixed grants and orders that every verify_grant port must agree on.

Run ``python make_vectors.py`` from this directory. Ed25519 is deterministic, so the file
is stable. Each case gives the envelope, the check to run, ``now``, and ``ok`` or the
error it must raise.
"""

from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

from verify_grant import b64u, canon, key_id

SEED = hashlib.sha256(b"awm-grantlib test vector key").digest()
KEY = Ed25519PrivateKey.from_private_bytes(SEED)
OTHER = Ed25519PrivateKey.from_private_bytes(hashlib.sha256(b"another key").digest())
T0 = 1_800_000_000


def env(field: str, body: dict, key: Ed25519PrivateKey = KEY) -> dict:
    return {field: body, "sig": b64u(key.sign(canon(body))), "key_id": key_id(KEY.public_key())}


def main() -> None:
    ssh = {"grant_id": "gTESTSSH01", "request_id": "qTESTREQ01", "kind": "credential",
           "node": None, "nodes": ["altair", "capella"], "subject": "cc-0001",
           "payload_sha256": hashlib.sha256(canon({"mint": "ssh_cert", "pubkey": "ssh-ed25519 AAAA test",
                                                   "nodes": ["capella", "altair"]})).hexdigest(),
           "not_before": T0, "not_after": T0 + 1800, "approved_by_device": "dTESTDEV1"}
    window = {"grant_id": "gTESTWIN01", "request_id": "qTESTREQ02", "kind": "window",
              "node": "mizar", "subject": "cc-0002", "payload_sha256": "00" * 32,
              "not_before": T0, "not_after": T0 + 900, "approved_by_device": "dTESTDEV1"}
    order = {"order_id": "oTESTORD01", "kind": "service", "node": "deneb", "payload": {},
             "not_after": T0 + 600}
    # Non-ASCII and escaped text in the signed body and the payload: every canon writer
    # must emit the same bytes for them.
    window_payload = {"gate": "sé_gate", "note": "tab\tquote\" ünï"}
    window_text = dict(window, grant_id="gTESTWIN02", subject="sé1",
                       payload_sha256=hashlib.sha256(canon(window_payload)).hexdigest())
    tampered = copy.deepcopy(env("grant", window))
    tampered["grant"]["subject"] = "cc-9999"
    floaty = dict(window, not_after=T0 + 900.5)
    floaty_unsigned = {**env("grant", floaty), "sig": "AAAA"}
    no_start = {k: v for k, v in window.items() if k != "not_before"}
    no_start["grant_id"] = "gTESTWIN03"
    ctrl_payload = {"gate": "cc_gate",
                    "note": "\x01 del\x7f sep\u2028 \\ /"}
    ctrl = dict(window, grant_id="gTESTWIN04", subject="cc-0003",
                payload_sha256=hashlib.sha256(canon(ctrl_payload)).hexdigest())
    cases = [
        {"name": "credential grant, node in nodes", "check": "grant", "kind": "credential",
         "node": "altair", "now": T0 + 60, "envelope": env("grant", ssh), "expect": "ok"},
        {"name": "credential grant, node not covered", "check": "grant", "node": "deneb",
         "now": T0 + 60, "envelope": env("grant", ssh), "expect": "does not cover"},
        {"name": "window grant", "check": "grant", "kind": "window", "node": "mizar",
         "now": T0 + 60, "envelope": env("grant", window), "expect": "ok"},
        {"name": "window grant, non-ASCII subject and payload", "check": "grant",
         "kind": "window", "node": "mizar", "subject": "sé1", "payload": window_payload,
         "now": T0 + 60, "envelope": env("grant", window_text), "expect": "ok"},
        {"name": "wrong kind", "check": "grant", "kind": "credential", "now": T0 + 60,
         "envelope": env("grant", window), "expect": "not 'credential'"},
        {"name": "one byte changed", "check": "grant", "now": T0 + 60, "envelope": tampered,
         "expect": "does not verify"},
        {"name": "signed by another key", "check": "grant", "now": T0 + 60,
         "envelope": env("grant", window, OTHER), "expect": "does not verify"},
        {"name": "key_id names another key", "check": "grant", "now": T0 + 60,
         "envelope": {**env("grant", window), "key_id": "0" * 16}, "expect": "another key"},
        {"name": "a float time", "check": "grant", "now": T0 + 60,
         "envelope": env("grant", floaty), "expect": "float"},
        {"name": "not valid yet", "check": "grant", "now": T0 - 1,
         "envelope": env("grant", window), "expect": "not valid yet"},
        {"name": "expired at not_after", "check": "grant", "now": T0 + 900,
         "envelope": env("grant", window), "expect": "expired"},
        {"name": "order for this node", "check": "order", "node": "deneb", "now": T0 + 10,
         "envelope": env("order", order), "expect": "ok"},
        {"name": "order for another node", "check": "order", "node": "altair", "now": T0 + 10,
         "envelope": env("order", order), "expect": "not 'altair'"},
        {"name": "no not_before means valid from 0", "check": "grant", "now": T0 + 60,
         "envelope": env("grant", no_start), "expect": "ok"},
        {"name": "an order checked as a grant", "check": "grant", "now": T0 + 10,
         "envelope": env("order", order), "expect": "no grant in the envelope"},
        {"name": "a float is named before the signature", "check": "grant", "now": T0 + 60,
         "envelope": floaty_unsigned, "expect": "not_after is a float, and signed times are integers"},
        {"name": "wrong subject", "check": "grant", "subject": "cc-9999", "now": T0 + 60,
         "envelope": env("grant", window), "expect": "the grant is for 'cc-0002', not 'cc-9999'"},
        {"name": "payload not covered", "check": "grant", "payload": {"gate": "other_gate"},
         "now": T0 + 60, "envelope": env("grant", window),
         "expect": "the grant does not cover this request"},
        {"name": "control characters in the payload", "check": "grant", "subject": "cc-0003",
         "payload": ctrl_payload, "now": T0 + 60, "envelope": env("grant", ctrl), "expect": "ok"},
        {"name": "order expired", "check": "order", "node": "deneb", "now": T0 + 600,
         "envelope": env("order", order), "expect": "expired"},
    ]
    out = {"public_key_b64u": b64u(KEY.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)),
           "key_id": key_id(KEY.public_key()), "cases": cases}
    Path(__file__).with_name("test_vectors.json").write_text(json.dumps(out, indent=1) + "\n")


if __name__ == "__main__":
    main()
