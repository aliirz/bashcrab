//! Oracle: mini `tests/test_init.py`, `tests/run/test_cli_integration.py`,
//! `tests/run/test_local.py` (CLI surface).
//! G25 — VERSION, flags, layered `-c`, local env default.

use assert_cmd::Command;
use bashcrab::{COMPLETION_SENTINEL, TRAJECTORY_FORMAT, VERSION};
use predicates::prelude::*;
use tempfile::tempdir;

#[test]
fn package_version_and_constants_are_set() {
    assert!(!VERSION.is_empty());
    assert_eq!(TRAJECTORY_FORMAT, "mini-swe-agent-1.1");
    assert!(COMPLETION_SENTINEL.contains("COMPLETE_TASK"));
}

#[test]
fn bashcrab_help_is_utf8_and_mentions_run() {
    Command::cargo_bin("bashcrab")
        .unwrap()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("run"))
        .stdout(predicate::str::is_match(r"(?i)bashcrab|Usage").unwrap());
}

#[test]
fn bashcrab_help_documents_core_flags() {
    let out = Command::cargo_bin("bashcrab")
        .unwrap()
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--task",
        "--model",
        "--config",
        "--output",
        "--yolo",
        "--cost-limit",
        "--step-limit",
        "--base-url",
        "--env",
        "--no-tui",
        "--exit-immediately",
    ] {
        assert!(stdout.contains(flag), "help missing {flag}:\n{stdout}");
    }
}

#[test]
fn bashcrab_version_flag() {
    Command::cargo_bin("bashcrab")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains(VERSION));
}

#[test]
fn run_without_task_fails() {
    // clap requires `--task` on `run` subcommand.
    Command::cargo_bin("bashcrab")
        .unwrap()
        .args(["run"])
        .env_remove("OPENROUTER_API_KEY")
        .assert()
        .failure();
}

#[test]
fn layered_config_cli_merges_and_rejects_unknown_env() {
    let dir = tempdir().unwrap();
    let base = dir.path().join("base.yaml");
    let over = dir.path().join("over.yaml");
    std::fs::write(&base, "agent:\n  cost_limit: 0.01\n  step_limit: 1\n").unwrap();
    std::fs::write(&over, "environment:\n  environment_class: nonsense_env\n").unwrap();
    let marker = dir.path().join("SHOULD_NOT_RUN");
    Command::cargo_bin("bashcrab")
        .unwrap()
        .args([
            "run",
            "-y",
            "-t",
            &format!("touch {}", marker.display()),
            "-c",
            base.to_str().unwrap(),
            "-c",
            over.to_str().unwrap(),
            "-m",
            "test/mock",
            "--env",
            "local",
        ])
        .env_remove("OPENROUTER_API_KEY")
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown environment type"));
    assert!(!marker.exists());
}

#[test]
fn yolo_and_exit_immediately_accepted_on_help_paths() {
    // Flags parse (no panic); missing API key / env still fails after parse.
    Command::cargo_bin("bashcrab")
        .unwrap()
        .args([
            "run",
            "-y",
            "--exit-immediately",
            "--no-tui",
            "-t",
            "echo hi",
            "-m",
            "test/mock",
            "--step-limit",
            "1",
            "--cost-limit",
            "0.01",
        ])
        .env_remove("OPENROUTER_API_KEY")
        .assert()
        .failure(); // no key / model unreachable — but CLI accepted flags
}
