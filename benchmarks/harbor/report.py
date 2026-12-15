#!/usr/bin/env python3
"""Score paired Harbor trials or replay a sanitized CSV. Uses only the standard library."""

import argparse
from collections import defaultdict
import csv
from datetime import datetime
import json
from pathlib import Path
import random
from statistics import mean, median

AGENTS = ("bashcrab", "pi", "mini-swe-agent")
FIELDS = ("suite", "task", "agent", "reward", "exception", "seconds", "agent_seconds")


def seconds(interval):
    if not interval or not interval.get("finished_at"):
        return ""
    start, end = (datetime.fromisoformat(interval[k].replace("Z", "+00:00"))
                  for k in ("started_at", "finished_at"))
    return f"{(end - start).total_seconds():.3f}"


def trials(root, tasks):
    """Read final results only. A timed-out agent can still leave a correct artifact."""
    checksums = {}
    for path in sorted(root.glob("*__c*/*/result.json")):
        data = json.loads(path.read_text())
        suite = path.parents[1].name.split("__c")[0]
        task = data["task_name"].split("/")[-1]
        key = (suite, task)
        if key not in tasks:
            continue
        checksum = data["task_checksum"]
        if not checksum or checksums.setdefault(key, checksum) != checksum:
            raise ValueError(f"inconsistent task checksum for {key}")
        reward = ((data.get("verifier_result") or {}).get("rewards") or {}).get("reward")
        if not data["reward_valid"] or reward is None:
            reward = ""
        elif reward in (1, 0):
            reward = str(int(reward))
        else:
            raise ValueError(f"expected binary reward in {path}")
        yield dict(suite=suite, task=task, agent=data["agent_info"]["name"],
                   reward=reward, exception=(data.get("exception_info") or {}).get("exception_type", ""),
                   seconds=seconds(data), agent_seconds=seconds(data.get("agent_execution")))


def paired_interval(differences):
    """Resample whole tasks, preserving the pairing and all attempts on a task."""
    rng = random.Random(0)
    n = len(differences)
    draws = sorted(sum(rng.choices(differences, k=n)) / n for _ in range(10_000))
    return draws[249], draws[9749]


def report(name, tasks, cells, attempts, detail=False):
    print(f"\n{name} · {len(tasks)} tasks · {attempts} attempts per agent")
    complete = [key for key in tasks if all(
        len(cells[key, agent]) == attempts and all(r["reward"] != "" for r in cells[key, agent])
        for agent in AGENTS)]
    print(f"Fully matched tasks {len(complete)}/{len(tasks)}")
    by_agent = {}
    for agent in AGENTS:
        rows = [r for key in tasks for r in cells[key, agent]]
        invalid = sum(r["reward"] == "" for r in rows)
        scheduled = len(tasks) * attempts
        missing = scheduled - len(rows)
        wins = sum(r["reward"] == "1" for r in rows)
        print(f"{agent:15} scheduled {wins}/{scheduled} ({wins/scheduled:.1%})"
              f" · returned {len(rows)} including {invalid} invalid · missing {missing}")
        by_agent[agent] = [sum(int(r["reward"]) for r in cells[key, agent]) for key in complete]
    if detail:
        print(f"{'Solves / valid attempts':40} " + " ".join(f"{a:>14}" for a in AGENTS))
        for key in tasks:
            counts = []
            for agent in AGENTS:
                valid = [r["reward"] for r in cells[key, agent] if r["reward"] != ""]
                counts.append(f"{valid.count('1')}/{len(valid)}")
            print(f"{key[1]:40} " + " ".join(f"{c:>14}" for c in counts)
                  + ("  unmatched" if key not in complete else ""))
    if not complete:
        return
    total = len(complete) * attempts
    print("Matched         solves      rate     any    all  timeouts    wall mean/median")
    for agent, scores in by_agent.items():
        rows = [r for key in complete for r in cells[key, agent]]
        times = [float(r["seconds"]) for r in rows]
        timeouts = [r for r in rows if r["exception"] == "AgentTimeoutError"]
        print(f"{agent:15} {sum(scores):3}/{total:<4} {sum(scores)/total:8.1%}"
              f" {sum(x>0 for x in scores):6} {scores.count(attempts):6} {len(timeouts):9}"
              f" {mean(times):9.0f}s/{median(times):.0f}s"
              f" · solved on timeout {sum(r['reward'] == '1' for r in timeouts)}")
    for other in AGENTS[1:]:
        diff = [(a - b) * 100 / attempts for a, b in zip(by_agent["bashcrab"], by_agent[other])]
        lo, hi = paired_interval(diff)
        print(f"Bashcrab vs {other} {mean(diff):+.1f} pp [95% CI {lo:+.1f}, {hi:+.1f}]"
              f" · tasks W/T/L {sum(x>0 for x in diff)}/{diff.count(0)}/{sum(x<0 for x in diff)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Harbor kit run directory or exported CSV")
    parser.add_argument("--tasks", type=Path, default=Path(__file__).with_name("tasks.txt"))
    parser.add_argument("--attempts", type=int, default=3)
    parser.add_argument("--detail", action="store_true", help="show all per-task solve counts")
    parser.add_argument("--export", type=Path, help="write only trial scores, timings and exception classes")
    args = parser.parse_args()
    tasks = [tuple(line.split()) for line in args.tasks.read_text().splitlines()
             if line.strip() and not line.lstrip().startswith("#")]
    if (not tasks or any(len(key) != 2 for key in tasks)
            or len(set(tasks)) != len(tasks) or args.attempts < 1):
        parser.error("supply distinct tasks and a positive attempt count")
    if args.source.is_dir():
        rows = list(trials(args.source, set(tasks)))
    else:
        with args.source.open(newline="") as file:
            rows = list(csv.DictReader(file))
    cells = defaultdict(list)
    for row in rows:
        key, agent = (row["suite"], row["task"]), row["agent"]
        if key not in tasks or agent not in AGENTS or row["reward"] not in ("", "0", "1"):
            parser.error(f"unexpected result for {key} {agent}")
        cell = cells[key, agent]
        cell.append(row)
        if len(cell) > args.attempts:
            parser.error(f"too many attempts for {key} {agent}")
    if not rows:
        parser.error("no selected trials found")
    if args.export:
        with args.export.open("w", newline="") as file:
            writer = csv.DictWriter(file, FIELDS, lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    suites = sorted({suite for suite, _ in tasks})
    for suite in suites:
        report(suite, [key for key in tasks if key[0] == suite], cells, args.attempts, args.detail)
    if len(suites) > 1:
        report("Both suites, equal weight per task", tasks, cells, args.attempts)


if __name__ == "__main__":
    main()
