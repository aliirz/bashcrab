#!/usr/bin/env python3
"""Check completed-step recovery after SIGKILL and final JSON on SIGTERM."""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
from cli_review_probe import probe_binary
from cli_parity_probe import synthetic_env

for sig in (signal.SIGKILL, signal.SIGTERM):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        config = root / 'config.yaml'
        final = root / 'trajectory.json'
        journal = final.with_suffix('.jsonl')
        config.write_text(json.dumps({'agent': {'system_template': 'fixture', 'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': False}, 'model': {'model_class': 'deterministic', 'model_name': 'fixture', 'outputs': [{'content': '', 'extra': {'actions': [{'command': c}]}} for c in ('echo completed-before-signal', 'sleep 20')]}}))
        child = subprocess.Popen([probe_binary(), '--no-tui', '-y', '-t', 'journal fixture', '-c', str(config), '-o', str(final)], env=synthetic_env(root), stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        try:
            deadline = time.monotonic() + 10
            while not journal.exists() or b'completed-before-signal' not in journal.read_bytes():
                assert child.poll() is None
                assert time.monotonic() < deadline
                time.sleep(.02)
            os.kill(child.pid, sig)
            child.communicate(timeout=10)
            if sig == signal.SIGTERM:
                assert final.exists()
                assert not journal.exists()
                data = json.loads(final.read_text())
                assert data['info']['exit_status'] == 'SystemExit'
            else:
                recovered = root / 'recovered.json'
                subprocess.run(['python3', str(Path(__file__).with_name('recover_trajectory.py')), str(journal), str(recovered)], check=True)
                data = json.loads(recovered.read_text())
            assert any('completed-before-signal' in str(m.get('extra', {}).get('raw_output', '')) for m in data['messages']), data
            print(f'PASS {sig.name}: completed messages recovered')
        finally:
            try: os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError: pass
            child.wait()
