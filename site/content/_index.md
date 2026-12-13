+++
title = "Overview"
description = "A bash-only coding agent written in Rust, inspired by mini-swe-agent. The only tool is bash. Approve each command in plain scrollback or the Ledger TUI."
sort_by = "weight"
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Written in Rust.</p>

bashcrab is a bash-only coding agent. The only tool is bash.

1. Give bashcrab a task in your checkout.
2. Read the command that bashcrab shows.
3. Approve the command before it runs.

Plain output is the default. Pass `--tui` to open the Ledger. In the Ledger you can edit the command or send a note before the command runs.

{{ figure(src="/img/plain-scrollback.png", alt="Terminal transcript of bashcrab in plain mode: the agent proposes cat README.md, waits for Enter to confirm, then prints the README and submits a short answer.", caption="Plain scrollback from a deterministic fixture run. No API key. Each command waits for approval.", width="985", height="680") }}

<div class="transcript" data-reveal-transcript aria-label="Plain scrollback transcript">
<pre><code><span class="line">── step 1 · $0.00 · 00:00 ──</span>
<span class="line">I will read the README without changing files.</span>
<span class="line">$ cat README.md</span>
<span class="line">Execute 1 action(s)? Enter to confirm…</span>
<span class="line">✓ 0 · 1 ms · 2 lines</span>
<span class="line">  bashcrab - a bash-only coding agent.</span>
<span class="line">  Inspired by mini-swe-agent. Written in Rust.</span>
<span class="line">✓ Submitted · 2 steps</span></code></pre>
</div>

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
bashcrab --tui -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Which file defines the CLI?"
```

{{ figure(src="/img/ledger-approval.png", alt="bashcrab Ledger TUI with a pending-command card for cat README.md, a risk line that says looks safe, and a CONFIRM status bar showing step and cost.", caption="Ledger approval card (`bashcrab --tui`). The risk line marks known destructive patterns. It does not judge every command.", width="884", height="610") }}

The default configuration asks the model for a bash tool call. Each command starts in its own shell. Approve commands in the [Ledger](@/ledger.md). Save a trajectory with an [unattended run](@/run.md).

## Compare with mini-swe-agent

See [Compare](@/compare.md) for language, UI, environments, and cold-start numbers. Those facts come from this repository README and `BENCHMARKS.md` only.

## Manual

[Install](@/install.md) · [Ledger](@/ledger.md) · [Unattended runs](@/run.md) · [Config](@/config.md) · [Cookbook](@/cookbook.md)
