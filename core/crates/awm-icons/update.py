#!/usr/bin/env python3
"""Write tabler.tsv from an unpacked @tabler/icons package: update.py <package dir>."""
import json
import sys
from html import escape
from pathlib import Path

package = Path(sys.argv[1])
version = json.loads((package / "package.json").read_text())["version"]
icons = json.loads((package / "icons.json").read_text())
nodes = json.loads((package / "tabler-nodes-outline.json").read_text())
rows = [f"# @tabler/icons {version}, outline. MIT, see LICENSE. Written by update.py: name, category, tags, drawing."]
for name, icon in sorted(icons.items()):
    if name not in nodes:
        continue
    drawing = "".join(f"<{tag}" + "".join(f' {k}="{escape(str(v))}"' for k, v in attrs.items()) + "/>" for tag, attrs in nodes[name])
    tags = " ".join(str(t) for t in icon["tags"])
    row = [name, icon["category"], tags, drawing]
    assert not any("\t" in cell or "\n" in cell for cell in row), name
    rows.append("\t".join(row))
here = Path(__file__).parent
(here / "tabler.tsv").write_text("\n".join(rows) + "\n")
(here / "LICENSE").write_text((package / "LICENSE").read_text())
