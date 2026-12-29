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
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

A Rust coding agent inspired by [mini-swe-agent](https://mini-swe-agent.com/latest/). Use one inline terminal editor with ordinary scrollback. For the status of compatibility with mini v2.4.6, see [`PORT_MAP.md`](PORT_MAP.md).

The model’s only tool is **bash**. By default the model requests commands through tool calls; text-based model classes use fenced commands instead. Each command runs in an independent subprocess, and its output goes back into the conversation.

## Install

Install the beta on macOS or Linux with Homebrew or Cargo. Both commands build all three binaries from source.

```sh
brew tap aliirz/bashcrab
# On Homebrew versions that require trust for third-party formulas
brew trust --formula aliirz/bashcrab/bashcrab
brew install aliirz/bashcrab/bashcrab
```

```sh
cargo install bashcrab --locked --version '=0.0.1-beta.2'
```

To build a local checkout, run `cargo install --locked --path .`.

Requires Rust **1.89 or newer** (MSRV in `Cargo.toml`). System packages older than 1.89 (for example Ubuntu's 1.85) will fail to build — install via [rustup](https://rustup.rs/).

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | Normal agent-flow exit: `Submitted`, `LimitsExceeded`, `TimeExceeded`, or `RepeatedFormatError` |
| 1 | Uncaught exception; the trajectory is saved before the error propagates |
| 130 | Ctrl+C escapes the interrupt prompt; saves without an exit message |

Exit status names in trajectories preserve the exception class name.

## Connect providers (beta 2)

Run `bashcrab auth login` to choose a provider, or name it directly.

```sh
bashcrab auth login chatgpt
bashcrab auth login openrouter
bashcrab auth login openai
bashcrab auth status
```

Each connection is independent. Open `/model` to start on the active model. Type to filter by name or ID, use **↑/↓** to browse, or press **Tab** to switch providers.

On models with adjustable reasoning, use **←/→** to change effort. **Enter** saves the choice for that provider and model. **Auto** clears the saved effort and leaves the choice to the provider unless your config sets it. **Esc** discards changes.

Switching during a task shares the conversation and command history with the provider you choose.

| Connection | Model prefix | Authorization |
|---|---|---|
| ChatGPT plan | `chatgpt/` | Browser consent for an eligible workspace. Uses plan allowance or credits. |
| OpenRouter | `openrouter/` | `OPENROUTER_API_KEY` |
| OpenAI API | `openai/` | `OPENAI_API_KEY` with separate API billing |

ChatGPT uses [Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source). Bashcrab keeps its own Bash approvals and conversation history. It never imports credentials from Codex. It stores one ChatGPT connection in a private file under the OS configuration directory. Shell commands run as your user, so review commands that access credentials. Plan runs have no default step limit. Use `--step-limit` to set one. Dollar caps are unsupported for plan usage.

Use `bashcrab auth logout chatgpt` to disconnect that session. For an API provider, logout removes its local key. Exported shell variables still apply.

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

For an OpenAI-compatible Chat Completions gateway with a custom base URL,
setting `-c model.model_kwargs.reasoning_effort=low` also enables streaming.
This helps long reasoning turns stay connected through idle timeouts. Bashcrab
assembles the reply before running any command. If a gateway rejects streaming,
Bashcrab uses JSON on the next available retry. Set
`-c model.model_kwargs.stream=false` to use JSON from the first request.

Streaming requests default to 60 seconds between reads and five minutes
in total. Use `-c model.timeout_secs=120` for an explicit two-minute request
limit. The [task deadline](docs/COMMAND_TIMEOUTS.md) still applies during
model calls and retries.

## Modes

| Input | Behavior |
|---|---|
| Default | Inline editor and scrollback; confirm each command |
| `-y` / `--yolo` | Skip ordinary approval; destructive commands still require typed `y` |
| `a` (empty editor) | Run and switch to yolo |
| `e` (empty editor) | Edit a single command before running |

Assistant replies appear in ordinary scrollback. The final answer returns to the same editor; follow-ups keep the conversation. `run`, pipes and explicit benchmark configurations keep plain line output.

Local interactive runs show command progress and a unified diff of small text-file edits in the current Git worktree. The diff compares files immediately before and after the approved command, not against `HEAD`, so prior local edits do not appear as new changes. Bashcrab skips incomplete snapshots, symlinks, binary files and sensitive paths; it does not inspect the host repo for container or remote commands.

Interactive output summarizes known commands. Ctrl+O opens a searchable viewer. Body text uses the terminal default foreground so light and dark themes stay readable. Piped runs do not write a separate screen-output file. Set `NO_COLOR=1` to disable colour.

## Config

YAML configs follow mini-swe-agent’s layout (`agent` / `model` / `environment`). The CLI loads `mini.yaml` by default. To parse fenced commands, pass both `-c mini_textbased.yaml` and `--model-class litellm_textbased`. The file alone changes the prompts, not the model class.

```bash
bashcrab -c config/default.yaml -c my-overrides.yaml -m openai/gpt-4o
```

Useful keys:

```yaml
agent:
  step_limit: 0          # default; 0 = unlimited
  cost_limit: 0.0        # default; 0 = unlimited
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

### Limits

Bashcrab sets no step limit and no cost limit by default. A run continues until the task ends or you stop it. To set a limit, use `--step-limit` or `--cost-limit`, or set `agent.step_limit` or `agent.cost_limit` in a config file. Set a limit to `0` to disable it.

When a run in a terminal reaches a limit, bashcrab asks for a new limit and continues. Without a terminal, the run stops with `LimitsExceeded`. The configs in `config/benchmarks/` keep their own limits.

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
  B --> C[Query selected model]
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
| `terminal_input` | Inline editor and queued steering; the core talks via `UiSink` |
| `config` | YAML + minijinja templates |
| `trajectory` | mini-compatible `.traj.json` |
| `batch` | Extension-point docs for SWE-bench-style runners |

One step: `query` → parse fence → `confirm_command` → `env.execute` → observation message → append → repeat.

## Interactive terminal

Enter sends a message. Shift+Enter, Alt+Enter, Ctrl+J or a trailing backslash followed by Enter inserts a newline; pasted multiline text stays in the draft. Arrow keys navigate history and Ctrl+R searches it. Ctrl+C clears a draft, or exits when empty; Ctrl+D exits an empty editor.

Commands appear in scrollback before approval. Enter runs, a reply rejects, `a` runs and enables yolo, and `e` edits one command (single keypress from an empty editor). Once a draft contains text, `a` and `e` are ordinary characters; Enter submits the rejection. Destructive commands require typed `y` then Enter, including in yolo; an edited destructive command is checked again. `--tui` and `--no-tui` are hidden compatibility no-ops.

While a request or command runs, Enter queues steering for the next model call. Alt+Up recalls the last queued message. Esc/Ctrl+C interrupts and restores pending input. `!command` runs bash and includes its output in the conversation; `!!command` keeps both the command and its output out of model context. These commands do not make model calls. `/model`, `/yolo`, `/confirm` and `/quit` remain available.

Ctrl+F queues a follow-up after the current answer. Use `@` to complete paths, Ctrl+G to edit a draft externally and `/` to browse local commands. Ctrl+O opens the latest output. Search with `/` and close with Esc. Try `/review` for captured edits and checks, `/commands` for recent Bash calls, and `/theme` for palettes. Benchmark configs, pipes and `run` retain their line interface.

Interactive conversations save local question and answer text for `/resume`. Set `BASHCRAB_NO_SESSIONS=1` to disable this archive. See the [interactive guide](docs/INTERACTIVE.md) and [session storage and navigation](docs/SESSIONS.md).

## Comparison with mini-swe-agent

bashcrab is a line-by-line behavioural **port** of mini (see `PORT_MAP.md`). The table below is the UI/runtime delta only.

| | mini-swe-agent | bashcrab |
|---|---|---|
| Language | Python | Rust |
| Default action style (v2 `mini`) | Native tool calls | Native tool calls (default `litellm`); text fences via `litellm_textbased` / `openrouter_textbased` |
| Model routing | litellm / OpenRouter / Portkey | **Default `litellm`** via liter-llm 3.0.4; `openrouter/<model>` uses its OpenRouter route; `--model-class openrouter` selects the native client |
| Interactive UI | Rich REPL | Inline editor and plain scrollback |
| Default cost limit | $3 | None. Set one with `--cost-limit` |
| Envs | local, docker, singularity, bwrap, … | local + docker (more can plug into `Environment`) |
| Batch / SWE-bench | `mini-extra swebench` | Extension point documented; not blocking core |
| Trajectories | `mini-swe-agent-1.1` | Same format tag for inspector compatibility |

We stay faithful to mini’s core bet: **bash only, linear history, independent subprocesses, completion sentinel, templated prompts, cost/step limits**. Default action mode matches mini v2 (`litellm` tool-calling via liter-llm); keep `*_textbased` for fence-only workflows. The default OpenRouter route and the explicit native client both replay the provider’s opaque `reasoning_details` on subsequent tool turns.

## License

MITNC-1.0. See [`LICENSE`](LICENSE). Built with respect for [mini-swe-agent](https://github.com/SWE-agent/mini-swe-agent) (Princeton / Stanford SWE-agent team). Logo assets in `assets/`.

Custom configuration classes: see [runtime config providers](docs/CONFIG_PROVIDERS.md).

The default trajectory is `last_run.traj.json` in the Bashcrab global config directory (`-o` overrides it). A `full output:` link points to an exact private text copy of that command's output, retained for seven days; it never points into trajectory JSON.

Interactive sessions automatically load one instruction file per directory: `AGENTS.override.md`, `AGENTS.md`, `AGENTS.MD`, `CLAUDE.md`, then `CLAUDE.MD` in that order of preference, starting with the Bashcrab global config directory and then ancestors from root to the working directory. Canonical paths are deduplicated, each file is limited to 64 KiB, and the screen lists paths only; `run`, pipes and explicit `-c` benchmark/config files do not auto-load instructions.
