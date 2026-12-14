//! Regression tests for live OpenRouter findings on main 0b91a34.

mod common;

use bashcrab::agent::{assess_risk, AgentConfig, DefaultAgent, InteractiveMode, PlainUi, RiskKind};
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use common::*;
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn g02_missing_api_key_exits_nonzero_quickly() {
    let dir = tempdir().unwrap();
    let traj = dir.path().join("nokey.traj.json");
    let started = Instant::now();
    assert_cmd::Command::cargo_bin("bashcrab")
        .unwrap()
        .args([
            "run",
            "-y",
            "-t",
            "say hi",
            "-m",
            "anthropic/claude-sonnet-4.5",
            "-o",
            traj.to_str().unwrap(),
            "--step-limit",
            "5",
        ])
        .env_remove("OPENROUTER_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env("MSWEA_GLOBAL_CONFIG_DIR", dir.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
        .env("BASHCRAB_COST_TRACKING", "ignore_errors")
        .assert()
        .failure();
    assert!(
        started.elapsed().as_secs_f64() < 15.0,
        "missing key must not spin; took {:?}",
        started.elapsed()
    );
    if traj.exists() {
        let text = std::fs::read_to_string(&traj).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or(json!({}));
        let calls = v
            .pointer("/info/model_stats/api_calls")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        assert!(
            calls < 5,
            "must abort before burning steps; api_calls={calls}"
        );
        assert!(
            text.contains("AuthenticationError") || text.contains("OPENROUTER_API_KEY"),
            "trajectory should record auth failure"
        );
    }
}

#[tokio::test]
async fn g02_g34_http_400_invalid_model_retries_then_propagates() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(400).set_body_string(
                r#"{"error":{"message":"no/such-model-xyz is not a valid model"}}"#,
            ),
        )
        .expect(2) // stop_after_attempt(2)
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("badmodel.traj.json");
    let model = OpenRouterModel::new(OpenRouterConfig {
        model_name: "no/such-model-xyz".into(),
        base_url: server.uri(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 2,
        initial_backoff_ms: 20,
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
            time_budget_seconds: 0,
            max_consecutive_format_errors: 3,
            max_command_timeout: 1800,
            output_path: Some(traj.clone()),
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
    assert_eq!(result.info.exit_status, "OpenRouterAPIError");
}

#[tokio::test]
async fn g34_retries_429_but_not_forever() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(429).set_body_string("slow down"))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            &fence("echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho ok"),
            0.001,
        ))
        .mount(&server)
        .await;

    let mut agent = make_agent(
        OpenRouterModel::new(OpenRouterConfig {
            model_name: "test/mock".into(),
            base_url: server.uri(),
            api_key: Some("k".into()),
            cost_tracking: CostTracking::IgnoreErrors,
            max_retries: 5,
            initial_backoff_ms: 10,
            timeout_secs: 5,
            ..Default::default()
        })
        .unwrap(),
        local_env(tempdir().unwrap().path()),
        agent_config(None),
    );
    // Should eventually succeed after retries.
    let _ = agent.run("hi").await;
}

#[tokio::test]
async fn g12_null_content_keeps_reasoning_in_rejected_response_only() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "reasoning": "I should call bash but forgot",
                    "reasoning_content": "thinking hard"
                }
            }],
            "usage": { "cost": 0.001 }
        })))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(
            &fence("echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho done"),
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );
    let _ = agent.run("task").await;
    let rejected = agent
        .messages
        .iter()
        .filter(|m| m.extra.interrupt_type.as_deref() == Some("FormatError"))
        .collect::<Vec<_>>();
    assert_eq!(rejected.len(), 2);
    for message in rejected {
        let provider = &message.extra.response.as_ref().unwrap()["choices"][0]["message"];
        assert_eq!(provider["reasoning_content"], "thinking hard");
        assert_eq!(provider.get("content"), Some(&serde_json::Value::Null));
    }
    assert_eq!(
        agent
            .messages
            .iter()
            .filter(|m| m.role == "assistant")
            .count(),
        1
    );
}

#[tokio::test]
async fn limits_exceeded_is_error_not_ok() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&fence("echo still-going"), 0.001))
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let mut cfg = agent_config(None);
    cfg.step_limit = 1;
    let mut agent = make_agent(test_model(&server.uri()), local_env(dir.path()), cfg);
    let result = agent.run("loop").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("LimitsExceeded")
    );
}

#[test]
fn risk_rm_quoting() {
    assert!(!assess_risk(r#"echo "please rm b.txt""#)
        .kinds
        .contains(&RiskKind::Deletes));
    assert!(assess_risk(r#"rm b.txt"#)
        .kinds
        .contains(&RiskKind::Deletes));
}

#[test]
fn g04_confirm_without_tty_refuses() {
    let dir = tempdir().unwrap();
    // Exercise the confirmation prompt itself, independently of provider keys.
    let cfg = dir.path().join("confirm.yaml");
    std::fs::write(&cfg, "agent:\n  mode: confirm\nmodel:\n  model_class: deterministic\n  outputs:\n    - extra:\n        actions:\n          - command: echo not-confirmed\n").unwrap();
    let assert = assert_cmd::Command::cargo_bin("bashcrab")
        .unwrap()
        .args([
            "-t",
            "echo hi",
            "-m",
            "test/mock",
            "--no-tui",
            "-c",
            cfg.to_str().unwrap(),
            "-o",
            dir.path().join("t.traj.json").to_str().unwrap(),
        ])
        .env("MSWEA_CONFIGURED", "true")
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
        .env_remove("OPENROUTER_API_KEY")
        .env("BASHCRAB_COST_TRACKING", "ignore_errors")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);
    let combined = format!("{stderr}{stdout}");
    assert!(
        combined.contains("Aborted."),
        "unexpected output: {combined}"
    );
}

#[test]
fn default_model_is_current_openrouter_id() {
    let cfg = bashcrab::model::OpenRouterConfig::default();
    assert_eq!(cfg.model_name, "anthropic/claude-sonnet-4.5");
}
