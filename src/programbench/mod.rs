//! ProgramBench batch runner (mini-extra `programbench` parity, G26).
//!
//! ## Instance discovery
//! Mini imports `programbench.utils.load_data.load_all_instances` (Python package).
//! bashcrab has no Python dependency; provide instances via:
//! - `--instances PATH` — JSON/JSONL/parquet file or directory
//! - `$BASHCRAB_PROGRAMBENCH_INSTANCES` / `$MSWEA_PROGRAMBENCH_INSTANCES`
//! - default cache: `~/.cache/bashcrab/programbench/instances.json`
//!
//! Each instance needs at least `instance_id` and `image_name`. Output layout
//! matches mini / `programbench eval`: `<out>/<id>/submission.tar.gz` + traj.

use crate::agent::{AgentConfig, DefaultAgent};
use crate::config::AppConfig;
use crate::config::EnvironmentSection;
use crate::env::{get_environment, normalize_env_class, DockerEnvironment, Environment};
// DockerEnvironment retained for typed `copy_submission_docker` helper.
use crate::error::{BashcrabError, Result};
use crate::model::{Action, Model};
use crate::swebench::{filter_instances, load_instances, BatchProgress, SwebenchInstance};
use crate::trajectory::Trajectory;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tracing::{error, info, warn};

/// Hardcoded image tag from mini `programbench.py` (`_IMAGE_TAG`).
pub const IMAGE_TAG: &str = "task_cleanroom_v6";

/// Default wall-time limit from mini `programbench.yaml`.
pub const DEFAULT_WALL_TIME_SECONDS: u64 = 21600;

/// Mini's ProgramBench git identity setup command. Only run inside sandboxed
/// environments (Docker/Singularity/etc.), never against the host repo.
const GIT_IDENTITY_COMMAND: &str =
    r#"git config user.name "mini-swe-agent" && git config user.email "mini-swe-agent@proton.me""#;

/// Per-process git identity for the host-local environment. These affect only
/// child processes and never write to repository/user git config.
const GIT_IDENTITY_ENV: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "mini-swe-agent"),
    ("GIT_AUTHOR_EMAIL", "mini-swe-agent@proton.me"),
    ("GIT_COMMITTER_NAME", "mini-swe-agent"),
    ("GIT_COMMITTER_EMAIL", "mini-swe-agent@proton.me"),
];

/// Configure ProgramBench's mini git identity. Returns whether mini's setup
/// command should be executed after constructing the environment.
///
/// Local environments inherit the caller's filesystem, so running `git config`
/// there would rewrite the real repository's `.git/config`. Use per-process
/// author/committer variables instead. Sandbox/container environments retain
/// mini's literal setup command because it only mutates the sandbox.
fn configure_git_identity(section: &mut EnvironmentSection) -> bool {
    let class = normalize_env_class(section.environment_class.as_deref().unwrap_or("local"));
    if class == "local" {
        for (key, value) in GIT_IDENTITY_ENV {
            section
                .env
                .entry(key.to_string())
                .or_insert_with(|| value.to_string());
        }
        false
    } else {
        true
    }
}

#[derive(Debug, Clone)]
pub struct ProgramBenchArgs {
    pub instances: Option<PathBuf>,
    pub slice_spec: String,
    pub filter_spec: String,
    pub shuffle: bool,
    pub output: PathBuf,
    pub workers: usize,
    pub model: Option<String>,
    pub model_class: Option<String>,
    pub base_url: Option<String>,
    pub redo_existing: bool,
    pub config_paths: Vec<PathBuf>,
    pub environment_class: Option<String>,
}

impl Default for ProgramBenchArgs {
    fn default() -> Self {
        Self {
            instances: None,
            slice_spec: String::new(),
            filter_spec: String::new(),
            shuffle: false,
            output: PathBuf::new(),
            workers: 1,
            model: None,
            model_class: None,
            base_url: None,
            redo_existing: false,
            config_paths: Vec::new(),
            environment_class: None,
        }
    }
}

fn resolve_instances_path(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p.to_path_buf());
    }
    for key in [
        "BASHCRAB_PROGRAMBENCH_INSTANCES",
        "MSWEA_PROGRAMBENCH_INSTANCES",
    ] {
        if let Ok(v) = std::env::var(key) {
            let p = PathBuf::from(v);
            if p.exists() {
                return Ok(p);
            }
        }
    }
    let cache = dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("bashcrab")
        .join("programbench")
        .join("instances.json");
    if cache.exists() {
        return Ok(cache);
    }
    // D172: discover via `pip install programbench` (Python load_all_instances) and cache JSON.
    if let Some(exported) = try_export_programbench_via_python(&cache) {
        return Ok(exported);
    }
    Err(BashcrabError::Config(
        "ProgramBench instances not found. Mini uses `pip install programbench` + \
         load_all_instances(); bashcrab needs a JSON/JSONL/parquet file or directory. \
         Pass --instances PATH, or set $BASHCRAB_PROGRAMBENCH_INSTANCES, or place \
         ~/.cache/bashcrab/programbench/instances.json \
         (fields: instance_id, image_name, …). Tried `python3 -c 'from programbench…'`."
            .into(),
    ))
}

/// Export instances from an installed `programbench` package into `cache_path`.
fn try_export_programbench_via_python(cache_path: &Path) -> Option<PathBuf> {
    if let Some(parent) = cache_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out = cache_path.display().to_string();
    let script = format!(
        r#"
import json, sys
from pathlib import Path
try:
    from programbench.utils.load_data import load_all_instances
except Exception as e:
    print(e, file=sys.stderr)
    sys.exit(2)
inst = load_all_instances(include_tests=False)
Path({out:?}).write_text(json.dumps(inst))
print(len(inst))
"#
    );
    let result = std::process::Command::new("python3")
        .arg("-c")
        .arg(&script)
        .output()
        .ok()?;
    if !result.status.success() {
        warn!(
            "programbench python discovery failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        return None;
    }
    if cache_path.exists() {
        info!(
            "Discovered ProgramBench instances via pip programbench → {}",
            cache_path.display()
        );
        Some(cache_path.to_path_buf())
    } else {
        None
    }
}

fn builtin_programbench_config() -> AppConfig {
    AppConfig::from_yaml_str(include_str!("../../config/benchmarks/programbench.yaml"))
        .unwrap_or_else(|_| {
            let mut c = AppConfig::builtin_default();
            c.agent.wall_time_limit_seconds = DEFAULT_WALL_TIME_SECONDS;
            c.agent.step_limit = 1000;
            c.agent.cost_limit = 0.0;
            c.agent.mode = "yolo".into();
            c.agent.confirm_exit = false;
            c.environment.environment_class = Some("docker".into());
            c.environment.cwd = Some("/workspace".into());
            c.environment.timeout = Some(180);
            c.environment.container_timeout = Some("7h".into());
            c.environment.executable = Some("docker".into());
            c.environment.run_args = Some(vec!["--rm".into(), "--network".into(), "none".into()]);
            c
        })
}

fn build_config(args: &ProgramBenchArgs) -> Result<AppConfig> {
    let mut config = if args.config_paths.is_empty() {
        builtin_programbench_config()
    } else {
        AppConfig::load_layered(&args.config_paths)?
    };
    if let Some(m) = &args.model {
        config.model.model_name = Some(m.clone());
    }
    if let Some(mc) = &args.model_class {
        config.model.model_class = Some(mc.clone());
    }
    if let Some(u) = &args.base_url {
        config.model.base_url = Some(u.clone());
        if config.model.api_key.is_none() {
            config.model.api_key =
                Some(std::env::var("OPENROUTER_API_KEY").unwrap_or_else(|_| "test-key".into()));
        }
    }
    if let Some(c) = &args.environment_class {
        config.environment.environment_class = Some(c.clone());
    }
    config.agent.mode = "yolo".into();
    config.agent.confirm_exit = false;
    if config.agent.wall_time_limit_seconds == 0 {
        config.agent.wall_time_limit_seconds = DEFAULT_WALL_TIME_SECONDS;
    }
    Ok(config)
}

fn build_model(config: &AppConfig) -> Result<Arc<dyn Model>> {
    let mut opts = config.to_model_build_opts();
    if opts
        .model_name
        .as_deref()
        .map(str::is_empty)
        .unwrap_or(true)
    {
        if let Ok(m) = std::env::var("BASHCRAB_MODEL") {
            opts.model_name = Some(m);
        }
    }
    crate::model::build_model(opts)
}

/// Strip `raw_output` from message extras (mini `ProgramBenchAgent.serialize`).
pub fn strip_raw_output_from_trajectory(traj: &mut Trajectory) {
    for msg in &mut traj.messages {
        msg.extra.raw_output = None;
        if let Some(Value::Array(obs)) = msg.extra.other.get_mut("observations") {
            for item in obs {
                if let Some(obj) = item.as_object_mut() {
                    obj.remove("raw_output");
                }
            }
        }
    }
}

/// Tar+gzip `/workspace` from a Docker environment to `dest` (mini `copy_submission`).
///
/// Prefer `docker cp` when `serialize_info` exposes `container_id`; otherwise fall back
/// to base64 over the execute channel (works for any [`Environment`]).
pub async fn copy_submission(env: &dyn Environment, dest: &Path) -> Result<()> {
    export_submission_via_env(env, dest).await
}

/// Docker-specific submission export via `docker cp` (mini path).
pub async fn copy_submission_docker(env: &DockerEnvironment, dest: &Path) -> Result<()> {
    let id = env.container_id().await.ok_or_else(|| {
        BashcrabError::Environment("copy_submission requires a started container".into())
    })?;
    let executable = env.config().executable.clone();
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let container_tar = "/tmp/_submission.tar.gz";
    let out = env
        .execute(
            &Action {
                command: format!("tar -czf {container_tar} -C /workspace ."),
                tool_call_id: None,
                timeout: None,
            },
            Some("/"),
            Some(300),
        )
        .await
        .map_err(|e| BashcrabError::Environment(format!("tar submission failed: {e}")))?;
    if out.returncode != 0 {
        return Err(BashcrabError::Environment(format!(
            "tar submission failed: {}",
            out.output
        )));
    }
    let status = tokio::process::Command::new(&executable)
        .arg("cp")
        .arg(format!("{id}:{container_tar}"))
        .arg(dest)
        .output()
        .await
        .map_err(|e| BashcrabError::Environment(format!("docker cp failed: {e}")))?;
    if !status.status.success() {
        return Err(BashcrabError::Environment(format!(
            "docker cp failed: {}",
            String::from_utf8_lossy(&status.stderr)
        )));
    }
    Ok(())
}

async fn process_instance(
    instance: SwebenchInstance,
    output_dir: PathBuf,
    config: AppConfig,
    progress: Arc<BatchProgress>,
) -> Result<()> {
    let iid = instance.instance_id.clone();
    let instance_dir = output_dir.join(&iid);
    let traj_path = instance_dir.join(format!("{iid}.traj.json"));
    let _ = std::fs::remove_file(&traj_path);

    progress.on_instance_start(&iid);
    progress.update_instance_status(&iid, "Starting environment");

    let mut inst_config = config.clone();
    let image_base = instance
        .image_name
        .clone()
        .or_else(|| instance.docker_image.clone())
        .or_else(|| {
            instance
                .extra
                .get("image_name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .ok_or_else(|| {
            BashcrabError::Config(format!("ProgramBench instance `{iid}` missing image_name"))
        })?;
    // mini: f"{instance['image_name']}:{_IMAGE_TAG}"
    let image = if image_base.contains(':') {
        image_base
    } else {
        format!("{image_base}:{IMAGE_TAG}")
    };
    inst_config.environment.image = Some(image);
    if inst_config.environment.environment_class.is_none() {
        inst_config.environment.environment_class = Some("docker".into());
    }
    // Configure identity before creating the environment (local env snapshots
    // its env map at construction).
    let run_git_identity_command = configure_git_identity(&mut inst_config.environment);

    let mut extra_info = json!({});
    let (agent_opt, exit_status) = match get_environment(&inst_config.environment).await {
        Ok(env) => {
            if run_git_identity_command {
                let _ = env
                    .execute(
                        &Action {
                            command:
                                // Match mini programbench.py exactly (string parity).
                                GIT_IDENTITY_COMMAND.into(),
                            tool_call_id: None,
                            timeout: None,
                        },
                        None,
                        None,
                    )
                    .await;
            }

            let model = build_model(&inst_config)?;
            let mut agent_cfg = AgentConfig::from(&inst_config.agent);
            agent_cfg.output_path = Some(traj_path.clone());
            let mut agent = DefaultAgent::new(
                model,
                env,
                agent_cfg,
                Box::new(crate::swebench::progress::ProgressUi {
                    progress: progress.clone(),
                    instance_id: iid.clone(),
                }),
            );
            let mut vars = Map::new();
            vars.insert("instance".into(), json!(instance.as_template_map()));
            agent.set_extra_template_vars(vars);
            progress.update_instance_status(&iid, "Running");
            let task = instance
                .extra
                .get("task")
                .and_then(|v| v.as_str())
                .unwrap_or(instance.problem_statement.as_str());
            let status = match agent.run(task).await {
                Ok(info) => info
                    .get("exit_status")
                    .cloned()
                    .unwrap_or_else(|| "Unknown".into()),
                Err(e) => {
                    error!("Error processing ProgramBench {iid}: {e}");
                    extra_info = json!({ "exception_str": e.to_string() });
                    "BashcrabError".into()
                }
            };
            (Some(agent), status)
        }
        Err(e) => {
            error!("Environment error for {iid}: {e}");
            extra_info = json!({ "exception_str": e.to_string() });
            (None::<DefaultAgent>, "EnvironmentError".into())
        }
    };

    if let Some(agent) = agent_opt {
        let dest = instance_dir.join("submission.tar.gz");
        if let Err(e) = export_submission_via_env(agent.env.as_ref(), &dest).await {
            warn!("Failed to copy submission for {iid}: {e}");
            if let Some(obj) = extra_info.as_object_mut() {
                obj.insert("submission_copy_error".into(), Value::String(e.to_string()));
            }
        }

        let mut traj = agent.trajectory();
        strip_raw_output_from_trajectory(&mut traj);
        traj.info.exit_status = exit_status.clone();
        traj.instance_id = Some(iid.clone());
        if let Some(parent) = traj_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut value = serde_json::to_value(&traj)?;
        if let Some(obj) = value.as_object_mut() {
            obj.insert("instance_id".into(), Value::String(iid.clone()));
            if let Some(info) = obj.get_mut("info").and_then(|i| i.as_object_mut()) {
                info.insert("exit_status".into(), Value::String(exit_status.clone()));
                if let Some(ex) = extra_info.get("exception_str") {
                    info.insert("exception_str".into(), ex.clone());
                }
                if let Some(ex) = extra_info.get("submission_copy_error") {
                    info.insert("submission_copy_error".into(), ex.clone());
                }
            }
        }
        std::fs::write(&traj_path, serde_json::to_string_pretty(&value)?)?;
        info!("Saved trajectory to '{}'", traj_path.display());
    }

    progress.on_instance_end(&iid, &exit_status);
    Ok(())
}

async fn export_submission_via_env(env: &dyn Environment, dest: &Path) -> Result<()> {
    let container_tar = "/tmp/_submission.tar.gz";
    let out = env
        .execute(
            &Action {
                command: format!("tar -czf {container_tar} -C /workspace ."),
                tool_call_id: None,
                timeout: None,
            },
            Some("/"),
            Some(300),
        )
        .await
        .map_err(|e| BashcrabError::Environment(format!("tar failed: {e}")))?;
    if out.returncode != 0 {
        return Err(BashcrabError::Environment(format!(
            "tar failed: {}",
            out.output
        )));
    }

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Prefer docker cp when serialize_info exposes container_id (mini path).
    let info = env.serialize_info();
    if let Some(id) = info.get("container_id").and_then(|v| v.as_str()) {
        let executable = info
            .pointer("/environment/executable")
            .and_then(|v| v.as_str())
            .unwrap_or("docker");
        let status = tokio::process::Command::new(executable)
            .arg("cp")
            .arg(format!("{id}:{container_tar}"))
            .arg(dest)
            .output()
            .await
            .map_err(|e| BashcrabError::Environment(format!("docker cp failed: {e}")))?;
        if status.status.success() {
            return Ok(());
        }
        warn!(
            "docker cp failed, falling back to base64: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    // Fallback: stream tar via base64 over the execute channel (no container_id needed).
    let b64 = env
        .execute(
            &Action {
                command: format!(
                    "base64 -w0 {container_tar} 2>/dev/null || base64 {container_tar}"
                ),
                tool_call_id: None,
                timeout: None,
            },
            Some("/"),
            Some(300),
        )
        .await
        .map_err(|e| BashcrabError::Environment(format!("base64 failed: {e}")))?;
    if b64.returncode != 0 {
        return Err(BashcrabError::Environment(format!(
            "base64 failed: {}",
            b64.output
        )));
    }
    use std::io::Write;
    let mut child = std::process::Command::new("base64")
        .arg("--decode")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .or_else(|_| {
            std::process::Command::new("base64")
                .arg("-d")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
        })
        .map_err(|e| BashcrabError::Environment(format!("host base64: {e}")))?;
    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(b64.output.trim().as_bytes())?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| BashcrabError::Environment(format!("base64 decode: {e}")))?;
    if !output.status.success() {
        return Err(BashcrabError::Environment(format!(
            "base64 decode failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    std::fs::write(dest, output.stdout)?;
    Ok(())
}

/// Run ProgramBench batch.
pub async fn run_programbench(args: ProgramBenchArgs) -> Result<()> {
    let output = if args.output.as_os_str().is_empty() {
        PathBuf::from(format!(
            "programbench_results_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        ))
    } else {
        args.output.clone()
    };
    std::fs::create_dir_all(&output)?;
    info!("Results will be saved to {}", output.display());
    let _ = crate::utils::add_file_handler(output.join("minisweagent.log"), true);

    let instances_path = resolve_instances_path(args.instances.as_deref())?;
    info!(path = %instances_path.display(), "loading ProgramBench instances");
    // Reuse SWE-bench loader: same JSON/JSONL/parquet/dir shapes; split unused for files.
    let mut instances = load_instances(&instances_path.to_string_lossy(), "train").await?;
    instances = filter_instances(
        &instances,
        &args.filter_spec,
        &args.slice_spec,
        args.shuffle,
    )?;

    if !args.redo_existing {
        let before = instances.len();
        instances.retain(|i| {
            !output
                .join(&i.instance_id)
                .join("submission.tar.gz")
                .exists()
        });
        let skipped = before - instances.len();
        if skipped > 0 {
            info!("Skipping {skipped} existing instances");
        }
    }
    info!("Running on {} instances...", instances.len());

    // Dry-run when no model is configured (extras CLI smoke / CI without keys).
    let has_model = args.model.as_ref().is_some_and(|m| !m.is_empty())
        || std::env::var("MSWEA_MODEL_NAME")
            .ok()
            .is_some_and(|m| !m.is_empty())
        || std::env::var("BASHCRAB_MODEL")
            .ok()
            .is_some_and(|m| !m.is_empty());
    if !has_model {
        println!(
            "programbench: {} instance(s) from {} → {}",
            instances.len(),
            instances_path.display(),
            output.display()
        );
        for inst in &instances {
            println!("  - {}", inst.instance_id);
        }
        println!("dry-run only (pass -m/--model or set MSWEA_MODEL_NAME to execute)");
        return Ok(());
    }

    let config = build_config(&args)?;
    let yaml_report = output.join(format!(
        "exit_statuses_{}.yaml",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    ));
    let progress = Arc::new(BatchProgress::with_yaml_report(
        instances.len(),
        Some(yaml_report),
    ));
    let workers = args.workers.max(1);
    let sem = Arc::new(Semaphore::new(workers));
    let mut handles = Vec::new();
    for instance in instances {
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| BashcrabError::Other(format!("semaphore: {e}")))?;
        let output = output.clone();
        let config = config.clone();
        let progress = progress.clone();
        let id = instance.instance_id.clone();
        handles.push(tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = process_instance(instance, output, config, progress.clone()).await {
                error!("uncaught ProgramBench error for {id}: {e}");
                progress.on_uncaught_exception(&id, "BashcrabError");
            }
        }));
    }
    for h in handles {
        let _ = h.await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Message, MessageExtra};
    use std::collections::HashMap;

    #[test]
    fn strips_raw_output() {
        let mut traj = Trajectory::new(
            vec![Message {
                role: "user".into(),
                content: Some("x".into()),
                extra: MessageExtra {
                    raw_output: Some("huge".into()),
                    other: HashMap::from([(
                        "observations".into(),
                        json!([{ "raw_output": "y", "ok": 1 }]),
                    )]),
                    ..Default::default()
                },
                rest: HashMap::new(),
            }],
            0.0,
            1,
            json!({}),
            json!({}),
            json!({}),
        );
        strip_raw_output_from_trajectory(&mut traj);
        assert!(traj.messages[0].extra.raw_output.is_none());
        let obs = traj.messages[0].extra.other.get("observations").unwrap();
        assert!(obs[0].get("raw_output").is_none());
        assert_eq!(obs[0]["ok"], 1);
    }

    #[test]
    fn image_tag_constant() {
        assert_eq!(IMAGE_TAG, "task_cleanroom_v6");
    }

    #[test]
    fn git_identity_matches_mini() {
        // String parity with mini programbench.py process_instance.
        assert!(GIT_IDENTITY_COMMAND.contains("mini-swe-agent@proton.me"));
        assert!(include_str!("mod.rs").contains(GIT_IDENTITY_COMMAND));
    }

    #[test]
    fn local_git_identity_uses_env_without_running_git_config() {
        let mut section = EnvironmentSection {
            environment_class: Some("local".into()),
            ..Default::default()
        };
        assert!(!configure_git_identity(&mut section));
        for (key, value) in GIT_IDENTITY_ENV {
            assert_eq!(section.env.get(key).map(String::as_str), Some(value));
        }
    }

    #[test]
    fn sandbox_git_identity_keeps_setup_command() {
        let mut section = EnvironmentSection {
            environment_class: Some("docker".into()),
            ..Default::default()
        };
        assert!(configure_git_identity(&mut section));
        assert!(section.env.is_empty());
    }
}
