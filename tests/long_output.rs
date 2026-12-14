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
    std::fs::remove_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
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
        std::fs::remove_dir_all(std::path::Path::new(full_path).parent().unwrap()).unwrap();
    }
}
