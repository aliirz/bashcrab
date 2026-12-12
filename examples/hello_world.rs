//! G38 — simplest library usage (mini `run/hello_world.py` spirit).
//!
//! ```bash
//! export OPENROUTER_API_KEY=sk-or-...
//! cargo run --example hello_world -- -t "echo hello from bashcrab"
//! # or positional:
//! cargo run --example hello_world -- "echo hello from bashcrab"
//! ```
//!
//! For a richer CLI (config merge, TUI, docker), use the `bashcrab` binary.
//! See README cookbook notes and [mini cookbook](https://mini-swe-agent.com/latest/advanced/cookbook/).

use anyhow::{bail, Context, Result};
use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{ActionMode, CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use clap::Parser;
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(about = "Minimal bashcrab hello-world (library bindings)")]
struct Args {
    /// Task / problem statement (or pass as free positional args)
    #[arg(short = 't', long = "task")]
    task: Option<String>,

    /// Positional task words when `-t` is omitted
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    positional: Vec<String>,

    /// Model id (OpenRouter / OpenAI-compatible)
    #[arg(short = 'm', long = "model")]
    model: Option<String>,

    /// OpenAI-compatible base URL
    #[arg(long = "base-url", default_value = "https://openrouter.ai/api/v1")]
    base_url: String,

    /// Use text fences instead of native tool-calling
    #[arg(long = "textbased")]
    textbased: bool,

    /// Trajectory output path
    #[arg(short = 'o', long = "output", default_value = "hello.traj.json")]
    output: std::path::PathBuf,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let task = args
        .task
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if args.positional.is_empty() {
                None
            } else {
                Some(args.positional.join(" "))
            }
        })
        .unwrap_or_else(|| "echo hello from bashcrab".into());

    let api_key = std::env::var("OPENROUTER_API_KEY")
        .or_else(|_| std::env::var("OPENAI_API_KEY"))
        .ok();
    if api_key.is_none() {
        bail!("set OPENROUTER_API_KEY (or OPENAI_API_KEY) to run hello_world");
    }

    let model_name = args
        .model
        .or_else(|| std::env::var("MSWEA_MODEL_NAME").ok())
        .or_else(|| std::env::var("BASHCRAB_MODEL").ok())
        .unwrap_or_else(|| "anthropic/claude-sonnet-4".into());

    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name,
        base_url: args.base_url,
        api_key,
        action_mode: if args.textbased {
            ActionMode::TextBased
        } else {
            ActionMode::ToolCalling
        },
        cost_tracking: CostTracking::IgnoreErrors,
        ..Default::default()
    })
    .context("build model")?;

    let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let cfg = AgentConfig {
        system_template: "You are a helpful coding agent. Use the bash tool.".into(),
        instance_template:
            "Please solve: {{task}}\nWhen done, run: echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT"
                .into(),
        step_limit: 20,
        cost_limit: 1.0,
        wall_time_limit_seconds: 0,
        max_consecutive_format_errors: 3,
        output_path: Some(args.output),
        mode: "yolo".into(),
        whitelist_actions: Vec::new(),
        confirm_exit: false,
    };

    let mut agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(env) as Arc<dyn Environment>,
        cfg,
        Box::new(PlainUi::yolo()),
    );

    let result = agent.run(&task).await.context("agent run")?;
    println!(
        "exit_status={} submission={}",
        result.get("exit_status").map(String::as_str).unwrap_or(""),
        result.get("submission").map(String::as_str).unwrap_or("")
    );
    Ok(())
}
