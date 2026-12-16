#!/usr/bin/env python3
"""Exercise requested deadlines through a real model parser and local execution."""
import http.server
import json
from pathlib import Path
import subprocess
import tempfile
import threading
from cli_review_probe import probe_binary
from cli_parity_probe import synthetic_env

class Provider(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers['Content-Length']))
        action = self.server.actions.pop(0)
        body = json.dumps({'id': 'fixture', 'object': 'chat.completion', 'created': 1, 'model': 'fixture',
            'choices': [{'index': 0, 'finish_reason': 'tool_calls', 'message': {'role': 'assistant', 'content': '',
                'tool_calls': [{'id': 'action', 'type': 'function', 'function': {'name': 'bash', 'arguments': json.dumps(action)}}]}}],
            'usage': {'prompt_tokens': 1, 'completion_tokens': 1, 'cost': 0.001}}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json'); self.end_headers(); self.wfile.write(body)
    def log_message(self, *_): pass

for command, requested, cap, expected in [
    ('echo before; sleep 60; echo completed', 120, 1800, 'completed'),
    ('echo before; sleep 3; echo should-not-complete', 120, 1, None),
    ('echo before; sleep 3; echo should-not-complete', 1, 120, None),
]:
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider) as server:
        root = Path(tmp)
        server.actions = [{'command': command, 'timeout': requested}, {'command': 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done'}]
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            config = root / 'config.yaml'; output = root / 'trajectory.json'
            config.write_text(json.dumps({'agent': {'system_template': 'fixture', 'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': False, 'max_command_timeout': cap}, 'model': {'model_class': 'openrouter', 'model_name': 'fixture', 'api_key': 'synthetic', 'base_url': f'http://127.0.0.1:{server.server_port}'}}))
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
                assert '1 seconds' in observations[0]['content'], observations[0]
                assert 'partial results' in observations[0]['content'], observations[0]
                assert ('Request more time' in observations[0]['content']) == (requested < cap), observations[0]
            print(f'PASS requested={requested}s cap={cap}s: partial/full output and execution limit')
        finally:
            server.shutdown()
