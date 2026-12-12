+++
title = "Install"
weight = 1
description = "Build the documented revision and connect a model."
+++
Build bashcrab from source on macOS or Linux. There is no published package yet.

## Build this revision

Check `rustc --version` for **1.89 or newer**. The checkout below matches this edition of the manual.

```sh
git clone https://github.com/aliirz/bashcrab
cd bashcrab
git switch --detach 60abd26f
cargo install --path . --locked
bashcrab --version
```

If your shell cannot find the command, add Cargo’s binary directory (usually `~/.cargo/bin`) to your `PATH`.

## Connect a model

On a terminal, the first interactive run asks for a default model and an API key, then writes both to the global `.env` file. Run the setup again, or change a single value, with `bashcrab-extra`:

```sh
bashcrab-extra config setup
bashcrab-extra config set OPENROUTER_API_KEY sk-or-...
bashcrab-extra config path
```

Keys in your shell environment also work. Keep them out of your checkout. Use a model ID available to your account; model calls can incur charges.

```sh
bashcrab --model-class openrouter -m openai/gpt-4o \
  -t "List the test directories in this checkout"
```

Start in a disposable checkout. Local commands run with your permissions. Leave confirmation on while you learn the [Ledger](@/ledger.md).
