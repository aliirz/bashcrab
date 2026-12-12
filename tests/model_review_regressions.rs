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
