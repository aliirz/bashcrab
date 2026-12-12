# First-run terminal experience implementation plan

**Goal:** Show the answer in scrollback before the finish prompt and after pressing Enter. Make first-run credential input private.

**Architecture:** Keep the agent, output files, and model contract unchanged. Select PlainUi by default and construct Ledger only when explicitly requested with a terminal. Fix the setup input primitive, not just its prompt text.

**Tech stack:** Rust, clap, crossterm, existing controlling-PTY test harness. **Spec:** `docs/superpowers/specs/2026-12-12-interactive-default-design.md`.

## Constraints and review focus

Use the existing isolated worktree. No paid credentials or real home during probes. Check empty final submission, piped input, existing secret as default, terminal restoration, and failure to initialize Ledger. Do not weaken confirmation or change mini history to manufacture an answer.

- [ ] Frontends (`src/main.rs`, `src/tui/mod.rs`, existing CLI probes, README): first test an unflagged terminal summary against a local fixture; require the assistant answer before finish and no alternate screen. Test an explicit Ledger card with editing and a non-TTY fallback. Fix selection and make a failed card return a nonexecution decision. Keep `--no-tui` compatible. Align docs and tests.
- [ ] Credentials (`src/global_config.rs`, existing terminal regression harness): enter a synthetic sentinel interactively and verify it never appears in output. Repeat with an existing value and blank input. Implement no-echo reading with restoration on errors/interrupt and preserve piped setup. Verify the configured value without exposing it.
- [ ] Integration: run pinned mini comparisons, both terminal frontends, cargo test --locked, formatting, clippy, and review the actual merge diff for secrets and artifacts. Publish only the verified changes from a separate branch without overwriting the model owner's branch. Merge through integration and confirm the exact main revision and required checks.
