#!/usr/bin/env python3
"""Synthetic HTTP startup: count CA initialization and verify a real model call."""
import http.server
import json
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from cli_parity_probe import synthetic_env

class Provider(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers['Content-Length']))
        body = json.dumps({'id': 'chatcmpl-fixture', 'object': 'chat.completion', 'created': 1, 'model': 'gpt-4o-mini', 'choices': [{'index': 0, 'message': {'role': 'assistant', 'content': '', 'tool_calls': [{'id': 'done', 'type': 'function', 'function': {'name': 'bash', 'arguments': json.dumps({'command': 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done'})}}]}, 'finish_reason': 'tool_calls'}], 'usage': {'prompt_tokens': 1, 'completion_tokens': 1, 'cost': 0.01}}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json'); self.end_headers(); self.wfile.write(body)
    def log_message(self, *_): pass

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        config = root / 'config.yaml'
        config.write_text(json.dumps({'agent': {'system_template': 'fixture', 'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': False}, 'model': {'model_class': 'litellm', 'model_name': 'openai/gpt-4o-mini', 'base_url': f'http://127.0.0.1:{server.server_port}/v1'}}))
        env = synthetic_env(root); env['RUST_LOG'] = 'debug'; env['OPENAI_API_KEY'] = 'synthetic-fixture'
        for binary in sys.argv[1:]:
            times = []
            for _ in range(5):
                start = time.perf_counter()
                result = subprocess.run([binary, '--no-tui', '-y', '-t', 'transport fixture', '-c', str(config), '-o', str(root / 'traj.json')], env=env, cwd=tmp, capture_output=True, text=True)
                assert result.returncode == 0, result.stderr
                times.append((time.perf_counter() - start) * 1000)
                logs = result.stderr + result.stdout
                if 'initializing shared model transport' in logs:
                    assert logs.count('initializing shared model transport') == 1, logs
                    assert 'CA root certificates from the system' not in logs, logs
                assert json.loads((root / 'traj.json').read_text())['info']['exit_status'] == 'Submitted'
            print(f'{binary}: median={statistics.median(times):.3f} ms; CA store loads={logs.count("CA root certificates from the system")}', flush=True)
    finally: server.shutdown()
