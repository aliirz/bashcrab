#!/usr/bin/env python3
"""Controlling PTY + synthetic OpenAI HTTP: the default inline conversation."""
import http.server
import json
from pathlib import Path
import re
import tempfile
import threading
import time
from cli_parity_probe import synthetic_env
from cli_review_probe import Terminal, probe_binary


class Model(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.server.requests.append(request)
        command = self.server.commands.pop(0) if self.server.commands else None
        if command == 'inline-fence-fixture':
            time.sleep(.65)
            message = {'role': 'assistant', 'content': 'Use fenced ```mswea_bash_command``` in text mode. Synthetic answer complete.'}
        elif command:
            message = {'role': 'assistant', 'content': 'Checking the synthetic fixture.', 'tool_calls': [
                {'id': str(len(self.server.requests)), 'type': 'function', 'function': {
                    'name': 'bash', 'arguments': json.dumps({'command': command})}}]}
        else:
            message = {'role': 'assistant', 'content': 'Synthetic answer complete.'}
        body = json.dumps({'id': 'fixture', 'object': 'chat.completion', 'created': 1,
            'model': request['model'], 'choices': [{'index': 0, 'message': message, 'finish_reason': 'stop'}],
            'usage': {'prompt_tokens': 10, 'completion_tokens': 5, 'total_tokens': 15, 'cost': 0}}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)
    def log_message(self, *_):
        pass


def clean(data):
    return re.sub(r'\x1b\[[0-?]*[ -/]*[@-~]', '', data.decode(errors='replace'))


def run():
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        env = synthetic_env(root) | {'OPENAI_API_KEY': 'synthetic', 'MSWEA_COST_TRACKING': 'ignore_errors'}
        output = root / 'trajectory.json'
        base = [probe_binary(), '-m', 'openai/synthetic', '--base-url', f'http://127.0.0.1:{server.server_port}', '-o', str(output), '-l', '0']

        def launch(commands=(), extra=()):
            server.commands = list(commands); server.requests = []
            return Terminal(base + list(extra), env, rows=24, columns=100)

        def ready_after(child, text, since=0):
            child.wait(text, since)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                screen = clean(child.output[since:])
                if screen.rfind('Ask bashcrab') > screen.rfind(text):
                    return len(child.output)
                time.sleep(.02)
            raise AssertionError(clean(child.output))

        def finish(child, since=0):
            ready_after(child, 'Synthetic answer complete.', since)
            child.send(b'\x04'); transcript = child.done(); child.assert_restored()
            assert '\x1b[?1049h' not in transcript
            for forbidden in ['System:', 'User:', 'Got that, thanks!', 'Loading global config', 'Building agent config', 'Execute 1 action(s)', 'Agent wants to finish', 'Answer:']:
                assert forbidden not in transcript, (forbidden, transcript)
            return json.loads(output.read_text())

        # Same startup and Enter/paste behavior for both compatibility aliases.
        for alias in ([], ['--tui'], ['--no-tui']):
            child = launch(extra=alias)
            try:
                child.wait('🦀 bashcrab')
                child.wait('Ask bashcrab')
                child.send(b'\x1b[200~first\nsecond\x1b[201~\r')
                finish(child)
                assert server.requests[0]['messages'][1]['content'] == 'first\nsecond'
            finally: child.close()
        print('PASS quiet aliases, pasted multiline Enter, conversation, terminal restoration')

        # An explicit step limit asks for a new limit and continues.
        child = launch(['printf LIMIT_STEP'], ['-t', 'start', '-y', '--step-limit', '1'])
        try:
            child.wait('New step limit:'); time.sleep(.2); child.send(b'5\r')
            child.wait('New cost limit:'); time.sleep(.2); child.send(b'0\r')
            saved = finish(child)
            assert saved['info']['config']['agent']['step_limit'] == 5, saved['info']
            assert len(server.requests) == 2
        finally: child.close()
        print('PASS explicit step limit asks and continues')

        child = launch(['inline-fence-fixture'], ['-t', 'explain the repo'])
        try:
            child.wait('Waiting for model')
            mark = ready_after(child, 'Use fenced')
            child.send(b'/he\r')
            child.wait('/help', mark)
            child.send(b'\r')
            ready_after(child, 'Enter send or steer', mark)
            finish(child)
            assert len(server.requests) == 1
            assert 'model reply format error' not in clean(child.output)
        finally: child.close()
        print('PASS a documented action fence renders as prose, slash completion stays local')

        # User commands run without any model call. !! is never model input.
        child = launch(extra=['-t', '!printf PUBLIC_OUTPUT', '-y'])
        try:
            mark = ready_after(child, 'PUBLIC_OUTPUT')
            assert not server.requests
            child.send(b'!!printf PRIVATE_OUTPUT\r')
            mark = ready_after(child, 'PRIVATE_OUTPUT', mark)
            assert not server.requests
            child.send(b'now explain the public output\r'); saved = finish(child, mark)
            sent = json.dumps(server.requests[0]['messages'])
            assert 'PUBLIC_OUTPUT' in sent and 'PRIVATE_OUTPUT' not in sent, sent
            assert 'PRIVATE_OUTPUT' not in json.dumps(saved['messages'])
        finally: child.close()
        print('PASS !/!! run without model calls, private output excluded from history')

        child = launch(['sleep 1; printf COMMAND_FINISHED'], ['-t', 'start', '-y'])
        try:
            # Conversation shows a compact intent line, not the raw `$ command`.
            mark = ready_after(child, 'Run')
            child.wait('sleep', 0)
            mark = len(child.output)
            child.send(b'queued instruction\r')
            child.wait('queued: queued instruction', mark)
            finish(child, mark)
            assert any(m.get('content') == 'queued instruction' for m in server.requests[1]['messages'])
            assert len(server.requests) == 2
        finally: child.close()
        print('PASS steering delivered after command and before next request')

        child = launch(['sleep 20'], ['-t', 'start', '-y'])
        try:
            # Intent header is `• Run  sleep 20` — wait once, then steer while running.
            mark = ready_after(child, 'Run')
            child.send(b'restored instruction\r'); child.wait('queued: restored instruction', mark)
            child.send(b'\x03'); child.wait('interrupted', mark)
            deadline = time.monotonic() + 5
            while clean(child.output).rfind('restored instruction') < clean(child.output).rfind('interrupted'):
                assert time.monotonic() < deadline, clean(child.output)
                time.sleep(.02)
            mark = len(child.output)
            child.send(b'\r'); finish(child, mark)
            assert 'restored instruction' in json.dumps(server.requests[1]['messages'])
        finally: child.close()
        print('PASS Ctrl+C kills command and restores queued steering into editor')

        child = launch(['for i in $(seq 1 40); do echo SYNTHETIC-LINE-$i; done'], ['-t', 'start', '-y'])
        try:
            ready_after(child, 'Synthetic answer complete.')
            screen = clean(child.output)
            # Collapsed Run: intent header + last 8 lines; body otherwise tucked away.
            assert 'Run' in screen
            assert 'ctrl+o to expand' in screen and 'full output:' not in screen
            assert 'SYNTHETIC-LINE-40' in screen  # last-8 tail
            assert '  SYNTHETIC-LINE-1\r' not in screen
            assert b'\x1b[2m' not in child.output
            mark = len(child.output); child.send(b'\x0f')
            child.wait('  SYNTHETIC-LINE-1', mark)
            child.send(b'/SYNTHETIC-LINE-40\r')
            child.wait('  SYNTHETIC-LINE-40', mark)
            mark = len(child.output); child.send(b'\x0f')
            child.wait('Ask bashcrab', mark)
            child.send(b'/commands\r'); child.wait('Recent Bash calls', mark)
            mark = len(child.output); child.send(b'\x1b'); child.wait('Ask bashcrab', mark)
            mark = len(child.output)
            child.send(b'/review\r'); child.wait('Session review', mark)
            mark = len(child.output); child.send(b'\x1b'); child.wait('Ask bashcrab', mark)
            finish(child)
            assert len(server.requests) == 2
        finally: child.close()
        print('PASS summary-collapsed output, Ctrl+O expansion/collapse, no path noise, no dim body')

        marker = root / 'must-not-run'
        child = launch([f'touch {marker}'], ['-t', 'start'])
        try:
            mark = child.wait('enter run'); child.send(b'\x1b')
            child.wait('rejected; type the next instruction', mark)
            assert not marker.exists()
            child.send(b'explain instead\r'); finish(child, mark)
            assert not marker.exists()
            assert 'explain instead' in json.dumps(server.requests[1]['messages'])
        finally: child.close()
        print('PASS Escape rejects and pauses without executing pending command')

        child = launch(['printf APPROVED', 'printf YOLO'], ['-t', 'start'])
        try:
            mark = child.wait('enter run'); child.send(b'a')
            finish(child, mark)
            assert len(server.requests) == 3
        finally: child.close()
        print('PASS a immediately approves and enables yolo without Enter')

        child = launch([f'touch {marker}'], ['-t', 'start'])
        try:
            mark = child.wait('enter run')
            child.send(b'\x1b[200~add a test\x1b[201~\r')
            finish(child, mark)
            assert not marker.exists()
            assert 'add a test' in json.dumps(server.requests[1]['messages'])
        finally: child.close()
        print('PASS pasted rejection text is not an approval shortcut')

        marker = root / 'keep-me'; marker.write_text('keep')
        child = launch([f'rm -rf {marker}'], ['-t', 'start', '-y'])
        try:
            mark = child.wait('destructive:'); assert marker.exists()
            child.send(b'\r'); finish(child, mark); assert marker.exists()
        finally: child.close()
        child = launch([f'rm -rf {marker}'], ['-t', 'start', '-y'])
        try:
            mark = child.wait('destructive:'); child.send(b'y\r'); finish(child, mark)
            assert not marker.exists()
        finally: child.close()
        print('PASS yolo still requires explicit y for destructive command')

        child = launch(['printf ORIGINAL'], ['-t', 'start'])
        try:
            mark = child.wait('enter run'); child.send(b'e')
            child.wait('printf ORIGINAL', mark); child.send(b'\x15printf EDITED\r')
            saved = finish(child, mark)
            actions = [a['command'] for m in saved['messages'] for a in m.get('extra', {}).get('actions', [])]
            # Serialized messages flatten extra fields in some formats.
            actions += [a['command'] for m in saved['messages'] for a in m.get('actions', [])]
            assert 'printf EDITED' in actions, saved
        finally: child.close()
        print('PASS editing executes and records the edited command')

        child = launch(['sleep 1'], ['-t', 'start', '-y'])
        try:
            mark = ready_after(child, 'Run')
            child.send(b'new task\x06')
            child.wait('follow-up: new task', mark)
            deadline = time.monotonic() + 10
            while clean(child.output[mark:]).count('Synthetic answer complete.') < 2:
                assert time.monotonic() < deadline, clean(child.output)
                time.sleep(.02)
            ready_after(child, 'Synthetic answer complete.', mark)
            assert len(server.requests) == 3
            assert 'new task' not in json.dumps(server.requests[1]['messages'])
            assert server.requests[2]['messages'][-1]['content'] == 'new task'
            finish(child)
        finally: child.close()
        print('PASS follow-up is visible and waits until the answer')

        child = launch(extra=['-t', 'session fixture', '-y'])
        try:
            mark = ready_after(child, 'Synthetic answer complete.')
            for command, notice in [
                    ('/theme ocean', 'Theme · ocean'), ('/settings compact', 'compact footer'),
                    ('/context', 'text characters'), ('/tree', 'Conversation #'),
                    ('/resume fixture', 'Recent conversations'), ('/fork 1', 'Forked with active context')]:
                child.send(command.encode() + b'\r')
                mark = ready_after(child, notice, mark)
            finish(child)
            assert len(server.requests) == 1
        finally: child.close()
        print('PASS local navigation, footer and palette changes make no extra requests')

        import subprocess
        subprocess.run(['git', 'init', '-q'], cwd=root, env=env, check=True)
        source = root / 'example.txt'
        source.write_text('    original?\n')
        child = launch(['printf "changed" > example.txt'], ['-t', 'edit example', '-y'])
        try:
            mark = ready_after(child, 'Synthetic answer complete.')
            assert source.read_text() == 'changed'
            child.send(b'/revert 1\r')
            child.wait('Type restore 1', mark)
            assert source.read_text() == 'changed'
            child.send(b'restore 1\r')
            ready_after(child, 'Restored example.txt', mark)
            assert source.read_text() == '    original?\n'
            finish(child)
            assert len(server.requests) == 2
        finally: child.close()
        print('PASS selective restore requires confirmation and preserves the pre-command bytes')
    server.shutdown()


if __name__ == '__main__':
    run()
