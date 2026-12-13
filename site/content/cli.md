+++
title = "CLI"
weight = 7
description = "Flags for tasks, models, configs, limits, Ledger and unattended runs."
+++

<p class="lede">Common flags for interactive and unattended use. Run <code>bashcrab --help</code> for the full list.</p>

## Task and model

| Flag | Meaning |
|------|---------|
| `-t`, `--task` | Task / problem statement |
| `-m`, `--model` | Model id (for example `openrouter/anthropic/claude-sonnet-4.5`) |
| `--model-class` | Model class (`litellm`, `openrouter`, `litellm_textbased`, …) |
| `--environment-class` | `local` (default) or `docker` |
| `--image` | Container image when using Docker |

## Config and output

| Flag | Meaning |
|------|---------|
| `-c`, `--config` | YAML path, filename, or `key=value` overlay; repeats merge. An explicit `-c` replaces the implicit `mini.yaml` |
| `-o`, `--output` | Trajectory path (`.traj.json`) |
| `-l`, `--cost-limit` | Cost limit; `0` disables |
| `--step-limit` | Step limit (also settable via config) |
| `--base-url` | Custom API base for the matching provider credential |

## Interaction

| Flag | Meaning |
|------|---------|
| (default) | Plain scrollback; confirm each command |
| `-y`, `--yolo` | Run without confirmation |
| `--tui` | Ledger approval UI when stdin and stdout are terminals |
| `--no-tui` | Force plain output |
| `--exit-immediately` | Exit when the agent wants to finish instead of prompting |
| `--install-completion` / `--show-completion` | Shell completion helpers |

## Subcommand: `run`

```sh
bashcrab run -t "…" -m openrouter/anthropic/claude-sonnet-4.5 -y -o out.traj.json
```

`run` always prints plain output. It still asks before each command unless you pass `-y`. See [Unattended runs](@/run.md).

## Related tools

`bashcrab-extra` covers config setup, trajectory inspection and related helpers (`bashcrab-extra --help`). Slash commands inside a session (`/model`, `/h`, `/y`, …) are documented on the [Ledger](@/ledger.md) page.
