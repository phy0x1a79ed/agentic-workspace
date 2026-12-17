#!/usr/bin/env python3
"""The parity script. `run.py --help` and `run.py --list` say how to use it; parity.py holds the framework."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rows  # noqa: F401,E402  (registers the rows)
from parity import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main())
