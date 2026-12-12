//! `bashcrab-extra` — utilities mirroring mini-extra (config, inspect, github, programbench).

use anyhow::{bail, Context, Result};
use bashcrab::global_config::{
    configure_if_first_time, ensure_global_config_dir, global_config_file, load_global_dotenv,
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
    about = "Extra utilities for bashcrab (config, inspector, github, benchmarks)",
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
    /// Fetch a GitHub issue into an agent task
    Github {
        /// Issue URL, e.g. https://github.com/owner/repo/issues/1
        url: String,
        /// Write the task to this file instead of stdout
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        /// Print clone/checkout hint for the issue's repository
        #[arg(long)]
        clone_hint: bool,
        /// Run `bashcrab -t <task> …` after fetching (passes through remaining flags via env)
        #[arg(long)]
        run: bool,
        /// Model override when using `--run`
        #[arg(short = 'm', long = "model")]
        model: Option<String>,
        /// YOLO when using `--run`
        #[arg(short = 'y', long = "yolo")]
        yolo: bool,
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
    /// Print the global config path
    Path,
}

#[tokio::main]
async fn main() -> Result<()> {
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
        Some(ExtraCommand::Github {
            url,
            output,
            clone_hint,
            run,
            model,
            yolo,
        }) => run_github(&url, output, clone_hint, run, model, yolo).await,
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
    eprintln!("  github                  Fetch a GitHub issue into a task");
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
            let _ = load_global_dotenv();
            println!("set {key} in {}", global_config_file().display());
            Ok(())
        }
        ConfigAction::Unset { key } => {
            let key = match key {
                Some(k) => k,
                None => prompt("Enter the key to unset: ")?,
            };
            unset_key(&key)?;
            println!("unset {key} in {}", global_config_file().display());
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
struct GhIssue {
    title: String,
    body: Option<String>,
    html_url: Option<String>,
}

#[derive(Debug)]
struct ParsedIssueUrl {
    owner: String,
    repo: String,
    number: u64,
}

fn parse_github_issue_url(url: &str) -> Result<ParsedIssueUrl> {
    // Accept https://github.com/owner/repo/issues/N (+ optional query/fragment)
    let url = url.trim().trim_end_matches('/');
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("github.com/"))
        .context("expected a github.com issue URL")?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() < 4 || parts[2] != "issues" {
        bail!("URL must look like https://github.com/OWNER/REPO/issues/N");
    }
    let number: u64 = parts[3]
        .split(['#', '?'])
        .next()
        .unwrap_or(parts[3])
        .parse()
        .context("issue number")?;
    Ok(ParsedIssueUrl {
        owner: parts[0].to_string(),
        repo: parts[1].to_string(),
        number,
    })
}

async fn fetch_github_issue(parsed: &ParsedIssueUrl) -> Result<GhIssue> {
    let api = format!(
        "https://api.github.com/repos/{}/{}/issues/{}",
        parsed.owner, parsed.repo, parsed.number
    );
    let mut req = reqwest::Client::new()
        .get(&api)
        .header("User-Agent", "bashcrab-extra")
        .header("Accept", "application/vnd.github+json");
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
    } else if let Ok(token) = std::env::var("GH_TOKEN") {
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
    }
    let resp = req.send().await.context("github API request")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("GitHub API {status}: {body}");
    }
    Ok(resp.json().await?)
}

fn format_issue_task(parsed: &ParsedIssueUrl, issue: &GhIssue) -> String {
    let body = issue.body.as_deref().unwrap_or("").trim();
    let url = issue.html_url.clone().unwrap_or_else(|| {
        format!(
            "https://github.com/{}/{}/issues/{}",
            parsed.owner, parsed.repo, parsed.number
        )
    });
    format!(
        "GitHub Issue: {}\n\n{}\n\n---\nSource: {url}\nRepository: https://github.com/{}/{}\n",
        issue.title, body, parsed.owner, parsed.repo
    )
}

async fn run_github(
    url: &str,
    output: Option<PathBuf>,
    clone_hint: bool,
    run: bool,
    model: Option<String>,
    yolo: bool,
) -> Result<()> {
    let _ = configure_if_first_time();
    let parsed = parse_github_issue_url(url)?;
    let issue = fetch_github_issue(&parsed).await?;
    let task = format_issue_task(&parsed, &issue);

    if clone_hint {
        eprintln!(
            "# clone / checkout hint:\ngit clone https://github.com/{}/{}.git\ncd {}\n# then: bashcrab -t @task.txt\n",
            parsed.owner, parsed.repo, parsed.repo
        );
    }

    if let Some(path) = &output {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, &task)?;
        eprintln!("wrote task to {}", path.display());
    } else if !run {
        print!("{task}");
    }

    if run {
        let mut cmd = Command::new("bashcrab");
        cmd.arg("-t").arg(&task);
        if let Some(m) = model {
            cmd.arg("-m").arg(m);
        }
        if yolo {
            cmd.arg("-y").arg("--no-tui");
        }
        let status = cmd.status().context("failed to spawn bashcrab")?;
        if !status.success() {
            bail!("bashcrab exited with {status}");
        }
    }
    Ok(())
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
