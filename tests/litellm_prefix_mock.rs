//! Mock-server tests: liter-llm LitellmModel routes anthropic/ openai/ gemini/ deepseek/.

mod common;

use bashcrab::model::{
    ActionMode, CostTracking, LitellmConfig, LitellmModel, Message, Model, ModelBuildOpts,
    ModelClass,
};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

struct CaptureModel {
    expected_prefix: String,
    inner: ResponseTemplate,
}

impl Respond for CaptureModel {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or(json!({}));
        let model = body.get("model").and_then(|m| m.as_str()).unwrap_or("");
        assert!(
            model.starts_with(&self.expected_prefix),
            "expected model prefix {}, got {model}",
            self.expected_prefix
        );
        assert!(
            body.get("tools").is_some(),
            "tool-calling LitellmModel must send tools"
        );
        self.inner.clone()
    }
}

fn toolcall_body(command: &str, call_id: &str) -> serde_json::Value {
    let arguments = json!({ "command": command }).to_string();
    json!({
        "id": "chatcmpl-test",
        "object": "chat.completion",
        "created": 1,
        "model": "test",
        "choices": [{
            "index": 0,
            "finish_reason": "tool_calls",
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": call_id,
                    "type": "function",
                    "function": {
                        "name": "bash",
                        "arguments": arguments
                    }
                }]
            }
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 20,
            "total_tokens": 30
        }
    })
}

async fn mock_litellm_for_prefix(prefix: &str, model_name: &str) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(CaptureModel {
            expected_prefix: prefix.to_string(),
            inner: ResponseTemplate::new(200).set_body_json(toolcall_body(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho ok",
                "call_1",
            )),
        })
        .mount(&server)
        .await;

    let mut cfg = LitellmConfig {
        model_name: model_name.into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 1,
        timeout_secs: 15,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    };
    cfg.push_provider(
        format!("mock-{prefix}"),
        format!("{}/v1", server.uri()),
        vec![prefix.to_string()],
    );
    let model = LitellmModel::new(cfg).expect("litellm model");

    let msg = model
        .query(&[Message::user("run a command")])
        .await
        .expect("query ok");
    assert_eq!(msg.role, "assistant");
    let actions = msg.extra.actions.as_ref().expect("actions");
    assert_eq!(actions.len(), 1);
    assert!(actions[0].command.contains("COMPLETE_TASK"));
}

#[tokio::test]
async fn litellm_routes_anthropic_prefix() {
    mock_litellm_for_prefix("anthropic/", "anthropic/claude-sonnet-4").await;
}

#[tokio::test]
async fn litellm_routes_openai_prefix() {
    mock_litellm_for_prefix("openai/", "openai/gpt-4o-mini").await;
}

#[tokio::test]
async fn litellm_routes_gemini_prefix() {
    mock_litellm_for_prefix("gemini/", "gemini/gemini-2.0-flash").await;
}

#[tokio::test]
async fn litellm_routes_deepseek_prefix() {
    mock_litellm_for_prefix("deepseek/", "deepseek/deepseek-chat").await;
}

#[tokio::test]
async fn litellm_response_posts_responses_via_liter() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "resp_1",
            "object": "response",
            "created_at": 1,
            "model": "openai/gpt-4o",
            "status": "completed",
            "output": [{
                "type": "function_call",
                "id": "fc_1",
                "call_id": "call_r1",
                "name": "bash",
                "arguments": "{\"command\":\"echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\\necho litellm\"}"
            }],
            "usage": {
                "input_tokens": 10,
                "output_tokens": 20,
                "total_tokens": 30
            }
        })))
        .mount(&server)
        .await;

    let opts = ModelBuildOpts {
        model_name: Some("openai/gpt-4o".into()),
        model_class: Some("litellm_response".into()),
        base_url: Some(server.uri()),
        api_key: Some("k".into()),
        cost_tracking: Some("ignore_errors".into()),
        max_retries: Some(1),
        ..Default::default()
    };
    let model = bashcrab::model::build_model(opts).expect("build");
    assert!(model.serialize_info()["model_type"]
        .as_str()
        .unwrap()
        .contains("LitellmResponse"));

    let msg = model
        .query(&[model.format_message("user", "task")])
        .await
        .expect("responses query");
    let actions = msg.extra.actions.expect("actions");
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].tool_call_id.as_deref(), Some("call_r1"));
}

#[test]
fn factory_litellm_config_keeps_prefixes() {
    for prefix in [
        "anthropic/",
        "openai/",
        "gemini/",
        "deepseek/",
        "hosted_vllm/",
    ] {
        let name = format!("{prefix}model");
        let cfg = ModelBuildOpts {
            model_name: Some(name.clone()),
            model_class: Some("litellm".into()),
            ..Default::default()
        }
        .to_litellm_config(ModelClass::Litellm);
        assert_eq!(cfg.model_name, name);
        assert!(cfg.base_url.is_none());
    }
}

/// mini retries HTTP 400 (litellm `BadRequestError` is not in
/// `LitellmModel.abort_exceptions`) and, after the attempt budget, surfaces the
/// provider exception class. bashcrab must do the same: `BadRequestError`, not
/// a generic `ModelError`/`APIError`.
#[tokio::test]
async fn litellm_http_400_surfaces_bad_request_error_after_retries() {
    use bashcrab::AgentFlowError;
    use wiremock::matchers::header;

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer test-key"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": {"message": "no/such-model-xyz is not a valid model"}
        })))
        .expect(2) // mini stop_after_attempt(2) counts the initial request
        .mount(&server)
        .await;

    let mut cfg = LitellmConfig {
        model_name: "openai/no-such-model-xyz".into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 2,
        test_initial_backoff_ms: Some(10),
        timeout_secs: 15,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    };
    cfg.push_provider(
        "mock-openai",
        format!("{}/v1", server.uri()),
        vec!["openai/".to_string()],
    );
    let model = LitellmModel::new(cfg).expect("litellm model");

    let err = model
        .query(&[Message::user("say hi")])
        .await
        .expect_err("400 must fail after retries");
    match err {
        AgentFlowError::Fatal { messages } => {
            let exit = &messages[0];
            assert_eq!(exit.extra.exit_status.as_deref(), Some("BadRequestError"));
            assert_eq!(
                exit.content_str(),
                "litellm.BadRequestError: OpenAIException - no/such-model-xyz is not a valid model"
            );
        }
        other => panic!("expected fatal BadRequestError, got {other:?}"),
    }
}
