+++
title = "Ledger"
weight = 2
description = "Pass --tui to open the Ledger TUI. Read the pending command. Decide what runs."
+++

<p class="lede">Pass <code>--tui</code> to open the Ledger. Plain output is the default when you omit it.</p>

The Ledger needs a terminal on input and on output. If either stream is piped, bashcrab uses plain output. Past commands show above the pending command.

<div class="note">
<p>WARNING: The risk line marks commands that bashcrab classifies as destructive. It cannot tell if every command is safe.</p>
</div>

{{ figure(src="/img/ledger-approval.png", alt="Ledger approval card showing a pending cat README.md command, risk looks safe, text-entry hints, and a CONFIRM status bar with model, step, cost and elapsed time.", caption="Ledger frame from the ratatui renderer (deterministic fixture). Press Enter to approve. Type a note and press Enter to reject.", width="884", height="610") }}

## At a pending command

The approval field takes text first.

1. Press **Enter** on an empty field to run the command.
2. Type a comment and press Enter to reject the command with that note.

Press **Tab** on the empty field to enter shortcut mode. Then:

- Press **e** to edit the command.
- Press **r** to reject the command.
- Press **i** to send an instruction.
- Press **m** to cycle confirm, step, yolo, and human.
- Press **y** to copy a non-destructive command.
- Press **Shift-Y** to run a non-destructive command and switch to yolo.

WARNING: For a destructive command, **Enter** alone is not enough. **Shift-Y** alone is not enough.

1. Type **y**.
2. Press Enter.

The card shows this rule when you try the wrong action.

## During the run

1. Press **j** or **k** to scroll.
2. Press **o** to toggle folded output.

The status line shows the mode, step count, cost, and working directory. While the agent waits, the status line shows progress.

After a command in a local Git worktree, the Ledger shows a unified diff. The diff covers small text files that the command changed. The diff compares those files before and after that command. Earlier edits do not show as new work. Binary files, symlinks, sensitive paths, and incomplete snapshots are skipped. Container and remote commands get no diff.

Long output shows the first five lines and the last five lines. Follow the `full output:` path for the rest.

Review the history before you approve the next action. Files persist. A `cd` in one command does not apply to the next command.

Confirm is the starting mode. Press **m** to cycle confirm, step, yolo, and human. Without `--tui`, the same modes print as plain output.

## Commands at a prompt

At an approval field or the task prompt, a slash command changes the session. It does not reject the pending command.

- `/h` prints the list.
- `/model` opens the model picker and keeps the current prompt. The next request uses the new model.
- `/c`, `/y`, and `/u` switch confirm, yolo, and human mode.
- `/m` starts a multiline comment.

## Stop or steer a run

1. Press **Ctrl+C** once to pause the agent.
2. Type a comment to send the agent back with that note.
3. Leave the comment empty to continue.
4. Press **Ctrl+C** a second time to end the run.

The trajectory is still saved. A saved command records the text that you approved, including any edit.
