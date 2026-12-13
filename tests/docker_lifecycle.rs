//! CLI lifecycle regression: Docker cleanup must finish before the CLI exits.
#![cfg(unix)]

use assert_cmd::{cargo::cargo_bin, Command};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn fence(command: &str) -> String {
    format!("```mswea_bash_command\n{command}\n```")
}

fn submit_fence() -> String {
    fence("echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT")
}

fn fake_docker(root: &Path) -> PathBuf {
    let log = root.join("docker.log");
    let path = root.join("fake-docker");
    fs::write(
        &path,
        r#"#!/usr/bin/env bash
set -u
log="${FAKE_DOCKER_LOG:?}"
id="${FAKE_CONTAINER_ID:-fake-container-test}"
printf 'cmd: %s\n' "$*" >> "$log"
case "${1:-}" in
  run)
    printf '%s\n' "$id"
    ;;
  exec)
    cmd="${!#}"
    if [[ "$cmd" == *COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT* ]]; then
      printf 'COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\nsynthetic-submission\n'
    else
      printf 'fake-exec-ok\n'
    fi
    ;;
  stop)
    printf 'stop %s\n' "${2:-}" >> "$log"
    # Exercise the rm -f fallback deterministically.
    exit 1
    ;;
  rm)
    printf 'rm %s\n' "${3:-}" >> "$log"
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    log
}

fn config_with_outputs(root: &Path, docker: &Path, outputs: Vec<Value>) -> PathBuf {
    let config = root.join("config.yaml");
    fs::write(
        &config,
        serde_json::to_vec_pretty(&json!({
            "agent": {
                "system_template": "synthetic lifecycle test",
                "instance_template": "{{task}}",
                "mode": "yolo",
                "confirm_exit": false,
                "step_limit": 0,
                "cost_limit": 0.0
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": outputs
            },
            "environment": {
                "environment_class": "docker",
                "image": "fake-image",
                "executable": docker,
                "cwd": "/",
                "run_args": ["--rm", "--network", "none"],
                "timeout": 5
            }
        }))
        .unwrap(),
    )
    .unwrap();
    config
}

fn run_cli(root: &Path, log: &Path, config: &Path, trajectory: &Path) -> std::process::Output {
    Command::new(cargo_bin("bashcrab"))
        .env_clear()
        .env("HOME", root)
        .env(
            "PATH",
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
        )
        .env("TMPDIR", root)
        .env("MSWEA_CONFIGURED", "true")
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_GLOBAL_CONFIG_DIR", root.join("global"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", root.join("global"))
        .env("FAKE_DOCKER_LOG", log)
        .env("FAKE_CONTAINER_ID", "fake-container-test")
        .arg("-c")
        .arg(config)
        .arg("-t")
        .arg("synthetic task")
        .arg("-o")
        .arg(trajectory)
        .arg("--agent-class")
        .arg("default")
        .arg("--no-tui")
        .output()
        .unwrap()
}

fn assert_cleanup_log(log: &Path) {
    let text = fs::read_to_string(log).unwrap();
    assert!(
        text.contains("stop fake-container-test"),
        "expected docker stop before exit:\n{text}"
    );
    assert!(
        text.contains("rm fake-container-test"),
        "expected rm -f fallback before exit:\n{text}"
    );
}

#[test]
fn successful_cli_awaits_docker_stop_and_remove() {
    let root = tempdir().unwrap();
    let log = fake_docker(root.path());
    let docker = root.path().join("fake-docker");
    let config = config_with_outputs(
        root.path(),
        &docker,
        vec![
            json!({"role": "assistant", "content": fence("echo lifecycle-ok")}),
            json!({"role": "assistant", "content": submit_fence()}),
        ],
    );
    let trajectory = root.path().join("success.traj.json");

    let output = run_cli(root.path(), &log, &config, &trajectory);
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_cleanup_log(&log);

    let saved: Value = serde_json::from_slice(&fs::read(&trajectory).unwrap()).unwrap();
    assert_eq!(
        saved.pointer("/info/exit_status").and_then(Value::as_str),
        Some("Submitted")
    );
}

#[test]
fn interrupted_cli_propagates_error_after_docker_cleanup() {
    let root = tempdir().unwrap();
    let log = fake_docker(root.path());
    let docker = root.path().join("fake-docker");
    let config = config_with_outputs(
        root.path(),
        &docker,
        vec![json!({
            "role": "assistant",
            "content": null,
            "extra": {"actions": [{"raise": {
                "type": "KeyboardInterrupt",
                "message": "synthetic interrupt"
            }}]}
        })],
    );
    let trajectory = root.path().join("interrupt.traj.json");

    let output = run_cli(root.path(), &log, &config, &trajectory);
    assert_eq!(output.status.code(), Some(130));
    assert_cleanup_log(&log);

    let saved: Value = serde_json::from_slice(&fs::read(&trajectory).unwrap()).unwrap();
    assert_ne!(
        saved.pointer("/info/exit_status").and_then(Value::as_str),
        Some("Submitted")
    );
}

#[test]
fn propagated_error_is_not_masked_and_still_cleans_docker() {
    let root = tempdir().unwrap();
    let log = fake_docker(root.path());
    let docker = root.path().join("fake-docker");
    let config = config_with_outputs(
        root.path(),
        &docker,
        vec![json!({
            "role": "assistant",
            "content": null,
            "extra": {"actions": [{"raise": {
                "type": "RuntimeError",
                "message": "synthetic failure"
            }}]}
        })],
    );
    let trajectory = root.path().join("error.traj.json");

    let output = run_cli(root.path(), &log, &config, &trajectory);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("RuntimeError: synthetic failure"),
        "original error must not be masked:\n{stderr}"
    );
    assert_cleanup_log(&log);

    let saved: Value = serde_json::from_slice(&fs::read(&trajectory).unwrap()).unwrap();
    assert_eq!(
        saved.pointer("/info/exit_status").and_then(Value::as_str),
        Some("RuntimeError")
    );
}
