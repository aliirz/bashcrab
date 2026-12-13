# Plain transcript revision implementation plan

> For agentic workers: use superpowers:subagent-driven-development or superpowers:executing-plans; check off verified tasks.

**Goal:** Implement the approved daily-use plain renderer on PR #42 without merging.

**Architecture:** Keep projected metadata in `PlainUi`; derive it from the model's returned message, never change the message. Pure formatting helpers return styled text, while the existing tty event sink owns redraws and prompt output.

**Tech stack:** Rust 1.89+, existing `insta`, PTY/loopback fixtures and pinned-mini probes.

**Spec:** `docs/superpowers/specs/2026-12-13-plain-transcript-design.md`.

## Global constraints

No Ledger restyle, risk changes, trajectory serialization changes, or edited parity probes. Snapshot every visible contract with color and `NO_COLOR`. For each task, run its focused test first and verify the expected mismatch, implement, re-run and inspect both renderings before committing.

## Review focus

Missing usage must not be displayed as zero. Tail context must identify the correct file in a multi-file patch. Untrusted controls and Markdown must not conceal a command. Pre-existing dirty paths are not the agent's edits. Synchronized-output mode must end before prompting, including on interruption.

## Tasks

- [x] 1–2. In `plain_transcript.rs` and `hooks.rs`, use dim context + task, separate dim metadata from normal reasoning, and bar the command. Verify initial messages remain stored; add tests to `tests/plain_transcript_snapshots.rs` and `tests/plain_readability.rs`.
- [x] 3–4. In `plain_diff.rs` and plain-only output helpers, change retention to the final 5 or 15 rows; maintain file/hunk context for retained diff rows. Test success, timeout/error, multi-file patches, clipping at a hunk boundary and 500-line output. Leave the Ledger preview helper unchanged.
- [x] 5. In `agent/mod.rs` pass a display-only projection of `Message.extra.response.usage` and model label to plain metadata; preserve reported zero, distinguish missing counts, support input/output and prompt/completion aliases. Assert per-reply and total sub-cent costs.
- [x] 6. In `plain_repo.rs` and `plain_transcript.rs`, report commit evidence, safe worktree changes, and a copyable `bashcrab-extra inspect` command. Test committed vs pre-existing dirt, no repo, and shell quoting for a path containing a single quote.
- [x] 7. In `hooks.rs`, immediately repeat complete literal commands above a barred approval prompt. Keep mini's words, risk gate and execution unchanged; exercise batch, rejection and one result per executed command.
- [x] 8. Render bold, inline code, bullets and fenced blocks only in assistant text; test unclosed markup, indented code and hostile control characters. Reuse these tests in `NO_COLOR`.
- [x] 9. Centralize the plain palette, wrap spinner draw/erase in paired CSI ?2026, calculate elapsed time for each frame. Snapshot deterministic time points, including `NO_COLOR`; verify no animations when piped and no wrap-related scrollback after erasure.
- [ ] Gate: refresh actual PTY casts; run `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked`, pinned `cli_parity_probe.py` and `cli_review_probe.py`. Push only to `ux/plain-output`, update PR #42 and verify CI at its exact head. Do not merge.
