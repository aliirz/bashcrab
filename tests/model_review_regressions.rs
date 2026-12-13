//! Model failures observable by the agent, compared with mini 04d809c.
use bashcrab::model::{
    CostTracking, LitellmConfig, LitellmModel, Message, Model, OpenRouterConfig, OpenRouterModel,
    ProviderKind,
};
use serde_json::{json, Value};
use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

#[test]
fn both_portkey_constructors_require_key_before_creating_a_trajectory() {
    for class in ["portkey", "portkey_response"] {
        let tmp = tempfile::tempdir().unwrap();
        let traj = tmp.path().join("traj.json");
        assert_cmd::Command::cargo_bin("bashcrab").unwrap().env_clear().env("HOME",tmp.path()).env("MSWEA_CONFIGURED","1").env("MSWEA_SILENT_STARTUP","1").args(["--model-class",class,"-m","test","-t","task","-o"]).arg(&traj).assert().code(1).stderr(predicates::str::contains("ValueError: Portkey API key is required. Set it via the PORTKEY_API_KEY environment variable. You can permanently set it with `bashcrab-extra config set PORTKEY_API_KEY YOUR_KEY`."));
        assert!(!traj.exists());
    }
}

#[tokio::test]
async fn auth_hints_follow_model_class_for_chat_text_and_responses() {
    for (class, kind, hint) in [
        (
            "openrouter",
            "OpenRouterAuthenticationError",
            "OPENROUTER_API_KEY YOUR_KEY",
        ),
        (
            "openrouter_textbased",
            "OpenRouterAuthenticationError",
            "OPENROUTER_API_KEY YOUR_KEY",
        ),
        (
            "openrouter_response",
            "OpenRouterAuthenticationError",
            "OPENROUTER_API_KEY YOUR_KEY",
        ),
        ("litellm", "AuthenticationError", "KEY VALUE"),
        ("litellm_textbased", "AuthenticationError", "KEY VALUE"),
        ("litellm_response", "AuthenticationError", "KEY VALUE"),
    ] {
        let server = endpoint(401, json!({"error":{"message":"fixture invalid"}}), 1).await;
        let m = bashcrab::model::build_model(bashcrab::model::ModelBuildOpts {
            model_class: Some(class.into()),
            model_name: Some("openai/gpt-4o".into()),
            base_url: Some(server.uri()),
            api_key: Some("fixture-secret".into()),
            max_retries: Some(2),
            ..Default::default()
        })
        .unwrap();
        let e = m.query(&[Message::user("task")]).await.unwrap_err();
        let msg = &e.messages()[0];
        assert_eq!(msg.extra.exit_status.as_deref(), Some(kind));
        assert!(
            msg.content_str().ends_with(&format!(
                "You can permanently set your API key with `bashcrab-extra config set {hint}`."
            )),
            "{class}: {}",
            msg.content_str()
        );
    }
}

#[tokio::test]
async fn missing_openai_key_retries_without_contacting_provider() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.json");
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_bashcrab"))
        .env_clear()
        .env("HOME", dir.path())
        .env("MSWEA_CONFIGURED", "true")
        .env("MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT", "2")
        .current_dir(dir.path())
        .args([
            "--agent-class",
            "default",
            "-t",
            "test",
            "-m",
            "openai/gpt-4o",
            "-c",
            "mini.yaml",
            "-c",
        ])
        .arg(format!("model.model_kwargs.api_base={}/v1", server.uri()))
        .arg("-o")
        .arg(&path)
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(server.received_requests().await.unwrap().is_empty());
    let d: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let expected = "litellm.InternalServerError: InternalServerError: OpenAIException - Missing credentials. Please pass an `api_key`, `workload_identity`, `admin_api_key`, or set the `OPENAI_API_KEY` or `OPENAI_ADMIN_KEY` environment variable.";
    assert_eq!(d["info"]["exit_status"], "InternalServerError");
    assert_eq!(
        d["messages"].as_array().unwrap().last().unwrap()["content"],
        expected
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!(
        "Retrying <unknown> in 4 seconds as it raised InternalServerError: {expected}."
    )));
}

async fn endpoint(code: u16, body: Value, attempts: u64) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(code).set_body_json(body))
        .expect(attempts)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn empty_choices_is_an_index_error_not_a_format_retry() {
    let s = endpoint(200,json!({"id":"fixture","object":"chat.completion","created":1,"model":"gpt-4o","choices":[]}),1).await;
    let m = LitellmModel::new(LitellmConfig {
        base_url: Some(s.uri()),
        api_key: Some("synthetic".into()),
        model_name: "openai/gpt-4o".into(),
        cost_tracking: CostTracking::IgnoreErrors,
        ..Default::default()
    })
    .unwrap();
    let e = m.query(&[Message::user("task")]).await.unwrap_err();
    let msg = &e.messages()[0];
    assert_eq!(msg.extra.exit_status.as_deref(), Some("IndexError"));
    assert_eq!(msg.content_str(), "list index out of range");
}

#[test]
fn openrouter_prefix_uses_explicit_model_kwarg() {
    let cfg = LitellmConfig {
        model_name: "openrouter/openai/gpt-4o".into(),
        model_kwargs: [("api_key".into(), json!("synthetic"))].into(),
        ..Default::default()
    };
    let m = LitellmModel::new(cfg).unwrap();
    assert!(m.config().api_key.as_deref() == Some("synthetic"));
}

#[tokio::test]
async fn requesty_failure_class_message_and_attempt_count_match_mini() {
    for (code, attempts, class, text) in [
        (401,1,"RequestyAuthenticationError","Authentication failed. You can permanently set your API key with `bashcrab-extra config set REQUESTY_API_KEY YOUR_KEY`."),
        (429,2,"RequestyRateLimitError","Rate limit exceeded"),
        (400,2,"RequestyAPIError","HTTP 400: {}"),
        (200,1,"RequestyAPIError","No cost information available from Requesty API for model test. Cost tracking is required but not provided by the API response."),
    ] {
        let s=endpoint(code,json!({}),attempts).await;
        let m=OpenRouterModel::new(OpenRouterConfig{provider:ProviderKind::Requesty,model_name:"test".into(), api_key:Some("synthetic".into()),base_url:s.uri(),max_retries:2,initial_backoff_ms:1,cost_tracking:CostTracking::IgnoreErrors,..Default::default()}).unwrap();
        let e=m.query(&[Message::user("task")]).await.unwrap_err(); let msg=&e.messages()[0];
        assert_eq!(msg.extra.exit_status.as_deref(),Some(class)); assert_eq!(msg.content_str(),text);
    }
}

#[tokio::test]
async fn openrouter_missing_usage_cost_message_matches_mini() {
    let s = endpoint(200, json!({}), 1).await;
    let m = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test".into(),
        api_key: Some("synthetic".into()),
        base_url: s.uri(),
        cost_tracking: CostTracking::Default,
        ..Default::default()
    })
    .unwrap();
    let e = m.query(&[Message::user("task")]).await.unwrap_err();
    let msg = &e.messages()[0];
    assert_eq!(msg.extra.exit_status.as_deref(), Some("RuntimeError"));
    assert_eq!(msg.content_str(),"No valid cost information available from OpenRouter API for model test: Usage {}, cost 0.0. Cost must be > 0.0. Set cost_tracking: 'ignore_errors' in your config file or export MSWEA_COST_TRACKING='ignore_errors' to ignore cost tracking errors (for example for free/local models), more information at https://klieret.short.gy/mini-local-models for more details. Still stuck? Please open a github issue at https://github.com/SWE-agent/mini-swe-agent/issues/new/choose!");
}

/// LiteLLM HTTP error classes must keep mini's full `<Class>: <Class>:
/// OpenAIException - <provider message>` wording. The provider's text is part
/// of the exit message, not just the outer class.
#[tokio::test]
async fn litellm_http_error_exit_messages_match_mini() {
    let cases = [
        (
            400,
            2,
            "BadRequestError",
            "bad model id",
            "litellm.BadRequestError: OpenAIException - bad model id",
        ),
        (
            401,
            1,
            "AuthenticationError",
            "invalid key",
            "litellm.AuthenticationError: AuthenticationError: OpenAIException - invalid key You can permanently set your API key with `bashcrab-extra config set KEY VALUE`.",
        ),
        (
            404,
            1,
            "NotFoundError",
            "model not found",
            "litellm.NotFoundError: NotFoundError: OpenAIException - model not found",
        ),
        (
            429,
            6,
            "RateLimitError",
            "slow down",
            "litellm.RateLimitError: RateLimitError: OpenAIException - slow down",
        ),
        (
            500,
            6,
            "InternalServerError",
            "boom",
            "litellm.InternalServerError: InternalServerError: OpenAIException - boom",
        ),
        (
            503,
            6,
            "ServiceUnavailableError",
            "unavailable",
            "litellm.ServiceUnavailableError: ServiceUnavailableError: OpenAIException - unavailable",
        ),
        (
            400,
            1,
            "ContextWindowExceededError",
            "This model's maximum context length is 8192 tokens",
            "litellm.ContextWindowExceededError: litellm.BadRequestError: ContextWindowExceededError: OpenAIException - This model's maximum context length is 8192 tokens",
        ),
    ];
    for (code, attempts, class, provider_message, expected) in cases {
        let server = endpoint(
            code,
            json!({"error":{"message": provider_message}}),
            attempts,
        )
        .await;
        let model = LitellmModel::new(LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            base_url: Some(server.uri()),
            api_key: Some("synthetic".into()),
            cost_tracking: CostTracking::IgnoreErrors,
            max_retries: 2,
            test_initial_backoff_ms: Some(1),
            ..Default::default()
        })
        .unwrap();
        let err = model
            .query(&[Message::user("task")])
            .await
            .expect_err("HTTP error must abort");
        let msg = &err.messages()[0];
        assert_eq!(msg.extra.exit_status.as_deref(), Some(class), "HTTP {code}");
        assert_eq!(msg.content_str(), expected, "HTTP {code}");
    }
}

#[tokio::test]
async fn openrouter_textbased_runtime_uses_provider_cost_and_omits_tools() {
    use wiremock::matchers::{header, path};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", "Bearer synthetic-textbased"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": "THOUGHT: run\n\n```mswea_bash_command\necho textbased-ok\n```"
                }
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 20, "total_tokens": 30, "cost": 0.000243}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let model = bashcrab::model::build_model(bashcrab::model::ModelBuildOpts {
        model_class: Some("openrouter_textbased".into()),
        model_name: Some("anthropic/claude-3.5-sonnet".into()),
        base_url: Some(server.uri()),
        api_key: Some("synthetic-textbased".into()),
        max_retries: Some(1),
        ..Default::default()
    })
    .unwrap();
    let message = model.query(&[Message::user("task")]).await.unwrap();
    let actions = message.extra.actions.as_ref().unwrap();
    assert_eq!(actions[0].command, "echo textbased-ok");
    assert!((message.extra.cost.unwrap() - 0.000243).abs() < f64::EPSILON);

    let requests = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert!(body.get("tools").is_none(), "textbased must not send tools");
    assert_eq!(body["usage"]["include"], true);
}

#[tokio::test]
async fn portkey_chat_and_responses_runtime_headers_and_cost() {
    use wiremock::matchers::{header, path};

    let chat = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("x-portkey-api-key", "synthetic-portkey"))
        .and(header("x-portkey-provider", "openai"))
        .and(header("authorization", "Bearer synthetic-portkey"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call-portkey",
                        "type": "function",
                        "function": {"name": "bash", "arguments": "{\"command\":\"echo portkey-chat\"}"}
                    }]
                }
            }],
            "usage": {"cost": 0.002}
        })))
        .expect(1)
        .mount(&chat)
        .await;
    let chat_model = bashcrab::model::build_model(bashcrab::model::ModelBuildOpts {
        model_class: Some("portkey".into()),
        model_name: Some("gpt-4o".into()),
        base_url: Some(chat.uri()),
        api_key: Some("synthetic-portkey".into()),
        portkey_provider: Some("openai".into()),
        max_retries: Some(1),
        ..Default::default()
    })
    .unwrap();
    let chat_message = chat_model.query(&[Message::user("task")]).await.unwrap();
    assert_eq!(
        chat_message.extra.actions.as_ref().unwrap()[0].command,
        "echo portkey-chat"
    );
    assert!((chat_message.extra.cost.unwrap() - 0.002).abs() < f64::EPSILON);

    let responses = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .and(header("x-portkey-api-key", "synthetic-portkey"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "resp_portkey",
            "status": "completed",
            "output": [{
                "type": "function_call",
                "call_id": "call-portkey-response",
                "name": "bash",
                "arguments": "{\"command\":\"echo portkey-response\"}"
            }],
            "usage": {"cost": 0.003}
        })))
        .expect(1)
        .mount(&responses)
        .await;
    let response_model = bashcrab::model::build_model(bashcrab::model::ModelBuildOpts {
        model_class: Some("portkey_response".into()),
        model_name: Some("gpt-5-mini".into()),
        base_url: Some(responses.uri()),
        api_key: Some("synthetic-portkey".into()),
        max_retries: Some(1),
        ..Default::default()
    })
    .unwrap();
    let response_message = response_model
        .query(&[Message::user("task")])
        .await
        .unwrap();
    assert_eq!(
        response_message.extra.actions.as_ref().unwrap()[0].command,
        "echo portkey-response"
    );
    assert!((response_message.extra.cost.unwrap() - 0.003).abs() < f64::EPSILON);
}

/// Mini `PortkeyModel` / `PortkeyResponseAPIModel` use the real `portkey_ai`
/// SDK. Its status errors are `openai`-vendored exception classes, are not in
/// mini's Portkey abort list (`KeyboardInterrupt, TypeError, ValueError`), and
/// it retries 5xx internally once. This test pins the resulting class, message
/// and HTTP attempt count for both API styles.
#[tokio::test]
async fn portkey_http_errors_match_sdk_classes_messages_and_retries() {
    use bashcrab::model::{ActionMode, ApiStyle};

    let body = json!({"error": {"message": "fixture invalid"}});
    for style in [ApiStyle::ChatCompletions, ApiStyle::Responses] {
        for (code, class) in [
            (400u16, "BadRequestError"),
            (401, "AuthenticationError"),
            (403, "PermissionDeniedError"),
            (404, "NotFoundError"),
            (409, "ConflictError"),
            (418, "APIStatusError"),
            (422, "UnprocessableEntityError"),
            (429, "RateLimitError"),
            (500, "InternalServerError"),
        ] {
            let server = MockServer::start().await;
            // The SDK makes one immediate inner retry for 5xx; tenacity then
            // makes the second outer attempt. Other statuses get only the two
            // tenacity attempts because the SDK does not retry them.
            let expected = if code >= 500 { 4 } else { 2 };
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(code).set_body_json(body.clone()))
                .expect(expected)
                .mount(&server)
                .await;

            let model = OpenRouterModel::new(OpenRouterConfig {
                model_name: "gpt-4o".into(),
                base_url: server.uri(),
                api_key: Some("synthetic-portkey".into()),
                provider: ProviderKind::Portkey,
                api_style: style,
                action_mode: ActionMode::ToolCalling,
                cost_tracking: CostTracking::IgnoreErrors,
                max_retries: 2,
                initial_backoff_ms: 0,
                ..Default::default()
            })
            .unwrap();
            let err = match model.query(&[Message::user("task")]).await {
                Ok(_) => panic!("{style:?} {code} unexpectedly succeeded"),
                Err(err) => err,
            };
            let msg = &err.messages()[0];
            assert_eq!(
                msg.extra.exit_status.as_deref(),
                Some(class),
                "{style:?} {code} exit_status"
            );
            assert_eq!(
                msg.content_str(),
                format!("Error code: {code} - {{'error': {{'message': 'fixture invalid'}}}}"),
                "{style:?} {code} message"
            );
            server.verify().await;
        }
    }
}

/// The saved trajectory must carry the SDK class/message, not Bashcrab's native
/// OpenRouter error mapping, for a real CLI run against a loopback Portkey mock.
#[tokio::test]
async fn portkey_cli_saves_sdk_authentication_failure_in_trajectory() {
    use wiremock::matchers::path;

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({"error": {"message": "fixture invalid"}})),
        )
        .expect(2)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let traj = dir.path().join("run.json");
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_bashcrab"))
        .env_clear()
        .env("HOME", dir.path())
        .env("MSWEA_CONFIGURED", "true")
        .env("MSWEA_SILENT_STARTUP", "true")
        .env("PORTKEY_API_KEY", "synthetic-portkey")
        .current_dir(dir.path())
        .args([
            "--model-class",
            "portkey",
            "-m",
            "gpt-4o",
            "--base-url",
            &server.uri(),
            "-c",
            "model.max_retries=2",
            "-t",
            "task",
            "-o",
        ])
        .arg(&traj)
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(
        "Retrying <unknown> in 4 seconds as it raised AuthenticationError: \
         Error code: 401 - {'error': {'message': 'fixture invalid'}}."
    ));
    let d: Value = serde_json::from_slice(&std::fs::read(&traj).unwrap()).unwrap();
    assert_eq!(d["info"]["exit_status"], "AuthenticationError");
    let last = d["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(
        last["content"],
        "Error code: 401 - {'error': {'message': 'fixture invalid'}}"
    );
    assert_eq!(last["extra"]["exit_status"], "AuthenticationError");
    server.verify().await;
}
