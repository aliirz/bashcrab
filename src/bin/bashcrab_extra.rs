//! `bashcrab-extra` — mini-extra analogue (swebench, swebench-single, programbench, …).

use anyhow::{bail, Context, Result};
use bashcrab::programbench::{run_programbench, ProgramBenchArgs};
use bashcrab::swebench::{
    run_swebench_batch, run_swebench_single, SwebenchBatchArgs, SwebenchSingleArgs,
};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "bashcrab-extra",
    about = "Extra bashcrab commands (SWE-bench / ProgramBench batch, …)",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Evaluate on SWE-bench (batch mode)
    Swebench {
        /// SWE-bench subset alias, HuggingFace id, or path to JSON/JSONL/parquet/dir
        #[arg(long = "subset", default_value = "lite")]
        subset: String,
        /// Dataset split
        #[arg(long = "split", default_value = "dev")]
        split: String,
        /// Slice specification (e.g. `0:5`)
        #[arg(long = "slice", default_value = "")]
        slice_spec: String,
        /// Filter instance IDs by regex (Python `re.match` semantics)
        #[arg(long = "filter", default_value = "")]
        filter_spec: String,
        /// Shuffle instances (deterministic seed 42)
        #[arg(long = "shuffle", default_value_t = false)]
        shuffle: bool,
        /// Output directory for preds.json and per-instance trajectories
        #[arg(short = 'o', long = "output", default_value = ".")]
        output: PathBuf,
        /// Concurrent tokio workers
        #[arg(short = 'w', long = "workers", default_value_t = 1)]
        workers: usize,
        /// Model id
        #[arg(short = 'm', long = "model")]
        model: Option<String>,
        /// Model class (mini flag parity; recorded in config)
        #[arg(long = "model-class")]
        model_class: Option<String>,
        /// OpenAI-compatible base URL
        #[arg(long = "base-url")]
        base_url: Option<String>,
        /// Redo instances already present in preds.json
        #[arg(long = "redo-existing", default_value_t = false)]
        redo_existing: bool,
        /// YAML config file(s)
        #[arg(short = 'c', long = "config")]
        config: Vec<PathBuf>,
        /// Environment class (docker, local, singularity, bubblewrap, remote, …)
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
        /// Instance id or numeric index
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
        /// Path to instances JSON/JSONL/parquet or directory (see module docs)
        #[arg(long = "instances")]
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

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Swebench {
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
        } => {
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
        }
        Commands::SwebenchSingle {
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
        } => {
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
        }
        Commands::Programbench {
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
        } => {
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
        }
    }
    Ok(())
}
