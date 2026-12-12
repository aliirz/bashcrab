+++
title = "Cookbook"
weight = 5
description = "Run the library example and inspect the result."
+++
The `hello_world` example runs the agent loop without the Ledger. It takes a model, a local execution environment and a plain UI.

## Run the example

From the documented checkout, set the key for your model, then run the example in an environment where it is okay to execute commands without confirmation:

```sh
cargo run --example hello_world -- \
  -m openai/gpt-4o -t "Print the working directory" \
  -o hello.traj.json
```

## Inside the loop

This excerpt from [`hello_world.rs`](https://github.com/aliirz/bashcrab/blob/cb6dd758/examples/hello_world.rs) shows where the pieces meet. The example configures the model and environment before this call.

```rust
let mut agent = DefaultAgent::new(
    Arc::new(model) as Arc<dyn Model>,
    Arc::new(env) as Arc<dyn Environment>,
    cfg,
    Box::new(PlainUi::yolo()),
);
let result = agent.run(&task).await?;
```

Read `exit_status` from the result. Open `hello.traj.json` to see the commands and observations in order. For a shell script rather than a Rust application, use [`bashcrab run`](@/run.md).
