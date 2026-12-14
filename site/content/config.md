+++
title = "Config"
weight = 4
description = "Layer YAML settings for the agent, model, and shell. Includes Docker."
+++

<p class="lede">With no <code>-c</code>, the CLI uses <code>mini.yaml</code> by default. An explicit <code>-c</code> replaces that default.</p>

Start with `-c mini.yaml` when you change only a few settings.

## Add an override

1. Save this file as `local.yaml`.

```yaml
agent:
  step_limit: 12
  cost_limit: 1.0
environment:
  timeout: 30
```

2. Pass each file in order.

```sh
bashcrab -c mini.yaml -c local.yaml \
  -m openrouter/anthropic/claude-sonnet-4.5 -t "Find the test entry point"
```

Later values override earlier values. For one setting, pass `-c mini.yaml -c agent.step_limit=12` instead of a file.

## What goes where

| Section | Contents |
|---------|----------|
| `agent` | Prompts, limits, and interaction mode |
| `model` | Model name, class, and provider settings |
| `environment` | Command execution, including timeout |

For fenced shell commands instead of native tool calls, pass the config and the class together.

```sh
bashcrab -c mini_textbased.yaml --model-class litellm_textbased
```

The file alone changes the prompts. The model class stays on tool calls.

WARNING: A custom `base_url` sends the matching provider credential to that URL. Point it at a trusted endpoint. Use a gateway key. Do not reuse a production key.

The default model class is `litellm`. It routes by the model-name prefix. Set `model_class` to `openrouter` for the native OpenRouter client. An unknown value fails and lists the accepted classes.

## Docker

bashcrab can run commands in Docker instead of on the host.

1. Set the environment class to `docker`.
2. Set the image.

```sh
bashcrab --environment-class docker --image python:3.12-slim \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Install the package and run the tests"
```

Or in YAML:

```yaml
environment:
  environment_class: docker
  image: python:3.12-slim
```

Local Git worktree diffs apply to local commands only. Container and remote commands get no diff in the terminal.

## Global settings

1. Run `bashcrab` in a terminal with no configured model.
2. Search the OpenRouter live model list.
3. Press Enter to save the highlighted model globally.

bashcrab uses your existing OpenRouter key, or asks for it with hidden input. Type `/model` to choose a new default in a session. Use `-m` for a one-run override.

Keys and the default model live in a global `.env` file. They do not live in your checkout. `bashcrab-extra config path` prints the file. `config edit` opens it in `$EDITOR`. A value in the shell environment overrides the file.

Rust callers can supply defaults and validation with the runtime config provider trait. See [`docs/CONFIG_PROVIDERS.md`](https://github.com/aliirz/bashcrab/blob/main/docs/CONFIG_PROVIDERS.md) on `main`.

The default trajectory is `last_run.traj.json` in the Bashcrab global config directory (`-o` overrides it). A `full output:` link points to an exact private text copy of that command's output, retained for seven days; it never points into trajectory JSON.

## Project instructions

Put rules for the agent in `AGENTS.md` or `CLAUDE.md`. After your first message, bashcrab shows each file that it loaded on a `context:` line. The agent then follows the rules without a reminder in the task.

{{ video(name="agents-md", width=1200, height=654, alt="tinyslug has an AGENTS.md file. After the first message, bashcrab shows the line: context: /home/demo/tinyslug/AGENTS.md. The task is to add a keep_underscores option. The agent changes slug.py and runs pytest -q. It does not edit tests/, and at the end it asks before it adds tests.", caption="AGENTS.md says: Run tests with pytest -q. Never edit files under tests/ without asking. The middle of this clip plays at 2.5× speed.") }}

Interactive sessions automatically load one instruction file per directory: `AGENTS.override.md`, `AGENTS.md`, `AGENTS.MD`, `CLAUDE.md`, then `CLAUDE.MD` in that order of preference, starting with the Bashcrab global config directory and then ancestors from root to the working directory. Canonical paths are deduplicated, each file is limited to 64 KiB, and the screen lists paths only; `run`, pipes and explicit `-c` benchmark/config files do not auto-load instructions.
