+++
title = "Config"
weight = 4
description = "Layer YAML settings for the agent, model and shell."
+++
With no `-c`, the CLI uses `mini.yaml` by default. Giving it an explicit config replaces that implicit choice. Start with `-c mini.yaml` when you only want to change a few settings.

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

## Global settings

Run `bashcrab` in a terminal without a configured model to search OpenRouter's live model list. Press Enter to save the highlighted model globally. Bashcrab uses your existing OpenRouter key or asks for it with input hidden. Type `/model` to choose a new default during a session; use `-m` for a one-run override.

Keys and the default model live in a global `.env` file, not in your checkout. `bashcrab-extra config path` prints the file, and `config edit` opens it in `$EDITOR`. A value in your shell environment overrides the file.

Rust callers can supply their own defaults and validation by implementing the runtime config provider trait. [`docs/CONFIG_PROVIDERS.md`](https://github.com/aliirz/bashcrab/blob/60abd26f/docs/CONFIG_PROVIDERS.md) covers that path.
