#!/usr/bin/env python3
"""Issue #54: Ledger startup rendering, with exact saved template assertions."""
import json
from pathlib import Path
import tempfile
from cli_review_probe import Terminal, probe_binary
from cli_parity_probe import synthetic_env

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    system = "SYSTEM_TEMPLATE_SENTINEL\n  preserve whitespace  \n"
    instance = "INSTANCE_TEMPLATE_SENTINEL\nTask template: {{task}}\n"
    task = "synthetic startup task"
    config = root / 'config.json'
    trajectory = root / 'trajectory.json'
    config.write_text(json.dumps({
        'agent': {'system_template': system, 'instance_template': instance,
                  'cost_limit': 0, 'confirm_exit': False},
        'model': {'model_class': 'deterministic', 'model_name': 'fixture', 'outputs': [
            {'content': 'Visible assistant reply\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done\n```'}]},
    }))
    child = Terminal([probe_binary(), '--tui', '-y', '-t', task, '-c', str(config), '-o', str(trajectory)], synthetic_env(root))
    try:
        screen = child.done()
        assert 'SYSTEM_TEMPLATE_SENTINEL' not in screen, screen
        assert 'INSTANCE_TEMPLATE_SENTINEL' not in screen, screen
        assert task in screen and 'Visible assistant reply' in screen, screen
        messages = json.loads(trajectory.read_text())['messages']
        # Template rendering trims a final newline, exactly as the agent did before.
        assert messages[0]['content'] == system.rstrip('\n'), messages[0]
        assert messages[1]['content'] == instance.replace('{{task}}', task).rstrip('\n'), messages[1]
        child.assert_restored()
        print('PASS Ledger hides startup templates; task/reply visible; saved template bytes intact')
    finally:
        child.close()
