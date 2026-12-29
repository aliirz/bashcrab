#!/usr/bin/env python3
"""Controlling PTY + synthetic model: the inline live region does not flicker."""
import fcntl
import http.server
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import termios
import threading
import time
import unicodedata
from cli_parity_probe import synthetic_env
from cli_review_probe import Terminal, probe_binary

BEGIN, END = '\x1b[?2026h', '\x1b[?2026l'
TOKEN = re.compile(r'\x1b\[([0-?]*)[ -/]*([@-~])|(.)', re.S)
ACTIVITY = re.compile(r'^\S \d+s · ')


class Model(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        time.sleep(self.server.delay)
        command = self.server.commands.pop(0) if self.server.commands else None
        message = {'role': 'assistant', 'content': self.server.answer}
        if command:
            message = {'role': 'assistant', 'content': 'Checking.', 'tool_calls': [
                {'id': str(len(command)) + str(time.monotonic_ns()), 'type': 'function', 'function': {
                    'name': 'bash', 'arguments': json.dumps({'command': command})}}]}
        body = json.dumps({'id': 'fixture', 'object': 'chat.completion', 'created': 1,
            'model': request['model'], 'choices': [{'index': 0, 'message': message, 'finish_reason': 'stop'}],
            'usage': {'prompt_tokens': 10, 'completion_tokens': 5, 'total_tokens': 15, 'cost': 0}}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)

    def log_message(self, *_):
        pass


class Screen:
    """Minimal VT screen with xterm pending-wrap behaviour."""
    def __init__(self, rows, cols):
        self.rows, self.cols = rows, cols
        self.grid = [[' '] * cols for _ in range(rows)]
        self.y = self.x = 0
        self.wrap = False
        self.written = set()

    def linefeed(self):
        if self.y == self.rows - 1:
            self.grid.pop(0); self.grid.append([' '] * self.cols)
            self.written = {r - 1 for r in self.written}
        else:
            self.y += 1

    def feed(self, text):
        for m in TOKEN.finditer(text):
            arg, cmd, ch = m.groups()
            if cmd:
                if cmd == 'm' or arg.startswith('?'):
                    continue
                n = int(arg or 1)
                self.wrap = False
                if cmd == 'A': self.y = max(0, self.y - n)
                elif cmd == 'B': self.y = min(self.rows - 1, self.y + n)
                elif cmd == 'C': self.x = min(self.cols - 1, self.x + n)
                elif cmd == 'K':
                    assert arg == '', f'unexpected erase {m.group()!r}'
                    self.grid[self.y][self.x:] = [' '] * (self.cols - self.x)
                    self.written.add(self.y)
                elif cmd == 'J':
                    assert arg == ''
                    self.grid[self.y][self.x:] = [' '] * (self.cols - self.x)
                    for r in range(self.y + 1, self.rows): self.grid[r] = [' '] * self.cols
                else:
                    raise AssertionError(f'unexpected control {m.group()!r}')
            elif ch == '\r':
                self.x = 0; self.wrap = False
            elif ch == '\n':
                self.wrap = False; self.linefeed()
            else:
                w = 0 if unicodedata.combining(ch) else 2 if unicodedata.east_asian_width(ch) in 'WF' else 1
                if not w:
                    continue
                if self.wrap or self.x + w > self.cols:
                    self.x = 0; self.wrap = False; self.linefeed()
                self.grid[self.y][self.x] = ch
                if w == 2: self.grid[self.y][self.x + 1] = ''
                self.written.add(self.y)
                if self.x + w >= self.cols:
                    self.x = self.cols - 1; self.wrap = True
                else:
                    self.x += w

    def lines(self):
        return [''.join(r).rstrip() for r in self.grid]


def split(data):
    """Return (outside_before, frame) pairs for complete frames."""
    text = data.decode(errors='replace')
    parts, pos = [], 0
    while (start := text.find(BEGIN, pos)) >= 0 and (end := text.find(END, start)) >= 0:
        parts.append((text[pos:start], text[start + len(BEGIN):end]))
        pos = end + len(END)
    return parts, text[pos:]


def region(screen):
    lines = screen.lines()
    prompt = screen.y
    assert lines[prompt].startswith('›'), '\n'.join(lines)
    assert lines[prompt - 1].startswith('─') and lines[prompt + 1].startswith('─'), '\n'.join(lines)
    bottom = max(i for i, l in enumerate(lines) if l)
    return prompt - 2, bottom - (prompt - 2) + 1, lines[prompt - 2]


def wait_for(child, check, what):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(.02)
    raise AssertionError(f'{what}: {child.output.decode(errors="replace")}')


def run():
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        env = synthetic_env(root) | {'OPENAI_API_KEY': 'synthetic', 'MSWEA_COST_TRACKING': 'ignore_errors'}
        env.pop('NO_COLOR')
        base = [probe_binary(), '-m', 'openai/synthetic', '--base-url', f'http://127.0.0.1:{server.server_port}',
                '-o', str(root / 't.json'), '-l', '0', '-y', '-t', 'flicker fixture']

        def serve(commands, delay=0, answer='Synthetic answer complete.'):
            server.commands, server.delay, server.answer = list(commands), delay, answer

        # query -> command -> query -> command -> query -> idle
        serve(['sleep 1.2; seq 1 30', 'sleep 0.6; printf second'], delay=1.0)
        child = Terminal(base, env, rows=20, columns=90)
        try:
            wait_for(child, lambda: 'Ask bashcrab to do something'.encode() in child.output
                     and child.output.endswith(END.encode()), 'idle prompt')
            live = child.output
            frames, rest = split(live)
            assert frames and not rest
            assert 'Waiting for model' in frames[0][1], 'first frame must already be the working frame'
            assert live.count(b'\x1b[?2004h') == 1 and b'\x1b[?2004l' not in live, 'editor was torn down'
            screen = Screen(20, 90)
            heights, phases, ticks = set(), [], 0
            previous = None
            for i, (outside, frame) in enumerate(frames):
                # (b) nothing is drawn outside a synchronized frame.
                if i:
                    assert outside == '', f'output outside a frame: {outside!r}'
                else:
                    assert '\x1b[?25' not in outside
                    screen.feed(outside)
                assert frame.startswith('\x1b[?25l') and frame.endswith('\x1b[?25h'), repr(frame)
                # (a) no erase of the region, and the region is whole after every frame.
                assert '\x1b[J' not in frame and '\x1b[2K' not in frame and '\x1b[0J' not in frame
                assert not re.search(r'\r\x1b\[K[^\r\x1b]', frame), 'cleared before painting'
                screen.written = set()
                screen.feed(frame)
                top, height, activity = region(screen)
                assert 'Ask bashcrab' in screen.lines()[screen.y] and screen.x == 2
                heights.add(height)
                phase = ACTIVITY.sub('', activity)
                if phase and (not phases or phases[-1] != phase):
                    phases.append(phase)
                # (c) a spinner tick rewrites only the activity row (and the clock row once a second).
                if previous == (top, phase) and phase and '\r\n' not in frame:
                    assert top in screen.written and screen.written <= {top, top + height - 1}, repr(frame)
                    assert 'Ask bashcrab' not in frame and '─' not in frame
                    ticks += 1
                previous = (top, phase)
            assert len(phases) == 5, phases
            assert [p.startswith('Waiting for model') for p in phases] == [True, False, True, False, True], phases
            assert ticks >= 4, ticks
            # (d) stable height.
            assert heights == {6}, heights
            mark = len(child.output)
            time.sleep(.6)
            assert len(child.output) == mark, 'idle prompt wrote output'
            child.send(b'\x04'); child.done(); child.assert_restored()
            out = child.output.decode()
            assert out.count(BEGIN) == out.count(END)
            assert out.rfind('\x1b[?25h') > out.rfind('\x1b[?25l') and '\x1b[?2004l' in out
        finally:
            child.close()
        print('PASS live region persists across phases, frames are synchronized, ticks are partial, height is stable')

        # Wrapped, exact-width, wide and tabbed lines leave no stale cells.
        cols = 60
        serve([])
        task = '\n'.join(['F' * (cols - 2), 'L' * 150, 'a' + '猫' * 70, 'b\tTABBED', 'end'])
        child = Terminal(base, env, rows=40, columns=cols)
        try:
            idle = 'Ask bashcrab to do something'.encode()
            wait_for(child, lambda: idle in child.output, 'idle prompt')
            mark = len(child.output)
            child.send(b'\x1b[200~' + task.encode() + b'\x1b[201~\r')
            wait_for(child, lambda: b'complete.' in child.output[mark:]
                     and idle in child.output[child.output.rfind(b'complete.'):]
                     and child.output.endswith(END.encode()), 'second idle prompt')
            screen = Screen(40, cols)
            for outside, frame in split(child.output)[0]:
                screen.feed(outside + frame)
            top, _, _ = region(screen)
            above = screen.lines()[:top]
            joined = ''.join(above)
            assert '› ' + 'F' * (cols - 2) in above and '│ b    TABBED' in above, '\n'.join(above)
            assert 'F' * (cols - 2) in joined and 'L' * 150 in joined.replace(' ', ''), '\n'.join(above)
            assert joined.count('猫') == 70, '\n'.join(above)
            assert '─' not in joined and 'Ask bashcrab' not in joined and 'tokens' not in joined, '\n'.join(above)
            # Resize: one full redraw, and the cursor returns to the prompt.
            mark = len(child.output)
            fcntl.ioctl(child.master, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 70, 0, 0))
            wait_for(child, lambda: b'\x1b[J' in child.output[mark:] and child.output.endswith(END.encode()), 'resize')
            assert ('─' * 69).encode() in child.output[mark:]
            child.send(b'abc')
            wait_for(child, lambda: child.output.endswith(b'\r\x1b[5C\x1b[?25h' + END.encode()), 'cursor')
            child.send(b'\x15\x04'); child.done(); child.assert_restored()
        finally:
            child.close()
        print('PASS wrapped transcript lines stay clean, resize redraws, cursor follows typing')

        # Plain and piped paths never get frame codes.
        done = ['echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT']
        serve(done)
        child = Terminal([base[0], 'run'] + base[1:] + ['--exit-immediately'], env)
        try:
            child.done(); child.assert_restored()
            for code in (b'2026', b'\x1b[?25', b'\x1b[?2004'):
                assert code not in child.output, code
        finally:
            child.close()
        for extra in ({}, {'NO_COLOR': '1'}):
            serve(done)
            result = subprocess.run(base + ['--exit-immediately'], env=env | extra, cwd=root,
                                    stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
            assert result.returncode == 0, result.stderr
            assert b'\x1b' not in result.stdout + result.stderr
        print('PASS plain and piped runs emit no synchronized-output or cursor codes')
    server.shutdown()


if __name__ == '__main__':
    run()
