+++
title = "Install"
weight = 1
description = "Build bashcrab from source on macOS or Linux and connect a model. No published package yet."
+++

<p class="lede">Build from source on macOS or Linux. There is no published package yet.</p>

## Build from this repository

Check `rustc --version` for **1.89 or newer**. System packages older than 1.89 will fail to build — use [rustup](https://rustup.rs/).

```sh
git clone https://github.com/aliirz/bashcrab
cd bashcrab
git switch main
cargo install --path . --locked
bashcrab --version
```

<!-- After the v0.1.0 crates.io publish, prefer:
cargo install bashcrab --locked
and keep the source build for people tracking main. -->

If your shell cannot find the command, add Cargo’s binary directory (usually `~/.cargo/bin`) to your `PATH`.

Shell completion covers the flags and config names:

```sh
bashcrab --install-completion
```

`--show-completion` prints the script instead of installing it, for a shell it does not detect.

## Connect a model

On a terminal, the first interactive run asks for your setup. When no model is configured, bashcrab fetches OpenRouter's public model list and lets you pick one, then asks for `OPENROUTER_API_KEY` if the environment does not already have it. Both choices go into the global `.env` file.

Change the default later with `/model` at a prompt, or manage the file with `bashcrab-extra`:

```sh
bashcrab-extra config setup
bashcrab-extra config set OPENROUTER_API_KEY sk-or-...
bashcrab-extra config path
```

Keys in your shell environment also work. Keep them out of your checkout. Use a model ID available to your account; model calls can incur charges.

The model name chooses the provider, and each provider reads its own key. An `openrouter/` prefix sends the request to OpenRouter with `OPENROUTER_API_KEY`; `openai/`, `anthropic/`, `gemini/` and `deepseek/` go straight to those providers with `OPENAI_API_KEY`, `ANTHROPIC_API_KEY` and so on.

```sh
bashcrab -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "List the test directories in this checkout"
```

Start in a disposable checkout. Local commands run with your permissions. The terminal shows plain output by default; add `--tui` for the [Ledger](@/ledger.md) while you learn what the agent runs.

## Troubleshooting

- **Rust version**: `rustc --version` must report 1.89 or newer.
- **Command not found**: ensure `~/.cargo/bin` is on `PATH`, then open a new shell.
- **Model / key errors**: confirm the model ID your account can use, and that the matching `*_API_KEY` is set (`bashcrab-extra config path`).
- **Pinned docs**: this manual tracks `main`. After a tagged release, prefer the tag’s notes over older commit hashes.
