+++
title = "Compare"
weight = 6
description = "How bashcrab relates to mini-swe-agent: language, UI, environments and cold start."
+++

<p class="lede">bashcrab is inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>, not a 100% copy of every mini surface.</p>

It keeps the same core bet: bash only, linear history, independent subprocesses, a completion sentinel, templated prompts, and cost/step limits. The table below is the UI and runtime delta from this repository’s README. Numbers in the benchmark section come from `BENCHMARKS.md` on a shared cloud VM (2026-12-12); treat them as that host’s result, not a laptop baseline.

## Next to mini-swe-agent

| | mini-swe-agent | bashcrab |
|---|---|---|
| Language | Python | Rust |
| Default action style (v2 `mini`) | Native tool calls | Native tool calls (default `litellm`); text fences via `litellm_textbased` / `openrouter_textbased` |
| Model routing | litellm / OpenRouter / Portkey | Default `litellm` via liter-llm; `openrouter/<model>` uses its OpenRouter route; `--model-class openrouter` selects the native client |
| Interactive UI | Rich REPL | Plain scrollback by default; ratatui Ledger via `--tui` |
| Envs | local, docker, singularity, bwrap, … | local + docker (more can plug into `Environment`) |
| Batch / SWE-bench | `mini-extra swebench` | Extension point documented; not blocking core |
| Trajectories | `mini-swe-agent-1.1` | Same format tag for inspector compatibility |

## When to choose which

- Choose **bashcrab** when you want a Rust binary, plain terminal scrollback by default, optional Ledger approval cards, and mini-compatible trajectories.
- Stay on **mini-swe-agent** when you need its wider environment set (singularity, bwrap, …) or the Python `mini-extra` batch tooling today.

This page does not compare bashcrab to other coding agents. Only claims already present in this repository appear here.

## Benchmark snapshot

Collected on a Cursor Cloud Agent VM, Linux `6.12.115+`, Rust 1.89.0, mini-swe-agent 2.4.6. Full methodology: [`BENCHMARKS.md`](https://github.com/aliirz/bashcrab/blob/main/BENCHMARKS.md).

| Metric | bashcrab | mini |
|--------|---------:|-----:|
| Cold `--help` mean | **2.05 ms** | **254.1 ms** |
| Cold `--help` median | 1.97 ms | 251.7 ms |
| 20-step mock loop (per-step) | 1.55 ms | — |
| `--help` peak RSS | 8.5 MiB | — |
| Release binary size | ~7.56 MiB | sources ~0.55 MiB (+ CPython) |

≈ **127×** faster cold CLI start for bashcrab on that host (interpreter and import cost dominate mini). The large gap is cold start, not shell exec. Parallel mock throughput and liter-llm binary-size notes stay in `BENCHMARKS.md`.
