//! CLI tests for bashcrab-extra config + inspector loading.

use assert_cmd::cargo::cargo_bin;
use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn config_set_and_unset() {
    let dir = tempdir().unwrap();
    let env_dir = dir.path().join("cfg");
    fs::create_dir_all(&env_dir).unwrap();

    Command::new(cargo_bin("bashcrab-extra"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", &env_dir)
        .args(["config", "set", "BASHCRAB_MODEL", "openai/gpt-4o"])
        .assert()
        .success()
        .stdout(predicate::str::contains("set BASHCRAB_MODEL").not());

    let dotenv = fs::read_to_string(env_dir.join(".env")).unwrap();
    assert!(dotenv.contains("BASHCRAB_MODEL='openai/gpt-4o'"));

    Command::new(cargo_bin("bashcrab-extra"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", &env_dir)
        .args(["config", "unset", "BASHCRAB_MODEL"])
        .assert()
        .success();

    let dotenv = fs::read_to_string(env_dir.join(".env")).unwrap();
    assert!(!dotenv.contains("BASHCRAB_MODEL"));
}

#[test]
fn inspector_loads_fixture_noninteractive_via_lib() {
    // Library path covered in unit tests; here ensure the binary accepts --help
    // and the fixture file is valid JSON with messages.
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.traj.json");
    let text = fs::read_to_string(&fixture).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(v.get("messages").unwrap().as_array().unwrap().len() >= 3);

    Command::new(cargo_bin("bashcrab-extra"))
        .args(["inspect", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("trajectory").or(predicate::str::contains("Browse")));
}

#[test]
fn programbench_dry_run_jsonl() {
    let dir = tempdir().unwrap();
    let jsonl = dir.path().join("instances.jsonl");
    fs::write(
        &jsonl,
        r#"{"instance_id":"t1","problem_statement":"print hi"}
{"instance_id":"t2","statement":"fix x"}
"#,
    )
    .unwrap();
    let out = dir.path().join("out");

    Command::new(cargo_bin("bashcrab-extra"))
        .args([
            "programbench",
            "-i",
            jsonl.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("2 instance"))
        .stdout(predicate::str::contains("dry-run"));
}

#[test]
fn config_edit_help() {
    Command::new(cargo_bin("bashcrab-extra"))
        .args(["config", "edit", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("EDITOR").or(predicate::str::contains("Open")));
}
