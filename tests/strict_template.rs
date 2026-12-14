//! G35: StrictUndefined — unknown template vars fail the run.

use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{ActionMode, CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use serde_json::json;
use std::sync::Arc;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn nonexistent_template_var_is_fatal() {
    let server = MockServer::start().await;
    // Should never be called — template fails before model.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}],
            "usage": {"cost": 0.001}
        })))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: server.uri(),
        api_key: Some("k".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        action_mode: ActionMode::TextBased,
        ..Default::default()
    })
    .unwrap();

    let mut agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(LocalEnvironment::new(LocalEnvironmentConfig {
            cwd: dir.path().to_string_lossy().into(),
            ..Default::default()
        })) as Arc<dyn Environment>,
        AgentConfig {
            system_template: "Hello {{nonexistent}}".into(),
            instance_template: "Task: {{task}}".into(),
            step_limit: 5,
            cost_limit: 1.0,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 0,
            max_consecutive_format_errors: 3,
            max_command_timeout: 1800,
            output_path: Some(dir.path().join("t.traj.json")),
            mode: "yolo".into(),
            whitelist_actions: Vec::new(),
            confirm_exit: false,
        },
        Box::new(PlainUi::yolo()),
    );

    let err = agent.run("do stuff").await.unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.to_lowercase().contains("undefined")
            || msg.contains("nonexistent")
            || msg.contains("Template"),
        "expected strict undefined error, got {msg}"
    );
    assert!(
        dir.path().join("t.traj.json").exists(),
        "trajectory should be saved on early template error"
    );
}
