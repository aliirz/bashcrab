#!/usr/bin/env bash
# Live OpenRouter smoke: trivial fix in the fixture repo with a hard cost cap.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODEL="${BASHCRAB_SMOKE_MODEL:-${BASHCRAB_MODEL:-openrouter/auto}}"
COST_LIMIT="${BASHCRAB_SMOKE_COST_LIMIT:-0.05}"
OUT_DIR="${BASHCRAB_SMOKE_OUT:-$ROOT/target/smoke}"
mkdir -p "$OUT_DIR"

if [[ -z "${OPENROUTER_API_KEY:-}" ]]; then
  echo "OPENROUTER_API_KEY not set; refusing to run live smoke" >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
cp -R "$ROOT/tests/fixtures/broken_adder/." "$WORK/"

TRAJ="$OUT_DIR/live-smoke.traj.json"

echo "bashcrab live smoke: model=$MODEL cost_limit=$COST_LIMIT work=$WORK"
cargo run --release --manifest-path "$ROOT/Cargo.toml" -- \
  run \
  --task "Fix adder.py so that python3 test_adder.py passes. Then submit with COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT." \
  --model "$MODEL" \
  --yolo \
  --cost-limit "$COST_LIMIT" \
  --step-limit 25 \
  --no-tui \
  -o "$TRAJ" \
  --config "$ROOT/config/default.yaml"

python3 "$WORK/test_adder.py"
echo "live smoke OK — trajectory at $TRAJ"
