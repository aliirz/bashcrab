# Interactive Bashcrab

Start with `bashcrab` in a terminal. The conversation lives in ordinary
scrollback. A small redrawable area contains the draft, pending messages,
activity and footer. Bash is the only action exposed to the model. The
following controls belong to the person at the keyboard.

## Compose and steer

| Key | Action |
| --- | --- |
| Enter | Send a prompt, or steer the next model request while work is running |
| Ctrl+F during work | Queue a new task after the current answer |
| Alt+Up during work | Recall queued steering, then queued follow-ups |
| Esc during work | Interrupt and bring pending input back into the draft |
| Ctrl+J, Shift+Enter or Alt+Enter | Insert a newline |
| Ctrl+R | Search input history |
| Ctrl+G while idle | Open the draft with VISUAL, EDITOR or vi |
| / | Filter commands, then use arrows and Tab to complete |
| @ | Find a local path by fuzzy matching. Tab inserts its name only |
| Ctrl+O | Inspect the latest completed Bash output. Press again to close |
| Ctrl+C | Clear or interrupt. Exit on an empty idle draft |

A large paste folds in the draft. Edit a folded paste to see the text.
Use `!command` to share its output with the model or `!!command` to keep
the command and output out of model history. Both run in the configured
environment and can appear on screen and in the in-memory inspector.

At approval time, inspect the actual command above the composer. Enter
approves the default selection, `e` edits a single command and `a` approves
and enables YOLO. A reply rejects. Destructive commands require a typed
`y` followed by Enter even in YOLO. Edited commands undergo another risk check.

## Inspect a run

A successful command shows one summary line. A successful test, build or
lint also shows up to 3 warning lines. A failed test, build or lint shows
up to 6 lines from its first error. Other failures show the last 3 lines.
Use `/commands` for the latest 64 calls with up to 64 KiB of recent text
per call. Use `/output` or Ctrl+O for the latest output. In an inspector,
scroll with arrows, Page Up/Down or Home/End. Type `/`, a search term and
Enter to jump to the first matching displayed line. Press `n` for the next
match. Esc leaves search or closes the view. The draft stays intact.

`/review` lists captured files, cumulative line counts, recent test and
build exit statuses, a suggested commit subject and up to 32 recent diffs.
These are observations between local pre-command and post-command snapshots.
A concurrent change can also appear. Counts include repeated edits and do
not represent the net Git diff. Checks preceding later observed changes
are marked. Review data lasts for the current process across conversation
branches. Remote or container commands and skipped files have no local diff.

### Restore one modification

1. Run `/revert` to list eligible edits. Match the ID and path to the change in `/review`.
2. Run `/revert 3` for edit 3. Check the file name printed above the prompt.
3. Type `restore 3` to replace the file. Any other answer cancels.

Restore is a local Unix operation. It keeps up to 32 edits to existing
regular text files up to 128 KiB each. It excludes additions, deletions,
incomplete captures, transformed text, symlinks and shared hard links.
It checks for the exact post-edit contents before replacing a file.
Restore newer edits first and avoid concurrent writers during replacement.
It preserves file mode and checks ownership. Extended metadata such as
ACLs and xattrs may be lost. The model does not receive a restore event.
Ask it to re-read affected files before continuing.

## Customize

- `/theme` cycles palettes. Choose `/theme ocean`, `/theme ember`, `/theme mono`
  or `/theme default`. NO_COLOR disables styling.
- `/settings compact` reduces the footer to one line. `/settings full`
  restores the working directory, branch when available, edit totals,
  step and elapsed time. These choices are session-local.
- The footer shows usage from the latest response when supplied. Set
  `BASHCRAB_CONTEXT_WINDOW` to the model's token capacity to show the ratio.
  It does not predict the next request size. Keep the value accurate
  if switching models with `/model`.
- For a vision-capable chat model with multimodal support, opt into
  Ctrl+V PNG paste with `BASHCRAB_IMAGE_PASTE=1`. Requires pngpaste on
  macOS or wl-paste or xclip on Linux, plus base64. The limit is 4 MiB.
  Submitting shares the image with the provider and may save it in the
  trajectory. Ordinary text paste uses the terminal's paste shortcut.

See [Conversation history](SESSIONS.md) for local archives, branching,
compaction, export, clipboard support and disabling automatic storage.
