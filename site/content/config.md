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
  --model-class openrouter -m openai/gpt-4o -t "Find the test entry point"
```

Later values override earlier ones. For one setting, you can pass `-c mini.yaml -c agent.step_limit=12` instead of writing a file.

## What goes where

`agent` holds prompts, limits and the interaction mode. `model` holds the model name, class and provider settings. `environment` controls command execution, including the timeout. Use `mini_textbased.yaml` instead of `mini.yaml` for fenced shell commands rather than native tool calls.
