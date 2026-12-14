//! Oracle: mini `tests/environments/test_local.py`.
//! G25 — local env execute, cwd, env vars, serialize_info.

use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::Environment;
use std::collections::HashMap;
use tempfile::tempdir;

#[tokio::test]
async fn cwd_and_env_isolation() {
    let dir = tempdir().unwrap();
    let nested = dir.path().join("work");
    std::fs::create_dir_all(&nested).unwrap();
    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: nested.to_string_lossy().into(),
        env: HashMap::from([("BASHCRAB_ORACLE".into(), "1".into())]),
        timeout: 10,
        ..Default::default()
    });
    let out = env
        .execute_command("pwd; echo BASHCRAB_ORACLE=$BASHCRAB_ORACLE")
        .await
        .unwrap();
    assert_eq!(out.returncode, 0);
    assert!(
        out.output
            .contains(nested.file_name().unwrap().to_str().unwrap()),
        "cwd missing in {}",
        out.output
    );
    assert!(out.output.contains("BASHCRAB_ORACLE=1"));
}

#[tokio::test]
async fn per_call_cwd_override() {
    let dir = tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: a.to_string_lossy().into(),
        timeout: 10,
        ..Default::default()
    });
    let out = env
        .execute(
            &bashcrab::model::Action {
                command: "pwd".into(),
                tool_call_id: None,
                timeout: None,
            },
            Some(b.to_str().unwrap()),
            None,
        )
        .await
        .unwrap();
    assert!(out.output.contains("b"), "got {}", out.output);
}

#[test]
fn serialize_info_has_environment_type() {
    let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let info = env.serialize_info();
    assert_eq!(
        info.get("environment_type").and_then(|v| v.as_str()),
        Some("minisweagent.environments.local.LocalEnvironment")
    );
    assert!(info.get("environment").is_some());
}

#[test]
fn template_vars_include_uname_and_config() {
    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: "/tmp".into(),
        timeout: 12,
        ..Default::default()
    });
    let vars = env.get_template_vars();
    assert!(vars.contains_key("system"));
    assert!(vars.contains_key("release"));
    assert_eq!(vars.get("timeout").and_then(|v| v.as_u64()), Some(12));
}

#[test]
fn cwd_exposed_only_for_real_local_worktree() {
    let dir = tempdir().unwrap();
    let nested = dir.path().join("work");
    std::fs::create_dir_all(&nested).unwrap();
    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: nested.to_string_lossy().into(),
        ..Default::default()
    });
    assert_eq!(env.cwd().as_deref(), Some(nested.as_path()));

    // An unconfigured local environment still reports the real process cwd,
    // not a synthetic or empty path.
    let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
    assert_eq!(
        env.cwd().as_deref(),
        std::env::current_dir().ok().as_deref()
    );
}
