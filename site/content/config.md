+++
title = "Config"
weight = 4
description = "Layer YAML settings for the agent, model, and shell. Includes Docker."
+++

<p class="lede">Without <code>-c</code>, bashcrab uses <code>mini.yaml</code>. Any <code>-c</code> replaces it.</p>

## Overrides

```yaml
# local.yaml
agent:
  step_limit: 12
  cost_limit: 1.0
environment:
  timeout: 30
```

```sh
bashcrab -c mini.yaml -c local.yaml -t "Find the test entry point"
bashcrab -c mini.yaml -c agent.step_limit=12 -t "..."
```

Later values win.

| Section | Contents |
|---------|----------|
| `agent` | Prompts, limits, interaction mode |
| `model` | Model name, class, provider settings |
| `environment` | Command execution, timeout |

## Model class

The default class is `litellm`. It routes by the model-name prefix. Set `model_class` to `openrouter` for the native OpenRouter client.

For fenced shell commands instead of tool calls:

```sh
bashcrab -c mini_textbased.yaml --model-class litellm_textbased
```

WARNING: A custom `base_url` gets the matching provider key. Use a trusted endpoint.

## Docker

```sh
bashcrab --environment-class docker --image python:3.12-slim -t "Run the tests"
```

```yaml
environment:
  environment_class: docker
  image: python:3.12-slim
```

Git worktree diffs apply to local commands only.

## Global settings

Keys and the default model live in a global `.env` file, outside your checkout. `bashcrab-extra config path` prints it. `config edit` opens it in `$EDITOR`. The shell environment overrides the file. `/model` changes the default. `-m` overrides it for one run.

The default trajectory is `last_run.traj.json` in the global config directory. `-o` overrides it. A `full output:` link points to a private copy of the command output. It is kept for seven days.

Rust callers can add defaults and validation with the config provider trait. See [`docs/CONFIG_PROVIDERS.md`](https://github.com/aliirz/bashcrab/blob/main/docs/CONFIG_PROVIDERS.md).

## Project instructions

bashcrab loads `AGENTS.md` or `CLAUDE.md` and shows a `context:` line for each file.

{{ video(name="agents-md", width=1200, height=654, alt="tinyslug has an AGENTS.md file. After the first message, bashcrab shows the line: context: /home/demo/tinyslug/AGENTS.md. The task is to add a keep_underscores option. The agent changes slug.py and runs pytest -q. It does not edit tests/, and at the end it asks before it adds tests.", caption="AGENTS.md says: Run tests with pytest -q. Never edit files under tests/ without asking. The middle of this clip plays at 2.5× speed.") }}

Interactive sessions load one file per directory. Order: `AGENTS.override.md`, `AGENTS.md`, `AGENTS.MD`, `CLAUDE.md`, `CLAUDE.MD`. Sources: the global config directory, then each directory from the root to the working directory. Each file is limited to 64 KiB. `run`, pipes, and explicit `-c` files do not load instructions.
