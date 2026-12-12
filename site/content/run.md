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

- **0**: submitted (also the fallback for an empty status).
- **1**: other failure.
- **2**: step or cost limit reached.
- **3**: repeated response-format errors.
- **4**: authentication error.
- **5**: time limit reached.
