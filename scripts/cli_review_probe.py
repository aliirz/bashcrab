#!/usr/bin/env python3
"""Real controlling-terminal regressions from Ali's PR17 review (synthetic HTTP)."""
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import signal
import struct
import subprocess
import tempfile
import termios
import threading
import time
from cli_parity_probe import Provider
import http.server


class Terminal:
    def __init__(self, args, env):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 160, 0, 0))
        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)
        self.process = subprocess.Popen(args, env=env, stdin=slave, stdout=slave,
                                        stderr=slave, preexec_fn=controlling_terminal)
        os.close(slave)
        self.output = b''
        self.reader = threading.Thread(target=self.drain, daemon=True)
        self.reader.start()

    def drain(self):
        try:
            while True:
                data = os.read(self.master, 65536)
                if not data:
                    return
                self.output += data
        except OSError:
            pass

    def wait(self, text, since=0):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            clean = re.sub(rb'\x1b\[[0-?]*[ -/]*[@-~]', b'', self.output[since:])
            if text.encode() in clean:
                return len(self.output)
            assert self.process.poll() is None, self.output.decode(errors='replace')
            time.sleep(.02)
        raise AssertionError(f'Missing {text}: {self.output.decode(errors="replace")}')

    def send(self, text):
        os.write(self.master, text)

    def done(self, code=0):
        try:
            status = self.process.wait(timeout=15)
        except subprocess.TimeoutExpired as error:
            raise AssertionError(self.output.decode(errors='replace')) from error
        assert status == code, self.output.decode(errors='replace')
        self.reader.join(timeout=2)
        return self.output.decode(errors='replace')

    def close(self):
        if self.process.poll() is None:
            os.killpg(self.process.pid, signal.SIGKILL)
            self.process.wait()
        os.close(self.master)


def run():
    binary = str(Path('target/debug/bashcrab').resolve())
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = {k: v for k, v in os.environ.items() if not k.startswith(('MSWEA_', 'BASHCRAB_'))}
        env.update(MSWEA_GLOBAL_CONFIG_DIR=str(root), MSWEA_CONFIGURED='true',
                   OPENROUTER_API_KEY='synthetic', TERM='xterm-256color', NO_COLOR='1')
        config = root / 'config.yaml'
        output = root / 'trajectory.json'
        marker = root / 'running'
        finish = 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done'
        def launch(commands, *, plain=False, cost=0, confirm_exit=False, yolo=True, model_class="openrouter_textbased"):
            server.commands = list(commands)
            server.cost = .1
            config.write_text(json.dumps({'agent': {'system_template':'test', 'instance_template':'{{task}}', 'cost_limit':cost, 'confirm_exit':confirm_exit},
                'model': {'model_class':model_class, 'model_name':'test/mock', 'base_url':f'http://127.0.0.1:{server.server_port}'}}))
            args = [binary, '-c', str(config), '-t', 'test', '-o', str(output)]
            if yolo: args += ['-y']
            if plain: args += ['--no-tui']
            return Terminal(args, env)
        results = []
        try:
            # Exercise BOTH frontends with a real controlling terminal, including
            # raw-mode Ctrl+C in the default Ledger confirmation card.
            for plain in (False, True):
                for comment in (b'\n', b'/h\n/c\n', b'/u\n', b'/m\nmultiline note\x1b\r'):
                    print(f'Interrupt case plain={plain} comment={comment!r}', flush=True)
                    child = launch(['echo must-not-run', finish], plain=plain, yolo=False)
                    try:
                        child.wait('Enter to confirm' if plain else '[Enter] run')
                        child.send(b'\x03')
                        child.wait('Interrupted. Type a comment/command')
                        prompt_end = len(child.output)
                        if comment.startswith(b'/m'):
                            child.send(b'/m\n')
                            child.wait('───', since=prompt_end)
                            child.send(b'multiline note\x1b')
                            child.wait('[Esc armed', since=prompt_end)
                            child.send(b'\r')
                        else:
                            child.send(comment)
                        if comment == b'/h\n/c\n':
                            child.wait('Already in confirm mode.')
                            child.send(b'/y\n')
                        elif comment == b'/u\n':
                            child.wait('Switched to human mode.')
                            child.send(b'/y\n')
                        else:
                            # Confirm the following model submission after the comment.
                            child.wait('Enter to confirm' if plain else '[Enter] run', since=prompt_end)
                            child.send(b'\r')
                        child.done()
                        data = json.loads(output.read_text())
                        assert data['info']['exit_status'] == 'Submitted'
                        expected = 'Interrupted by user: multiline note' if comment.startswith(b'/m') else 'Interrupted by user: Temporary interruption caught.'
                        assert any(m.get('content') == expected for m in data['messages']), data['messages']
                        assert 'queued' not in child.output.decode(errors='replace')
                        results.append(f'{"plain" if plain else "tui"}: interrupt {comment!r}')
                    finally: child.close()
                # Second interrupt escapes without an exit message or crash text.
                child = launch(['echo untouched'], plain=plain, yolo=False)
                try:
                    child.wait('Enter to confirm' if plain else '[Enter] run')
                    child.send(b'\x03')
                    child.wait('Interrupted. Type a comment/command')
                    child.send(b'\x03')
                    text = child.done(130)
                    data = json.loads(output.read_text())
                    assert data['info']['exit_status'] == ''
                    assert not any(m['role'] == 'exit' for m in data['messages'])
                    assert 'Error: KeyboardInterrupt' not in text
                finally: child.close()
                # Ctrl+C in finish and both limit input stages must resume.
                for location in ('finish', 'step', 'cost'):
                    child = launch([finish, finish] if location == 'finish' else ['echo limit', finish], plain=plain, cost=.1 if location != 'finish' else 0, confirm_exit=location == 'finish')
                    try:
                        child.wait('Agent wants to finish' if location == 'finish' else 'New step limit:')
                        if location == 'cost':
                            child.send(b'0\n'); child.wait('New cost limit:')
                        child.send(b'\x03'); child.wait('Interrupted. Type a comment/command')
                        resume_start = len(child.output)
                        child.send(b'continue\n')
                        if location != 'finish':
                            child.wait('New step limit:', since=resume_start)
                            child.send(b'0\n0\n')
                        else:
                            child.wait('Agent wants to finish', since=resume_start)
                            child.send(b'\n')
                        child.done()
                        assert json.loads(output.read_text())['info']['exit_status'] == 'Submitted'
                    finally: child.close()
            # Ledger inline edit must update both execution and saved assistant action.
            original = 'echo original-command'
            edited = 'echo edited-command'
            child = launch([original, finish], yolo=False)
            try:
                child.wait('[Enter] run'); child.send(b'e')
                child.wait('[Enter] save & run')
                edit_end = len(child.output)
                child.send(b'\x7f' * len(original) + edited.encode() + b'\r')
                child.wait('[Enter] run', since=edit_end); child.send(b'\r')
                child.done()
                data = json.loads(output.read_text())
                assert data['messages'][2]['extra']['actions'][0]['command'] == edited
                assert original not in json.dumps(data['messages'])
                assert any('edited-command' in m.get('extra', {}).get('raw_output', '') for m in data['messages'])
            finally: child.close()
            # Text models omit interrupted/submit observations; tool calls pad both.
            for model_class in ('litellm_textbased', 'openrouter_textbased', 'openrouter'):
                for plain in (False, True):
                    marker.unlink(missing_ok=True)
                    child = launch([f'echo partial-output; touch {marker}; sleep 20', finish], plain=plain, model_class=model_class)
                    try:
                        deadline = time.monotonic() + 15
                        while not marker.exists():
                            assert time.monotonic() < deadline
                            time.sleep(.02)
                        child.send(b'\x03'); child.wait('Interrupted. Type a comment/command'); child.send(b'continue\n')
                        child.done()
                        data = json.loads(output.read_text())
                        observations = [m for m in data['messages'] if m.get('extra', {}).get('exception_info') == 'action was not executed']
                        if model_class == 'openrouter':
                            assert len(data['messages']) == 8, data['messages']
                            assert len(observations) == 2, data['messages']
                            assert all(m['extra']['returncode'] == -1 and m['extra'].get('raw_output', '') == '' for m in observations)
                        else:
                            assert len(data['messages']) == 6, data['messages']
                            assert not observations, data['messages']
                        assert not any('partial-output' in str(m.get('content')) for m in data['messages'] if m['role'] in ('user', 'tool'))
                        results.append(f'interrupted/submit observations {model_class} plain={plain}')
                    finally: child.close()
            for value, expected in [(b'x\n', "invalid literal for int() with base 10: 'x'"), (b'0\nx\n', "could not convert string to float: 'x'")]:
                child = launch(['echo limit'], cost=.1)
                try:
                    child.wait('New step limit:'); child.send(value)
                    text = child.done(1)
                    assert 'ValueError: ' + expected in text, text
                    assert 'Error: ValueError:' not in text
                finally: child.close()
            history = (root / 'interactive_history.txt').read_text()
            for entry in ('+/h', '+/y', '+/u', '+continue', '+multiline note'):
                assert entry in history, history
            print(json.dumps({'passed':results, 'prompt_interrupts':'finish/step/cost both frontends', 'double_interrupt':130, 'history':'passed', 'interrupted_observation':'text omitted; tool calls placeholder'}, indent=2))
        finally:
            server.shutdown()

if __name__ == '__main__':
    run()
