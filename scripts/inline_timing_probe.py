#!/usr/bin/env python3
"""Synthetic controlling-PTY comparison: startup to HTTP and 10 local tool steps."""
import argparse
import http.server
import json
from pathlib import Path
import statistics
import tempfile
import threading
import time
from cli_parity_probe import Provider, synthetic_env
from cli_review_probe import Terminal


class TimedProvider(Provider):
    def do_POST(self):
        self.server.times.append(time.perf_counter())
        super().do_POST()


def measure(binary, server):
    samples = []
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        env = synthetic_env(root) | {'OPENAI_API_KEY': 'synthetic', 'MSWEA_COST_TRACKING': 'ignore_errors'}
        for _ in range(7):
            server.commands = ['printf x'] * 10 + ['echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT']
            server.times = []; server.requests = []
            start = time.perf_counter()
            child = Terminal([binary, '-m', 'openai/synthetic', '--base-url',
                f'http://127.0.0.1:{server.server_port}', '-t', 'Synthetic timing', '-y',
                '--exit-immediately', '-l', '0', '-o', str(root / 'run.json')], env)
            try:
                child.done(); child.assert_restored()
                end = time.perf_counter()
                assert len(server.requests) == 11
                samples.append({'startup_ms': (server.times[0] - start) * 1000,
                    'step_ms': (server.times[-1] - server.times[0]) * 100,
                    'total_ms': (end - start) * 1000})
            finally: child.close()
    return {key: round(statistics.median(s[key] for s in samples[1:]), 3) for key in samples[0]}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(); parser.add_argument('--before', required=True); parser.add_argument('--after', required=True)
    args = parser.parse_args()
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), TimedProvider)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        print(json.dumps({'synthetic_debug_build_medians': {
            'before_74ea9f3': measure(str(Path(args.before).resolve()), server),
            'after': measure(str(Path(args.after).resolve()), server)}}, indent=2))
    finally: server.shutdown()
