//! Regression tests for explicit-submit semantics (#52).
//!
//! Bashcrab must never treat an empty reply or provider error as task
//! completion: only an explicit `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`
//! command (on the first output line with exit code 0) finishes as Submitted.

mod common;

use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::config::AppConfig;
use bashcrab::model::{ActionMode, CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use serde_json::json;
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn empty_reply_response(finish_reason: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-empty",
        "object": "chat.completion",
        "created": 1,
        "model": "test/mock",
        "choices": [{
            "index": 0,
            "finish_reason": finish_reason,
            "message": {
                "role": "assistant",
                "content": ""
            }
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 0,
            "total_tokens": 10,
            "cost": 0.0
        }
    }))
}

#[tokio::test]
async fn empty_message_without_tool_call_triggers_format_error_and_continues() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(empty_reply_response("stop"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
            "c_submit",
            0.01,
        ))
        .mount(&server)
        .await;

    let traj = dir.path().join("traj.json");
    let mut agent = common::make_agent(
        common::test_model_toolcalling(&server.uri()),
        common::local_env(dir.path()),
        common::agent_config(Some(traj.clone())),
    );
    let result = agent.run("complete the task").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert!(
        agent
            .messages
            .iter()
            .any(|m| m.role == "user" && m.extra.interrupt_type.as_deref() == Some("FormatError")),
        "expected format-error observation in history: {:?}",
        agent.messages
    );
}

#[tokio::test]
async fn error_finish_reason_empty_message_does_not_submit() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(empty_reply_response("error"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
            "c_submit",
            0.01,
        ))
        .mount(&server)
        .await;

    let mut agent = common::make_agent(
        common::test_model_toolcalling(&server.uri()),
        common::local_env(dir.path()),
        common::agent_config(None),
    );
    let result = agent.run("complete the task").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn http_5xx_retries_and_never_ends_as_submitted() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;

    // Transient 503s are retried per retry.rs and succeed once healthy.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(503).set_body_string("upstream unavailable"))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
            "c_submit",
            0.01,
        ))
        .mount(&server)
        .await;

    let mut agent = common::make_agent(
        common::test_model_toolcalling(&server.uri()),
        common::local_env(dir.path()),
        common::agent_config(None),
    );
    let result = agent.run("complete after transient 503").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 3);

    // Exhausted 500s fail fatally and never end as Submitted.
    let fail_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
        .mount(&fail_server)
        .await;
    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: fail_server.uri(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 2,
        timeout_secs: 5,
        initial_backoff_ms: 1,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    })
    .unwrap();
    let mut failing_agent = DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(common::local_env(dir.path())) as Arc<dyn Environment>,
        AgentConfig {
            step_limit: 5,
            ..common::agent_config(None)
        },
        Box::new(PlainUi::yolo()),
    );
    assert!(failing_agent.run("should fail on 500").await.is_err());
    let traj = failing_agent.trajectory();
    assert_ne!(traj.info.exit_status, "Submitted");
    assert_eq!(fail_server.received_requests().await.unwrap().len(), 2);

    // HTTP 200 with an empty body is treated as invalid JSON and retried, never Submitted.
    let empty_body_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(""))
        .mount(&empty_body_server)
        .await;
    let empty_model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: empty_body_server.uri(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 2,
        timeout_secs: 5,
        initial_backoff_ms: 1,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    })
    .unwrap();
    let mut empty_body_agent = common::make_agent(
        empty_model,
        common::local_env(dir.path()),
        common::agent_config(None),
    );
    assert!(empty_body_agent
        .run("should fail on empty 200")
        .await
        .is_err());
    assert_ne!(empty_body_agent.trajectory().info.exit_status, "Submitted");
    assert_eq!(
        empty_body_server.received_requests().await.unwrap().len(),
        2
    );
}

#[tokio::test]
async fn submit_combined_with_other_command_keeps_mini_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;

    // Sentinel NOT on the first output line must not submit early.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "echo before && echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
            "c_not_first",
            0.01,
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    // Sentinel on the first output line submits with the remaining output.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT && echo payload-ok",
            "c_submit",
            0.01,
        ))
        .mount(&server)
        .await;

    let mut agent = common::make_agent(
        common::test_model_toolcalling(&server.uri()),
        common::local_env(dir.path()),
        common::agent_config(None),
    );
    let result = agent.run("combine submit").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert_eq!(
        result.get("submission").map(|s| s.trim()),
        Some("payload-ok")
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[test]
fn default_config_retains_recommended_workflow() {
    let cfg = AppConfig::default();
    let tmpl = &cfg.agent.instance_template;
    assert!(tmpl.contains("Recommended Workflow"), "{tmpl}");
    assert!(tmpl.contains("reproduce"), "{tmpl}");
    assert!(tmpl.contains("Verify"), "{tmpl}");
    assert!(tmpl.contains("edge cases"), "{tmpl}");
    assert!(tmpl.contains("explicit acceptance criteria"), "{tmpl}");
    assert!(
        tmpl.contains("COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT"),
        "{tmpl}"
    );

    let mini_yaml = bashcrab::config::builtin_config_yaml("mini").expect("builtin mini");
    let mini_cfg = AppConfig::from_yaml_str(mini_yaml).expect("parse mini.yaml");
    assert!(
        mini_cfg
            .agent
            .instance_template
            .contains("explicit acceptance criteria"),
        "{}",
        mini_cfg.agent.instance_template
    );
}
