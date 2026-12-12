//! bashcrab CLI — plain output by default, opt-in Ledger TUI.

mod completion;

use anyhow::{bail, Context, Result};
use bashcrab::agent::{AgentConfig, DefaultAgent, InteractiveMode, PlainUi, LAST_RUN_TRAJ_NAME};
use bashcrab::config::{resolve_agent_class, resolve_model_name, validate_class_flags, AppConfig};
use bashcrab::env::get_environment;
use bashcrab::global_config::{
    configure_if_first_time, ensure_global_config_dir, global_config_dir, global_config_file,
    load_global_dotenv, reload_global_dotenv, set_key, setup_interactive, unset_key,
};
use bashcrab::tui::create_ledger_ui;
use bashcrab::{Environment, Model};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "bashcrab",
    about = "Run mini-SWE-agent in your local environment.

More information about the usage: https://mini-swe-agent.com/latest/usage/mini/",
    version,
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Task/problem statement
    #[arg(short = 't', long = "task", global = true)]
    task: Option<String>,

    /// Model to use
    #[arg(short = 'm', long = "model", global = true)]
    model: Option<String>,

    /// Model class to use (e.g., 'litellm' or 'minisweagent.models.litellm_model.LitellmModel')
    #[arg(long = "model-class", global = true, help_heading = "Advanced")]
    model_class: Option<String>,

    /// Agent class to use (e.g., 'interactive' or 'minisweagent.agents.interactive.InteractiveAgent')
    #[arg(long = "agent-class", global = true, help_heading = "Advanced")]
    agent_class: Option<String>,

    /// Environment class to use (e.g., 'local' or 'minisweagent.environments.local.LocalEnvironment')
    #[arg(long = "environment-class", global = true, help_heading = "Advanced")]
    environment_class: Option<String>,

    /// Path to config files, filenames, or key-value pairs.
    ///
    /// IMPORTANT: If you set this option, the default config file will not be used.
    /// So you need to explicitly set it e.g., with -c mini.yaml <other options>
    ///
    /// Multiple configs will be recursively merged.
    ///
    /// Examples:
    ///
    /// -c model.model_kwargs.temperature=0 You forgot to add the default config file! See above.
    ///
    /// -c mini.yaml -c model.model_kwargs.temperature=0.5
    ///
    /// -c swebench.yaml agent.mode=yolo
    #[arg(short = 'c', long = "config", global = true)]
    config: Vec<String>,

    /// Output trajectory file
    #[arg(short = 'o', long = "output", global = true)]
    output: Option<PathBuf>,

    /// Run without confirmation
    #[arg(short = 'y', long = "yolo", global = true)]
    yolo: bool,

    /// Cost limit. Set to 0 to disable.
    #[arg(
        short = 'l',
        long = "cost-limit",
        global = true,
        help = "Cost limit. Set to 0 to disable."
    )]
    cost_limit: Option<f64>,

    /// Install completion for the current shell.
    #[arg(long, num_args=0..=1, default_missing_value="")]
    install_completion: Option<String>,

    /// Show completion for the current shell, to copy it or customize the installation.
    #[arg(long, num_args=0..=1, default_missing_value="")]
    show_completion: Option<String>,

    /// Step limit (0 disables)
    #[arg(long = "step-limit", global = true, hide = true)]
    step_limit: Option<u32>,

    /// OpenAI-compatible base URL (default: OpenRouter)
    #[arg(long = "base-url", global = true, hide = true)]
    base_url: Option<String>,

    /// Environment: local | docker (shorthand for --environment-class)
    #[arg(long = "env", global = true, hide = true, default_value = "local")]
    env_kind: String,

    /// Docker image (when --env docker)
    #[arg(long = "image", global = true, hide = true)]
    image: Option<String>,

    /// Use the Ledger command approval UI when input and output are terminals
    #[arg(long, global = true, conflicts_with = "no_tui")]
    tui: bool,

    /// Use plain line output (the default; retained for compatibility)
    #[arg(long = "no-tui", global = true, hide = true)]
    no_tui: bool,

    /// Exit immediately when the agent wants to finish instead of prompting.
    #[arg(
        long = "exit-immediately",
        global = true,
        help_heading = "Advanced",
        help = "Exit immediately when the agent wants to finish instead of prompting."
    )]
    exit_immediately: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Non-interactive run (requires --task)
    #[command(hide = true)]
    Run {
        #[arg(short = 't', long = "task")]
        task: String,
    },
    /// Manage the global config file (alias of `bashcrab-extra config`)
    #[command(hide = true)]
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigCmd {
    /// Setup the global config file.
    Setup,
    /// Set a key in the global config file.
    Set {
        key: Option<String>,
        value: Option<String>,
    },
    /// Unset a key in the global config file.
    Unset {
        key: Option<String>,
    },
    Edit,
    Path,
}

#[tokio::main]
async fn main() {
    if let Err(error) = run_cli().await {
        std::process::exit(bashcrab::utils::report_cli_error(&error));
    }
}

async fn run_cli() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let mut command = Cli::command().disable_version_flag(true).arg(
        clap::Arg::new("version")
            .long("version")
            .short('V')
            .action(clap::ArgAction::Version)
            .hide(true),
    );
    // Shell protocol output must precede any startup output or config side effects.
    if completion::dispatch(&mut command) {
        return Ok(());
    }

    bashcrab::global_config::print_startup();
    if !io::stdin().is_terminal() {
        eprintln!("Warning: Input is not a terminal (fd=0).");
    }
    let _ = load_global_dotenv();
    // Touch global stats early so limit banner prints once (mini parity).
    let _ = bashcrab::model::global_model_stats();
    let config_help = format!(
        "{}\n[default: {}]",
        Cli::command()
            .get_arguments()
            .find(|a| a.get_id() == "config")
            .and_then(|a| a.get_long_help().or_else(|| a.get_help()))
            .unwrap(),
        default_config_path()
    );
    let output_help = format!(
        "Output trajectory file [default: {}]",
        global_config_dir().join(LAST_RUN_TRAJ_NAME).display()
    );
    let command = command
        .mut_arg("config", |a| {
            a.help(config_help.clone()).long_help(config_help)
        })
        .mut_arg("output", |a| a.help(output_help));
    let matches = command.try_get_matches().unwrap_or_else(|e| {
        let code = if e.use_stderr() { 1 } else { 0 };
        let _ = e.print();
        std::process::exit(code);
    });
    let cli = Cli::from_arg_matches(&matches)?;
    if let Some(s) = cli.install_completion.as_deref() {
        return completion::handle(s, true);
    }
    if let Some(s) = cli.show_completion.as_deref() {
        return completion::handle(s, false);
    }

    if let Some(Commands::Config { action }) = &cli.command {
        return run_config_cmd(action);
    }

    if cli.command.is_none() {
        configure_if_first_time()?;
    }

    // Explicit `-c` does NOT auto-load mini.yaml (mini parity). Empty → default_for_cli.
    // D428 — exact mini startup line naming the config specs.
    let config_specs: Vec<String> = if cli.config.is_empty() {
        let default_spec = std::env::var("BASHCRAB_MINI_CONFIG_PATH")
            .or_else(|_| std::env::var("MSWEA_MINI_CONFIG_PATH"))
            .unwrap_or_else(|_| default_config_path());
        vec![default_spec]
    } else {
        cli.config.clone()
    };
    let specs = config_specs
        .iter()
        .map(|s| bashcrab::utils::python_repr(s))
        .collect::<Vec<_>>()
        .join(", ");
    println!("Building agent config from specs: [{specs}]");
    validate_class_flags(cli.model_class.as_deref(), cli.agent_class.as_deref(), None)?;

    let mut config = if cli.config.is_empty() {
        AppConfig::default_for_cli()?
    } else {
        AppConfig::load_from_specs(&cli.config)?
    };

    if let Some(c) = &cli.model_class {
        config.model.model_class = Some(c.clone());
    }
    if let Some(c) = &cli.agent_class {
        config.agent.agent_class = Some(c.clone());
        if c.eq_ignore_ascii_case("default") {
            // Non-interactive default agent: yolo + no exit confirm.
            config.agent.mode = "yolo".into();
            config.agent.confirm_exit = false;
        }
    }
    if let Some(c) = &cli.environment_class {
        config.environment.environment_class = Some(c.clone());
    }
    let interactive_agent = config
        .agent
        .agent_class
        .as_deref()
        .and_then(resolve_agent_class)
        != Some("default");
    if !interactive_agent {
        config.agent.mode = "yolo".into();
        config.agent.confirm_exit = false;
    }
    // Resolve model (CLI / config / env) — exact mini error when unset.
    let model_name = resolve_model_name(cli.model.as_deref(), &config)?;
    config.model.model_name = Some(model_name);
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
        Some(Commands::Config { .. }) => unreachable!("config handled earlier"),
        None => {
            if let Some(t) = cli.task.or(config.run.task.clone()) {
                t
            } else {
                read_multiline_task()?
            }
        }
    };

    // Ledger is opt-in; `run` and non-terminal streams always use PlainUi.
    let use_tui = interactive_agent
        && cli.tui
        && !cli.no_tui
        && !matches!(cli.command, Some(Commands::Run { .. }))
        && std::io::IsTerminal::is_terminal(&std::io::stdin())
        && std::io::IsTerminal::is_terminal(&std::io::stdout());

    // Default trajectory: under global config dir (mini: last_mini_run.traj.json).
    if config.agent.output_path.is_none() {
        let dir = ensure_global_config_dir().unwrap_or_else(|_| global_config_dir());
        config.agent.output_path = Some(dir.join(LAST_RUN_TRAJ_NAME));
    }

    let model = build_model(&config)?;
    validate_class_flags(None, None, cli.environment_class.as_deref())?;
    let env = build_env(&config).await?;

    let mode = if cli.yolo {
        InteractiveMode::Yolo
    } else {
        // Default mode is confirm for both TUI and plain `run` (mini).
        InteractiveMode::parse(&config.agent.mode)
    };

    let mut agent_cfg = AgentConfig::from(&config.agent);
    agent_cfg.mode = mode;
    let output_path = agent_cfg.output_path.clone();

    if use_tui {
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
        exit_for_status(result.get("exit_status").map(|s| s.as_str()).unwrap_or(""));
    } else {
        // Confirm by default; yolo only with `-y` (or config mode=yolo).
        let ui: Box<dyn bashcrab::agent::UiSink> = if mode == InteractiveMode::Yolo {
            Box::new(PlainUi::yolo())
        } else {
            let mut p = PlainUi::confirm();
            p.mode = mode;
            Box::new(p)
        };
        let mut agent = DefaultAgent::new(model, env, agent_cfg, ui);
        agent.set_interactive(interactive_agent);
        let result = agent.run(&task).await?;
        if let Some(path) = &output_path {
            println!("Saved trajectory to '{}'", path.display());
        }
        let status = result.get("exit_status").map(|s| s.as_str()).unwrap_or("");
        exit_for_status(status);
    }
}

fn default_config_path() -> String {
    std::env::var("BASHCRAB_MINI_CONFIG_PATH")
        .or_else(|_| std::env::var("MSWEA_MINI_CONFIG_PATH"))
        .unwrap_or_else(|_| {
            bashcrab::config::get_config_path("mini")
                .and_then(|p| p.canonicalize().map_err(Into::into))
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "mini.yaml".into())
        })
}

/// Multiline task prompt (mini: `_multiline_prompt` + FileHistory / Esc+Enter toolbar).
fn read_multiline_task() -> Result<String> {
    eprintln!("What do you want to do?");
    let task = bashcrab::prompt_user::multiline_prompt()?
        .trim()
        .to_string();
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
    agent.set_interactive(true);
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
    let mut opts = config.to_model_build_opts();
    if opts
        .model_name
        .as_deref()
        .map(str::is_empty)
        .unwrap_or(true)
    {
        opts.model_name = Some(resolve_model_name(None, config)?);
    }
    if let Ok(ct) = std::env::var("MSWEA_COST_TRACKING") {
        opts.cost_tracking = Some(ct);
    }
    if let Ok(n) = std::env::var("MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT") {
        if let Ok(n) = n.parse() {
            opts.max_retries = Some(n);
        }
    }
    // D005/D105: one factory honours `model_class` (default litellm) instead of
    // always building the native OpenRouter client.
    Ok(bashcrab::model::build_model(opts)?)
}

fn run_config_cmd(action: &ConfigCmd) -> anyhow::Result<()> {
    match action {
        ConfigCmd::Setup => {
            ensure_global_config_dir()?;
            setup_interactive(std::io::stdin().is_terminal())?;
        }
        ConfigCmd::Set { key, value } => {
            ensure_global_config_dir()?;
            let key = match key {
                Some(k) => k.clone(),
                None => {
                    eprint!("Enter the key to set: ");
                    let _ = io::stderr().flush();
                    let mut line = String::new();
                    io::stdin().read_line(&mut line)?;
                    line.trim().to_string()
                }
            };
            let value = match value {
                Some(v) => v.clone(),
                None => {
                    eprint!("Enter the value for {key}: ");
                    let _ = io::stderr().flush();
                    let mut line = String::new();
                    io::stdin().read_line(&mut line)?;
                    line.trim().to_string()
                }
            };
            set_key(&key, &value)?;
            let _ = reload_global_dotenv();
        }
        ConfigCmd::Unset { key } => {
            let key = match key {
                Some(k) => k.clone(),
                None => {
                    eprint!("Enter the key to unset: ");
                    let _ = io::stderr().flush();
                    let mut line = String::new();
                    io::stdin().read_line(&mut line)?;
                    line.trim().to_string()
                }
            };
            unset_key(&key)?;
            let _ = reload_global_dotenv();
        }
        ConfigCmd::Edit => {
            ensure_global_config_dir()?;
            let path = global_config_file();
            if !path.exists() {
                std::fs::write(&path, "")?;
            }
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "nano".into());
            let status = std::process::Command::new(&editor).arg(&path).status()?;
            if !status.success() {
                bail!("{editor} exited with {status}");
            }
            let _ = reload_global_dotenv();
            println!("reloaded {}", path.display());
        }
        ConfigCmd::Path => {
            println!("{}", global_config_file().display());
        }
    }
    Ok(())
}

async fn build_env(config: &AppConfig) -> Result<Arc<dyn Environment>> {
    get_environment(&config.environment)
        .await
        .context("start environment")
}

fn exit_for_status(status: &str) -> ! {
    std::process::exit(exit_code(status));
}

fn exit_code(status: &str) -> i32 {
    // InterruptAgentFlow exits return normally in mini; only uncaught exceptions fail.
    match status {
        "Submitted" | "" | "LimitsExceeded" | "RepeatedFormatError" | "TimeExceeded" => 0,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn exception_flow_exit_codes_match_mini() {
        for status in [
            "Submitted",
            "LimitsExceeded",
            "RepeatedFormatError",
            "TimeExceeded",
        ] {
            assert_eq!(super::exit_code(status), 0);
        }
        for status in [
            "BadRequestError",
            "EOFError",
            "RuntimeError",
            "KeyboardInterrupt",
        ] {
            assert_eq!(super::exit_code(status), 1);
        }
    }
}
