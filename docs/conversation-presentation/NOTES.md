# Conversation presentation — side-by-side with pi

Captures: `before-{light,dark}.png` (shell-log) vs `after-{light,dark}.png` (this PR).
Regenerate with `python3 scripts/conversation_presentation_capture.py`.

## Taken from pi (badlogic/pi-mono)

| Idea | pi source | bashcrab |
|---|---|---|
| Compact tool header (verb + path) | `renderCall` / `toolTitle` in tool renderers | Intent header `✓ Read  path` from bash classifier |
| Output tucked away until expand | bash preview 5 lines + expand key | One line on success, a few lines on failure; Ctrl+O expands raw `$ cmd` + full output |
| Coloured edit diffs | `components/diff.ts` | Existing worktree `DiffReport` (UI-only), formatted as `Edit path +a −b` |
| Markdown assistant prose | `assistant-message.ts` | `markdown_lines` on flushed thoughts |
| Semantic tokens, no dim body | theme tokens; we reject pi's tool background fills | ANSI-16 success/error/warning/accent + muted 243 |
| Footer with model / cost | `footer.ts` | Compact `model · YOLO · step · $ · mm:ss` |

## Taken from Codex

| Idea | Codex source | bashcrab |
|---|---|---|
| Shell segment classifier | `parse_command.rs` | `intent.rs`: split, drop helpers, classify |
| Writes never read | `sed_has_in_place_flag` etc. | `has_write_marker` + promote exploring → Edit |
| Explored grouping | `exec_cell/model.rs is_exploring_cell` | Consecutive Read/List/Search → `✓ Explored` tree |

## Deliberately not copied

| Skip | Why |
|---|---|
| pi tool background fills (`toolSuccessBg`…) | Breaks on cream/transparent terminals (research Avoid) |
| pi `Full output: <path>` markers | Spec / #114 already bans path noise in the transcript |
| Alternate-screen / fullscreen TUI | Spec keeps scrollback |
| Shelling `git status`/`git diff` into the env for display | Avoid re-running commands for UI; keep existing `git ls-files` + content snapshots (UI-only, never trajectory) |
| tree-sitter bash parser | Heuristic shlex-style split is enough for headers; no new dependency |
| Context % / token tallies in the footer | Needs usage wired through events — P1 follow-up |
| OSC 11 light/dark detection | P2; ANSI-16 tokens already theme-remap |
| Approval “always allow prefix” (`p`) | P2 |
| Syntax-highlight expanded Read bodies | P2 |
