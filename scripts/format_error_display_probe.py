#!/usr/bin/env python3
"""Issue #56: real tool-call parsing, compact screen notice, intact retry payload."""
import http.server
import json
import re
from pathlib import Path
import tempfile
import threading
from cli_review_probe import Terminal, probe_binary
from cli_parity_probe import synthetic_env

class Provider(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.server.requests.append(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
        msg = {'role': 'assistant', 'content': 'No command in this reply.'}
        if len(self.server.requests) > self.server.errors:
            msg['tool_calls'] = [{'id': 'finish', 'type': 'function', 'function': {
                'name': 'bash', 'arguments': json.dumps({'command': 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done'})}}]
        body = json.dumps({'choices': [{'message': msg, 'finish_reason': 'stop'}], 'usage': {'cost': 0.01, 'prompt_tokens': 1, 'completion_tokens': 1}}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json'); self.end_headers(); self.wfile.write(body)
    def log_message(self, *_): pass

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        for frontend in ('--tui', '--no-tui'):
            for errors in (1, 3):
                server.errors = errors; server.requests = []
                config = root / 'config.yaml'; trajectory = root / 'trajectory.json'
                config.write_text(json.dumps({
                    'agent': {'system_template': 'Synthetic fixture', 'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': False, 'max_consecutive_format_errors': 3},
                    'model': {'model_class': 'openrouter', 'model_name': 'fixture', 'base_url': f'http://127.0.0.1:{server.server_port}'},
                }))
                env = synthetic_env(root); env.pop('NO_COLOR', None)
                child = Terminal([probe_binary(), frontend, '-y', '-t', 'format probe', '-c', str(config), '-o', str(trajectory)], env)
                try:
                    screen = child.done()
                    assert 'model reply format error (1/3); asking the model to retry' in screen, screen
                    # Secondary label style (xterm grey 243), not ANSI dim — dim fails on light themes.
                    assert '\x1b[38;5;243m' in screen, screen
                    assert '\x1b[2m' not in screen, screen
                    assert 'Every response MUST' not in screen and 'general guidance' not in screen, screen
                    clean = re.sub(r'\x1b\[[0-?]*[ -/]*[@-~]', '', screen)
                    headers = list(re.finditer(r'── step (\d+) · \$(\d+\.\d+) ·', clean))
                    calls = 2 if errors == 1 else 3
                    assert [(int(h[1]), float(h[2])) for h in headers] == [
                        (n, n / 100) for n in range(1, calls + 1)
                    ], clean
                    for n in range(errors):
                        notice = clean.index(f'model reply format error ({n + 1}/3)')
                        assert headers[n].end() < notice, clean
                        if n + 1 < calls:
                            assert notice < headers[n + 1].start(), clean
                    data = json.loads(trajectory.read_text())
                    guidance = [m for m in data['messages'] if m.get('extra', {}).get('interrupt_type') == 'FormatError']
                    assert len(guidance) == errors, data['messages']
                    assert all('No tool calls found' in m['content'] and 'Every response MUST' in m['content'] for m in guidance)
                    # The actual second model request receives the exact full saved guidance.
                    assert server.requests[1]['messages'][-1]['content'].encode() == guidance[0]['content'].encode()
                    assert data['info']['exit_status'] == ('Submitted' if errors == 1 else 'RepeatedFormatError')
                    if errors == 3:
                        assert 'model reply format error (3/3); stopping' in screen, screen
                    child.assert_restored()
                    print(f'PASS {frontend} {errors} errors: per-call headers/costs, secondary notice, exact retry bytes, unchanged exit')
                finally: child.close()
    finally: server.shutdown()
