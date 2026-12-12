//! Local subprocess environment — each command is an independent `bash -lc`.

use crate::env::{check_finished, uname_vars, Environment};
use crate::error::AgentFlowError;
use crate::model::CommandOutput;
use async_trait::async_trait;
use nix::sys::signal::{killpg, Signal};
use nix::unistd::{setpgid, Pid};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tracing::debug;

/// Configuration for [`LocalEnvironment`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalEnvironmentConfig {
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// Per-command timeout in seconds (mini default: 30).
    #[serde(default = "default_timeout")]
    pub timeout: u64,
}

fn default_timeout() -> u64 {
    30
}

impl Default for LocalEnvironmentConfig {
    fn default() -> Self {
        Self {
            cwd: String::new(),
            env: HashMap::new(),
            timeout: default_timeout(),
        }
    }
}

/// Execute bash commands on the host via independent subprocesses.
pub struct LocalEnvironment {
    config: LocalEnvironmentConfig,
}

impl LocalEnvironment {
    pub fn new(config: LocalEnvironmentConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &LocalEnvironmentConfig {
        &self.config
    }

    fn cwd(&self) -> PathBuf {
        if self.config.cwd.is_empty() {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        } else {
            PathBuf::from(&self.config.cwd)
        }
    }
}

#[async_trait]
impl Environment for LocalEnvironment {
    async fn execute(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let command = action.command.as_str();
        let cwd = if let Some(c) = cwd.filter(|s| !s.is_empty()) {
            PathBuf::from(c)
        } else {
            self.cwd()
        };
        let timeout_secs = timeout.unwrap_or(self.config.timeout);
        debug!(%command, cwd = %cwd.display(), timeout_secs, "local execute");

        let output = match run_with_timeout(command, &cwd, &self.config.env, timeout_secs).await {
            Ok(o) => o,
            Err(e) => CommandOutput {
                output: e.partial_output.clone().unwrap_or_default(),
                returncode: -1,
                exception_info: format!("An error occurred while executing the command: {e}"),
                extra: HashMap::from([("exception_type".into(), Value::String(e.kind.clone()))]),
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
        for (k, v) in std::env::vars() {
            map.entry(k).or_insert_with(|| Value::String(v));
        }
        map
    }

    fn serialize_info(&self) -> Value {
        json!({
            "environment": self.config,
            "environment_type": "bashcrab::env::LocalEnvironment",
        })
    }
}

#[derive(Debug)]
struct ExecError {
    kind: String,
    message: String,
    partial_output: Option<String>,
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}

async fn run_with_timeout(
    command: &str,
    cwd: &std::path::Path,
    extra_env: &HashMap<String, String>,
    timeout_secs: u64,
) -> std::result::Result<CommandOutput, ExecError> {
    let mut cmd = Command::new("bash");
    cmd.arg("-lc")
        .arg(command)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);

    // New process group so we can kill children on timeout (POSIX).
    unsafe {
        cmd.pre_exec(|| {
            setpgid(Pid::from_raw(0), Pid::from_raw(0))?;
            Ok(())
        });
    }

    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    let mut child = cmd.spawn().map_err(|e| ExecError {
        kind: "SpawnError".into(),
        message: e.to_string(),
        partial_output: None,
    })?;

    let pid = child.id();
    let mut stdout = child.stdout.take().expect("stdout piped");
    let mut stderr = child.stderr.take().expect("stderr piped");

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf).await;
        buf
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });

    match tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await {
        Ok(Ok(status)) => {
            let out = stdout_task.await.unwrap_or_default();
            let err = stderr_task.await.unwrap_or_default();
            let mut combined = String::from_utf8_lossy(&out).into_owned();
            let err_s = String::from_utf8_lossy(&err);
            if !err_s.is_empty() {
                if !combined.is_empty() && !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str(&err_s);
            }
            Ok(CommandOutput {
                output: combined,
                returncode: status.code().unwrap_or(-1),
                exception_info: String::new(),
                extra: HashMap::new(),
            })
        }
        Ok(Err(e)) => Err(ExecError {
            kind: "WaitError".into(),
            message: e.to_string(),
            partial_output: None,
        }),
        Err(_elapsed) => {
            if let Some(id) = pid {
                let _ = killpg(Pid::from_raw(id as i32), Signal::SIGKILL);
            }
            let _ = child.start_kill();
            let _ = child.wait().await;
            let out = stdout_task.await.unwrap_or_default();
            let err = stderr_task.await.unwrap_or_default();
            let mut combined = String::from_utf8_lossy(&out).into_owned();
            combined.push_str(&String::from_utf8_lossy(&err));
            Err(ExecError {
                kind: "TimeoutExpired".into(),
                message: format!("Command timed out after {timeout_secs} seconds"),
                partial_output: Some(combined),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn echoes_hello() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig {
            timeout: 10,
            ..Default::default()
        });
        let out = env.execute_command("echo hello").await.unwrap();
        assert_eq!(out.returncode, 0);
        assert!(out.output.contains("hello"));
    }

    #[tokio::test]
    async fn timeout_kills() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig {
            timeout: 1,
            ..Default::default()
        });
        let out = env.execute_command("sleep 30").await.unwrap();
        assert_eq!(out.returncode, -1);
        assert!(out.exception_info.contains("timed out") || out.exception_info.contains("Timeout"));
    }

    #[tokio::test]
    async fn submits_on_sentinel() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
        let err = env
            .execute_command("echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done")
            .await
            .unwrap_err();
        assert!(matches!(err, AgentFlowError::Submitted { .. }));
    }
}
