+++
title = "Interactive terminal"
weight = 3
description = "One inline editor, ordinary scrollback, and explicit command approval."
+++

Bashcrab starts quietly in one interactive mode. Enter sends; Shift+Enter, Alt+Enter, Ctrl+J or backslash followed by Enter inserts a newline. Pasted multiline text stays in the draft. Up/Down browse history and Ctrl+R searches it.

Read commands before approval. Enter runs, a reply rejects, `a` runs and enables yolo, and `e` edits one command; `a` and `e` act immediately from an empty editor. Once a draft contains text, `a` and `e` are ordinary characters; Enter submits the rejection. Destructive commands require typed `y` then Enter even in yolo. Edited commands are saved exactly as executed.

Type while the agent works and press Enter to queue steering for its next request. Alt+Up recalls the last queued message. Esc or Ctrl+C interrupts and restores queued input. Run `!command` to share its output with the model, or `!!command` to keep the command and output out of model history; neither makes a model call. `/model`, `/yolo`, `/confirm`, and `/quit` are available.

Long output shows its last 20 lines. Ctrl+O expands or collapses the most recent output. A final answer returns to the editor with the same conversation; Ctrl+D exits an empty editor. Both old UI flags are hidden no-ops, and no command card uses the alternate screen. The separate trajectory inspector still uses its own full-screen viewer.
