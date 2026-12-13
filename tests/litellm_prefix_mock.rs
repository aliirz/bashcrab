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

/// OpenAI under litellm has the OpenAI SDK's default `max_retries=2`, so each
/// outer tenacity attempt makes three HTTP requests for transient 429/5xx.
/// `STOP_AFTER_ATTEMPT=2` therefore reaches the mock six times (mini parity).
#[tokio::test]
async fn litellm_openai_429_makes_three_inner_http_requests_per_attempt() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "0")
                .set_body_string("slow down"),
        )
        .expect(6)
        .mount(&server)
        .await;

    let mut cfg = LitellmConfig {
        model_name: "openai/gpt-4o".into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 2,
        test_initial_backoff_ms: Some(1),
        timeout_secs: 15,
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
        .expect_err("429 must fail after outer attempts");
    assert_eq!(
        err.messages()[0].extra.exit_status.as_deref(),
        Some("RateLimitError")
    );
    server.verify().await;
}

const RETRY_LOG_CHILD: &str = "BASHCRAB_RETRY_LOG_CHILD";
const RETRY_LOG_BASE: &str = "BASHCRAB_RETRY_LOG_BASE";

/// Child-only fixture: emits the retry warning through the real binary path.
#[test]
fn retry_warning_child_fixture() {
    if std::env::var_os(RETRY_LOG_CHILD).is_none() {
        return;
    }
    let base = std::env::var(RETRY_LOG_BASE).expect("fixture base");
    let runtime = tokio::runtime::Runtime::new().expect("fixture runtime");
    runtime.block_on(async {
        let model = LitellmModel::new(LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            base_url: Some(format!("{base}/v1")),
            api_key: Some("synthetic".into()),
            cost_tracking: CostTracking::IgnoreErrors,
            max_retries: 2,
            test_initial_backoff_ms: Some(1),
            timeout_secs: 15,
            ..Default::default()
        })
        .expect("litellm model");
        model
            .query(&[Message::user("say hi")])
            .await
            .expect_err("fixture must fail");
    });
}

#[tokio::test]
async fn litellm_retry_warning_matches_tenacity_without_ansi() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": {"message": "fixture bad"}
        })))
        .expect(2)
        .mount(&server)
        .await;

    let output = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "retry_warning_child_fixture", "--nocapture"])
        .env_clear()
        .env(RETRY_LOG_CHILD, "1")
        .env(RETRY_LOG_BASE, server.uri())
        .output()
        .await
        .expect("run retry warning fixture");
    assert!(
        output.status.success(),
        "fixture failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warning = stderr
        .lines()
        .find(|line| line.starts_with("Retrying <unknown>"))
        .unwrap_or_else(|| panic!("missing retry warning in stderr:\n{stderr}"));
    assert_eq!(
        warning,
        "Retrying <unknown> in 0.001 seconds as it raised BadRequestError: litellm.BadRequestError: OpenAIException - fixture bad."
    );
    assert!(
        !warning.contains('\u{1b}'),
        "warning contains ANSI: {warning:?}"
    );
    server.verify().await;
}

/// D286: mini's litellm resolves a provider from the model name and raises a
/// pre-request `BadRequestError` when a bare name names none. An `api_base`
/// alone must not turn an unknown name into OpenAI-compatible routing.
#[tokio::test]
async fn d286_unknown_bare_model_raises_bad_request_before_network() {
    use bashcrab::AgentFlowError;

    let server = MockServer::start().await;
    let mut cfg = LitellmConfig {
        model_name: "okNP1".into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 1,
        test_initial_backoff_ms: Some(1),
        timeout_secs: 15,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    };
    cfg.model_kwargs
        .insert("api_base".into(), json!(format!("{}/v1", server.uri())));
    let model = LitellmModel::new(cfg).expect("litellm model");

    let err = model
        .query(&[Message::user("run a command")])
        .await
        .expect_err("unknown bare model must fail");
    match err {
        AgentFlowError::Fatal { messages } => {
            let exit = &messages[0];
            assert_eq!(exit.extra.exit_status.as_deref(), Some("BadRequestError"));
            assert_eq!(
                exit.content_str(),
                "litellm.BadRequestError: LLM Provider NOT provided. Pass in the LLM provider you are trying to call. You passed model=okNP1\n Pass model as E.g. For 'Huggingface' inference endpoints pass in `completion(model='huggingface/starcoder',..)` Learn more: https://docs.litellm.ai/docs/providers"
            );
        }
        other => panic!("expected fatal BadRequestError, got {other:?}"),
    }
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "provider validation must happen before the request"
    );
    let info = model.serialize_info();
    assert_eq!(info["model"]["model_name"], "okNP1");
    assert_eq!(
        info["model"]["model_kwargs"]["api_base"],
        json!(format!("{}/v1", server.uri()))
    );
}

/// Provider-looking typos are not family inference. litellm only knows these
/// names by exact model-set membership, so none may reach the loopback host.
#[tokio::test]
async fn d286_mistyped_provider_looking_bare_names_never_send() {
    use bashcrab::AgentFlowError;

    let server = MockServer::start().await;
    for name in [
        "gpt-unknownfixture",
        "claude-unknownfixture",
        "deepseek-chat",
        "o3-not-a-model",
        "gemini-unknownfixture",
        "command-unknownfixture",
        "text-embedding-unknownfixture",
        "north-unknownfixture",
    ] {
        let mut cfg = LitellmConfig {
            model_name: name.into(),
            api_key: Some("test-key".into()),
            cost_tracking: CostTracking::IgnoreErrors,
            max_retries: 1,
            test_initial_backoff_ms: Some(1),
            timeout_secs: 15,
            action_mode: ActionMode::ToolCalling,
            ..Default::default()
        };
        cfg.model_kwargs
            .insert("api_base".into(), json!(format!("{}/v1", server.uri())));
        let model = LitellmModel::new(cfg).expect("litellm model");

        match model.query(&[Message::user("run a command")]).await {
            Err(AgentFlowError::Fatal { messages }) => {
                let exit = &messages[0];
                assert_eq!(exit.extra.exit_status.as_deref(), Some("BadRequestError"));
                assert!(
                    exit.content_str()
                        .contains(&format!("You passed model={name}\n")),
                    "unexpected message for {name}: {}",
                    exit.content_str()
                );
            }
            other => panic!("expected fatal BadRequestError for {name}, got {other:?}"),
        }
    }
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "typoed bare names must fail before the request"
    );
}

/// A bare model name litellm can infer (`gpt-4o` -> OpenAI) keeps routing to
/// the configured OpenAI-compatible `api_base`.
#[tokio::test]
async fn d286_legitimate_inferred_bare_model_still_routes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(toolcall_body(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho bare",
            "call_1",
        )))
        .expect(1)
        .mount(&server)
        .await;

    let mut cfg = LitellmConfig {
        model_name: "gpt-4o".into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 1,
        timeout_secs: 15,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    };
    cfg.model_kwargs
        .insert("api_base".into(), json!(format!("{}/v1", server.uri())));
    let model = LitellmModel::new(cfg).expect("litellm model");
    model
        .query(&[Message::user("run a command")])
        .await
        .expect("inferred bare model");
    server.verify().await;
}

/// An explicit provider in `model_kwargs` makes even an otherwise unknown bare
/// name routable, matching litellm's `custom_llm_provider` contract.
#[tokio::test]
async fn d286_explicit_provider_allows_unknown_bare_model() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(toolcall_body(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho explicit",
            "call_1",
        )))
        .expect(1)
        .mount(&server)
        .await;

    let mut cfg = LitellmConfig {
        model_name: "okNP1".into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 1,
        timeout_secs: 15,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    };
    cfg.model_kwargs
        .insert("api_base".into(), json!(format!("{}/v1", server.uri())));
    cfg.model_kwargs
        .insert("custom_llm_provider".into(), json!("openai"));
    let model = LitellmModel::new(cfg).expect("litellm model");
    model
        .query(&[Message::user("run a command")])
        .await
        .expect("explicit provider");
    server.verify().await;
}

/// A registered bare model with a known `litellm_provider` joins provider
/// inference (mini's `register_model` -> `add_known_models`) and uses the
/// registry's token prices for its local gateway.
#[tokio::test]
async fn d286_registered_bare_model_with_pricing_routes() {
    use std::io::Write;

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(toolcall_body(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho local",
            "call_1",
        )))
        .expect(1)
        .mount(&server)
        .await;

    let mut registry = tempfile::NamedTempFile::new().expect("registry file");
    write!(
        registry,
        r#"{{"d286-local-gateway-model":{{"litellm_provider":"openai","input_cost_per_token":1e-6,"output_cost_per_token":2e-6}}}}"#
    )
    .expect("write registry");
    let mut cfg = LitellmConfig {
        model_name: "d286-local-gateway-model".into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::Default,
        max_retries: 1,
        timeout_secs: 15,
        action_mode: ActionMode::ToolCalling,
        litellm_model_registry: Some(registry.path().to_path_buf()),
        ..Default::default()
    };
    cfg.model_kwargs
        .insert("api_base".into(), json!(format!("{}/v1", server.uri())));
    let model = LitellmModel::new(cfg).expect("litellm model");
    let message = model
        .query(&[Message::user("run a command")])
        .await
        .expect("registered bare model");
    let cost = message.extra.cost.expect("cost");
    assert!(
        (cost - (10.0 * 1e-6 + 20.0 * 2e-6)).abs() < 1e-12,
        "cost {cost}"
    );
    assert_eq!(
        model.serialize_info()["model"]["model_name"],
        "d286-local-gateway-model"
    );
    server.verify().await;
}
