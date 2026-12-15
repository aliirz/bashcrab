# Benchmarks

For end-to-end task completion, see the [Harbor comparison of Bashcrab, Pi and
mini-swe-agent](benchmarks/harbor/README.md). It measures verifier results
on a fixed subset of Terminal-Bench 2.1 and DeepSWE.

## Startup and mock-model overhead

Same machine / VM, same wall clock window. Numbers below were collected on
**2026-12-12** in the Cursor Cloud Agent VM used for this PR.

## Environment

| Item | Value |
|------|-------|
| Host | Linux `6.12.115+` x86_64 (`uname -a`) |
| CPU / mem | Shared cloud VM (do not treat as laptop baseline) |
| bashcrab | `cursor/parity-benchmarks-54c8` @ this commit; `cargo build --release` (LTO + strip) |
| Rust | `rustc` / `cargo` **1.89.0** |
| mini-swe-agent | **2.4.6** via `pip install mini-swe-agent` (`~/.local/bin/mini`) |
| Tools | Python `time.perf_counter` (hyperfine / GNU `time` not installed) |

Reproduce:

```bash
cargo build --release
# cold start
python3 -c '...'  # see scripts/bench.sh / methodology below
BENCH_STEPS=20 cargo test --release --test bench_mock_steps mock_n_steps_overhead -- --nocapture --ignored
BENCH_PARALLEL=4 cargo test --release --test bench_mock_steps mock_parallel_agents -- --nocapture --ignored
```

## Results (this VM)

### Cold startup (`--help`)

Spawn process, print help, exit. 25 samples bashcrab / 15 samples mini.

| Binary | mean | median | p95 | min | max |
|--------|-----:|-------:|----:|----:|----:|
| **bashcrab** `target/release/bashcrab --help` | **2.05 ms** | **1.97 ms** | 2.43 ms | 1.58 ms | 2.70 ms |
| **mini** `mini --help` | **254.1 ms** | **251.7 ms** | 272.3 ms | 245.7 ms | 272.6 ms |

≈ **127×** faster cold CLI start for bashcrab on this host (interpreter + import cost dominates mini).

### Per-step overhead (mock model, N=20)

bashcrab in-process agent loop with **wiremock** OpenRouter stub (textbased fences),
local `sh -c` env, yolo UI. Measured by `tests/bench_mock_steps.rs`.

| Metric | bashcrab |
|--------|---------:|
| Steps | 20 |
| Total wall | 31.1 ms |
| **Per-step** | **1.55 ms** |
| Exit | `Submitted` |
| Process VmHWM | 9.6 MiB |

mini: no DeterministicModel harness run in this VM for an apples-to-apples
in-process loop (would require a separate Python driver). Expect mini per-step
to be dominated by Python + subprocess spawn similarly on the env side; the
large gap above is CLI cold-start, not shell exec.

### Peak RSS / memory

| Scenario | RSS / HWM |
|----------|----------:|
| bashcrab `--help` (`wait4` `ru_maxrss`) | **8.5 MiB** |
| bashcrab 20-step mock agent (`/proc/self/status` VmHWM) | **9.6 MiB** |

### Batch throughput (parallel mock agents)

Four concurrent 1-step mock agents sharing one wiremock server
(`mock_parallel_agents`):

| Metric | Value |
|--------|------:|
| Parallel agents | 4 |
| Elapsed | 0.004 s |
| **Throughput** | **≈ 982 agents/s** |

(Synthetic upper bound — mock HTTP + single echo/submit. Real LLM-bound runs
will be model-latency limited.)

### Release binary size

| Artifact | Size |
|----------|-----:|
| `target/release/bashcrab` (LTO, `strip = true`) | **7,921,200 bytes (~7.56 MiB)** |
| `liter-llm` 3.0.4 (litellm replacement; PR #14 on integ) | **23,523,728 bytes (~22.4 MiB)** release binary after pin; delta **+15,455,024 (~+15.5 MiB)** vs pre-liter models tip (8,068,704) |
| mini-swe-agent installed package tree (`.py`/data under site-packages, not a single binary) | ~0.55 MiB sources; runtime needs CPython |

## Methodology notes

1. **Cold start** — `subprocess.run([bin, "--help"])` timed with `perf_counter`; no disk-cache drop (not permitted on this VM).
2. **Per-step** — one `DefaultAgent::run` with N mocked chat completions; includes JSON parse, template render (Strict), local shell, observation template.
3. **RSS** — Linux `/proc/self/status` VmHWM inside the test process; `--help` uses `os.wait4` `ru_maxrss`.
4. **Parallel** — `tokio::spawn` of independent agents; not multi-process batch.
5. **Fairness** — same VM, consecutive runs; mini installed just-in-time for CLI cold-start only.

## CI check (optional)

Required CI remains `fmt` / `clippy -D warnings` / tests. Regenerating this file
is **optional** (manual or `workflow_dispatch`); see `PARITY.md` and
`docs/cookbook.md`.

## liter-llm smoke (PR #14)

- Mock prefix routing: `anthropic/`, `openai/`, `gemini/`, `deepseek/` via liter-llm custom providers → wiremock (`tests/litellm_prefix_mock.rs`).
- `litellm_response` → liter-llm `create_response` against wiremock `/responses`.
- Default `model_class` empty → `LitellmModel`; `openrouter/<model>` → native OpenRouter.

## Issue #45: helper process overhead

Release binaries, Ubuntu GitHub runner, baseline `84f3aed` versus issue branch.
Synthetic zero-latency deterministic model; median of five runs, 20/100 calls.
Timing uses normal PATH; helper-count instrumentation runs separately, untimed.
These isolate harness overhead, not provider latency or scored task quality.

| calls | baseline ms/step | candidate ms/step | saved ms/step |
|---:|---:|---:|---:|
| 20 | 17.243 | 15.078 | 2.164 |
| 100 | 16.116 | 15.015 | 1.101 |

Source: https://github.com/aliirz/bashcrab/actions/runs/49195175248

## Issue #44: helper process overhead

Release binaries, Ubuntu GitHub runner, baseline `84f3aed` versus issue branch.
Synthetic zero-latency deterministic model; median of five runs, 20/100 calls.
Timing uses normal PATH; helper-count instrumentation runs separately, untimed.
These isolate harness overhead, not provider latency or scored task quality.

| calls | baseline ms/step | candidate ms/step | saved ms/step |
|---:|---:|---:|---:|
| 20 | 15.235 | 3.670 | 11.564 |
| 100 | 14.466 | 3.305 | 11.162 |

Source: https://github.com/aliirz/bashcrab/actions/runs/49195173380

## Issue #47: shared lazy model transport

Release Ubuntu CI, baseline `84f3aed` versus `3b78e4a`, synthetic localhost HTTP
provider, one submit call per process, median of five fresh processes:

| | wall time | platform CA loads |
|---|---:|---:|
| baseline | 38.512 ms | 2 |
| shared transport | 33.640 ms | 0 |

Source: https://github.com/aliirz/bashcrab/actions/runs/49195939276
The mock completes a real liter-llm tool call. Debug logging counts store loads;
HTTPS still uses normal verification and a reused TLS client. This measures
startup overhead, not network latency or task scores. HTTP through an HTTPS
proxy also retains normal certificate verification.

## Append-only trajectory checkpoints (#46, 2026-12-14)

GitHub Ubuntu runner, debug build, commit beabc79. The explicit
`trajectory_journal::benchmark_checkpoint_growth` test appends 50 KB at each of
100 checkpoints and measures save work only (not model or command latency).
Same-process medians, milliseconds:

| Save strategy | first 10 | last 10 |
|---|---:|---:|
| Clone + full pretty JSON rewrite | 9.379 | 159.602 |
| Append new messages + metadata | 1.675 | 1.662 |

Source: https://github.com/aliirz/bashcrab/actions/runs/49194152965
The final full JSON save still happens once. These are checkpoint microbenchmark
results, not an end-to-end task speedup or a release-build comparison.
