//! bashcrab CLI — interactive Ledger TUI + non-interactive `run`.

use anyhow::{bail, Context, Result};
use bashcrab::agent::{AgentConfig, DefaultAgent, InteractiveMode, PlainUi};
use bashcrab::config::AppConfig;
use bashcrab::env::{
    DockerEnvironment, DockerEnvironmentConfig, LocalEnvironment, LocalEnvironmentConfig,
};
use bashcrab::model::{build_model as factory_build_model, ModelClass, OpenRouterConfig};
use bashcrab::tui::create_ledger_ui;
use bashcrab::{Environment, Model};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "bashcrab",
    about = "A minimal bash-only coding agent harness (mini-swe-agent philosophy, Rust)",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Task / problem statement (interactive default command)
    #[arg(short = 't', long = "task", global = true)]
    task: Option<String>,

    /// Model id (OpenRouter / OpenAI-compatible)
    #[arg(short = 'm', long = "model", global = true)]
    model: Option<String>,

    /// YAML config file(s), merged left-to-right. Default: builtin default.yaml
    #[arg(short = 'c', long = "config", global = true)]
    config: Vec<PathBuf>,

    /// Output trajectory path (.traj.json)
    #[arg(short = 'o', long = "output", global = true)]
    output: Option<PathBuf>,

    /// Run without confirmation (yolo)
    #[arg(short = 'y', long = "yolo", global = true)]
    yolo: bool,

    /// Cost limit (0 disables)
    #[arg(short = 'l', long = "cost-limit", global = true)]
    cost_limit: Option<f64>,

    /// Step limit (0 disables)
    #[arg(long = "step-limit", global = true)]
    step_limit: Option<u32>,

    /// OpenAI-compatible base URL (default: OpenRouter)
    #[arg(long = "base-url", global = true)]
    base_url: Option<String>,

    /// Environment: local | docker
    #[arg(long = "env", global = true, default_value = "local")]
    env_kind: String,

    /// Docker image (when --env docker)
    #[arg(long = "image", global = true)]
    image: Option<String>,

    /// Disable the Ledger TUI; use plain line output
    #[arg(long = "no-tui", global = true)]
    no_tui: bool,

    /// Exit immediately when the agent wants to finish (no confirm)
    #[arg(long = "exit-immediately", global = true)]
    exit_immediately: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Non-interactive run (requires --task)
    Run {
        #[arg(short = 't', long = "task")]
        task: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    let mut config = if cli.config.is_empty() {
        AppConfig::builtin_default()
    } else {
        AppConfig::load_layered(&cli.config)?
    };

    if let Some(m) = &cli.model {
        config.model.model_name = Some(m.clone());
    }
    if let Some(u) = &cli.base_url {
        config.model.base_url = Some(u.clone());
    }
    if let Some(c) = cli.cost_limit {
        config.agent.cost_limit = c;
    }
    if let Some(s) = cli.step_limit {
        config.agent.step_limit = s;
    }
    if let Some(o) = &cli.output {
        config.agent.output_path = Some(o.clone());
    }
    if cli.yolo {
        config.agent.mode = "yolo".into();
    }
    if cli.exit_immediately {
        config.agent.confirm_exit = false;
    }
    if let Some(img) = &cli.image {
        config.environment.image = Some(img.clone());
        config.environment.environment_class = Some("docker".into());
    }
    if cli.env_kind == "docker" {
        config.environment.environment_class = Some("docker".into());
    }

    let task = match &cli.command {
        Some(Commands::Run { task }) => task.clone(),
        None => {
            if let Some(t) = cli.task.or(config.run.task.clone()) {
                t
            } else {
                eprint!("What do you want to do?\n> ");
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                let t = line.trim().to_string();
                if t.is_empty() {
                    bail!("no task provided");
                }
                t
            }
        }
    };

    let noninteractive =
        matches!(cli.command, Some(Commands::Run { .. })) || cli.yolo && cli.no_tui;
    let use_tui = !cli.no_tui
        && !matches!(cli.command, Some(Commands::Run { .. }))
        && std::io::IsTerminal::is_terminal(&std::io::stdin())
        && std::io::IsTerminal::is_terminal(&std::io::stdout());

    // Default trajectory path
    if config.agent.output_path.is_none() {
        let dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("bashcrab");
        let _ = std::fs::create_dir_all(&dir);
        config.agent.output_path = Some(dir.join("last_run.traj.json"));
    }

    // G01: validate environment before any model call.
    let env = build_env(&config).await?;
    let model = build_model(&config)?;

    let mode = if cli.yolo {
        InteractiveMode::Yolo
    } else {
        InteractiveMode::parse(&config.agent.mode)
    };

    let agent_cfg = AgentConfig::from(&config.agent);
    let output_path = agent_cfg.output_path.clone();

    let is_run_cmd = matches!(cli.command, Some(Commands::Run { .. }));
    // G04: confirm mode + non-TTY must fail before work (never silent YOLO via pipes).
    if !is_run_cmd
        && !cli.yolo
        && matches!(mode, InteractiveMode::Confirm)
        && !std::io::IsTerminal::is_terminal(&std::io::stdin())
    {
        bail!("refusing to run unconfirmed commands without a TTY; pass --yolo (-y)");
    }

    let run_result: anyhow::Result<std::collections::HashMap<String, String>> = if use_tui
        && !noninteractive
    {
        let result = run_with_tui(
            model,
            env,
            agent_cfg,
            mode,
            config.agent.confirm_exit,
            &task,
        )
        .await;
        if let Ok(ref r) = result {
            println!(
                "finished: {} (trajectory: {})",
                r.get("exit_status").map(|s| s.as_str()).unwrap_or("?"),
                output_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "(none)".into())
            );
        }
        result
    } else {
        // G04: `bashcrab run` is unattended (yolo) but must warn unless -y was explicit.
        if is_run_cmd && !cli.yolo {
            eprintln!(
                    "warning: `bashcrab run` executes commands without confirmation (unattended/yolo). \
                     Pass -y/--yolo to acknowledge, or use the interactive CLI for confirm mode."
                );
        }
        let ui: Box<dyn bashcrab::agent::UiSink> = if cli.yolo || is_run_cmd {
            Box::new(PlainUi::yolo())
        } else {
            let mut p = PlainUi::confirm();
            p.mode = mode;
            Box::new(p)
        };
        let mut agent = DefaultAgent::new(model, env, agent_cfg, ui);
        let result = agent.run(&task).await;
        match &result {
            Ok(r) => {
                if let Some(path) = &output_path {
                    eprintln!("Saved trajectory to '{}'", path.display());
                }
                println!(
                    "exit_status={}",
                    r.get("exit_status").map(|s| s.as_str()).unwrap_or("")
                );
            }
            Err(e) => {
                if let Some(path) = &output_path {
                    eprintln!("Saved trajectory to '{}'", path.display());
                }
                eprintln!("error: {e}");
            }
        }
        result.map_err(Into::into)
    };

    // Exit codes: 0 = Submitted only; any other exit_status → non-zero (see README).
    let status = match run_result {
        Ok(r) => r.get("exit_status").cloned().unwrap_or_default(),
        Err(e) => {
            let msg = e.to_string();
            msg.strip_prefix("agent aborted: ")
                .unwrap_or("Error")
                .to_string()
        }
    };
    if status != "Submitted" {
        let code = exit_code_for(&status);
        eprintln!("bashcrab exiting with code {code} ({status})");
        std::process::exit(code);
    }
    Ok(())
}

/// Process exit codes for non-Submitted runs (documented in README).
fn exit_code_for(exit_status: &str) -> i32 {
    match exit_status {
        "Submitted" => 0,
        "LimitsExceeded" => 2,
        "RepeatedFormatError" => 3,
        "AuthenticationError" => 4,
        "TimeExceeded" => 5,
        "" => 1,
        _ => 1,
    }
}

async fn run_with_tui(
    model: Arc<dyn Model>,
    env: Arc<dyn Environment>,
    agent_cfg: AgentConfig,
    mode: InteractiveMode,
    confirm_exit: bool,
    task: &str,
) -> Result<std::collections::HashMap<String, String>> {
    let model_name = model
        .get_template_vars()
        .get("model_name")
        .and_then(|v| v.as_str())
        .unwrap_or("model")
        .to_string();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let step_limit = agent_cfg.step_limit;
    let cost_limit = agent_cfg.cost_limit;
    let output_path = agent_cfg.output_path.clone();

    let ledger = create_ledger_ui(model_name, cwd, step_limit, cost_limit, mode, confirm_exit);

    // Safety: we need the LedgerUi after run for summary. Use a wrapper channel approach —
    // for v0.1, run with ledger boxed and print summary from agent result + traj path.
    let ui: Box<dyn bashcrab::agent::UiSink> = Box::new(ledger);
    let mut agent = DefaultAgent::new(model, env, agent_cfg, ui);
    let result = agent.run(task).await?;

    // Summary outside TUI (terminal restored after confirm loops).
    eprintln!(
        "\nbashcrab summary: status={} steps={} cost=${:.4}",
        result.get("exit_status").map(|s| s.as_str()).unwrap_or(""),
        agent.n_calls,
        agent.cost
    );
    if let Some(path) = output_path {
        eprintln!("trajectory: {}  (open with mini inspector)", path.display());
    }
    Ok(result)
}

fn build_model(config: &AppConfig) -> Result<Arc<dyn Model>> {
    // Fail fast on unknown model_class (G10 / G16 / G32–G33).
    ModelClass::parse(config.model.model_class.as_deref()).map_err(|e| anyhow::anyhow!("{e}"))?;

    let mut opts = config.to_model_build_opts();
    let default_name = OpenRouterConfig::default().model_name;
    let needs_name = opts
        .model_name
        .as_ref()
        .map(|n| n.is_empty() || n == &default_name)
        .unwrap_or(true);
    if needs_name {
        if let Ok(m) = std::env::var("BASHCRAB_MODEL") {
            opts.model_name = Some(m);
        } else if let Ok(m) =
            std::env::var("MSWEA_MODEL_NAME").or_else(|_| std::env::var("MSWEA_MODEL"))
        {
            opts.model_name = Some(m);
        }
    }
    factory_build_model(opts).map_err(Into::into)
}

async fn build_env(config: &AppConfig) -> Result<Arc<dyn Environment>> {
    let class = config
        .environment
        .environment_class
        .as_deref()
        .unwrap_or("local");
    // G01: unknown classes must fail before any host command / model call.
    const AVAILABLE: &[&str] = &["local", "docker"];
    match class {
        "local" => {
            let defaults = LocalEnvironmentConfig::default();
            let lc = LocalEnvironmentConfig {
                cwd: config.environment.cwd.clone().unwrap_or_default(),
                env: config.environment.env.clone(),
                timeout: config.environment.timeout.unwrap_or(defaults.timeout),
                ..defaults
            };
            Ok(Arc::new(LocalEnvironment::new(lc)))
        }
        "docker" => {
            let defaults = DockerEnvironmentConfig::default();
            let dc = DockerEnvironmentConfig {
                image: config.environment.image.clone().unwrap_or(defaults.image),
                cwd: config.environment.cwd.clone().unwrap_or(defaults.cwd),
                env: config.environment.env.clone(),
                forward_env: config.environment.forward_env.clone(),
                timeout: config.environment.timeout.unwrap_or(defaults.timeout),
                executable: config
                    .environment
                    .executable
                    .clone()
                    .unwrap_or(defaults.executable),
                run_args: config
                    .environment
                    .run_args
                    .clone()
                    .unwrap_or(defaults.run_args),
                ..defaults
            };
            let env = DockerEnvironment::new(dc)
                .await
                .context("start docker environment")?;
            Ok(Arc::new(env))
        }
        other => {
            bail!(
                "Unknown environment type: {other} (available: {})",
                AVAILABLE.join(", ")
            );
        }
    }
}
