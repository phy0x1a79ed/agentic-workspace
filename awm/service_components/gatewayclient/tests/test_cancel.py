"""A cancelled call kills the process groups it started and stops its handler."""

from __future__ import annotations

import os
import subprocess
import threading
import time

import pytest

from awm.gatewayclient import cancel


def _group_alive(pgid: int) -> bool:
    try:
        os.killpg(pgid, 0)
    except ProcessLookupError:
        return False
    return True


def _wait_gone(pgid: int, within: float = 5.0) -> bool:
    deadline = time.monotonic() + within
    while time.monotonic() < deadline:
        if not _group_alive(pgid):
            return True
        time.sleep(0.05)
    return False


def test_cancel_kills_the_whole_process_group():
    token = cancel.CancelToken()
    seen: dict = {}

    def work():
        with cancel.bound(token):
            try:
                cancel.run(["bash", "-c", "sleep 30 & sleep 30"])
            except cancel.Cancelled as exc:
                seen["exc"] = exc

    t = threading.Thread(target=work)
    t.start()
    deadline = time.monotonic() + 5
    while not token._procs and time.monotonic() < deadline:
        time.sleep(0.02)
    pgid = next(iter(token._procs)).pid
    token.cancel()
    t.join(5)
    assert isinstance(seen.get("exc"), cancel.Cancelled)
    assert _wait_gone(pgid), "the grandchild sleep must die with the group"


def test_a_cancelled_token_refuses_new_work_but_shielded_cleanup_runs():
    token = cancel.CancelToken()
    token.cancel()
    with cancel.bound(token):
        with pytest.raises(cancel.Cancelled):
            cancel.run(["true"])
        with cancel.shielded():
            assert cancel.run(["true"]).returncode == 0


def test_no_token_behaves_like_subprocess_run():
    r = cancel.run(["bash", "-c", "echo out; echo err >&2; exit 3"])
    assert (r.returncode, r.stdout, r.stderr) == (3, "out\n", "err\n")



def test_check_raises_like_subprocess_run():
    with pytest.raises(subprocess.CalledProcessError) as ei:
        cancel.run(["bash", "-c", "echo out; echo err >&2; exit 3"], check=True)
    assert (ei.value.returncode, ei.value.stdout, ei.value.stderr) == (3, "out\n", "err\n")
    assert cancel.run(["true"], check=True).returncode == 0
