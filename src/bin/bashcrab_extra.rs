//! `bashcrab-extra` — utilities mirroring mini-extra (config, inspect, programbench).

use anyhow::{Context, Result};
use bashcrab::global_config::{
    ensure_global_config_dir, global_config_file, load_global_dotenv, reload_global_dotenv,
    set_key, setup_interactive, unset_key,
};
use bashcrab::inspector::run_inspector;
use clap::{Parser, Subcommand};
use serde::Deserialize;
use serde_json::Value;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::Command;

#[derive(Parser, Debug)]
#[command(
    name = "bashcrab-extra",
    about = "Extra utilities for bashcrab (config, inspector, benchmarks)",
    version,
    subcommand_required = false
)]
struct Cli {
    #[command(subcommand)]
    command: Option<ExtraCommand>,
}

#[derive(Subcommand, Debug)]
enum ExtraCommand {
    /// Manage the global config file (~/.config/bashcrab/.env)
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Browse trajectory files (aliases: i, inspector)
    #[command(visible_alias = "i", visible_alias = "inspector")]
    Inspect {
        /// Directory to search or a specific `.traj.json` file
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Show reasoning content when present
        #[arg(long = "reasoning", default_value_t = true)]
        reasoning: bool,
        #[arg(long = "no-reasoning", overrides_with = "reasoning")]
        no_reasoning: bool,
    },
    /// ProgramBench batch runner (simplified stub: load JSONL + print plan)
    Programbench {
        /// JSONL file of instances (`instance_id` + `problem_statement` required)
        #[arg(short = 'i', long = "instances")]
        instances: PathBuf,
        /// Output directory for per-instance trajectories
        #[arg(short = 'o', long = "output", default_value = "pb_out")]
        output: PathBuf,
        /// Actually invoke bashcrab per instance (requires API key); default is dry-run
        #[arg(long)]
        execute: bool,
        #[arg(short = 'm', long = "model")]
        model: Option<String>,
        /// Max instances to process (0 = all)
        #[arg(long, default_value_t = 0)]
        limit: usize,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// Interactive first-run setup
    Setup,
    /// Set KEY VALUE in the global `.env`
    Set {
        key: Option<String>,
        value: Option<String>,
    },
    /// Unset KEY from the global `.env`
    Unset { key: Option<String> },
    /// Open the global `.env` in `$EDITOR`
    Edit,
    /// Print the global config path
    Path,
}

fn main() -> Result<()> {
    let _ = load_global_dotenv();
    let cli = Cli::parse();
    match cli.command {
        None => {
            print_help();
            Ok(())
        }
        Some(ExtraCommand::Config { action }) => run_config(action),
        Some(ExtraCommand::Inspect {
            path,
            reasoning,
            no_reasoning,
        }) => {
            let show = reasoning && !no_reasoning;
            run_inspector(&path, show).map_err(Into::into)
        }
        Some(ExtraCommand::Programbench {
            instances,
            output,
            execute,
            model,
            limit,
        }) => run_programbench(instances, output, execute, model, limit),
    }
}

fn print_help() {
    eprintln!("bashcrab-extra — central entry point for extra commands\n");
    eprintln!("Available sub-commands:\n");
    eprintln!("  config                  Manage the global config file");
    eprintln!("  inspect / i / inspector Browse trajectories");
    eprintln!("  programbench            Batch ProgramBench (JSONL stub)");
    eprintln!("\nRun `bashcrab-extra <cmd> --help` for details.");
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
            println!("set {key} in {}", global_config_file().display());
            Ok(())
        }
        ConfigAction::Unset { key } => {
            let key = match key {
                Some(k) => k,
                None => prompt("Enter the key to unset: ")?,
            };
            unset_key(&key)?;
            let _ = reload_global_dotenv();
            println!("unset {key} in {}", global_config_file().display());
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
                anyhow::bail!("{editor} exited with {status}");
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

#[derive(Debug, Deserialize)]
struct PbInstance {
    instance_id: String,
    #[serde(default)]
    problem_statement: Option<String>,
    #[serde(default)]
    statement: Option<String>,
    #[serde(flatten)]
    _rest: Value,
}

fn run_programbench(
    instances_path: PathBuf,
    output: PathBuf,
    execute: bool,
    model: Option<String>,
    limit: usize,
) -> Result<()> {
    let text = std::fs::read_to_string(&instances_path)
        .with_context(|| format!("read {}", instances_path.display()))?;
    let mut instances = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let inst: PbInstance =
            serde_json::from_str(line).with_context(|| format!("parse JSONL line {}", i + 1))?;
        instances.push(inst);
    }
    if limit > 0 && instances.len() > limit {
        instances.truncate(limit);
    }
    std::fs::create_dir_all(&output)?;
    println!(
        "programbench: {} instance(s) from {} → {}",
        instances.len(),
        instances_path.display(),
        output.display()
    );
    for inst in &instances {
        let task = inst
            .problem_statement
            .clone()
            .or_else(|| inst.statement.clone())
            .unwrap_or_default();
        let traj = output.join(format!("{}.traj.json", inst.instance_id));
        println!(
            "  - {} (task chars={}, traj={})",
            inst.instance_id,
            task.chars().count(),
            traj.display()
        );
        if !execute {
            continue;
        }
        if task.is_empty() {
            eprintln!("    skip: empty problem statement");
            continue;
        }
        let mut cmd = Command::new("bashcrab");
        cmd.arg("run").arg("-t").arg(&task).arg("-o").arg(&traj);
        if let Some(m) = &model {
            cmd.arg("-m").arg(m);
        }
        cmd.arg("-y");
        let status = cmd.status().context("spawn bashcrab")?;
        if !status.success() {
            eprintln!("    bashcrab failed: {status}");
        }
    }
    if !execute {
        println!("dry-run only (pass --execute to invoke bashcrab per instance)");
    }
    Ok(())
}
