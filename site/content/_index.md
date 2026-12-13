+++
title = "Overview"
description = "Use bashcrab to review shell commands and follow a coding task in your terminal."
sort_by = "weight"
+++
Inspired by [mini-swe-agent](https://mini-swe-agent.com/latest/). Written in Rust.

Give bashcrab a task in your checkout. It prints plain output by default and asks before each command. Add `--tui` for the Ledger, where you can read the next command, edit it, or send the agent back with a note before anything runs.

## Build from source

With Rust 1.89 or newer:

```sh
git clone https://github.com/aliirz/bashcrab
cd bashcrab
git switch --detach a7a884a
cargo install --path . --locked
```

## Try a read-only task

[Set up a model](@/install.md), then ask a question about the checkout. Typing `/model` at the task prompt opens the same picker.

```sh
bashcrab --tui -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Which file defines the CLI?"
```

The default configuration asks the model for a bash tool call. Each command starts in its own shell. You can approve commands in the [Ledger](@/ledger.md) or save a record with [Run](@/run.md).

## Read the manual

[Config](@/config.md) explains how to layer settings. The [Cookbook](@/cookbook.md) shows how to run the agent from Rust.
