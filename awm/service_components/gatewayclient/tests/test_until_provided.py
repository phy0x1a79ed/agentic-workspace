"""until_provided waits while no catalogue entry implements a contract, and stops when one does."""

import asyncio

import awm.gatewayclient as gc


async def test_it_waits_until_a_provider_appears(net, monkeypatch):
    net.entry("tool-a", ["x"])
    sleeps = []

    async def sleep(s):
        sleeps.append(s)
        if len(sleeps) == 2:
            net.entry("ops", ["x"], node="altair", implements=["operations@2"])

    monkeypatch.setattr(asyncio, "sleep", sleep)
    assert not gc.provided("operations", 2)
    await gc.until_provided("operations", 2, idle_s=7)
    assert sleeps == [7, 7] and gc.provided("operations", 2) and not gc.provided("operations", 3)


async def test_no_catalogue_does_not_hold_the_caller():
    await gc.until_provided("operations", 2)
