#!/usr/bin/env python3
"""Record real bashcrab sessions for the site (casts + stills + clips).

Each shot runs the built binary in a PTY inside a throwaway HOME with the
tinyslug demo repo (scripts/site-captures/tinyslug). Output is recorded with
real timestamps as an asciicast v2 file. The only edit is time: intervals
where bashcrab shows its "thinking" spinner are sped up (see trim_waits).
The model output is never scripted or edited.

Env:
  BASHCRAB_BIN       path to the bashcrab binary (required)
  CAPTURE_OUT        output dir for raw casts (default: ./media-raw)
  CAPTURE_PYTHON_BIN dir with python3/pytest for the demo repo
  OPENROUTER_API_KEY read from the environment only; never written anywhere.
"""
from __future__ import annotations

import fcntl
import json
import os
from pathlib import Path
import pty
import re
import shutil
import signal
import struct
import subprocess
import sys
import termios
import threading
import time

import pyte

HERE = Path(__file__).resolve().parent
FIXTURE = HERE / "tinyslug"
OUT = Path(os.environ.get("CAPTURE_OUT", "media-raw")).resolve()
BIN = Path(os.environ["BASHCRAB_BIN"]).resolve()
MODEL = os.environ.get("CAPTURE_MODEL", "openrouter/anthropic/claude-sonnet-4.5")
COLS, ROWS = int(os.environ.get("CAPTURE_COLS", 110)), int(os.environ.get("CAPTURE_ROWS", 28))
HINT = "enter run · reply rejects"


def sh(cmd, cwd, env):
    subprocess.run(cmd, cwd=cwd, env=env, shell=True, check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def make_home(name: str, setup=None) -> tuple[Path, dict]:
    # A short, neutral HOME keeps real paths off camera (the status line shows the cwd).
    home = Path(os.environ.get("CAPTURE_HOME", "/home/demo"))
    home.mkdir(parents=True, exist_ok=True)
    for child in list(home.iterdir()) + list(home.glob(".*")):
        if child.is_dir() and not child.is_symlink():
            shutil.rmtree(child)
        elif child.exists() or child.is_symlink():
            child.unlink()
    (home / "bin").mkdir(parents=True)
    os.symlink(BIN, home / "bin" / "bashcrab")
    repo = home / "tinyslug"
    shutil.copytree(FIXTURE, repo)
    py = os.environ.get("CAPTURE_PYTHON_BIN", "")
    env = {
        "HOME": str(home),
        "PATH": ":".join(p for p in (str(home / "bin"), py, "/usr/local/bin", "/usr/bin", "/bin") if p),
        "LANG": "C.UTF-8",
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "BASHCRAB_GLOBAL_CONFIG_DIR": str(home / ".config" / "bashcrab"),
        "MSWEA_GLOBAL_CONFIG_DIR": str(home / ".config" / "bashcrab"),
        "BASHCRAB_CONFIGURED": "true",
        "MSWEA_CONFIGURED": "true",
        "BASHCRAB_MODEL_NAME": MODEL,
        "MSWEA_MODEL_NAME": MODEL,
        "GIT_AUTHOR_NAME": "demo", "GIT_AUTHOR_EMAIL": "demo@example.invalid",
        "GIT_COMMITTER_NAME": "demo", "GIT_COMMITTER_EMAIL": "demo@example.invalid",
        "GIT_AUTHOR_DATE": "2026-12-01T10:00:00Z", "GIT_COMMITTER_DATE": "2026-12-01T10:00:00Z",
        "PYTHONDONTWRITEBYTECODE": "1",
        "PS1": "$ ",
    }
    if os.environ.get("OPENROUTER_API_KEY"):
        env["OPENROUTER_API_KEY"] = os.environ["OPENROUTER_API_KEY"]
    sh("git init -q -b main && git add -A && git commit -q -m 'tinyslug 0.3.1'", repo, env)
    for d in ("build", "dist"):
        (repo / d).mkdir()
    (repo / "build" / "lib").mkdir()
    (repo / "build" / "lib" / "slug.py").write_text("# build copy\n")
    (repo / "dist" / "tinyslug-0.3.1.tar.gz").write_bytes(b"\0" * 2048)
    if setup:
        setup(repo, env)
    return home, env


class Session:
    def __init__(self, name, home, env, cols=COLS, rows=ROWS):
        self.name, self.cols, self.rows = name, cols, rows
        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.ByteStream(self.screen)
        self.events: list[tuple[float, str]] = []
        self.states: list[tuple[float, bool]] = []
        self.lock = threading.Lock()
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen(
            ["bash", "--norc", "--noprofile", "-i"], env=env, cwd=str(home / "tinyslug"),
            stdin=slave, stdout=slave, stderr=slave, preexec_fn=self._ctty)
        os.close(slave)
        self.dec = __import__("codecs").getincrementaldecoder("utf-8")("replace")
        threading.Thread(target=self._drain, daemon=True).start()
        threading.Thread(target=self._watch, daemon=True).start()

    @staticmethod
    def _ctty():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    def _drain(self):
        while True:
            try:
                data = os.read(self.master, 65536)
            except OSError:
                return
            if not data:
                return
            now = time.monotonic() - self.t0
            with self.lock:
                self.stream.feed(data)
                text = self.dec.decode(data)
                if text:
                    self.events.append((now, text))

    def _watch(self):
        last = None
        self.snaps = []
        prev = None
        while self.proc.poll() is None:
            b3 = self.bottom(3)
            if b3 != prev:
                self.snaps.append((round(time.monotonic() - self.t0, 2), b3))
                prev = b3
            busy = bool(re.search(r"· \d+s · th", b3.splitlines()[-1] if b3 else ""))
            if busy != last:
                self.states.append((time.monotonic() - self.t0, busy))
                last = busy
            time.sleep(0.05)

    def text(self) -> str:
        with self.lock:
            return "\n".join(line.rstrip() for line in self.screen.display)

    def bottom(self, n=4) -> str:
        with self.lock:
            lines = [line.rstrip() for line in self.screen.display]
        while lines and not lines[-1]:
            lines.pop()
        return "\n".join(lines[-n:])

    def wait(self, pattern, timeout=180, where="screen"):
        rx = re.compile(pattern)
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            hay = self.text() if where == "screen" else self.bottom()
            m = rx.search(hay)
            if m:
                return m
            if self.proc.poll() is not None:
                raise RuntimeError("shell exited")
            time.sleep(0.05)
        raise TimeoutError(f"{self.name}: no {pattern!r}\n{self.text()}")

    def send(self, data: bytes):
        os.write(self.master, data)

    def type(self, text: str, delay=0.055):
        for ch in text:
            self.send(ch.encode())
            time.sleep(delay)

    def pause(self, s):
        time.sleep(s)

    def mark(self, label):
        self.events.append((time.monotonic() - self.t0, None))
        self.markers = getattr(self, "markers", []) + [(time.monotonic() - self.t0, label)]

    def state(self) -> str:
        b = self.bottom(4)
        last_line = b.splitlines()[-1] if b else ""
        if "y+enter run" in b or last_line.startswith("destructive:"):
            return "destructive"
        if HINT in b:
            return "approval"
        last = b.splitlines()[-1] if b else ""
        if re.search(r"· \d+s · \S", last):
            return "busy"
        if "Ask bashcrab to do something" in b:
            return "idle"
        return "other"

    def wait_state(self, states, timeout=240, settle=0.6):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            s = self.state()
            if s in states:
                time.sleep(settle)
                if self.state() == s:
                    return s
            time.sleep(0.05)
        raise TimeoutError(f"{self.name}: state {states}\n{self.text()}")

    def close(self, path: Path):
        try:
            os.killpg(self.proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        self.proc.wait()
        header = {"version": 2, "width": self.cols, "height": self.rows,
                  "env": {"TERM": "xterm-256color", "SHELL": "/bin/bash"}}
        lines = [json.dumps(header)]
        for t, chunk in self.events:
            if chunk is not None:
                lines.append(json.dumps([round(t, 4), "o", chunk]))
        path.write_text("\n".join(lines) + "\n")
        meta = {"busy": self.states, "markers": getattr(self, "markers", []), "snaps": getattr(self, "snaps", [])}
        path.with_suffix(".meta.json").write_text(json.dumps(meta))
        (path.with_suffix(".screen.txt")).write_text(self.text())


def trim_waits(cast: Path, out: Path, target=1.0, cut_start=None, cut_end=None, speed_ranges=(), keep=()):
    """Shrink each "thinking" interval to about *target* seconds.

    Optional cut_start/cut_end crop the clip (seconds on the original clock).
    speed_ranges: extra (start, end, factor) ranges on the original clock.
    keep: (start, end) ranges that always play in real time (scripted holds).
    """
    lines = cast.read_text().splitlines()
    header = json.loads(lines[0])
    evs = [json.loads(l) for l in lines[1:]]
    meta = json.loads(cast.with_suffix(".meta.json").read_text())
    busy = meta["busy"]
    ranges = []
    for i, (t, b) in enumerate(busy):
        if b:
            end = busy[i + 1][0] if i + 1 < len(busy) else evs[-1][0]
            if end - t > target:
                ranges.append((t, end, (end - t) / target))
    ranges += list(speed_ranges)
    ranges.sort()

    # Piecewise clock: inside overlapping ranges the strongest speed-up wins.
    cuts = sorted({0.0, *(s for s, _, _ in ranges), *(e for _, e, _ in ranges),
                   *(s for s, _ in keep), *(e for _, e in keep)})
    pieces = []
    for a, z in zip(cuts, cuts[1:]):
        f = max([fac for s, e, fac in ranges if s <= a and z <= e] or [1.0])
        if any(s <= a and z <= e for s, e in keep):
            f = 1.0
        pieces.append((a, z, f))

    def remap(t):
        out_t = 0.0
        for a, z, f in pieces:
            if t <= a:
                return out_t
            out_t += (min(t, z) - a) / f
            if t <= z:
                return out_t
        last = pieces[-1][1] if pieces else 0.0
        return out_t + (t - max(last, 0.0)) if t > last else out_t

    res = []
    base = remap(cut_start) if cut_start is not None else 0.0
    pre = ""
    for t, k, d in evs:
        if cut_start is not None and t < cut_start:
            pre += d
            continue
        if cut_end is not None and t > cut_end:
            break
        res.append([round(remap(t) - base, 4), k, d])
    if pre:
        res.insert(0, [0.0, "o", pre])
    out.write_text("\n".join([json.dumps(header)] + [json.dumps(e) for e in res]) + "\n")
    return remap
