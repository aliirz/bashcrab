//! Execution environments: independent subprocesses (or docker/singularity/bwrap/remote) per step.

mod bubblewrap;
mod contree;
mod docker;
mod local;
mod remote;
mod singularity;

pub use bubblewrap::{bubblewrap_available, BubblewrapEnvironment, BubblewrapEnvironmentConfig};
pub use contree::{ContreeConfig, ContreeEnvironment, ContreeEnvironmentConfig, DEFAULT_BASE_URL};
pub use docker::{DockerEnvironment, DockerEnvironmentConfig};
pub use local::{LocalEnvironment, LocalEnvironmentConfig};
pub use remote::{RemoteEnvironment, RemoteEnvironmentConfig};
pub use singularity::{
    singularity_available, SingularityEnvironment, SingularityEnvironmentConfig,
};

use crate::config::EnvironmentSection;
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::{Action, CommandOutput};
use async_trait::async_trait;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// Abstraction over where bash commands run.
#[async_trait]
pub trait Environment: Send + Sync {
    /// Execute one action (mini: `execute(action, cwd="", *, timeout=None)`).
    ///
    /// `cwd` / `timeout` override the environment defaults when `Some`.
    async fn execute(
        &self,
        action: &Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError>;

    /// Convenience: execute a bare command string with default cwd/timeout.
    async fn execute_command(
        &self,
        command: &str,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        self.execute(
            &Action {
                command: command.to_string(),
                tool_call_id: None,
            },
            None,
            None,
        )
        .await
    }

    /// Template variables (cwd, uname fields, env, …).
    fn get_template_vars(&self) -> HashMap<String, Value>;

    /// Serialize environment config for trajectory `info.config`.
    fn serialize_info(&self) -> Value;

    /// Optional cleanup (e.g. stop docker container).
    async fn cleanup(&self) -> Result<()> {
        Ok(())
    }
}

/// Known environment class aliases (mini-compatible).
pub fn environment_aliases() -> &'static [(&'static str, &'static str)] {
    &[
        ("local", "minisweagent.environments.local.LocalEnvironment"),
        (
            "docker",
            "minisweagent.environments.docker.DockerEnvironment",
        ),
        (
            "singularity",
            "minisweagent.environments.singularity.SingularityEnvironment",
        ),
        (
            "bubblewrap",
            "minisweagent.environments.extra.bubblewrap.BubblewrapEnvironment",
        ),
        (
            "bwrap",
            "minisweagent.environments.extra.bubblewrap.BubblewrapEnvironment",
        ),
        (
            "remote",
            "minisweagent.environments.extra.swerex_docker.SwerexDockerEnvironment",
        ),
        // Closest Rust equivalents to mini's SWE-ReX wrappers:
        (
            "swerex_docker",
            "minisweagent.environments.extra.swerex_docker.SwerexDockerEnvironment",
        ),
        (
            "swerex_modal",
            "minisweagent.environments.extra.swerex_docker.SwerexDockerEnvironment",
        ),
        (
            "contree",
            "minisweagent.environments.extra.contree.ContreeEnvironment",
        ),
    ]
}

fn normalize_env_class(spec: &str) -> String {
    let leaf = spec.rsplit([':', '.']).next().unwrap_or(spec).trim();
    let leaf = leaf
        .strip_suffix("Environment")
        .or_else(|| leaf.strip_suffix("environment"))
        .unwrap_or(leaf);
    let lower = leaf.to_ascii_lowercase();
    match lower.as_str() {
        "local" => "local".into(),
        "docker" => "docker".into(),
        "singularity" => "singularity".into(),
        "bubblewrap" | "bwrap" => "bubblewrap".into(),
        "remote" | "swerex_docker" | "swerex_modal" | "swerexdocker" | "swerexmodal" => {
            "remote".into()
        }
        "contree" => "contree".into(),
        other => other.to_string(),
    }
}

/// Construct an [`Environment`] from a config section (mini `get_environment`).
pub async fn get_environment(section: &EnvironmentSection) -> Result<Arc<dyn Environment>> {
    let class = normalize_env_class(section.environment_class.as_deref().unwrap_or("local"));

    match class.as_str() {
        "local" => {
            let defaults = LocalEnvironmentConfig::default();
            let interpreter = section
                .interpreter
                .as_ref()
                .and_then(|v| v.first().cloned())
                .unwrap_or(defaults.interpreter);
            let lc = LocalEnvironmentConfig {
                cwd: section.cwd.clone().unwrap_or_default(),
                env: section.env.clone(),
                timeout: section.timeout.unwrap_or(defaults.timeout),
                interpreter,
            };
            Ok(Arc::new(LocalEnvironment::new(lc)))
        }
        "docker" => {
            let defaults = DockerEnvironmentConfig::default();
            let dc = DockerEnvironmentConfig {
                image: section.image.clone().unwrap_or(defaults.image),
                cwd: section.cwd.clone().unwrap_or(defaults.cwd),
                env: section.env.clone(),
                forward_env: section.forward_env.clone(),
                timeout: section.timeout.unwrap_or(defaults.timeout),
                executable: section.executable.clone().unwrap_or(defaults.executable),
                run_args: section
                    .run_args
                    .clone()
                    .or_else(|| {
                        section
                            .extra
                            .get("run_args")
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                    })
                    .unwrap_or(defaults.run_args),
                container_timeout: section
                    .container_timeout
                    .clone()
                    .or_else(|| {
                        section
                            .extra
                            .get("container_timeout")
                            .and_then(|v| v.as_str().map(str::to_string))
                    })
                    .unwrap_or(defaults.container_timeout),
                pull_timeout: section
                    .pull_timeout
                    .or_else(|| section.extra.get("pull_timeout").and_then(|v| v.as_u64()))
                    .unwrap_or(defaults.pull_timeout),
                interpreter: section
                    .interpreter
                    .clone()
                    .or_else(|| {
                        section
                            .extra
                            .get("interpreter")
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                    })
                    .unwrap_or(defaults.interpreter),
            };
            Ok(Arc::new(DockerEnvironment::new(dc).await?))
        }
        "singularity" => {
            let defaults = SingularityEnvironmentConfig::default();
            let sc = SingularityEnvironmentConfig {
                image: section.image.clone().unwrap_or(defaults.image),
                cwd: section.cwd.clone().unwrap_or(defaults.cwd),
                env: section.env.clone(),
                forward_env: section.forward_env.clone(),
                timeout: section.timeout.unwrap_or(defaults.timeout),
                executable: section.executable.clone().unwrap_or(defaults.executable),
                sandbox_build_retries: section
                    .extra
                    .get("sandbox_build_retries")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32)
                    .unwrap_or(defaults.sandbox_build_retries),
                global_args: section
                    .extra
                    .get("global_args")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or(defaults.global_args),
                exec_args: section
                    .extra
                    .get("exec_args")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or(defaults.exec_args),
            };
            Ok(Arc::new(SingularityEnvironment::new(sc).await?))
        }
        "bubblewrap" => {
            let defaults = BubblewrapEnvironmentConfig::default();
            let bc = BubblewrapEnvironmentConfig {
                cwd: section.cwd.clone().unwrap_or_default(),
                env: section.env.clone(),
                timeout: section.timeout.unwrap_or(defaults.timeout),
                executable: section.executable.clone().unwrap_or(defaults.executable),
                wrapper_args: section
                    .extra
                    .get("wrapper_args")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or(defaults.wrapper_args),
            };
            Ok(Arc::new(BubblewrapEnvironment::new(bc)?))
        }
        "remote" => {
            let defaults = RemoteEnvironmentConfig::default();
            let base_url = section
                .extra
                .get("base_url")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| {
                    section.extra.get("host").and_then(|v| v.as_str()).map(|h| {
                        let port = section
                            .extra
                            .get("port")
                            .and_then(|p| p.as_u64())
                            .map(|p| p as u16)
                            .or(defaults.port);
                        let mut host = h.to_string();
                        if !host.starts_with("http://") && !host.starts_with("https://") {
                            host = format!("http://{host}");
                        }
                        match port {
                            Some(p) => format!("{host}:{p}"),
                            None => host,
                        }
                    })
                });
            let rc = RemoteEnvironmentConfig {
                base_url,
                host: section
                    .extra
                    .get("host")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&defaults.host)
                    .to_string(),
                port: section
                    .extra
                    .get("port")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u16)
                    .or(defaults.port),
                image: section.image.clone(),
                cwd: section.cwd.clone().unwrap_or(defaults.cwd),
                env: section.env.clone(),
                timeout: section.timeout.unwrap_or(defaults.timeout),
                startup_timeout: section
                    .extra
                    .get("startup_timeout")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(defaults.startup_timeout),
                auth_token: section
                    .extra
                    .get("auth_token")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                create_session_on_start: section
                    .extra
                    .get("create_session_on_start")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(defaults.create_session_on_start),
                session: section
                    .extra
                    .get("session")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string(),
            };
            Ok(Arc::new(RemoteEnvironment::new(rc).await?))
        }
        "contree" => {
            let cc = contree::config_from_section(section)?;
            Ok(Arc::new(ContreeEnvironment::new(cc).await?))
        }
        other => {
            let resolved = other.rsplit(['.', ':']).next().unwrap_or(other);
            Err(BashcrabError::Environment(format!(
                "Unknown environment type: {other} (resolved to {resolved}, available: {})",
                environment_aliases()
                    .iter()
                    .map(|(k, _)| *k)
                    .collect::<Vec<_>>()
                    .join(", ")
            )))
        }
    }
}

/// Check whether an executable name resolves on PATH.
pub fn binary_on_path(name: &str) -> bool {
    if name.contains('/') {
        return PathExists(name).check();
    }
    let Ok(path) = std::env::var("PATH") else {
        return false;
    };
    for dir in path.split(':') {
        let candidate = std::path::Path::new(dir).join(name);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

struct PathExists<'a>(&'a str);
impl PathExists<'_> {
    fn check(&self) -> bool {
        std::path::Path::new(self.0).is_file()
    }
}

/// Check for mini's completion sentinel in command output.
///
/// Raises [`AgentFlowError::Submitted`] when the first non-empty line is
/// `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT` and returncode is 0.
pub fn check_finished(output: &CommandOutput) -> std::result::Result<(), AgentFlowError> {
    use crate::COMPLETION_SENTINEL;
    let trimmed = output.output.trim_start();
    let mut lines = trimmed.split_inclusive('\n');
    if let Some(first) = lines.next() {
        if first.trim() == COMPLETION_SENTINEL && output.returncode == 0 {
            let submission: String = lines.collect();
            return Err(AgentFlowError::submitted(crate::model::Message::exit(
                submission.clone(),
                submission,
                "Submitted",
            )));
        }
    }
    Ok(())
}

/// Merge platform uname-like fields into a template-vars map.
pub fn uname_vars() -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("system".into(), Value::String(std::env::consts::OS.into()));
    // Keep mini's field names from platform.uname()._asdict()
    map.insert(
        "node".into(),
        Value::String(hostname().unwrap_or_else(|| "unknown".into())),
    );
    map.insert(
        "release".into(),
        Value::String(
            std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .unwrap_or_else(|_| "unknown".into())
                .trim()
                .to_string(),
        ),
    );
    map.insert(
        "version".into(),
        Value::String(
            std::fs::read_to_string("/proc/version")
                .unwrap_or_else(|_| "unknown".into())
                .trim()
                .to_string(),
        ),
    );
    map.insert(
        "machine".into(),
        Value::String(std::env::consts::ARCH.into()),
    );
    // Darwin alias for mini templates that check `system == "Darwin"`
    if cfg!(target_os = "macos") {
        map.insert("system".into(), Value::String("Darwin".into()));
    } else if cfg!(target_os = "linux") {
        map.insert("system".into(), Value::String("Linux".into()));
    }
    map
}

fn hostname() -> Option<String> {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .or_else(|| std::env::var("HOSTNAME").ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CommandOutput;

    #[test]
    fn detects_completion() {
        let out = CommandOutput {
            output: "COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\nall done\n".into(),
            returncode: 0,
            ..Default::default()
        };
        let err = check_finished(&out).unwrap_err();
        match err {
            AgentFlowError::Submitted { messages } => {
                assert_eq!(messages[0].extra.submission.as_deref(), Some("all done\n"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn ignores_completion_on_nonzero() {
        let out = CommandOutput {
            output: "COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\n".into(),
            returncode: 1,
            ..Default::default()
        };
        assert!(check_finished(&out).is_ok());
    }

    #[test]
    fn leading_whitespace_ok() {
        let out = CommandOutput {
            output: "\n  COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\npatch\n".into(),
            returncode: 0,
            ..Default::default()
        };
        assert!(matches!(
            check_finished(&out),
            Err(AgentFlowError::Submitted { .. })
        ));
    }

    #[test]
    fn aliases_include_remote_standins() {
        let keys: Vec<_> = environment_aliases().iter().map(|(k, _)| *k).collect();
        assert!(keys.contains(&"singularity"));
        assert!(keys.contains(&"bubblewrap"));
        assert!(keys.contains(&"remote"));
        assert!(keys.contains(&"swerex_docker"));
        assert!(keys.contains(&"swerex_modal"));
    }

    #[tokio::test]
    async fn get_environment_local() {
        let section = EnvironmentSection {
            environment_class: Some("local".into()),
            cwd: Some("/tmp".into()),
            timeout: Some(5),
            ..Default::default()
        };
        let env = get_environment(&section).await.unwrap();
        let out = env.execute_command("echo registry-ok").await.unwrap();
        assert!(out.output.contains("registry-ok"));
    }

    #[tokio::test]
    async fn contree_requires_image_and_token() {
        let section = EnvironmentSection {
            environment_class: Some("contree".into()),
            ..Default::default()
        };
        let err = get_environment(&section)
            .await
            .err()
            .expect("contree should fail without image/token");
        let msg = err.to_string();
        assert!(msg.contains("image") || msg.contains("token"), "{msg}");
    }

    #[test]
    fn aliases_include_contree() {
        let keys: Vec<_> = environment_aliases().iter().map(|(k, _)| *k).collect();
        assert!(keys.contains(&"contree"));
    }

    #[test]
    fn docker_yaml_fields_roundtrip_section() {
        // G31: EnvironmentSection carries docker wiring fields from YAML.
        let yaml = r#"
environment_class: docker
cwd: /workspace
timeout: 180
container_timeout: "7h"
pull_timeout: 3600
executable: docker
interpreter: ["bash", "-c"]
run_args: ["--rm", "--network", "none"]
forward_env: ["HOME"]
env:
  PAGER: cat
"#;
        let section: EnvironmentSection = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(section.container_timeout.as_deref(), Some("7h"));
        assert_eq!(section.pull_timeout, Some(3600));
        assert_eq!(section.executable.as_deref(), Some("docker"));
        assert_eq!(
            section.interpreter.as_deref(),
            Some(["bash".to_string(), "-c".to_string()].as_slice())
        );
        assert_eq!(
            section.run_args.as_deref(),
            Some(
                [
                    "--rm".to_string(),
                    "--network".to_string(),
                    "none".to_string()
                ]
                .as_slice()
            )
        );
        assert_eq!(section.forward_env, vec!["HOME".to_string()]);
        assert_eq!(section.env.get("PAGER").map(String::as_str), Some("cat"));
        assert_eq!(section.cwd.as_deref(), Some("/workspace"));
        assert_eq!(section.timeout, Some(180));
    }
}
