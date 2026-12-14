# Manual site captures

Two tools write the media under `site/static/img/`.

## Interactive clips and stills (real model)

`capture_media_shots.py` runs the built `bashcrab` binary in a PTY with a real
model. Each shot uses a fresh copy of the `tinyslug/` demo repo in a throwaway
`HOME` (`/home/demo` by default). The driver types the prompt and presses keys.
It does not script or edit the model output.

```bash
cargo build --release --locked
python3 -m venv .venv && .venv/bin/pip install pyte pillow pytest
export BASHCRAB_BIN=$PWD/target/release/bashcrab CAPTURE_OUT=/tmp/media-raw
export CAPTURE_PYTHON_BIN=$PWD/.venv/bin CAPTURE_MODEL=openrouter/anthropic/claude-sonnet-5.5
# OPENROUTER_API_KEY must be set in the environment. The scripts never print it.
for shot in hero approvals destructive steering longout; do
  .venv/bin/python scripts/site-captures/capture_media_shots.py $shot a
done
.venv/bin/python scripts/site-captures/build_media.py /tmp/media-raw \
  hero=heroa approvals=approvalsa destructive=destructivea steering=steeringa longout=longouta
```

Retake a shot until the run is clean, then pass the best take to
`build_media.py`. It shortens each model wait ("thinking") to about one
second, crops the clip at the driver markers, and calls `render_media.py`.
That script draws the frames in the site theme (IBM Plex Mono, `#0b0b0f`,
purple accent) and writes MP4 (H.264) and WebM (VP9) at 1200 px and 30 fps,
a 1200 px poster, and 2400 px PNG stills. The trimmed casts stay in `takes/`.

The `agents` shot (AGENTS.md loading) needs a binary with project
instructions (PR #99, on main since 2d5f167).

## Unattended run still (fixture model)

`capture_manual_shots.py` runs `bashcrab run` against a deterministic fixture
model (no API keys) and writes `run-example.*`.

```bash
cargo build --locked --bins
python3 scripts/site-captures/capture_manual_shots.py
```

Do not invent transcripts by hand; regenerate from the binary.
