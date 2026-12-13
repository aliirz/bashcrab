+++
title = "Unattended runs"
weight = 3
description = "Use bashcrab run for plain output, save a trajectory, and read exit codes."
+++

<p class="lede"><code>bashcrab run</code> is the non-interactive entry point and always prints plain output.</p>

Plain output is also the default for an interactive task when you omit `--tui`. Plain output and unattended execution are separate choices: the agent still asks before each command unless you pass `-y`. Assistant replies appear in scrollback before each approval and stay there after you finish.

{{ figure(src="/img/run-example.png", alt="Terminal output of bashcrab run with two steps, a submission line that says tests passed, and a Submitted summary with trajectory path.", caption="Unattended plain output from a deterministic fixture (`bashcrab run -y`).", width="985", height="680") }}

## An unattended run

Set up a model first. Run this in a disposable checkout: `-y` lets the agent execute commands without asking you.

```sh
bashcrab run -t "Run the existing tests and report failures" \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -y --step-limit 12 --cost-limit 1 -o run.traj.json
```

Useful flags: `-t` task, `-m` model, `-c` config overlay, `-o` trajectory path, `-y` yolo, `--tui` / `--no-tui`, `-l` / `--cost-limit`, `--step-limit`, `--environment-class` (`local` or `docker`). Run `bashcrab --help` for the rest.

Long output prints its first and last five lines. In a terminal, the run names a `full output:` path for the rest; piped runs write no separate file. That file is a private `bashcrab-output-*` file in the system temp directory, so remove it once you have read it. Set `NO_COLOR=1` to turn off colour.

## Trajectories

`-o` sets the path for the JSON trajectory. The format tag is `mini-swe-agent-1.1`, so mini’s inspector can read it. Check the file for private paths, file contents and command output before sharing it.

A short fixture excerpt from this repository (`tests/fixtures/sample.traj.json`):

```json
{
  "info": {
    "model_stats": { "instance_cost": 0.01, "api_calls": 2 },
    "exit_status": "Submitted",
    "submission": "ok"
  },
  "messages": [
    { "role": "user", "content": "List files." },
    {
      "role": "assistant",
      "content": "```mswea_bash_command\nls -la\n```"
    }
  ],
  "trajectory_format": "mini-swe-agent-1.1"
}
```

The completion sentinel is `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`. Inspect a saved file with `bashcrab-extra inspect` when you want a terminal view.

## Exit codes

- **0**: the run ended through the agent loop: submitted, step or cost limit reached, repeated response-format errors, or time limit reached.
- **1**: an uncaught error ended the process.
- **130**: Ctrl+C escaped the interrupt prompt. The trajectory is saved without an exit message.

A limit or an interruption still leaves a saved trajectory, so you can read where the run stopped.
