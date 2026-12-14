+++
title = "Compare"
weight = 6
description = "bashcrab and mini-swe-agent: language, UI, environments, and cold start from this repository."
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Core rules match: bash only, linear history, independent shells. bashcrab is a Rust binary with an inline editor and ordinary scrollback.</p>

The table below is the UI and runtime delta from the README. This page does not invent claims about other tools.

| | mini-swe-agent | bashcrab |
|---|---|---|
| Language | Python | Rust |
| Default action style (v2 `mini`) | Native tool calls | Native tool calls (default `litellm`); text fences via `*_textbased` |
| Model routing | litellm / OpenRouter / Portkey | Default `litellm` via liter-llm; `openrouter/<model>` or `--model-class openrouter` |
| Interactive UI | Rich REPL | Plain scrollback by default; one inline editor |
| Envs | local, docker, singularity, bwrap, … | local + docker |
| Trajectories | `mini-swe-agent-1.1` | Same format tag |

## Cold start (same VM)

Source: [`BENCHMARKS.md`](https://github.com/aliirz/bashcrab/blob/main/BENCHMARKS.md) on a Cursor Cloud Agent VM (2026-12-12).

| Binary | `--help` mean |
|--------|--------------:|
| bashcrab | **2.05 ms** |
| mini | **254.1 ms** |

On that host, bashcrab cold start is about 127 times faster. The gap is cold start (interpreter and imports). It is not shell execution. Full methodology is in `BENCHMARKS.md`.
