#!/usr/bin/env python3
"""Same-runner release CLI benchmark; synthetic deterministic model, piped output."""
import json
import os
from pathlib import Path
import statistics
import shutil
import subprocess
import sys
import tempfile
import time

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    env = dict(os.environ, HOME=tmp, BASHCRAB_GLOBAL_CONFIG_DIR=tmp, NO_COLOR='1', TERM='dumb')
    helpers = root / 'helpers'
    helpers.mkdir()
    for name in ('uname', 'tput'):
        executable = shutil.which(name)
        wrapper = helpers / name
        wrapper.write_text(f'#!/bin/sh\nprintf "%s\\n" "{name}" >> "$HELPER_LOG"\nexec {executable} "$@"\n')
        wrapper.chmod(0o755)
    helper_env = dict(env, PATH=str(helpers) + os.pathsep + env['PATH'])
    helper_env['HELPER_LOG'] = str(root / 'helper-calls')
    print('| calls | baseline ms/step | candidate ms/step | saved ms/step |')
    print('|---:|---:|---:|---:|')
    for count in (20, 100):
        config = root / 'config.yaml'
        commands = ['true'] * (count - 1) + ['echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done']
        config.write_text(json.dumps({'agent': {'system_template': 'Synthetic benchmark', 'instance_template': '{{task}}', 'step_limit': 0, 'cost_limit': 0, 'confirm_exit': False}, 'model': {'model_class': 'deterministic', 'model_name': 'fixture', 'outputs': [{'content': '', 'extra': {'actions': [{'command': c}]}} for c in commands]}}))
        values = []
        for binary in sys.argv[1:]:
            samples = []
            for _ in range(5):
                start = time.perf_counter()
                subprocess.run([binary, '--no-tui', '-y', '-t', 'benchmark', '-c', str(config), '-o', str(root / 'traj.json')], env=env, cwd=tmp, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
                samples.append((time.perf_counter() - start) * 1000 / count)
            values.append(statistics.median(samples))
            subprocess.run([binary, '--no-tui', '-y', '-t', 'benchmark', '-c', str(config), '-o', str(root / 'traj.json')], env=helper_env, cwd=tmp, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
            counts = (root / 'helper-calls').read_text().splitlines() if (root / 'helper-calls').exists() else []
            print(f'helpers calls={count} binary={binary}: uname={counts.count("uname")} tput={counts.count("tput")} (one untimed run)', file=sys.stderr)
            (root / 'helper-calls').unlink(missing_ok=True)
        print(f'| {count} | {values[0]:.3f} | {values[1]:.3f} | {values[0]-values[1]:.3f} |', flush=True)
