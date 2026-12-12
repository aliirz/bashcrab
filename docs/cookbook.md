# Cookbook (G38)

Rust bindings for bashcrab, mirroring the [mini-swe-agent cookbook](https://mini-swe-agent.com/latest/advanced/cookbook/).

## Hello world

```bash
export OPENROUTER_API_KEY=sk-or-...
cargo run --example hello_world -- -t "Create a file hello.txt with hi"
```

Or as a library:

```rust
use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use std::sync::Arc;

# async fn demo() -> anyhow::Result<()> {
let model = OpenRouterModel::new(OpenRouterConfig {
    model_name: "anthropic/claude-sonnet-4".into(),
    api_key: std::env::var("OPENROUTER_API_KEY").ok(),
    ..Default::default()
})?;
let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
let mut agent = DefaultAgent::new(
    Arc::new(model) as Arc<dyn Model>,
    Arc::new(env) as Arc<dyn Environment>,
    AgentConfig {
        system_template: "You are helpful.".into(),
        instance_template: "{{task}}".into(),
        step_limit: 10,
        cost_limit: 1.0,
        wall_time_limit_seconds: 0,
        max_consecutive_format_errors: 3,
        output_path: None,
        mode: "yolo".into(),
        whitelist_actions: vec![],
        confirm_exit: false,
    },
    Box::new(PlainUi::yolo()),
);
let result = agent.run("echo hello").await?;
println!("{result:?}");
# Ok(())
# }
```

## Mix & match

| Piece | How |
|-------|-----|
| Tool-calling (mini default) | `ActionMode::ToolCalling` / `model_class: openrouter` |
| Text fences | `ActionMode::TextBased` / `--textbased` / `openrouter_textbased` |
| Extra template vars | `agent.run_with_vars(task, map![("repo", json!("…"))])` |
| Local cwd / env | `LocalEnvironmentConfig { cwd, env, timeout, .. }` |
| Docker | `DockerEnvironment` / `bashcrab --env docker --image …` |
| Trajectory extras | `Trajectory::save_with_extra(path, &[json!({…})])` |

## Config layering

```bash
bashcrab -c mini.yaml -c model.model_kwargs.temperature=0 -c agent.step_limit=20 \
  -t "…" -y --no-tui
```

Same recursive merge semantics as mini (`UNSET`-style overlays via omitting keys; `key=value` `-c` specs).

## CI / optional checks

- Required CI: `fmt`, `clippy -D warnings`, unit/mock tests, docker + fixture e2e.
- Optional / manual: live OpenRouter smoke (`workflow_dispatch` + `OPENROUTER_API_KEY`), coverage artifact, `BENCHMARKS.md` regeneration (`scripts/bench.sh`).
- Parity oracle table: [`TEST_ORACLE.md`](../TEST_ORACLE.md).
