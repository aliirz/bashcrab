//! Bubblewrap (`bwrap`) sandbox environment.
//!
//! Mirrors mini-swe-agent `BubblewrapEnvironment`. Linux-only in practice;
//! tests skip when `bwrap` is missing.

use crate::env::{check_finished, uname_vars, Environment};
use crate::error::{AgentFlowError, Result};
use crate::model::CommandOutput;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tracing::debug;
use uuid::Uuid;

/// Configuration for [`BubblewrapEnvironment`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BubblewrapEnvironmentConfig {
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    #[serde(default = "default_executable")]
    pub executable: String,
    #[serde(default = "default_wrapper_args")]
    pub wrapper_args: Vec<String>,
}

fn default_timeout() -> u64 {
    120
}
fn default_executable() -> String {
    std::env::var("MSWEA_BUBBLEWRAP_EXECUTABLE")
        .or_else(|_| std::env::var("BASHCRAB_BUBBLEWRAP_EXECUTABLE"))
        .unwrap_or_else(|_| "bwrap".into())
}
fn default_wrapper_args() -> Vec<String> {
    vec![
        "--unshare-user-try".into(),
        "--ro-bind".into(),
        "/usr".into(),
        "/usr".into(),
        "--ro-bind".into(),
        "/bin".into(),
        "/bin".into(),
        "--ro-bind".into(),
        "/lib".into(),
        "/lib".into(),
        "--ro-bind".into(),
        "/lib64".into(),
        "/lib64".into(),
        "--ro-bind".into(),
        "/etc".into(),
        "/etc".into(),
        "--tmpfs".into(),
        "/tmp".into(),
        "--proc".into(),
        "/proc".into(),
        "--dev".into(),
        "/dev".into(),
        "--new-session".into(),
        "--setenv".into(),
        "PATH".into(),
        "/usr/local/bin:/usr/sbin:/usr/bin:/bin".into(),
    ]
}

impl Default for BubblewrapEnvironmentConfig {
    fn default() -> Self {
        Self {
            cwd: String::new(),
            env: HashMap::new(),
            timeout: default_timeout(),
            executable: default_executable(),
            wrapper_args: default_wrapper_args(),
        }
    }
}

/// Execute bash commands inside a bubblewrap sandbox with a private working dir.
pub struct BubblewrapEnvironment {
    config: BubblewrapEnvironmentConfig,
    working_dir: PathBuf,
}

impl BubblewrapEnvironment {
    pub fn new(config: BubblewrapEnvironmentConfig) -> Result<Self> {
        let working_dir = std::env::temp_dir().join(format!(
            "bashcrab-{}",
            &Uuid::new_v4().simple().to_string()[..8]
        ));
        std::fs::create_dir_all(&working_dir)?;
        Ok(Self {
            config,
            working_dir,
        })
    }

    pub fn config(&self) -> &BubblewrapEnvironmentConfig {
        &self.config
    }

    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    fn cleanup_dir(&self) {
        let _ = std::fs::remove_dir_all(&self.working_dir);
    }
}

#[async_trait]
impl Environment for BubblewrapEnvironment {
    async fn execute(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let command = action.command.as_str();
        let timeout_secs = timeout.unwrap_or(self.config.timeout);
        let cwd = if let Some(c) = cwd.filter(|s| !s.is_empty()) {
            c.to_string()
        } else if !self.config.cwd.is_empty() {
            self.config.cwd.clone()
        } else {
            self.working_dir.to_string_lossy().into_owned()
        };

        let mut cmd = Command::new(&self.config.executable);
        for arg in &self.config.wrapper_args {
            cmd.arg(arg);
        }
        cmd.arg("--bind")
            .arg(&cwd)
            .arg(&cwd)
            .arg("--chdir")
            .arg(&cwd);

        for (k, v) in &self.config.env {
            cmd.arg("--setenv").arg(k).arg(v);
        }

        cmd.arg("bash")
            .arg("-c")
            .arg(command)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        debug!(%command, %cwd, "bwrap exec");

        let result = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await;

        let output = match result {
            Ok(Ok(out)) => {
                // mini merges stderr into stdout via STDOUT destination.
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
            "environment_type": "minisweagent.environments.extra.bubblewrap.BubblewrapEnvironment",
        })
    }

    async fn cleanup(&self) -> Result<()> {
        self.cleanup_dir();
        Ok(())
    }
}

impl Drop for BubblewrapEnvironment {
    fn drop(&mut self) {
        self.cleanup_dir();
    }
}

/// True when the configured bubblewrap binary is on PATH.
pub fn bubblewrap_available(executable: &str) -> bool {
    crate::env::binary_on_path(executable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_match_mini() {
        let c = BubblewrapEnvironmentConfig::default();
        assert_eq!(c.timeout, 30);
        assert_eq!(c.executable, "bwrap");
        assert!(c.wrapper_args.iter().any(|a| a == "--unshare-user-try"));
        assert!(c.wrapper_args.iter().any(|a| a == "--new-session"));
    }

    #[tokio::test]
    async fn execute_skips_without_binary() {
        let exe = "bwrap-definitely-missing-xyz";
        if bubblewrap_available(exe) {
            return;
        }
        let env = BubblewrapEnvironment::new(BubblewrapEnvironmentConfig {
            executable: exe.into(),
            timeout: 5,
            ..Default::default()
        })
        .unwrap();
        let out = env.execute_command("echo hi").await.unwrap();
        assert_eq!(out.returncode, -1);
        assert!(!out.exception_info.is_empty());
    }

    #[tokio::test]
    async fn live_echo_when_binary_present() {
        let exe = default_executable();
        if !bubblewrap_available(&exe) {
            eprintln!("skipping live bubblewrap test: `{exe}` not on PATH");
            return;
        }
        let env = BubblewrapEnvironment::new(BubblewrapEnvironmentConfig {
            executable: exe,
            timeout: 10,
            ..Default::default()
        })
        .unwrap();
        let out = env.execute_command("echo hello-bwrap").await.unwrap();
        assert_eq!(out.returncode, 0);
        assert!(out.output.contains("hello-bwrap"));
        let err = env
            .execute_command("echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done")
            .await
            .unwrap_err();
        assert!(matches!(err, AgentFlowError::Submitted { .. }));
        env.cleanup().await.unwrap();
    }
}
