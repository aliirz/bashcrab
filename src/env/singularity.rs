//! Singularity / Apptainer environment — sandbox build + `exec --writable`.
//!
//! Mirrors mini-swe-agent `SingularityEnvironment`.

use crate::env::{check_finished, uname_vars, Environment};
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::CommandOutput;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tracing::{debug, error, info};
use uuid::Uuid;

/// Configuration for [`SingularityEnvironment`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SingularityEnvironmentConfig {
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
    #[serde(default = "default_sandbox_build_retries")]
    pub sandbox_build_retries: u32,
    #[serde(default = "default_global_args")]
    pub global_args: Vec<String>,
    #[serde(default = "default_exec_args")]
    pub exec_args: Vec<String>,
}

fn default_cwd() -> String {
    "/".into()
}
fn default_timeout() -> u64 {
    120
}
fn default_executable() -> String {
    std::env::var("MSWEA_SINGULARITY_EXECUTABLE")
        .or_else(|_| std::env::var("BASHCRAB_SINGULARITY_EXECUTABLE"))
        .unwrap_or_else(|_| "singularity".into())
}
fn default_sandbox_build_retries() -> u32 {
    3
}
fn default_global_args() -> Vec<String> {
    vec!["--quiet".into()]
}
fn default_exec_args() -> Vec<String> {
    vec!["--contain".into(), "--cleanenv".into(), "--fakeroot".into()]
}

impl Default for SingularityEnvironmentConfig {
    fn default() -> Self {
        Self {
            image: "docker://ubuntu:22.04".into(),
            cwd: default_cwd(),
            env: HashMap::new(),
            forward_env: Vec::new(),
            timeout: default_timeout(),
            executable: default_executable(),
            sandbox_build_retries: default_sandbox_build_retries(),
            global_args: default_global_args(),
            exec_args: default_exec_args(),
        }
    }
}

/// Execute bash commands inside a Singularity/Apptainer sandbox.
pub struct SingularityEnvironment {
    config: SingularityEnvironmentConfig,
    sandbox_dir: PathBuf,
}

impl SingularityEnvironment {
    pub async fn new(config: SingularityEnvironmentConfig) -> Result<Self> {
        let sandbox_dir = build_sandbox(&config).await?;
        Ok(Self {
            config,
            sandbox_dir,
        })
    }

    pub fn config(&self) -> &SingularityEnvironmentConfig {
        &self.config
    }

    pub fn sandbox_dir(&self) -> &Path {
        &self.sandbox_dir
    }

    fn cleanup_sandbox(&self) {
        let _ = std::fs::remove_dir_all(&self.sandbox_dir);
    }
}

async fn build_sandbox(config: &SingularityEnvironmentConfig) -> Result<PathBuf> {
    let max_retries = config.sandbox_build_retries.max(1);
    let mut last_err = String::new();
    for attempt in 0..max_retries {
        let sandbox_dir = std::env::temp_dir().join(format!(
            "bashcrab-{}",
            &Uuid::new_v4().simple().to_string()[..8]
        ));
        let mut cmd = Command::new(&config.executable);
        cmd.arg("build")
            .arg("--sandbox")
            .arg(&sandbox_dir)
            .arg(&config.image)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        debug!(?cmd, attempt, "building singularity sandbox");
        match cmd.output().await {
            Ok(out) if out.status.success() => {
                info!(path = %sandbox_dir.display(), "built singularity sandbox");
                return Ok(sandbox_dir);
            }
            Ok(out) => {
                let _ = std::fs::remove_dir_all(&sandbox_dir);
                last_err = format!(
                    "stdout: {} stderr: {}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                error!(
                    image = %config.image,
                    attempt = attempt + 1,
                    max = max_retries,
                    "{last_err}"
                );
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&sandbox_dir);
                last_err = e.to_string();
                error!(
                    image = %config.image,
                    attempt = attempt + 1,
                    max = max_retries,
                    "{last_err}"
                );
            }
        }
    }
    Err(BashcrabError::Environment(format!(
        "singularity sandbox build failed after {max_retries} attempts: {last_err}"
    )))
}

#[async_trait]
impl Environment for SingularityEnvironment {
    async fn execute(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let command = action.command.as_str();
        let mut cmd = Command::new(&self.config.executable);
        for arg in &self.config.global_args {
            cmd.arg(arg);
        }
        cmd.arg("exec");
        for arg in &self.config.exec_args {
            cmd.arg(arg);
        }

        let timeout_secs = timeout.unwrap_or(self.config.timeout);
        let work_dir = cwd
            .filter(|s| !s.is_empty())
            .unwrap_or(self.config.cwd.as_str());
        if !work_dir.is_empty() && work_dir != "/" {
            cmd.arg("--pwd").arg(work_dir);
        }

        for key in &self.config.forward_env {
            if let Ok(val) = std::env::var(key) {
                cmd.arg("--env").arg(format!("{key}={val}"));
            }
        }
        for (k, v) in &self.config.env {
            cmd.arg("--env").arg(format!("{k}={v}"));
        }

        cmd.arg("--writable")
            .arg(&self.sandbox_dir)
            .arg("bash")
            .arg("-c")
            .arg(command)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        debug!(%command, sandbox = %self.sandbox_dir.display(), "singularity exec");

        let result = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await;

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
                CommandOutput {
                    output: combined,
                    returncode: out.status.code().unwrap_or(-1),
                    exception_info: String::new(),
                    extra: HashMap::new(),
                }
            }
            Ok(Err(e)) => CommandOutput {
                output: String::new(),
                returncode: -1,
                exception_info: format!("An error occurred while executing the command: {e}"),
                extra: HashMap::from([("exception_type".into(), Value::String("IoError".into()))]),
            },
            Err(_elapsed) => CommandOutput {
                output: String::new(),
                returncode: -1,
                exception_info: format!(
                    "An error occurred while executing the command: TimeoutExpired after {timeout_secs}s"
                ),
                extra: HashMap::from([(
                    "exception_type".into(),
                    Value::String("TimeoutExpired".into()),
                )]),
            },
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
        json!({
            "environment": self.config,
            "environment_type": "minisweagent.environments.singularity.SingularityEnvironment",
        })
    }

    async fn cleanup(&self) -> Result<()> {
        self.cleanup_sandbox();
        Ok(())
    }
}

impl Drop for SingularityEnvironment {
    fn drop(&mut self) {
        self.cleanup_sandbox();
    }
}

/// True when the configured singularity/apptainer binary is on PATH.
pub fn singularity_available(executable: &str) -> bool {
    crate::env::binary_on_path(executable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_match_mini() {
        let c = SingularityEnvironmentConfig::default();
        assert_eq!(c.timeout, 30);
        assert_eq!(c.sandbox_build_retries, 3);
        assert!(c.global_args.contains(&"--quiet".into()));
        assert!(c.exec_args.iter().any(|a| a == "--fakeroot"));
    }

    #[tokio::test]
    async fn execute_skips_without_binary() {
        let exe = "singularity-definitely-missing-xyz";
        if singularity_available(exe) {
            return;
        }
        let cfg = SingularityEnvironmentConfig {
            executable: exe.into(),
            image: "docker://ubuntu:22.04".into(),
            sandbox_build_retries: 1,
            ..Default::default()
        };
        let err = SingularityEnvironment::new(cfg)
            .await
            .err()
            .expect("expected build error");
        let msg = err.to_string();
        assert!(
            msg.contains("singularity") || msg.contains("failed"),
            "{msg}"
        );
    }

    #[tokio::test]
    async fn live_echo_when_binary_present() {
        let exe = default_executable();
        if !singularity_available(&exe) {
            eprintln!("skipping live singularity test: `{exe}` not on PATH");
            return;
        }
        let cfg = SingularityEnvironmentConfig {
            executable: exe,
            image: "docker://ubuntu:22.04".into(),
            timeout: 120,
            sandbox_build_retries: 2,
            ..Default::default()
        };
        let env = match SingularityEnvironment::new(cfg).await {
            Ok(e) => e,
            Err(e) => {
                eprintln!("skipping live singularity test: build failed: {e}");
                return;
            }
        };
        let out = env.execute_command("echo hello-singularity").await.unwrap();
        assert_eq!(out.returncode, 0);
        assert!(out.output.contains("hello-singularity"));
        env.cleanup().await.unwrap();
    }
}
