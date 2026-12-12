+++
title = "Ledger"
weight = 2
description = "Read a pending command and decide what runs."
+++
Plain output is the default. Pass `--tui` to open the Ledger instead; it needs a terminal on both input and output, and falls back to plain output when either is piped. Read past commands above the pending command. Its risk line flags commands bashcrab recognizes as destructive; it cannot tell whether every command is safe.

## At a pending command

- **Enter** approves an ordinary command in confirm mode.
- **e** opens the command for editing.
- **r** rejects it. **i** lets you give the agent an instruction.
- For a command marked destructive, type **y** to confirm. Enter alone does not approve it.

## During the run

Use **j** and **k** to scroll; **o** toggles folded output. The status line shows the mode, step count, cost and working directory. Review the history before approving the next action: files persist, but a `cd` in one command does not carry over to the next.

Confirm is the starting mode. **m** cycles the display through confirm, step, yolo and human. Without `--tui`, the same modes print as plain output.

## Stop or steer a run

**Ctrl+C** once pauses the agent and asks for a comment. Type one to send the agent back with it, or leave it empty to continue. Press **Ctrl+C** a second time to end the run; the trajectory is still saved. A saved command records the text you approved, including any edit you made before running it.
