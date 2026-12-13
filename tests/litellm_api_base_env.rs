//! Regression coverage for provider keys with `model_kwargs.api_base` (issues
//! #20/#34), the Anthropic bare-origin Messages path (issue #26), and standalone
//! `custom_llm_provider` routing.
//!
//! The fixture child is a separate process so the synthetic provider keys cannot
//! race with other tests in this binary. Every request goes to a loopback wiremock.

use bashcrab::model::{ActionMode, CostTracking, LitellmConfig, LitellmModel, Message, Model};
use bashcrab::AgentFlowError;
use serde_json::json;
use std::process::Output;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const CHILD_MARKER: &str = "BASHCRAB_D20_ENV_CHILD";
const CHILD_KIND: &str = "BASHCRAB_D20_ENV_KIND";
const CHILD_BASE: &str = "BASHCRAB_D20_ENV_BASE";
const OPENAI_ENV_KEY: &str = "synthetic-openai-env-key";
const ANTHROPIC_ENV_KEY: &str = "synthetic-anthropic-env-key";
const OPENROUTER_ENV_KEY: &str = "synthetic-openrouter-env-key";
const EXPLICIT_OPENROUTER_KEY: &str = "synthetic-explicit-openrouter-key";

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

fn anthropic_toolcall_body() -> serde_json::Value {
    json!({
        "id": "msg_test",
        "type": "message",
        "role": "assistant",
        "model": "claude-sonnet-4",
        "content": [{
            "type": "tool_use",
            "id": "toolu_1",
            "name": "bash",
            "input": {
                "command": "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho anthropic"
            }
        }],
        "stop_reason": "tool_use",
        "stop_sequence": null,
        "usage": {
            "input_tokens": 10,
            "output_tokens": 20
        }
    })
}

async fn child(kind: &str, base: &str) -> Output {
    tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "d20_provider_env_subprocess_fixture",
            "--nocapture",
        ])
        .env_clear()
        .env(CHILD_MARKER, "1")
        .env(CHILD_KIND, kind)
        .env(CHILD_BASE, base)
        .env("OPENAI_API_KEY", OPENAI_ENV_KEY)
        .env("ANTHROPIC_API_KEY", ANTHROPIC_ENV_KEY)
        .env("DEEPSEEK_API_KEY", "synthetic-unrelated-deepseek-key")
        .env("OPENROUTER_API_KEY", OPENROUTER_ENV_KEY)
        // Any host not listed in NO_PROXY (i.e. any unintended provider) is
        // forced through a closed loopback port, so it can never be reached.
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .output()
        .await
        .expect("run isolated fixture")
}

fn cfg_model_name(kind: &str) -> &'static str {
    if kind == "openrouter-override-different-prefix" {
        "anthropic/claude-3.5-sonnet"
    } else {
        "openai/gpt-4o"
    }
}

fn assert_child_ok(output: &Output) {
    assert!(
        output.status.success(),
        "fixture failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Child-only fixture. The parent passes the loopback base and the scenario in
/// the environment; all real assertions about the wire request live in the
/// parent, where wiremock records them.
#[test]
fn d20_provider_env_subprocess_fixture() {
    if std::env::var_os(CHILD_MARKER).is_none() {
        return;
    }
    let kind = std::env::var(CHILD_KIND).expect("fixture scenario");
    let base = std::env::var(CHILD_BASE).expect("fixture base");
    let runtime = tokio::runtime::Runtime::new().expect("fixture runtime");
    runtime.block_on(async {
        let mut cfg = LitellmConfig {
            model_name: match kind.as_str() {
                "anthropic" | "anthropic-bare" | "anthropic-explicit" => {
                    "anthropic/claude-sonnet-4".into()
                }
                "openrouter-override-different-prefix" => "anthropic/claude-3.5-sonnet".into(),
                _ => "openai/gpt-4o".into(),
            },
            cost_tracking: CostTracking::IgnoreErrors,
            max_retries: 1,
            timeout_secs: 15,
            action_mode: ActionMode::ToolCalling,
            ..Default::default()
        };
        match kind.as_str() {
            "anthropic" => {
                cfg.model_kwargs
                    .insert("api_base".into(), json!(format!("{base}/v1")));
            }
            "anthropic-bare" => {
                cfg.model_kwargs.insert("api_base".into(), json!(base));
            }
            "anthropic-explicit" => {
                cfg.model_kwargs
                    .insert("api_base".into(), json!(format!("{base}/v1")));
                cfg.model_kwargs
                    .insert("api_key".into(), json!("synthetic-explicit-key"));
            }
            "openai" => {
                cfg.model_kwargs
                    .insert("api_base".into(), json!(format!("{base}/v1")));
            }
            "openai-explicit" => {
                cfg.model_kwargs
                    .insert("api_base".into(), json!(format!("{base}/v1")));
                cfg.model_kwargs
                    .insert("api_key".into(), json!("synthetic-explicit-key"));
            }
            "custom-provider" => {
                cfg.push_provider(
                    "custom-openai",
                    format!("{base}/v1"),
                    vec!["openai/".into()],
                );
            }
            "custom-provider-override" => {
                cfg.model_kwargs
                    .insert("api_base".into(), json!(format!("{base}/v1")));
                cfg.model_kwargs
                    .insert("custom_llm_provider".into(), json!("custom"));
            }
            "openrouter-override" | "openrouter-override-different-prefix" => {
                // No api_base: the override must synthesize the OpenRouter env
                // base, and the model prefix must not select its built-in host.
                std::env::set_var("OPENROUTER_API_BASE", format!("{base}/v1"));
                cfg.model_kwargs
                    .insert("custom_llm_provider".into(), json!("openrouter"));
            }
            "openrouter-override-explicit-key" => {
                std::env::set_var("OPENROUTER_API_BASE", format!("{base}/v1"));
                cfg.model_kwargs
                    .insert("custom_llm_provider".into(), json!("openrouter"));
                cfg.model_kwargs
                    .insert("api_key".into(), json!(EXPLICIT_OPENROUTER_KEY));
            }
            "custom-override-no-base" => {
                std::env::remove_var("OPENROUTER_API_BASE");
                cfg.model_kwargs
                    .insert("custom_llm_provider".into(), json!("custom"));
            }
            "unsupported-override-no-base" => {
                std::env::remove_var("OPENROUTER_API_BASE");
                cfg.model_kwargs
                    .insert("custom_llm_provider".into(), json!("deepseek"));
            }
            other => panic!("unknown fixture scenario {other}"),
        }
        let model = LitellmModel::new(cfg).expect("litellm model");
        if kind.starts_with("openrouter-override") {
            // The route is resolved only inside liter-llm's client; the original
            // config must remain what trajectory serialization exposes.
            let info = model.serialize_info();
            assert_eq!(
                info["model"]["model_kwargs"]["custom_llm_provider"],
                json!("openrouter")
            );
            assert_eq!(info["model"]["model_name"], json!(cfg_model_name(&kind)));
            assert!(
                model.config().base_url.is_none(),
                "override must not leak into config"
            );
        }
        let result = model.query(&[Message::user("run a command")]).await;
        // The Anthropic transform is not what these regressions assert; the
        // parent's wiremock matchers own the path/header check. The custom
        // override cases must complete, because their responder rejects any
        // leaked built-in credential with a non-success status.
        match kind.as_str() {
            "anthropic" | "anthropic-bare" | "anthropic-explicit" => {}
            "custom-override-no-base" => match result {
                Err(AgentFlowError::Fatal { messages }) => {
                    assert_eq!(
                        messages[0].extra.exit_status.as_deref(),
                        Some("APIConnectionError")
                    );
                    assert!(messages[0].content_str().contains("api_base not set"));
                }
                other => panic!("expected pre-network APIConnectionError, got {other:?}"),
            },
            "unsupported-override-no-base" => match result {
                Err(AgentFlowError::Fatal { messages }) => {
                    assert_eq!(
                        messages[0].extra.exit_status.as_deref(),
                        Some("BadRequestError")
                    );
                    assert!(messages[0]
                        .content_str()
                        .contains("custom_llm_provider=deepseek"));
                }
                other => panic!("expected clear pre-network routing failure, got {other:?}"),
            },
            _ => {
                result.expect("query reaches loopback fixture");
            }
        }
    });
}

#[tokio::test]
async fn d20_openai_api_base_sends_openai_env_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {OPENAI_ENV_KEY}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(toolcall_body(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho openai",
            "call_1",
        )))
        .expect(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let out = child("openai", &base).await;
    assert_child_ok(&out);
    server.verify().await;
}

#[tokio::test]
async fn d20_anthropic_api_base_sends_anthropic_env_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", ANTHROPIC_ENV_KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(anthropic_toolcall_body()))
        .expect(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let out = child("anthropic", &base).await;
    assert_child_ok(&out);
    server.verify().await;
}

/// #26 is separate from #20: Anthropic sends `x-api-key` today, but a bare
/// origin (`http://host:port`, no `/v1`) reaches `/messages` instead of
/// `/v1/messages`. Keep this assertion distinct so a credential fix cannot
/// silently cover the endpoint bug.
#[tokio::test]
async fn d26_anthropic_bare_origin_api_base_posts_v1_messages() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", ANTHROPIC_ENV_KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(anthropic_toolcall_body()))
        .expect(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let out = child("anthropic-bare", &base).await;
    assert_child_ok(&out);
    server.verify().await;
}

#[tokio::test]
async fn d20_explicit_api_key_wins_over_provider_env_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer synthetic-explicit-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(toolcall_body(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho explicit",
            "call_1",
        )))
        .expect(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let out = child("openai-explicit", &base).await;
    assert_child_ok(&out);
    server.verify().await;
}

#[tokio::test]
async fn d20_anthropic_explicit_api_key_wins_over_provider_env_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "synthetic-explicit-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(anthropic_toolcall_body()))
        .expect(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let out = child("anthropic-explicit", &base).await;
    assert_child_ok(&out);
    server.verify().await;
}

/// A custom provider claims the model before built-in routing, so none of the
/// unrelated provider keys may be attached to its request.
#[tokio::test]
async fn d20_custom_provider_override_gets_no_builtin_credentials() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(AuthFreeModel {
            inner: toolcall_body(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho custom",
                "call_1",
            ),
        })
        .expect(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let out = child("custom-provider", &base).await;
    assert_child_ok(&out);
    server.verify().await;
}

/// A generic `custom_llm_provider` override must not pick up the model-name
/// prefix's built-in credential and forward it to the override host.
#[tokio::test]
async fn d20_generic_custom_provider_override_gets_no_builtin_credentials() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(AuthFreeModel {
            inner: toolcall_body(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho custom",
                "call_1",
            ),
        })
        .expect(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let out = child("custom-provider-override", &base).await;
    assert_child_ok(&out);
    server.verify().await;
}

/// #34: a standalone `custom_llm_provider=openrouter` with no `api_base` uses
/// `OPENROUTER_API_BASE`, sends only the OpenRouter key, and keeps the model
/// prefix (`openai/…`) out of built-in OpenAI routing.
#[tokio::test]
async fn d34_openrouter_provider_without_base_uses_env_base_and_openrouter_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header(
            "authorization",
            format!("Bearer {OPENROUTER_ENV_KEY}"),
        ))
        .respond_with(ExpectedModel {
            model: "openai/gpt-4o",
            inner: toolcall_body(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho openrouter",
                "call_1",
            ),
        })
        .expect(1)
        .mount(&server)
        .await;

    let out = child("openrouter-override", &server.uri()).await;
    assert_child_ok(&out);
    server.verify().await;
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "exactly one loopback request");
    assert_eq!(requests[0].url.path(), "/v1/chat/completions");
}

/// #34: the override must follow an explicit non-OpenAI model prefix too; the
/// model id stays `anthropic/…` for OpenRouter instead of being rerouted to the
/// built-in Anthropic host.
#[tokio::test]
async fn d34_openrouter_override_with_different_model_prefix_stays_on_openrouter() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header(
            "authorization",
            format!("Bearer {OPENROUTER_ENV_KEY}"),
        ))
        .respond_with(ExpectedModel {
            model: "anthropic/claude-3.5-sonnet",
            inner: toolcall_body(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho different-prefix",
                "call_1",
            ),
        })
        .expect(1)
        .mount(&server)
        .await;

    let out = child("openrouter-override-different-prefix", &server.uri()).await;
    assert_child_ok(&out);
    server.verify().await;
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "exactly one loopback request");
    assert_eq!(requests[0].url.path(), "/v1/chat/completions");
}

/// Explicit `model_kwargs.api_key` wins over the OpenRouter env key, and the
/// env key is never sent to the override endpoint.
#[tokio::test]
async fn d34_openrouter_override_explicit_key_wins_over_env_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header(
            "authorization",
            format!("Bearer {EXPLICIT_OPENROUTER_KEY}"),
        ))
        .respond_with(ExpectedModel {
            model: "openai/gpt-4o",
            inner: toolcall_body(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho explicit-openrouter",
                "call_1",
            ),
        })
        .expect(1)
        .mount(&server)
        .await;

    let out = child("openrouter-override-explicit-key", &server.uri()).await;
    assert_child_ok(&out);
    server.verify().await;
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// `custom_llm_provider=custom` without `api_base` fails before any network I/O
/// with the upstream `APIConnectionError` class.
#[tokio::test]
async fn d34_custom_provider_without_base_fails_before_network() {
    let server = MockServer::start().await;
    let out = child("custom-override-no-base", &server.uri()).await;
    assert_child_ok(&out);
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "the missing-base failure must happen before any request"
    );
}

/// Other standalone overrides are not silently sent to the model prefix's
/// unrelated built-in endpoint; they fail clearly before network I/O.
#[tokio::test]
async fn d34_unsupported_override_without_base_fails_before_network() {
    let server = MockServer::start().await;
    let out = child("unsupported-override-no-base", &server.uri()).await;
    assert_child_ok(&out);
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "an unsupported override must not reach any endpoint"
    );
}

struct ExpectedModel {
    model: &'static str,
    inner: serde_json::Value,
}

impl Respond for ExpectedModel {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or(json!({}));
        assert_eq!(body.get("model").and_then(|v| v.as_str()), Some(self.model));
        assert!(
            !request.headers.contains_key("x-api-key"),
            "only the OpenRouter bearer credential may be sent"
        );
        ResponseTemplate::new(200).set_body_json(self.inner.clone())
    }
}

struct AuthFreeModel {
    inner: serde_json::Value,
}

impl Respond for AuthFreeModel {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if request.headers.contains_key("authorization")
            || request.headers.contains_key("x-api-key")
        {
            return ResponseTemplate::new(418).set_body_json(json!({
                "error": {"message": "a built-in provider credential was forwarded"}
            }));
        }
        ResponseTemplate::new(200).set_body_json(self.inner.clone())
    }
}
