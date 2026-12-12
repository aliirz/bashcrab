//! Oracle: mini `tests/agents/test_init.py` + interactive mode/whitelist surface.
//! G25 / G36 — DefaultAgent factory, InteractiveMode, AgentConfig fields.
//! Slash / Ctrl-C / rich prompts remain on extras PR #3.

use bashcrab::agent::{
    command_matches_whitelist, AgentConfig, DefaultAgent, InteractiveMode, PlainUi,
};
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
    assert_eq!(InteractiveMode::parse("human"), InteractiveMode::Step);
    assert_eq!(InteractiveMode::parse("confirm"), InteractiveMode::Confirm);
    assert_eq!(InteractiveMode::parse(""), InteractiveMode::Confirm);
}

#[test]
fn interactive_mode_cycles_confirm_step_yolo() {
    assert_eq!(InteractiveMode::Confirm.cycle(), InteractiveMode::Step);
    assert_eq!(InteractiveMode::Step.cycle(), InteractiveMode::Yolo);
    assert_eq!(InteractiveMode::Yolo.cycle(), InteractiveMode::Confirm);
}

#[test]
fn whitelist_regex_matches_and_rejects() {
    let pats = vec!["^ls(\\s|$)".into(), "^echo ".into()];
    assert!(command_matches_whitelist("ls", &pats));
    assert!(command_matches_whitelist("ls -la", &pats));
    assert!(command_matches_whitelist("echo hi", &pats));
    assert!(!command_matches_whitelist("rm -rf /", &pats));
    assert!(!command_matches_whitelist("cat x", &pats));
    // Invalid regex patterns are ignored (do not match).
    assert!(!command_matches_whitelist("anything", &[r"(".into()]));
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
    assert_eq!(ac.mode, "yolo");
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
    let agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(env) as Arc<dyn Environment>,
        AgentConfig {
            system_template: "sys".into(),
            instance_template: "{{task}}".into(),
            step_limit: 3,
            cost_limit: 1.0,
            wall_time_limit_seconds: 0,
            max_consecutive_format_errors: 3,
            output_path: None,
            mode: "confirm".into(),
            whitelist_actions: vec!["^pwd$".into()],
            confirm_exit: true,
        },
        Box::new(PlainUi::yolo()),
    );
    let vars = agent.get_template_vars();
    assert_eq!(vars.get("mode").and_then(|v| v.as_str()), Some("confirm"));
    assert_eq!(vars.get("step_limit").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(
        vars.get("confirm_exit").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert!(vars.contains_key("whitelist_actions"));
}
