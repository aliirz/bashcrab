# First-run terminal experience

Ali chose mini-style plain output by default, with Ledger opt-in. Keeping Ledger as the default and adding a permanent transcript would retain its command cards but still replace the screen during an ordinary run. Generating an extra model summary would change cost, history, and the meaning of a submission; don't do that.

Run a read-only repository summary task from a real terminal. Show assistant replies as they arrive, before command approval and finish, in ordinary scrollback. Keep command confirmation, slash commands, Ctrl+C and trajectory semantics. Retain explicit `--no-tui` and offer `--tui` for Ledger. A failed Ledger approval screen must not approve a command. Hide interactive credential input; an existing secret must never appear in prompts. Use synthetic credentials and a temporary repository for testing. Ship through integration to main after verification; no release publishing.
