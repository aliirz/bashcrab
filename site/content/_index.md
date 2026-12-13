+++
title = "Overview"
description = "A bash-only coding agent written in Rust, inspired by mini-swe-agent. Approve each command in plain scrollback or the Ledger TUI."
sort_by = "weight"
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Written in Rust.</p>

Give bashcrab a task in your checkout. It prints plain output by default and asks before each command. Add `--tui` for the Ledger, where you can read the next command, edit it, or send the agent back with a note before anything runs.

{{ figure(src="/img/plain-scrollback.png", alt="Terminal transcript of bashcrab in plain mode: the agent proposes cat README.md, waits for Enter to confirm, then prints the README and submits a short answer.", caption="Plain scrollback from a deterministic fixture run — no API key. Each command still asks before it runs.", width="985", height="680") }}

<div class="transcript" data-reveal-transcript aria-label="Plain scrollback transcript">
<pre><code><span class="line">── step 1 · $0.00 · 00:00 ──</span>
<span class="line">I will read the README without changing files.</span>
<span class="line">$ cat README.md</span>
<span class="line">Execute 1 action(s)? Enter to confirm…</span>
<span class="line">✓ 0 · 1 ms · 2 lines</span>
<span class="line">  bashcrab — a bash-only coding agent.</span>
<span class="line">  Inspired by mini-swe-agent. Written in Rust.</span>
<span class="line">✓ Submitted · 2 steps</span></code></pre>
</div>

## Build from source

With Rust 1.89 or newer. There is no crates.io release yet; build from this repository:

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

[Set up a model](@/install.md), then ask about the tree. Typing `/model` at the task prompt opens the same picker.

```sh
bashcrab --tui -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Which file defines the CLI?"
```

{{ figure(src="/img/ledger-approval.png", alt="bashcrab Ledger TUI with a pending-command card for cat README.md, a risk line that says looks safe, and a CONFIRM status bar showing step and cost.", caption="Ledger approval card (`bashcrab --tui`). The risk line flags known-destructive patterns; it cannot judge every command.", width="884", height="610") }}

The default configuration asks the model for a bash tool call. Each command starts in its own shell. Approve commands in the [Ledger](@/ledger.md), or save a trajectory with an [unattended run](@/run.md).

## Why bashcrab

See [Compare](@/compare.md) for how bashcrab sits next to mini-swe-agent on language, UI, environments and cold start. Claims there come from this repository’s README and `BENCHMARKS.md` only.

## Read the manual

[Config](@/config.md) explains layering. [CLI](@/cli.md) lists the flags. [Trajectories](@/trajectories.md) shows the saved JSON. The [Cookbook](@/cookbook.md) runs the agent from Rust.
