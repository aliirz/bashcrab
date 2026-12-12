//! End-to-end agent loop with a mocked OpenAI-compatible model server.

use serde_json::json;
use shellfish::agent::{AgentConfig, DefaultAgent, PlainUi};
use shellfish::env::{LocalEnvironment, LocalEnvironmentConfig};
use shellfish::model::{CostTracking, OpenRouterConfig, OpenRouterModel};
use shellfish::{Environment, Model};
use std::sync::Arc;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn assistant_response(content: &str, cost: f64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-test",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": content }
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 20,
            "total_tokens": 30,
            "cost": cost
        }
    }))
}

#[tokio::test]
async fn full_local_run_to_completion() {
    let server = MockServer::start().await;

    // First call: write a marker file
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            "THOUGHT: create a marker file\n\n```mswea_bash_command\necho shellfish-ok > marker.txt\n```\n",
            0.001,
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    // Subsequent calls: submit
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            "THOUGHT: submit\n\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho all-good\n```\n",
            0.002,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("test.traj.json");

    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: server.uri(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 2,
        timeout_secs: 10,
        ..Default::default()
    })
    .unwrap();

    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: dir.path().to_string_lossy().into(),
        timeout: 10,
        ..Default::default()
    });

    let mut agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(env) as Arc<dyn Environment>,
        AgentConfig {
            system_template: "You are a test agent. Use bash fences.".into(),
            instance_template: "Task: {{task}}".into(),
            step_limit: 10,
            cost_limit: 1.0,
            wall_time_limit_seconds: 0,
            max_consecutive_format_errors: 3,
            output_path: Some(traj.clone()),
        },
        Box::new(PlainUi::yolo()),
    );

    let result = agent
        .run("write a marker and finish")
        .await
        .expect("agent run");

    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert!(result
        .get("submission")
        .map(|s| s.contains("all-good"))
        .unwrap_or(false));
    assert!(traj.exists());
    assert!(dir.path().join("marker.txt").exists());

    let traj_text = std::fs::read_to_string(&traj).unwrap();
    assert!(traj_text.contains("mini-swe-agent-1.1"));
    assert!(traj_text.contains("Submitted"));
}

#[tokio::test]
async fn format_error_then_recover() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response("I forgot the fence entirely.", 0.0))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            "OK\n\n```mswea_bash_command\necho COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho recovered\n```\n",
            0.0,
        ))
        .mount(&server)
        .await;

    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: server.uri(),
        api_key: Some("k".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 1,
        ..Default::default()
    })
    .unwrap();

    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        timeout: 5,
        ..Default::default()
    });

    let mut agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(env) as Arc<dyn Environment>,
        AgentConfig {
            system_template: "sys".into(),
            instance_template: "{{task}}".into(),
            step_limit: 5,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            max_consecutive_format_errors: 3,
            output_path: None,
        },
        Box::new(PlainUi::yolo()),
    );

    let result = agent.run("finish please").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
}
