//! Shared helpers for integration tests.

#![allow(dead_code)]

use bashcrab::agent::{AgentConfig, DefaultAgent, PlainUi};
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{ActionMode, CostTracking, OpenRouterConfig, OpenRouterModel};
use bashcrab::{Environment, Model};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use wiremock::ResponseTemplate;

pub fn assistant_response(content: &str, cost: f64) -> ResponseTemplate {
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

pub fn fence(cmd: &str) -> String {
    format!("THOUGHT: do it\n\n```mswea_bash_command\n{cmd}\n```\n")
}

pub fn submit_fence(submission: &str) -> String {
    fence(&format!(
        "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho {submission}"
    ))
}

pub fn test_model(base_url: &str) -> OpenRouterModel {
    OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: base_url.into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 5,
        timeout_secs: 15,
        initial_backoff_ms: 20,
        // Existing e2e fixtures use fenced bash (openrouter_textbased).
        action_mode: ActionMode::TextBased,
        ..Default::default()
    })
    .expect("model")
}

pub fn test_model_toolcalling(base_url: &str) -> OpenRouterModel {
    OpenRouterModel::new(OpenRouterConfig {
        model_name: "test/mock".into(),
        base_url: base_url.into(),
        api_key: Some("test-key".into()),
        cost_tracking: CostTracking::IgnoreErrors,
        max_retries: 5,
        timeout_secs: 15,
        initial_backoff_ms: 20,
        action_mode: ActionMode::ToolCalling,
        ..Default::default()
    })
    .expect("model")
}

pub fn toolcall_response(command: &str, call_id: &str, cost: f64) -> ResponseTemplate {
    let arguments = serde_json::json!({ "command": command }).to_string();
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-test", "object": "chat.completion", "created": 1, "model": "test/mock",
        "choices": [{
            "index": 0,
            "finish_reason": "tool_calls",
            "message": {
                "role": "assistant",
                "content": "running command",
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
            "total_tokens": 30,
            "cost": cost
        }
    }))
}

pub fn local_env(cwd: &Path) -> LocalEnvironment {
    LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: cwd.to_string_lossy().into(),
        timeout: 5,
        ..Default::default()
    })
}

pub fn agent_config(output: Option<std::path::PathBuf>) -> AgentConfig {
    AgentConfig {
        system_template: "You are a test agent. Use bash fences.".into(),
        instance_template: "Task: {{task}}".into(),
        step_limit: 20,
        cost_limit: 5.0,
        wall_time_limit_seconds: 0,
        time_budget_seconds: 0,
        max_consecutive_format_errors: 3,
        max_command_timeout: 1800,
        output_path: output,
        mode: "yolo".into(),
        whitelist_actions: Vec::new(),
        confirm_exit: false,
    }
}

pub fn make_agent(
    model: impl Model + 'static,
    env: impl Environment + 'static,
    cfg: AgentConfig,
) -> DefaultAgent {
    DefaultAgent::new(
        Arc::new(model) as Arc<dyn Model>,
        Arc::new(env) as Arc<dyn Environment>,
        cfg,
        Box::new(PlainUi::yolo()),
    )
}

/// Validate mini-swe-agent-1.1 trajectory shape.
pub fn assert_mini_trajectory(v: &serde_json::Value) {
    assert_eq!(
        v.get("trajectory_format").and_then(|x| x.as_str()),
        Some("mini-swe-agent-1.1")
    );
    let info = v.get("info").expect("info");
    assert!(info.get("model_stats").is_some());
    assert!(info.pointer("/model_stats/instance_cost").is_some());
    assert!(info.pointer("/model_stats/api_calls").is_some());
    assert!(info.get("config").is_some());
    assert!(info.get("exit_status").is_some());
    assert!(info.get("submission").is_some());
    assert!(info.get("bashcrab_version").is_some() || info.get("mini_version").is_some());
    let messages = v
        .get("messages")
        .and_then(|m| m.as_array())
        .expect("messages");
    assert!(!messages.is_empty());
    assert_eq!(
        messages[0].get("role").and_then(|r| r.as_str()),
        Some("system")
    );
}
