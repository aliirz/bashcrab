+++
title = "Install"
weight = 1
description = "Build bashcrab from source on macOS or Linux and set a model."
+++

Choose one method to install [v0.0.1-beta.1](https://github.com/aliirz/bashcrab/releases/tag/v0.0.1-beta.1) on macOS or Linux. Both build `bashcrab`, `bashcrab-extra` and `bashcrab-e` from source.

## Homebrew

The [Homebrew tap](https://github.com/aliirz/homebrew-bashcrab) installs Rust as a build dependency.

```sh
brew tap aliirz/bashcrab
# On Homebrew versions that require trust for third-party formulas
brew trust --formula aliirz/bashcrab/bashcrab
brew install aliirz/bashcrab/bashcrab
```

## Cargo

Install from [crates.io](https://crates.io/crates/bashcrab) with Rust 1.89 or newer. Pin the exact version to select the beta.

```sh
cargo install bashcrab --locked --version '=0.0.1-beta.1'
```

## Check the installation

Run `bashcrab --version` to confirm the beta, then start `bashcrab` in the repository you want to work on.

## Development builds

Install the latest `main` build on macOS or Linux with Rust 1.89 or newer. Run the same command again to update.

```sh
cargo install --locked --git https://github.com/aliirz/bashcrab --branch main --bin bashcrab
bashcrab --version
```

If the shell cannot find `bashcrab`, add `~/.cargo/bin` to `PATH`.

```sh
bashcrab --install-completion   # --show-completion prints the script
```

Start `bashcrab` in the repository you want to work on. If an older copy starts, use `command -v bashcrab` to see which executable your shell found. Development builds can share the same version number.

## Optional tools

The main branch command above includes only `bashcrab`. To add the config and trajectory tools, install the two helper binaries.

```sh
cargo install --locked --git https://github.com/aliirz/bashcrab --branch main --bin bashcrab-extra --bin bashcrab-e
```

Alternatively, build all three binaries from a fresh checkout.

```sh
git clone https://github.com/aliirz/bashcrab
cd bashcrab
cargo install --path . --locked
```

## Connect a provider

In beta 2, run `bashcrab auth login` to choose a provider. You can keep each connection and switch between them with `/model` and **Tab**. A switch sends the conversation and command history to the selected provider on the next turn.

### ChatGPT plan

```sh
bashcrab auth login chatgpt
```

Continue in the browser on the same machine. Choose your workspace, approve plan access, and select a model in the terminal. Eligible requests use your ChatGPT plan allowance or available credits. Codex installation is optional.

### API keys

```sh
bashcrab auth login openrouter
bashcrab auth login openai
```

Choose the command for your provider. The OpenAI API uses separate billing. Each command uses an existing key or prompts for one with hidden input. Without a configured model, the first launch opens the OpenRouter catalog.

### Manage connections

```sh
bashcrab auth status
bashcrab auth logout chatgpt
```

Logout disconnects the named provider. For API keys it removes the locally saved value. A key exported in the shell still applies.

```sh
bashcrab-extra config setup
bashcrab-extra config path
```

The model name prefix picks the provider and its key: `openrouter/` → `OPENROUTER_API_KEY`. `openai/`, `anthropic/`, `gemini/`, and `deepseek/` → `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, and so on.

```sh
bashcrab -m openrouter/anthropic/claude-sonnet-4.5 -t "List the test directories"
```
