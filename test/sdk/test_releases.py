"""Each frozen SDK release under core/sdk/ is the tree its sdk-v<version> tag recorded."""
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
RELEASES = sorted(p.name for p in (ROOT / "core" / "sdk").glob("*/") if p.is_dir())


def git(*args):
    return subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True)


def test_there_is_a_release():
    assert RELEASES, "no SDK release under core/sdk/"


@pytest.mark.smoke
@pytest.mark.parametrize("version", RELEASES)
def test_a_release_matches_its_tag(version):
    tag = f"sdk-v{version}"
    assert git("rev-parse", "-q", "--verify", f"refs/tags/{tag}").returncode == 0, \
        f"no tag {tag}: tag the commit that adds core/sdk/{version} (scripts/sdk-release.sh says how)"
    diff = git("diff", "--stat", tag, "--", f"core/sdk/{version}")
    assert diff.returncode == 0 and not diff.stdout, f"core/sdk/{version} differs from {tag}: a release is never rewritten\n{diff.stdout}"
