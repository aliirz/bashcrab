#!/usr/bin/env python3
"""Run the real pinned mini CLI and bashcrab against the same synthetic provider.

No provider credentials/network: HTTP is bound to localhost. Run after cargo test
builds the binaries, with mini 04d809c installed in this Python environment.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time


class Provider(http.server.BaseHTTPRequestHandler):
    commands = []
    requests = []

    def do_POST(self):
        time.sleep(getattr(self.server, 'delay', 0))
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.server.requests.append(request)
        command = self.server.commands.pop(0)
        message = {'role': 'assistant', 'content': f'```mswea_bash_command\n{command}\n```'}
        if request.get('tools') and not getattr(self.server, 'text_only', False):
            message = {'role': 'assistant', 'content': None, 'tool_calls': [{'id': 'call_' + str(len(self.server.requests)), 'type': 'function', 'function': {'name': 'bash', 'arguments': json.dumps({'command': command})}}]}
        usage = {'prompt_tokens': 10, 'completion_tokens': 10, 'total_tokens': 20}
        if getattr(self.server, 'report_cost', True):
            usage['cost'] = getattr(self.server, 'cost', 0.1)
        body = json.dumps({
            'id': 'fixture', 'object': 'chat.completion', 'model': request['model'], 'created': 1,
            'choices': [{'index': 0, 'message': message, 'finish_reason': 'stop'}],
            'usage': usage,
        }).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def synthetic_env(root):
    # Allowlist process essentials: never inherit credentials, config paths or proxies.
    env = {k: os.environ[k] for k in ('PATH', 'LANG', 'LC_ALL', 'TMPDIR', 'SYSTEMROOT') if k in os.environ}
    env.update(HOME=str(root), USERPROFILE=str(root), XDG_CONFIG_HOME=str(root),
               XDG_CACHE_HOME=str(root), MSWEA_GLOBAL_CONFIG_DIR=str(root),
               BASHCRAB_GLOBAL_CONFIG_DIR=str(root), MSWEA_CONFIGURED='true',
               OPENROUTER_API_KEY='synthetic', MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT='1',
               TERM='xterm-256color', NO_COLOR='1')
    return env


def mini_entry():
    # Patch only transport URL: mini's OpenRouter client hardcodes production.
    from minisweagent.models.openrouter_model import OpenRouterModel
    original = OpenRouterModel.__init__

    def init(self, **kwargs):
        original(self, **kwargs)
        self._api_url = os.environ['PARITY_URL'] + '/chat/completions'

    OpenRouterModel.__init__ = init
    from minisweagent.run.mini import app
    sys.argv.pop(1)
    app()


def check_shipped_configs():
    from importlib.util import find_spec
    builtin_config_dir = Path(find_spec('minisweagent').origin).parent / 'config'
    shipped = Path(__file__).resolve().parents[1] / 'config'
    local = {p.relative_to(shipped) for p in shipped.rglob('*') if p.is_file()}
    oracle = {p.relative_to(builtin_config_dir) for p in builtin_config_dir.rglob('*')
              if p.is_file() and p.suffix in {'.yaml', '.tcss'}}
    assert local == oracle, (local - oracle, oracle - local)
    # Independent harness: default/mini/swebench workflows intentionally diverge from pinned mini.
    diverged = {'default.yaml', 'mini.yaml', 'mini_textbased.yaml', 'benchmarks/swebench.yaml'}
    changed = [str(name) for name in sorted(local)
               if str(name) not in diverged
               and (shipped / name).read_bytes() != (builtin_config_dir / name).read_bytes()]
    assert not changed, f'Shipped assets differ from pinned mini: {changed}'


def implicit_class_trajectories(binary, root, report_cost, cost_limit=None):
    # Despite its filename, pinned mini_textbased.yaml doesn't select a text parser.
    env = synthetic_env(root) | {'OPENAI_API_KEY': 'synthetic', 'LITELLM_LOCAL_MODEL_COST_MAP': 'True'}
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        server.text_only = True
        server.report_cost = report_cost  # Some OpenAI-compatible gateways report a dollar amount.
        base = f'http://127.0.0.1:{server.server_port}/v1'
        args = ['-c', 'mini_textbased.yaml', '-c', f'model.model_kwargs.api_base={base}',
                '-c', 'agent.instance_template={{task}}', '-m', 'openai/gpt-4o',
                '--agent-class', 'default', '-t', 'test', '-o', 'run.json']
        if cost_limit is not None:
            args += ['-l', str(cost_limit)]
        try:
            histories = []
            for cli in ([sys.executable, '-m', 'minisweagent.run.mini'], [str(binary)]):
                server.commands = ['echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT'] * 3
                server.requests = []
                output = root / 'run.json'
                output.unlink(missing_ok=True)
                run = subprocess.run(cli + args, cwd=root, env=env, text=True, capture_output=True, timeout=45)
                assert run.returncode == 0, run.stderr
                doc = json.loads(output.read_text())
                assert doc['info']['exit_status'] == 'RepeatedFormatError', doc['info']['exit_status']
                assert len(server.requests) == 3 and all(r.get('tools') for r in server.requests)
                histories.append(doc)
            return histories
        finally:
            server.shutdown()


def run_probes(binary):
    results = {}
    with tempfile.TemporaryDirectory() as root:
        root = Path(root)
        check_shipped_configs()
        for report_cost, cost_limit in ((False, None), (True, None), (True, 3.0)):
            mini, rust = implicit_class_trajectories(binary, root, report_cost, cost_limit)
            # Independent harness: timeout defaults/cap intentionally differ.
            rust['info']['config']['agent'].pop('max_command_timeout', None)
            if cost_limit is None:
                # Independent harness: bashcrab has no default cost limit (PARITY.md).
                assert mini['info']['config']['agent']['cost_limit'] == 3.0
                assert rust['info']['config']['agent']['cost_limit'] == 0.0
                rust['info']['config']['agent']['cost_limit'] = 3.0
            else:
                assert rust['info']['config']['agent']['cost_limit'] == cost_limit
            rust['info']['config']['environment']['timeout'] = mini['info']['config']['environment']['timeout']
            assert mini == rust, f'Implicit model class trajectories differ (usage.cost={report_cost})'
        for implementation in ('mini', 'bashcrab'):
            directory = root / implementation
            directory.mkdir()
            env = synthetic_env(directory)
            env['TERM'] = 'dumb'
            prefix = [sys.executable, str(Path(__file__).resolve()), '--mini-entry'] if implementation == 'mini' else [str(binary)]
            help_run = subprocess.run(prefix + ['--help'], cwd=directory, env={**env, 'PARITY_URL': 'http://127.0.0.1:1'}, capture_output=True, text=True, timeout=30)
            help_text = help_run.stdout + help_run.stderr
            assert help_run.returncode == 0, help_text
            assert help_text.index('Loading global config from') < help_text.index('Usage'), help_text
            assert 'Task/problem statement' in help_text
            assert 'Building agent config' not in help_text

            config_prefix = [sys.executable, '-m', 'minisweagent.run.utilities.config'] if implementation == 'mini' else [str(binary.with_name('bashcrab-extra')), 'config']
            config_env = {**env, 'MSWEA_SILENT_STARTUP': '1'}
            setup = subprocess.run(config_prefix + ['setup'], input='openai/test\n\n', cwd=directory, env=config_env, capture_output=True, text=True, timeout=30)
            assert setup.returncode == 0, setup.stdout + setup.stderr
            dotenv = (directory / '.env').read_text()
            assert dotenv == "MSWEA_MODEL_NAME='openai/test'\nMSWEA_CONFIGURED='true'\n", dotenv
            for command in (['set', 'PARITY_VALUE', "it's quoted"], ['unset', 'PARITY_VALUE']):
                operation = subprocess.run(config_prefix + command, cwd=directory, env=config_env, capture_output=True, text=True, timeout=30)
                assert operation.returncode == 0, operation.stderr
                assert not operation.stdout and not operation.stderr, (operation.stdout, operation.stderr)
            assert (directory / '.env').read_text() == dotenv

            # Typer derives the hello_world label from the task argument name.
            hello = [sys.executable, '-m', 'minisweagent.run.hello_world'] if implementation == 'mini' else [str(binary.parent / 'examples' / 'hello_world')]
            hello_run = subprocess.run(hello, input='', cwd=directory, env=env, capture_output=True, text=True, timeout=30)
            hello_text = hello_run.stdout + hello_run.stderr
            assert 'Task:' in hello_text, hello_text
            assert 'Aborted.' in hello_text, hello_text

            server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
            server.commands = []
            server.requests = []
            threading.Thread(target=server.serve_forever, daemon=True).start()
            url = f'http://127.0.0.1:{server.server_port}'
            env['PARITY_URL'] = url
            config = directory / 'config.yaml'
            config.write_text(json.dumps({
                'agent': {'system_template': 'You are a test agent.', 'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': False},
                'model': {'model_class': 'openrouter_textbased', 'model_name': 'test/mock', 'base_url': url},
            }))
            output = directory / 'trajectory.json'
            args = prefix + ['-c', str(config), '-t', 'test', '-y', '--exit-immediately', '-o', str(output)]
            marker = directory / 'running'
            pidfile = directory / 'pid'
            server.commands = ['echo previous-action-output', f'echo $$ > {pidfile}; echo partial-output; touch {marker}; sleep 20', 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done']
            from cli_review_probe import Terminal
            terminal = Terminal(args, env)
            child = terminal.process
            started = time.monotonic()
            try:
                deadline = started + 20
                while not marker.exists():
                    if child.poll() is not None:
                        raise AssertionError(terminal.output.decode(errors='replace'))
                    assert time.monotonic() < deadline, 'command never started'
                    time.sleep(0.02)
                interrupted_at = time.monotonic()
                child.send_signal(signal.SIGINT)
                terminal.wait('Interrupted.')
                terminal.send(b'continue\r')
                transcript = terminal.done()
                elapsed = time.monotonic() - interrupted_at
                assert child.returncode == 0, transcript
                data = json.loads(output.read_text())
                assert data['info']['exit_status'] == 'Submitted', transcript
                assert data['info']['model_stats']['api_calls'] == 3, data['info']
                assert data['info']['config']['agent_type'] == 'minisweagent.agents.interactive.InteractiveAgent'
                contents = '\n'.join(str(m.get('content', '')) for m in data['messages'])
                assert 'Interrupted by user: continue' in contents, contents
                assert 'previous-action-output' in contents
                assert 'Interrupted. Type a comment/command' in transcript, transcript
                assert elapsed < 5, elapsed
                pid = int(pidfile.read_text())
                try:
                    os.killpg(pid, 0)
                    child_group_alive = True
                except ProcessLookupError:
                    child_group_alive = False
                if implementation == 'bashcrab':
                    assert not child_group_alive, 'interrupted command group survived'
                    assert not any('partial-output' in str(m.get('content', '')) and m.get('role') == 'user' for m in data['messages'])
                assert not any(m.get('extra', {}).get('exception_info') == 'action was not executed' for m in data['messages']), data['messages']
                assert len(data['messages']) == 8, data['messages']
                results[implementation] = {'interrupt_seconds': round(elapsed, 3), 'exit': child.returncode, 'api_calls': 3, 'command_group_alive_after_interrupt': child_group_alive}
                server.cost = 3.0
                server.commands = ['echo limit-probe', 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done']
                config_data = json.loads(config.read_text())
                config_data['agent']['cost_limit'] = 3.0
                config.write_text(json.dumps(config_data))
                limit_terminal = Terminal(args, env)
                try:
                    limit_terminal.wait('New step limit:'); limit_terminal.send(b'0\r')
                    limit_terminal.wait('New cost limit:'); limit_terminal.send(b'0\r')
                    limit_text = limit_terminal.done()
                    assert 'Limits: 0 steps, $3.0.' in limit_text, limit_text
                    assert 'Current spend: 1 steps, $3.00.' in limit_text, limit_text
                    assert 'New step limit:' in limit_text and 'New cost limit:' in limit_text
                    results[implementation]['yolo_tty_limits'] = 'passed'
                    server.cost = 0.1
                    server.commands = ['echo model-command', 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done']
                    config_data['agent'].update(mode='human', cost_limit=0)
                    config.write_text(json.dumps(config_data))
                    human = subprocess.run([arg for arg in args if arg != '-y'], input='echo human-command\n/y\n', cwd=directory, env=env, capture_output=True, text=True, timeout=15)
                    assert human.returncode == 0, human.stdout + human.stderr
                    human_data = json.loads(output.read_text())
                    assert human_data['info']['model_stats']['api_calls'] == 2, human_data['info']
                    assert any(m.get('role') == 'user' and 'User command: \n```bash\necho human-command\n```' == m.get('content') for m in human_data['messages'])
                    results[implementation]['human_mode_api_calls'] = 2

                finally:
                    limit_terminal.close()
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
                terminal.close()
                if pidfile.exists():
                    try:
                        os.killpg(int(pidfile.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                server.shutdown()
        print(json.dumps(results, indent=2))


if __name__ == '__main__':
    if '--mini-entry' in sys.argv:
        mini_entry()
    else:
        parser = argparse.ArgumentParser()
        parser.add_argument('--binary', type=Path, default=Path('target/debug/bashcrab'))
        run_probes(parser.parse_args().binary.resolve())
