+++
title = "Trajectories"
weight = 8
description = "Saved mini-swe-agent-1.1 JSON trajectories and a short real excerpt."
+++

<p class="lede">Every finished run can write a <code>.traj.json</code> file. The format tag is <code>mini-swe-agent-1.1</code>.</p>

That tag keeps the file readable by mini’s inspector tooling. Check a trajectory for private paths, file contents and command output before you share it.

## Save a trajectory

```sh
bashcrab run -t "Summarize the README" \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -y -o run.traj.json
```

Interactive sessions also write a trajectory (default under your global bashcrab config directory, or the path from `-o`).

## Short excerpt

From the repository fixture `tests/fixtures/sample.traj.json`:

```json
{
  "info": {
    "model_stats": { "instance_cost": 0.01, "api_calls": 2 },
    "exit_status": "Submitted",
    "submission": "ok"
  },
  "messages": [
    { "role": "system", "content": "You are a helpful assistant." },
    { "role": "user", "content": "List files." },
    {
      "role": "assistant",
      "content": "THOUGHT: list\n\n```mswea_bash_command\nls -la\n```"
    },
    { "role": "user", "content": "file.txt\n" },
    {
      "role": "assistant",
      "content": "THOUGHT: done\n\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho ok\n```"
    }
  ],
  "trajectory_format": "mini-swe-agent-1.1"
}
```

`info` carries cost, exit status and submission text. `messages` is the linear chat history, including observations returned as user messages. The completion sentinel is `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`.

Inspect a saved file with `bashcrab-extra inspect` when you want a terminal view of the same data.
