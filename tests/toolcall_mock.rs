//! G10 wiremock tests for native tool-calling (mini v2 default).

mod common;

use bashcrab::model::ActionMode;
use common::*;
use serde_json::json;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

struct CaptureTools {
    inner: ResponseTemplate,
}

impl Respond for CaptureTools {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or(json!({}));
        assert!(
            body.get("tools").is_some(),
            "tool-calling requests must include tools=[BASH_TOOL]"
        );
        let tools = body.get("tools").unwrap();
        assert_eq!(tools[0]["function"]["name"], "bash");
        self.inner.clone()
    }
}

#[tokio::test]
async fn valid_tool_call_runs_and_observes_tool_role() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(CaptureTools {
            inner: toolcall_response("echo tool-ok > marker.txt", "call_1", 0.001),
        })
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho done",
            "call_2",
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let traj = dir.path().join("tool.traj.json");
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        agent_config(Some(traj.clone())),
    );
    let result = agent.run("use tools").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("Submitted")
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("marker.txt"))
            .unwrap()
            .trim(),
        "tool-ok"
    );

    let traj_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&traj).unwrap()).unwrap();
    let messages = traj_val["messages"].as_array().unwrap();
    let tool_msgs: Vec<_> = messages
        .iter()
        .filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("tool"))
        .collect();
    assert!(!tool_msgs.is_empty());
    assert_eq!(
        tool_msgs[0].get("tool_call_id").and_then(|v| v.as_str()),
        Some("call_1")
    );
}

#[tokio::test]
async fn no_tool_call_is_format_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "stop",
                "message": { "role": "assistant", "content": "no tools here" }
            }],
            "usage": { "cost": 0.001 }
        })))
        .up_to_n_times(3)
        .mount(&server)
        .await;
    // Eventually submit so the agent can exit if format errors keep happening past limit
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho x",
            "call_x",
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut cfg = agent_config(None);
    cfg.max_consecutive_format_errors = 2;
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        cfg,
    );
    // Should hit format errors then either stop or recover — ensure "No tool calls" appears in history.
    let _ = agent.run("task").await;
    let has_fmt = agent.messages.iter().any(|m| {
        m.content_str()
            .contains("No tool calls found in the response")
    });
    assert!(has_fmt, "expected FormatError text in history");
}

#[tokio::test]
async fn malformed_json_args_format_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "c1",
                        "type": "function",
                        "function": { "name": "bash", "arguments": "{not json" }
                    }]
                }
            }],
            "usage": { "cost": 0.001 }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho x",
            "c2",
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );
    let _ = agent.run("task").await;
    assert!(agent.messages.iter().any(|m| {
        m.content_str()
            .contains("Error parsing tool call arguments")
    }));
}

#[tokio::test]
async fn unknown_tool_format_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "c1",
                        "type": "function",
                        "function": { "name": "python", "arguments": "{\"command\":\"x\"}" }
                    }]
                }
            }],
            "usage": { "cost": 0.001 }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho x",
            "c2",
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );
    let _ = agent.run("task").await;
    assert!(agent
        .messages
        .iter()
        .any(|m| m.content_str().contains("Unknown tool 'python'")));
}

#[tokio::test]
async fn two_parallel_tool_calls_run_in_order() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": "two cmds",
                    "tool_calls": [
                        {
                            "id": "c1",
                            "type": "function",
                            "function": { "name": "bash", "arguments": "{\"command\":\"echo first > order.txt\"}" }
                        },
                        {
                            "id": "c2",
                            "type": "function",
                            "function": { "name": "bash", "arguments": "{\"command\":\"echo second >> order.txt\"}" }
                        }
                    ]
                }
            }],
            "usage": { "cost": 0.001 }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho ok",
            "c3",
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );
    let _ = agent.run("task").await;
    let order = std::fs::read_to_string(dir.path().join("order.txt")).unwrap();
    assert_eq!(order.trim(), "first\nsecond");
}

#[tokio::test]
async fn truncation_finish_reason_length() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "length",
                "message": { "role": "assistant", "content": "cut off mid thought" }
            }],
            "usage": { "cost": 0.001 }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\necho x",
            "c2",
            0.001,
        ))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );
    let _ = agent.run("task").await;
    assert!(agent.messages.iter().any(|m| {
        m.content_str().contains("output token limit")
            || m.content_str().contains("finish_reason=length")
    }));
}

#[tokio::test]
async fn mini_yaml_builtin_resolves_toolcalling() {
    let cfg = bashcrab::AppConfig::load_layered(&[std::path::PathBuf::from("mini")]).unwrap();
    // D269: empty model_class defaults to litellm (tool-calling via liter-llm).
    assert!(cfg.model.model_class.is_none() || cfg.model.model_class.as_deref() == Some("litellm"));
    let class = bashcrab::ModelClass::parse(cfg.model.model_class.as_deref()).unwrap();
    assert_eq!(class, bashcrab::ModelClass::Litellm);
    assert_eq!(class.action_mode(), ActionMode::ToolCalling);
    let litellm = cfg.to_model_build_opts().to_litellm_config(class);
    assert_eq!(litellm.action_mode, ActionMode::ToolCalling);
}

/// mini `DefaultAgent.run` keeps exactly one message per format error (the
/// rendered error) and does not append the assistant reply. Three consecutive
/// format errors with `max_consecutive_format_errors: 3` therefore produce
/// system + user + 3 format-error messages + exit = 6 messages (verified against
/// mini-swe-agent 04d809c with a stub model).
#[tokio::test]
async fn repeated_format_error_history_matches_mini_message_count() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response("no tools here", 0.001))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut cfg = agent_config(None);
    cfg.max_consecutive_format_errors = 3;
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        cfg,
    );
    let result = agent.run("task").await.unwrap();
    assert_eq!(
        result.get("exit_status").map(String::as_str),
        Some("RepeatedFormatError")
    );
    let roles: Vec<&str> = agent.messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(
        roles,
        vec!["system", "user", "user", "user", "user", "exit"],
        "format-error history must match mini (one message per format error)"
    );
    assert_eq!(agent.messages.len(), 6);
}

#[tokio::test]
async fn interrupted_package_recovery_is_bound_to_its_own_bash_result() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir().unwrap();
    let installer = dir.path().join("apt-get");
    std::fs::write(&installer, "#!/bin/sh\necho unpacking\nsleep 30\n").unwrap();
    std::fs::set_permissions(&installer, std::fs::Permissions::from_mode(0o755)).unwrap();
    let server = MockServer::start().await;
    let command = format!("{} install example", installer.display());
    let action = |id, command| {
        json!({"id":id,"type":"function","function":{"name":"bash",
        "arguments":json!({"command":command,"timeout":1}).to_string()}})
    };
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","content":"",
                "tool_calls":[action("install",command.as_str()),action("next","echo next"),
                    action("early","echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo premature")]}}],
            "usage":{"cost":0.001}
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(toolcall_response(
            "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo checked",
            "submit",
            0.001,
        ))
        .mount(&server)
        .await;
    let mut cfg = agent_config(None);
    cfg.max_command_timeout = 1;
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        cfg,
    );
    let result = agent
        .run("exercise package timeout recovery")
        .await
        .unwrap();
    assert_eq!(result["submission"].trim(), "checked");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let next: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
    let messages = next["messages"].as_array().unwrap();
    let output = |id: &str| {
        messages.iter().find(|m| m["tool_call_id"] == id).unwrap()["content"]
            .as_str()
            .unwrap()
    };
    assert!(output("install").contains("unpacking"));
    assert!(output("install").contains("partial results"));
    assert!(!output("install").contains("Request more time"));
    assert!(output("install").contains("dpkg --configure -a"));
    assert!(output("install").contains("dpkg --audit"));
    assert!(output("next").contains("next"));
    assert!(!output("next").contains("dpkg"));
    assert!(output("early").contains("Submission deferred"));
}

#[test]
fn batch_observations_keep_shell_text_literal_and_report_failures() {
    use bashcrab::config::AppConfig;
    use bashcrab::model::{format_toolcall_observation_messages, Action, CommandOutput};

    let action = Action {
        command: "check".into(),
        tool_call_id: Some("check".into()),
        timeout: None,
    };
    let body = "failed at src/main.rs:10\n\tassert_eq!(s, \"⚡\");\n";
    let output = CommandOutput {
        returncode: -1,
        output: body.into(),
        exception_info: "deadline expired".into(),
        ..Default::default()
    };
    let config = AppConfig::builtin_mini();
    let messages = format_toolcall_observation_messages(
        &[action],
        &[output],
        config.model.observation_template.as_deref().unwrap(),
        &Default::default(),
    )
    .unwrap();
    let request = messages[0].to_api_value();
    let text = request["content"].as_str().unwrap();
    assert!(text.contains(body), "{text}");
    assert!(
        text.contains("-1") && text.contains("deadline expired"),
        "{text}"
    );
    assert_eq!(messages[0].extra.raw_output.as_deref(), Some(body));
}

#[tokio::test]
async fn task_deadline_cancels_an_inflight_query_and_saves_the_trajectory() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("deadline.json");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            toolcall_response(
                "touch late; echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
                "late",
                0.01,
            )
            .set_delay(std::time::Duration::from_secs(2)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let mut cfg = agent_config(Some(path.clone()));
    cfg.time_budget_seconds = 1;
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        cfg,
    );
    let result = agent.run("stop at the deadline").await.unwrap();
    assert_eq!(result["exit_status"], "TimeExceeded");
    assert!(!dir.path().join("late").exists());
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["info"]["exit_status"], "TimeExceeded");
    assert_eq!(saved["info"]["model_stats"]["api_calls"], 1);
}

#[tokio::test]
async fn task_deadline_stops_the_remaining_bash_calls_in_a_batch() {
    let server = MockServer::start().await;
    let action = |id, command| {
        json!({"id":id,"type":"function","function":{"name":"bash",
            "arguments":json!({"command":command}).to_string()}})
    };
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","content":"",
                "tool_calls":[action("first","echo starting; sleep 10"),
                              action("late","touch late; echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT")]}}],
            "usage":{"cost":0.001}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let mut cfg = agent_config(None);
    cfg.time_budget_seconds = 1;
    let mut agent = make_agent(
        test_model_toolcalling(&server.uri()),
        local_env(dir.path()),
        cfg,
    );

    let result = agent.run("stop between commands").await.unwrap();
    assert!(!dir.path().join("late").exists());
    assert_eq!(result["exit_status"], "TimeExceeded");
    let mut observations = agent.messages.iter().filter(|m| m.role == "tool");
    let ran = observations.next().unwrap();
    assert_eq!(ran.extra.raw_output.as_deref(), Some("starting\n"));
    let skipped = observations.next().unwrap();
    assert_eq!(
        skipped.extra.exception_info.as_deref(),
        Some("action was not executed")
    );
}
