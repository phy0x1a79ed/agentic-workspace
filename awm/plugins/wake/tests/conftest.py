from __future__ import annotations

import pytest

from awm.wake import config

TOML = {
    "node": "mizar",
    "targets": {
        "alcor": {"mac": "00:23:24:d8:15:c9", "broadcast": "172.16.0.255",
                  "probe_host": "172.16.0.23", "wakers": ["mizar"]},
        "capella": {"mac": "08:bf:b8:6b:b2:fc", "broadcast": "172.16.0.255",
                    "probe_host": "172.16.0.21", "wakers": ["mizar", "alcor"]},
        "mira": {"mac": "aa:bb:cc:dd:ee:ff", "broadcast": "172.16.0.255",
                 "probe_host": "172.16.0.24", "wakers": []},
    },
}


@pytest.fixture()
def cfg():
    return config.parse(TOML)
