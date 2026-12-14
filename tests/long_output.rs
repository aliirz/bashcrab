use bashcrab::agent::long_output::{notice, persist, view};
use bashcrab::env::{Environment, LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::CommandOutput;

#[tokio::test]
async fn fifty_kb_output_is_preserved_and_pageable() {
    let env = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let text = (1..=1000)
        .map(|n| format!("{n:04} '{}\n", "x".repeat(44)))
        .collect::<String>();
    assert_eq!(text.len(), 51_000);
    let mut output = CommandOutput {
        output: text.clone(),
        returncode: 0,
        exception_info: String::new(),
        extra: Default::default(),
    };
    persist(&env, &mut output).await;
    let path = output.extra["full_output_path"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    assert!(view(&output).output.len() < 10_000);
    assert!(notice(&output).unwrap().contains("1000 lines; showing 1-"));
    let page = env
        .execute_command(&format!("sed -n '500,501p' '{path}'"))
        .await
        .unwrap();
    assert!(page.output.starts_with("0500 "));
    assert!(page.output.contains("0501 "));
    env.cleanup().await.unwrap();
    assert!(!std::path::Path::new(path).parent().unwrap().exists());
}

mod common;

#[tokio::test]
async fn agent_delivers_paging_notice_and_retains_raw_output() {
    use bashcrab::agent::{DefaultAgent, PlainUi};
    use std::sync::Arc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer};
    for tools in [false, true] {
        let server = MockServer::start().await;
        let command =
            "i=1; while [ $i -le 1000 ]; do printf '%04d %045d\\n' $i 0; i=$((i+1)); done";
        let first = if tools {
            common::toolcall_response(command, "first", 0.0)
        } else {
            common::assistant_response(&common::fence(command), 0.0)
        };
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(first)
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let final_command = "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT";
        let last = if tools {
            common::toolcall_response(final_command, "last", 0.0)
        } else {
            common::assistant_response(&common::fence(final_command), 0.0)
        };
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(last)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let model = if tools {
            common::test_model_toolcalling(&server.uri())
        } else {
            common::test_model(&server.uri())
        };
        let mut agent = DefaultAgent::new(
            Arc::new(model),
            Arc::new(common::local_env(dir.path())),
            common::agent_config(None),
            Box::new(PlainUi::yolo()),
        );
        agent.run("paging fixture").await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let second: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert!(second
            .to_string()
            .contains("Full output: /tmp/bashcrab-output-"));
        let trajectory = agent.trajectory();
        let observation = trajectory
            .messages
            .iter()
            .find(|m| m.content_str().contains("Full output:"))
            .unwrap();
        assert_eq!(observation.extra.raw_output.as_ref().unwrap().len(), 51_000);
        assert!(observation.content_str().len() < 10_000);
        let full_path = observation.extra.other["full_output_path"]
            .as_str()
            .unwrap();
        let directory = std::path::Path::new(full_path)
            .parent()
            .unwrap()
            .to_path_buf();
        assert!(directory.exists());
        drop(agent);
        assert!(!directory.exists());
    }
}

#[tokio::test]
async fn output_cleanup_is_owned_idempotent_and_reusable() {
    let first = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let second = LocalEnvironment::new(LocalEnvironmentConfig::default());
    let first_path = first.save_output("first").await.unwrap();
    let second_path = second.save_output("second").await.unwrap();
    let another_path = first.save_output("another").await.unwrap();
    first.cleanup().await.unwrap();
    first.cleanup().await.unwrap();
    for path in [first_path, another_path] {
        assert!(!std::path::Path::new(&path).parent().unwrap().exists());
    }
    assert_eq!(std::fs::read_to_string(&second_path).unwrap(), "second");
    let reused_path = first.save_output("reused").await.unwrap();
    assert_eq!(std::fs::read_to_string(&reused_path).unwrap(), "reused");
    drop(first);
    assert!(!std::path::Path::new(&reused_path)
        .parent()
        .unwrap()
        .exists());
    drop(second);
    assert!(!std::path::Path::new(&second_path)
        .parent()
        .unwrap()
        .exists());
}

#[tokio::test]
async fn cli_cleans_paging_files_on_success_and_provider_error() {
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    for fail in [false, true] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(common::toolcall_response(
                "i=0; while [ $i -lt 1000 ]; do echo 12345678901234567890; i=$((i+1)); done",
                "output",
                0.001,
            ))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        let response = if fail {
            ResponseTemplate::new(400).set_body_json(json!({"error":{"message":"fixture failure"}}))
        } else {
            common::toolcall_response(
                "echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT",
                "submit",
                0.001,
            )
        };
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(response)
            .with_priority(2)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        let trajectory = dir.path().join("trajectory.json");
        std::fs::write(&config, json!({
            "agent": {"system_template":"fixture", "instance_template":"{{task}}", "cost_limit":0, "confirm_exit":false},
            "model": {"model_class":"openrouter", "model_name":"fixture", "api_key":"synthetic", "base_url":server.uri(), "max_retries":1}
        }).to_string()).unwrap();
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_bashcrab"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", dir.path())
            .env("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path())
            .env("MSWEA_CONFIGURED", "true")
            .current_dir(dir.path())
            .args(["--no-tui", "-y", "-t", "cleanup fixture", "-c"])
            .arg(config)
            .arg("-o")
            .arg(&trajectory)
            .output()
            .await
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(if fail { 1 } else { 0 }),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let saved: Value = serde_json::from_slice(&std::fs::read(trajectory).unwrap()).unwrap();
        let observation = saved["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["extra"]["full_output_path"].is_string())
            .unwrap();
        let path = observation["extra"]["full_output_path"].as_str().unwrap();
        assert_eq!(
            observation["extra"]["raw_output"].as_str().unwrap().len(),
            21_000
        );
        assert!(
            !std::path::Path::new(path).parent().unwrap().exists(),
            "{path}"
        );
    }
}
