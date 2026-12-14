#!/usr/bin/env python3
"""Turn recorded takes into site media (site/static/img/).

  build_media.py RAW_DIR SHOT=TAKE ...     e.g. hero=heroa approvals=approvalsb

For each take: shrink "thinking" waits (trim_waits), map the driver markers
onto the new clock, then render clips and stills with render_media.py.
The trimmed cast is kept in scripts/site-captures/takes/ as the source.
"""
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
os.environ.setdefault("BASHCRAB_BIN", "/bin/true")
sys.path.insert(0, str(HERE))
from media_session import trim_waits  # noqa: E402

ROOT = HERE.parents[1]
IMG = ROOT / "site" / "static" / "img"
TAKES = HERE / "takes"

# Times are seconds relative to a marker, on the trimmed clock.
PLAN = {
    "hero": dict(start=("start", 0.0), end=("answer", 0.0), hold=3.0,
                 poster=("answer", 2.0), stills=[]),
    "approvals": dict(start=("hint", -2.5), end=("edited", 4.0), hold=0.0,
                      poster=("hint", 1.0), stills=[(("hint", 1.0), "approvals.png")]),
    "destructive": dict(start=("gate1", -4.0), end=("answer", 0.0), hold=2.5,
                        poster=("gate1", 1.5), stills=[(("gate1", 1.5), "destructive-gate.png")]),
    "steering": dict(start=("start", 0.0), end=("answer", 0.0), hold=2.5,
                     poster=("queued", 1.2), stills=[(("queued", 1.2), "steering.png")],
                     # The clip runs past 15 s, so play the part after the queued line at 2x.
                     speed=[(("queued", 2.0), ("answer", 0.0), 2.0)]),
    "longout": dict(start=("collapsed", -2.5), end=("end", 0.0), hold=0.0,
                    poster=("collapsed", 1.0), keep=[(("collapsed", -1.0), ("expanded_hold", 0.0))],
                    stills=[(("collapsed", 1.0), "long-output.png"), (("expanded", 1.5), "long-output-expanded.png")]),
    "agents": dict(start=("start", 0.0), end=("answer", 0.0), hold=3.0,
                   poster=("answer", 1.5), stills=[(("answer", 1.5), "agents-md.png")],
                   # The run is long for a 10 s clip: play the middle at 2.5x.
                   speed=[(("start", 8.0), ("answer", -1.0), 2.5)]),
}
NAMES = {"longout": "long-output", "destructive": "destructive", "agents": "agents-md"}


def main():
    raw = Path(sys.argv[1])
    out = Path(os.environ.get("MEDIA_OUT", IMG))
    TAKES.mkdir(exist_ok=True)
    for arg in sys.argv[2:]:
        shot, take = arg.split("=")
        plan = PLAN[shot]
        name = NAMES.get(shot, shot)
        src = raw / f"{take}.cast"
        trimmed = TAKES / f"{name}.cast"
        meta = json.loads(src.with_suffix(".meta.json").read_text())
        orig = {label: t for t, label in meta["markers"]}
        speed = [(orig[a[0]] + a[1], orig[z[0]] + z[1], f) for a, z, f in plan.get("speed", [])]
        keep = [(orig[a[0]] + a[1], orig[z[0]] + z[1]) for a, z in plan.get("keep", [])]
        remap = trim_waits(src, trimmed, speed_ranges=speed, keep=keep)
        marks = {label: remap(t) for t, label in meta["markers"]}

        def at(ref):
            return max(0.0, marks[ref[0]] + ref[1])

        args = [sys.executable, str(HERE / "render_media.py"), str(trimmed), "--name", name, "--out", str(out),
                "--start", f"{at(plan['start']):.3f}", "--end", f"{at(plan['end']):.3f}",
                "--hold-end", str(plan["hold"]), "--poster", f"{at(plan['poster']):.3f}"]
        for ref, fname in plan["stills"]:
            args += ["--still", f"{at(ref):.3f}:{fname}"]
        print(shot, take, {k: round(v, 2) for k, v in marks.items()})
        subprocess.check_call(args)


if __name__ == "__main__":
    main()
