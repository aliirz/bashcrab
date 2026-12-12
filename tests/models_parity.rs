//! G12 / G14 / G32 / G33 / G34 unit-style parity checks.

mod common;

use bashcrab::agent::{AgentConfig, DefaultAgent, InteractiveMode, PlainUi};
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{
    auto_cache_control_for_model, backoff_duration, build_model, expand_multimodal_content,
    retry_stop_after_attempt, set_cache_control, wait_exponential_secs, ActionMode, ApiStyle,
    CostTracking, DeterministicModel, Message, MessageContent, ModelBuildOpts, ModelClass,
    OpenRouterConfig, OpenRouterModel, ProviderKind,
};
use bashcrab::{Environment, Model};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn g12_message_content_string_or_blocks_roundtrip() {
    let text = Message::assistant("hello");
    let v = serde_json::to_value(&text).unwrap();
    assert_eq!(v["content"], "hello");
    let back: Message = serde_json::from_value(v).unwrap();
    assert!(matches!(back.content, Some(MessageContent::Text(_))));

    let blocks = Message {
        role: "user".into(),
        content: Some(MessageContent::Blocks(vec![
            json!({"type": "text", "text": "see "}),
            json!({"type": "image_url", "image_url": {"url": "https://x"}}),
        ])),
        extra: Default::default(),
        rest: Default::default(),
    };
    let v = serde_json::to_value(&blocks).unwrap();
    assert!(v["content"].is_array());
    let back: Message = serde_json::from_value(v).unwrap();
    assert!(matches!(back.content, Some(MessageContent::Blocks(_))));
    assert!(back.content_str().contains("see"));
}

#[test]
fn g12_replay_strips_extra_via_to_api_value() {
    let mut msg = Message::user("hi");
    msg.extra.cost = Some(1.0);
    msg.rest.insert("tool_calls".into(), json!([{"id": "c1"}]));
    let api = msg.to_api_value();
    assert!(api.get("extra").is_none());
    assert!(api.get("tool_calls").is_some());
    assert_eq!(api["content"], "hi");
}

#[test]
fn g14_format_message_expands_multimodal() {
    let opts = ModelBuildOpts {
        model_class: Some("openrouter".into()),
        multimodal_regex: Some("default".into()),
        cost_tracking: Some("ignore_errors".into()),
        api_key: Some("k".into()),
        ..Default::default()
    };
    let model = build_model(opts).unwrap();
    let msg = model.format_message(
        "user",
        "look <MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>https://ex/a.png</MSWEA_MULTIMODAL_CONTENT> end",
    );
    match msg.content {
        Some(MessageContent::Blocks(parts)) => {
            assert!(parts.iter().any(|p| p["type"] == "image_url"));
        }
        other => panic!("expected blocks, got {other:?}"),
    }
}

#[test]
fn g14_empty_regex_disables() {
    let msg = json!({"role":"user","content":"<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>u</MSWEA_MULTIMODAL_CONTENT>"});
    let out = expand_multimodal_content(msg.clone(), "").unwrap();
    assert_eq!(out, msg);
}

#[test]
fn g32_provider_classes_and_prefixes() {
    assert_eq!(
        ModelClass::parse(Some("portkey")).unwrap().provider(),
        ProviderKind::Portkey
    );
    assert_eq!(
        ModelClass::parse(Some("requesty")).unwrap().provider(),
        ProviderKind::Requesty
    );
    assert_eq!(
        ModelClass::parse(Some("litellm_response"))
            .unwrap()
            .api_style(),
        ApiStyle::Responses
    );
    // Provider-prefix model names pass through unchanged to liter-llm LitellmConfig.
    let cfg = ModelBuildOpts {
        model_name: Some("anthropic/claude-sonnet-4".into()),
        model_class: Some("litellm".into()),
        ..Default::default()
    }
    .to_litellm_config(ModelClass::Litellm);
    assert_eq!(cfg.model_name, "anthropic/claude-sonnet-4");
    assert!(cfg.base_url.is_none());
    assert_eq!(
        ModelClass::parse(Some("litellm")).unwrap().provider(),
        ProviderKind::Generic
    );

    for prefix in ["openai/", "gemini/", "deepseek/", "hosted_vllm/"] {
        let name = format!("{prefix}model");
        let cfg = ModelBuildOpts {
            model_name: Some(name.clone()),
            model_class: Some("litellm".into()),
            ..Default::default()
        }
        .to_litellm_config(ModelClass::Litellm);
        assert_eq!(cfg.model_name, name);
    }
}

#[tokio::test]
async fn d413_deterministic_raise_action_aborts() {
    let model = DeterministicModel::new(vec![json!({
        "role": "assistant",
        "content": "",
        "extra": {"actions": [{"raise": "boom-from-test"}]}
    })]);
    let err = model.query(&[]).await.unwrap_err();
    match err {
        bashcrab::AgentFlowError::Fatal { messages, .. } => {
            assert_eq!(
                messages[0].extra.exception_str.as_deref(),
                Some("boom-from-test")
            );
            assert_eq!(messages[0].extra.exit_status.as_deref(), Some("TestRaise"));
        }
        other => panic!("expected Fatal, got {other:?}"),
    }
}

#[test]
fn g33_deterministic_and_interleaving_classes() {
    assert_eq!(
        ModelClass::parse(Some("deterministic")).unwrap(),
        ModelClass::Deterministic
    );
    assert_eq!(
        ModelClass::parse(Some("roulette")).unwrap(),
        ModelClass::Roulette
    );
    assert_eq!(
        ModelClass::parse(Some("interleaving")).unwrap(),
        ModelClass::Interleaving
    );
}

#[test]
fn g34_retry_defaults() {
    // Unset env → config default
    let n = retry_stop_after_attempt(10);
    assert!(n >= 1);
    assert_eq!(wait_exponential_secs(1), 4);
    assert_eq!(wait_exponential_secs(7), 60);
    assert_eq!(backoff_duration(1, 500), Duration::from_secs(4));
}

#[test]
fn g13_auto_cache_still_works() {
    assert_eq!(
        auto_cache_control_for_model("anthropic/claude-opus-4", None).as_deref(),
        Some("default_end")
    );
    let msgs = vec![
        json!({"role":"user","content":"a"}),
        json!({"role":"assistant","content":"b"}),
    ];
    let out = set_cache_control(msgs, Some("default_end")).unwrap();
    assert!(out[1]["content"][0].get("cache_control").is_some());
}

#[test]
fn action_mode_accepts_response_classes() {
    assert_eq!(
        ActionMode::from_model_class(Some("openrouter_response")).unwrap(),
        ActionMode::ToolCalling
    );
    assert_eq!(
        ActionMode::from_model_class(Some("portkey_response")).unwrap(),
        ActionMode::ToolCalling
    );
}

/// Align with parity-live #10: 400/422 must abort immediately (no retry spin).
#[tokio::test]
async fn g34_http_400_invalid_model_aborts_without_retry_spin() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(400).set_body_string(
                r#"{"error":{"message":"no/such-model-xyz is not a valid model"}}"#,
            ),
        )
        .expect(1) // must not retry
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "no/such-model-xyz".into(),
        base_url: server.uri(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 10,
        initial_backoff_ms: 50,
        timeout_secs: 5,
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
            mode: InteractiveMode::Yolo,
            whitelist_actions: vec![],
            confirm_exit: false,
            system_template: "sys".into(),
            instance_template: "{{task}}".into(),
            step_limit: 0,
            cost_limit: 0.0,
            wall_time_limit_seconds: 0,
            max_consecutive_format_errors: 3,
            output_path: None,
        },
        Box::new(PlainUi::yolo()),
    );
    let started = Instant::now();
    let error = agent
        .run("say hi")
        .await
        .expect_err("uncaught errors propagate after saving");
    assert!(!error.to_string().is_empty());
    let result = agent.trajectory();
    assert!(
        started.elapsed().as_secs_f64() < 5.0,
        "400 must fail fast; took {:?}",
        started.elapsed()
    );
    let status = result.info.exit_status.as_str();
    let sub = result.info.submission.clone();
    assert!(
        status == "ModelError"
            || sub.contains("ClientError")
            || sub.contains("400")
            || status.contains("400"),
        "unexpected status={status} submission={sub}"
    );
}

#[tokio::test]
async fn g34_http_408_is_retryable_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(408).set_body_string("timeout"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(common::toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho ok",
            "call_ok",
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: server.uri(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 5,
        initial_backoff_ms: 20,
        timeout_secs: 15,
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
            mode: InteractiveMode::Yolo,
            whitelist_actions: vec![],
            confirm_exit: false,
            system_template: "sys".into(),
            instance_template: "{{task}}".into(),
            step_limit: 10,
            cost_limit: 5.0,
            wall_time_limit_seconds: 0,
            max_consecutive_format_errors: 3,
            output_path: None,
        },
        Box::new(PlainUi::yolo()),
    );
    let result = agent.run("task").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
}
