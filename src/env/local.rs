//! Local subprocess environment — each command is an independent shell `-c`.
//!
//! G09: default interpreter is `sh` (mini uses `/bin/sh -c`), not a login bash.
//! stdout/stderr are merged via `2>&1` so interleaving matches shell order.

use crate::env::{check_finished, uname_vars, Environment};
use crate::error::AgentFlowError;
use crate::model::CommandOutput;
use async_trait::async_trait;
use nix::sys::signal::{killpg, Signal};
use nix::unistd::{setpgid, Pid};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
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
    /// Shell executable (mini: `/bin/sh`). Override with e.g. `bash`.
    #[serde(default = "default_interpreter")]
    pub interpreter: String,
}

fn default_timeout() -> u64 {
    30
}
fn default_interpreter() -> String {
    "sh".into()
}

impl Default for LocalEnvironmentConfig {
    fn default() -> Self {
        Self {
            cwd: String::new(),
            env: HashMap::new(),
            timeout: default_timeout(),
            interpreter: default_interpreter(),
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
        command: &str,
        cwd: Option<&Path>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let cwd = cwd.map(Path::to_path_buf).unwrap_or_else(|| self.cwd());
        let timeout = timeout.unwrap_or(self.config.timeout);
        debug!(%command, cwd = %cwd.display(), "local execute");

        let output = match run_with_timeout(
            &self.config.interpreter,
            command,
            &cwd,
            &self.config.env,
            timeout,
        )
        .await
        {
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
    interpreter: &str,
    command: &str,
    cwd: &std::path::Path,
    extra_env: &HashMap<String, String>,
    timeout_secs: u64,
) -> std::result::Result<CommandOutput, ExecError> {
    // Merge stderr into stdout so `echo a; echo b >&2; echo c` yields a,b,c (G09).
    let wrapped = format!("{{ {command}\n}} 2>&1");
    let mut cmd = Command::new(interpreter);
    cmd.arg("-c")
        .arg(wrapped)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .kill_on_drop(true);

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

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf).await;
        buf
    });

    match tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await {
        Ok(Ok(status)) => {
            let out = stdout_task.await.unwrap_or_default();
            let combined = String::from_utf8_lossy(&out).into_owned();
            let returncode = status.code().unwrap_or_else(|| {
                // G09: report negative signal number when killed by signal.
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    status.signal().map(|s| -s).unwrap_or(-1)
                }
                #[cfg(not(unix))]
                {
                    -1
                }
            });
            Ok(CommandOutput {
                output: combined,
                returncode,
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
            let combined = String::from_utf8_lossy(&out).into_owned();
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
        let out = env.execute("echo hello", None, None).await.unwrap();
        assert_eq!(out.returncode, 0);
        assert!(out.output.contains("hello"));
    }

    #[tokio::test]
    async fn g09_interleaves_stdout_stderr() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig {
            timeout: 10,
            ..Default::default()
        });
        let out = env
            .execute("echo a; echo b >&2; echo c", None, None)
            .await
            .unwrap();
        let lines: Vec<_> = out
            .output
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(lines, vec!["a", "b", "c"]);
    }

    #[tokio::test]
    async fn timeout_kills_with_partial() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig {
            timeout: 1,
            ..Default::default()
        });
        let out = env
            .execute("echo partial; sleep 30", None, None)
            .await
            .unwrap();
        assert_eq!(out.returncode, -1);
        assert!(out.exception_info.contains("timed out") || out.exception_info.contains("Timeout"));
        assert!(out.extra.get("exception_type").and_then(|v| v.as_str()) == Some("TimeoutExpired"));
        assert!(out.output.contains("partial"));
    }

    #[tokio::test]
    async fn submits_on_sentinel() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
        let err = env
            .execute(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done",
                None,
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AgentFlowError::Submitted { .. }));
    }
}
