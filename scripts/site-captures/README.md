# Manual site captures

`capture_manual_shots.py` runs the built `bashcrab` binary against a
deterministic fixture model (no API keys) on a PTY, then writes asciinema
casts and PNG/GIF frames under `site/static/img/`.

```bash
cargo build --locked --bins
python3 scripts/site-captures/capture_manual_shots.py
```

Ledger card stills can also be dumped from the ratatui TestBackend:

```bash
BASHCRAB_TUI_DUMP=site/static/img/ledger-card-dump.txt \
  cargo test --lib tui::render::tests::ledger_renders_snapshot -- --nocapture
```

Do not invent transcripts by hand; regenerate from the binary.
