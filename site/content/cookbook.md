+++
title = "Cookbook"
weight = 5
description = "Run the hello_world example. Mix text fences, Docker, and template variables."
+++

<p class="lede">The <code>hello_world</code> example runs the agent loop without the interactive editor. It runs commands without confirmation.</p>

```sh
cargo run --example hello_world -- \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "Print the working directory" \
  -o hello.traj.json
```

From [`hello_world.rs`](https://github.com/aliirz/bashcrab/blob/main/examples/hello_world.rs):

```rust
let mut agent = DefaultAgent::new(
    Arc::new(model) as Arc<dyn Model>,
    Arc::new(env) as Arc<dyn Environment>,
    cfg,
    Box::new(PlainUi::yolo()),
);
let result = agent.run(&task).await?;
```

## Recipes

### Text fences

```sh
bashcrab -c mini_textbased.yaml --model-class litellm_textbased \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "List the crates in this workspace"
```

### Docker

```sh
bashcrab --environment-class docker --image python:3.12-slim \
  -m openrouter/anthropic/claude-sonnet-4.5 \
  -t "python -V && pip -V"
```

See [Config](@/config.md).

### Template variables

`agent.run_with_vars(task, map![("repo", json!("…"))])` passes extra variables into the instance template. See [`docs/cookbook.md`](https://github.com/aliirz/bashcrab/blob/main/docs/cookbook.md).
