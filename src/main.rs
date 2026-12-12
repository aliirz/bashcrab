//! bashcrab CLI — interactive Ledger TUI + non-interactive `run`.

use anyhow::{bail, Context, Result};
use bashcrab::agent::{AgentConfig, DefaultAgent, InteractiveMode, PlainUi};
use bashcrab::config::AppConfig;
use bashcrab::env::{
    DockerEnvironment, DockerEnvironmentConfig, LocalEnvironment, LocalEnvironmentConfig,
};
use bashcrab::global_config::{configure_if_first_time, load_global_dotenv};
use bashcrab::model::{OpenRouterConfig, OpenRouterModel};
use bashcrab::tui::create_ledger_ui;
use bashcrab::{Environment, Model};
use clap::{Parser, Subcommand};
use std::io::{self, IsTerminal, Write};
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

    /// Model class hint (e.g. openrouter, openai-compat) — stored for future registry
    #[arg(long = "model-class", global = true)]
    model_class: Option<String>,

    /// Agent class hint (e.g. interactive, default)
    #[arg(long = "agent-class", global = true)]
    agent_class: Option<String>,

    /// Environment class (local | docker | …)
    #[arg(long = "environment-class", global = true)]
    environment_class: Option<String>,

    /// YAML config path(s) and/or `key=value` overlays, merged left-to-right.
    /// Default: builtin default.yaml when omitted.
    #[arg(short = 'c', long = "config", global = true)]
    config: Vec<String>,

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

    /// Environment: local | docker (shorthand for --environment-class)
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

    let _ = load_global_dotenv();
    let cli = Cli::parse();

    // First-run global config setup (interactive TTYs only).
    if cli.command.is_none() && std::io::stdin().is_terminal() {
        let _ = configure_if_first_time();
    }

    let mut config = if cli.config.is_empty() {
        AppConfig::builtin_default()
    } else {
        AppConfig::load_from_specs(&cli.config)?
    };

    if let Some(m) = &cli.model {
        config.model.model_name = Some(m.clone());
    }
    if let Some(c) = &cli.model_class {
        config.model.model_class = Some(c.clone());
    }
    if let Some(c) = &cli.agent_class {
        config.agent.agent_class = Some(c.clone());
    }
    if let Some(c) = &cli.environment_class {
        config.environment.environment_class = Some(c.clone());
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
                read_multiline_task()?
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

    let model = build_model(&config)?;
    let env = build_env(&config).await?;

    let mode = if cli.yolo {
        InteractiveMode::Yolo
    } else {
        InteractiveMode::parse(&config.agent.mode)
    };

    let mut agent_cfg = AgentConfig::from(&config.agent);
    agent_cfg.mode = mode;
    let output_path = agent_cfg.output_path.clone();

    if use_tui && !noninteractive {
        let result = run_with_tui(
            model,
            env,
            agent_cfg,
            mode,
            config.agent.confirm_exit,
            &task,
        )
        .await?;
        println!(
            "finished: {} (trajectory: {})",
            result.get("exit_status").map(|s| s.as_str()).unwrap_or("?"),
            output_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(none)".into())
        );
    } else {
        let ui: Box<dyn bashcrab::agent::UiSink> = if cli.yolo || noninteractive {
            Box::new(PlainUi::yolo())
        } else {
            let mut p = PlainUi::confirm();
            p.mode = mode;
            Box::new(p)
        };
        let mut agent = DefaultAgent::new(model, env, agent_cfg, ui);
        let result = agent.run(&task).await?;
        if let Some(path) = &output_path {
            eprintln!("Saved trajectory to '{}'", path.display());
        }
        println!(
            "exit_status={}",
            result.get("exit_status").map(|s| s.as_str()).unwrap_or("")
        );
    }

    Ok(())
}

/// Multiline task prompt (mini parity). Blank line finishes; single-line Enter also works.
fn read_multiline_task() -> Result<String> {
    eprintln!("What do you want to do?");
    eprintln!("(Enter a blank line to finish multiline input)");
    eprint!("> ");
    let _ = io::stderr().flush();

    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        // EOF
        if line.is_empty() && lines.is_empty() {
            bail!("no task provided");
        }
        if line.is_empty() {
            break;
        }
        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        if trimmed_end.is_empty() {
            break;
        }
        lines.push(trimmed_end.to_string());
        // If stdin is not a TTY, read until EOF rather than requiring a blank line.
        if !io::stdin().is_terminal() {
            continue;
        }
        // After the first line on a TTY, keep reading until blank line.
        eprint!("> ");
        let _ = io::stderr().flush();
    }
    let task = lines.join("\n").trim().to_string();
    if task.is_empty() {
        bail!("no task provided");
    }
    eprintln!("Got that, thanks!");
    Ok(task)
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

    let ui: Box<dyn bashcrab::agent::UiSink> = Box::new(ledger);
    let mut agent = DefaultAgent::new(model, env, agent_cfg, ui);
    let result = agent.run(task).await?;

    eprintln!(
        "\nbashcrab summary: status={} steps={} cost=${:.4}",
        result.get("exit_status").map(|s| s.as_str()).unwrap_or(""),
        agent.n_calls,
        agent.cost
    );
    if let Some(path) = output_path {
        eprintln!(
            "trajectory: {}  (open with bashcrab-extra inspect)",
            path.display()
        );
    }
    Ok(result)
}

fn build_model(config: &AppConfig) -> Result<Arc<dyn Model>> {
    let mut or = config.to_openrouter_config();
    if or.model_name.is_empty() || or.model_name == OpenRouterConfig::default().model_name {
        if let Ok(m) = std::env::var("BASHCRAB_MODEL") {
            or.model_name = m;
        } else if let Ok(m) = std::env::var("MSWEA_MODEL") {
            or.model_name = m;
        } else if let Ok(m) = std::env::var("MSWEA_MODEL_NAME") {
            or.model_name = m;
        }
    }
    let model = OpenRouterModel::new(or).context("create OpenRouter model")?;
    Ok(Arc::new(model))
}

async fn build_env(config: &AppConfig) -> Result<Arc<dyn Environment>> {
    let class = config
        .environment
        .environment_class
        .as_deref()
        .unwrap_or("local");
    match class {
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
        _ => {
            let defaults = LocalEnvironmentConfig::default();
            let lc = LocalEnvironmentConfig {
                cwd: config.environment.cwd.clone().unwrap_or_default(),
                env: config.environment.env.clone(),
                timeout: config.environment.timeout.unwrap_or(defaults.timeout),
            };
            Ok(Arc::new(LocalEnvironment::new(lc)))
        }
    }
}
