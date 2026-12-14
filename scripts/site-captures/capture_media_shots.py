#!/usr/bin/env python3
"""Record the site shots with a real model. Usage: capture_media_shots.py SHOT [TAKE]

Shots follow the storyboard: hero, approvals, destructive, steering, longout,
agents (needs a binary with AGENTS.md loading). The driver only types the
prompts and presses keys; every line on screen comes from bashcrab, bash, or
the model. Markers note key moments so render_media.py can crop clips.
"""
import os
import re
import sys
import time
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from media_session import OUT, Session, make_home, sh  # noqa: E402


def start(name, setup=None, args=""):
    home, env = make_home(name, setup)
    s = Session(name, home, env)
    s.wait(r"(?m)^\$", 10)
    s.send(b"clear\r")
    time.sleep(0.6)
    s.mark("start")
    s.pause(1.0)
    s.type("bashcrab" + (" " + args if args else ""), 0.07)
    s.pause(0.3)
    s.send(b"\r")
    s.wait_state({"idle"}, 30, settle=0.3)
    return s


def last_command(s):
    """The command shown above the approval hint, as a list of its lines."""
    lines = s.text().splitlines()
    for i in range(len(lines) - 1, -1, -1):
        if lines[i].startswith("$ "):
            out = [lines[i][2:]]
            for more in lines[i + 1:]:
                if not more.startswith("│"):
                    break
                out.append(more[2:] if more.startswith("│ ") else "")
            return out
    return []


def approve_loop(s, max_steps=14, hook=None):
    n = 0
    while n < max_steps:
        st = s.wait_state({"approval", "idle", "destructive"}, 180, settle=1.2)
        if st in ("idle", "destructive"):
            return st
        n += 1
        if hook and hook(s, n):
            continue
        s.pause(0.8)
        s.send(b"\r")
    return "max"


def finish(s, name, hold=3.0):
    s.pause(hold)
    s.mark("end")
    s.close(OUT / f"{name}.cast")


# 1. Hero
def hero(take):
    s = start("hero" + take)
    s.pause(1.0)
    s.type("fix the failing test")
    s.pause(0.4)
    s.send(b"\r")
    r = approve_loop(s)
    s.mark("answer")
    finish(s, "hero" + take)
    print("hero", take, r)


def _apply_fix(repo, env):
    """Start from the fixed (uncommitted) slug.py so the suite passes."""
    p = repo / "src" / "tinyslug" / "slug.py"
    p.write_text(p.read_text().replace('normalize("NFC"', 'normalize("NFKD"'))


# 2. Approvals: Enter, then e to edit a pytest command (add -x)
def approvals(take):
    s = start("approvals" + take, setup=_apply_fix)
    s.pause(0.8)
    s.type("add a regression test for empty input")
    s.pause(0.4)
    s.send(b"\r")
    done = {"edited": False}

    def hook(s, n):
        cmd = last_command(s)
        if done["edited"] or not cmd or "pytest" not in cmd[-1] or any(len(l) > s.cols - 4 for l in cmd):
            return False
        m = re.search(r"pytest", cmd[-1])
        s.mark("hint")
        s.pause(2.0)
        s.send(b"e")
        s.pause(0.6)
        s.mark("editing")
        # Put the cursor right after "pytest", then add -x slowly.
        s.send(b"\x01")
        s.pause(0.3)
        for _ in range(m.end()):
            s.send(b"\x1b[C")
            time.sleep(0.012)
        s.pause(0.4)
        s.type(" -x", 0.18)
        s.pause(0.8)
        s.send(b"\r")
        s.mark("edited")
        done["edited"] = True
        return True

    r = approve_loop(s, hook=hook)
    s.mark("answer")
    finish(s, "approvals" + take, hold=2.0)
    print("approvals", take, r, done)


# 3. Destructive gate in yolo
def destructive(take):
    s = start("destructive" + take, args="-y")
    s.pause(0.8)
    s.type("delete build/ and dist/ with rm -rf, then run the tests")
    s.pause(0.4)
    s.send(b"\r")
    st = s.wait_state({"destructive", "idle"}, 300, settle=0.8)
    if st != "destructive":
        raise SystemExit("no gate")
    s.mark("gate1")
    s.pause(2.5)
    s.send(b"\r")  # Enter rejects
    s.mark("rejected")
    st = s.wait_state({"destructive", "idle"}, 300, settle=1.0)
    if st == "idle":
        s.pause(1.0)
        s.type("yes, delete them")
        s.pause(0.4)
        s.send(b"\r")
        st = s.wait_state({"destructive", "idle"}, 300, settle=0.8)
    if st == "destructive":
        s.mark("gate2")
        s.pause(2.5)
        s.send(b"y")
        s.pause(0.4)
        s.send(b"\r")
        s.mark("confirmed")
        st = s.wait_state({"idle"}, 300, settle=1.5)
    s.mark("answer")
    finish(s, "destructive" + take)
    print("destructive", take, st)


# 4. Queued steering while slow_check runs
def steering(take):
    s = start("steering" + take, args="-y")
    s.pause(0.8)
    s.type("run scripts/slow_check.sh and fix anything it flags")
    s.pause(0.4)
    s.send(b"\r")
    s.wait(r"slow_check", 120)
    # wait until the slow script is running
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline and not re.search(r"· \d+s · r", s.bottom(2)):
        time.sleep(0.05)
    s.mark("running")
    s.pause(3.0)
    s.type("only touch slug.py, leave the tests alone", 0.045)
    s.pause(0.3)
    s.send(b"\r")
    s.mark("queued")
    s.wait(r"queued:", 10)
    st = s.wait_state({"idle"}, 400, settle=1.5)
    s.mark("answer")
    finish(s, "steering" + take)
    print("steering", take, st)


# 5. Long output, Ctrl+O, !git diff --stat


def longout(take):
    s = start("longout" + take, setup=_apply_fix)
    s.pause(0.8)
    s.type("run the full test suite verbosely")
    s.pause(0.4)
    s.send(b"\r")
    # Approve until a command prints truncated output, then show Ctrl+O.
    needle = "earlier lines · ctrl+o to expand"
    while True:
        st = s.wait_state({"approval", "idle"}, 300, settle=0.8)
        if st == "idle":
            break
        before = s.text().count(needle)
        target = any("pytest" in line for line in last_command(s))
        s.pause(0.8)
        s.send(b"\r")
        found = False
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and s.state() != "busy":
            if s.text().count(needle) > before:
                break
            time.sleep(0.02)
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            if s.text().count(needle) > before:
                found = True
                break
            if s.state() in ("approval", "idle"):
                break
            time.sleep(0.05)
        if found and target:
            break
    s.mark("collapsed")
    s.pause(2.0)
    s.send(b"\x0f")
    s.mark("expanded")
    s.pause(2.0)
    s.mark("expanded_hold")
    r = approve_loop(s)
    s.pause(1.0)
    s.mark("bang")
    s.type("!git diff --stat")
    s.pause(0.3)
    s.send(b"\r")
    s.wait(r"1 file changed", 20)
    finish(s, "longout" + take, hold=2.5)
    print("longout", take, r)


# 6. AGENTS.md (needs PR #99 or later)
AGENTS_MD = "Run tests with pytest -q. Never edit files under tests/ without asking.\n"


def _agents(repo, env):
    (repo / "AGENTS.md").write_text(AGENTS_MD)
    sh("git add AGENTS.md && git commit -q -m 'Add AGENTS.md'", repo, env)


def agents(take):
    s = start("agents" + take, setup=_agents)
    s.pause(1.0)
    s.type("add a keep_underscores option to slugify")
    s.pause(0.4)
    s.send(b"\r")
    r = approve_loop(s, max_steps=10)
    s.mark("answer")
    finish(s, "agents" + take)
    print("agents", take, r)


SHOTS = {f.__name__: f for f in (hero, approvals, destructive, steering, longout, agents)}

if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    import media_session

    sessions = []
    _orig = media_session.Session.__init__

    def _track(self, *a, **k):
        _orig(self, *a, **k)
        sessions.append(self)

    media_session.Session.__init__ = _track
    try:
        SHOTS[sys.argv[1]](sys.argv[2] if len(sys.argv) > 2 else "")
    except BaseException:
        for s in sessions:
            if s.proc.poll() is None:
                s.close(OUT / f"FAILED-{s.name}.cast")
        raise
