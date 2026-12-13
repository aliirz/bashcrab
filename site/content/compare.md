+++
title = "Compare"
weight = 6
description = "How bashcrab relates to mini-swe-agent, from this repository’s README and BENCHMARKS.md."
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Same core bet — bash only, linear history, independent shells — in a Rust binary with plain scrollback or a Ledger.</p>

Ali uses bashcrab day to day in place of mini (and similar harnesses). The table is the UI and runtime delta from the README, not a product bake-off. Nothing here invents claims about other tools.

| | mini-swe-agent | bashcrab |
|---|---|---|
| Language | Python | Rust |
| Default action style (v2 `mini`) | Native tool calls | Native tool calls (default `litellm`); text fences via `*_textbased` |
| Model routing | litellm / OpenRouter / Portkey | Default `litellm` via liter-llm; `openrouter/<model>` or `--model-class openrouter` |
| Interactive UI | Rich REPL | Plain scrollback by default; ratatui Ledger via `--tui` |
| Envs | local, docker, singularity, bwrap, … | local + docker |
| Trajectories | `mini-swe-agent-1.1` | Same format tag |

## Cold start (same VM)

From [`BENCHMARKS.md`](https://github.com/aliirz/bashcrab/blob/main/BENCHMARKS.md) on a Cursor Cloud Agent VM (2026-12-12): bashcrab `--help` mean **2.05 ms** vs mini **254.1 ms** (~127× on that host). That gap is cold start (interpreter and imports), not shell exec. Full methodology stays in the file.
