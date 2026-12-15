+++
title = "Unattended runs"
weight = 3
description = "Use bashcrab run for plain output. Save a trajectory. Read exit codes."
+++

<p class="lede"><code>bashcrab run</code> is the non-interactive entry point. Output is plain lines.</p>

```sh
bashcrab run -t "Run the existing tests and report failures" \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -y --step-limit 12 --cost-limit 1 -o run.traj.json
```

{{ figure(src="/img/run-example.png", alt="Terminal output of bashcrab run with two steps, a submission line that says tests passed, and a Submitted summary with trajectory path.", caption="`bashcrab run -y` on a deterministic fixture.", width="985", height="680") }}

WARNING: `-y` runs commands without approval. Use a disposable checkout.

| Flag | Meaning |
|------|---------|
| `-t` | Task |
| `-m` | Model |
| `-c` | Config overlay |
| `-o` | Trajectory path |
| `-y` | Yolo (no approval) |
| `-l`, `--cost-limit` | Cost limit |
| `--step-limit` | Step limit |
| `--environment-class` | `local` or `docker` |

`bashcrab --help` lists the rest. Long output shows the first five and last five lines. In a terminal, a `full output:` path holds the rest. `NO_COLOR=1` turns off colour.

## Trajectories

`-o` writes a JSON trajectory with the format tag `mini-swe-agent-1.1`. The mini inspector reads it. The agent ends a run with `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`. `bashcrab-extra inspect` opens a saved file. A sample is in `tests/fixtures/sample.traj.json`.

WARNING: Trajectories can hold private paths, file contents, and command output.

## Exit codes

| Code | Meaning |
|------|---------|
| **0** | The agent loop ended: submitted, step or cost limit, repeated format errors, or time limit. |
| **1** | An uncaught error. |
| **130** | Ctrl+C at the interrupt prompt. |

A limit or an interrupt still saves the trajectory.
