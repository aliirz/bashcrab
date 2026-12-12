//! G38 / D443 / D444 — simplest library usage (mini `run/hello_world.py`).
//!
//! ```bash
//! export OPENAI_API_KEY=...   # or ANTHROPIC_API_KEY / OPENROUTER_API_KEY
//! cargo run --example hello_world -- -t "echo hello from bashcrab"
//! ```
//!
//! Matches mini: `-t/--task` (prompt when omitted on TTY), `-m/--model` with
//! prompt `"What model do you want to use?"`, `LitellmModel`, agent section from
//! `default.yaml`, DEBUG logging.

use anyhow::{bail, Context, Result};
use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::config::AppConfig;
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{CostTracking, LitellmConfig, LitellmModel};
use bashcrab::{Environment, Model};
use clap::Parser;
use std::io::{IsTerminal, Write};
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(about = "Minimal bashcrab hello-world (library bindings)")]
struct Args {
    /// Task / problem statement (mini: prompt=True when omitted)
    #[arg(short = 't', long = "task")]
    task: Option<String>,

    /// Model name (defaults to MSWEA_MODEL_NAME; prompts when missing on TTY)
    #[arg(short = 'm', long = "model")]
    model: Option<String>,

    /// Trajectory output path
    #[arg(short = 'o', long = "output", default_value = "hello.traj.json")]
    output: std::path::PathBuf,
}

fn prompt_line(msg: &str) -> Result<String> {
    eprint!("{msg}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

#[tokio::main]
async fn main() -> Result<()> {
    // D444: mini sets logging.DEBUG
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("debug")),
        )
        .init();

    let args = Args::parse();
    let tty = std::io::stdin().is_terminal();

    let task = match args.task.filter(|s| !s.is_empty()) {
        Some(t) => t,
        None if tty => {
            let t = prompt_line("Task/problem statement: ")?;
            if t.is_empty() {
                bail!("task is required (pass -t/--task)");
            }
            t
        }
        None => bail!("task is required (pass -t/--task)"),
    };

    // D443: prompt text exact match with mini hello_world.
    let model_name = match args.model.filter(|s| !s.is_empty()) {
        Some(m) => m,
        None => {
            if let Ok(m) = std::env::var("MSWEA_MODEL_NAME") {
                if !m.is_empty() {
                    m
                } else if tty {
                    let m = prompt_line("What model do you want to use?")?;
                    if m.is_empty() {
                        bail!("model is required (pass -m/--model or set MSWEA_MODEL_NAME)");
                    }
                    m
                } else {
                    bail!("model is required (pass -m/--model or set MSWEA_MODEL_NAME)");
                }
            } else if tty {
                let m = prompt_line("What model do you want to use?")?;
                if m.is_empty() {
                    bail!("model is required (pass -m/--model or set MSWEA_MODEL_NAME)");
                }
                m
            } else {
                bail!("model is required (pass -m/--model or set MSWEA_MODEL_NAME)");
            }
        }
    };

    // D444: LitellmModel + agent section from default.yaml
    let builtin = AppConfig::builtin_default();
    let model = LitellmModel::new(LitellmConfig {
        model_name,
        api_key: std::env::var("OPENROUTER_API_KEY")
            .or_else(|_| std::env::var("OPENAI_API_KEY"))
            .or_else(|_| std::env::var("ANTHROPIC_API_KEY"))
            .ok(),
        cost_tracking: CostTracking::IgnoreErrors,
        ..Default::default()
    })
    .context("build LitellmModel")?;

    let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let mut cfg = AgentConfig::from(&builtin.agent);
    cfg.output_path = Some(args.output);
    cfg.mode = bashcrab::agent::InteractiveMode::Yolo;
    cfg.confirm_exit = false;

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
