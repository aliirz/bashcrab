+++
title = "Compare"
weight = 6
description = "Compare Bashcrab, Pi and mini-swe-agent on 22 Terminal-Bench tasks. See how Bashcrab and mini differ in the terminal."
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Same core rules: bash only, linear history, independent shells.</p>

| | mini-swe-agent | bashcrab |
|---|---|---|
| Language | Python | Rust |
| Default action style (v2 `mini`) | Native tool calls | Native tool calls (default `litellm`); text fences via `*_textbased` |
| Model routing | litellm / OpenRouter / Portkey | Default `litellm` via liter-llm; `openrouter/<model>` or `--model-class openrouter` |
| Interactive UI | Rich REPL | One inline editor, ordinary scrollback |
| Envs | local, docker, singularity, bwrap, … | local + docker |
| Trajectories | `mini-swe-agent-1.1` | Same format tag |

## Terminal-Bench 2.1

All three agents used the same DeepSeek V4.1 Flash model through OpenRouter. Each made three attempts on each of 22 tasks. The table counts only tasks where all nine attempts finished.

| Agent | Successful attempts | Solve rate | Solved on all three attempts |
|---|---:|---:|---:|
| Bashcrab `42cd3d4` | 53/66 | 80.3% | 17/22 |
| Pi 1.10.0 | 51/66 | 77.3% | 14/22 |
| mini-swe-agent 2.4.6 | 56/66 | 84.8% | 16/22 |

Bashcrab solved two more attempts than Pi and three fewer than mini. Both differences fall within the uncertainty of this small sample.

**Interim results.** The Harbor run paused on 16 December 2026 after 217 of 306 planned trials. The table covers 198 matched attempts. The tested build predates the [gateway, Bash runner and verification changes](https://github.com/aliirz/bashcrab/pull/125) now on `main`.

[Read the method and confidence intervals](https://github.com/aliirz/bashcrab/tree/main/benchmarks/harbor) · [View individual trials](https://github.com/aliirz/bashcrab/blob/main/benchmarks/harbor/trials.csv)

## Cold start

Same VM, from [`BENCHMARKS.md`](https://github.com/aliirz/bashcrab/blob/main/BENCHMARKS.md) (Cursor Cloud Agent VM, 2026-12-12).

| Binary | `--help` mean |
|--------|--------------:|
| bashcrab | **2.05 ms** |
| mini | **254.1 ms** |

About 127 times faster. The gap is interpreter and import time, not shell execution.
