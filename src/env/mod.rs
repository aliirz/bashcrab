//! Execution environments: independent subprocesses (or docker exec) per step.

mod docker;
mod local;

pub use docker::{DockerEnvironment, DockerEnvironmentConfig};
pub use local::{LocalEnvironment, LocalEnvironmentConfig};

use crate::error::{AgentFlowError, Result};
use crate::model::CommandOutput;
use async_trait::async_trait;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;

/// Abstraction over where bash commands run.
#[async_trait]
pub trait Environment: Send + Sync {
    /// Execute one action; each call is an independent subprocess / docker exec.
    ///
    /// Optional per-call `cwd` / `timeout` overrides (G09).
    async fn execute(
        &self,
        command: &str,
        cwd: Option<&Path>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError>;

    /// Template variables (cwd, uname fields, env, …).
    fn get_template_vars(&self) -> HashMap<String, Value>;

    /// Serialize environment config for trajectory `info.config`.
    fn serialize_info(&self) -> Value;

    /// Optional cleanup (e.g. stop docker container).
    async fn cleanup(&self) -> Result<()> {
        Ok(())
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
///
/// Field names match mini's `platform.uname()._asdict()` (`system`, `node`,
/// `release`, `version`, `machine`). On macOS, `release`/`version` come from
/// the real `uname` command (G36) — `/proc` is Linux-only.
pub fn uname_vars() -> Map<String, Value> {
    let mut map = Map::new();
    // Darwin alias for mini templates that check `system == "Darwin"`
    let system = if cfg!(target_os = "macos") {
        "Darwin".to_string()
    } else if cfg!(target_os = "linux") {
        "Linux".to_string()
    } else {
        std::env::consts::OS.to_string()
    };
    map.insert("system".into(), Value::String(system));
    map.insert(
        "node".into(),
        Value::String(hostname().unwrap_or_else(|| "unknown".into())),
    );
    map.insert("release".into(), Value::String(os_release()));
    map.insert("version".into(), Value::String(os_version()));
    map.insert(
        "machine".into(),
        Value::String(std::env::consts::ARCH.into()),
    );
    map
}

fn hostname() -> Option<String> {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| uname_flag("-n"))
}

fn os_release() -> String {
    read_proc_or_uname("/proc/sys/kernel/osrelease", "-r")
}

fn os_version() -> String {
    read_proc_or_uname("/proc/version", "-v")
}

fn read_proc_or_uname(proc_path: &str, uname_arg: &str) -> String {
    std::fs::read_to_string(proc_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| uname_flag(uname_arg))
        .unwrap_or_else(|| "unknown".into())
}

fn uname_flag(flag: &str) -> Option<String> {
    std::process::Command::new("uname")
        .arg(flag)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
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
}
