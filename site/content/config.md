+++
title = "Config"
weight = 4
description = "Layer YAML settings for the agent, model and shell, including Docker."
+++

<p class="lede">With no <code>-c</code>, the CLI uses <code>mini.yaml</code> by default. An explicit config replaces that implicit choice.</p>

Start with `-c mini.yaml` when you only want to change a few settings.

## Add an override

Save this as `local.yaml`:

```yaml
agent:
  step_limit: 12
  cost_limit: 1.0
environment:
  timeout: 30
```

Then pass each file in order:

```sh
bashcrab -c mini.yaml -c local.yaml \
  -m openrouter/anthropic/claude-sonnet-4.5 -t "Find the test entry point"
```

Later values override earlier ones. For one setting, you can pass `-c mini.yaml -c agent.step_limit=12` instead of writing a file.

## What goes where

`agent` holds prompts, limits and the interaction mode. `model` holds the model name, class and provider settings. `environment` controls command execution, including the timeout.

For fenced shell commands instead of native tool calls, pass both the config and the class: `-c mini_textbased.yaml --model-class litellm_textbased`. The file alone changes the prompts and leaves the model class on tool calls.

A custom `base_url` sends the matching provider credential to that URL. Point it at a trusted endpoint, and use a gateway key rather than a production key.

The default model class is `litellm`, which routes by the model-name prefix. Set `model_class` to `openrouter` to use the native OpenRouter client instead. An unknown value fails with the list of accepted classes.

## Docker

bashcrab can run commands in Docker instead of on the host. Set the environment class and image:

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

Local Git worktree diffs apply to local commands only; container and remote commands get no diff in the Ledger.

## Global settings

Run `bashcrab` in a terminal without a configured model to search OpenRouter's live model list. Press Enter to save the highlighted model globally. Bashcrab uses your existing OpenRouter key or asks for it with input hidden. Type `/model` to choose a new default during a session; use `-m` for a one-run override.

Keys and the default model live in a global `.env` file, not in your checkout. `bashcrab-extra config path` prints the file, and `config edit` opens it in `$EDITOR`. A value in your shell environment overrides the file.

Rust callers can supply their own defaults and validation by implementing the runtime config provider trait. See [`docs/CONFIG_PROVIDERS.md`](https://github.com/aliirz/bashcrab/blob/main/docs/CONFIG_PROVIDERS.md) on `main`.
