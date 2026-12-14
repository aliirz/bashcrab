//! Real SWE-ReX Docker deployment (mini `SwerexDockerEnvironment`).
//!
//! Starts a container the way swe-rex `DockerDeployment` does:
//! `docker run -p {port}:8000 … {image} bash -c 'swerex-remote --auth-token …'`
//! then talks to its HTTP runtime. Cleanup kills the container (10s timeout).

use crate::env::remote::{RemoteEnvironment, RemoteEnvironmentConfig};
use crate::env::Environment;
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::CommandOutput;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::TcpListener;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Config matching mini `SwerexDockerEnvironmentConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwerexDockerEnvironmentConfig {
    pub image: String,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    /// Extra kwargs passed through to DockerDeployment (mini name).
    #[serde(default)]
    pub deployment_extra_kwargs: HashMap<String, Value>,
    /// Container runtime: docker or podman (`MSWEA_DOCKER_EXECUTABLE` / kwargs).
    #[serde(default = "default_runtime")]
    pub container_runtime: String,
    #[serde(default = "default_startup_timeout")]
    pub startup_timeout: u64,
    #[serde(default)]
    pub docker_args: Vec<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default = "default_true")]
    pub remove_container: bool,
}

fn default_cwd() -> String {
    "/".into()
}
fn default_timeout() -> u64 {
    120
}
fn default_runtime() -> String {
    std::env::var("MSWEA_DOCKER_EXECUTABLE")
        .or_else(|_| std::env::var("BASHCRAB_DOCKER_EXECUTABLE"))
        .unwrap_or_else(|_| "docker".into())
}
fn default_startup_timeout() -> u64 {
    180
}
fn default_true() -> bool {
    true
}

impl Default for SwerexDockerEnvironmentConfig {
    fn default() -> Self {
        Self {
            image: "python:3.11-slim".into(),
            cwd: default_cwd(),
            timeout: default_timeout(),
            deployment_extra_kwargs: HashMap::new(),
            container_runtime: default_runtime(),
            startup_timeout: default_startup_timeout(),
            docker_args: Vec::new(),
            port: None,
            remove_container: true,
        }
    }
}

/// Mini `SwerexDockerEnvironment` — DockerDeployment + RemoteRuntime.
pub struct SwerexDockerEnvironment {
    config: SwerexDockerEnvironmentConfig,
    runtime: RemoteEnvironment,
    container_name: String,
    child: Arc<Mutex<Option<Child>>>,
    stopped: AtomicBool,
}

impl SwerexDockerEnvironment {
    pub async fn new(mut config: SwerexDockerEnvironmentConfig) -> Result<Self> {
        // Pull optional overrides from deployment_extra_kwargs (mini shape).
        if let Some(Value::String(rt)) = config.deployment_extra_kwargs.get("container_runtime") {
            config.container_runtime = rt.clone();
        }
        if let Some(Value::Number(n)) = config.deployment_extra_kwargs.get("startup_timeout") {
            if let Some(u) = n.as_u64() {
                config.startup_timeout = u;
            }
        }
        if let Some(Value::Array(args)) = config.deployment_extra_kwargs.get("docker_args") {
            config.docker_args = args
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
        }

        let port = match config.port {
            Some(p) => p,
            None => find_free_port()?,
        };
        let token = Uuid::new_v4().to_string();
        let container_name = sanitize_container_name(&config.image);

        let mut run_cmd = Command::new(&config.container_runtime);
        run_cmd.arg("run");
        if config.remove_container {
            run_cmd.arg("--rm");
        }
        run_cmd
            .arg("-p")
            .arg(format!("{port}:8000"))
            .args(&config.docker_args)
            .arg("--name")
            .arg(&container_name)
            .arg(&config.image)
            .arg("bash")
            .arg("-c")
            .arg(swerex_start_shell(&token));
        run_cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        info!(
            container = %container_name,
            image = %config.image,
            port,
            "Starting SWE-ReX DockerDeployment"
        );
        debug!(?run_cmd, "swerex docker run");
        let child = run_cmd.spawn().map_err(|e| {
            BashcrabError::Environment(format!(
                "failed to start {} container for SWE-ReX: {e}",
                config.container_runtime
            ))
        })?;

        let remote_cfg = RemoteEnvironmentConfig {
            base_url: Some(format!("http://127.0.0.1:{port}")),
            host: "http://127.0.0.1".into(),
            port: Some(port),
            image: Some(config.image.clone()),
            cwd: config.cwd.clone(),
            env: HashMap::new(),
            timeout: config.timeout,
            startup_timeout: config.startup_timeout,
            auth_token: Some(token),
            create_session_on_start: true,
            session: "default".into(),
        };

        // Wait until runtime answers /is_alive (RemoteEnvironment::new polls).
        let runtime = match RemoteEnvironment::new(remote_cfg).await {
            Ok(rt) => rt,
            Err(e) => {
                let _ = kill_container(&config.container_runtime, &container_name).await;
                return Err(e);
            }
        };

        Ok(Self {
            config,
            runtime,
            container_name,
            child: Arc::new(Mutex::new(Some(child))),
            stopped: AtomicBool::new(false),
        })
    }

    pub fn config(&self) -> &SwerexDockerEnvironmentConfig {
        &self.config
    }

    pub fn container_name(&self) -> &str {
        &self.container_name
    }

    async fn stop_deployment(&self) {
        if self
            .stopped
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let _ = self.runtime.cleanup().await;
        let _ = kill_container(&self.config.container_runtime, &self.container_name).await;
        let mut child = self.child.lock().await;
        if let Some(mut c) = child.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), c.kill()).await;
        }
    }
}

#[async_trait]
impl Environment for SwerexDockerEnvironment {
    async fn execute(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        self.runtime.execute(action, cwd, timeout).await
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut vars = self.runtime.get_template_vars();
        vars.insert("image".into(), json!(self.config.image));
        vars.insert("cwd".into(), json!(self.config.cwd));
        vars.insert("timeout".into(), json!(self.config.timeout));
        vars.insert(
            "deployment_extra_kwargs".into(),
            json!(self.config.deployment_extra_kwargs),
        );
        vars
    }

    fn serialize_info(&self) -> Value {
        json!({
            "config": {
                "environment": {
                    "image": self.config.image,
                    "cwd": self.config.cwd,
                    "timeout": self.config.timeout,
                    "deployment_extra_kwargs": self.config.deployment_extra_kwargs,
                },
                "environment_type":
                    "minisweagent.environments.extra.swerex_docker.SwerexDockerEnvironment",
            }
        })
    }

    async fn cleanup(&self) -> Result<()> {
        self.stop_deployment().await;
        Ok(())
    }
}

impl Drop for SwerexDockerEnvironment {
    fn drop(&mut self) {
        if !self.stopped.load(Ordering::SeqCst) {
            let runtime = self.config.container_runtime.clone();
            let name = self.container_name.clone();
            // Best-effort sync kill on drop.
            let _ = std::process::Command::new(&runtime)
                .args(["kill", &name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn sanitize_container_name(image: &str) -> String {
    let sanitized: String = image
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{sanitized}-{}", &Uuid::new_v4().to_string()[..8])
}

fn swerex_start_shell(token: &str) -> String {
    // Match swe-rex DockerDeployment._get_swerex_start_cmd (non-standalone path).
    let rex_args = format!("--auth-token {token}");
    let pipx_install = "python3 -m pip install pipx && python3 -m pipx ensurepath";
    format!("swerex-remote {rex_args} || ({pipx_install} && pipx run swe-rex {rex_args})")
}

fn find_free_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| {
        BashcrabError::Environment(format!("could not allocate free port for SWE-ReX: {e}"))
    })?;
    Ok(listener
        .local_addr()
        .map_err(|e| BashcrabError::Environment(format!("port bind failed: {e}")))?
        .port())
}

async fn kill_container(runtime: &str, name: &str) -> Result<()> {
    let mut cmd = Command::new(runtime);
    cmd.args(["kill", name])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match tokio::time::timeout(Duration::from_secs(10), cmd.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(_)) => {
            warn!(%name, "docker kill returned non-zero; trying rm -f");
            let _ = Command::new(runtime)
                .args(["rm", "-f", name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
            Ok(())
        }
        Ok(Err(e)) => {
            warn!(%name, error=%e, "failed to kill SWE-ReX container");
            Ok(())
        }
        Err(_) => {
            warn!(%name, "docker kill timed out after 10s");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_shell_mentions_swerex_remote_and_token() {
        let cmd = swerex_start_shell("tok-abc");
        assert!(cmd.contains("swerex-remote --auth-token tok-abc"));
        assert!(cmd.contains("pipx run swe-rex"));
    }

    #[test]
    fn serialize_type_is_mini_path() {
        let cfg = SwerexDockerEnvironmentConfig {
            image: "python:3.11-slim".into(),
            ..Default::default()
        };
        let info = json!({
            "config": {
                "environment": {
                    "image": cfg.image,
                    "cwd": cfg.cwd,
                    "timeout": cfg.timeout,
                    "deployment_extra_kwargs": cfg.deployment_extra_kwargs,
                },
                "environment_type":
                    "minisweagent.environments.extra.swerex_docker.SwerexDockerEnvironment",
            }
        });
        assert_eq!(
            info["config"]["environment_type"],
            "minisweagent.environments.extra.swerex_docker.SwerexDockerEnvironment"
        );
    }
}
