+++
title = "Interactive terminal"
weight = 3
description = "One inline editor, ordinary scrollback, and explicit command approval."
aliases = ["/ledger/"]
+++

Clips are real runs with `anthropic/claude-sonnet-5.5`. Model waits are shortened.

| Key | Action |
|-----|--------|
| Enter | Send |
| Shift+Enter, Alt+Enter, Ctrl+J, `\` then Enter | New line |
| Up / Down, Ctrl+R | History, search |
| Ctrl+O | Expand or collapse the last output |
| Alt+Up | Recall the last queued note |
| Esc, Ctrl+C | Interrupt |
| Ctrl+D | Exit from an empty editor |

Slash commands: `/model`, `/yolo`, `/confirm`, `/quit`.

## Approve commands

{{ video(name="approvals", width=1200, height=654, alt="bashcrab shows a command that adds tests and runs pytest. The user presses e, moves the cursor after pytest, types -x and presses Enter. bashcrab runs the edited command and 101 tests pass.", caption="`e` edits the command. It runs as you typed it.") }}

Enter runs. Any text rejects. `a` runs and turns on yolo. `e` edits. `a` and `e` work from an empty editor only. Edited commands are saved as run.

## Destructive commands

{{ video(name="destructive", width=1200, height=654, alt="In yolo mode, bashcrab stops before rm -rf build dist. Enter rejects the command. The model asks for confirmation. The user says yes, types y and presses Enter. bashcrab deletes the folders and runs the tests.", caption="Yolo mode still stops before a delete.") }}

Deletes, `sudo`, and force-pushes need a typed `y` and Enter, also in yolo. Enter or other text rejects.

## Steering

{{ video(name="steering", width=1200, height=654, alt="bashcrab runs a slow lint script. The user types: only touch slug.py, leave the tests alone. bashcrab shows the note as queued. After the script ends, the agent fixes only slug.py.", caption="The note goes with the next model request. The end of this clip plays at 2× speed.") }}

Text sent while the agent works is queued for its next request.

## Output and shell

{{ video(name="long-output", width=1200, height=654, alt="Verbose pytest output shows its last 20 lines. The user presses Ctrl+O and all lines show. Then the user runs !git diff --stat, and bashcrab prints the result at once.", caption="`!git diff --stat` runs without a model call.") }}

Output shows its last 20 lines. `!cmd` runs a command and adds its output to the conversation. `!!cmd` keeps both out. Neither calls the model.

{{ figure(src="/img/long-output-expanded.png", term=true, width="2400", height="1308", alt="The expanded pytest output ends with 91 passed and the hint: ctrl+o to collapse. The answer from the model follows.", caption="After Ctrl+O.") }}
