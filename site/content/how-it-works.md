+++
title = "How it works"
weight = 7
description = "Trace a Bash call, an answer or a retry through the agent loop."
+++

## The agent loop

Ask Bashcrab to fix a failing test. It might run the test, read the affected file, edit it and run the test again. Each result helps the model decide what to do next. **Bash is the only tool the model can call.**

Choose a reply below to highlight its path through the loop.

{{ agent_loop() }}

### What you see in the terminal

| On screen | What's happening |
| --- | --- |
| Waiting for model | Bashcrab checked the step, cost and time limits and sent the conversation to the provider. The timer shows elapsed time. |
| Approval | The model proposed an action through a tool call or a fenced command. Inspect the full command, edit it or reject it with a note. |
| Running command | Bashcrab executes the approved command in the configured environment. A nonzero exit or a command timeout can give the model useful feedback. |
| Model reply format error | The response could not be used. Repeated failures can stop the run with `RepeatedFormatError`. |
| Prompt after an answer | The turn is complete. Ask a follow-up or open [the session review](@/terminal.md#review-a-diff). |

The agent checkpoints progress as it goes. Each shell starts fresh, so a later command needs its own `cd`. The conversation retains earlier observations.

bashcrab sets no step or cost limit by default. If a run in a terminal reaches a limit that you set, bashcrab asks for a new limit. A hard time limit ends the run. Pressing **Esc** during work interrupts the current step and brings pending input back to the editor.

[Read the agent loop on GitHub](https://github.com/aliirz/bashcrab/blob/main/src/agent/mod.rs)

## Test the loop locally

| What changed | Start with |
| --- | --- |
| Prompt editing and shortcuts | `cargo test --lib terminal_input` |
| Transcript rendering or diff snapshots | `cargo test --lib agent::display` and `cargo test --lib agent::change_diff` |
| Model requests and observations | `cargo test --test toolcall_mock` |
| The edit and verification loop | `cargo test --test e2e_fixture_repo` |
| The whole terminal session | `cargo build --locked --bin bashcrab` followed by `python3 scripts/inline_terminal_probe.py` |

[Browse the tests](https://github.com/aliirz/bashcrab/tree/main/tests) · [Read the CI workflow](https://github.com/aliirz/bashcrab/blob/main/.github/workflows/ci.yml)
