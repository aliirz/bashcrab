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
}
