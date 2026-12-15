+++
title = "Compare"
weight = 6
description = "bashcrab and mini-swe-agent: language, UI, environments, and cold start from this repository."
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

## Cold start

Same VM, from [`BENCHMARKS.md`](https://github.com/aliirz/bashcrab/blob/main/BENCHMARKS.md) (Cursor Cloud Agent VM, 2026-12-12).

| Binary | `--help` mean |
|--------|--------------:|
| bashcrab | **2.05 ms** |
| mini | **254.1 ms** |

About 127 times faster. The gap is interpreter and import time, not shell execution.
