//! bashcrab CLI — one scrolling terminal frontend.

mod completion;

use anyhow::{bail, Context, Result};
use bashcrab::agent::{AgentConfig, DefaultAgent, InteractiveMode, PlainUi, LAST_RUN_TRAJ_NAME};
use bashcrab::config::{resolve_agent_class, resolve_model_name, validate_class_flags, AppConfig};
use bashcrab::env::get_environment;
use bashcrab::global_config::{
    ensure_global_config_dir, global_config_dir, global_config_file, load_global_dotenv,
    reload_global_dotenv, set_key, setup_interactive, unset_key,
};
use bashcrab::{providers::Provider, Environment, Model};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "bashcrab",
    about = "Run bashcrab in your local environment.

Usage guide: https://github.com/aliirz/bashcrab#readme",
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

    /// Model class to use (e.g., 'litellm' or 'openrouter')
    #[arg(long = "model-class", global = true, help_heading = "Advanced")]
    model_class: Option<String>,

    /// Agent class to use (e.g., 'interactive' or 'default')
    #[arg(long = "agent-class", global = true, help_heading = "Advanced")]
    agent_class: Option<String>,

    /// Environment class to use (e.g., 'local' or 'docker')
    #[arg(long = "environment-class", global = true, help_heading = "Advanced")]
    environment_class: Option<String>,

    /// Path to config files, filenames, or key-value pairs.
    ///
    /// IMPORTANT: If you set this option, the default config file will not be used.
    /// So you need to explicitly set it e.g., with -c bashcrab.yaml <other options>
    ///
    /// Multiple configs will be recursively merged.
    ///
    /// Examples:
    ///
    /// -c model.model_kwargs.temperature=0 You forgot to add the default config file! See above.
    ///
    /// -c bashcrab.yaml -c model.model_kwargs.temperature=0.5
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

    /// Cost limit in dollars. No limit by default. Set to 0 to disable.
    #[arg(
        short = 'l',
        long = "cost-limit",
        global = true,
        help = "Cost limit in dollars. No limit by default. Set to 0 to disable."
    )]
    cost_limit: Option<f64>,

    /// Install completion for the current shell.
    #[arg(long, num_args=0..=1, default_missing_value="")]
    install_completion: Option<String>,

    /// Show completion for the current shell, to copy it or customize the installation.
    #[arg(long, num_args=0..=1, default_missing_value="")]
    show_completion: Option<String>,

    /// Step limit for all providers. No limit by default. Set to 0 to disable.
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

    /// Retained compatibility alias; all terminal sessions use the same UI.
    #[arg(long, global = true, hide = true)]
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
    /// Connect, list or disconnect model providers
    Auth {
        #[arg(value_enum)]
        action: AuthAction,
        #[arg(value_enum)]
        provider: Option<Provider>,
    },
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

#[derive(clap::ValueEnum, Clone, Debug)]
enum AuthAction {
    Login,
    Status,
    Logout,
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

    // A bare terminal launch goes straight to task entry. Keep the diagnostic
    // preamble for explicit CLI invocations (including help), pipes and CI.
    let terminal_session = io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
        && std::env::var("TERM").as_deref() != Ok("dumb");
    let bare_terminal = terminal_session
        && !std::env::args().skip(1).any(|arg| {
            matches!(
                arg.as_str(),
                "run" | "config" | "--help" | "-h" | "--version" | "-V"
            )
        });
    if bare_terminal {
        ensure_global_config_dir()?;
    } else {
        bashcrab::global_config::print_startup();
    }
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

    if let Some(Commands::Auth { action, provider }) = cli.command.as_ref() {
        match action {
            AuthAction::Status => {
                for p in Provider::ALL {
                    if provider.is_none_or(|v| v == p) {
                        println!("{}: {}", p.label(), p.status()?);
                    }
                }
            }
            AuthAction::Login => {
                let p = match provider {
                    Some(p) => *p,
                    None => match bashcrab::model_picker::choose_provider()? {
                        Some(p) => p,
                        None => return Ok(()),
                    },
                };
                p.login().await?;
                if let Some(name) = bashcrab::model_picker::pick_provider(p).await? {
                    eprintln!("Selected {name}");
                }
            }
            AuthAction::Logout => {
                provider
                    .context("Choose one provider to disconnect: openrouter, chatgpt or openai")?
                    .logout()
                    .await?
            }
        }
        return Ok(());
    }
    if let Some(Commands::Config { action }) = &cli.command {
        return run_config_cmd(action);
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
    if !bare_terminal {
        println!("Building agent config from specs: [{specs}]");
    }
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
    let conversation = terminal_session
        && interactive_agent
        && cli.command.is_none()
        && cli.config.is_empty()
        && std::env::var_os("BASHCRAB_MINI_CONFIG_PATH").is_none()
        && std::env::var_os("MSWEA_MINI_CONFIG_PATH").is_none();
    if conversation {
        config.agent.system_template = bashcrab::interactive_prompt::system_template();
        config.agent.instance_template = "{{task}}".into();
    }
    // Interactive first-run uses the live picker when the model is truly
    // missing. Explicit `-m`, config, and env selections always win, and pipes,
    // `run`, help, and unrelated explicit models never reach the catalog.
    let can_use_live_picker = interactive_agent
        && cli.command.is_none()
        && std::io::IsTerminal::is_terminal(&std::io::stdin())
        && std::io::IsTerminal::is_terminal(&std::io::stdout());
    let mut picked_model = None;
    let model_name = match resolve_model_name(cli.model.as_deref(), &config) {
        Ok(name) => name,
        Err(_) if can_use_live_picker => match bashcrab::model_picker::pick_and_save().await? {
            Some(name) => {
                picked_model = Some(name.clone());
                name
            }
            None => {
                eprintln!("Model selection cancelled. No task started.");
                std::process::exit(130);
            }
        },
        Err(error) => return Err(error.into()),
    };
    if picked_model.is_none() {
        config.model.model_name = Some(model_name.clone());
    }
    if let Some(u) = &cli.base_url {
        config.model.base_url = Some(u.clone());
    }
    if picked_model.is_none()
        && config.model.base_url.is_none()
        && config.model.provider.is_none()
        && !config.model.model_kwargs.contains_key("api_base")
        && !config
            .model
            .model_kwargs
            .contains_key("custom_llm_provider")
        && config
            .model
            .model_class
            .as_deref()
            .is_none_or(|c| c == "litellm")
    {
        bashcrab::model_picker::apply_saved_effort(&model_name, &mut config.model.model_kwargs);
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

    if !model_name.starts_with("chatgpt/")
        && picked_model.is_none()
        && can_use_live_picker
        && config_route_needs_openrouter_key(&config)
    {
        bashcrab::model_picker::ensure_openrouter_key()?;
    }

    if conversation
        && std::env::var("BASHCRAB_IMAGE_PASTE").as_deref() == Ok("1")
        && config.model.multimodal_regex.is_none()
    {
        config.model.multimodal_regex = Some("default".into());
    }
    let task = match &cli.command {
        Some(Commands::Run { task }) => task.clone(),
        Some(Commands::Config { .. } | Commands::Auth { .. }) => {
            unreachable!("management commands handled earlier")
        }
        None => {
            if let Some(t) = cli.task.or(config.run.task.clone()) {
                t
            } else {
                read_multiline_task(
                    &mut picked_model,
                    can_use_live_picker,
                    conversation,
                    &mut config.agent.mode,
                    &model_name,
                    configured_effort(&config.model.model_kwargs),
                )
                .await?
            }
        }
    };

    // Default trajectory: under the global config directory.
    if config.agent.output_path.is_none() {
        let dir = ensure_global_config_dir().unwrap_or_else(|_| global_config_dir());
        config.agent.output_path = Some(dir.join(LAST_RUN_TRAJ_NAME));
    }

    let has_config = !cli.config.is_empty()
        || std::env::var_os("BASHCRAB_MINI_CONFIG_PATH").is_some()
        || std::env::var_os("MSWEA_MINI_CONFIG_PATH").is_some();
    let explicit_dollars = match cli.cost_limit {
        Some(c) => c > 0.0,
        None => has_config && config.agent.cost_limit > 0.0 && config.agent.explicit_cost_limit,
    };
    if picked_model
        .as_deref()
        .unwrap_or(&model_name)
        .starts_with("chatgpt/")
    {
        if explicit_dollars {
            bail!(
                "ChatGPT plan usage has no dollar price. Use --step-limit instead of a dollar cap."
            )
        }
        if cli.base_url.is_some() {
            bail!("ChatGPT plan access requires the direct OpenAI endpoint")
        }
    }
    let model = match picked_model.as_deref() {
        Some(selection) => bashcrab::agent::build_selected_model(selection)?,
        None => build_model(&config)?,
    };
    validate_class_flags(None, None, cli.environment_class.as_deref())?;
    let env = build_env(&config).await?;

    let mode = if cli.yolo && !conversation {
        InteractiveMode::Yolo
    } else {
        // Default mode is confirm for both TUI and plain `run` (mini).
        InteractiveMode::parse(&config.agent.mode)
    };

    let mut agent_cfg = AgentConfig::from(&config.agent);
    agent_cfg.mode = mode;
    let output_path = agent_cfg.output_path.clone();

    let outcome = {
        // Confirm by default; yolo only with `-y` (or config mode=yolo).
        let mut ui = if mode == InteractiveMode::Yolo {
            PlainUi::yolo()
        } else {
            PlainUi::confirm()
        };
        ui.mode = mode;
        if conversation {
            ui.set_effort(active_effort(picked_model.as_deref(), &config));
        }
        if interactive_agent {
            ui.enable_change_snapshots();
        }
        if let Some(path) = &output_path {
            ui.set_trajectory_path(path.clone());
        }
        let mut agent = DefaultAgent::new(model, env.clone(), agent_cfg, Box::new(ui));
        agent.set_interactive(interactive_agent);
        agent.set_explicit_dollar_limit(explicit_dollars);
        if conversation {
            agent.enable_conversation();
            agent.load_project_context();
        }
        if can_use_live_picker {
            agent.enable_model_picker();
        }
        agent.run(&task).await.map_err(anyhow::Error::from)
    };
    // process::exit skips destructors. Wait on environment teardown on both
    // success and failure, without replacing the original status or error.
    if let Err(error) = env.cleanup().await {
        eprintln!("warning: environment cleanup failed: {error}");
    }
    let result = outcome?;
    exit_for_status(result.get("exit_status").map(|s| s.as_str()).unwrap_or(""));
}

fn configured_effort(
    kwargs: &std::collections::HashMap<String, serde_json::Value>,
) -> Option<&str> {
    kwargs
        .get("reasoning_effort")
        .or_else(|| kwargs.get("reasoning")?.get("effort"))
        .and_then(|v| v.as_str())
}

fn active_effort<'a>(picked: Option<&str>, config: &'a AppConfig) -> Option<&'a str> {
    match picked {
        Some(name) => bashcrab::model_picker::saved_effort(name),
        None => configured_effort(&config.model.model_kwargs),
    }
}

fn default_config_path() -> String {
    std::env::var("BASHCRAB_MINI_CONFIG_PATH")
        .or_else(|_| std::env::var("MSWEA_MINI_CONFIG_PATH"))
        .unwrap_or_else(|_| {
            bashcrab::config::get_config_path("bashcrab")
                .and_then(|p| p.canonicalize().map_err(Into::into))
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "bashcrab.yaml".into())
        })
}

/// Multiline task prompt (mini: `_multiline_prompt` + FileHistory / Esc+Enter toolbar).
///
/// `/model` is handled here too: it opens the shared picker and re-prompts
/// without ever becoming the task itself.
async fn read_multiline_task(
    picked_model: &mut Option<String>,
    allow_model_picker: bool,
    conversation: bool,
    mode: &mut String,
    model_name: &str,
    initial_effort: Option<&str>,
) -> Result<String> {
    loop {
        if !allow_model_picker {
            eprintln!("What do you want to do?");
        }
        let task = if conversation {
            use bashcrab::{
                agent::workspace,
                terminal_input::{Editor, Input},
            };
            let model = picked_model.as_deref().unwrap_or(model_name);
            let brand = if bashcrab::agent::display::DisplayCaps::detect().unicode {
                "🦀 bashcrab"
            } else {
                "bashcrab"
            };
            let mut status = format!("{brand} · {mode} · {model}");
            let effort = match picked_model.as_deref() {
                Some(name) => bashcrab::model_picker::saved_effort(name),
                None => initial_effort,
            };
            if let Some(level) = effort {
                status.push_str(&format!(" · {}", workspace::one_line(level)));
            }
            if !workspace::compact() {
                status.push_str(&format!(
                    "\n{} · / commands · @ files",
                    workspace::location()
                ));
            }
            let mut editor = Editor::new(String::new(), status)?;
            workspace::configure(&mut editor, false);
            editor.yolo = mode == "yolo";
            editor.draw()?;
            loop {
                match editor.poll(false)? {
                    Some(Input::Submit(text)) => break text,
                    Some(Input::Exit) => {
                        drop(editor);
                        std::process::exit(0)
                    }
                    _ => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
                }
            }
        } else {
            bashcrab::prompt_user::task_prompt(allow_model_picker)?
        }
        .trim()
        .to_string();
        if conversation {
            use bashcrab::agent::workspace;
            if let Some(msg) = workspace::settings(&task) {
                use bashcrab::agent::display::{accent, DisplayCaps};
                eprintln!("{}", accent(DisplayCaps::detect(), &msg));
                continue;
            }
            match task.as_str() {
                "/quit" | "/exit" => std::process::exit(0),
                "/yolo" | "/y" => {
                    *mode = "yolo".into();
                    continue;
                }
                "/confirm" | "/c" => {
                    *mode = "confirm".into();
                    continue;
                }
                "/help" | "/h" => {
                    eprintln!("{}", workspace::HELP);
                    continue;
                }
                "/output" | "/review" | "/commands" | "/revert" => {
                    eprintln!("No commands yet.");
                    continue;
                }
                text if text.starts_with("/model ") => {
                    *picked_model = Some(text[7..].trim().into());
                    continue;
                }
                _ => {}
            }
        }
        if allow_model_picker && task == "/model" {
            match bashcrab::model_picker::pick_for(Some(
                picked_model.as_deref().unwrap_or(model_name),
            ))
            .await
            {
                Ok(Some(name)) => {
                    *picked_model = Some(name.clone());
                    eprintln!("Model → {name} (applies to this run)");
                }
                Ok(None) => eprintln!("Model unchanged."),
                Err(error) => eprintln!("Model switch failed: {error}"),
            }
            continue;
        }
        if task.is_empty() {
            if conversation {
                continue;
            }
            bail!("no task provided");
        }
        return Ok(task);
    }
}

/// Whether the configured client actually authenticates to OpenRouter.
///
/// A custom key or any custom base URL owns its own transport and must never be
/// replaced by an OpenRouter credential prompt.
fn config_route_needs_openrouter_key(config: &AppConfig) -> bool {
    if config
        .model
        .api_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty())
        || config
            .model
            .model_kwargs
            .get("api_key")
            .and_then(|value| value.as_str())
            .is_some_and(|key| !key.trim().is_empty())
    {
        return false;
    }
    if config
        .model
        .base_url
        .as_deref()
        .is_some_and(|url| !url.trim().is_empty())
        || config
            .model
            .model_kwargs
            .get("api_base")
            .and_then(|value| value.as_str())
            .is_some_and(|url| !url.trim().is_empty())
    {
        return false;
    }
    let custom_provider = config
        .model
        .model_kwargs
        .get("custom_llm_provider")
        .and_then(|value| value.as_str());
    if let Some(provider) = custom_provider {
        return provider.eq_ignore_ascii_case("openrouter");
    }
    let class = config
        .model
        .model_class
        .as_deref()
        .unwrap_or("litellm")
        .to_ascii_lowercase();
    if class.starts_with("openrouter") {
        return true;
    }
    if class != "litellm" && !class.starts_with("litellm") {
        return false;
    }
    config
        .model
        .model_name
        .as_deref()
        .is_some_and(|name| name.starts_with("openrouter/"))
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
