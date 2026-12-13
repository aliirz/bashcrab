+++
title = "Cookbook"
weight = 5
description = "Run the hello_world example and a few mix-and-match recipes from the repo."
+++

<p class="lede">The <code>hello_world</code> example runs the agent loop without the Ledger.</p>

It takes a model, a local execution environment and a plain UI.

## Run the example

From a checkout of this repository, set the key for your model, then run the example in an environment where it is okay to execute commands without confirmation:

```sh
cargo run --example hello_world -- \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Print the working directory" \
  -o hello.traj.json
```

## Inside the loop

This excerpt from [`hello_world.rs`](https://github.com/aliirz/bashcrab/blob/main/examples/hello_world.rs) shows where the pieces meet. The example configures the model and environment before this call.

```rust
let mut agent = DefaultAgent::new(
    Arc::new(model) as Arc<dyn Model>,
    Arc::new(env) as Arc<dyn Environment>,
    cfg,
    Box::new(PlainUi::yolo()),
);
let result = agent.run(&task).await?;
```

Read `exit_status` from the result. Open `hello.traj.json` to see the commands and observations in order. For a shell script rather than a Rust application, use an [unattended run](@/run.md).

## More recipes

**Text fences** — keep tool-calling off and parse fenced shell commands:

```sh
bashcrab -c mini_textbased.yaml --model-class litellm_textbased \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "List the crates in this workspace"
```

**Docker** — run the agent’s shell inside an image (see [Config](@/config.md)):

```sh
bashcrab --environment-class docker --image python:3.12-slim \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "python -V && pip -V"
```

**Template variables** — from Rust, pass extra vars into the instance template with `agent.run_with_vars(task, map![("repo", json!("…"))])`. The shell cookbook in [`docs/cookbook.md`](https://github.com/aliirz/bashcrab/blob/main/docs/cookbook.md) covers the same mix-and-match table.
