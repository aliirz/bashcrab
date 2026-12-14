#!/usr/bin/env bash
# Lint pass: compile each module, then flag lines over 88 columns and trailing spaces.
set -u
cd "$(dirname "$0")/.."
status=0
for f in src/tinyslug/__init__.py src/tinyslug/slug.py src/tinyslug/cli.py tests/test_slug.py tests/test_cli.py; do
  sleep 1.5
  python3 -m py_compile "$f" || { echo "FAIL $f: does not compile"; status=1; continue; }
  long=$(awk 'length > 88 { printf "%d ", NR }' "$f")
  trail=$(grep -n ' $' "$f" | cut -d: -f1 | tr '\n' ' ')
  if [ -n "$long$trail" ]; then
    [ -n "$long" ] && echo "FLAG $f: line too long (> 88): $long"
    [ -n "$trail" ] && echo "FLAG $f: trailing whitespace: $trail"
    status=1
  else
    echo "ok   $f"
  fi
done
[ $status -eq 0 ] && echo "slow_check: clean" || echo "slow_check: issues found"
exit $status
