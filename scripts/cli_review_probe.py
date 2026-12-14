#!/usr/bin/env python3
"""Real PTY regressions; --frontend-only uses a local deterministic fixture."""
import argparse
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
from cli_parity_probe import Provider, synthetic_env
import http.server


class Terminal:
    def __init__(self, args, env, rows=40, columns=160):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', rows, columns, 0, 0))
        self.initial_termios = termios.tcgetattr(slave)
        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)
        self.process = subprocess.Popen(args, env=env, cwd=env['HOME'], stdin=slave, stdout=slave,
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

    def assert_restored(self):
        assert termios.tcgetattr(self.master) == self.initial_termios, 'terminal settings were not restored'


def probe_binary():
    return str((Path(os.environ.get('CARGO_TARGET_DIR', 'target')) / 'debug/bashcrab').resolve())


def task_typing_probe(binary=None):
    """A complete bare launch: observe the edit, not just the submitted result."""
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        config = root / 'fixture.yaml'
        config.write_text(json.dumps({
            'agent': {'mode': 'yolo', 'system_template': 'test', 'instance_template': '{{task}}',
                      'cost_limit': 0, 'confirm_exit': False},
            'model': {'model_name': 'fixture', 'model_class': 'deterministic', 'outputs': [
                {'content': '```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\n```'}]},
        }))
        env = synthetic_env(root) | {'BASHCRAB_MINI_CONFIG_PATH': str(config)}
        launch = [binary or probe_binary()]
        child = Terminal(launch, env)
        try:
            child.wait('Submit message:')
            # The completion gate is deliberately independent of how the editor
            # draws the text (incremental echo vs. repainting a row).
            child.send(b'pull latest\x1b')
            child.wait('[Esc armed')
            draft = child.output
            assert draft.count(b'Submit message:') == 1, f'toolbar printed {draft.count(b"Submit message:")} times'
            assert draft.count(b'\n') < 8, f'typing one line appended {draft.count(bytes([10]))} screen rows'
            assert b'Loading global config from' not in child.output and b'Building agent config from specs' not in child.output
            child.send(b'\r')
            child.done(); child.assert_restored()
            traj = json.loads((root / 'last_mini_run.traj.json').read_text())
            assert traj['messages'][1]['content'] == 'pull latest', traj['messages'][1]
            print('PASS bare launch: typing pull latest stays in place, one hint, exact task submitted')
        finally:
            child.close()

        # Mid-line Unicode editing: remove the wide glyph, not a UTF-8 byte.
        child = Terminal(launch, env)
        try:
            child.wait('Submit message:')
            child.send('one\rcafé猫!'.encode() + b'\x1b[D\x7f' + ' ✓'.encode() + b'\x1b')
            child.wait('[Esc armed')
            child.send(b'\r'); child.done(); child.assert_restored()
            traj = json.loads((root / 'last_mini_run.traj.json').read_text())
            assert traj['messages'][1]['content'] == 'one\ncafé ✓!'
            print('PASS multiline UTF-8 edit: cursor and backspace preserve exact task')
        finally:
            child.close()


def frontend_probes():
    binary = probe_binary()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        env = synthetic_env(root)
        (root / 'README.md').write_text('A synthetic calculator with addition and subtraction.\n')
        config = root / 'config.yaml'
        output = root / 'trajectory.json'
        answer = 'This synthetic repository implements calculator addition and subtraction.'
        args = [binary, '-c', str(config), '-t', 'Summarize this repository without modifying files.', '-o', str(output)]
        finish = 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT'

        def fixture(replies):
            config.write_text(json.dumps({
                'agent': {'system_template': 'Synthetic frontend fixture.',
                          'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': True},
                'model': {'model_class': 'deterministic', 'model_name': 'fixture', 'outputs': [
                    {'content': f'{content}\n```mswea_bash_command\n{command}\n```'}
                    for content, command in replies
                ]},
            }))

        for flags, submission in [((), ''), (('--no-tui',), 'done\n')]:
            fixture([('I will read the repository.', 'cat README.md'),
                     (answer, finish + ('; echo done' if submission else ''))])
            child = Terminal(args + list(flags), env)
            try:
                child.wait('Enter to confirm')
                assert b'\x1b[?1049h' not in child.output, 'plain frontend entered alternate screen'
                prompt_end = len(child.output)
                child.send(b'\r')
                child.wait('Enter to confirm', since=prompt_end)
                child.wait(answer)
                approval = child.output[prompt_end:].decode(errors='replace')
                assert approval.index(answer) < approval.index('Enter to confirm')
                child.send(b'\r')
                child.wait('Agent wants to finish')
                before_finish = child.output.decode(errors='replace')
                assert before_finish.index(answer) < before_finish.index('Agent wants to finish')
                if submission:
                    assert 'Submission:' in before_finish, 'user must see the result before deciding whether to continue'
                child.send(b'\r')
                transcript = child.done()
                child.assert_restored()
                clean = re.sub(r'\x1b\[[0-?]*[ -/]*[@-~]', '', transcript)
                assert answer in transcript
                assert '\x1b[?1049h' not in transcript
                # A transient status line must never accumulate in scrollback.
                assert 'Waiting for the LM' not in clean
                # Readable header and exactly-once command/output rendering.
                assert 'step 1 · $' in clean
                assert clean.count('$ cat README.md') == 1
                assert '<returncode>' not in clean and '"returncode"' not in clean
                data = json.loads(output.read_text())
                assert data['info']['exit_status'] == 'Submitted'
                assert data['info']['submission'] == submission, data['info']
                assert data['info']['model_stats']['api_calls'] == 2, 'frontend must not request an extra summary'
                assert (root / 'README.md').read_text() == 'A synthetic calculator with addition and subtraction.\n'
                print(f'PASS plain PTY {flags}: answer before finish, submission={submission!r}, scrollback preserved')
            finally:
                child.close()

        # Text on a Ledger card is feedback, not a sequence of shortcuts.
        marker = root / 'rejected-command-ran'
        fixture([('Must not execute.', f'touch {marker}'), ('Finished.', finish)])
        child = Terminal(args + ['--tui'], env)
        try:
            child.wait('[Enter] run')
            start = len(child.output)
            child.send(b'no thanks\r')
            child.wait('[Enter] run', since=start)
            child.send(b'\r')
            child.wait('Agent wants to finish')
            child.send(b'\r')
            child.done()
            assert not marker.exists(), 'Ledger executed a rejected action'
            messages = json.loads(output.read_text())['messages']
            assert any(m.get('extra', {}).get('interrupt_type') == 'UserRejection'
                       and m['content'].endswith('no thanks') for m in messages)
            child.assert_restored()
        finally:
            child.close()

        original, edited = 'echo original-command', 'echo edited-command'
        fixture([('Inspect the fixture.', original), ('Finished.', finish)])
        child = Terminal(args + ['--tui'], env)
        try:
            child.wait('[Enter] run')
            assert b'\x1b[?1049h' in child.output, '--tui must enter alternate screen'
            # Approval is text entry by default; Tab explicitly opts into shortcuts.
            child.send(b'\t')
            child.wait('shortcut mode')
            child.send(b'e')
            child.wait('[Enter] save & run')
            edit_end = len(child.output)
            child.send(b'\x7f' * len(original) + edited.encode() + b'\r')
            # Saving the edit authorizes that action only. The submission is a separate action.
            child.wait('[Enter] run', since=edit_end)
            child.send(b'\r')
            child.wait('Agent wants to finish', since=edit_end)  # Shared line prompt.
            child.send(b'\r')
            transcript = child.done()
            child.assert_restored()
            assert '\x1b[?1049l' in transcript
            data = json.loads(output.read_text())
            assert data['info']['exit_status'] == 'Submitted'
            assert data['messages'][2]['extra']['actions'][0]['command'] == edited
            assert original not in json.dumps(data['messages'])
            assert any('edited-command' in m.get('extra', {}).get('raw_output', '') for m in data['messages'])
            print('PASS explicit Ledger PTY: edit executes and saves edited action; terminal restored')
        finally:
            child.close()

        # Nothing after the card's right edge may be approved sight unseen.
        suffix = 'TAIL_MUST_BE_VISIBLE'
        oversized = "echo '" + ('x' * 180) + suffix + "'"
        fixture([('Long command.', oversized), ('Finished.', finish)])
        child = Terminal(args + ['--tui'], env)
        try:
            child.wait('pending command')
            child.wait(suffix)  # Wrapped second row, no silent plain fallback.
            assert b'Execute 1 action(s)?' not in child.output
            assert suffix.encode() in child.output
            child.send(b'reject long command\r')
            child.wait('[Enter] run'); child.send(b'\r')
            child.wait('Agent wants to finish'); child.send(b'\r')
            child.done(); child.assert_restored()
            assert 'UserRejection' in output.read_text()
        finally:
            child.close()

        # A multi-action approval cannot fit a fixed card. The fallback lists
        # the real actions separately, even if one contains a display delimiter.
        marker = root / 'rejected-batch-ran'
        batch = ["echo '1 action(s): left ; right'", f'touch {marker}']
        fixture([('Batch.', 'true'), ('Finished.', finish)])
        settings = json.loads(config.read_text())
        settings['model']['outputs'][0] = {'role': 'assistant', 'content': None,
            'extra': {'actions': [{'command': cmd} for cmd in batch]}}
        config.write_text(json.dumps(settings))
        child = Terminal(args + ['--tui'], env)
        try:
            child.wait('Execute 2 action(s)?')
            preview = re.sub(rb'\x1b\[[0-?]*[ -/]*[@-~]', b'', child.output).decode(errors='replace')
            assert all(('$ ' + cmd) in preview for cmd in batch), preview
            child.send(b'no thanks\r')
            child.wait('[Enter] run')
            child.send(b'\r')
            child.wait('Agent wants to finish')
            child.send(b'\r')
            child.done(); child.assert_restored()
            assert not marker.exists()
            assert 'UserRejection' in output.read_text()
            print('PASS Ledger batch: all actions visible and none executed after rejection')
        finally:
            child.close()

        for flags in ([], ['--tui']):
            fixture([('Must await approval.', 'echo must-not-run'), ('Finished.', finish)])
            child = Terminal(args + flags, env)
            try:
                child.wait('[Enter] run' if flags else 'Enter to confirm')
                child.send(b'\x03')
                child.wait('Interrupted. Type a comment/command')
                interrupt_end = len(child.output)
                child.send(b'continue\r')
                child.wait('[Enter] run' if flags else 'Enter to confirm', since=interrupt_end)
                child.send(b'\r')
                child.wait('Agent wants to finish')
                child.send(b'\r')
                child.done()
                child.assert_restored()
                data = json.loads(output.read_text())
                assert not any('must-not-run' in m.get('extra', {}).get('raw_output', '') for m in data['messages'])
                print(f'PASS interrupt PTY {flags}: unapproved command skipped; terminal restored')
            finally:
                child.close()

        fixture([('Read the fixture.', 'cat README.md'), (answer, finish)])
        for label, piped_args in [('interactive --tui', args + ['--tui']),
                                  ('run --tui', [binary, 'run'] + args[1:] + ['--tui'])]:
            piped = subprocess.run(piped_args, input='\n\n\n', cwd=root, env=env,
                                   capture_output=True, text=True, timeout=15)
            transcript = piped.stdout + piped.stderr
            assert piped.returncode == 0, transcript
            assert 'Enter to confirm' in transcript and answer in transcript
            assert '\x1b[?1049h' not in transcript
            assert '\x1b[' not in piped.stdout, 'piped stdout must not contain escape codes'
            assert 'Waiting for the LM' not in transcript
            assert json.loads(output.read_text())['info']['exit_status'] == 'Submitted'
            print(f'PASS piped {label}: plain approval and finish fallback')


def model_switch_probe():
    """Switch at approval without running it; next request carries old history."""
    class Catalog(Provider):
        def do_GET(self):
            assert self.path == '/models' and not self.headers.get('Authorization')
            body = json.dumps({'data': [
                {'id': model, 'name': name, 'architecture': {'output_modalities': ['text']},
                 'supported_parameters': ['tools']}
                for model, name in [('demo/first', 'First fixture'), ('openrouter/auto', 'Jackfruit')]
            ]}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers(); self.wfile.write(body)

    with tempfile.TemporaryDirectory() as directory, http.server.ThreadingHTTPServer(('127.0.0.1', 0), Catalog) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        root = Path(directory)
        base = f'http://127.0.0.1:{server.server_port}'
        env = synthetic_env(root) | {'BASHCRAB_OPENROUTER_CATALOG_URL': base + '/models',
                                     'OPENROUTER_API_BASE': base, 'HTTPS_PROXY': 'http://127.0.0.1:1',
                                     'NO_PROXY': '127.0.0.1,localhost'}
        for flags, prompt in [([], 'Enter to confirm'), (['--tui'], '[Enter] run')]:
            marker = root / 'executed'
            marker.unlink(missing_ok=True)
            cmd = 'touch executed; echo original-observation'
            server.commands = [cmd, 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT']
            server.requests = []
            child = Terminal([probe_binary(), *flags, '-m', 'openrouter/demo/first', '-t', 'original-task'], env)
            try:
                end = child.wait(prompt)
                child.send(b'/model\r')
                catalog = child.wait('openrouter/auto', since=end)
                child.send(b'jackfruit\r')
                child.wait(prompt, since=catalog)
                assert not marker.exists() and len(server.requests) == 1
                assert 'openrouter/openrouter/auto' in (root / '.env').read_text()
                end = len(child.output)
                child.send(b'\r')
                child.wait(prompt, since=end)
                end = len(child.output)
                finish_prompt = 'Agent wants to finish' if flags else '> '
                child.send(b'\r'); end = child.wait(finish_prompt, since=end)
                child.send(b'/model\r'); end = child.wait('openrouter/auto', since=end)
                child.send(b'\x1b'); child.wait(finish_prompt, since=end)
                assert 'openrouter/openrouter/auto' in (root / '.env').read_text()
                child.send(b'\r'); child.done(); child.assert_restored()
                assert marker.exists()
                assert [r['model'] for r in server.requests] == ['demo/first', 'openrouter/auto']
                history = json.dumps(server.requests[-1]['messages'])
                assert 'original-task' in history and 'original-observation' in history and '/model' not in history
            finally:
                child.close()
        server.shutdown()
        print('PASS /model in plain and Ledger: persistent selection, same pending approval and history')


def yolo_progress_probe():
    """--tui -y must show permanent live status and ordered commands/output."""
    binary = probe_binary()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
        server.requests = []
        server.commands = []
        server.delay = 1.2
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = synthetic_env(root)
        config = root / 'config.yaml'
        output = root / 'trajectory.json'
        marker = root / 'first-command-running'
        first = f'touch {marker}; sleep 1; echo first-command-output'
        second = 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo second-command-output'
        server.commands = [first, second]
        config.write_text(json.dumps({
            'agent': {'system_template': 'test', 'instance_template': '{{task}}',
                      'cost_limit': 0, 'confirm_exit': True},
            'model': {'model_class': 'openrouter_textbased', 'model_name': 'openai/gpt-4o',
                      'api_key': 'synthetic',
                      'base_url': f'http://127.0.0.1:{server.server_port}'},
        }))
        child = Terminal([binary, '-c', str(config), '-t', 'test', '-y', '--tui',
                          '-o', str(output)], env)
        try:
            child.wait('thinking')
            # The provider is deliberately delayed: the status is live, not post-response.
            assert not marker.exists()
            assert b'$ ' + first.encode() not in child.output
            child.wait('$ ' + first)
            deadline = time.monotonic() + 15
            while not marker.exists():
                assert child.process.poll() is None, child.output.decode(errors='replace')
                assert time.monotonic() < deadline, 'first command never started'
                time.sleep(.02)
            # The command is still running; the display already names it, output comes later.
            assert '  first-command-output' not in child.output.decode(errors='replace')
            child.wait('  first-command-output')
            child.wait('$ ' + second)
            child.wait('Agent wants to finish')
            transcript = child.output.decode(errors='replace')
            clean = re.sub(r'\x1b\[[0-?]*[ -/]*[@-~]', '', transcript)
            assert '\x1b[?1049h' not in transcript, 'YOLO progress must stay in scrollback'
            # The status is transient and erased; commands/output appear once, in order.
            assert 'Waiting for the LM' not in clean
            assert clean.count('$ ' + first) == 1
            assert clean.count('  first-command-output') == 1
            assert clean.index('$ ' + first) < clean.index('  first-command-output')
            assert clean.index('  first-command-output') < clean.index('$ ' + second)
            submitted_answer = 'Submission:\r\nsecond-command-output'
            assert clean.index('$ ' + second) < clean.index(submitted_answer)
            assert clean.index(submitted_answer) < clean.index('Agent wants to finish')
            child.send(b'\r')
            transcript = child.done()
            child.assert_restored()
            data = json.loads(output.read_text())
            assert data['info']['exit_status'] == 'Submitted'
            assert data['info']['model_stats']['api_calls'] == 2, data['info']
            print('PASS Ledger --tui -y PTY: live wait/run status, both commands and output before finish; restored')
        finally:
            child.close()
            server.shutdown()


def run():
    binary = probe_binary()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = synthetic_env(root)
        config = root / 'config.yaml'
        output = root / 'trajectory.json'
        marker = root / 'running'
        finish = 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done'
        def launch(commands, *, plain=False, cost=0, confirm_exit=False, yolo=True, model_class="openrouter_textbased"):
            server.commands = list(commands)
            server.cost = .1
            config.write_text(json.dumps({'agent': {'system_template':'test', 'instance_template':'{{task}}', 'cost_limit':cost, 'confirm_exit':confirm_exit},
                'model': {'model_class':model_class, 'model_name':'openai/gpt-4o', 'api_key':'synthetic', 'base_url':f'http://127.0.0.1:{server.server_port}'}}))
            args = [binary, '-c', str(config), '-t', 'test', '-o', str(output)]
            if yolo: args += ['-y']
            args += ['--no-tui'] if plain else ['--tui']
            return Terminal(args, env)
        results = []
        try:
            # Exercise BOTH frontends with a real controlling terminal, including
            # raw-mode Ctrl+C in the explicit Ledger confirmation card.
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
                            child.wait('Submit message:', since=prompt_end)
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
                child.wait('[Enter] run'); child.send(b'\t')
                child.wait('shortcut mode'); child.send(b'e')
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
    parser = argparse.ArgumentParser()
    parser.add_argument('--frontend-only', action='store_true')
    frontend_only = parser.parse_args().frontend_only
    task_typing_probe()
    frontend_probes()
    model_switch_probe()
    yolo_progress_probe()
    if not frontend_only:
        run()
