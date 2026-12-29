+++
title = "Interactive terminal"
weight = 3
description = "One inline editor, ordinary scrollback, and explicit command approval."
aliases = ["/ledger/"]
+++

Start `bashcrab` in your project. At the **Ask bashcrab** prompt, type a command on its own line and press **Enter**. You can also type `/`, move with the arrow keys, press **Tab** to fill in a command, then **Enter** to run it. Use `/help` for a reminder.

[Change colours](#change-colours) · [Find a command](#find-a-command) · [Review a diff](#review-a-diff) · [Resume a conversation](#resume-a-conversation)

## Change colours

Type the following line at the first prompt or between tasks. Include the slash and leave a space before the palette name.

```text
/theme ocean
```

Press **Enter**. Look for **Theme · ocean**. The confirmation and new accents, including file paths, use the selected palette. Your terminal still controls the background. Earlier lines stay as they were.

| Type and press Enter | What happens |
| --- | --- |
| `/theme` | Switch to the next palette immediately |
| `/theme ocean` | Use cyan and blue accents |
| `/theme ember` | Use orange and magenta accents |
| `/theme mono` | Turn off styling |
| `/theme default` | Return to the original palette |

Themes last for this session. If everything stays monochrome, check whether your shell sets `NO_COLOR`. To try colour for one launch, run `env -u NO_COLOR bashcrab` **in your shell**.

Use `/settings compact` for a one-line footer or `/settings full` to bring back the directory, branch when available, step count and elapsed time. Type `/settings` to see your current choices.

## Find a command

**Ctrl+O** opens the latest command output. **`/commands`** lets you search earlier Bash calls in the current run.

1. Try `!git status --short` in a Git repository. Wait for the prompt to return. A clean working tree can produce no output. You can still find the command in the viewer.
2. Type `/commands` and press **Enter**. **Recent Bash calls** shows the newest command first, with its exit status, duration and output. Exit 0 usually means success.
3. Inside the viewer, press **/**, type `git status` and press **Enter**. Press **n** for the next match. Use the arrow keys or Page Up and Page Down to scroll.
4. Press **Esc** to return to the prompt. If you are typing a search, the first Esc cancels the search.

Opening this view never reruns a command. Type the search **inside** the viewer. For example, run `/commands` first, then search for `pytest` with **/**. The viewer keeps the latest 64 calls and up to 64 KiB of recent text per call. If you see **No commands yet**, run a command or ask Bashcrab to inspect the project first. For the most recent output, `/output` also opens the Ctrl+O viewer.

## Review a diff

After Bashcrab edits a file, type **`/review`** and press **Enter**. The **Session review** starts with the files that changed. Scroll down past recent checks and eligible restores to see the command and its diff. To jump to a file, press **/**, type its name and press **Enter**. Press **n** to move from the summary to subsequent matches.

For example, a change to a retry limit might look like this.

```diff
-const MAX_RETRIES: usize = 2;
+const MAX_RETRIES: usize = 3;
```

The minus line was removed and the plus line was added. A summary of `+1 −1` counts both lines. A check marked **before later edits** ran against an older version. Press **Esc** to leave the viewer.

| What you want to see | Type at the prompt |
| --- | --- |
| Edits observed around local agent commands, including repeated changes | `/review` |
| Current unstaged changes to a tracked file | `!!git diff -- src/parser.rs` |
| Changes staged for the next commit | `!!git diff --cached` |
| A short list including untracked files | `!!git status --short` |

Replace the example path with your own. The two exclamation marks keep the command and output out of the model conversation. These commands still appear on your screen and in the current command viewer.

Review totals are cumulative. Changing a line and later restoring it can leave a clean Git diff. The viewer retains up to 32 recent diffs from eligible local snapshots. It can miss large, sensitive, binary or remote files. Changes made concurrently can appear in a snapshot.

### Undo one edit

Type `/revert` to list eligible file edits. If the edit you want is **3**, type `/revert 3`. Check the filename. Only type `restore 3` and press **Enter** if you want to replace that file with its earlier contents. **Esc** cancels.

Restore works on eligible existing Unix text files whose contents still match the captured edit. It cannot restore deleted files or remove newly created files. Restore newer edits first. Avoid concurrent writes and be aware that replacement can lose extended file metadata. Ask Bashcrab to reread the file before continuing.

## Resume a conversation

Type `/resume` to list recent conversations for this working directory, or `/resume parser` to search their text. Copy the identifier including the hash and enter it like `/resume #0123456789ab`. This opens a new branch with the saved questions and answers. Files stay as they are.

| Command | Use it to |
| --- | --- |
| `/tree` | See numbered turns in the current conversation |
| `/fork 2` | Continue after turn 2 with its active context |
| `/context` | Check message counts and text size by role |
| `/compact` | Keep local excerpts and the last exchange in a new branch |
| `/copy` | Copy the last answer to the clipboard |
| `/export notes.md` | Create a Markdown file without overwriting an existing file |
| `/model` | Type to filter and press Tab to switch providers. Use ←/→ to adjust effort on supported models. Enter saves the choice for that provider and model. Auto clears saved effort. Esc cancels. |
| `/quit` | End the session |

Resume and compact omit tool output and images. Session archives contain plain text and can include secrets. To disable automatic archives, launch with `BASHCRAB_NO_SESSIONS=1 bashcrab`.

See [the agent loop](@/how-it-works.md#the-agent-loop) to follow a command from approval to the next model request.

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| Enter | Send a message or steer the next model request |
| Ctrl+F during work | Queue a separate task after the current answer |
| Alt+Up | Recall a queued message |
| Shift+Enter, Alt+Enter or Ctrl+J | Insert a newline |
| Up / Down, Ctrl+R | Browse or search input history |
| Ctrl+G | Edit the draft in your external editor |
| @ then Tab | Find and insert a local path |
| Esc during work | Interrupt and recover pending text |
| Ctrl+D | Exit from an empty prompt |

The clips below show earlier runs with `anthropic/claude-sonnet-5.5`. Model waits are shortened. The current editor and output viewer look different.

## Approve commands

{{ video(name="approvals", width=1200, height=654, alt="bashcrab shows a command that adds tests and runs pytest. The user presses e, moves the cursor after pytest, types -x and presses Enter. bashcrab runs the edited command and 101 tests pass.", caption="`e` edits the command. It runs as you typed it.") }}

Use `/confirm` to ask before ordinary commands or `/yolo` to run them automatically. At an approval prompt, Enter runs the default selection. A reply rejects. `a` runs and turns on yolo. `e` edits. `a` and `e` work from an empty editor only. Edited commands are saved as run.

## Destructive commands

{{ video(name="destructive", width=1200, height=654, alt="In yolo mode, bashcrab stops before rm -rf build dist. Enter rejects the command. The model asks for confirmation. The user says yes, types y and presses Enter. bashcrab deletes the folders and runs the tests.", caption="Yolo mode still stops before a delete.") }}

Deletes, `sudo`, and force-pushes need a typed `y` and Enter, also in yolo. Enter or other text rejects.

## Steering

{{ video(name="steering", width=1200, height=654, alt="bashcrab runs a slow lint script. The user types: only touch slug.py, leave the tests alone. bashcrab shows the note as queued. After the script ends, the agent fixes only slug.py.", caption="The note goes with the next model request. The end of this clip plays at 2× speed.") }}

While **Waiting for model** is visible, the timer shows how long the current request has been running. Press Enter to send a note with the next model request, or Ctrl+F to save a follow-up for after the answer.

## Output and shell

{{ video(name="long-output", width=1200, height=654, alt="bashcrab folds verbose pytest output. The user presses Ctrl+O and all lines show. Then the user runs !git diff --stat, and bashcrab prints the result at once.", caption="`!git diff --stat` runs without a model call.") }}

A successful command shows one line with a short summary, for example "12 passed" or "40 lines". If a test, build or lint prints warnings, bashcrab shows up to 3 of them. A failed test, build or lint shows up to 6 lines from the first error. Other failures show the last 3 lines. Press **Ctrl+O** to inspect output and again to close. Use `!cmd` to share the result with the model, or `!!cmd` to keep the command and result out of its context. Neither makes a model request.
