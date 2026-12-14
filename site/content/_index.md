+++
title = "Overview"
description = "A bash-only coding agent written in Rust, inspired by mini-swe-agent. The only tool is bash. Approve commands in one scrolling terminal conversation."
sort_by = "weight"
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Written in Rust.</p>

bashcrab is a bash-only coding agent. The only tool is bash.

1. Give bashcrab a task in your checkout.
2. Read the command that bashcrab shows.
3. Approve the command before it runs.

Plain output is the default. Both old UI flags now select the same terminal interface. In the terminal you can edit the command or send a note before the command runs.

An illustrative conversation:

```text
> Explain how this project is tested.

I will read the README first.
$ cat README.md
  enter run · reply rejects · a+enter run all · e+enter edit
  Tests: cargo test

Run cargo test from the repository root.

> Ask bashcrab to do something…
```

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


The default configuration asks the model for a bash tool call. Each command starts in its own shell. Approve commands in the [Interactive terminal](@/ledger.md). Save a trajectory with an [unattended run](@/run.md).

## Compare with mini-swe-agent

See [Compare](@/compare.md) for language, UI, environments, and cold-start numbers. Those facts come from this repository README and `BENCHMARKS.md` only.

## Manual

[Install](@/install.md) · [Interactive terminal](@/ledger.md) · [Unattended runs](@/run.md) · [Config](@/config.md) · [Cookbook](@/cookbook.md)
