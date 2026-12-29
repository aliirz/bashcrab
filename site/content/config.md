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

## Limits

bashcrab sets no step limit and no cost limit by default. A run continues until the task ends or you stop it.

- Use `--step-limit` or `agent.step_limit` to limit the number of model calls.
- Use `--cost-limit` or `agent.cost_limit` to limit the cost in dollars.
- Set a limit to `0` to disable it.

When a run in a terminal reaches a limit, bashcrab asks for a new limit and continues. Without a terminal, the run stops with `LimitsExceeded`.

## ChatGPT plan (beta 2)

The `chatgpt/` prefix uses the plan you authorized in your browser. Bashcrab sends requests directly to OpenAI. Custom gateways and API keys cannot override this route. Plan runs have no default step limit. Use `--step-limit` to set one. Dollar limits do not apply to plan turns. Trajectories mark the model with `billing = chatgpt_plan`. The numeric cost total includes only metered API calls.

The OAuth connection lives in an owner-only file under the OS configuration directory, separate from the global `.env`. Review commands before running them because a shell running as your user can read private files.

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

API keys and the default model live in a global `.env` file, outside your checkout. `bashcrab-extra config path` prints it. `config edit` opens it in `$EDITOR`. The shell environment overrides the file. `/model` changes the default. `-m` overrides it for one run.

The default trajectory is `last_run.traj.json` in the global config directory. `-o` overrides it. A `full output:` link points to a private copy of the command output. It is kept for seven days.

Rust callers can add defaults and validation with the config provider trait. See [`docs/CONFIG_PROVIDERS.md`](https://github.com/aliirz/bashcrab/blob/main/docs/CONFIG_PROVIDERS.md).

## Project instructions

bashcrab loads `AGENTS.md` or `CLAUDE.md` and shows a `context:` line for each file.

{{ video(name="agents-md", width=1200, height=654, alt="tinyslug has an AGENTS.md file. After the first message, bashcrab shows the line: context: /home/demo/tinyslug/AGENTS.md. The task is to add a keep_underscores option. The agent changes slug.py and runs pytest -q. It does not edit tests/, and at the end it asks before it adds tests.", caption="AGENTS.md says: Run tests with pytest -q. Never edit files under tests/ without asking. The middle of this clip plays at 2.5× speed.") }}

Interactive sessions load one file per directory. Order: `AGENTS.override.md`, `AGENTS.md`, `AGENTS.MD`, `CLAUDE.md`, `CLAUDE.MD`. Sources: the global config directory, then each directory from the root to the working directory. Each file is limited to 64 KiB. `run`, pipes, and explicit `-c` files do not load instructions.
