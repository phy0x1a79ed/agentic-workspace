"""A store's schema stays readable by the build on `release`: against that build's copy of each
store's source, a fresh store and a migrated one keep every table and column (sdk-cutover).

The SQL is read out of each source's string literals and run statement by statement, failures
skipped, so what it misses it misses on both sides alike. A drop goes in `MAY_DROP` once the
build on `release` no longer reads what it drops.
"""
import re
import sqlite3
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
BASE = "release"

STORES = [
    ("auth", "core/plugins/auth/src/store.rs"),
    ("auth", "core/plugins/auth/src/landing.rs"),
    ("channel", "core/plugins/channel/src/channel/store.rs"),
    ("channel", "core/plugins/channel/src/relay/store.rs"),
    ("channel", "core/plugins/channel/src/seat/store.rs"),
    ("dvc", "core/plugins/dvc/src/runs.rs"),
    ("genai", "core/plugins/genai/src/store.rs"),
    ("kb", "core/crates/awm-kb-journals/src/schema.rs"),
    ("kb", "core/crates/awm-kb-search/src/store.rs"),
    ("kb", "core/crates/awm-kb-transcripts/src/runs.rs"),
    ("operations", "core/plugins/operations/src/store.rs"),
    ("operations", "core/plugins/operations/src/relay.rs"),
    ("operations", "core/plugins/operations/src/approver.rs"),
    ("scopes", "core/plugins/scopes/src/db.rs"),
    ("social", "core/plugins/social/src/db.rs"),
    ("store", "core/crates/awm-store/src/settings.rs"),
]

MAY_DROP: dict[str, set[str]] = {
    # The build on release keeps the keeper's tables and reads them no more.
    "core/plugins/social/src/db.rs": {
        "social_keepers.node", "social_keepers.seen_at", "social_keepers.session_id", "social_keepers.spec_hash",
        "social_keepers.started_at", "social_keeper_state.state", "social_keeper_state.updated_at",
    },
}

# A store whose source moved since `release`: the build there reads it at its old path.
MOVED = {"core/plugins/channel/src/seat/store.rs": "core/plugins/seats/src/store.rs"}

LITERAL = re.compile(r'r(#*)"(.*?)"\1|"((?:[^"\\]|\\.)*)"', re.S)
ESCAPE = {"n": "\n", "t": "\t", "0": "\0"}


def literals(src: str):
    for m in LITERAL.finditer(re.sub(r"//[^\n]*", "", src)):
        if m[2] is not None:
            yield m[2]
        else:
            yield re.sub(r"\\(.)", lambda e: ESCAPE.get(e[1], e[1]), re.sub(r"\\\n\s*", "", m[3]))


def statements(text: str):
    buf = ""
    for piece in text.split(";"):
        buf += piece + ";"
        if sqlite3.complete_statement(buf):
            yield buf
            buf = ""
    if buf.strip(" \n;"):
        yield buf


def apply(db: sqlite3.Connection, src: str) -> sqlite3.Connection:
    for lit in literals(src):
        if re.search(r"\b(CREATE|ALTER|DROP)\b", lit):
            for st in statements(lit):
                try:
                    db.execute(st)
                except sqlite3.Error:
                    pass
    return db


def schema(db: sqlite3.Connection) -> set[str]:
    tables = [r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")]
    return {t for t in tables} | {f"{t}.{c[1]}" for t in tables for c in db.execute(f'PRAGMA table_info("{t}")')}


def lost(prev: str, cur: str) -> set[str]:
    """What the build of `prev` reads that a store opened by the build of `cur` lacks."""
    old = schema(apply(sqlite3.connect(":memory:"), prev))
    fresh = schema(apply(sqlite3.connect(":memory:"), cur))
    migrated = schema(apply(apply(sqlite3.connect(":memory:"), prev), cur))
    return (old - fresh) | (old - migrated)


T = 'const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS t (\\n    id TEXT PRIMARY KEY,\\n    body TEXT\\n)";\n'


@pytest.mark.smoke
@pytest.mark.parametrize("change, gone", [
    ('const M: &str = "ALTER TABLE t ADD COLUMN at INTEGER";', set()),
    ('const U: &str = r#"CREATE TABLE IF NOT EXISTS u (k TEXT)"#;', set()),
    ('const M: &str = "CREATE TABLE t2 (id TEXT, body TEXT, at INT); INSERT INTO t2 SELECT *, 0 FROM t;\\nDROP TABLE t;\\nALTER TABLE t2 RENAME TO t;";', set()),
    ('const M: &str = "ALTER TABLE t DROP COLUMN body;";', {"t.body"}),
    ('const M: &str = "ALTER TABLE t RENAME COLUMN body TO text;";', {"t.body"}),
    ('const M: &str = "ALTER TABLE t RENAME TO posts;";', {"t", "t.id", "t.body"}),
    ("rewrite", {"t.body"}),
])
def test_the_check_finds_what_a_change_takes_away(change, gone):
    cur = T.replace("body TEXT", "text TEXT") if change == "rewrite" else T + change
    assert lost(T, cur) == gone


def at_base(path: str) -> str | None:
    out = subprocess.run(["git", "-C", str(ROOT), "show", f"{BASE}:{path}"], capture_output=True, text=True)
    return out.stdout if out.returncode == 0 else None


@pytest.mark.smoke
@pytest.mark.parametrize("plugin, path", STORES)
def test_a_store_keeps_what_the_released_build_reads(plugin, path):
    if subprocess.run(["git", "-C", str(ROOT), "rev-parse", "-q", "--verify", BASE], capture_output=True).returncode:
        pytest.skip(f"no {BASE} branch to compare against")
    cur = (ROOT / path).read_text()
    assert schema(apply(sqlite3.connect(":memory:"), cur)), f"{path}: no table found in its SQL"
    prev = at_base(path) or at_base(MOVED.get(path, path))
    if prev is None:
        pytest.skip(f"{path} is new since {BASE}")
    gone = lost(prev, cur) - MAY_DROP.get(path, set())
    assert not gone, f"{plugin}: {path} drops or renames {sorted(gone)}, which the build on {BASE} reads"
