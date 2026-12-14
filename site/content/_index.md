+++
title = "Overview"
description = "A bash-only coding agent written in Rust, inspired by mini-swe-agent. The only tool is bash. Approve commands in one scrolling terminal conversation."
sort_by = "weight"
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Written in Rust.</p>

{{ video(name="hero", width=1200, height=654, autoplay=true, alt="bashcrab fixes a failing test in a small Python project. It runs pytest and shows one failure. It reads slug.py, changes one line with sed, and runs pytest again. All 91 tests pass. Then bashcrab explains the cause and the fix.", caption="A real run with anthropic/claude-sonnet-5.5. Each command waits for Enter. Model waits are shortened.") }}

bashcrab is a bash-only coding agent. The only tool is bash.

1. Give bashcrab a task in your checkout.
2. Read the command that bashcrab shows.
3. Approve the command before it runs.

bashcrab uses one inline terminal. You can edit a command or send a note before the command runs.

<div class="features">
<div>

### Approve with one key

{{ figure(src="/img/approvals.png", term=true, width="2400", height="1308", alt="bashcrab shows a command that adds tests to two files and runs pytest. Under the command is the hint: enter run, reply rejects, a run all, e edit.") }}

Press Enter to run the command. Press `e` to edit it. Press `a` to run all commands.

</div>
<div>

### Safe by default

{{ figure(src="/img/destructive-gate.png", term=true, width="2400", height="1308", alt="In yolo mode, bashcrab stops before rm -rf build dist. The hint says: destructive: deletes, y+enter run, enter or text rejects.") }}

bashcrab asks before it runs `rm -rf`, also in yolo mode. Type `y`, then press Enter.

</div>
<div>

### Steer while it works

{{ figure(src="/img/steering.png", term=true, width="2400", height="1308", alt="While a slow lint script runs, the user types a note. bashcrab shows it as: queued: only touch slug.py, leave the tests alone.") }}

Type a note while a command runs. bashcrab sends it with the next request.

</div>
<div>

### Long output stays short

{{ figure(src="/img/long-output.png", term=true, width="2400", height="1308", alt="Verbose pytest output. bashcrab shows the last 20 lines under the line: 60 earlier lines, ctrl+o to expand.") }}

bashcrab shows the last 20 lines. Press Ctrl+O to show all lines.

</div>
</div>

See the [Interactive terminal](@/terminal.md) for the clips and all keys.

## Build from source

You need Rust 1.89 or newer. There is no crates.io release yet.

1. Clone this repository.
2. Switch to `main`.
3. Install the binary with Cargo.

```sh
git clone https://github.com/aliirz/bashcrab
cd bashcrab
git switch main
cargo install --path . --locked
```

<!-- After v0.1.0 is on crates.io, lead with:
cargo install bashcrab --locked
and keep the source build as the option for tracking main. -->

## Ask a question about the checkout

1. [Set up a model](@/install.md).
2. Ask a question about the tree.
3. Type `/model` at the task prompt to open the model picker.

```sh
bashcrab -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Which file defines the CLI?"
```


The default configuration asks the model for a bash tool call. Each command starts in its own shell. Approve commands in the [Interactive terminal](@/terminal.md). Save a trajectory with an [unattended run](@/run.md).

## Compare with mini-swe-agent

See [Compare](@/compare.md) for language, UI, environments, and cold-start numbers. Those facts come from this repository README and `BENCHMARKS.md` only.

## Manual

[Install](@/install.md) · [Interactive terminal](@/terminal.md) · [Unattended runs](@/run.md) · [Config](@/config.md) · [Cookbook](@/cookbook.md)
