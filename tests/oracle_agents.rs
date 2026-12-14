//! Oracle: mini `tests/agents/test_init.py` + interactive surface.
//! Full slash / confirm / Ctrl-C shapes: `tests/interactive_parity.rs` + `src/agent/slash.rs`.

use bashcrab::agent::{whitelist_matches, AgentConfig, DefaultAgent, InteractiveMode, PlainUi};
use bashcrab::config::AppConfig;
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use std::sync::Arc;
use tempfile::tempdir;

#[test]
fn interactive_mode_parse_aliases() {
    assert_eq!(InteractiveMode::parse("yolo"), InteractiveMode::Yolo);
    assert_eq!(InteractiveMode::parse("Y"), InteractiveMode::Yolo);
    assert_eq!(InteractiveMode::parse("step"), InteractiveMode::Step);
    assert_eq!(InteractiveMode::parse("human"), InteractiveMode::Human);
    assert_eq!(InteractiveMode::parse("confirm"), InteractiveMode::Confirm);
    assert_eq!(InteractiveMode::parse(""), InteractiveMode::Confirm);
}

#[test]
fn interactive_mode_cycles_include_human() {
    assert_eq!(InteractiveMode::Confirm.cycle(), InteractiveMode::Step);
    assert_eq!(InteractiveMode::Step.cycle(), InteractiveMode::Yolo);
    assert_eq!(InteractiveMode::Yolo.cycle(), InteractiveMode::Human);
    assert_eq!(InteractiveMode::Human.cycle(), InteractiveMode::Confirm);
}

#[test]
fn whitelist_matches_start_anchored_like_mini() {
    assert!(whitelist_matches(r"ls\b.*", "ls -la"));
    assert!(!whitelist_matches(r"ls\b.*", "prefix ls -la"));
    assert!(whitelist_matches(r"echo.*", "echo hi"));
    assert!(!whitelist_matches(r"echo.*", "xecho hi"));
}

#[test]
fn agent_config_from_yaml_carries_mode_whitelist_confirm_exit() {
    let cfg = AppConfig::from_yaml_str(
        r#"
agent:
  mode: yolo
  confirm_exit: false
  whitelist_actions:
    - "^ls"
    - "^echo "
"#,
    )
    .unwrap();
    let ac = AgentConfig::from(&cfg.agent);
    assert_eq!(ac.mode, InteractiveMode::Yolo);
    assert!(!ac.confirm_exit);
    assert_eq!(
        ac.whitelist_actions,
        vec!["^ls".to_string(), "^echo ".to_string()]
    );
}

#[test]
fn default_agent_new_exposes_template_vars() {
    let dir = tempdir().unwrap();
    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        api_key: Some("k".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        ..Default::default()
    })
    .unwrap();
    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: dir.path().to_string_lossy().into(),
        ..Default::default()
    });
    let mut agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(env) as Arc<dyn Environment>,
        AgentConfig {
            system_template: "sys".into(),
            instance_template: "{{task}}".into(),
            step_limit: 3,
            cost_limit: 1.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 0,
            max_consecutive_format_errors: 3,
            max_command_timeout: 1800,
            output_path: None,
            mode: InteractiveMode::Confirm,
            whitelist_actions: vec!["^pwd$".into()],
            confirm_exit: true,
        },
        Box::new(PlainUi::yolo()),
    );
    agent.set_interactive(true);
    let vars = agent.get_template_vars();
    // Serialized InteractiveMode is lowercase in serde.
    let mode = vars.get("mode").cloned().unwrap_or(serde_json::Value::Null);
    assert!(
        mode.as_str() == Some("confirm")
            || mode.get("Confirm").is_some()
            || format!("{mode}").to_lowercase().contains("confirm"),
        "mode var missing/unexpected: {mode}"
    );
    assert_eq!(vars.get("step_limit").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(
        vars.get("confirm_exit").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert!(vars.contains_key("whitelist_actions"));
}
