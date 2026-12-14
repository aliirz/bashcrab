//! SWE-bench batch / single orchestration.

use crate::agent::{AgentConfig, DefaultAgent, PlainUi};
use crate::config::AppConfig;
use crate::env::{get_environment, Environment};
use crate::error::{BashcrabError, Result};
use crate::model::Model;
use crate::swebench::dataset::{filter_instances, load_instances, SwebenchInstance};
use crate::swebench::progress::BatchProgress;
use minijinja::Environment as JinjaEnv;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, Semaphore};
use tracing::{error, info};

/// Arguments for [`run_swebench_batch`].
#[derive(Debug, Clone)]
pub struct SwebenchBatchArgs {
    pub subset: String,
    pub split: String,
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

impl Default for SwebenchBatchArgs {
    fn default() -> Self {
        Self {
            subset: "lite".into(),
            split: "dev".into(),
            slice_spec: String::new(),
            filter_spec: String::new(),
            shuffle: false,
            output: PathBuf::from("."),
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

/// Arguments for [`run_swebench_single`].
#[derive(Debug, Clone)]
pub struct SwebenchSingleArgs {
    pub subset: String,
    pub split: String,
    pub instance: String,
    pub model: Option<String>,
    pub model_class: Option<String>,
    pub agent_class: Option<String>,
    pub base_url: Option<String>,
    pub yolo: bool,
    pub cost_limit: Option<f64>,
    pub config_paths: Vec<PathBuf>,
    pub environment_class: Option<String>,
    pub exit_immediately: bool,
    pub output: Option<PathBuf>,
}

/// Docker image name for a SWE-bench instance (mini-compatible).
pub fn get_swebench_docker_image_name(instance: &SwebenchInstance) -> String {
    if let Some(img) = instance
        .image_name
        .as_ref()
        .or(instance.docker_image.as_ref())
    {
        return img.clone();
    }
    if let Some(Value::String(img)) = instance
        .extra
        .get("image_name")
        .or_else(|| instance.extra.get("docker_image"))
    {
        return img.clone();
    }
    let id_docker_compatible = instance.instance_id.replace("__", "_1776_");
    format!("docker.io/swebench/sweb.eval.x86_64.{id_docker_compatible}:latest")
        .to_ascii_lowercase()
}

/// Build an environment for one SWE-bench instance from app config.
pub async fn get_sb_environment(
    config: &AppConfig,
    instance: &SwebenchInstance,
) -> Result<Arc<dyn Environment>> {
    let mut section = config.environment.clone();
    let class = section
        .environment_class
        .clone()
        .unwrap_or_else(|| "docker".into());
    section.environment_class = Some(class.clone());

    let image_name = get_swebench_docker_image_name(instance);
    let class_l = class.to_ascii_lowercase();
    if matches!(
        class_l.as_str(),
        "docker" | "swerex_modal" | "swerex_docker" | "remote"
    ) {
        section.image = Some(image_name);
    } else if matches!(class_l.as_str(), "singularity" | "contree") {
        section.image = Some(format!("docker://{image_name}"));
    }

    let env = get_environment(&section).await?;

    if let Some(startup) = &config.run.env_startup_command {
        let rendered = render_startup(startup, instance)?;
        let out = env
            .execute(
                &crate::model::Action {
                    command: rendered,
                    tool_call_id: None,
                    timeout: None,
                },
                None,
                None,
            )
            .await
            .map_err(|e| BashcrabError::Environment(format!("startup command interrupt: {e}")))?;
        if out.returncode != 0 {
            return Err(BashcrabError::Environment(format!(
                "Error executing startup command: returncode={} output={}",
                out.returncode, out.output
            )));
        }
    }
    Ok(env)
}

fn render_startup(template: &str, instance: &SwebenchInstance) -> Result<String> {
    let mut env = JinjaEnv::new();
    env.add_template("startup", template)?;
    let tmpl = env.get_template("startup")?;
    let ctx = Value::Object(instance.as_template_map().into_iter().collect());
    Ok(tmpl.render(ctx)?)
}

/// Update `preds.json` with one instance result (mini format).
pub fn update_preds_file(
    output_path: &Path,
    instance_id: &str,
    model_name: &str,
    result: &str,
    lock: &Mutex<()>,
) -> Result<()> {
    // Sync lock used via blocking_lock from async callers.
    let _guard = lock.blocking_lock();
    let mut output_data: HashMap<String, Value> = if output_path.exists() {
        serde_json::from_str(&std::fs::read_to_string(output_path)?)?
    } else {
        HashMap::new()
    };
    output_data.insert(
        instance_id.to_string(),
        json!({
            "model_name_or_path": model_name,
            "instance_id": instance_id,
            "model_patch": result,
        }),
    );
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output_path, serde_json::to_string_pretty(&output_data)?)?;
    Ok(())
}

/// Remove an instance from `preds.json`.
pub fn remove_from_preds_file(
    output_path: &Path,
    instance_id: &str,
    lock: &Mutex<()>,
) -> Result<()> {
    if !output_path.exists() {
        return Ok(());
    }
    let _guard = lock.blocking_lock();
    let mut output_data: HashMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(output_path)?)?;
    if output_data.remove(instance_id).is_some() {
        std::fs::write(output_path, serde_json::to_string_pretty(&output_data)?)?;
    }
    Ok(())
}

async fn update_preds_file_async(
    output_path: &Path,
    instance_id: &str,
    model_name: &str,
    result: &str,
    lock: &Mutex<()>,
) -> Result<()> {
    let _guard = lock.lock().await;
    let mut output_data: HashMap<String, Value> = if output_path.exists() {
        serde_json::from_str(&std::fs::read_to_string(output_path)?)?
    } else {
        HashMap::new()
    };
    output_data.insert(
        instance_id.to_string(),
        json!({
            "model_name_or_path": model_name,
            "instance_id": instance_id,
            "model_patch": result,
        }),
    );
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output_path, serde_json::to_string_pretty(&output_data)?)?;
    Ok(())
}

async fn remove_from_preds_file_async(
    output_path: &Path,
    instance_id: &str,
    lock: &Mutex<()>,
) -> Result<()> {
    if !output_path.exists() {
        return Ok(());
    }
    let _guard = lock.lock().await;
    let mut output_data: HashMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(output_path)?)?;
    if output_data.remove(instance_id).is_some() {
        std::fs::write(output_path, serde_json::to_string_pretty(&output_data)?)?;
    }
    Ok(())
}

fn builtin_swebench_config() -> AppConfig {
    // D131: mini defaults `-c` to builtin `benchmarks/swebench.yaml`.
    AppConfig::from_yaml_str(include_str!("../../config/benchmarks/swebench.yaml"))
        .unwrap_or_else(|_| AppConfig::builtin_default())
}

fn build_config(args_paths: &[PathBuf], args: &SwebenchBatchArgs) -> Result<AppConfig> {
    let mut config = if args_paths.is_empty() {
        builtin_swebench_config()
    } else {
        AppConfig::load_layered(args_paths)?
    };
    if let Some(m) = &args.model {
        config.model.model_name = Some(m.clone());
    }
    if let Some(mc) = &args.model_class {
        config.model.model_class = Some(mc.clone());
    }
    if let Some(u) = &args.base_url {
        config.model.base_url = Some(u.clone());
    }
    if let Some(c) = &args.environment_class {
        config.environment.environment_class = Some(c.clone());
        if c.eq_ignore_ascii_case("local") {
            // Builtin swebench.yaml targets docker `/testbed`; host-local mocks
            // need the process cwd and a host shell.
            config.environment.cwd = Some(String::new());
            config.environment.interpreter = None;
        }
    }
    // Batch runs are non-interactive.
    config.agent.mode = "yolo".into();
    config.agent.confirm_exit = false;
    // Custom base_url (mock/CI) should not require a real OpenRouter key.
    if args.base_url.is_some() && config.model.api_key.is_none() {
        config.model.api_key =
            Some(std::env::var("OPENROUTER_API_KEY").unwrap_or_else(|_| "test-key".into()));
    }
    // Batch / mock runs: prefer ignore_errors so free/mock cost=0 responses don't abort.
    // (base_url / unset only — leave explicit `default` alone so cost enforcement stays on.)
    if args.base_url.is_some() || config.model.cost_tracking.is_none() {
        config.model.cost_tracking = Some("ignore_errors".into());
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
        } else if let Ok(m) = std::env::var("MSWEA_MODEL") {
            opts.model_name = Some(m);
        }
    }
    crate::model::build_model(opts)
}

fn model_name_of(model: &dyn Model) -> String {
    model
        .get_template_vars()
        .get("model_name")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string()
}

async fn process_instance(
    instance: SwebenchInstance,
    output_dir: PathBuf,
    config: AppConfig,
    progress: Arc<BatchProgress>,
    preds_lock: Arc<Mutex<()>>,
) -> Result<()> {
    let instance_id = instance.instance_id.clone();
    let instance_dir = output_dir.join(&instance_id);
    let preds_path = output_dir.join("preds.json");
    let traj_path = instance_dir.join(format!("{instance_id}.traj.json"));

    remove_from_preds_file_async(&preds_path, &instance_id, &preds_lock).await?;
    let _ = std::fs::remove_file(&traj_path);

    let model = build_model(&config)?;
    let model_name = model_name_of(model.as_ref());
    let task = instance.problem_statement.clone();

    progress.on_instance_start(&instance_id);
    progress.update_instance_status(&instance_id, "Pulling/starting environment");

    let mut extra_info = json!({});
    let mut agent_opt: Option<DefaultAgent> = None;
    let (exit_status, result) = match get_sb_environment(&config, &instance).await {
        Ok(env) => {
            let mut agent_cfg = AgentConfig::from(&config.agent);
            agent_cfg.output_path = Some(traj_path.clone());
            let mut agent = DefaultAgent::new(
                model.clone(),
                env,
                agent_cfg,
                Box::new(crate::swebench::progress::ProgressUi {
                    progress: progress.clone(),
                    instance_id: instance_id.clone(),
                }),
            );
            progress.update_instance_status(&instance_id, "Running");
            let outcome = match agent.run(&task).await {
                Ok(info) => (
                    info.get("exit_status")
                        .cloned()
                        .unwrap_or_else(|| "Unknown".into()),
                    info.get("submission").cloned().unwrap_or_default(),
                ),
                Err(e) => {
                    error!("Error processing instance {instance_id}: {e}");
                    extra_info = json!({
                        "exception_str": e.to_string(),
                    });
                    ("BashcrabError".into(), String::new())
                }
            };
            agent_opt = Some(agent);
            outcome
        }
        Err(e) => {
            error!("Error starting environment for {instance_id}: {e}");
            extra_info = json!({
                "exception_str": e.to_string(),
            });
            ("EnvironmentError".into(), String::new())
        }
    };

    if let Some(agent) = agent_opt.as_ref() {
        let mut traj = agent.trajectory();
        traj.info.exit_status = exit_status.clone();
        traj.info.submission = result.clone();
        traj.instance_id = Some(instance_id.clone());
        if let Some(parent) = traj_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut value = serde_json::to_value(&traj)?;
        if let Some(obj) = value.as_object_mut() {
            obj.insert("instance_id".into(), Value::String(instance_id.clone()));
            if let Some(info) = obj.get_mut("info").and_then(|i| i.as_object_mut()) {
                info.insert("exit_status".into(), Value::String(exit_status.clone()));
                info.insert("submission".into(), Value::String(result.clone()));
                if let Some(ex) = extra_info.get("exception_str") {
                    info.insert("exception_str".into(), ex.clone());
                }
            }
        }
        std::fs::write(&traj_path, serde_json::to_string_pretty(&value)?)?;
        info!("Saved trajectory to '{}'", traj_path.display());
    }

    update_preds_file_async(&preds_path, &instance_id, &model_name, &result, &preds_lock).await?;
    progress.on_instance_end(&instance_id, &exit_status);
    Ok(())
}

/// Run the SWE-bench batch harness.
pub async fn run_swebench_batch(args: SwebenchBatchArgs) -> Result<()> {
    let output = if args.output.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        args.output.clone()
    };
    std::fs::create_dir_all(&output)?;
    info!("Results will be saved to {}", output.display());
    // D147: mini `add_file_handler(output_path / "minisweagent.log")`
    let _ = crate::utils::add_file_handler(output.join("minisweagent.log"), true);

    let mut instances = load_instances(&args.subset, &args.split).await?;
    instances = filter_instances(
        &instances,
        &args.filter_spec,
        &args.slice_spec,
        args.shuffle,
    )?;

    let preds_path = output.join("preds.json");
    if !args.redo_existing && preds_path.exists() {
        let existing: HashMap<String, Value> =
            serde_json::from_str(&std::fs::read_to_string(&preds_path)?)?;
        let keys: std::collections::HashSet<_> = existing.keys().cloned().collect();
        info!("Skipping {} existing instances", keys.len());
        instances.retain(|i| !keys.contains(&i.instance_id));
    }
    info!("Running on {} instances...", instances.len());

    let config = build_config(&args.config_paths, &args)?;
    let yaml_report = output.join(format!(
        "exit_statuses_{}.yaml",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    ));
    let progress = Arc::new(BatchProgress::with_yaml_report(
        instances.len(),
        Some(yaml_report),
    ));
    let preds_lock = Arc::new(Mutex::new(()));
    let workers = args.workers.max(1);
    let sem = Arc::new(Semaphore::new(workers));
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_flag = cancel.clone();
    tokio::spawn(async move {
        // D150: first Ctrl-C cancels pending jobs (second exits process via default).
        let _ = tokio::signal::ctrl_c().await;
        info!("Cancelling all pending jobs. Press ^C again to exit immediately.");
        crate::utils::log::write_to_file_handlers(
            "INFO",
            "Cancelling all pending jobs. Press ^C again to exit immediately.",
        );
        cancel_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    let mut handles = Vec::new();
    for instance in instances {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            info!(
                "Skipping remaining instance {} (cancelled)",
                instance.instance_id
            );
            continue;
        }
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| BashcrabError::Other(format!("semaphore closed: {e}")))?;
        let output = output.clone();
        let config = config.clone();
        let progress = progress.clone();
        let preds_lock = preds_lock.clone();
        let cancel = cancel.clone();
        let id = instance.instance_id.clone();
        handles.push(tokio::spawn(async move {
            let _permit = permit;
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            if let Err(e) =
                process_instance(instance, output, config, progress.clone(), preds_lock).await
            {
                error!("uncaught error for {id}: {e}");
                progress.on_uncaught_exception(&id, "BashcrabError");
            }
        }));
    }

    for h in handles {
        let _ = h.await;
    }
    Ok(())
}

/// Run a single SWE-bench instance (interactive-capable, but yolo by default for CI).
pub async fn run_swebench_single(args: SwebenchSingleArgs) -> Result<HashMap<String, String>> {
    let instances = load_instances(&args.subset, &args.split).await?;
    let mut by_id: HashMap<String, SwebenchInstance> = instances
        .into_iter()
        .map(|i| (i.instance_id.clone(), i))
        .collect();

    let instance_id = if args.instance.chars().all(|c| c.is_ascii_digit()) {
        let idx: usize = args
            .instance
            .parse()
            .map_err(|e| BashcrabError::Config(format!("invalid instance index: {e}")))?;
        let mut keys: Vec<_> = by_id.keys().cloned().collect();
        keys.sort();
        keys.get(idx)
            .cloned()
            .ok_or_else(|| BashcrabError::Config(format!("instance index {idx} out of range")))?
    } else {
        args.instance.clone()
    };

    let instance = by_id
        .remove(&instance_id)
        .ok_or_else(|| BashcrabError::Config(format!("unknown instance id `{instance_id}`")))?;

    let batchish = SwebenchBatchArgs {
        subset: args.subset.clone(),
        split: args.split.clone(),
        model: args.model.clone(),
        model_class: args.model_class.clone(),
        base_url: args.base_url.clone(),
        config_paths: args.config_paths.clone(),
        environment_class: args.environment_class.clone(),
        ..Default::default()
    };
    let mut config = build_config(&batchish.config_paths, &batchish)?;
    if args.yolo {
        config.agent.mode = "yolo".into();
    }
    if let Some(c) = args.cost_limit {
        config.agent.cost_limit = c;
    }
    if args.exit_immediately {
        config.agent.confirm_exit = false;
    }
    if let Some(o) = &args.output {
        config.agent.output_path = Some(o.clone());
    } else {
        let dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("bashcrab");
        let _ = std::fs::create_dir_all(&dir);
        config.agent.output_path = Some(dir.join("last_swebench_single_run.traj.json"));
    }
    if let Some(ac) = &args.agent_class {
        info!(
            agent_class = %ac,
            "swebench-single --agent-class noted (yolo DefaultAgent until agent registry lands)"
        );
    }
    if args.base_url.is_some() && config.model.api_key.is_none() {
        config.model.api_key =
            Some(std::env::var("OPENROUTER_API_KEY").unwrap_or_else(|_| "test-key".into()));
    }

    let model = build_model(&config)?;
    let env = get_sb_environment(&config, &instance).await?;
    let agent_cfg = AgentConfig::from(&config.agent);
    let mut agent = DefaultAgent::new(model, env, agent_cfg, Box::new(PlainUi::yolo()));
    let result = agent.run(&instance.problem_statement).await?;

    if let Some(path) = &config.agent.output_path {
        let mut traj = agent.trajectory();
        traj.instance_id = Some(instance.instance_id.clone());
        traj.save(path)?;
        info!("Saved trajectory to '{}'", path.display());
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_name_from_instance_id() {
        let inst = SwebenchInstance {
            instance_id: "swe-agent__test-repo__1".into(),
            problem_statement: "x".into(),
            image_name: None,
            docker_image: None,
            extra: HashMap::new(),
        };
        assert_eq!(
            get_swebench_docker_image_name(&inst),
            "docker.io/swebench/sweb.eval.x86_64.swe-agent_1776_test-repo_1776_1:latest"
        );
    }

    #[test]
    fn image_name_prefers_explicit() {
        let inst = SwebenchInstance {
            instance_id: "a__b".into(),
            problem_statement: "x".into(),
            image_name: Some("custom/image:tag".into()),
            docker_image: None,
            extra: HashMap::new(),
        };
        assert_eq!(get_swebench_docker_image_name(&inst), "custom/image:tag");
    }

    #[test]
    fn preds_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preds.json");
        let lock = Mutex::new(());
        update_preds_file(&path, "id1", "model-a", "patch", &lock).unwrap();
        update_preds_file(&path, "id2", "model-a", "p2", &lock).unwrap();
        remove_from_preds_file(&path, "id1", &lock).unwrap();
        let data: HashMap<String, Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(!data.contains_key("id1"));
        assert_eq!(data["id2"]["model_patch"].as_str().unwrap(), "p2");
        assert_eq!(
            data["id2"]["model_name_or_path"].as_str().unwrap(),
            "model-a"
        );
        assert_eq!(data["id2"]["instance_id"].as_str().unwrap(), "id2");
    }
}
