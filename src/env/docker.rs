//! Docker environment — `docker exec` into a long-lived container.

use crate::env::{check_finished, uname_vars, Environment};
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::CommandOutput;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::{debug, info};
use uuid::Uuid;

/// Configuration for [`DockerEnvironment`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockerEnvironmentConfig {
    pub image: String,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub forward_env: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    #[serde(default = "default_executable")]
    pub executable: String,
    #[serde(default = "default_run_args")]
    pub run_args: Vec<String>,
    #[serde(default = "default_container_timeout")]
    pub container_timeout: String,
    #[serde(default = "default_pull_timeout")]
    pub pull_timeout: u64,
    #[serde(default = "default_interpreter")]
    pub interpreter: Vec<String>,
}

fn default_cwd() -> String {
    "/".into()
}
fn default_timeout() -> u64 {
    120
}
fn default_executable() -> String {
    std::env::var("MSWEA_DOCKER_EXECUTABLE").unwrap_or_else(|_| "docker".into())
}
fn default_run_args() -> Vec<String> {
    vec!["--rm".into()]
}
fn default_container_timeout() -> String {
    "2h".into()
}
fn default_pull_timeout() -> u64 {
    120
}
fn default_interpreter() -> Vec<String> {
    vec!["bash".into(), "-lc".into()]
}

impl Default for DockerEnvironmentConfig {
    fn default() -> Self {
        Self {
            image: "ubuntu:22.04".into(),
            cwd: default_cwd(),
            env: HashMap::new(),
            forward_env: Vec::new(),
            timeout: default_timeout(),
            executable: default_executable(),
            run_args: default_run_args(),
            container_timeout: default_container_timeout(),
            pull_timeout: default_pull_timeout(),
            interpreter: default_interpreter(),
        }
    }
}

/// Execute bash commands inside a Docker container.
pub struct DockerEnvironment {
    config: DockerEnvironmentConfig,
    container_id: Arc<Mutex<Option<String>>>,
}

impl DockerEnvironment {
    pub async fn new(config: DockerEnvironmentConfig) -> Result<Self> {
        let env = Self {
            config,
            container_id: Arc::new(Mutex::new(None)),
        };
        env.start_container().await?;
        Ok(env)
    }

    pub fn config(&self) -> &DockerEnvironmentConfig {
        &self.config
    }

    /// Running container id (for `docker cp` / ProgramBench submission export).
    pub async fn container_id(&self) -> Option<String> {
        self.container_id.lock().await.clone()
    }

    async fn start_container(&self) -> Result<()> {
        // mini: minisweagent-<8hex> (docs D348) — keep exact prefix for tooling parity.
        let name = format!("minisweagent-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let mut cmd = Command::new(&self.config.executable);
        cmd.arg("run")
            .arg("-d")
            .arg("--name")
            .arg(&name)
            .arg("-w")
            .arg(&self.config.cwd);
        for arg in &self.config.run_args {
            cmd.arg(arg);
        }
        cmd.arg(&self.config.image)
            .arg("sleep")
            .arg(&self.config.container_timeout)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        debug!(?cmd, "starting docker container");
        let output =
            tokio::time::timeout(Duration::from_secs(self.config.pull_timeout), cmd.output())
                .await
                .map_err(|_| BashcrabError::Environment("docker pull/start timed out".into()))?
                .map_err(|e| BashcrabError::Environment(format!("docker run failed: {e}")))?;

        if !output.status.success() {
            return Err(BashcrabError::Environment(format!(
                "docker run failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }

        let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
        info!(%name, %id, "started docker container");
        *self.container_id.lock().await = Some(id);
        Ok(())
    }
}

#[async_trait]
impl Environment for DockerEnvironment {
    async fn execute(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let command = action.command.as_str();
        let id = self.container_id.lock().await.clone().ok_or_else(|| {
            AgentFlowError::user_interruption("Container not started", "EnvironmentError")
        })?;

        let mut cmd = Command::new(&self.config.executable);
        let workdir = cwd
            .filter(|s| !s.is_empty())
            .unwrap_or(self.config.cwd.as_str());
        let timeout_secs = timeout.unwrap_or(self.config.timeout);
        cmd.arg("exec").arg("-w").arg(workdir);

        for key in &self.config.forward_env {
            if let Ok(val) = std::env::var(key) {
                cmd.arg("-e").arg(format!("{key}={val}"));
            }
        }
        for (k, v) in &self.config.env {
            cmd.arg("-e").arg(format!("{k}={v}"));
        }

        // Run the watchdog inside the container, so expiration kills the
        // command group rather than merely disconnecting docker exec.
        // GNU timeout is required in the image (coreutils).
        cmd.arg(&id).args([
            "timeout",
            "--signal=TERM",
            "--kill-after=2s",
            &format!("{timeout_secs}s"),
        ]);
        for part in &self.config.interpreter {
            cmd.arg(part);
        }
        cmd.arg(command)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        debug!(%command, %id, "docker exec");

        let result = tokio::time::timeout(
            Duration::from_secs(timeout_secs.saturating_add(5)),
            cmd.output(),
        )
        .await;

        let output = match result {
            Ok(Ok(out)) => {
                let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
                let err = String::from_utf8_lossy(&out.stderr);
                if !err.is_empty() {
                    if !combined.is_empty() && !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push_str(&err);
                }
                let timed_out = matches!(out.status.code(), Some(124 | 137));
                CommandOutput {
                    output: combined,
                    returncode: if timed_out {
                        -1
                    } else {
                        out.status.code().unwrap_or(-1)
                    },
                    exception_info: if timed_out {
                        format!("TimeoutExpired after {timeout_secs}s")
                    } else {
                        String::new()
                    },
                    extra: if timed_out {
                        HashMap::from([("exception_type".into(), json!("TimeoutExpired"))])
                    } else {
                        HashMap::new()
                    },
                }
            }
            Ok(Err(e)) => CommandOutput {
                output: String::new(),
                returncode: -1,
                exception_info: format!("An error occurred while executing the command: {e}"),
                extra: HashMap::from([("exception_type".into(), Value::String("IoError".into()))]),
            },
            Err(_elapsed) => {
                // Best-effort: kill the docker exec process via kill_on_drop when dropped.
                CommandOutput {
                    output: String::new(),
                    returncode: -1,
                    exception_info: format!(
                        "An error occurred while executing the command: TimeoutExpired after {timeout_secs}s"
                    ),
                    extra: HashMap::from([(
                        "exception_type".into(),
                        Value::String("TimeoutExpired".into()),
                    )]),
                }
            }
        };

        check_finished(&output)?;
        Ok(output)
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut map: HashMap<String, Value> = uname_vars().into_iter().collect();
        if let Ok(Value::Object(obj)) = serde_json::to_value(&self.config) {
            for (k, v) in obj {
                map.insert(k, v);
            }
        }
        map
    }

    fn serialize_info(&self) -> Value {
        let container_id = self.container_id.try_lock().ok().and_then(|g| g.clone());
        json!({
            "environment": self.config,
            "environment_type": "minisweagent.environments.docker.DockerEnvironment",
            "container_id": container_id,
        })
    }

    async fn cleanup(&self) -> Result<()> {
        let id = self.container_id.lock().await.take();
        if let Some(id) = id {
            let exe = self.config.executable.clone();
            // Await teardown so a CLI process exit cannot race the container
            // stop/remove. Do not depend on a `timeout` binary being installed.
            let mut stop = Command::new(&exe);
            stop.args(["stop", &id])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let stopped = matches!(
                tokio::time::timeout(Duration::from_secs(60), stop.status()).await,
                Ok(Ok(status)) if status.success()
            );
            if stopped {
                return Ok(());
            }

            let mut remove = Command::new(&exe);
            remove
                .args(["rm", "-f", &id])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            match tokio::time::timeout(Duration::from_secs(15), remove.status()).await {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(Ok(status)) => Err(BashcrabError::Environment(format!(
                    "docker cleanup `rm -f {id}` exited with {status}"
                ))),
                Ok(Err(error)) => Err(BashcrabError::Environment(format!(
                    "docker cleanup `rm -f {id}` failed: {error}"
                ))),
                Err(_) => Err(BashcrabError::Environment(format!(
                    "docker cleanup `rm -f {id}` timed out after 15s"
                ))),
            }
        } else {
            Ok(())
        }
    }
}

impl Drop for DockerEnvironment {
    fn drop(&mut self) {
        // Best-effort sync cleanup if async cleanup was not called.
        if let Ok(mut guard) = self.container_id.try_lock() {
            if let Some(id) = guard.take() {
                let exe = &self.config.executable;
                // Drop cannot await. Use argv directly, as in async cleanup;
                // neither the executable path nor the container ID is shell text.
                let _ = std::process::Command::new(exe)
                    .args(["rm", "-f", &id])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
    }
}
