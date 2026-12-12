//! Acceptance tests for owned docs IDs on the integ branch.

use assert_cmd::cargo::cargo_bin;
use assert_cmd::Command;
use bashcrab::global_config::{SETUP_ENV_KEYS_NOTE, SETUP_HELP};
use bashcrab::inspector::{discover_trajectory_files, inspector_style_path, load_inspector_style};
use bashcrab::prompt_user::{
    append_file_history, interactive_history_path, load_file_history, INTERACTIVE_HISTORY_NAME,
    MULTILINE_TOOLBAR,
};
use predicates::prelude::*;
use std::path::Path;
use tempfile::tempdir;

#[test]
fn d073_interactive_history_filename() {
    let dir = tempdir().unwrap();
    std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
    assert_eq!(
        interactive_history_path(),
        dir.path().join("interactive_history.txt")
    );
    assert_eq!(INTERACTIVE_HISTORY_NAME, "interactive_history.txt");
    std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
}

#[test]
fn d432_multiline_toolbar_exact() {
    assert_eq!(
        MULTILINE_TOOLBAR,
        "Submit message: Esc, then Enter | Navigate history: Arrow Up/Down | Search history: Ctrl+R"
    );
}

#[test]
fn d073_filehistory_persist() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(INTERACTIVE_HISTORY_NAME);
    append_file_history(&path, "hello world").unwrap();
    let entries = load_file_history(&path);
    assert_eq!(entries, vec!["hello world".to_string()]);
}

#[test]
fn d111_error_path_does_not_exist() {
    let err = discover_trajectory_files(Path::new("/nope/missing-traj")).unwrap_err();
    assert!(err
        .to_string()
        .contains("Error: Path '/nope/missing-traj' does not exist"));
}

#[test]
fn d125_d193_inspector_style_path_env() {
    let dir = tempdir().unwrap();
    let style = dir.path().join("x.tcss");
    std::fs::write(&style, "Screen {}\n").unwrap();
    std::env::set_var("MSWEA_INSPECTOR_STYLE_PATH", &style);
    assert_eq!(inspector_style_path(), style);
    assert!(load_inspector_style().unwrap().contains("Screen"));
    std::env::remove_var("MSWEA_INSPECTOR_STYLE_PATH");
}

#[test]
fn d074_d081_d084_setup_strings() {
    assert!(SETUP_HELP.contains("To get started, we need to set up your global config file."));
    assert!(SETUP_HELP.contains("mini-extra config set"));
    assert!(SETUP_HELP.contains("mini-extra config edit"));
    assert_eq!(
        SETUP_ENV_KEYS_NOTE,
        "If you already have your API keys set as environment variables, you can ignore the next question."
    );
}

#[test]
fn d074_bashcrab_e_alias_lists_subcommands() {
    Command::new(cargo_bin("bashcrab-e"))
        .assert()
        .success()
        .stderr(predicate::str::contains("config"))
        .stderr(predicate::str::contains("inspect"))
        .stderr(predicate::str::contains("swebench"))
        .stderr(predicate::str::contains("swebench-single"))
        .stderr(predicate::str::contains("programbench"));
}

#[test]
fn d436_bashcrab_extra_all_five_subcommands() {
    for cmd in [
        "config",
        "inspect",
        "swebench",
        "swebench-single",
        "programbench",
    ] {
        Command::new(cargo_bin("bashcrab-extra"))
            .args([cmd, "--help"])
            .assert()
            .success();
    }
}

#[test]
fn d428_building_agent_config_from_specs() {
    let dir = tempdir().unwrap();
    Command::new(cargo_bin("bashcrab"))
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .env_remove("MSWEA_MODEL_NAME")
        .env_remove("BASHCRAB_MODEL")
        .env_remove("MSWEA_MODEL")
        .env("MSWEA_SILENT_STARTUP", "1")
        .args(["-t", "noop", "--no-tui", "-y", "-c", "mini.yaml"])
        .assert()
        .stderr(predicate::str::contains(
            "Building agent config from specs:",
        ))
        .stderr(predicate::str::contains("mini.yaml"));
}
