#!/usr/bin/env python3
"""Fail if PORT_MAP.md has a status that is not Done or Documented exception.

Also asserts the Test oracle section lists every mini `tests/**/test_*.py`
module (41 at mini-swe-agent v2.4.6).

Usage:
  python3 scripts/check_port_map.py           # strict (CI end state)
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

# Canonical inventory at mini-swe-agent v2.4.6 / main 04d809c (41 modules).
# Prefer vendor clone when present; otherwise use this pinned list.
PINNED_MINI_TESTS = [
    "tests/agents/test_default.py",
    "tests/agents/test_init.py",
    "tests/agents/test_interactive.py",
    "tests/agents/test_multimodal.py",
    "tests/config/test_init.py",
    "tests/config/test_swebench_template.py",
    "tests/environments/extra/test_bubblewrap.py",
    "tests/environments/extra/test_contree.py",
    "tests/environments/extra/test_swerex_docker.py",
    "tests/environments/extra/test_swerex_modal.py",
    "tests/environments/test_docker.py",
    "tests/environments/test_init.py",
    "tests/environments/test_local.py",
    "tests/environments/test_singularity.py",
    "tests/models/test_actions_toolcall.py",
    "tests/models/test_anthropic_model_integration.py",
    "tests/models/test_anthropic_utils.py",
    "tests/models/test_cache_control.py",
    "tests/models/test_content_string.py",
    "tests/models/test_format_error_response_persistence.py",
    "tests/models/test_init.py",
    "tests/models/test_litellm_model.py",
    "tests/models/test_litellm_textbased_model.py",
    "tests/models/test_openrouter_textbased_model.py",
    "tests/models/test_portkey_model.py",
    "tests/models/test_portkey_response_model.py",
    "tests/models/test_test_models.py",
    "tests/models/test_truncation_finish_reason.py",
    "tests/run/test_batch_progress.py",
    "tests/run/test_cli_integration.py",
    "tests/run/test_extra_config.py",
    "tests/run/test_inspector.py",
    "tests/run/test_local.py",
    "tests/run/test_programbench.py",
    "tests/run/test_run_hello_world.py",
    "tests/run/test_save.py",
    "tests/run/test_swebench.py",
    "tests/run/test_swebench_single.py",
    "tests/test_fire.py",
    "tests/test_init.py",
    "tests/utils/test_serialize.py",
]


def mini_test_modules() -> list[str]:
    vendor = ROOT / "vendor" / "mini-swe-agent" / "tests"
    if vendor.is_dir():
        found = sorted(
            p.relative_to(vendor.parent).as_posix()
            for p in vendor.rglob("test_*.py")
        )
        if found:
            return found
    return list(PINNED_MINI_TESTS)


def extract_section(text: str, heading: str) -> str:
    """Return markdown body from `## heading` until the next `## ` heading."""
    lines = text.splitlines()
    start = None
    for i, line in enumerate(lines):
        if line.startswith("## ") and heading.lower() in line.lower():
            start = i
            break
    if start is None:
        return ""
    end = len(lines)
    for j in range(start + 1, len(lines)):
        if lines[j].startswith("## "):
            end = j
            break
    return "\n".join(lines[start:end])


def test_oracle_rows(section: str) -> list[tuple[str, str]]:
    """Return (mini_test_path, status) rows from the Test oracle table."""
    rows: list[tuple[str, str]] = []
    for line in section.splitlines():
        if not line.startswith("|"):
            continue
        if "Status" in line and "---" not in line:
            continue
        if re.match(r"^\|\s*-+", line):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) < 3:
            continue
        mini = cells[0].strip().strip("`")
        if not mini.startswith("tests/"):
            continue
        status = None
        for c in cells:
            raw = c.strip().strip("`")
            if raw in ALLOWED_WARN:
                status = raw
                break
        if status is None:
            continue
        rows.append((mini, status))
    return rows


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
    bad: list[tuple[int, str, str]] = []
    counts = {"Done": 0, "Partial": 0, "Missing": 0, "Documented exception": 0, "OTHER": 0}
    for i, line in enumerate(text.splitlines(), 1):
        if not line.startswith("|"):
            continue
        if "Status" in line and "---" not in line and line.count("|") >= 4:
            continue
        if re.match(r"^\|\s*-+", line):
            continue
        cells = [c.strip().strip("`") for c in line.strip().strip("|").split("|")]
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

    # --- Test oracle inventory (41 modules) ---
    expected = mini_test_modules()
    section = extract_section(text, "Test oracle")
    if not section:
        print("FAIL: PORT_MAP.md missing '## Test oracle' section", file=sys.stderr)
        return 1
    rows = test_oracle_rows(section)
    listed = [m for m, _ in rows]
    listed_set = set(listed)
    expected_set = set(expected)
    missing_mods = sorted(expected_set - listed_set)
    extra_mods = sorted(listed_set - expected_set)
    dupes = sorted({m for m in listed if listed.count(m) > 1})

    oracle_counts = {"Done": 0, "Partial": 0, "Missing": 0, "Documented exception": 0}
    for _, st in rows:
        oracle_counts[st] = oracle_counts.get(st, 0) + 1

    print(
        "Test oracle counts:",
        ", ".join(f"{k}={v}" for k, v in oracle_counts.items()),
        f"(rows={len(rows)}, expected={len(expected)})",
    )

    inventory_bad = False
    if missing_mods:
        inventory_bad = True
        print(
            f"FAIL: Test oracle missing {len(missing_mods)} mini test module(s):",
            file=sys.stderr,
        )
        for m in missing_mods[:40]:
            print(f"  {m}", file=sys.stderr)
    if extra_mods:
        inventory_bad = True
        print(
            f"FAIL: Test oracle has {len(extra_mods)} unknown mini path(s):",
            file=sys.stderr,
        )
        for m in extra_mods[:20]:
            print(f"  {m}", file=sys.stderr)
    if dupes:
        inventory_bad = True
        print(f"FAIL: Test oracle duplicate rows: {dupes}", file=sys.stderr)
    if len(expected) != 41:
        # Soft warning if vendor differs from pinned 41; still require full listing.
        print(
            f"NOTE: mini test module count is {len(expected)} (pinned baseline is 41)",
            file=sys.stderr,
        )

    if bad:
        print(
            f"FAIL: {len(bad)} row(s) not in {{{', '.join(sorted(ALLOWED_STRICT))}}}:",
            file=sys.stderr,
        )
        for i, st, line in bad[:40]:
            print(f"  L{i} [{st}] {line}", file=sys.stderr)
        if len(bad) > 40:
            print(f"  … {len(bad) - 40} more", file=sys.stderr)
        return 1
    if inventory_bad:
        return 1
    print("OK" if not args.allow_partial else "OK (allow-partial)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
