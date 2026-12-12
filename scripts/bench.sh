#!/usr/bin/env bash
# Reproduce headline numbers for BENCHMARKS.md
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

cargo build --release -q
BIN="$ROOT/target/release/bashcrab"
echo "binary_bytes=$(wc -c < "$BIN")"

python3 - <<PY
import subprocess, time, statistics, json
bin = "$BIN"
samples = []
for _ in range(25):
    t0 = time.perf_counter()
    subprocess.run([bin, "--help"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    samples.append((time.perf_counter() - t0) * 1000)
samples.sort()
print(json.dumps({
    "cold_start_ms": {
        "n": len(samples),
        "mean": round(statistics.mean(samples), 3),
        "median": round(statistics.median(samples), 3),
        "p95": round(samples[int(0.95 * (len(samples) - 1))], 3),
    }
}, indent=2))
PY

BENCH_STEPS="${BENCH_STEPS:-20}" cargo test --release --test bench_mock_steps mock_n_steps_overhead -- --nocapture --ignored
BENCH_PARALLEL="${BENCH_PARALLEL:-4}" cargo test --release --test bench_mock_steps mock_parallel_agents -- --nocapture --ignored
