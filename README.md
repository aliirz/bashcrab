<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/bashcrab-banner.svg" type="image/svg+xml" />
    <source media="(prefers-color-scheme: dark)" srcset="assets/bashcrab-banner.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/bashcrab-banner-light.svg" type="image/svg+xml" />
    <source media="(prefers-color-scheme: light)" srcset="assets/bashcrab-banner-light.png" />
    <img src="assets/bashcrab-banner.png" alt="bashcrab" width="100%" />
  </picture>
</p>

# bashcrab

[![CI](https://github.com/aliirz/bashcrab/actions/workflows/ci.yml/badge.svg)](https://github.com/aliirz/bashcrab/actions/workflows/ci.yml)
[![coverage](https://img.shields.io/badge/coverage-lcov%20artifact-informational)](https://github.com/aliirz/bashcrab/actions/workflows/ci.yml)

A **100% Rust port** of [mini-swe-agent](https://mini-swe-agent.com/latest/) v2.4.6. The only intentional UI exception is bashcrab’s Ledger TUI (plus risk line / typed-`y` destructive gate); interactive **behaviour** still matches mini’s modes, slash commands, messages, and Ctrl+C. See [`PORT_MAP.md`](PORT_MAP.md).

The model’s only tool is **bash**. There is no tool-calling API: the model replies with reasoning plus exactly one fenced bash block, the harness parses it, runs it, and feeds the output back. History is linear. Every step is an independent subprocess.

## Install

```bash
cargo install --path .
# or, once published:
# cargo install bashcrab
```

Requires Rust **1.89 or newer** (MSRV in `Cargo.toml`). System packages older than 1.89 (for example Ubuntu's 1.85) will fail to build — install via [rustup](https://rustup.rs/).

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | Normal agent-flow exit: `Submitted`, `LimitsExceeded`, `TimeExceeded`, or `RepeatedFormatError` |
| 1 | Uncaught exception; the trajectory is saved before the error propagates |
| 130 | Ctrl+C escapes the interrupt prompt; saves without an exit message |

Exit status names in trajectories preserve the exception class name.

## Quickstart (OpenRouter)

```bash
export OPENROUTER_API_KEY=sk-or-...
bashcrab -m anthropic/claude-sonnet-4.5 -t "Add a README section about install"
```

Non-interactive / CI:

```bash
# `run` uses plain output; -y skips per-command confirmation.
bashcrab run -t "Fix the failing test" -m anthropic/claude-sonnet-4.5 -y -o out.traj.json
```

Any OpenAI-compatible endpoint works:

```bash
bashcrab --base-url http://127.0.0.1:8000/v1 -m local-model -t "…" --no-tui -y
```

## Modes

| Flag / key | Behavior |
|---|---|
| (default) | Plain output in terminal scrollback; confirm each command |
| `-y` / `--yolo` | Run without confirmation |
| `--tui` | Opt into Ledger command approval cards when stdin and stdout are terminals |
| `--no-tui` | Explicit plain output (retained for compatibility; also used by `run`) |
| TUI `Shift-Y` | Run this command and switch to YOLO |

Assistant replies appear as they arrive in ordinary scrollback, before command approval
and the finish prompt, and remain visible after pressing Enter to finish. An empty
final submission does not hide earlier replies. `--tui` falls back to plain output
for piped input or output; `run` always uses plain output.

## Config

YAML configs follow mini-swe-agent’s layout (`agent` / `model` / `environment`). Builtin default is textbased fences (` ```mswea_bash_command `), matching mini’s `mini_textbased.yaml` / `default.yaml`.

```bash
bashcrab -c config/default.yaml -c my-overrides.yaml -m openai/gpt-4o
```

Useful keys:

```yaml
agent:
  step_limit: 0          # 0 = unlimited
  cost_limit: 3.0
  mode: confirm          # confirm | step | yolo
  system_template: |
    ...
  instance_template: |
    Please solve this issue: {{task}}
model:
  model_name: anthropic/claude-sonnet-4.5
  base_url: https://openrouter.ai/api/v1
  cost_tracking: default         # or ignore_errors / MSWEA_COST_TRACKING=ignore_errors for free/local
  action_regex: "```mswea_bash_command\\s*\\n(.*?)\\n```"
environment:
  timeout: 30
  env: { PAGER: cat }
  # environment_class: docker
  # image: ubuntu:22.04
```

Trajectories are written as JSON with `trajectory_format: "mini-swe-agent-1.1"` so mini’s inspector still works (`-o path.traj.json`).

## Cookbook / library bindings (G38)

Minimal bindings example (no TUI):

```bash
export OPENROUTER_API_KEY=sk-or-...
cargo run --example hello_world -- -t "Write hello.txt"
```

See [`docs/cookbook.md`](docs/cookbook.md) for mix-and-match patterns (tool-calling vs text fences, extra template vars, docker, trajectory extras). Test oracle vs mini: [`TEST_ORACLE.md`](TEST_ORACLE.md). Perf notes: [`BENCHMARKS.md`](BENCHMARKS.md).

## Architecture

```mermaid
flowchart TD
  A[Task + Jinja prompts] --> B[Linear message history]
  B --> C[Model.query OpenRouter]
  C --> D{Exactly one bash fence?}
  D -->|no| E[Format-error user message]
  E --> B
  D -->|yes| F[UI confirm / yolo]
  F --> G[Environment.execute]
  G --> H{Output starts with COMPLETE_TASK...?}
  H -->|yes| I[Exit Submitted]
  H -->|no| J[Observation template]
  J --> B
  C --> K{Step / cost / time limits}
  K -->|exceeded| L[Pause: raise or stop]
```

**Crates layout**

| Module | Role |
|---|---|
| `agent` | Compact loop (`DefaultAgent`), UI hooks, risk classifier |
| `model` | `Model` trait + OpenRouter / OpenAI-compatible client + fence parser |
| `env` | `Environment` trait: `local` (subprocess + process-group kill) and `docker` |
| `tui` | Ledger view (ratatui) — UI-agnostic core talks via `UiSink` |
| `config` | YAML + minijinja templates |
| `trajectory` | mini-compatible `.traj.json` |
| `batch` | Extension-point docs for SWE-bench-style runners |

One step: `query` → parse fence → `confirm_command` (TUI/plain) → `env.execute` → observation message → append → repeat.

## Ledger TUI

Use `bashcrab --tui -t "…"` to open a scrolling **Ledger** for command approval:

- Past steps collapse to a one-line thought, `$ command`, exit badge (`✓` / `✗ code` / `⏱`), duration; output folds after 3 lines (`o` toggles).
- Pending command sits in a heavy-bordered card pinned above the input: thought, full command, local risk read, and a text field. Approval is text-entry first: `Enter` on empty input runs; any typed text rejects verbatim on `Enter` (so words beginning `e`, `y`, `m`, `r`, or `i` never trigger actions).
- `Tab` on an empty field explicitly opts into shortcut mode (the card shows a visible hint): bare `Enter` run, `e` edit, `r` reject, `i` instruct, `m` cycle mode, `Shift-Y` run + YOLO. Press `Tab`/`Esc` to return to text entry.
- Slash commands match the plain frontend: `/y` switch to yolo and run, `/c` confirm, `/u` switch to human mode, `/h` help, `/m` multiline reject note (`Esc` then `Enter` submits). Destructive commands get a red border and require explicit typed `y` followed by `Enter`; empty `Enter` never confirms them. Bracketed paste is inserted as text and never executed immediately.
- Edited commands keep their edited action in the saved trajectory (`edited by you` appears in the transcript). Editing a safe command into a destructive one re-enters the typed-`y` gate.
- Status bar: model · step n/max · $cost/$limit · mode pill · elapsed · cwd (git branch). Limits and finish use the shared line prompts after leaving the alternate screen.
- Ledger is the only TUI (no visual/`-v` UI — mini v2 removed it).
- If Ledger cannot initialize or read/draw an approval card, the run stops without executing the pending command. Terminal settings are restored when the card closes, including on initialization errors.

## Comparison with mini-swe-agent

bashcrab is a line-by-line behavioural **port** of mini (see `PORT_MAP.md`). The table below is the UI/runtime delta only.

| | mini-swe-agent | bashcrab |
|---|---|---|
| Language | Python | Rust |
| Default action style (v2 `mini`) | Native tool calls | Native tool calls (default `litellm`); text fences via `litellm_textbased` / `openrouter_textbased` |
| Model routing | litellm / OpenRouter / Portkey | **Default `litellm`** via liter-llm 3.0.4; `openrouter/<model>` uses its OpenRouter route; `--model-class openrouter` selects the native client |
| Interactive UI | Rich REPL | Plain scrollback by default; ratatui Ledger via `--tui` |
| Envs | local, docker, singularity, bwrap, … | local + docker (more can plug into `Environment`) |
| Batch / SWE-bench | `mini-extra swebench` | Extension point documented; not blocking core |
| Trajectories | `mini-swe-agent-1.1` | Same format tag for inspector compatibility |

We stay faithful to mini’s core bet: **bash only, linear history, independent subprocesses, completion sentinel, templated prompts, cost/step limits**. Default action mode matches mini v2 (`litellm` tool-calling via liter-llm); keep `*_textbased` for fence-only workflows. The default OpenRouter route and the explicit native client both replay the provider’s opaque `reasoning_details` on subsequent tool turns.

## License

MIT. Built with respect for [mini-swe-agent](https://github.com/SWE-agent/mini-swe-agent) (Princeton / Stanford SWE-agent team). Logo assets in `assets/`.

Custom configuration classes: see [runtime config providers](docs/CONFIG_PROVIDERS.md).
