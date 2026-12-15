# Harbor head-to-head

This comparison asks how often an agent leaves a working solution on disk within the task deadline. It uses the same model, provider and reasoning effort for all three agents. The [task list](tasks.txt) was fixed before starting the scored run. This is a subset of two suites and carries no official leaderboard ranking.

## Design

| Setting | Value |
|---|---|
| Bashcrab | `42cd3d4d9a1bd06eebafb22b4b6ad112ba7128bc`, release builds for x86-64 and ARM64 Linux musl, Bash only |
| Other agents | Pi 1.10.0 and mini-swe-agent 2.4.6 via Harbor's built-in adapters |
| Model | `deepseek/deepseek-v4.1-flash` through OpenRouter, pinned to `deepinfra/fp8`, no fallback, low reasoning effort |
| Terminal-Bench 2.1 | 26 tasks at `d49e28f1e4ddd13d289e85a5f312a66750951932` |
| DeepSWE v1.1 | 8 tasks at `0b9fabbb63b9104d678fe965e1632f2dd9eaa2ea` |
| Runner | Harbor 0.28.0, Docker Desktop on ARM64, 8 CPUs and 15.6 GiB available to Docker |
| Schedule | Three independent attempts per agent per task, 306 total, four concurrent trials, up to four tasks per job |

Each job includes all three agents. The agent timeouts come directly from the tasks. The Bashcrab adapter exports that deadline as `BASHCRAB_TIME_BUDGET_SECONDS` so the agent can plan around it. No extra time is added. Image builds and setup have separate timeouts. Harbor allows up to two retries for infrastructure problems and keeps agent and verifier timeouts as results. The agents retain their own prompts, tool sets, transports and context handling. The proxy enforces the same model settings for all requests.

The cohort comes from an existing local evaluation plan. It excludes four Terminal-Bench tasks involving biological assembly, password recovery or model extraction. Development runs and the separate [#108](https://github.com/aliirz/bashcrab/issues/108) smoke task are outside the score. The run uses a single build with no per-task overrides.

## Scoring

* **Solve rate** counts all attempts that earn a valid verifier reward of 1. A timeout can still earn credit if the agent saved a correct artifact. Three wins on a task count as three solves. A task is fully matched when all nine rewards are valid.
* **Scheduled rate** retains the full planned denominator and counts any missing or invalid attempts as zero. It exposes incomplete runs and infrastructure failures.
* **Any** and **all** count matched tasks solved at least once and every time, respectively. Each task win, tie or loss compares how many of the three attempts passed for each agent.
* The difference in percentage points averages the paired task differences. The 95% bootstrap interval resamples whole tasks with replacement 10,000 times (Python seed 0), keeping all attempts and agents together. The pooled result weights every task equally. These intervals describe uncertainty within the chosen tasks.
* Wall time includes setup and verification. The export also records the agent execution interval. Provider costs come from the proxy, including duplicate requests with reported usage. Agent trajectories can miss these charges.

## Recompute

Use Python 3 with the standard library to score the original Harbor output or replay a sanitized export. The script only reads the selected tasks in a run directory and rejects inconsistent task checksums or excess attempts.

```sh
python3 benchmarks/harbor/report.py "$RUN_DIR" --export trials.csv
python3 benchmarks/harbor/report.py trials.csv --detail
python3 benchmarks/harbor/test_report.py
```

`$RUN_DIR` contains `<suite>__cNNN/<trial>/result.json` from the local Harbor evaluation kit. The CSV contains just the suite, task, agent, binary reward, exception class and two timings in seconds. A blank reward indicates an invalid result. No credentials, prompts, model output or verifier logs are needed for replay.
