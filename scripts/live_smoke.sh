#!/usr/bin/env bash
# Exercise the installed CLI flow against the broken-adder fixture.
set -euo pipefail
umask 077
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODEL="${BASHCRAB_SMOKE_MODEL:-${BASHCRAB_MODEL:-deepseek/deepseek-v4.1-flash-1017}}"
COST_LIMIT="${BASHCRAB_SMOKE_COST_LIMIT:-0.05}"
STEP_LIMIT="${BASHCRAB_SMOKE_STEP_LIMIT:-25}"
: "${OPENROUTER_API_KEY:?provider credential required for live smoke}"
OUT="${BASHCRAB_SMOKE_OUT:-$ROOT/target/smoke}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)/live-smoke.traj.json"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
FIXTURE="$ROOT/tests/fixtures/broken_adder"
cp -R "$FIXTURE" "$TMP/work"
cd "$TMP/work"
if python3 -B test_adder.py >/dev/null 2>&1; then
  echo 'Expected the original adder fixture to fail' >&2; exit 1
fi
export BASHCRAB_GLOBAL_CONFIG_DIR="$TMP/config" MSWEA_CONFIGURED=true
# Only the model client gets the credential. Shell commands run in an offline
# container as the runner UID, with just the throwaway fixture mounted.
IMAGE=python:3.12-slim
python3 -I - "$TMP/environment.yaml" "$PWD" "$IMAGE" <<'PY'
import json, os, sys
from pathlib import Path
out, work, image = sys.argv[1:]
args = ['--rm', '--network=none', '--cap-drop=ALL', '--security-opt=no-new-privileges',
        '--pids-limit=64', '--memory=256m', '--user', f'{os.getuid()}:{os.getgid()}',
        '-v', work + ':/work']
Path(out).write_text(json.dumps({'environment': {'environment_class': 'docker', 'image': image,
    'cwd': '/work', 'run_args': args, 'container_timeout': '10m', 'forward_env': []}}))
PY
# Keep raw model output/trajectory private even when the process fails. Only a
# checked, successful trajectory is copied to the publicly uploaded artifact.
if ! cargo run --release --locked --manifest-path "$ROOT/Cargo.toml" --bin bashcrab -- \
    -t 'Fix adder.py so python3 test_adder.py passes. Run the tests, then submit.' \
    -m "$MODEL" --model-class openrouter -y --agent-class default --exit-immediately --no-tui \
    --cost-limit "$COST_LIMIT" --step-limit "$STEP_LIMIT" \
    -c "$ROOT/config/mini.yaml" -c "$TMP/environment.yaml" -o "$TMP/run.json" >"$TMP/cli.log" 2>&1; then
  echo 'Live smoke: bashcrab exited unsuccessfully' >&2; exit 1
fi
python3 -I - "$TMP/run.json" <<'PY'
import json, os, sys
from pathlib import Path
raw = Path(sys.argv[1]).read_bytes()
if os.environ['OPENROUTER_API_KEY'].encode() in raw:
    sys.exit('Refusing to publish trajectory containing provider credential')
if json.loads(raw)['info']['exit_status'] != 'Submitted':
    sys.exit('Live smoke: run did not submit')
PY
# Test only the resulting implementation, using a fresh copy of the trusted test.
mkdir "$TMP/verify"
cp "$FIXTURE/test_adder.py" "$TMP/verify/"
[[ -f adder.py && ! -L adder.py ]] || { echo 'Expected a regular adder.py' >&2; exit 1; }
cp adder.py "$TMP/verify/"
docker run --rm --network=none --cap-drop=ALL --security-opt=no-new-privileges \
  --pids-limit=64 --memory=128m --user "$(id -u):$(id -g)" \
  -v "$TMP/verify:/work:ro" -w /work "$IMAGE" python3 -B test_adder.py >"$TMP/test.log" 2>&1 || {
  echo 'Live smoke: repaired adder failed original tests' >&2; exit 1;
}
cp "$TMP/run.json" "$OUT"
printf 'Live smoke OK: Submitted; original adder tests pass. Trajectory: %s\n' "$OUT"
