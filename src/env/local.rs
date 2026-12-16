//! Local subprocess environment — each command is an independent `/bin/sh -c` (mini).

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
    /// Per-command timeout in seconds (default: 120).
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    /// Shell executable (mini: `/bin/sh`). Override with e.g. `bash`.
    #[serde(default = "default_interpreter")]
    pub interpreter: String,
}

fn default_timeout() -> u64 {
    120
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
    output_directories: std::sync::Mutex<Vec<tempfile::TempDir>>,
}

impl LocalEnvironment {
    pub fn new(config: LocalEnvironmentConfig) -> Self {
        Self {
            config,
            output_directories: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn config(&self) -> &LocalEnvironmentConfig {
        &self.config
    }

    fn working_dir(&self) -> PathBuf {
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
        self.execute_with_output(action, cwd, timeout, None).await
    }

    async fn execute_with_output(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
        on_output: Option<crate::env::OutputLineCallback>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let command = action.command.as_str();
        let cwd = if let Some(c) = cwd.filter(|s| !s.is_empty()) {
            PathBuf::from(c)
        } else {
            self.working_dir()
        };
        let timeout_secs = timeout.unwrap_or(self.config.timeout);
        debug!(%command, cwd = %cwd.display(), timeout_secs, "local execute");

        let output = match run_with_timeout(
            &self.config.interpreter,
            command,
            &cwd,
            &self.config.env,
            timeout_secs,
            on_output,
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

    async fn save_output(&self, output: &str) -> crate::error::Result<String> {
        let directory = tempfile::Builder::new()
            .prefix("bashcrab-output-")
            .tempdir_in("/tmp")?;
        let path = directory.path().join("output.txt");
        tokio::fs::write(&path, output.as_bytes()).await?;
        // Own the directory until cleanup or drop, keeping it pageable during the run.
        self.output_directories.lock().unwrap().push(directory);
        Ok(path.display().to_string())
    }

    async fn cleanup(&self) -> crate::error::Result<()> {
        let directories = std::mem::take(&mut *self.output_directories.lock().unwrap());
        for directory in directories {
            directory.close()?;
        }
        Ok(())
    }

    fn cwd(&self) -> Option<PathBuf> {
        // LocalEnvironment is the only backend that runs directly on the host.
        Some(self.working_dir())
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut map: HashMap<String, Value> = uname_vars().into_iter().collect();
        if let Ok(Value::Object(obj)) = serde_json::to_value(&self.config) {
            for (k, v) in obj {
                map.insert(k, v);
            }
        }
        map.insert("cwd".into(), json!(self.working_dir()));
        for (k, v) in std::env::vars() {
            map.entry(k).or_insert_with(|| Value::String(v));
        }
        map
    }

    fn serialize_info(&self) -> Value {
        json!({
            "environment": {"cwd": self.config.cwd, "env": self.config.env, "timeout": self.config.timeout},
            "environment_type": "minisweagent.environments.local.LocalEnvironment",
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

// Cancellation (for example SIGTERM final-save) must reap the whole group,
// not just the shell killed by tokio::process::Child's drop handler.
struct CommandGroup(Option<u32>);
impl Drop for CommandGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = killpg(Pid::from_raw(pid as i32), Signal::SIGKILL);
        }
    }
}

async fn drain_output(
    reader: &mut tokio::task::JoinHandle<Vec<u8>>,
    stop: &tokio::sync::watch::Sender<()>,
    group: Option<u32>,
) -> Vec<u8> {
    // A service may start a new session and keep the pipe open after the
    // shell returned successfully. Allow buffered bytes to arrive first.
    loop {
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(250), &mut *reader).await {
            return result.unwrap_or_default();
        }
        // Signal zero checks existence without signalling anything. Keep
        // reading while a normal background job belongs to the command.
        if let Some(id) = group {
            if killpg(Pid::from_raw(id as i32), None) != Err(nix::errno::Errno::ESRCH) {
                continue;
            }
        }
        let _ = stop.send(());
        return reader.await.unwrap_or_default();
    }
}

async fn run_with_timeout(
    interpreter: &str,
    command: &str,
    cwd: &std::path::Path,
    extra_env: &HashMap<String, String>,
    timeout_secs: u64,
    on_output: Option<crate::env::OutputLineCallback>,
) -> std::result::Result<CommandOutput, ExecError> {
    // Merge stderr into stdout so interleaved order matches mini (G09 / D333).
    let wrapped = format!("{{ {command}\n}} 2>&1");
    let mut cmd = Command::new(interpreter);
    cmd.arg("-c")
        .arg(wrapped)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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

    let seen = crate::agent::ctrl_c_count();
    let mut child = cmd.spawn().map_err(|e| ExecError {
        kind: "SpawnError".into(),
        message: e.to_string(),
        partial_output: None,
    })?;

    let pid = child.id();
    let mut group = CommandGroup(pid);
    let mut stdout = child.stdout.take().expect("stdout piped");

    // Dropping the command future must also stop its output reader, even if
    // a service in another session inherited a copy of the write end.
    let (stop_reader, mut stopped) = tokio::sync::watch::channel(());
    let mut stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut preview = crate::agent::display::LastLinePreview::default();
        loop {
            let read = tokio::select! {
                biased;
                _ = stopped.changed() => break,
                read = stdout.read(&mut chunk) => read,
            };
            match read {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(callback) = on_output.as_ref() {
                        if let Some(line) = preview.push(&chunk[..n]) {
                            callback(&line);
                        }
                    }
                }
                Err(_) => break,
            }
        }
        buf
    });

    let mut interrupted = false;
    let waited = tokio::select! {
        biased;
        _ = crate::agent::wait_for_ctrl_c(seen) => {
            interrupted = true;
            None
        }
        result = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
            let status = child.wait().await?;
            let out = drain_output(&mut stdout_task, &stop_reader, pid).await;
            Ok::<_, std::io::Error>((status, out))
        }) => Some(result),
    };
    match waited {
        Some(Ok(Ok((status, out)))) => {
            group.0 = None;
            let combined = String::from_utf8_lossy(&out).into_owned();
            let returncode = status.code().unwrap_or_else(|| {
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
        Some(Ok(Err(e))) => Err(ExecError {
            kind: "WaitError".into(),
            message: e.to_string(),
            partial_output: None,
        }),
        None | Some(Err(_)) => {
            if !interrupted {
                if let Some(id) = pid {
                    let _ = killpg(Pid::from_raw(id as i32), Signal::SIGTERM);
                }
                // Give the whole group (including children after the shell exits)
                // time to flush state before enforcing the deadline.
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            if let Some(id) = pid {
                let _ = killpg(Pid::from_raw(id as i32), Signal::SIGKILL);
            }
            group.0 = None;
            let _ = child.start_kill();
            let _ = child.wait().await;
            let out = drain_output(&mut stdout_task, &stop_reader, None).await;
            let combined = String::from_utf8_lossy(&out).into_owned();
            if interrupted {
                return Ok(CommandOutput {
                    output: combined,
                    returncode: -2,
                    exception_info: String::new(),
                    extra: HashMap::from([("exception_type".into(), json!("KeyboardInterrupt"))]),
                });
            }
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

    async fn run_with_detached_writer(shell_end: &str, timeout: u64) -> CommandOutput {
        let dir = tempfile::tempdir().unwrap();
        let env = LocalEnvironment::new(LocalEnvironmentConfig {
            cwd: dir.path().to_string_lossy().into_owned(),
            timeout,
            ..Default::default()
        });
        // Like a background service, this process leaves the shell's group but
        // keeps stdout open. Release it even if the regression test times out.
        let command = format!(
            r#"python3 -c '
import os, time
os.setsid()
print("partial output", flush=True)
open("started", "w").close()
until = time.monotonic() + 10
while not os.path.exists("release") and time.monotonic() < until:
    time.sleep(0.05)
open("finished", "w").close()
' &
{shell_end}"#
        );
        let result =
            tokio::time::timeout(Duration::from_secs(6), env.execute_command(&command)).await;
        std::fs::write(dir.path().join("release"), "").unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !dir.path().join("finished").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the service should be able to finish independently");
        result
            .expect("waiting for EOF exceeded the timeout")
            .unwrap()
    }

    #[tokio::test]
    async fn a_detached_writer_cannot_hold_the_output_pipe_past_timeout() {
        let output = run_with_detached_writer("wait", 1).await;
        assert!(output.exception_info.contains("TimeoutExpired"));
        assert!(output.output.contains("partial output"), "{output:?}");
    }

    #[tokio::test]
    async fn a_detached_writer_preserves_the_finished_shells_status() {
        let output =
            run_with_detached_writer("until test -e started; do sleep 0.02; done; exit 7", 20)
                .await;
        assert_eq!(output.returncode, 7);
        assert!(output.exception_info.is_empty());
        assert_eq!(output.output, "partial output\n");
    }

    #[tokio::test]
    async fn a_background_job_in_the_shell_group_keeps_its_output() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
        let output = env
            .execute_command("(sleep 1; echo after) & echo before")
            .await
            .unwrap();
        assert_eq!(output.output, "before\nafter\n");
    }

    #[tokio::test]
    async fn timeout_allows_term_cleanup_then_kills_stubborn_children() {
        let env = LocalEnvironment::new(LocalEnvironmentConfig {
            timeout: 1,
            ..Default::default()
        });
        let output = env
            .execute_command("trap 'echo TERM_CLEANUP; exit 0' TERM; while :; do sleep 1; done")
            .await
            .unwrap();
        assert!(output.output.contains("TERM_CLEANUP"), "{}", output.output);
        assert!(output.exception_info.contains("TimeoutExpired"));
        let started = std::time::Instant::now();
        let output = env.execute_command("trap '' TERM; sleep 30").await.unwrap();
        assert!(output.exception_info.contains("TimeoutExpired"));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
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
