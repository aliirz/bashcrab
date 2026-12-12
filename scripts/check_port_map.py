#!/usr/bin/env python3
"""Fail if PORT_MAP.md has a status that is not Done or Documented exception.

Usage:
  python3 scripts/check_port_map.py           # strict (CI)
  python3 scripts/check_port_map.py --allow-partial   # warn mode during active port
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PORT_MAP = ROOT / "PORT_MAP.md"
ALLOWED_STRICT = {"Done", "Documented exception"}
ALLOWED_WARN = ALLOWED_STRICT | {"Partial", "Missing"}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--allow-partial",
        action="store_true",
        help="Allow Partial/Missing while the port is in progress (prints summary).",
    )
    args = ap.parse_args()
    text = PORT_MAP.read_text(encoding="utf-8")
    # Status column for markdown tables that include a Status header
    bad = []
    counts = {"Done": 0, "Partial": 0, "Missing": 0, "Documented exception": 0, "OTHER": 0}
    for i, line in enumerate(text.splitlines(), 1):
        if not line.startswith("|"):
            continue
        if "Status" in line and "---" not in line and line.count("|") >= 4:
            continue
        if re.match(r"^\|\s*-+", line):
            continue
        cells = [c.strip().strip("`") for c in line.strip().strip("|").split("|")]
        # find a cell that looks like a status
        status = None
        for c in cells:
            if c in {"Done", "Partial", "Missing", "Documented exception"}:
                status = c
                break
        if status is None:
            continue
        counts[status] = counts.get(status, 0) + 1
        allowed = ALLOWED_WARN if args.allow_partial else ALLOWED_STRICT
        if status not in allowed:
            bad.append((i, status, line[:160]))
        elif not args.allow_partial and status not in ALLOWED_STRICT:
            bad.append((i, status, line[:160]))

    print(
        "PORT_MAP status counts:",
        ", ".join(f"{k}={v}" for k, v in counts.items() if v),
    )
    if bad:
        print(f"FAIL: {len(bad)} row(s) not in {{{', '.join(sorted(ALLOWED_STRICT))}}}:", file=sys.stderr)
        for i, st, line in bad[:40]:
            print(f"  L{i} [{st}] {line}", file=sys.stderr)
        if len(bad) > 40:
            print(f"  … {len(bad)-40} more", file=sys.stderr)
        return 1
    print("OK" if not args.allow_partial else "OK (allow-partial)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
