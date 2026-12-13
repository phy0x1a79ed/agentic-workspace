#!/usr/bin/env python3
"""Fold productivity.toml's accounts and drives into social.toml, for the wave B cutover on alcor.

Copies each [account.*] and [bucket.*] table, minus the retired `cooperative` key, and each
secret file a table names, into social's dir. `callers` is retired and not copied. Refuses a
table social.toml already holds and a secret whose name is taken with other bytes. Run as root:

    python3 -I fold-productivity.py --dry-run
    python3 -I fold-productivity.py
"""

import argparse
import datetime
import os
import pwd
import re
import shutil
import sys
import tomllib

HEADER = re.compile(r"^\[(account|bucket)\.([^\]]+)\]\s*(#.*)?$")
ANY_HEADER = re.compile(r"^\s*\[")
FILE_KEY = re.compile(r'^(\s*\w+_file\s*=\s*)"([^"]+)"(.*)$')
RETIRED = re.compile(r"^\s*cooperative\s*=")
SECRET = re.compile(r'^(\s*(?:token|cookie|client_secret|refresh_token)\s*=\s*)"[^"]*"', re.M)


def tables(text):
    """Each [account.*] or [bucket.*] block of `text`: (header name, its lines)."""
    out, cur = [], None
    for line in text.splitlines():
        m = HEADER.match(line)
        if m:
            cur = (f"{m.group(1)}.{m.group(2)}", [line])
            out.append(cur)
        elif ANY_HEADER.match(line):
            cur = None
        elif cur is not None and not line.lstrip().startswith("#"):
            cur[1].append(line)
    return [(name, [l for l in lines if not RETIRED.match(l)]) for name, lines in out]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--from-dir", default="/var/lib/awm/productivity")
    ap.add_argument("--to-dir", default="/var/lib/awm/social")
    ap.add_argument("--owner", default="awm-social")
    ap.add_argument("--dry-run", action="store_true")
    a = ap.parse_args()
    src, dst = os.path.join(a.from_dir, "productivity.toml"), os.path.join(a.to_dir, "social.toml")
    with open(src, "rb") as f:
        src_text = f.read().decode()
    with open(dst, "rb") as f:
        dst_text = f.read().decode()
    held = tomllib.loads(dst_text)
    secrets_dir = os.path.join(a.to_dir, "secrets")
    blocks, copies, problems = [], [], []
    for name, lines in tables(src_text):
        kind, key = name.split(".", 1)
        if key in held.get(kind, {}):
            problems.append(f"social.toml already holds [{name}]")
            continue
        body = []
        for line in lines:
            m = FILE_KEY.match(line)
            if m:
                old = m.group(2) if os.path.isabs(m.group(2)) else os.path.join(a.from_dir, m.group(2))
                new = os.path.join(secrets_dir, os.path.basename(old))
                if os.path.exists(new) and open(new, "rb").read() != open(old, "rb").read():
                    problems.append(f"[{name}]: {new} exists with other bytes")
                copies.append((old, new))
                line = f'{m.group(1)}"{new}"{m.group(3)}'
            body.append(line)
        while body and not body[-1].strip():
            body.pop()
        blocks.append("\n".join(body))
    stamp = datetime.datetime.now().astimezone().strftime("%Y-%m-%d")
    added = f"\n# Tony's own accounts and drives, folded in from productivity.toml on {stamp}.\n" + "\n\n".join(blocks) + "\n"
    merged = dst_text.rstrip("\n") + "\n" + added
    tomllib.loads(merged)
    print(f"tables: {', '.join(n for n, _ in tables(src_text))}")
    for old, new in copies:
        print(f"secret: {old} -> {new}")
    for p in problems:
        print(f"REFUSED: {p}", file=sys.stderr)
    if problems:
        return 1
    if a.dry_run:
        print("--- dry run: social.toml would gain ---")
        print(SECRET.sub(r'\1"…"', added))
        return 0
    owner = pwd.getpwnam(a.owner)
    backup = f"{dst}.pre-fold-productivity"
    shutil.copy2(dst, backup)
    for old, new in copies:
        shutil.copy2(old, new)
        os.chown(new, owner.pw_uid, owner.pw_gid)
        os.chmod(new, 0o600)
    tmp = dst + ".tmp"
    with open(tmp, "w") as f:
        f.write(merged)
    os.chown(tmp, owner.pw_uid, owner.pw_gid)
    os.chmod(tmp, 0o600)
    os.replace(tmp, dst)
    print(f"wrote {dst}; the old file is {backup}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
