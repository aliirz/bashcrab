#!/usr/bin/env python3
"""Capture the real `bashcrab run` frame for the manual (deterministic, no API keys).

The interactive shots (hero, approvals, destructive gate, steering, long output)
come from capture_media_shots.py with a real model; see README.md.

Writes asciinema casts plus PNG/GIF stills under site/static/img/.
"""
from __future__ import annotations

import fcntl
import json
import os
from pathlib import Path
import pty
import re
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "site" / "static" / "img"
BINARY = Path(os.environ.get("BASHCRAB_BIN", ROOT / "target" / "debug" / "bashcrab")).resolve()
COLS, ROWS = 100, 28


class Terminal:
    def __init__(self, args, env, cols=COLS, rows=ROWS):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.process = subprocess.Popen(
            args,
            env=env,
            cwd=env["HOME"],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            preexec_fn=self._ctty,
        )
        os.close(slave)
        self.output = b""
        self.reader = threading.Thread(target=self._drain, daemon=True)
        self.reader.start()

    @staticmethod
    def _ctty():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    def _drain(self):
        try:
            while True:
                data = os.read(self.master, 65536)
                if not data:
                    return
                self.output += data
        except OSError:
            pass

    def wait(self, text: str, since=0, timeout=20):
        deadline = time.monotonic() + timeout
        needle = text.encode()
        while time.monotonic() < deadline:
            clean = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", self.output[since:])
            if needle in clean:
                return len(self.output)
            if self.process.poll() is not None:
                raise AssertionError(self.output.decode(errors="replace"))
            time.sleep(0.02)
        raise AssertionError(f"Missing {text!r}: {self.output.decode(errors='replace')}")

    def send(self, data: bytes):
        os.write(self.master, data)

    def close(self):
        if self.process.poll() is None:
            try:
                os.killpg(self.process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            self.process.wait()
        try:
            os.close(self.master)
        except OSError:
            pass


def synthetic_env(home: Path) -> dict:
    env = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "TMPDIR") if k in os.environ}
    env.update(
        HOME=str(home),
        XDG_CONFIG_HOME=str(home),
        XDG_CACHE_HOME=str(home),
        BASHCRAB_GLOBAL_CONFIG_DIR=str(home),
        MSWEA_GLOBAL_CONFIG_DIR=str(home),
        BASHCRAB_CONFIGURED="true",
        MSWEA_CONFIGURED="true",
        BASHCRAB_SILENT_STARTUP="1",
        MSWEA_SILENT_STARTUP="1",
        TERM="xterm-256color",
        COLORTERM="truecolor",
        COLUMNS=str(COLS),
        LINES=str(ROWS),
    )
    return env


def write_config(path: Path, replies: list[tuple[str, str]], mode="confirm"):
    path.write_text(
        json.dumps(
            {
                "agent": {
                    "system_template": "You are a careful coding agent in a disposable checkout.",
                    "instance_template": "{{task}}",
                    "cost_limit": 0,
                    "step_limit": 8,
                    "confirm_exit": False,
                    "mode": mode,
                },
                "model": {
                    "model_class": "deterministic",
                    "model_name": "fixture",
                    "outputs": [
                        {"content": f"{thought}\n```mswea_bash_command\n{command}\n```"}
                        for thought, command in replies
                    ],
                },
                "environment": {"cwd": "."},
            }
        )
    )


def strip_ansi(text: str) -> str:
    return re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", text)


def write_cast(path: Path, frames: list[tuple[float, str]], cols=COLS, rows=ROWS):
    header = {
        "version": 2,
        "width": cols,
        "height": rows,
        "timestamp": int(time.time()),
        "env": {"TERM": "xterm-256color", "SHELL": "/bin/bash"},
    }
    lines = [json.dumps(header)]
    for stamp, chunk in frames:
        lines.append(json.dumps([stamp, "o", chunk]))
    path.write_text("\n".join(lines) + "\n")


def capture_run(home: Path) -> str:
    config = home / "run.yaml"
    traj = home / "run.traj.json"
    write_config(
        config,
        [
            ("Run a quick check.", "printf 'ok\\n'"),
            (
                "Finished.",
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo tests passed",
            ),
        ],
        mode="yolo",
    )
    env = synthetic_env(home)
    args = [
        str(BINARY),
        "run",
        "-c",
        str(config),
        "-t",
        "Run a quick check and report",
        "-y",
        "--step-limit",
        "4",
        "-o",
        str(traj),
    ]
    child = Terminal(args, env)
    try:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if child.process.poll() is not None:
                break
            time.sleep(0.05)
        time.sleep(0.2)
        return child.output.decode(errors="replace")
    finally:
        child.close()


def frames_from_transcript(text: str, step=0.012) -> list[tuple[float, str]]:
    frames = []
    t = 0.0
    chunk = 48
    for i in range(0, len(text), chunk):
        frames.append((round(t, 3), text[i : i + chunk]))
        t += step
    frames.append((round(t + 1.2, 3), ""))
    return frames


def render_with_agg(cast: Path, png: Path, gif: Path | None = None):
    cmd = [
        "agg",
        "--font-family",
        "DejaVu Sans Mono",
        "--theme",
        "monokai",
        "--last-frame-duration",
        "3",
        str(cast),
        str(png),
    ]
    subprocess.check_call(cmd)
    if gif:
        subprocess.check_call(
            [
                "agg",
                "--font-family",
                "DejaVu Sans Mono",
                "--theme",
                "monokai",
                "--speed",
                "1.4",
                str(cast),
                str(gif),
            ]
        )


def also_render_text_png(clean: str, path: Path, title: str):
    from PIL import Image, ImageDraw, ImageFont

    lines = [ln.rstrip() for ln in clean.replace("\r", "").splitlines()]
    lines = [ln for ln in lines if ln.strip() != ""] or [""]
    if len(lines) > 28:
        lines = lines[:4] + ["…"] + lines[-23:]
    font = ImageFont.load_default()
    for candidate in (
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf",
    ):
        if Path(candidate).is_file():
            font = ImageFont.truetype(candidate, 15)
            break
    pad_x, pad_y, line_h = 18, 18, 20
    width = max(720, max((font.getlength(line) for line in lines), default=80) + pad_x * 2)
    width = min(int(width), 1100)
    height = pad_y * 2 + line_h * (len(lines) + 1)
    img = Image.new("RGB", (int(width), int(height)), "#0f1117")
    draw = ImageDraw.Draw(img)
    draw.text((pad_x, 8), title, fill="#abb2bd", font=font)
    y = pad_y + line_h
    for line in lines:
        draw.text((pad_x, y), line[:140], fill="#e6edf3", font=font)
        y += line_h
    img.save(path, optimize=True)


def main():
    if not BINARY.is_file():
        sys.exit(f"missing binary: {BINARY}")
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        run_home = base / "run"
        run_home.mkdir()

        print("capturing run…")
        run = capture_run(run_home)

        write_cast(OUT / "run-example.cast", frames_from_transcript(run))
        (OUT / "run-example.txt").write_text(strip_ansi(run))

        for cast_name, png_name, gif_name in (("run-example.cast", "run-example.png", None),):
            cast = OUT / cast_name
            png = OUT / png_name
            gif = (OUT / gif_name) if gif_name else None
            try:
                print(f"rendering {cast_name}…")
                render_with_agg(cast, png, gif)
            except Exception as err:
                print(f"agg failed ({err}); using Pillow fallback for {png_name}")
                label = "bashcrab run"
                text = (OUT / png_name.replace(".png", ".txt")).read_text()
                also_render_text_png(text, png, label)

        print("wrote:")
        for path in sorted(OUT.iterdir()):
            if path.name.startswith("run"):
                print(f"  {path.relative_to(ROOT)} ({path.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
