+++
title = "Interactive terminal"
weight = 3
description = "One inline editor, ordinary scrollback, and explicit command approval."
aliases = ["/ledger/"]
+++

Bashcrab starts quietly in one interactive mode. Enter sends; Shift+Enter, Alt+Enter, Ctrl+J or backslash followed by Enter inserts a newline. Pasted multiline text stays in the draft. Up/Down browse history and Ctrl+R searches it.

The clips on this page are real runs with `anthropic/claude-sonnet-5.5` in a small Python project. Model waits are shortened. The terminal output is not changed.

## Approve commands

{{ video(name="approvals", width=1200, height=654, alt="bashcrab shows a command that adds tests and runs pytest. The user presses e, moves the cursor after pytest, types -x and presses Enter. bashcrab runs the edited command and 101 tests pass.", caption="Press `e` to edit the command. The edited command runs as you typed it.") }}

Read commands before approval. Enter runs, a reply rejects, `a` runs and enables yolo, and `e` edits one command; `a` and `e` act immediately from an empty editor. Once a draft contains text, `a` and `e` are ordinary characters; Enter submits the rejection. Edited commands are saved exactly as executed.

## Destructive commands

{{ video(name="destructive", width=1200, height=654, alt="In yolo mode, bashcrab stops before rm -rf build dist. Enter rejects the command. The model asks for confirmation. The user says yes, types y and presses Enter. bashcrab deletes the folders and runs the tests.", caption="Yolo mode runs most commands without approval. It still stops before `rm -rf`.") }}

Destructive commands require typed `y` then Enter even in yolo. Enter or any other text rejects the command.

## Steer while the agent works

{{ video(name="steering", width=1200, height=654, alt="bashcrab runs a slow lint script. The user types: only touch slug.py, leave the tests alone. bashcrab shows the note as queued. After the script ends, the agent fixes only slug.py.", caption="The note goes with the next model request. The last part of this clip plays at 2× speed.") }}

Type while the agent works and press Enter to queue steering for its next request. Alt+Up recalls the last queued message. Esc or Ctrl+C interrupts and restores queued input.

## Long output and shell commands

{{ video(name="long-output", width=1200, height=654, alt="Verbose pytest output shows its last 20 lines. The user presses Ctrl+O and all lines show. Then the user runs !git diff --stat, and bashcrab prints the result at once.", caption="Ctrl+O expands the last output. `!git diff --stat` runs without a model call.") }}

Long output shows its last 20 lines. Ctrl+O expands or collapses the most recent output. Run `!command` to share its output with the model, or `!!command` to keep the command and output out of model history; neither makes a model call. `/model`, `/yolo`, `/confirm`, and `/quit` are available.

{{ figure(src="/img/long-output-expanded.png", term=true, width="2400", height="1308", alt="The expanded pytest output ends with 91 passed and the hint: ctrl+o to collapse. The answer from the model follows.", caption="After Ctrl+O, all lines of the output show.") }}

A final answer returns to the editor with the same conversation; Ctrl+D exits an empty editor. Both old UI flags are hidden no-ops, and no command card uses the alternate screen. The separate trajectory inspector still uses its own full-screen viewer.
