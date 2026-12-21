+++
title = "Overview"
description = "A bash-only coding agent in Rust. Inspired by mini-swe-agent."
sort_by = "weight"
+++

<p class="lede">Inspired by <a href="https://mini-swe-agent.com/latest/">mini-swe-agent</a>. Written in Rust.</p>

{{ video(name="hero", width=1200, height=654, autoplay=true, alt="bashcrab fixes a failing test in a small Python project. It runs pytest and shows one failure. It reads slug.py, changes one line with sed, and runs pytest again. All 91 tests pass. Then bashcrab explains the cause and the fix.", caption="A real run with anthropic/claude-sonnet-5.5. Model waits are shortened.") }}

The only tool is bash. Every command waits for your approval. [Connect your ChatGPT plan, OpenRouter, or an OpenAI API key](@/install.md#connect-a-provider).

```sh
cargo install bashcrab --locked --version '=0.0.1-beta.2'
bashcrab
```

Cargo requires Rust 1.89 or newer. [Install with Homebrew or track main](@/install.md).

[Beta release notes](https://github.com/aliirz/bashcrab/releases/tag/v0.0.1-beta.2) · [crates.io](https://crates.io/crates/bashcrab) · [Homebrew tap](https://github.com/aliirz/homebrew-bashcrab)

<div class="features">
<div>

### Approvals

{{ figure(src="/img/approvals.png", term=true, width="2400", height="1308", alt="bashcrab shows a command that adds tests to two files and runs pytest. Under the command is the hint: enter run, reply rejects, a run all, e edit.") }}

Run, edit, or reject each command.

</div>
<div>

### Destructive gate

{{ figure(src="/img/destructive-gate.png", term=true, width="2400", height="1308", alt="In yolo mode, bashcrab stops before rm -rf build dist. The hint says: destructive: deletes, y+enter run, enter or text rejects.") }}

Deletes ask first, also in yolo mode.

</div>
<div>

### Steering

{{ figure(src="/img/steering.png", term=true, width="2400", height="1308", alt="While a slow lint script runs, the user types a note. bashcrab shows it as: queued: only touch slug.py, leave the tests alone.") }}

Queue a note while a command runs.

</div>
<div>

### Folded output

{{ figure(src="/img/long-output.png", term=true, width="2400", height="1308", alt="Verbose pytest output. bashcrab shows the last 8 lines under the line: N earlier lines, ctrl+o to expand.") }}

Ctrl+O opens the latest output. Use `/commands` to search earlier calls.

</div>
</div>

## Try the terminal

[Change colours with `/theme`](@/terminal.md#change-colours) · [Search `/commands`](@/terminal.md#find-a-command) · [Read a diff with `/review`](@/terminal.md#review-a-diff)

## Under the hood

[Trace the agent loop](@/how-it-works.md#the-agent-loop) to see what happens when the model requests Bash, gives an answer or needs to retry.

## Docs

[Install](@/install.md) · [Interactive terminal](@/terminal.md) · [Unattended runs](@/run.md) · [Config](@/config.md) · [Cookbook](@/cookbook.md) · [Compare](@/compare.md)
