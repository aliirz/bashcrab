+++
title = "Install"
weight = 1
description = "Build bashcrab from source on macOS or Linux. Connect a model. No published package yet."
+++

<p class="lede">Build bashcrab from source on macOS or Linux. There is no published package yet.</p>

## Build from this repository

Check `rustc --version`. You need **1.89 or newer**.

CAUTION: System packages older than 1.89 fail the build. Install Rust with [rustup](https://rustup.rs/).

1. Clone this repository.
2. Switch to `main`.
3. Install the binary with Cargo.
4. Check the version.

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

If the shell does not find `bashcrab`, add `~/.cargo/bin` to your `PATH`.

Install shell completion for flags and config names:

```sh
bashcrab --install-completion
```

`--show-completion` prints the script. Use it when the shell is not detected.

## Connect a model

On the first interactive run in a terminal, bashcrab asks for setup.

If no model is set, bashcrab loads the OpenRouter public model list. Select a model. If `OPENROUTER_API_KEY` is missing, bashcrab asks for the key. Both values go into the global `.env` file.

Change the default later with `/model` at a prompt. Or manage the file with `bashcrab-extra`:

```sh
bashcrab-extra config setup
bashcrab-extra config set OPENROUTER_API_KEY sk-or-...
bashcrab-extra config path
```

You can also set keys in the shell environment. Do not put keys in your checkout.

WARNING: Model calls can incur charges. Use a model ID that your account can use.

The model name selects the provider. Each provider reads its own key.

- `openrouter/` uses `OPENROUTER_API_KEY`.
- `openai/`, `anthropic/`, `gemini/`, and `deepseek/` use that provider key (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, and so on).

```sh
bashcrab -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "List the test directories in this checkout"
```

WARNING: Local commands run with your permissions. Start in a disposable checkout.

The terminal shows plain output by default. The [interactive terminal](@/ledger.md) is the default.

## Troubleshooting

1. **Rust version.** Run `rustc --version`. The version must be 1.89 or newer.
2. **Command not found.** Put `~/.cargo/bin` on `PATH`. Open a new shell.
3. **Model or key errors.** Check the model ID and the matching `*_API_KEY`. Run `bashcrab-extra config path`.
4. **Pinned docs.** This manual tracks `main`. After a tagged release, use the tag notes.
