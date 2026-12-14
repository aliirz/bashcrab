#!/usr/bin/env python3
"""Exercise model-requested timeouts through the agent, including a 60s command."""
import json
from pathlib import Path
import subprocess
import tempfile
from cli_review_probe import probe_binary
from cli_parity_probe import synthetic_env

for command, requested, cap, expected in [('echo before; sleep 60; echo completed', 120, 1800, 'completed'), ('echo before; sleep 3; echo should-not-complete', 120, 1, None)]:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        config = root / 'config.yaml'; output = root / 'trajectory.json'
        config.write_text(json.dumps({'agent': {'system_template': 'fixture', 'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': False, 'max_command_timeout': cap}, 'model': {'model_class': 'deterministic_toolcall', 'model_name': 'fixture', 'outputs': [{'content': '', 'extra': {'actions': [{'command': command, 'timeout': requested}]}}, {'content': '', 'extra': {'actions': [{'command': 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done'}]}}]}}))
        result = subprocess.run([probe_binary(), '--no-tui', '-y', '-t', 'timeout fixture', '-c', str(config), '-o', str(output)], env=synthetic_env(root), capture_output=True, text=True, timeout=75)
        assert result.returncode == 0, result.stderr
        data = json.loads(output.read_text())
        observations = [m for m in data['messages'] if m.get('extra', {}).get('raw_output') is not None]
        assert observations, data
        observed = observations[0]['extra']['raw_output']
        assert 'before' in observed
        if expected:
            assert expected in observed
        else:
            assert 'should-not-complete' not in observed
            assert '1 seconds' in observations[0]['content']
            assert 'Request more time' in observations[0]['content']
        print(f'PASS requested={requested}s cap={cap}s: partial/full output and execution limit')
