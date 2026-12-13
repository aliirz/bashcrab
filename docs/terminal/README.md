# Plain terminal: before and after

Play the same two-step task in a 100×30 terminal:

```sh
asciinema play docs/terminal/before.cast
asciinema play docs/terminal/after.cast
```

**Task:** “Inspect this disposable Git repository and summarize what it demonstrates. Then submit.” The baseline is the installed `ba87f8d` build (merged into `main` at `a7a884a`). The second recording uses this branch's debug binary. In the second cast, look for the repo and task instead of the system and instance templates, `$0.0003` and `$0.0018` in the two model-usage headers, reasoning above each barred command, and the inspect command after the final trajectory path.

Both are asciinema v2 recordings of real CLI output on a controlling PTY (`TERM=xterm-256color`, `NO_COLOR` unset). Both used the same disposable `repo` on `main` at `aaa48c9`, isolated config and home, `-y`, and `confirm_exit: false`. A synthetic loopback OpenRouter endpoint returned two tool calls, without paid inference:

1. `git status --short; printf '\nREADME.md:\n'; sed -n '1,20p' README.md`
2. `echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo 'synthetic demo repository'`

The endpoint reported the costs above. Only the gaps between output chunks were shortened (maximum 200 ms); the output bytes were not edited. The recordings don't exercise approval, a failure, or a file edit. For executable fixtures covering those paths, run:

```sh
cargo test --test plain_transcript_snapshots --test plain_readability --test plain_approval_visibility
```
