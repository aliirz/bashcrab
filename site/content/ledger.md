+++
title = "Ledger"
weight = 2
description = "Open the Ledger TUI with --tui to read a pending command and decide what runs."
+++

<p class="lede">Pass <code>--tui</code> to open the Ledger. Plain output is the default when you omit it.</p>

The Ledger needs a terminal on both input and output, and falls back to plain output when either is piped. Read past commands above the pending command.

<div class="note">
<p>Its risk line flags commands bashcrab recognizes as destructive; it cannot tell whether every command is safe.</p>
</div>

{{ figure(src="/img/ledger-approval.png", alt="Ledger approval card showing a pending cat README.md command, risk looks safe, text-entry hints, and a CONFIRM status bar with model, step, cost and elapsed time.", caption="Real Ledger frame from bashcrab’s ratatui renderer (deterministic fixture). Approve with Enter, or type a note to reject.", width="884", height="610") }}

## At a pending command

The approval field takes text first. **Enter** on an empty field runs the command. Type a comment and press Enter to reject the command with that note.

Press **Tab** on the empty field to enter shortcut mode, then:

- **e** edits the command. **r** rejects it. **i** sends an instruction instead.
- **m** cycles confirm, step, yolo and human.
- **y** copies the command when it is not destructive; **Shift-Y** runs it and switches to yolo.

For a command marked destructive, neither Enter nor **Shift-Y** is enough. Type **y** and then press Enter. The card says so when you try.

## During the run

Use **j** and **k** to scroll; **o** toggles folded output. The status line shows the mode, step count, cost and working directory. While the agent waits, the status line keeps reporting progress.

After a command in a local Git worktree, the Ledger shows a unified diff of small text files the command changed. It compares the files immediately before and after that command, so your earlier edits do not appear as new work. Binary files, symlinks, sensitive paths and incomplete snapshots are skipped. Container and remote commands get no diff.

Long output collapses to its first and last five lines. Follow the `full output:` path for the rest.

Review the history before approving the next action: files persist, but a `cd` in one command does not carry over to the next.

Confirm is the starting mode. **m** cycles the display through confirm, step, yolo and human. Without `--tui`, the same modes print as plain output.

## Commands at a prompt

At an approval field or the task prompt, a slash command changes the session instead of rejecting the command. `/h` prints the list. `/model` opens the model picker and keeps the prompt you were at, so the next request uses the model you choose. `/c`, `/y` and `/u` switch confirm, yolo and human mode, and `/m` starts a multiline comment.

## Stop or steer a run

**Ctrl+C** once pauses the agent and asks for a comment. Type one to send the agent back with it, or leave it empty to continue. Press **Ctrl+C** a second time to end the run; the trajectory is still saved. A saved command records the text you approved, including any edit you made before running it.
