+++
title = "Cookbook"
weight = 5
description = "Run the hello_world example. Mix text fences, Docker, and template variables."
+++

<p class="lede">The <code>hello_world</code> example runs the agent loop without the interactive editor.</p>

The example uses a model, a local execution environment, and a plain UI.

## Run the example

WARNING: The example runs commands without confirmation. Use an environment where that is safe.

1. Open a checkout of this repository.
2. Set the key for your model.
3. Run the example.

```sh
cargo run --example hello_world -- \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Print the working directory" \
  -o hello.traj.json
```

## Inside the loop

This excerpt from [`hello_world.rs`](https://github.com/aliirz/bashcrab/blob/main/examples/hello_world.rs) shows where the pieces meet. The example configures the model and the environment before this call.

```rust
let mut agent = DefaultAgent::new(
    Arc::new(model) as Arc<dyn Model>,
    Arc::new(env) as Arc<dyn Environment>,
    cfg,
    Box::new(PlainUi::yolo()),
);
let result = agent.run(&task).await?;
```

1. Read `exit_status` from the result.
2. Open `hello.traj.json` to see the commands and observations in order.

For a shell script instead of a Rust application, use an [unattended run](@/run.md).

## More recipes

### Text fences

Keep tool-calling off. Parse fenced shell commands:

```sh
bashcrab -c mini_textbased.yaml --model-class litellm_textbased \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "List the crates in this workspace"
```

### Docker

Run the agent shell inside an image. See [Config](@/config.md).

```sh
bashcrab --environment-class docker --image python:3.12-slim \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "python -V && pip -V"
```

### Template variables

From Rust, pass extra variables into the instance template with `agent.run_with_vars(task, map![("repo", json!("…"))])`. See [`docs/cookbook.md`](https://github.com/aliirz/bashcrab/blob/main/docs/cookbook.md) for the mix-and-match table.
