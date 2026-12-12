//! G11 wiremock tests for OpenRouter / LiteLLM Responses API model classes.

mod common;

use bashcrab::model::{
    finish_reason_from_responses_api, parse_toolcall_actions_response, ActionMode, ApiStyle,
    CostTracking, OpenRouterConfig, OpenRouterModel, ProviderKind,
};
use bashcrab::{Message, Model};
use common::*;
use serde_json::json;
use std::sync::Arc;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn responses_model(base_url: &str) -> OpenRouterModel {
    OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: base_url.into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 5,
        timeout_secs: 15,
        initial_backoff_ms: 20,
        action_mode: ActionMode::ToolCalling,
        api_style: ApiStyle::Responses,
        provider: ProviderKind::OpenRouter,
        ..Default::default()
    })
    .expect("model")
}

fn responses_body(command: &str, call_id: &str, cost: f64) -> serde_json::Value {
    json!({
        "id": "resp_test",
        "object": "response",
        "created_at": 1,
        "model": "test/mock",
        "status": "completed",
        "output": [{
            "type": "function_call",
            "call_id": call_id,
            "name": "bash",
            "arguments": serde_json::json!({ "command": command }).to_string()
        }],
        "usage": {
            "input_tokens": 10,
            "output_tokens": 20,
            "total_tokens": 30,
            "cost": cost
        }
    })
}

struct CaptureResponsesTools {
    inner: ResponseTemplate,
}

impl Respond for CaptureResponsesTools {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or(json!({}));
        assert!(body.get("input").is_some(), "Responses API uses input=");
        assert!(body.get("messages").is_none());
        let tools = body.get("tools").expect("tools required");
        assert_eq!(tools[0]["name"], "bash");
        assert!(
            tools[0].get("function").is_none(),
            "flat Responses tool schema"
        );
        self.inner.clone()
    }
}

#[tokio::test]
async fn responses_tool_call_runs_and_observes_function_call_output() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(CaptureResponsesTools {
            inner: ResponseTemplate::new(200).set_body_json(responses_body(
                "echo responses-ok > marker.txt",
                "call_1",
                0.001,
            )),
        })
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(responses_body(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho done",
            "call_2",
            0.001,
        )))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("resp.traj.json");
    let mut agent = make_agent(
        responses_model(&server.uri()),
        local_env(dir.path()),
        agent_config(Some(traj.clone())),
    );
    let result = agent.run("use responses").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("marker.txt"))
            .unwrap()
            .trim(),
        "responses-ok"
    );

    let traj_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&traj).unwrap()).unwrap();
    let messages = traj_val["messages"].as_array().unwrap();
    let fco: Vec<_> = messages
        .iter()
        .filter(|m| m.get("type").and_then(|t| t.as_str()) == Some("function_call_output"))
        .collect();
    assert!(!fco.is_empty());
    assert_eq!(
        fco[0].get("call_id").and_then(|v| v.as_str()),
        Some("call_1")
    );

    // format_message for Responses uses input_text blocks
    let sys = messages
        .iter()
        .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("system"))
        .unwrap();
    assert_eq!(sys["type"], "message");
    assert_eq!(sys["content"][0]["type"], "input_text");
}

#[tokio::test]
async fn responses_flattens_prior_response_object() {
    let server = MockServer::start().await;
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
    let captured2 = Arc::clone(&captured);

    struct CaptureInput {
        store: Arc<std::sync::Mutex<Option<serde_json::Value>>>,
        inner: ResponseTemplate,
    }
    impl Respond for CaptureInput {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).unwrap_or(json!({}));
            *self.store.lock().unwrap() = Some(body);
            self.inner.clone()
        }
    }

    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(CaptureInput {
            store: captured2,
            inner: ResponseTemplate::new(200).set_body_json(responses_body(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho x",
                "call_z",
                0.001,
            )),
        })
        .mount(&server)
        .await;

    let model = responses_model(&server.uri());
    let history = vec![model.format_message("user", "first"), {
        let mut rest = std::collections::HashMap::new();
        rest.insert("object".into(), json!("response"));
        rest.insert(
            "output".into(),
            json!([{
                "type": "function_call",
                "call_id": "call_1",
                "name": "bash",
                "arguments": "{\"command\": \"echo first\"}",
                "extra": {"x": 1}
            }]),
        );
        Message {
            role: String::new(),
            content: None,
            extra: bashcrab::MessageExtra {
                actions: Some(vec![]),
                ..Default::default()
            },
            rest,
        }
    }];
    // Need MessageExtra in scope — use public path
    let _ = model.query(&history).await.unwrap();
    let body = captured.lock().unwrap().clone().unwrap();
    let input = body["input"].as_array().unwrap();
    assert!(input
        .iter()
        .any(|i| i.get("type") == Some(&json!("message"))));
    assert!(input
        .iter()
        .any(|i| i.get("type") == Some(&json!("function_call")) && i.get("extra").is_none()));
    assert!(input
        .iter()
        .all(|i| i.get("object").and_then(|o| o.as_str()) != Some("response")));
}

#[tokio::test]
async fn finish_reason_incomplete_maps_to_length() {
    let resp = json!({
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"}
    });
    assert_eq!(
        finish_reason_from_responses_api(&resp).as_deref(),
        Some("length")
    );
    let err = parse_toolcall_actions_response(
        &[],
        "{% if finish_reason == 'length' %}cut off{% else %}{{ error }}{% endif %}",
        Some("length"),
        0.0,
    )
    .unwrap_err();
    assert_eq!(err.messages()[0].content_str(), "cut off");
}

#[tokio::test]
async fn litellm_response_provider_generic_posts_responses() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(responses_body(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho litellm",
            "call_l",
            0.001,
        )))
        .mount(&server)
        .await;

    let model = bashcrab::model::LitellmModel::new(bashcrab::model::LitellmConfig {
        model_name: "openai/gpt-4o".into(),
        base_url: Some(server.uri()),
        api_key: Some("k".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 1,
        api_style: ApiStyle::Responses,
        ..Default::default()
    })
    .unwrap();

    let dir = tempdir().unwrap();
    let mut agent = make_agent(model, local_env(dir.path()), agent_config(None));
    let result = agent.run("task").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
}
