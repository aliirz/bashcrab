+++
title = "Unattended runs"
weight = 3
description = "Use bashcrab run for plain output. Save a trajectory. Read exit codes."
+++

<p class="lede"><code>bashcrab run</code> is the non-interactive entry point. It always prints plain output.</p>

Omit `--tui` on an interactive task to get plain output by default. Plain output and unattended execution are separate. Pass `-y` to skip approval. Without `-y`, the agent asks before each command. Assistant replies show in scrollback before each approval. They stay after you finish.

{{ figure(src="/img/run-example.png", alt="Terminal output of bashcrab run with two steps, a submission line that says tests passed, and a Submitted summary with trajectory path.", caption="Unattended plain output from a deterministic fixture (`bashcrab run -y`).", width="985", height="680") }}

## An unattended run

WARNING: `-y` lets the agent run commands without approval. Use a disposable checkout.

1. Set up a model.
2. Run the command below in a disposable checkout.

```sh
bashcrab run -t "Run the existing tests and report failures" \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -y --step-limit 12 --cost-limit 1 -o run.traj.json
```

Common flags:

| Flag | Meaning |
|------|---------|
| `-t` | Task |
| `-m` | Model |
| `-c` | Config overlay |
| `-o` | Trajectory path |
| `-y` | Yolo (no approval) |
| `--tui` / `--no-tui` | Ledger or plain output |
| `-l` / `--cost-limit` | Cost limit |
| `--step-limit` | Step limit |
| `--environment-class` | `local` or `docker` |

Run `bashcrab --help` for the full list.

Long output prints the first five lines and the last five lines. In a terminal, the run names a `full output:` path for the rest. Piped runs do not write that file. The file is a private `bashcrab-output-*` file in the system temp directory. Remove it after you read it. Set `NO_COLOR=1` to turn off colour.

## Trajectories

`-o` sets the path for the JSON trajectory. The format tag is `mini-swe-agent-1.1`. The mini inspector can read that format.

WARNING: Check the file for private paths, file contents, and command output before you share it.

Fixture excerpt from this repository (`tests/fixtures/sample.traj.json`):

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

The completion sentinel is `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`. Inspect a saved file with `bashcrab-extra inspect`.

## Exit codes

| Code | Meaning |
|------|---------|
| **0** | The run ended in the agent loop: submitted, step or cost limit, repeated format errors, or time limit. |
| **1** | An uncaught error ended the process. |
| **130** | Ctrl+C left the interrupt prompt. The trajectory is saved without an exit message. |

A limit or an interrupt still saves a trajectory. Read the file to see where the run stopped.
