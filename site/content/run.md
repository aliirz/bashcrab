+++
title = "Run"
weight = 3
description = "Use plain output, save a trajectory, and read exit codes."
+++
Use `bashcrab run` to skip the Ledger. Plain output and unattended execution are separate choices: `run` still defaults to confirm mode. `--no-tui` also selects plain output for an interactive task.

## An unattended run

Set up a model first. Run this in a disposable checkout: `-y` lets the agent execute commands without asking you.

```sh
bashcrab run -t "Run the existing tests and report failures" \
  --model-class openrouter -m openai/gpt-4o \
  -y --step-limit 12 --cost-limit 1 -o run.traj.json
```

`-o` sets the path for the JSON trajectory. Its `mini-swe-agent-1.1` format lets you inspect the messages after the process exits. Check it for private paths, file contents and command output before sharing it.

## Exit codes

- **0**: the run ended through the agent loop: submitted, step or cost limit reached, repeated response-format errors, or time limit reached.
- **1**: an uncaught error ended the process, including an interruption you end with a second Ctrl+C.

A limit or an interruption still leaves a saved trajectory, so you can read where the run stopped.
