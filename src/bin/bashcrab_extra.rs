//! `bashcrab-extra` — mini-extra analogue.
//!
//! Subcommands: config, inspect (i/inspector), swebench, swebench-single, programbench.
//! Also installable as `bashcrab-e` (docs D074).

use anyhow::{bail, Context, Result};
use bashcrab::global_config::{
    ensure_global_config_dir, global_config_file, load_global_dotenv, reload_global_dotenv,
    set_key, setup_interactive, unset_key,
};
use bashcrab::inspector::run_inspector;
use bashcrab::programbench::{run_programbench, ProgramBenchArgs};
use bashcrab::swebench::{
    run_swebench_batch, run_swebench_single, SwebenchBatchArgs, SwebenchSingleArgs,
};
use clap::{Parser, Subcommand};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::Command;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "bashcrab-extra",
    about = "Extra utilities for bashcrab (config, inspector, SWE-bench, ProgramBench)",
    version,
    subcommand_required = false
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Manage the global config file
    Config {
        /// Subcommand (omit to print help — mini `no_args_is_help`, D075).
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
    /// Browse trajectory files (aliases: i, inspector)
    #[command(visible_alias = "i", visible_alias = "inspector")]
    Inspect {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long = "reasoning", default_value_t = true)]
        reasoning: bool,
        #[arg(long = "no-reasoning", overrides_with = "reasoning")]
        no_reasoning: bool,
    },
    /// Evaluate on SWE-bench (batch mode)
    Swebench {
        #[arg(long = "subset", default_value = "lite")]
        subset: String,
        #[arg(long = "split", default_value = "dev")]
        split: String,
        #[arg(long = "slice", default_value = "")]
        slice_spec: String,
        #[arg(long = "filter", default_value = "")]
        filter_spec: String,
        #[arg(long = "shuffle", default_value_t = false)]
        shuffle: bool,
        #[arg(short = 'o', long = "output", default_value = ".")]
        output: PathBuf,
        #[arg(short = 'w', long = "workers", default_value_t = 1)]
        workers: usize,
        #[arg(short = 'm', long = "model")]
        model: Option<String>,
        #[arg(long = "model-class")]
        model_class: Option<String>,
        #[arg(long = "base-url")]
        base_url: Option<String>,
        #[arg(long = "redo-existing", default_value_t = false)]
        redo_existing: bool,
        #[arg(short = 'c', long = "config")]
        config: Vec<PathBuf>,
        #[arg(long = "environment-class")]
        environment_class: Option<String>,
    },
    /// Evaluate on a single SWE-bench instance
    #[command(name = "swebench-single")]
    SwebenchSingle {
        #[arg(long = "subset", default_value = "lite")]
        subset: String,
        #[arg(long = "split", default_value = "dev")]
        split: String,
        #[arg(short = 'i', long = "instance")]
        instance: String,
        #[arg(short = 'm', long = "model")]
        model: Option<String>,
        #[arg(long = "model-class")]
        model_class: Option<String>,
        #[arg(long = "agent-class")]
        agent_class: Option<String>,
        #[arg(long = "base-url")]
        base_url: Option<String>,
        #[arg(short = 'y', long = "yolo", default_value_t = false)]
        yolo: bool,
        #[arg(short = 'l', long = "cost-limit")]
        cost_limit: Option<f64>,
        #[arg(short = 'c', long = "config")]
        config: Vec<PathBuf>,
        #[arg(long = "environment-class")]
        environment_class: Option<String>,
        #[arg(long = "exit-immediately", default_value_t = false)]
        exit_immediately: bool,
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
    },
    /// Evaluate on ProgramBench (batch mode)
    Programbench {
        #[arg(short = 'i', long = "instances")]
        instances: Option<PathBuf>,
        #[arg(long = "slice", default_value = "")]
        slice_spec: String,
        #[arg(long = "filter", default_value = "")]
        filter_spec: String,
        #[arg(long = "shuffle", default_value_t = false)]
        shuffle: bool,
        #[arg(short = 'o', long = "output", default_value = "")]
        output: PathBuf,
        #[arg(short = 'w', long = "workers", default_value_t = 1)]
        workers: usize,
        #[arg(short = 'm', long = "model")]
        model: Option<String>,
        #[arg(long = "model-class")]
        model_class: Option<String>,
        #[arg(long = "base-url")]
        base_url: Option<String>,
        #[arg(long = "redo-existing", default_value_t = false)]
        redo_existing: bool,
        #[arg(short = 'c', long = "config")]
        config: Vec<PathBuf>,
        #[arg(long = "environment-class")]
        environment_class: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// Setup the global config file.
    #[command(about = "Setup the global config file.")]
    Setup,
    /// Set a key in the global config file.
    #[command(about = "Set a key in the global config file.")]
    Set {
        key: Option<String>,
        value: Option<String>,
    },
    /// Unset a key in the global config file.
    #[command(about = "Unset a key in the global config file.")]
    Unset { key: Option<String> },
    /// Edit the global config file.
    #[command(about = "Edit the global config file.")]
    Edit,
    /// Print the path to the global config file
    #[command(hide = true)]
    Path,
}

fn print_help() {
    // D436: mini-extra docstring list (no args / -h / unknown).
    println!("This is the central entry point for all extra commands from mini-swe-agent.\n");
    println!("Available sub-commands:\n");
    println!("  config: Manage the global config file");
    println!("  inspect or i or inspector: Run inspector (browse trajectories)");
    println!("  swebench: Evaluate on SWE-bench (batch mode)");
    println!("  swebench-single: Evaluate on SWE-bench (single instance)");
    println!("  programbench: Run on ProgramBench (batch mode)");
}

fn print_config_help() {
    println!("Utility to manage the global config file.\n\nYou can also directly edit the `.env` file in the config directory.\n\nIt is located at {}.\n", global_config_file().display());
    println!("Usage: bashcrab-extra config <COMMAND>\n");
    println!("Commands:");
    println!("  setup  Setup the global config file.");
    println!("  set    Set a key in the global config file.");
    println!("  unset  Unset a key in the global config file.");
    println!("  edit   Edit the global config file.");
}

fn known_top_level(cmd: &str) -> bool {
    matches!(
        cmd,
        "config"
            | "inspect"
            | "i"
            | "inspector"
            | "swebench"
            | "swebench-single"
            | "programbench"
            | "-h"
            | "--help"
            | "--version"
            | "-V"
    )
}

#[tokio::main]
pub(crate) async fn main() {
    if let Err(error) = run_cli().await {
        std::process::exit(bashcrab::utils::report_cli_error(&error));
    }
}

async fn run_cli() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    bashcrab::global_config::print_startup();
    let _ = load_global_dotenv();

    // D436: no args / -h / unknown top-level → print subcommand list (mini-extra).
    let argv: Vec<String> = std::env::args().collect();
    match argv.get(1).map(String::as_str) {
        None | Some("-h") | Some("--help") => {
            print_help();
            return Ok(());
        }
        Some(cmd) if !known_top_level(cmd) => {
            print_help();
            return Ok(());
        }
        _ => {}
    }

    let cli = Cli::try_parse().unwrap_or_else(|e| {
        let code = if e.use_stderr() { 1 } else { 0 };
        let _ = e.print();
        std::process::exit(code);
    });
    match cli.command {
        None => {
            print_help();
            Ok(())
        }
        Some(Commands::Config { action: None }) => {
            // D075 — bare `config` prints help (typer no_args_is_help).
            print_config_help();
            std::process::exit(2)
        }
        Some(Commands::Config {
            action: Some(action),
        }) => run_config(action),
        Some(Commands::Inspect {
            path,
            reasoning,
            no_reasoning,
        }) => {
            let show = reasoning && !no_reasoning;
            run_inspector(&path, show).map_err(Into::into)
        }
        Some(Commands::Swebench {
            subset,
            split,
            slice_spec,
            filter_spec,
            shuffle,
            output,
            workers,
            model,
            model_class,
            base_url,
            redo_existing,
            config,
            environment_class,
        }) => {
            if workers == 0 {
                bail!("--workers must be >= 1");
            }
            let args = SwebenchBatchArgs {
                subset,
                split,
                slice_spec,
                filter_spec,
                shuffle,
                output,
                workers,
                model,
                model_class,
                base_url,
                redo_existing,
                config_paths: config,
                environment_class,
            };
            run_swebench_batch(args)
                .await
                .context("swebench batch failed")?;
            Ok(())
        }
        Some(Commands::SwebenchSingle {
            subset,
            split,
            instance,
            model,
            model_class,
            agent_class,
            base_url,
            yolo,
            cost_limit,
            config,
            environment_class,
            exit_immediately,
            output,
        }) => {
            let args = SwebenchSingleArgs {
                subset,
                split,
                instance,
                model,
                model_class,
                agent_class,
                base_url,
                yolo,
                cost_limit,
                config_paths: config,
                environment_class,
                exit_immediately,
                output,
            };
            let result = run_swebench_single(args)
                .await
                .context("swebench-single failed")?;
            println!(
                "exit_status={}",
                result.get("exit_status").map(|s| s.as_str()).unwrap_or("")
            );
            Ok(())
        }
        Some(Commands::Programbench {
            instances,
            slice_spec,
            filter_spec,
            shuffle,
            output,
            workers,
            model,
            model_class,
            base_url,
            redo_existing,
            config,
            environment_class,
        }) => {
            if workers == 0 {
                bail!("--workers must be >= 1");
            }
            let args = ProgramBenchArgs {
                instances,
                slice_spec,
                filter_spec,
                shuffle,
                output,
                workers,
                model,
                model_class,
                base_url,
                redo_existing,
                config_paths: config,
                environment_class,
            };
            run_programbench(args)
                .await
                .context("programbench batch failed")?;
            Ok(())
        }
    }
}

fn run_config(action: ConfigAction) -> Result<()> {
    match action {
        ConfigAction::Setup => {
            ensure_global_config_dir()?;
            setup_interactive(std::io::stdin().is_terminal())?;
            Ok(())
        }
        ConfigAction::Set { key, value } => {
            ensure_global_config_dir()?;
            let key = match key {
                Some(k) => k,
                None => prompt("Enter the key to set: ")?,
            };
            let value = match value {
                Some(v) => v,
                None => prompt(&format!("Enter the value for {key}: "))?,
            };
            set_key(&key, &value)?;
            let _ = reload_global_dotenv();
            Ok(())
        }
        ConfigAction::Unset { key } => {
            let key = match key {
                Some(k) => k,
                None => prompt("Enter the key to unset: ")?,
            };
            unset_key(&key)?;
            let _ = reload_global_dotenv();
            Ok(())
        }
        ConfigAction::Edit => {
            ensure_global_config_dir()?;
            let path = global_config_file();
            if !path.exists() {
                std::fs::write(&path, "")?;
            }
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "nano".into());
            let status = Command::new(&editor)
                .arg(&path)
                .status()
                .with_context(|| format!("failed to spawn EDITOR={editor}"))?;
            if !status.success() {
                bail!("{editor} exited with {status}");
            }
            let _ = reload_global_dotenv();
            println!("reloaded {}", path.display());
            Ok(())
        }
        ConfigAction::Path => {
            println!("{}", global_config_file().display());
            Ok(())
        }
    }
}

fn prompt(msg: &str) -> Result<String> {
    eprint!("{msg}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}
