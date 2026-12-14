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

A Rust coding agent inspired by [mini-swe-agent](https://mini-swe-agent.com/latest/). Use plain terminal scrollback or opt into the Ledger command approval cards with `--tui`. For the status of compatibility with mini v2.4.6, see [`PORT_MAP.md`](PORT_MAP.md).

The model’s only tool is **bash**. By default the model requests commands through tool calls; text-based model classes use fenced commands instead. Each command runs in an independent subprocess, and its output goes back into the conversation.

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
# From the repository you want to work in:
bashcrab
```

If no model is configured, Bashcrab fetches OpenRouter's [live model list](https://openrouter.ai/api/v1/models). Type a model name or ID to filter, use the arrow keys, and press Enter to choose. If you haven't set `OPENROUTER_API_KEY`, Bashcrab asks for it without echoing it. Your choice is saved in your global Bashcrab config, not in the repository. The next launch uses that model without opening the picker or fetching the list.

Terminal sessions use a short coding-assistant prompt. A plain-text answer returns to input; follow-ups keep the same conversation. `run`, piped invocations and explicit `-c` configurations keep their existing templates and explicit-submit behavior.

To change the default, enter `/model` at the task, command approval, or finish prompt. Picking a model is not approval to run a command; your conversation continues. Press Esc to cancel without changing models. To override the default for just one launch:

```bash
bashcrab -m openrouter/openai/gpt-4o -t "Explain how to run the tests"
```

Non-interactive / CI:

```bash
# `run` uses plain output; -y skips per-command confirmation.
bashcrab run -t "Fix the failing test" -m openrouter/openai/gpt-4o -y -o out.traj.json
```

Any OpenAI-compatible endpoint works:

```bash
# For a local server that doesn't require authentication, use a placeholder, not a real key.
OPENAI_API_KEY=local-only bashcrab --base-url http://127.0.0.1:8000/v1 \
  -m openai/local-model -c mini.yaml -c model.cost_tracking=ignore_errors -t "…" --no-tui -y
```

**Only use trusted endpoints and config files.** With `openai/…` or `anthropic/…` and a custom API base, the model client sends the matching provider credential to that URL. Use a gateway-specific key for a proxy rather than reusing a production key.

## Modes

| Flag / key | Behavior |
|---|---|
| (default) | Plain output in terminal scrollback; confirm each command |
| `-y` / `--yolo` | Run without confirmation |
| `--tui` | Opt into Ledger command approval cards when stdin and stdout are terminals |
| `--no-tui` | Explicit plain output (retained for compatibility; also used by `run`) |
| TUI `Tab`, then `m` or `e` | From an empty approval field, enter shortcut mode to cycle the mode or edit the command |
| TUI `Shift-Y` in shortcut mode | Run a non-destructive command and switch to YOLO |

Assistant replies appear as they arrive in ordinary scrollback, before command approval
and the finish prompt, and remain visible after pressing Enter to finish. An empty
final submission does not hide earlier replies. `--tui` falls back to plain output
for piped input or output; `run` always uses plain output.

Local interactive runs show command progress and a unified diff of small text-file edits in the current Git worktree. The diff compares files immediately before and after the approved command, not against `HEAD`, so prior local edits do not appear as new changes. Bashcrab skips incomplete snapshots, symlinks, binary files and sensitive paths; it does not inspect the host repo for container or remote commands.

Long command output shows the first and last five lines. In an interactive terminal, follow the `full output:` path for the rest. Piped runs do not write a separate output file. If the output wasn't already in the saved trajectory, Bashcrab writes a private `bashcrab-output-*` file in the system temp directory; you can remove it after inspection. Set `NO_COLOR=1` to disable colour in plain output.

## Config

YAML configs follow mini-swe-agent’s layout (`agent` / `model` / `environment`). The CLI loads `mini.yaml` by default. To parse fenced commands, pass both `-c mini_textbased.yaml` and `--model-class litellm_textbased`. The file alone changes the prompts, not the model class.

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
  model_name: openrouter/openai/gpt-4o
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

- Past steps collapse to a one-line thought, `$ command`, exit badge (`✓` / `✗ code` / `⏱`), duration; output folds to the same first and last five lines as Plain (`o` toggles). Expanded output is bounded with an explicit omitted-line marker; `j`/`k` follows the selected step and `PgUp`/`PgDn` scrolls its output. Local worktree diff rows are red/green, with changed words shown in reverse video.
- A single command that fits appears first in the pinned card, above the thought and risk indicator. Batches and oversized commands use a plain approval prompt so you can inspect every line in scrollback. Approval is text-entry first: `Enter` on empty input runs; any typed text rejects verbatim on `Enter` (so words beginning `e`, `y`, `m`, `r`, or `i` never trigger actions).
- `Tab` on an empty field explicitly opts into shortcut mode (the card shows a visible hint): bare `Enter` run (non-destructive only), `e` edit, `r` reject, `i` instruct, `m` cycle mode, `Shift-Y` run + YOLO. Press `Tab`/`Esc` to return to text entry.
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

The default trajectory is `last_run.traj.json` in the Bashcrab global config directory (`-o` overrides it). A `full output:` link points to an exact private text copy of that command's output, retained for seven days; it never points into trajectory JSON.
