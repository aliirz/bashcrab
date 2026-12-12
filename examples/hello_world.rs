//! Minimal bashcrab agent loop (G38) — mirrors mini `run/hello_world.py`.
//!
//! ```bash
//! export OPENROUTER_API_KEY=...
//! cargo run --example hello_world -- "print hello from bash"
//! ```

use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{ActionMode, CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let task = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "echo hello from bashcrab".into());

    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: std::env::var("MSWEA_MODEL_NAME")
            .or_else(|_| std::env::var("BASHCRAB_MODEL"))
            .unwrap_or_else(|_| "anthropic/claude-sonnet-4".into()),
        action_mode: ActionMode::ToolCalling,
        cost_tracking: CostTracking::IgnoreErrors,
        ..Default::default()
    })?;

    let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let mut agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(env) as Arc<dyn Environment>,
        AgentConfig {
            system_template: "You are a helpful bash agent. Use the bash tool.".into(),
            instance_template: "Task: {{task}}".into(),
            step_limit: 10,
            cost_limit: 1.0,
            wall_time_limit_seconds: 0,
            max_consecutive_format_errors: 3,
            output_path: Some("hello.traj.json".into()),
        },
        Box::new(PlainUi::yolo()),
    );

    let result = agent.run(&task).await?;
    println!("{result:?}");
    Ok(())
}
