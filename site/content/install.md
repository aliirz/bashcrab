+++
title = "Install"
weight = 1
description = "Build bashcrab from source on macOS or Linux and set a model."
+++

Rust 1.89 or newer. No crates.io release yet.

```sh
git clone https://github.com/aliirz/bashcrab
cd bashcrab
cargo install --path . --locked
bashcrab --version
```

<!-- After the v0.1.0 crates.io publish, prefer:
cargo install bashcrab --locked
and keep the source build for people tracking main. -->

If the shell cannot find `bashcrab`, add `~/.cargo/bin` to `PATH`.

```sh
bashcrab --install-completion   # --show-completion prints the script
```

## Model

The first interactive run asks for a model from the OpenRouter list and for `OPENROUTER_API_KEY`. Both go into the global `.env` file. `/model` changes the default later.

```sh
bashcrab-extra config setup
bashcrab-extra config set OPENROUTER_API_KEY sk-or-...
bashcrab-extra config path
```

The model name prefix picks the provider and its key: `openrouter/` → `OPENROUTER_API_KEY`. `openai/`, `anthropic/`, `gemini/`, and `deepseek/` → `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, and so on.

```sh
bashcrab -m openrouter/anthropic/claude-sonnet-4.5 -t "List the test directories"
```
