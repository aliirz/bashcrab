"""Offline checks for the reported denominator and exported data."""

from itertools import product
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class ReportTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.tasks = self.root / "tasks.txt"
        self.tasks.write_text("s alpha\ns beta\ns gamma\n")
        span = dict(started_at="2026-12-01T00:01:12Z", finished_at="2026-12-01T00:01:17Z")
        for task, agent, i in product(("alpha", "beta", "gamma"),
                                      ("pi", "mini-swe-agent", "bashcrab"), range(3)):
            if task == "gamma" and agent == "pi" and i == 0:
                continue
            path = self.root / "s__c000" / f"{task}_{agent}_{i}" / "result.json"
            path.parent.mkdir(parents=True)
            passed = agent == "bashcrab" or (agent == "pi" and i > 0)
            valid = not (task == "beta" and agent == "mini-swe-agent" and i == 2)
            row = dict(task_name="synthetic/" + task, task_checksum=task, agent_info=dict(name=agent),
                       reward_valid=valid, verifier_result=dict(rewards=dict(reward=int(passed))),
                       agent_execution=span, **span)
            if agent == "bashcrab" and i == 0:
                row["exception_info"] = {"exception_type": "AgentTimeoutError", "message": "private"}
            path.write_text(json.dumps(row))

    def cli(self, source, *args, ok=True):
        proc = subprocess.run([sys.executable, Path(__file__).with_name("report.py"), source,
                               "--tasks", self.tasks, *args], text=True, capture_output=True)
        self.assertEqual(proc.returncode == 0, ok, proc.stderr or proc.stdout)
        return proc.stdout if ok else proc.stderr

    def test_missing_or_invalid_attempts_exclude_the_whole_task(self):
        dest = self.root / "clean.csv"
        output = self.cli(self.root, "--export", dest)
        self.assertIn("Fully matched tasks 1/3", output)
        self.assertIn("including 1 invalid", output)
        self.assertIn("missing 1", output)
        self.assertIn("scheduled 6/9", output)
        self.assertIn("vs pi +33.3", output)
        self.assertIn("vs mini-swe-agent +100.0", output)
        self.assertIn("solved on timeout 1", output)
        self.assertNotIn("private", dest.read_text())
        self.assertEqual(output, self.cli(dest))
        self.assertIn("too many attempts", self.cli(dest, "--attempts", "2", ok=False))

    def test_disagreeing_checksums_and_nonbinary_rewards_are_rejected(self):
        path = self.root / "s__c000" / "alpha_pi_0" / "result.json"
        row = json.loads(path.read_text())
        row["task_checksum"] = "other"
        path.write_text(json.dumps(row))
        self.assertIn("inconsistent task checksum", self.cli(self.root, ok=False))
        row["task_checksum"] = "alpha"
        row["verifier_result"]["rewards"]["reward"] = 0.5
        path.write_text(json.dumps(row))
        self.assertIn("expected binary reward", self.cli(self.root, ok=False))


if __name__ == "__main__":
    unittest.main()
