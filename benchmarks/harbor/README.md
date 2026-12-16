# Harbor head-to-head

This comparison asks how often an agent leaves a working solution on disk within the task deadline. It uses the same model, provider and reasoning effort for all three agents. The [task list](tasks.txt) was fixed before starting the scored run. This is a subset of two suites and carries no official leaderboard ranking.

## Interim results

The run paused on 16 December 2026 with [217 completed trials](trials.csv) out of 306 planned. All three agents finished three attempts each on 22 Terminal-Bench tasks. The other 19 completed trials belong to partially tested tasks, including all the DeepSWE trials so far. The comparison below counts only the 198 attempts on fully matched tasks.

| Agent | Solves | Solve rate | Tasks solved at least once | Tasks solved all three times |
|---|---:|---:|---:|---:|
| Bashcrab `42cd3d4` | 53/66 | 80.3% | 18/22 | 17/22 |
| Pi | 51/66 | 77.3% | 20/22 | 14/22 |
| mini-swe-agent | 56/66 | 84.8% | 21/22 | 16/22 |

Bashcrab solved two more attempts than Pi and three fewer than mini. The paired 95% intervals span zero in both comparisons, from −13.6 to +19.7 percentage points against Pi and −18.2 to +7.6 against mini. These results do not establish a winner.

The run used the same Bashcrab build throughout. It predates the later gateway, command runner and verification prompt changes. When the host interrupted a job, Harbor kept scored attempts and restarted unfinished ones. A repeated resume masked a dummy proxy credential twice. Restoring the original mask allowed Harbor to match the saved configuration. Checksums of completed results stayed unchanged.

## Design

| Setting | Value |
|---|---|
| Bashcrab | `42cd3d4d9a1bd06eebafb22b4b6ad112ba7128bc`, release builds for x86-64 and ARM64 Linux musl, Bash only |
| Other agents | Pi 1.10.0 and mini-swe-agent 2.4.6 via Harbor's built-in adapters |
| Model | `deepseek/deepseek-v4.1-flash` through OpenRouter, pinned to `deepinfra/fp8`, no fallback, low reasoning effort |
| Terminal-Bench 2.1 | 26 tasks at `d49e28f1e4ddd13d289e85a5f312a66750951932` |
| DeepSWE v1.1 | 8 tasks at `0b9fabbb63b9104d678fe965e1632f2dd9eaa2ea` |
| Runner | Harbor 0.28.0, Docker Desktop on ARM64, 8 CPUs and 15.6 GiB available to Docker |
| Schedule | Three independent attempts per agent per task, 306 planned, four concurrent trials, up to four tasks per job |

Each job includes all three agents. The agent timeouts come directly from the tasks. The Bashcrab adapter exports that deadline as `BASHCRAB_TIME_BUDGET_SECONDS` so the agent can plan around it. No extra time is added. Image builds and setup have separate timeouts. Harbor allows up to two retries for infrastructure problems and keeps agent and verifier timeouts as results. The agents retain their own prompts, tool sets, transports and context handling. The proxy enforces the same model settings for all requests.

The cohort comes from an existing local evaluation plan. It excludes four Terminal-Bench tasks involving biological assembly, password recovery or model extraction. Development runs and the separate [#108](https://github.com/aliirz/bashcrab/issues/108) smoke task are outside the score. The run uses a single build with no per-task overrides.

## What happened on the speed check

On 15 December 2026 UTC all three agents passed `abs-stepped-slices` in one fresh DeepSWE job. The table includes an earlier run of the starting commit on the same setup. Requests and costs come from the provider proxy. Wall time covers the entire Harbor trial.

| Agent | Wall | Agent execution | Turns | Requests | Reasoning tokens per request, mean / median | Reported cost |
|---|---:|---:|---:|---:|---:|---:|
| Bashcrab `4514b90`, earlier run | 1,002 s | 900 s | 102 | 126 | 1,304 / 177.5 | $0.1177 |
| Bashcrab `42cd3d4` | 543 s | 465 s | 87 | 87 | 442 / 58 | $0.0470 |
| Pi | 641 s | 512 s | 82 | 82 | 449 / 90 | $0.0570 |
| mini-swe-agent | 1,207 s | 1,089 s | 93 | 126 | 2,059 / 277 | $0.1748 |

The original Bashcrab run paid for 24 more requests than the agent recorded. A local synthetic gateway reproduced the problem inside Harbor. An 18-second silent completion triggered a second POST after about 15 seconds. Streaming with a heartbeat every six seconds delivered the same command in one request. In the live smoke job, Bashcrab and Pi each sent unique requests. Mini repeated 33 request bodies, which helps explain the difference between its $0.059 trajectory estimate and $0.175 in reported provider charges.

The shorter Bashcrab prompt cut first-request input from 1,895 to 1,299 tokens. Prior reasoning stayed in the replayed history and 98.7% of the candidate's input tokens were cache hits. Looking only at **delivered** Bashcrab replies, mean reasoning was about 441 tokens before and 442 after. The drop in reasoning per billed request therefore includes avoiding duplicate work. One trial cannot isolate the prompt's effect or establish a general speed ranking.

## What the failed trials revealed

The scored run kept `42cd3d4` throughout. Separate tests on later builds isolated two ways to lose the rest of a task's time budget.

* **A long model turn could start over.** In one code-golf attempt the proxy saw the same request seven times, each lasting about 61 seconds. A synthetic gateway that kept sending heartbeats for 65 seconds reproduced the cutoff. The updated CLI accepts that reply in one request. It still times out on 60 seconds of silence and respects explicit limits and the task deadline. See [gateway tests](../../tests/streaming_gateway.rs).
* **A background service could hold a command open.** Two Windows setup attempts stopped after commands that started Nginx. In a separate container, Nginx successfully started and retained the shell's output pipe. The original build was still waiting at 12 seconds with a two-second command timeout. Build `499459a` returned exit code zero and checked that the service was alive in 0.40–0.44 seconds in three runs. This reproduces a plausible cause of the stalls. It does not establish that fixing them will produce correct Windows installations. See [command timeouts](../../docs/COMMAND_TIMEOUTS.md).

For [#107](https://github.com/aliirz/bashcrab/issues/107), the Docker test builds a local package that pauses during configuration, interrupts the install and exercises recovery. It checks the installer lock, the package's setup marker and a clean `dpkg --audit`. The Bash runner warns the model about the interrupted command and defers a submission queued in that batch. Bashcrab does not run elevated repair commands on its own. See the [Docker fixture](../../tests/e2e_docker.rs) and [batch tests](../../tests/toolcall_mock.rs).

## Scoring

* **Solve rate** counts all attempts that earn a valid verifier reward of 1. A timeout can still earn credit if the agent saved a correct artifact. Three wins on a task count as three solves. A task is fully matched when all nine rewards are valid.
* **Scheduled rate** retains the full planned denominator and counts any missing or invalid attempts as zero. It exposes incomplete runs and infrastructure failures.
* **Any** and **all** count matched tasks solved at least once and every time, respectively. Each task win, tie or loss compares how many of the three attempts passed for each agent.
* The difference in percentage points averages the paired task differences. The 95% bootstrap interval resamples whole tasks with replacement 10,000 times (Python seed 0), keeping all attempts and agents together. The pooled result weights every task equally. These intervals describe uncertainty within the chosen tasks.
* Wall time includes setup and verification. The export also records the agent execution interval. Provider costs come from the proxy, including duplicate requests with reported usage. Agent trajectories can miss these charges.

## Recompute

Replay the checked-in results with Python 3 and the standard library. This runs offline.

```sh
python3 benchmarks/harbor/report.py benchmarks/harbor/trials.csv --detail
```

To score another Harbor run, use the commands below. The script only reads the selected tasks in a run directory and rejects inconsistent task checksums or excess attempts.

```sh
python3 benchmarks/harbor/report.py "$RUN_DIR" --export trials.csv
python3 benchmarks/harbor/report.py trials.csv --detail
python3 benchmarks/harbor/test_report.py
```

`$RUN_DIR` contains `<suite>__cNNN/<trial>/result.json` from the local Harbor evaluation kit. The CSV contains just the suite, task, agent, binary reward, exception class and two timings in seconds. A blank reward indicates an invalid result. No credentials, prompts, model output or verifier logs are needed for replay.
