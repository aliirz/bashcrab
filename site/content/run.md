+++
title = "Run"
weight = 3
description = "Use plain output, save a trajectory, and read exit codes."
+++
Plain output is the default, so a normal task already skips the Ledger. Plain output and unattended execution are separate choices: the agent still asks before each command unless you pass `-y`. `bashcrab run` is the non-interactive entry point and always prints plain output. Assistant replies appear in scrollback before each approval and stay there after you finish.

## An unattended run

Set up a model first. Run this in a disposable checkout: `-y` lets the agent execute commands without asking you.

```sh
bashcrab run -t "Run the existing tests and report failures" \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -y --step-limit 12 --cost-limit 1 -o run.traj.json
```

Long output shows its last five lines on success or its last fifteen on failure or timeout. The omission count appears above the tail. A shortened unified diff still shows the relevant file and hunk. In a terminal, the run names a `full output:` path for the rest; piped runs write no separate file. That file is a private `bashcrab-output-*` file in the system temp directory, so remove it once you have read it. Set `NO_COLOR=1` to turn off colour.

`-o` sets the path for the JSON trajectory. Its `mini-swe-agent-1.1` format lets you inspect the messages after the process exits. Check it for private paths, file contents and command output before sharing it.

## Exit codes

- **0**: the run ended through the agent loop: submitted, step or cost limit reached, repeated response-format errors, or time limit reached.
- **1**: an uncaught error ended the process.
- **130**: Ctrl+C escaped the interrupt prompt. The trajectory is saved without an exit message.

A limit or an interruption still leaves a saved trajectory, so you can read where the run stopped.
