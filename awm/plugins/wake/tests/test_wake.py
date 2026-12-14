from __future__ import annotations

import pytest

from awm.wake import magic

pytestmark = [pytest.mark.unit, pytest.mark.smoke]


def test_packet_is_six_ff_then_sixteen_macs():
    p = magic.packet("08:bf:b8:6b:b2:fc")
    assert len(p) == 102
    assert p[:6] == b"\xff" * 6
    assert p[6:12] == bytes.fromhex("08bfb86bb2fc")
    assert p[6:] == bytes.fromhex("08bfb86bb2fc") * 16


def test_r139_matrix(cfg):
    assert cfg.refusal("alcor") is None
    assert cfg.refusal("capella") is None
    assert "may not wake mira" in cfg.refusal("mira")
    assert "cannot wake itself" in cfg.refusal("mizar")
    assert "no wake entry" in cfg.refusal("altair")
