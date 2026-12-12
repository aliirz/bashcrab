//! Oracle: mini `tests/test_init.py` + `tests/run/test_*` CLI surface subset.
//! G25 — VERSION, --help UTF-8, hello_world example compiles via cargo.

use assert_cmd::Command;
use bashcrab::{COMPLETION_SENTINEL, TRAJECTORY_FORMAT, VERSION};
use predicates::prelude::*;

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
fn bashcrab_version_flag() {
    Command::cargo_bin("bashcrab")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains(VERSION));
}
